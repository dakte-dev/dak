//! Abre una ruta en el editor que pide la ventana (Ctrl+clic): el comando sale de la configuración
//! (`editor`), se ejecuta sin shell, con el argv sustituido y desacoplado de `dakd`.
//!
//! La ruta pasa por las mismas reglas que la vista previa: no se abre en el editor nada que no se
//! pudiera previsualizar.

use crate::lectura::comprobar_archivo;
use dak_trama::PedidoEditor;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{ChildStderr, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Editores lanzados que aún no han terminado: tope para que una ventana desbocada no llene la máquina.
const MAX_EN_CURSO: usize = 8;
static EN_CURSO: AtomicUsize = AtomicUsize::new(0);

/// Sustituye `{ruta}` y `{linea}` dentro de cada argumento de la plantilla, sin trocear nada: la
/// ruta con espacios o signos queda en un solo argumento. El programa (el primero) no se sustituye:
/// lo que se ejecuta lo fija la configuración, nunca la ruta.
pub fn editor_argv(plantilla: &[String], ruta: &str, linea: u32) -> Vec<String> {
    let linea = linea.to_string();
    plantilla.iter().enumerate().map(|(i, a)| if i == 0 { a.clone() } else { sustituir(a, ruta, &linea) }).collect()
}

/// Una sola pasada por la plantilla: lo insertado no se vuelve a leer (un archivo `a{linea}.txt`
/// no se reinterpreta).
fn sustituir(arg: &str, ruta: &str, linea: &str) -> String {
    let mut sal = String::with_capacity(arg.len() + ruta.len());
    let mut resto = arg;
    while let Some(i) = resto.find('{') {
        sal.push_str(&resto[..i]);
        resto = &resto[i..];
        if let Some(r) = resto.strip_prefix("{ruta}") {
            sal.push_str(ruta);
            resto = r;
        } else if let Some(r) = resto.strip_prefix("{linea}") {
            sal.push_str(linea);
            resto = r;
        } else {
            sal.push('{');
            resto = &resto[1..];
        }
    }
    sal.push_str(resto);
    sal
}

/// Comprueba la ruta y arma el argv. `plantilla` vacía = editor desactivado.
pub fn preparar(p: &PedidoEditor, plantilla: &[String], home: &Path) -> Result<Vec<String>, String> {
    if plantilla.is_empty() {
        return Err("el editor está desactivado en la configuración (clave `editor`)".to_string());
    }
    let real = comprobar_archivo(&p.ruta, p.cwd.as_deref(), home)?;
    Ok(editor_argv(plantilla, &real.to_string_lossy(), p.linea.unwrap_or(1).max(1)))
}

/// Cupo de editores en vuelo: se libera al soltar la guarda, pase lo que pase (error, pánico, hilo
/// que no llega a crearse).
struct Cupo;

impl Cupo {
    fn tomar() -> Option<Cupo> {
        if EN_CURSO.fetch_add(1, Ordering::SeqCst) >= MAX_EN_CURSO {
            EN_CURSO.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Cupo)
    }
}

impl Drop for Cupo {
    fn drop(&mut self) {
        EN_CURSO.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Lo que se espera, como mucho, a leer el stderr de un editor que ya salió con error.
const ESPERA_STDERR: Duration = Duration::from_secs(3);

/// Lee el principio de `stderr` (hasta 512 bytes) sin bloquearse: el tubo puede seguir abierto
/// porque un nieto del editor lo heredó. Termina con EOF, con 512 bytes o cuando se pide `parar`.
fn leer_stderr(mut e: ChildStderr, parar: &AtomicBool) -> Vec<u8> {
    unsafe {
        let fd = e.as_raw_fd();
        libc::fcntl(fd, libc::F_SETFL, libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK);
    }
    let mut v = Vec::new();
    let mut buf = [0u8; 256];
    while v.len() < 512 {
        match e.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => v.extend_from_slice(&buf[..n.min(512 - v.len())]),
            Err(x) if x.kind() == std::io::ErrorKind::Interrupted => {}
            Err(x) if x.kind() == std::io::ErrorKind::WouldBlock => {
                if parar.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => break,
        }
    }
    v
}

/// Lanza `argv` sin shell, en su propio grupo de procesos y sin terminal. Un hilo lo espera (no
/// quedan zombis); si sale con error llama a `alfinal` con el motivo. `Err` si ni siquiera arranca.
/// El cupo se libera cuando el editor sale, aunque un hijo suyo siga con el stderr abierto.
pub fn lanzar(argv: &[String], alfinal: impl FnOnce(String) + Send + 'static) -> Result<(), String> {
    let (prog, args) = argv.split_first().ok_or("comando de editor vacío")?;
    let cupo = Cupo::tomar().ok_or("demasiados editores abriéndose a la vez")?;
    let lanzamiento = crate::lanzar::permitir_lanzar();
    let mut hijo = Command::new(prog).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).process_group(0).spawn().map_err(|e| format!("no se pudo lanzar {prog}: {e}"))?;
    let en_curso = crate::comando::registrar_en_curso(hijo.id() as i32, None);
    drop(lanzamiento);
    let prog = prog.clone();
    let hilo = std::thread::Builder::new().name("editor".into()).spawn(move || {
        let parar = Arc::new(AtomicBool::new(false));
        let lector = hijo.stderr.take().map(|e| {
            let parar = parar.clone();
            std::thread::spawn(move || leer_stderr(e, &parar))
        });
        let estado = hijo.wait();
        drop(en_curso);
        drop(cupo);
        if estado.as_ref().is_ok_and(|e| e.success()) {
            parar.store(true, Ordering::SeqCst);
            return;
        }
        // Salió mal: se espera un poco al stderr y, si un nieto lo retiene, se abandona.
        let limite = Instant::now() + ESPERA_STDERR;
        while lector.as_ref().is_some_and(|l| !l.is_finished()) && Instant::now() < limite {
            std::thread::sleep(Duration::from_millis(10));
        }
        parar.store(true, Ordering::SeqCst);
        let err = lector.and_then(|l| l.join().ok()).unwrap_or_default();
        let motivo = match estado {
            Ok(e) => e.to_string(),
            Err(e) => e.to_string(),
        };
        let detalle = String::from_utf8_lossy(&err).trim().replace('\n', " ");
        alfinal(if detalle.is_empty() { format!("{prog}: {motivo}") } else { format!("{prog}: {motivo}: {detalle}") });
    });
    hilo.map(|_| ()).map_err(|_| "no se pudo crear el hilo del editor".to_string())
}

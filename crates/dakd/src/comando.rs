//! Ejecuta un comando externo con tiempo límite.

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::volcado::Sondeo;

/// Hijos externos en curso (sondeos y editores): pid y cuándo vence su plazo. El relevo los anota en el volcado para
/// que el demonio nuevo los recoja (y los mate a su plazo) sin robar los hijos de sondeos nuevos.
static EN_CURSO: Mutex<Vec<(i32, Option<Instant>)>> = Mutex::new(Vec::new());

/// Los hijos externos en curso, con el plazo que les queda (`None` = sin plazo).
pub fn en_curso() -> Vec<Sondeo> {
    let ahora = Instant::now();
    EN_CURSO
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(pid, vence)| Sondeo { pid: *pid, plazo_ms: vence.map(|v| v.saturating_duration_since(ahora).as_millis() as u64) })
        .collect()
}

/// Anota un hijo en curso; se borra al soltar la guardia.
pub struct EnCursoGuardia(i32);

pub fn registrar_en_curso(pid: i32, plazo: Option<Duration>) -> EnCursoGuardia {
    EN_CURSO.lock().unwrap_or_else(|e| e.into_inner()).push((pid, plazo.map(|p| Instant::now() + p)));
    EnCursoGuardia(pid)
}

impl Drop for EnCursoGuardia {
    fn drop(&mut self) {
        EN_CURSO.lock().unwrap_or_else(|e| e.into_inner()).retain(|(p, _)| *p != self.0);
    }
}

/// Tope de bytes de stdout: un comando desbocado no llena la memoria.
pub const TOPE_SALIDA: usize = 8 * 1024 * 1024;

/// Corre `argv` y devuelve su stdout. Código ≠ 0, tiempo agotado o salida mayor que `TOPE_SALIDA` → `Err`
/// (y se mata al hijo).
pub fn correr(argv: &[String], limite: Duration) -> Result<Vec<u8>, String> {
    correr_con_tope(argv, limite, TOPE_SALIDA)
}

/// Como `correr`, con tope de salida explícito.
pub fn correr_con_tope(argv: &[String], limite: Duration, tope: usize) -> Result<Vec<u8>, String> {
    correr_impl(argv, limite, tope, false, None)
}

/// Como `correr`, pero si el comando falla el error incluye las últimas líneas de su stderr (saneadas y acotadas a
/// `TOPE_STDERR` caracteres): para decir POR QUÉ falló un limpiador.
pub fn correr_con_diagnostico(argv: &[String], limite: Duration) -> Result<Vec<u8>, String> {
    correr_impl(argv, limite, TOPE_SALIDA, true, None)
}

/// Dónde y con qué entorno corre un comando aislado: un directorio de trabajo propio y un entorno construido desde cero.
pub struct Aislado<'a> {
    pub cwd: &'a std::path::Path,
    pub entorno: &'a [(String, String)],
}

/// Como `correr_con_diagnostico`, pero el hijo corre en `aislado.cwd` y con SOLO `aislado.entorno` (`env_clear`): no hereda
/// nada del demonio (ni su directorio de trabajo, ni sus variables). Para los limpiadores de caché.
pub fn correr_aislado(argv: &[String], limite: Duration, aislado: &Aislado) -> Result<Vec<u8>, String> {
    correr_impl(argv, limite, TOPE_SALIDA, true, Some(aislado))
}

/// Caracteres del resumen de stderr que se añaden a un error.
pub const TOPE_STDERR: usize = 200;
/// Bytes finales de stderr que se guardan.
const COLA_STDERR: usize = 4096;

/// Las últimas líneas con texto de `stderr`, sin controles ni escapes, en una línea y de hasta `TOPE_STDERR` caracteres
/// (se queda con el final, que es donde suele estar la causa).
pub fn resumen_stderr(stderr: &[u8]) -> String {
    let t = String::from_utf8_lossy(stderr);
    let lineas: Vec<String> = t
        .lines()
        .map(|l| l.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect();
    let desde = lineas.len().saturating_sub(3);
    let junto = lineas[desde..].join(" | ");
    let n = junto.chars().count();
    if n <= TOPE_STDERR {
        junto
    } else {
        format!("\u{2026}{}", junto.chars().skip(n - (TOPE_STDERR - 1)).collect::<String>())
    }
}

fn correr_impl(argv: &[String], limite: Duration, tope: usize, con_stderr: bool, aislado: Option<&Aislado>) -> Result<Vec<u8>, String> {
    let (prog, args) = argv.split_first().ok_or("comando vacío")?;
    // Lanzar y anotar van juntos bajo el cerrojo de lanzadores: el relevo no ve un hijo a medias.
    let lanzamiento = crate::lanzar::permitir_lanzar();
    let mut orden = Command::new(prog);
    orden.args(args);
    if let Some(a) = aislado {
        orden.current_dir(a.cwd).env_clear().envs(a.entorno.iter().map(|(k, v)| (k, v)));
    }
    let mut hijo = orden
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(if con_stderr { Stdio::piped() } else { Stdio::null() })
        .process_group(0)
        .spawn()
        .map_err(|e| format!("no se pudo lanzar {prog}: {e}"))?;
    let _en_curso = registrar_en_curso(hijo.id() as i32, Some(limite));
    drop(lanzamiento);
    let mut salida = hijo.stdout.take().ok_or("sin stdout")?;
    let pgid = hijo.id() as i32;
    // stderr se vacía siempre (si no, un hijo hablador se bloquea) y se queda con la cola.
    let cola = Arc::new(Mutex::new(Vec::<u8>::new()));
    if let Some(mut e) = hijo.stderr.take() {
        let cola = cola.clone();
        thread::spawn(move || {
            let mut trozo = [0u8; 4096];
            while let Ok(n) = e.read(&mut trozo) {
                if n == 0 {
                    break;
                }
                let mut c = cola.lock().unwrap_or_else(|x| x.into_inner());
                c.extend_from_slice(&trozo[..n]);
                let sobra = c.len().saturating_sub(COLA_STDERR);
                c.drain(..sobra);
            }
        });
    }
    let (tx, rx) = mpsc::channel();
    let pasado = Arc::new(AtomicBool::new(false));
    let pasado_l = pasado.clone();
    // Si la salida pasa del tope se activa `pasado` y se deja de leer para no acumular.
    thread::spawn(move || {
        let mut buf = Vec::new();
        let mut trozo = [0u8; 16 * 1024];
        loop {
            match salida.read(&mut trozo) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if buf.len() + n > tope {
                        pasado_l.store(true, Ordering::SeqCst);
                        let _ = tx.send(Vec::new());
                        return;
                    }
                    buf.extend_from_slice(&trozo[..n]);
                }
            }
        }
        let _ = tx.send(buf);
    });
    // Mata el grupo entero (hijo y nietos) y recoge al hijo para no dejar zombis.
    let matar = |hijo: &mut std::process::Child| {
        unsafe { libc::kill(-pgid, libc::SIGKILL) };
        let _ = hijo.wait();
    };
    let inicio = Instant::now();
    let excedido = |hijo: &mut std::process::Child| {
        matar(hijo);
        Err(format!("{prog}: la salida pasa de {tope} bytes"))
    };
    let estado = loop {
        if pasado.load(Ordering::SeqCst) {
            return excedido(&mut hijo);
        }
        match hijo.try_wait() {
            Ok(Some(e)) => break e,
            Ok(None) if inicio.elapsed() >= limite => {
                matar(&mut hijo);
                return Err(format!("{prog}: tiempo agotado ({} ms)", limite.as_millis()));
            }
            Ok(None) => thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(format!("{prog}: {e}")),
        }
    };
    // El hijo ya salió; si un nieto retiene el pipe, no esperamos más allá del límite.
    let restante = limite.saturating_sub(inicio.elapsed());
    let buf = match rx.recv_timeout(restante) {
        Ok(b) if !pasado.load(Ordering::SeqCst) => b,
        Ok(_) => return excedido(&mut hijo),
        Err(_) => {
            matar(&mut hijo);
            return Err(format!("{prog}: tiempo agotado esperando la salida"));
        }
    };
    unsafe { libc::kill(-pgid, libc::SIGKILL) }; // limpia nietos que hayan quedado
    if estado.success() {
        return Ok(buf);
    }
    // Un instante para que el lector de stderr recoja lo último que escribió el hijo.
    thread::sleep(Duration::from_millis(30));
    let causa = if con_stderr { resumen_stderr(&cola.lock().unwrap_or_else(|x| x.into_inner())) } else { String::new() };
    if causa.is_empty() { Err(format!("{prog}: terminó con {estado}")) } else { Err(format!("{prog}: terminó con {estado}: {causa}")) }
}

//! Relevo del demonio: reemplazo en el sitio (`execve`) por el binario nuevo sin soltar los PTY.
//!
//! `dakd relevar` (cliente) pide el relevo por el socket de control. El demonio en marcha:
//! 1. abre UNA vez el binario nuevo y su propio ejecutable (la red de vuelta atrás);
//! 2. avisa a la ventana (`Relevo`) y sigue leyendo y procesando su entrada hasta que acusa (`RelevoListo`) o pasa
//!    1 s: todo lo que la ventana ya dio por enviado acaba en la cola de su panel;
//! 3. toma la puerta del relevo, los cerrojos de paneles y almacén y el de lanzadores, y para los escritores de los
//!    PTY entre llamadas a `write` (lo no escrito va al volcado; si no paran en 5 s, el relevo se aborta);
//! 4. vuelca su estado a un `memfd` sellado (memoria anónima: nunca toca disco);
//! 5. ejecuta el binario nuevo (desde el descriptor abierto) con `--comprobar-relevo`: valida el volcado, reconstruye
//!    el almacén en seco y comprueba los descriptores que hereda; solo si sale con 0 sigue;
//! 6. quita `FD_CLOEXEC` a lo que hay que heredar y hace `execve` de ESE mismo descriptor con `--heredar <fd>
//!    --anterior <fd>`. Conserva el pid (los hijos siguen siendo hijos) y los descriptores.
//!
//! Si algo falla antes del `execve` (o el propio `execve`), el demonio viejo lo deja todo como estaba y responde el
//! error. Si el binario nuevo falla DESPUÉS (pánico o error al arrancar), vuelve al anterior con el mismo volcado
//! (`--devuelto`) o, si tampoco puede, cae a modo rescate.

use std::convert::Infallible;
use std::ffi::{CString, OsString};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::TcpListener;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use dak_trama::RELEVO_CANCELADO;

use crate::paneles::PUERTA;
use crate::registro::{ahora_ms, Registro};
use crate::servidor::Compartido;
use crate::socket::Hub;
use crate::volcado::{codificar, decodificar, Escucha, Minimo, Resto, Sondeo, Volcado, ESCUCHA_CONTROL, ESCUCHA_HTTP, ESCUCHA_VENTANA, VERSION_FORMATO};

/// Código de salida de `--comprobar-relevo` cuando el volcado no es válido (no se debe hacer el `execve`).
pub const SALIDA_VOLCADO_INVALIDO: i32 = 2;
/// Códigos de salida de `dakd relevar`: 0 hecho; los demás los usa `scripts/instalar.sh`.
pub const SALIDA_RELEVO_FALLO: i32 = 1;
pub const SALIDA_SIN_DEMONIO: i32 = 10;
pub const SALIDA_DEMONIO_ANTIGUO: i32 = 11;
/// El relevo se hizo pero el demonio sigue con otra compilación que la recién instalada.
pub const SALIDA_VERSION_ANTERIOR: i32 = 12;
/// Hay un demonio (su socket de control acepta conexiones) pero no contesta: detenido (SIGSTOP) o atascado. No se toca.
pub const SALIDA_NO_RESPONDE: i32 = 13;
/// El puerto del demonio lo tiene otro programa (acepta o contesta, pero no es dakd) y no hay demonio.
pub const SALIDA_PUERTO_AJENO: i32 = 14;
/// Tiempo que se da a `--comprobar-relevo` y a que el demonio nuevo conteste tras el `execve`.
const LIMITE_COMPROBAR: Duration = Duration::from_secs(5);
/// Más que el vigilante del arranque (10 s): si el nuevo se cuelga, `dakd relevar` espera la vuelta atrás.
const LIMITE_VOLVER: Duration = Duration::from_secs(25);
/// Lo que se espera el acuse de la ventana (`RelevoListo`); con una ventana antigua se agota.
const LIMITE_ACUSE: Duration = Duration::from_secs(1);

static RELEVOS: AtomicU32 = AtomicU32::new(0);
/// Relevos que valdrá el contador cuando el arranque heredado se dé por bueno.
static RELEVOS_PENDIENTE: AtomicU32 = AtomicU32::new(0);
static EN_CURSO: AtomicBool = AtomicBool::new(false);
/// Este proceso es el demonio anterior al que se volvió tras un fallo del nuevo (`--devuelto`).
/// Época de este demonio: identifica la instancia ante la ventana (la misma antes y después de un relevo).
static EPOCA: AtomicU64 = AtomicU64::new(0);
static ES_DEVUELTO: AtomicBool = AtomicBool::new(false);
static DEVUELTO: Mutex<Option<(String, i64)>> = Mutex::new(None);

/// La época del demonio; la primera vez que se pide (un demonio recién arrancado) se genera una nueva.
pub fn epoca() -> u64 {
    let e = EPOCA.load(Ordering::SeqCst);
    if e != 0 {
        return e;
    }
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
    let nueva = (nanos ^ ((std::process::id() as u64) << 40) ^ nanos.rotate_left(29)).max(1);
    match EPOCA.compare_exchange(0, nueva, Ordering::SeqCst, Ordering::SeqCst) {
        Ok(_) => nueva,
        Err(ya) => ya,
    }
}

/// Fija la época heredada de un relevo (0 = no hay: se genera una nueva).
pub fn fijar_epoca(e: u64) {
    EPOCA.store(e, Ordering::SeqCst);
}

/// Mientras es `true`, los hilos que aceptan conexiones (HTTP, ventana, control) esperan. Un demonio que arranca tras un
/// relevo no acepta nada (ni ventanas, ni `Entrada`, ni hooks) hasta darse por bueno: así un fallo y la vuelta atrás no han
/// tenido efectos que no se puedan deshacer.
static RETENIDO: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

/// Generación del intento de arranque: cada intento (el normal y el de rescate) tiene la suya. Los hilos de aceptación guardan
/// la que había al crearse; si al despertar ya no es la actual, son de un intento fallido y salen.
static GENERACION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn generacion() -> u64 {
    GENERACION.load(Ordering::SeqCst)
}

/// Empieza el arranque heredado (un intento nuevo): no se acepta nada hasta `liberar_servicio`.
pub fn retener_servicio() {
    GENERACION.fetch_add(1, Ordering::SeqCst);
    *RETENIDO.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
}

/// El arranque se dio por bueno: ya se puede atender.
pub fn liberar_servicio() {
    *RETENIDO.0.lock().unwrap_or_else(|e| e.into_inner()) = false;
    RETENIDO.1.notify_all();
}

/// Los hilos de aceptación esperan aquí antes de aceptar. `false` si el hilo es de un intento fallido (su `generacion` ya no
/// es la actual): debe salir sin tocar nada.
pub fn esperar_servicio(generacion_propia: u64) -> bool {
    let mut g = RETENIDO.0.lock().unwrap_or_else(|e| e.into_inner());
    while *g {
        if generacion() != generacion_propia {
            return false;
        }
        g = RETENIDO.1.wait(g).unwrap_or_else(|e| e.into_inner());
    }
    generacion() == generacion_propia
}

/// Deja vacía la máscara de señales de este hilo (y, por herencia, la de los hilos que cree): tras una vuelta atrás por
/// señal el proceso nacía con esa señal bloqueada (el `execve` conserva la máscara y el manejador la bloquea mientras
/// corre), y el siguiente `abort()` mataba al demonio.
pub fn limpiar_mascara() {
    // SAFETY: `sigemptyset` + `pthread_sigmask` sobre un conjunto local.
    unsafe {
        let mut vacia: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut vacia);
        libc::pthread_sigmask(libc::SIG_SETMASK, &vacia, std::ptr::null_mut());
    }
}

/// Segundos que tiene el demonio nuevo para dar el arranque por bueno antes de que el vigilante vuelva al anterior.
pub fn segundos_vigilante() -> u32 {
    let prueba = std::env::var("DAKD_PRUEBA_ARRANQUE_S").ok().filter(|_| cfg!(debug_assertions)).and_then(|v| v.parse::<u32>().ok());
    prueba.unwrap_or(10).max(1)
}

/// Cuántos relevos lleva este demonio (se hereda en el volcado).
pub fn relevos() -> u32 {
    RELEVOS.load(Ordering::SeqCst)
}

/// Este proceso volvió de un relevo fallido (`--devuelto`).
pub fn es_devuelto() -> bool {
    ES_DEVUELTO.load(Ordering::SeqCst)
}

/// Anota que se volvió al demonio anterior y por qué (sale en `/salud` para quien pidió el relevo).
pub fn marcar_devuelto(motivo: String) {
    ES_DEVUELTO.store(true, Ordering::SeqCst);
    *DEVUELTO.lock().unwrap_or_else(|e| e.into_inner()) = Some((motivo, ahora_ms()));
}

/// El arranque heredado salió bien: ahora sí este demonio cuenta un relevo más.
pub fn confirmar_heredado() {
    RELEVOS.store(RELEVOS_PENDIENTE.load(Ordering::SeqCst), Ordering::SeqCst);
}

/// Ruta del ejecutable en marcha (sin el « (deleted)» de un binario ya reemplazado).
pub fn exe_en_marcha() -> String {
    let enlace = std::fs::read_link("/proc/self/exe").map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    enlace.strip_suffix(" (deleted)").unwrap_or(&enlace).to_string()
}

/// Identificador de compilación de ESTE proceso: hash (SipHash de `std`, claves fijas: igual en cualquier proceso) de los
/// bytes del ejecutable que corre (se lee por `/proc/self/exe`, así es el inodo en marcha aunque el archivo se haya
/// reemplazado) y su tamaño. SipHash viene precompilado y optimizado en `std`: también es rápido en compilaciones de
/// depuración (un bucle propio tardaba un segundo en 38 MB). `dakd --compilacion` imprime el de un binario sin
/// arrancarlo; `dakd relevar` lo compara con el que expone el demonio en `/compilacion`.
pub fn compilacion_propia() -> &'static str {
    ID_COMPILACION.get_or_init(|| {
        use std::hash::Hasher;
        use std::os::unix::fs::FileExt;
        let mut h = std::hash::DefaultHasher::new();
        let mut total: u64 = 0;
        if let Ok(f) = File::open("/proc/self/exe") {
            total = f.metadata().map(|m| m.len()).unwrap_or(0);
            let mut buf = vec![0u8; 256 * 1024];
            if cfg!(debug_assertions) && total > 8 << 20 {
                // Un ejecutable de depuración pasa de 30 MB y `std` compila el hash en línea sin optimizar: se hashean
                // 2048 muestras de 1 KB repartidas (más el tamaño). Las compilaciones de uso hashean el archivo entero.
                let paso = (total / 2048).max(1024);
                let mut pos = 0;
                while pos < total {
                    let n = f.read_at(&mut buf[..1024], pos).unwrap_or(0);
                    h.write(&buf[..n]);
                    pos += paso;
                }
            } else {
                let mut pos = 0;
                while let Ok(n) = f.read_at(&mut buf, pos) {
                    if n == 0 {
                        break;
                    }
                    h.write(&buf[..n]);
                    pos += n as u64;
                }
            }
        }
        format!("{:016x}", h.finish() ^ total.rotate_left(17))
    })
}

static ID_COMPILACION: OnceLock<String> = OnceLock::new();

/// Respuesta de `GET /compilacion`: qué compilación corre el demonio (se calcula al pedirla, la primera vez; va en una
/// ruta aparte para que ni `/salud` ni la reconexión de la ventana paguen leer el ejecutable entero).
pub fn compilacion_json() -> serde_json::Value {
    serde_json::json!({ "compilacion": compilacion_propia(), "exe": exe_en_marcha() })
}

/// Lo que `/salud` añade sobre el relevo.
pub fn salud_json(base: serde_json::Value) -> serde_json::Value {
    let mut v = base;
    v["relevos"] = relevos().into();
    v["devuelto"] = match DEVUELTO.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        Some((m, ms)) => serde_json::json!({ "motivo": m, "ms": ms }),
        None => serde_json::Value::Null,
    };
    v
}

/// Valida lo que `--heredar` haría, sin efectos: los descriptores heredados son lo que dicen ser, los procesos de los
/// paneles existen y el almacén se reconstruye (`Almacen::restaurar` sobre uno vacío). Lo usa `--comprobar-relevo` en el
/// binario nuevo, que hereda los mismos descriptores que heredará el demonio.
pub fn validar_en_seco(v: &mut Volcado) -> Result<(), String> {
    let tipo_de = |fd: RawFd| -> Result<u32, String> {
        // SAFETY: `stat` de salida sobre un descriptor numérico; un descriptor cerrado da error, no daño.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(fd, &mut st) } != 0 {
            return Err(format!("el descriptor {fd} no está abierto en el binario nuevo"));
        }
        Ok(st.st_mode & libc::S_IFMT)
    };
    for p in &v.minimo.paneles {
        if tipo_de(p.fd)? != libc::S_IFCHR {
            return Err(format!("panel {}: el descriptor {} no es un PTY", p.id, p.fd));
        }
        // SAFETY: señal 0: solo comprueba que el proceso existe.
        if unsafe { libc::kill(p.pid, 0) } != 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EPERM) {
            return Err(format!("panel {}: el proceso {} no existe", p.id, p.pid));
        }
    }
    for e in &v.minimo.escucha {
        if tipo_de(e.fd)? != libc::S_IFSOCK {
            return Err(format!("el descriptor de escucha {} no es un socket", e.fd));
        }
    }
    let blobs = std::mem::take(&mut v.blobs);
    if let Some(r) = v.resto.as_mut() {
        let mut a = crate::almacen::Almacen::new(crate::almacen::Umbrales::default());
        a.restaurar(std::mem::take(&mut r.almacen));
        for p in &r.paneles {
            let cabe = |b: &crate::volcado::Blob| b.off.checked_add(b.len).is_some_and(|f| f <= blobs.len() as u64);
            if !cabe(&p.anillo) || !cabe(&p.entrada) {
                return Err(format!("panel {}: blobs fuera de rango", p.id));
            }
        }
    }
    Ok(())
}

/// `dakd --comprobar-relevo`: lee el volcado por la entrada estándar, lo valida (también en seco, ver
/// `validar_en_seco`) y sale con 0 sin tocar nada. Si el resto no se entiende pero la parte mínima sí, también sale
/// con 0 y dice «rescate»: el relevo sigue adelante conservando los paneles. Con la parte mínima inválida, sale con
/// `SALIDA_VOLCADO_INVALIDO`.
pub fn comprobar_stdin() -> i32 {
    let mut b = Vec::new();
    if let Err(e) = std::io::stdin().lock().take(1 << 30).read_to_end(&mut b) {
        eprintln!("dakd: no se pudo leer el volcado: {e}");
        return SALIDA_VOLCADO_INVALIDO;
    }
    match decodificar(&b) {
        Ok(mut v) => {
            if let Err(e) = validar_en_seco(&mut v) {
                eprintln!("dakd: el volcado no se podría heredar: {e}");
                return SALIDA_VOLCADO_INVALIDO;
            }
            match v.rescate {
                Some(m) => println!("rescate: {m}"),
                None => println!("ok: {} paneles vivos", v.minimo.paneles.len()),
            }
            0
        }
        Err(e) => {
            eprintln!("dakd: volcado inválido: {e}");
            SALIDA_VOLCADO_INVALIDO
        }
    }
}

// ---------------------------------------------------------------------------------------------------------
// Demonio viejo: volcar y ejecutar el binario nuevo
// ---------------------------------------------------------------------------------------------------------

/// Quita o pone `FD_CLOEXEC` en un descriptor.
pub fn cloexec(fd: RawFd, activo: bool) {
    // SAFETY: fcntl sobre un descriptor abierto de este proceso, sin punteros.
    unsafe { libc::fcntl(fd, libc::F_SETFD, if activo { libc::FD_CLOEXEC } else { 0 }) };
}

/// Crea un `memfd` con `bytes` y lo sella (sin crecer, encoger ni escribirse más). Sin dependencias nuevas:
/// llamada directa de `libc`.
fn crear_memfd(bytes: &[u8]) -> std::io::Result<OwnedFd> {
    // SAFETY: nombre C válido; el descriptor devuelto pasa a ser nuestro.
    let fd = unsafe { libc::memfd_create(c"dakd-relevo".as_ptr(), libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let propio = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut f = File::from(propio.try_clone()?);
    f.write_all(bytes)?;
    let sellos = libc::F_SEAL_SEAL | libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_WRITE;
    // SAFETY: fcntl sobre el memfd que acabamos de crear.
    if unsafe { libc::fcntl(fd, libc::F_ADD_SEALS, sellos) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(propio)
}

/// La ruta del binario con el que reemplazarse: la del ejecutable en marcha. Tras una instalación (que renombra
/// el archivo nuevo encima) el viejo figura como «(deleted)»: se usa la misma ruta, que ya apunta al nuevo.
pub fn exe_instalado() -> Result<PathBuf, String> {
    let enlace = std::fs::read_link("/proc/self/exe").map_err(|e| format!("relevo: no se pudo saber el ejecutable en marcha: {e}"))?;
    let texto = enlace.to_string_lossy().into_owned();
    let ruta = PathBuf::from(texto.strip_suffix(" (deleted)").unwrap_or(&texto));
    if !ruta.is_file() {
        return Err(format!("relevo: el binario {} no existe (¿se borró sin instalar el nuevo?)", ruta.display()));
    }
    Ok(ruta)
}

/// `execve` de un descriptor abierto (`/proc/self/fd/<fd>`), sin pasar por `std::process::Command`: así, si falla, el
/// proceso no ha cambiado (`Command::exec` restablece SIGPIPE y la máscara de señales antes de intentarlo). Solo
/// vuelve si falla.
fn ejecutar_fd(ruta_fd: &str, args: &[OsString], extra_env: Option<(&str, &str)>) -> std::io::Error {
    let c = |b: &[u8]| CString::new(b.to_vec());
    let ruta = match c(ruta_fd.as_bytes()) {
        Ok(r) => r,
        Err(e) => return std::io::Error::other(e),
    };
    let mut argv: Vec<CString> = vec![c(b"dakd").unwrap_or_default()];
    for a in args {
        match c(a.as_bytes()) {
            Ok(x) => argv.push(x),
            Err(e) => return std::io::Error::other(e),
        }
    }
    let mut envp: Vec<CString> = std::env::vars_os().filter_map(|(k, v)| CString::new([k.as_bytes(), b"=", v.as_bytes()].concat()).ok()).collect();
    if let Some((k, v)) = extra_env {
        envp.retain(|e| !e.as_bytes().starts_with(format!("{k}=").as_bytes()));
        envp.extend(CString::new(format!("{k}={v}")));
    }
    let mut pa: Vec<*const libc::c_char> = argv.iter().map(|x| x.as_ptr()).collect();
    pa.push(std::ptr::null());
    let mut pe: Vec<*const libc::c_char> = envp.iter().map(|x| x.as_ptr()).collect();
    pe.push(std::ptr::null());
    // SAFETY: punteros a cadenas C válidas y terminadas en NULL, vivas durante la llamada.
    unsafe { libc::execve(ruta.as_ptr(), pa.as_ptr(), pe.as_ptr()) };
    std::io::Error::last_os_error()
}

/// Ejecuta `<binario> --comprobar-relevo` (desde su descriptor abierto) con el volcado por la entrada estándar y los
/// descriptores heredables abiertos. `Ok(Some(motivo))` si el binario nuevo irá a modo rescate; `Err` si no pasa la
/// comprobación (no se hace el `execve`).
fn comprobar_binario(ruta_fd: &str, memfd: &OwnedFd) -> Result<Option<String>, String> {
    // Se abre por /proc: un descriptor nuevo con su propio desplazamiento, desde el principio.
    let entrada = File::open(format!("/proc/self/fd/{}", memfd.as_raw_fd())).map_err(|e| format!("relevo: no se pudo reabrir el volcado: {e}"))?;
    let hijo = Command::new(ruta_fd)
        .arg0("dakd")
        .arg("--comprobar-relevo")
        .stdin(Stdio::from(entrada))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("relevo: no se pudo ejecutar el binario nuevo: {e}"))?;
    let pid = hijo.id() as i32;
    let (tx, rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(hijo.wait_with_output());
    });
    let salida = match rx.recv_timeout(LIMITE_COMPROBAR) {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => return Err(format!("relevo: la comprobación del binario nuevo falló: {e}")),
        Err(_) => {
            // SAFETY: señal a un proceso hijo nuestro que no terminó a tiempo.
            unsafe { libc::kill(pid, libc::SIGKILL) };
            return Err("relevo: el binario nuevo no terminó su comprobación a tiempo".to_string());
        }
    };
    if !salida.status.success() {
        let causa = String::from_utf8_lossy(&salida.stderr).trim().to_string();
        return Err(format!("relevo: el binario nuevo no pasa la comprobación ({}): {causa}", salida.status));
    }
    let dicho = String::from_utf8_lossy(&salida.stdout);
    Ok(dicho.trim().strip_prefix("rescate: ").map(String::from))
}

/// Suelta `EN_CURSO` al terminar (también si falla).
struct Libera;
impl Drop for Libera {
    fn drop(&mut self) {
        EN_CURSO.store(false, Ordering::SeqCst);
    }
}

/// Hace el relevo: si todo va bien no vuelve (el proceso pasa a ser el binario nuevo). Si vuelve, es con el
/// motivo del fallo y el demonio sigue como estaba. `args`: los argumentos de arranque (sin `--heredar`).
pub fn relevar(hub: &Arc<Hub>, almacen: &Compartido, log: &Registro, args: &[OsString]) -> Result<Infallible, String> {
    if EN_CURSO.swap(true, Ordering::SeqCst) {
        return Err("relevo: ya hay uno en curso".to_string());
    }
    let _libera = Libera;
    // Una limpieza de espacio en curso lanza un limpiador externo que no puede quedar a medias: se rechaza (antes de avisar a la ventana).
    // (Gancho de pruebas, solo en depuración: se salta esta primera comprobación para probar la segunda, la del cerrojo.)
    if !gancho("SIN_COMPROBACION_TEMPRANA_LIMPIEZA") {
        crate::espacio::puede_relevar()?;
    }
    let exe = exe_instalado()?;
    // El binario nuevo se abre UNA vez: se comprueba y se ejecuta ESE inodo, aunque el archivo se reemplace en medio.
    let binario = File::open(&exe).map_err(|e| format!("relevo: no se pudo abrir {}: {e}", exe.display()))?;
    // La red de vuelta atrás: nuestro propio ejecutable (sigue siendo el inodo viejo aunque lo hayan reemplazado).
    let anterior = File::open("/proc/self/exe").map_err(|e| format!("relevo: no se pudo abrir el ejecutable en marcha: {e}"))?;
    let inicio = Instant::now();
    // 1. La ventana, avisada; su entrada se sigue leyendo hasta que acuse (o 1 s).
    let avisada = hub.avisar_relevo_y_esperar_acuse(LIMITE_ACUSE);
    let cancelar = |m: String| -> Result<Infallible, String> {
        if avisada {
            hub.avisar_relevo(RELEVO_CANCELADO);
        }
        log.escribir(&format!("relevo cancelado: {m}"));
        Err(m)
    };
    // 2. Desde aquí ningún lector tiene bytes sin anotar (la puerta), nadie escribe en los paneles, toca el almacén ni
    //    lanza hijos con los descriptores abiertos.
    let puerta = PUERTA.write().unwrap_or_else(|e| e.into_inner());
    let mut paneles = hub.bloquear_paneles();
    let _lanzamientos = crate::lanzar::detener_lanzamientos();
    // Con los lanzamientos detenidos nadie puede crear un limpiador nuevo: si hay una limpieza en curso, se cancela aquí.
    if let Err(m) = crate::espacio::puede_relevar() {
        return cancelar(m);
    }
    let vp = match paneles.volcar(&puerta) {
        Ok(v) => v,
        Err(m) => return cancelar(m),
    };
    let alm = almacen.lock().unwrap_or_else(|e| e.into_inner());
    let resto = Resto { epoca: epoca(), paneles: vp.restos, sondeos: crate::comando::en_curso(), almacen: alm.volcar() };
    let escucha: Vec<Escucha> = hub.escuchas().into_iter().map(|(tipo, fd)| Escucha { tipo, fd }).collect();
    let minimo = Minimo { version: VERSION_FORMATO, relevos: relevos(), siguiente_panel: vp.siguiente, escucha, paneles: vp.minimos };
    let bytes = codificar(&minimo, &resto, &vp.blobs);
    drop(resto);
    drop(alm);

    let abortar = |paneles: &mut crate::paneles::Paneles, m: String| -> Result<Infallible, String> {
        paneles.descongelar();
        cancelar(m)
    };
    let memfd = match crear_memfd(&bytes) {
        Ok(f) => f,
        Err(e) => return abortar(&mut paneles, format!("relevo: no se pudo crear el volcado en memoria: {e}")),
    };
    drop(bytes);
    // Lo que hereda el binario nuevo (y ya el comprobador, que valida los descriptores de verdad) pierde `FD_CLOEXEC`.
    let con_cloexec: Vec<RawFd> = minimo.paneles.iter().map(|p| p.fd).chain(minimo.escucha.iter().map(|e| e.fd)).chain([memfd.as_raw_fd()]).collect();
    let (fd_binario, fd_anterior) = (binario.as_raw_fd(), anterior.as_raw_fd());
    con_cloexec.iter().chain([&fd_binario, &fd_anterior]).for_each(|&fd| cloexec(fd, false));
    let restaurar = || {
        con_cloexec.iter().for_each(|&fd| cloexec(fd, true));
        // El ejecutable nuevo o `exec` de la biblioteca pueden haber tocado las señales: SIGPIPE se ignora desde siempre.
        // SAFETY: cambia la disposición de una señal del propio proceso.
        unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
    };
    let ruta_binario = format!("/proc/self/fd/{fd_binario}");
    let rescate = match comprobar_binario(&ruta_binario, &memfd) {
        Ok(r) => r,
        Err(m) => {
            restaurar();
            return abortar(&mut paneles, m);
        }
    };
    log.escribir(&format!(
        "relevo: {} paneles vivos, volcado listo en {} ms; ejecutando {}{}",
        minimo.paneles.len(),
        inicio.elapsed().as_millis(),
        exe.display(),
        rescate.as_ref().map(|m| format!(" (el nuevo irá a modo rescate: {m})")).unwrap_or_default()
    ));
    let mut argumentos: Vec<OsString> = args.to_vec();
    for (flag, fd) in [("--heredar", memfd.as_raw_fd()), ("--anterior", fd_anterior), ("--cerrar", fd_binario)] {
        argumentos.push(flag.into());
        argumentos.push(fd.to_string().into());
    }
    // Gancho de pruebas (solo compilaciones de depuración): hace fallar el `execve` real DESPUÉS de todo lo anterior.
    let destino = if cfg!(debug_assertions) && std::env::var_os("DAKD_PRUEBA_EXEC_FALLA").is_some() { "/proc/self/fd/999999".to_string() } else { ruta_binario };
    // Gancho de pruebas: alarga el tramo con los descriptores sin CLOEXEC (ahí un hijo nuevo los heredaría).
    if let Some(ms) = std::env::var("DAKD_PRUEBA_PAUSA_RELEVO").ok().filter(|_| cfg!(debug_assertions)).and_then(|v| v.parse::<u64>().ok()) {
        thread::sleep(Duration::from_millis(ms));
    }
    let error = ejecutar_fd(&destino, &argumentos, None);
    // `execve` solo vuelve si falló: todo queda como estaba.
    restaurar();
    abortar(&mut paneles, format!("relevo: no se pudo ejecutar {}: {error}", exe.display()))
}

// ---------------------------------------------------------------------------------------------------------
// Demonio nuevo: leer el volcado, heredar los sockets y, si el arranque falla, volver al anterior
// ---------------------------------------------------------------------------------------------------------

/// Lo heredado de un relevo: el volcado leído y los sockets de escucha que el demonio viejo dejó abiertos.
pub struct Heredado {
    pub volcado: Volcado,
    pub http: Option<TcpListener>,
    pub ventana: Option<UnixListener>,
    pub control: Option<UnixListener>,
}

/// ¿Está activo el gancho de pruebas `nombre` (`DAKD_PRUEBA_<nombre>`)? Solo en compilaciones de depuración y nunca en
/// un demonio al que se volvió tras un fallo (el gancho es para el binario «nuevo» de la prueba).
pub fn gancho(nombre: &str) -> bool {
    cfg!(debug_assertions) && !es_devuelto() && std::env::var_os(format!("DAKD_PRUEBA_{nombre}")).is_some()
}

/// Como `gancho`, pero solo dispara la primera vez que se pregunta en este proceso (el intento de rescate no vuelve a fallar).
pub fn gancho_una_vez(nombre: &str) -> bool {
    static USADO: AtomicBool = AtomicBool::new(false);
    gancho(nombre) && !USADO.swap(true, Ordering::SeqCst)
}

/// Lee el volcado del descriptor `fd` SIN cerrarlo (si el arranque falla hay que volver con el mismo volcado) y sin
/// tocar nada más: ningún descriptor cambia de dueño ni de indicadores.
pub fn leer_volcado(fd: RawFd) -> Result<Volcado, String> {
    // SAFETY: `--heredar` lo pasa el demonio anterior, que dejó ese descriptor abierto para nosotros; `ManuallyDrop`
    // evita cerrarlo.
    let mut f = std::mem::ManuallyDrop::new(unsafe { File::from_raw_fd(fd) });
    f.seek(SeekFrom::Start(0)).map_err(|e| format!("no se pudo leer el volcado: {e}"))?;
    let mut bytes = Vec::new();
    (&*f).take(1 << 30).read_to_end(&mut bytes).map_err(|e| format!("no se pudo leer el volcado: {e}"))?;
    let volcado = decodificar(&bytes)?;
    if gancho("PANICO_TRAS_DECODIFICAR") {
        panic!("gancho de prueba: pánico tras decodificar el volcado");
    }
    Ok(volcado)
}

/// Se hace cargo de los sockets de escucha del volcado. Los descriptores vuelven a ser `FD_CLOEXEC`: los hijos que lance
/// dakd no los heredan. El contador de relevos solo cambia al dar el arranque por bueno (`confirmar_heredado`).
pub fn adoptar(volcado: Volcado) -> Heredado {
    let mut h = Heredado { volcado, http: None, ventana: None, control: None };
    for e in h.volcado.minimo.escucha.clone() {
        cloexec(e.fd, true);
        // SAFETY: descriptores de escucha dejados abiertos por el demonio anterior; nadie más los posee.
        unsafe {
            match e.tipo {
                ESCUCHA_HTTP => h.http = Some(TcpListener::from_raw_fd(e.fd)),
                ESCUCHA_VENTANA => h.ventana = Some(UnixListener::from_raw_fd(e.fd)),
                ESCUCHA_CONTROL => h.control = Some(UnixListener::from_raw_fd(e.fd)),
                _ => {}
            }
        }
    }
    let nuevo = if es_devuelto() { h.volcado.minimo.relevos } else { h.volcado.minimo.relevos + 1 };
    RELEVOS_PENDIENTE.store(nuevo, Ordering::SeqCst);
    h
}

/// Copias (con `dup`) de los descriptores heredados que el arranque puede llegar a cerrar si falla (los `OwnedFd` de
/// un panel a medio construir, un oyente soltado al deshacer la pila): mantienen vivas las descripciones abiertas del
/// PTY y de los sockets y permiten devolverlas a su número original antes de volver al demonio anterior.
pub struct Reserva {
    pares: Vec<(RawFd, RawFd)>,
}

/// Búfer estático con `DAKD_RESTAURAR=orig:copia,orig:copia,...` (y NUL) para el entorno del `execve` de vuelta: el
/// manejador de señales lo pasa tal cual (no asigna). Lo escribe `Reserva::de`, antes de que haga falta.
struct Tampon(std::cell::UnsafeCell<[u8; 16 * 1024]>);
// SAFETY: se escribe una vez (en el arranque protegido, antes de poder fallar) y solo se lee después.
unsafe impl Sync for Tampon {}
static RESTAURAR: Tampon = Tampon(std::cell::UnsafeCell::new([0u8; 16 * 1024]));

/// Escribe en el búfer estático `DAKD_RESTAURAR=<pares>` (terminado en NUL).
fn escribir_restaurar(pares: &[(RawFd, RawFd)]) {
    let texto = format!("DAKD_RESTAURAR={}", texto_pares(pares));
    let bytes = texto.as_bytes();
    let n = bytes.len().min(16 * 1024 - 1);
    // SAFETY: único escritor (el arranque protegido, antes de armar fallos); el manejador solo lee.
    unsafe {
        let buf = &mut *RESTAURAR.0.get();
        buf[..n].copy_from_slice(&bytes[..n]);
        buf[n] = 0;
    }
}

/// `orig:copia,orig:copia,...`
fn texto_pares(pares: &[(RawFd, RawFd)]) -> String {
    pares.iter().map(|(o, c)| format!("{o}:{c}")).collect::<Vec<_>>().join(",")
}

/// Al principio de `main` en un demonio al que se volvió tras un fallo: devuelve cada descriptor a su número desde su copia
/// de reserva (que el proceso fallido dejó abiertas y sin `CLOEXEC`) y cierra las copias. Se hace aquí, ya en el proceso
/// nuevo y de un solo hilo, y no antes del `execve`: allí otros hilos del proceso fallido aún abren y cierran descriptores
/// y uno de ellos podía cerrar un número recién restaurado (pasó: el demonio devuelto se quedaba sin su socket HTTP).
pub fn restaurar_de_entorno() {
    let Ok(v) = std::env::var("DAKD_RESTAURAR") else { return };
    std::env::remove_var("DAKD_RESTAURAR");
    for par in v.split(',').filter(|p| !p.is_empty()) {
        let Some((o, c)) = par.split_once(':').and_then(|(o, c)| Some((o.parse::<RawFd>().ok()?, c.parse::<RawFd>().ok()?))) else { continue };
        if o != c {
            // SAFETY: `dup2` y `close` entre descriptores heredados para esto.
            unsafe {
                libc::dup2(c, o);
                libc::close(c);
            }
        }
        cloexec(o, false);
    }
}

impl Reserva {
    pub fn de(v: &Volcado) -> Reserva {
        let originales = v.minimo.paneles.iter().map(|p| p.fd).chain(v.minimo.escucha.iter().map(|e| e.fd));
        let pares: Vec<(RawFd, RawFd)> = originales
            .filter_map(|fd| {
                // SAFETY: duplica un descriptor abierto; la copia (CLOEXEC) es nuestra.
                let c = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
                (c >= 0).then_some((fd, c))
            })
            .collect();
        // El manejador de señales (ver `armar_senales`) restaura estos mismos pares sin asignar memoria.
        for (i, &(o, c)) in pares.iter().enumerate().take(MAX_PARES) {
            PAR_ORIGINAL[i].store(o, Ordering::SeqCst);
            PAR_COPIA[i].store(c, Ordering::SeqCst);
        }
        PARES.store(pares.len().min(MAX_PARES), Ordering::SeqCst);
        escribir_restaurar(&pares);
        Reserva { pares }
    }

    /// Cada descriptor original vuelve a existir (aunque se hubiera cerrado) y sin `FD_CLOEXEC`, listo para heredarse.
    pub fn restaurar(&self) {
        for &(original, copia) in &self.pares {
            // SAFETY: `dup2` entre descriptores nuestros.
            unsafe { libc::dup2(copia, original) };
            cloexec(original, false);
        }
    }

    /// El arranque salió bien: las copias ya no hacen falta.
    pub fn soltar(self) {
        PARES.store(0, Ordering::SeqCst);
        for (_, copia) in self.pares {
            // SAFETY: cierra una copia que abrimos nosotros.
            unsafe { libc::close(copia) };
        }
    }
}

// ---------------------------------------------------------------------------------------------------------
// Red de vuelta atrás ante señales fatales durante el arranque heredado
// ---------------------------------------------------------------------------------------------------------

const MAX_PARES: usize = 1024;
static PARES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static PAR_ORIGINAL: [std::sync::atomic::AtomicI32; MAX_PARES] = [const { std::sync::atomic::AtomicI32::new(-1) }; MAX_PARES];
static PAR_COPIA: [std::sync::atomic::AtomicI32; MAX_PARES] = [const { std::sync::atomic::AtomicI32::new(-1) }; MAX_PARES];

/// Todo lo que el manejador necesita para hacer `execve` del anterior, preparado de antemano (el manejador no asigna).
struct RedSenales {
    ruta: CString,
    _argv: Vec<CString>,
    argv: Vec<*const libc::c_char>,
    _envp: Vec<CString>,
    envp: Vec<*const libc::c_char>,
    memfd: RawFd,
    previas: Vec<(libc::c_int, libc::sigaction)>,
}

static RED: std::sync::atomic::AtomicPtr<RedSenales> = std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());
/// La misma red con el motivo del vigilante (SIGALRM): el arranque del nuevo no terminó a tiempo.
static RED_ALARMA: std::sync::atomic::AtomicPtr<RedSenales> = std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());
const SENALES_FATALES: [libc::c_int; 6] = [libc::SIGSEGV, libc::SIGABRT, libc::SIGBUS, libc::SIGILL, libc::SIGFPE, libc::SIGALRM];

/// Manejador de SIGSEGV/SIGABRT/SIGBUS/SIGILL/SIGFPE durante el arranque heredado. Solo llamadas seguras en señal:
/// quita `FD_CLOEXEC` al volcado y a las copias de reserva de los descriptores y hace `execve` del demonio anterior con el
/// mismo volcado (y `DAKD_RESTAURAR` con los pares). Si no puede, sale con 71 (el modo rescate ya no es posible).
extern "C" fn manejador_senal(sig: libc::c_int) {
    // SAFETY: `alarm` y `pthread_sigmask` son seguras en señal. El temporizador y la máscara sobreviven al `execve`: sin
    // esto el demonio devuelto recibiría un SIGALRM tardío y nacería con la señal bloqueada.
    unsafe {
        libc::alarm(0);
        let mut vacia: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut vacia);
        libc::pthread_sigmask(libc::SIG_SETMASK, &vacia, std::ptr::null_mut());
    }
    let p = if sig == libc::SIGALRM { RED_ALARMA.load(Ordering::SeqCst) } else { RED.load(Ordering::SeqCst) };
    if p.is_null() {
        // SAFETY: salida inmediata, segura en señal.
        unsafe { libc::_exit(70) };
    }
    // SAFETY: `RED` apunta a datos que nunca se liberan mientras el manejador está armado; solo se leen.
    let red = unsafe { &*p };
    for i in 0..PARES.load(Ordering::SeqCst).min(MAX_PARES) {
        // Las copias de reserva sobreviven al `execve` (el demonio devuelto restaura de ellas los números originales: ver
        // `restaurar_de_entorno`; hacerlo aquí chocaría con los demás hilos del proceso, que siguen vivos).
        let c = PAR_COPIA[i].load(Ordering::SeqCst);
        if c >= 0 {
            // SAFETY: `fcntl` es segura en señal.
            unsafe { libc::fcntl(c, libc::F_SETFD, 0) };
        }
    }
    // SAFETY: ídem; `execve` con punteros a cadenas preparadas y terminadas en NULL.
    unsafe {
        libc::fcntl(red.memfd, libc::F_SETFD, 0);
        libc::execve(red.ruta.as_ptr(), red.argv.as_ptr(), red.envp.as_ptr());
        libc::_exit(71);
    }
}

/// Prepara los argumentos y el entorno del `execve` de vuelta (sin los ganchos de prueba) y los guarda para el manejador.
fn preparar_red(args: &[OsString], memfd: RawFd, anterior: RawFd, cerrar: &[RawFd], motivo: &str) -> Option<Box<RedSenales>> {
    let c = |b: &[u8]| CString::new(b.to_vec()).ok();
    let mut a: Vec<OsString> = args.to_vec();
    for (flag, v) in [("--heredar", memfd.to_string()), ("--devuelto", motivo.to_string())] {
        a.push(flag.into());
        a.push(v.into());
    }
    for fd in cerrar {
        a.push("--cerrar".into());
        a.push(fd.to_string().into());
    }
    let mut argv = vec![c(b"dakd")?];
    for x in &a {
        argv.push(c(x.as_bytes())?);
    }
    let envp: Vec<CString> = std::env::vars_os()
        .filter(|(k, _)| (!k.to_string_lossy().starts_with("DAKD_PRUEBA_") || k == "DAKD_PRUEBA_EXEC_FALLA") && k != "DAKD_RESTAURAR")
        .filter_map(|(k, v)| CString::new([k.as_bytes(), b"=", v.as_bytes()].concat()).ok())
        .collect();
    let mut pa: Vec<*const libc::c_char> = argv.iter().map(|x| x.as_ptr()).collect();
    pa.push(std::ptr::null());
    let mut pe: Vec<*const libc::c_char> = envp.iter().map(|x| x.as_ptr()).collect();
    escribir_restaurar(&[]);
    pe.push(RESTAURAR.0.get() as *const libc::c_char);
    pe.push(std::ptr::null());
    Some(Box::new(RedSenales { ruta: c(format!("/proc/self/fd/{anterior}").as_bytes())?, _argv: argv, argv: pa, _envp: envp, envp: pe, memfd, previas: Vec::new() }))
}

/// Arma la red: desde ahora, una señal fatal en cualquier hilo vuelve al demonio anterior con el mismo volcado. Se
/// desarma con `desarmar_senales` al dar el arranque por bueno; después, un fallo mata al demonio como siempre.
pub fn armar_senales(args: &[OsString], memfd: RawFd, anterior: RawFd, cerrar: &[RawFd]) {
    let Some(mut red) = preparar_red(args, memfd, anterior, cerrar, "el demonio nuevo recibió una señal fatal (SIGSEGV, SIGABRT, SIGBUS, SIGILL o SIGFPE) al arrancar") else { return };
    let alarma = preparar_red(args, memfd, anterior, cerrar, "el nuevo no arrancó a tiempo");
    for &sig in &SENALES_FATALES {
        // SAFETY: `sigaction` con una estructura inicializada a cero y un manejador `extern "C"` válido.
        unsafe {
            let mut nueva: libc::sigaction = std::mem::zeroed();
            nueva.sa_sigaction = manejador_senal as *const () as usize;
            nueva.sa_flags = libc::SA_ONSTACK;
            libc::sigemptyset(&mut nueva.sa_mask);
            let mut previa: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(sig, &nueva, &mut previa) == 0 {
                red.previas.push((sig, previa));
            }
        }
    }
    RED.store(Box::into_raw(red), Ordering::SeqCst);
    if let Some(a) = alarma {
        RED_ALARMA.store(Box::into_raw(a), Ordering::SeqCst);
    }
    // El vigilante de cuelgue: si el arranque no se da por bueno en N segundos, SIGALRM y la misma vuelta atrás.
    // SAFETY: programa un temporizador del proceso.
    unsafe { libc::alarm(segundos_vigilante()) };
}

/// Desarma la red de señales y restablece los manejadores anteriores (los de Rust).
pub fn desarmar_senales() {
    // SAFETY: cancela el temporizador del vigilante.
    unsafe { libc::alarm(0) };
    RED_ALARMA.store(std::ptr::null_mut(), Ordering::SeqCst);
    let p = RED.swap(std::ptr::null_mut(), Ordering::SeqCst);
    if p.is_null() {
        return;
    }
    // SAFETY: `p` salió de `Box::into_raw` en `armar_senales` y ya nadie lo ve (el manejador lee `RED`, ahora nulo; se
    // deja la memoria sin liberar por si un manejador ya la estaba leyendo).
    let red = unsafe { &*p };
    for (sig, previa) in &red.previas {
        // SAFETY: restablece la acción guardada.
        unsafe { libc::sigaction(*sig, previa, std::ptr::null_mut()) };
    }
}

/// Garantiza una pila alternativa en ESTE hilo (un desbordamiento de pila no deja pila donde ejecutar el manejador).
pub fn asegurar_pila_alternativa() {
    // SAFETY: consulta e instala una pila alternativa propia del hilo (se deja sin liberar: dura lo que el hilo).
    unsafe {
        let mut actual: libc::stack_t = std::mem::zeroed();
        if libc::sigaltstack(std::ptr::null(), &mut actual) == 0 && actual.ss_flags & libc::SS_DISABLE == 0 {
            return; // ya tiene (Rust instala una por hilo)
        }
        let tam = 256 * 1024;
        let memoria = Box::leak(vec![0u8; tam].into_boxed_slice());
        let nueva = libc::stack_t { ss_sp: memoria.as_mut_ptr().cast(), ss_flags: 0, ss_size: tam };
        libc::sigaltstack(&nueva, std::ptr::null_mut());
    }
}

/// Vuelve al demonio anterior con el MISMO volcado: `execve` de su descriptor (`--anterior`) con `--heredar <fd>
/// --devuelto <motivo>`. Solo vuelve si no se puede (entonces toca el modo rescate).
pub fn volver_al_anterior(args: &[OsString], memfd: RawFd, anterior: RawFd, cerrar: &[RawFd], motivo: &str, reserva: Option<&Reserva>) -> std::io::Error {
    cloexec(memfd, false);
    // El gancho de pruebas del pánico no debe acompañar al demonio anterior (se queda en su entorno para siempre).
    #[cfg(debug_assertions)]
    for gancho in ["PANICO_AL_HEREDAR", "PANICO_TRAS_DECODIFICAR", "ABORT_AL_HEREDAR", "DESBORDE_AL_HEREDAR", "PANICO_TRAS_SONDEOS", "CUELGA_AL_HEREDAR", "PAUSA_ARRANQUE", "ARRANQUE_S"] {
        std::env::remove_var(format!("DAKD_PRUEBA_{gancho}"));
    }
    let mut a: Vec<OsString> = args.to_vec();
    for (flag, v) in [("--heredar", memfd.to_string()), ("--devuelto", motivo.to_string())] {
        a.push(flag.into());
        a.push(v.into());
    }
    for fd in cloexec_fuera(cerrar) {
        a.push("--cerrar".into());
        a.push(fd.to_string().into());
    }
    // Las copias de reserva viajan al demonio devuelto (sin CLOEXEC), que restaura de ellas los descriptores originales.
    // SAFETY: cancela el temporizador del vigilante (sobreviviría al `execve`).
    unsafe { libc::alarm(0) };
    let pares = reserva.map(|r| r.pares.clone()).unwrap_or_default();
    pares.iter().for_each(|&(_, c)| cloexec(c, false));
    let restaurar = texto_pares(&pares);
    ejecutar_fd(&format!("/proc/self/fd/{anterior}"), &a, (!pares.is_empty()).then_some(("DAKD_RESTAURAR", restaurar.as_str())))
}

/// Los descriptores que se pasan en `--cerrar` siguen abiertos (sin CLOEXEC) hasta que alguien los cierre.
fn cloexec_fuera(fds: &[RawFd]) -> Vec<RawFd> {
    fds.iter().copied().filter(|&fd| unsafe { libc::fcntl(fd, libc::F_GETFD) } >= 0).collect()
}

/// Cierra descriptores que sobraron del relevo (el binario nuevo, el anterior, el volcado).
pub fn cerrar_fds(fds: &[RawFd]) {
    for &fd in fds {
        // SAFETY: descriptores heredados que nadie más usa (los pasó el demonio anterior para esto).
        unsafe { libc::close(fd) };
    }
}

/// Un hijo externo del demonio anterior (sondeo o editor). Una vez recogido (o que no es hijo nuestro) `false`.
fn recoger_si_termino(pid: i32) -> Option<bool> {
    let mut st = 0;
    // SAFETY: `waitpid` no bloqueante sobre un pid; solo recoge si es hijo nuestro y ya terminó.
    let r = unsafe { libc::waitpid(pid, &mut st, libc::WNOHANG) };
    if r == pid {
        Some(true) // recogido
    } else if r == 0 {
        Some(false) // sigue vivo
    } else {
        None // no es hijo nuestro (ECHILD): nada que hacer
    }
}

/// Pids de los hijos directos de este proceso (de todos sus hilos): `/proc/self/task/*/children`.
fn hijos_directos() -> Vec<i32> {
    let mut v = Vec::new();
    for t in std::fs::read_dir("/proc/self/task").into_iter().flatten().flatten() {
        let Ok(texto) = std::fs::read_to_string(t.path().join("children")) else { continue };
        v.extend(texto.split_whitespace().filter_map(|p| p.parse::<i32>().ok()));
    }
    v.sort();
    v.dedup();
    v
}

/// Tras volver al demonio anterior, el intento fallido pudo dejar hijos suyos (sondeos que lanzó antes de fallar): ahora son
/// hijos de este proceso y nadie los espera. Durante un minuto se recoge todo hijo que no sea de un panel, de un sondeo o
/// editor propio ni del volcado (esos tienen su dueño), y se mata al que dure más de 15 s (los sondeos tienen plazo).
pub fn arrancar_limpieza_de_devuelto(hub: Arc<Hub>, del_volcado: Vec<i32>, log: Arc<Registro>) {
    thread::spawn(move || {
        let fin = Instant::now() + Duration::from_secs(60);
        let mut vistos: std::collections::HashMap<i32, Instant> = std::collections::HashMap::new();
        let mut recogidos = 0;
        while Instant::now() < fin {
            // Con los lanzamientos detenidos no hay un hijo a medio registrar. Solo se enumeran los hijos y los sondeos propios
            // bajo ese cerrojo: `relevar` toma primero el de los paneles y luego este, así que aquí NO se puede pedir el de
            // los paneles con él tomado (interbloqueo). Los pids de los paneles se piden DESPUÉS de enumerar: un panel
            // recién abierto ya estará en su lista.
            let (hijos, mut propios) = {
                let _g = crate::lanzar::detener_lanzamientos();
                (hijos_directos(), crate::comando::en_curso().into_iter().map(|s| s.pid).collect::<Vec<i32>>())
            };
            propios.extend(hub.pids_de_paneles());
            for pid in hijos.into_iter().filter(|p| !propios.contains(p) && !del_volcado.contains(p)) {
                let desde = *vistos.entry(pid).or_insert_with(Instant::now);
                match recoger_si_termino(pid) {
                    Some(true) => {
                        recogidos += 1;
                        vistos.remove(&pid);
                    }
                    Some(false) if desde.elapsed() > Duration::from_secs(15) => {
                        // SAFETY: señal al grupo de un hijo nuestro que dura demasiado y no es de nadie.
                        unsafe { libc::kill(-pid, libc::SIGKILL) };
                        unsafe { libc::kill(pid, libc::SIGKILL) };
                    }
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(200));
        }
        if recogidos > 0 {
            log.escribir(&format!("relevo: recogidos {recogidos} hijos del intento fallido tras volver al anterior"));
        }
    });
}

/// Una pasada del segador: recoge los pids de `sondeos` que ya terminaron. Nunca toca otros hijos: los sondeos
/// nuevos tienen su propio `wait`. Devuelve cuántos recogió.
pub fn segar_ahora(sondeos: &[i32]) -> usize {
    sondeos.iter().filter(|&&p| recoger_si_termino(p) == Some(true)).count()
}

/// Tras heredar, un hilo por cada sondeo o editor que seguía en marcha en el demonio anterior: lo recoge cuando termine
/// (nadie más lo espera ya) y, si tenía plazo, lo mata a su plazo (el grupo entero: se lanzan con `process_group(0)`).
pub fn arrancar_segador(sondeos: Vec<Sondeo>, log: Arc<Registro>) {
    for s in sondeos {
        let log = log.clone();
        thread::spawn(move || {
            let vence = s.plazo_ms.map(|ms| Instant::now() + Duration::from_millis(ms));
            loop {
                match recoger_si_termino(s.pid) {
                    Some(true) | None => return,
                    Some(false) => {}
                }
                if vence.is_some_and(|v| Instant::now() >= v) {
                    // SAFETY: señal al grupo de un hijo nuestro que pasó de su plazo (su pid no se reutiliza: sigue sin recoger).
                    unsafe { libc::kill(-s.pid, libc::SIGKILL) };
                    unsafe { libc::kill(s.pid, libc::SIGKILL) };
                    let mut st = 0;
                    unsafe { libc::waitpid(s.pid, &mut st, 0) };
                    log.escribir(&format!("relevo: el sondeo {} pasó de su plazo tras el relevo y se mató", s.pid));
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
        });
    }
}

// ---------------------------------------------------------------------------------------------------------
// Socket de control y cliente (`dakd relevar`)
// ---------------------------------------------------------------------------------------------------------

/// Atiende el socket de control: una línea `relevar` dispara el relevo. Si falla contesta `error: <causa>`; si
/// tiene éxito el `execve` cierra la conexión sin más (EOF).
pub fn arrancar_control(listener: UnixListener, hub: Arc<Hub>, almacen: Compartido, log: Arc<Registro>, args: Vec<OsString>) {
    hub.registrar_escucha(ESCUCHA_CONTROL, listener.as_raw_fd());
    let generacion = generacion();
    thread::spawn(move || {
        // No se atiende un relevo hasta que el arranque se dé por bueno; un hilo de un intento fallido sale sin cerrar la escucha.
        if !esperar_servicio(generacion) {
            std::mem::forget(listener);
            return;
        }
        for conn in listener.incoming() {
            let Ok(mut c) = conn else {
                thread::sleep(Duration::from_millis(50));
                continue;
            };
            let (hub, almacen, log, args) = (hub.clone(), almacen.clone(), log.clone(), args.clone());
            thread::spawn(move || {
                let _ = c.set_read_timeout(Some(Duration::from_secs(2)));
                let mut linea = [0u8; 32];
                let n = c.read(&mut linea).unwrap_or(0);
                if linea[..n].trim_ascii() == b"relevar" {
                    // Solo vuelve si el relevo falló.
                    let Err(e) = relevar(&hub, &almacen, &log, &args);
                    let _ = writeln!(c, "error: {e}");
                } else {
                    let _ = writeln!(c, "error: orden desconocida");
                }
            });
        }
    });
}

/// `dakd relevar`: pide el relevo al demonio en marcha y espera a que vuelva. Códigos: 0 hecho; `SALIDA_SIN_DEMONIO`
/// si no hay demonio; `SALIDA_DEMONIO_ANTIGUO` si el que corre no sabe relevar (no se toca); `SALIDA_RELEVO_FALLO`
/// si falló (el demonio viejo sigue como estaba, o se volvió a él); `SALIDA_VERSION_ANTERIOR` si el demonio se relevó
/// pero no corre la compilación de este binario (corre desde otra ruta o no cambió). Nada de éxito sin comprobar:
/// al final se pregunta al demonio qué compilación corre y se compara con la de este ejecutable.
pub fn cliente(puerto: u16, estado_dir: &std::path::Path) -> i32 {
    let salud = |t: Duration| crate::cliente::obtener(puerto, "/salud", t).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).filter(|v| v.get("pid").is_some() && v.get("version").is_some());
    let ruta_ctl = crate::socket::ruta_control(estado_dir);
    let Some(antes) = salud(Duration::from_secs(1)) else {
        // ¿Hay un demonio al que no se llega por HTTP, o es otro programa quien tiene el puerto, o no hay nada? El socket de
        // control del demonio acepta conexiones aunque el proceso esté detenido (la cola de escucha la mantiene el núcleo).
        let hay_demonio = UnixStream::connect(&ruta_ctl).is_ok();
        // Un demonio de una versión anterior (sin relevo) no tiene socket de control, pero sí el de la ventana.
        let hay_demonio_antiguo = !hay_demonio && UnixStream::connect(crate::socket::ruta(estado_dir)).is_ok();
        let alguien_en_el_puerto = std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], puerto)), Duration::from_millis(500)).is_ok();
        return if hay_demonio_antiguo {
            eprintln!("dakd: hay un demonio de una versión anterior que no responde (su socket de ventana acepta conexiones pero no contesta en el puerto {puerto}): ¿está detenido (SIGSTOP) o atascado? No se ha tocado ni matado; las sesiones siguen dentro. Reanúdalo (kill -CONT) o reinícialo y repite.");
            SALIDA_NO_RESPONDE
        } else if hay_demonio {
            eprintln!("dakd: hay un demonio en marcha (su socket {} acepta conexiones) pero no responde en el puerto {puerto}: ¿está detenido (SIGSTOP) o atascado? No se ha tocado ni matado; las sesiones siguen dentro. Reanúdalo (kill -CONT) o reinícialo y repite el relevo.", ruta_ctl.display());
            SALIDA_NO_RESPONDE
        } else if alguien_en_el_puerto {
            eprintln!("dakd: el puerto {puerto} lo tiene otro programa (no es dakd) y no hay demonio. Cambia el puerto en la configuración de dak o cierra ese programa.");
            SALIDA_PUERTO_AJENO
        } else {
            eprintln!("dakd: no hay un demonio en marcha en el puerto {puerto}");
            SALIDA_SIN_DEMONIO
        };
    };
    if antes.get("relevo").and_then(|v| v.as_bool()) != Some(true) {
        eprintln!("dakd: el demonio en marcha es antiguo y no sabe relevarse");
        return SALIDA_DEMONIO_ANTIGUO;
    }
    let (pid, relevos_antes) = (antes["pid"].as_u64().unwrap_or(0), antes["relevos"].as_u64().unwrap_or(0));
    // Fuera del corte: la compilación propia y la que corre el demonio ahora se calculan antes de pedir el relevo.
    let _ = compilacion_propia();
    let compilacion_antes = crate::cliente::obtener(puerto, "/compilacion", Duration::from_secs(10)).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    let pedido = ahora_ms();
    let ruta = ruta_ctl;
    if let Err(m) = crate::socket::comprobar_largo_ruta(&ruta) {
        eprintln!("dakd: {m}");
        return SALIDA_RELEVO_FALLO;
    }
    // El demonio acaba de arrancar o de relevarse: el socket de control puede tardar unos milisegundos en estar.
    let limite = Instant::now() + Duration::from_secs(1);
    let mut c = loop {
        match UnixStream::connect(&ruta) {
            Ok(c) => break c,
            Err(e) if Instant::now() < limite => {
                let _ = e;
                thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                eprintln!("dakd: no se pudo hablar con el socket de control {}: {e}", ruta.display());
                return SALIDA_RELEVO_FALLO;
            }
        }
    };
    let _ = c.set_read_timeout(Some(LIMITE_VOLVER));
    if c.write_all(b"relevar\n").is_err() {
        eprintln!("dakd: no se pudo pedir el relevo");
        return SALIDA_RELEVO_FALLO;
    }
    let mut respuesta = String::new();
    let _ = c.read_to_string(&mut respuesta);
    // Con éxito el demonio cierra la conexión sin decir nada (el `execve`); un fallo llega como `error: ...`.
    let corte = Instant::now();
    if respuesta.starts_with("error") {
        eprintln!("dakd: {}", respuesta.trim());
        return SALIDA_RELEVO_FALLO;
    }
    while corte.elapsed() < LIMITE_VOLVER {
        if let Some(s) = salud(Duration::from_millis(500)) {
            // El demonio nuevo falló al arrancar y volvió al anterior (mismo pid, mismo contador de relevos).
            if let Some(ms) = s["devuelto"]["ms"].as_i64().filter(|&ms| ms >= pedido) {
                let _ = ms;
                eprintln!("dakd: relevo devuelto al anterior: {}", s["devuelto"]["motivo"].as_str().unwrap_or("sin detalle"));
                return SALIDA_RELEVO_FALLO;
            }
            if s["pid"].as_u64() == Some(pid) && s["relevos"].as_u64() == Some(relevos_antes + 1) {
                let corte_total = corte.elapsed();
                let despues = crate::cliente::obtener(puerto, "/compilacion", Duration::from_secs(10)).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
                let Some(despues) = despues else {
                    eprintln!("dakd: el demonio se relevó pero no dice qué compilación corre (¿no contesta a /compilacion?)");
                    return SALIDA_RELEVO_FALLO;
                };
                return verificar_compilacion(&despues, compilacion_antes.as_ref().and_then(|c| c["compilacion"].as_str()), pid, corte_total);
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    eprintln!("dakd: el demonio no volvió a contestar tras el relevo en {} s; mira dakd.log", LIMITE_VOLVER.as_secs());
    SALIDA_RELEVO_FALLO
}

/// El demonio relevado contesta: ¿corre la compilación de este binario? Si no, dice por qué sin disimular.
fn verificar_compilacion(despues: &serde_json::Value, antes: Option<&str>, pid: u64, corte: Duration) -> i32 {
    let (propia, exe_propio) = (compilacion_propia(), exe_en_marcha());
    let (corre, exe_demonio) = (despues["compilacion"].as_str().unwrap_or("?"), despues["exe"].as_str().unwrap_or("?"));
    if corre == propia {
        let nota = if antes == Some(corre) { "; ya corría esta compilación: sin cambios" } else { "" };
        println!("demonio relevado sin cerrar sesiones (pid {pid}, {} ms de corte, compilación {corre}{nota})", corte.as_millis());
        return 0;
    }
    if exe_demonio != exe_propio {
        eprintln!(
            "dakd: sigue la versión anterior porque el demonio corre desde {exe_demonio} (compilación {corre}) y esta instalación es {exe_propio} (compilación {propia}). Instala en esa ruta o reinicia el demonio."
        );
    } else {
        eprintln!("dakd: sigue la versión anterior porque tras el relevo el demonio corre la compilación {corre} y el binario instalado es la {propia}: el relevo no cambió de binario.");
    }
    SALIDA_VERSION_ANTERIOR
}

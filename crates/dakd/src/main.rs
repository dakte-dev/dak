//! Binario del demonio: `dakd [--config <ruta>] [--puerto <n>] [--estado-dir <dir>]`.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use dakd::{config, puente, registro, relevo, servidor, socket};

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

/// ¿Responde un `dakd` en ese puerto?
fn responde_salud(puerto: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], puerto));
    let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_secs(1)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(1)));
    if s.write_all(format!("GET /salud HTTP/1.0\r\nHost: 127.0.0.1:{puerto}\r\n\r\n").as_bytes()).is_err() {
        return false;
    }
    let mut r = String::new();
    let _ = s.read_to_string(&mut r);
    r.starts_with("HTTP/1.") && r.contains(" 200") && r.contains("\"pid\"") && r.contains("\"version\"")
}

fn main() {
    // Un demonio al que se volvió tras un fallo del nuevo recupera lo primero sus descriptores (ver `restaurar_de_entorno`).
    relevo::restaurar_de_entorno();
    // Máscara de señales vacía y sin temporizadores heredados (un `alarm` y una máscara sobreviven al `execve`).
    relevo::limpiar_mascara();
    // SAFETY: cancela un temporizador heredado.
    unsafe { libc::alarm(0) };
    // Las lecturas de imágenes piden bloques de hasta 8 MB. Con el umbral dinámico de glibc, tras
    // liberar uno el siguiente sale del montón y el RSS ya no baja (medido: de 4 a 19 MB tras
    // repetir una lectura de 8 MB). Con el umbral fijo, los bloques grandes van a mmap y vuelven al
    // sistema al liberarse.
    // SAFETY: `mallopt` solo ajusta parámetros del asignador; se llama antes de crear hilos.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 256 * 1024);
    }
    if std::env::args().nth(1).as_deref() == Some("puente") {
        std::process::exit(puente::correr());
    }
    if std::env::args().nth(1).as_deref() == Some("--comprobar-relevo") {
        std::process::exit(relevo::comprobar_stdin());
    }
    if std::env::args().nth(1).as_deref() == Some("--compilacion") {
        println!("{}", relevo::compilacion_propia());
        return;
    }
    // `dakd relevar [flags]` es un cliente; `dakd [flags] [--heredar <fd> ...]` es el demonio (lo que sigue a `--heredar`
    // solo lo pone un demonio viejo al reemplazarse por este binario).
    let mut args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let es_relevar = args.first().is_some_and(|a| a == "relevar");
    if es_relevar {
        args.remove(0);
    }
    let mut heredar_fd: Option<i32> = None;
    let mut anterior_fd: Option<i32> = None;
    let mut cerrar_fds: Vec<i32> = Vec::new();
    let mut devuelto: Option<String> = None;
    // Banderas del relevo, con valor: se quitan de `args` (los argumentos de arranque que se pasarán al siguiente relevo).
    for (bandera, es_fd) in [("--heredar", true), ("--anterior", true), ("--cerrar", true), ("--devuelto", false)] {
        while let Some(i) = args.iter().position(|a| a == bandera) {
            let valor = args.get(i + 1).map(|v| v.to_string_lossy().into_owned());
            match (bandera, valor) {
                ("--devuelto", Some(v)) => devuelto = Some(v),
                (_, Some(v)) if es_fd => match v.parse::<i32>() {
                    Ok(fd) => match bandera {
                        "--heredar" => heredar_fd = Some(fd),
                        "--anterior" => anterior_fd = Some(fd),
                        _ => cerrar_fds.push(fd),
                    },
                    Err(_) => {
                        eprintln!("dakd: {bandera} necesita un descriptor");
                        std::process::exit(2);
                    }
                },
                _ => {
                    eprintln!("dakd: {bandera} necesita un valor");
                    std::process::exit(2);
                }
            }
            args.drain(i..i + 2);
        }
    }
    let mut ruta_config = home().join(".config/dak/config.toml");
    let mut puerto: Option<u16> = None;
    let mut estado_dir = std::env::var_os("DAK_ESTADO_DIR").map(PathBuf::from);
    let mut it = args.iter().map(|a| a.to_string_lossy().into_owned());
    while let Some(a) = it.next() {
        let valor = it.next();
        match (a.as_str(), valor) {
            ("--config", Some(v)) => ruta_config = v.into(),
            ("--puerto", Some(v)) => match v.parse() {
                Ok(p) => puerto = Some(p),
                Err(_) => {
                    eprintln!("dakd: puerto inválido: {v}");
                    std::process::exit(2);
                }
            },
            ("--estado-dir", Some(v)) => estado_dir = Some(v.into()),
            _ => {
                eprintln!("uso: dakd [--config <ruta>] [--puerto <n>] [--estado-dir <dir>]\n     dakd relevar [mismos flags]");
                std::process::exit(2);
            }
        }
    }
    let mut cfg = config::cargar(&ruta_config);
    if let Some(p) = puerto {
        cfg.puerto = p;
    }
    let dir = estado_dir.unwrap_or_else(|| home().join(".local/state/dak"));
    if es_relevar {
        std::process::exit(relevo::cliente(cfg.puerto, &dir));
    }
    // Desde aquí hasta dar el arranque por bueno, una señal fatal o un pánico vuelven al demonio anterior (red de vuelta
    // atrás): se arma ya, antes de tocar nada, y cubre también este hilo principal.
    if let (Some(_), Some(a), None) = (heredar_fd, anterior_fd, &devuelto) {
        relevo::armar_senales(&args, heredar_fd.unwrap_or(-1), a, &cerrar_fds);
    }
    let seguro = std::panic::AssertUnwindSafe(|| cuerpo(cfg, dir, args.clone(), heredar_fd, anterior_fd, &cerrar_fds, devuelto.clone()));
    if let Err(p) = std::panic::catch_unwind(seguro) {
        // Un pánico en el hilo principal antes (o fuera) de la zona protegida de `arrancar_heredado`.
        let motivo = format!("el demonio nuevo entró en pánico al arrancar: {}", texto_de_panico(&*p));
        eprintln!("dakd: {motivo}");
        if let (Some(fd), Some(a), None) = (heredar_fd, anterior_fd, &devuelto) {
            let e = relevo::volver_al_anterior(&args, fd, a, &cerrar_fds, &motivo, None);
            eprintln!("dakd: no se pudo volver al anterior: {e}");
        }
        std::process::exit(1);
    }
    loop {
        std::thread::park();
    }
}

fn texto_de_panico(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_else(|| "sin detalle".to_string())
}

/// Arranque del demonio (normal o heredado). Vuelve cuando el demonio ya sirve.
fn cuerpo(cfg: config::Config, dir: PathBuf, args: Vec<std::ffi::OsString>, heredar_fd: Option<i32>, anterior_fd: Option<i32>, cerrar_fds: &[i32], devuelto: Option<String>) {
    let log = Arc::new(registro::Registro::new(&dir, registro::TOPE));
    if let Some(m) = &devuelto {
        relevo::marcar_devuelto(m.clone());
        log.escribir(&format!("relevo: devuelto al anterior: {m}"));
    }
    let ctx = Contexto { cfg, dir, log, args };
    match heredar_fd {
        None => {
            let hub = socket::Hub::new();
            if let Err(e) = servir(&ctx, &hub, None) {
                ctx.log.escribir(&e);
                eprintln!("dakd: {e}");
                std::process::exit(1);
            }
        }
        Some(fd) => arrancar_heredado(&ctx, fd, anterior_fd, cerrar_fds),
    }
}

/// Lo que hace falta para servir, común al arranque normal y al heredado.
struct Contexto {
    cfg: config::Config,
    dir: PathBuf,
    log: Arc<registro::Registro>,
    args: Vec<std::ffi::OsString>,
}

/// Arranque tras un relevo, con red de seguridad. TODO lo que puede fallar (leer y decodificar el volcado, la copia de
/// reserva de los descriptores, reconstruir paneles y almacén, levantar hilos y escucha) corre en un hilo aparte: un
/// pánico o un error no mata el proceso, y una señal fatal la atiende el manejador armado en `main` (con pila
/// alternativa). Hasta darlo por bueno no se cierra el volcado ni se consume nada irrecuperable (los paneles heredados no
/// leen su PTY ni escriben en él, y los descriptores tienen copia de reserva). Si falla: vuelta atrás con `execve` del
/// demonio anterior y el mismo volcado (`--devuelto`); si eso tampoco se puede, modo rescate (paneles sin historial).
fn arrancar_heredado(ctx: &Contexto, memfd: i32, anterior: Option<i32>, cerrar: &[i32]) {
    use std::sync::atomic::Ordering;
    use std::sync::Mutex;
    if let Some(a) = anterior {
        relevo::cloexec(a, true); // los hijos de este demonio no deben heredar el ejecutable anterior
    }
    let mut rescate_forzado = false;
    // Los intentos fallidos conservan su hub (y sus hilos) vivos: soltarlos cerraría PTY y mataría hijos.
    let mut viejos: Vec<Arc<socket::Hub>> = Vec::new();
    loop {
        let hub = socket::Hub::new();
        viejos.push(hub.clone());
        let reserva: Arc<Mutex<Option<relevo::Reserva>>> = Arc::new(Mutex::new(None));
        dakd::paneles::CONSERVAR_AL_CAER.store(true, Ordering::SeqCst);
        relevo::retener_servicio();
        let (c2, h2, r2) = (Contexto { cfg: ctx.cfg.clone(), dir: ctx.dir.clone(), log: ctx.log.clone(), args: ctx.args.clone() }, hub.clone(), reserva.clone());
        let hilo = std::thread::Builder::new().name("arranque-heredado".into()).spawn(move || -> Result<(), String> {
            relevo::asegurar_pila_alternativa();
            let mut volcado = relevo::leer_volcado(memfd)?;
            if rescate_forzado {
                volcado.resto = None;
                volcado.rescate = Some("el arranque con el volcado entero falló".to_string());
            }
            *r2.lock().unwrap_or_else(|e| e.into_inner()) = Some(relevo::Reserva::de(&volcado));
            servir(&c2, &h2, Some(relevo::adoptar(volcado)))
        });
        let fallo: String = match hilo.map_err(|e| e.to_string()).map(|t| t.join()) {
            Ok(Ok(Ok(()))) => {
                // Arranque dado por bueno: se desarma la red y se suelta lo que servía para volver.
                relevo::desarmar_senales();
                dakd::paneles::CONSERVAR_AL_CAER.store(false, Ordering::SeqCst);
                hub.liberar_paneles();
                relevo::confirmar_heredado();
                // Ahora sí: se aceptan ventanas, hooks y relevos.
                relevo::liberar_servicio();
                if let Some(r) = reserva.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    r.soltar();
                }
                let mut fds = vec![memfd];
                fds.extend(anterior);
                fds.extend_from_slice(cerrar);
                relevo::cerrar_fds(&fds);
                std::mem::forget(viejos);
                return;
            }
            Ok(Ok(Err(e))) => e,
            Ok(Err(p)) => format!("pánico: {}", texto_de_panico(&*p)),
            Err(e) => format!("no se pudo crear el hilo de arranque: {e}"),
        };
        ctx.log.escribir(&format!("relevo: el arranque heredado falló: {fallo}"));
        eprintln!("dakd: el arranque heredado falló: {fallo}");
        let reserva_actual = reserva.lock().unwrap_or_else(|e| e.into_inner()).take();
        if !rescate_forzado {
            if let (Some(a), false, false) = (anterior, relevo::es_devuelto(), relevo::gancho("SIN_VUELTA_ATRAS")) {
                ctx.log.escribir("relevo: se vuelve al demonio anterior con el mismo volcado");
                let motivo = format!("el demonio nuevo no pudo arrancar ({fallo})");
                let e = relevo::volver_al_anterior(&ctx.args, memfd, a, cerrar, &motivo, reserva_actual.as_ref());
                ctx.log.escribir(&format!("relevo: no se pudo volver al anterior ({e}): modo rescate"));
            }
        }
        // Sin vuelta atrás posible: los descriptores vuelven a su número en este mismo proceso (modo rescate).
        if let Some(r) = reserva_actual.as_ref() {
            r.restaurar();
        }
        if !rescate_forzado {
            rescate_forzado = true;
            continue;
        }
        ctx.log.escribir("relevo: tampoco el modo rescate arrancó: el demonio se detiene");
        std::process::exit(1);
    }
}

/// Lo que levanta el demonio: HTTP, paneles, almacén, sondeos, socket de la ventana y socket de control.
/// `heredado` (tras un relevo) trae el volcado y los sockets de escucha del demonio anterior.
fn servir(ctx: &Contexto, hub: &Arc<socket::Hub>, mut heredado: Option<relevo::Heredado>) -> Result<(), String> {
    let (cfg, dir, log) = (ctx.cfg.clone(), &ctx.dir, &ctx.log);
    let cfg_medir = cfg.espacio_medir;
    let server = match heredado.as_mut().and_then(|h| h.http.take()) {
        Some(s) => s,
        None => match servidor::ligar(cfg.puerto) {
            Ok(s) => s,
            Err(e) => {
                if responde_salud(cfg.puerto) {
                    println!("dakd ya está corriendo");
                    std::process::exit(0);
                }
                return Err(format!("el puerto {} está ocupado por otro programa: {e}", cfg.puerto));
            }
        },
    };
    log.escribir(&format!("dakd {} escuchando en 127.0.0.1:{}", env!("CARGO_PKG_VERSION"), cfg.puerto));
    hub.fijar_abrir(cfg.espacios_abrir.clone());
    hub.fijar_editor(cfg.editor.clone());
    hub.fijar_conversaciones_raiz(cfg.conversaciones_raiz.clone());
    let mut almacen_volcado = None;
    let (mut ventana, mut control) = (None, None);
    let mut sondeos = Vec::new();
    let heredando = heredado.is_some();
    if let Some(h) = heredado.as_mut() {
        let v = &mut h.volcado;
        match &v.rescate {
            Some(m) => log.escribir(&format!("relevo: modo rescate ({m}): se conservan {} paneles sin su historial", v.minimo.paneles.len())),
            None => log.escribir(&format!("relevo: {} paneles vivos heredados", v.minimo.paneles.len())),
        }
        // Misma época que el demonio anterior (la ventana reenvía lo que él no recibió); en modo rescate, otra.
        relevo::fijar_epoca(v.resto.as_ref().map_or(0, |r| r.epoca));
        if let Some(r) = v.resto.as_mut() {
            almacen_volcado = Some(std::mem::take(&mut r.almacen));
            sondeos = std::mem::take(&mut r.sondeos);
        }
        hub.heredar_paneles(v);
        (ventana, control) = (h.ventana.take(), h.control.take());
    }
    if heredando {
        let pids_volcado: Vec<i32> = sondeos.iter().map(|s| s.pid).collect();
        relevo::arrancar_segador(sondeos, log.clone());
        if relevo::es_devuelto() {
            relevo::arrancar_limpieza_de_devuelto(hub.clone(), pids_volcado, log.clone());
        }
    }
    let almacen = servidor::arrancar_con(server, cfg, log.clone(), dir, hub.clone(), almacen_volcado);
    match ventana {
        Some(l) => socket::arrancar_con(l, hub.clone(), almacen.clone(), log.clone()),
        None => {
            if let Err(e) = socket::arrancar(&socket::ruta(dir), hub.clone(), almacen.clone(), log.clone()) {
                log.escribir(&format!("socket de ventana no disponible: {e}"));
                eprintln!("dakd: socket de ventana no disponible: {e}");
            }
        }
    }
    // Espacio en disco: la medición diaria arranca aquí, así vale igual en el arranque normal, el heredado y el devuelto.
    dakd::espacio::arrancar(dir, almacen.clone(), log.clone(), cfg_medir);
    let control = control.map(Ok).unwrap_or_else(|| socket::ligar_privado(&socket::ruta_control(dir)));
    match control {
        Ok(l) => relevo::arrancar_control(l, hub.clone(), almacen, log.clone(), ctx.args.clone()),
        Err(e) => log.escribir(&format!("socket de control no disponible (dakd relevar no funcionará): {e}")),
    }
    if let Some(ms) = std::env::var("DAKD_PRUEBA_PAUSA_ARRANQUE").ok().filter(|_| cfg!(debug_assertions) && !relevo::es_devuelto()).and_then(|v| v.parse::<u64>().ok()) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
    if relevo::gancho_una_vez("PANICO_TRAS_SONDEOS") {
        // Con los sondeos ya lanzados: lo que un intento fallido deja huérfano.
        std::thread::sleep(std::time::Duration::from_millis(200));
        panic!("gancho de prueba: pánico tras levantar los sondeos");
    }
    Ok(())
}

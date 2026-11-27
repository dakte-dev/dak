//! Servidor HTTP de `dakd` (solo loopback) y los hilos que aplican cambios y sondean.
//!
//! Servidor propio sobre `TcpListener` (en vez de `tiny_http`) porque necesitamos un límite de
//! lectura por conexión: un cliente que anuncia un cuerpo y se calla no debe retener a nadie.
//! Un hilo por conexión (con tope), tiempos límite de lectura/escritura y una fecha tope total.

use std::io::{Read, Write};
use std::path::Path;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use dak_proto::{Fuente, Interfaz, OrigenProyectos};

use crate::captura::{Captura, TOPE_ARCHIVO};
use crate::almacen::{Almacen, Resultado};
use crate::comando;
use crate::conversaciones;
use crate::memoria;
use crate::proyectos::{self, Proyecto};
use crate::config::Config;
use crate::fuentes::{Cambio, agentes, equipos, espacios, hooks, otlp, pedidos, statusline};
use crate::registro::{ahora_ms, Registro};
use crate::socket::Hub;
use dak_trama::{Control, Tipo, Trama};

pub const MAX_CUERPO: usize = 1024 * 1024;
const MAX_CABECERAS: usize = 16 * 1024;
const MAX_CONEXIONES: usize = 64;
const COLA: usize = 256;
/// Tiempo total para recibir una petición completa (y por cada lectura).
const LIMITE_LECTURA: Duration = Duration::from_secs(2);
/// Tiempo total para drenar al cliente tras un rechazo.
const LIMITE_CIERRE: Duration = Duration::from_secs(1);
/// Cada cuánto se mide la memoria de las sesiones (se hace en el hilo de sondeo de agentes).
const CADA_MEMORIA: Duration = Duration::from_secs(10);
/// Tope de tiempo de una medición de `/proc`.
const LIMITE_MEMORIA: Duration = Duration::from_secs(2);
/// Cada cuánto se miden las conversaciones de Claude Code, y sus topes.
const CADA_CONVERSACIONES: Duration = Duration::from_secs(600);
const LIMITE_CONVERSACIONES: Duration = Duration::from_secs(20);
const MAX_ARCHIVOS_CONVERSACIONES: usize = 100_000;
const LIMITE_COMANDO: Duration = Duration::from_secs(5);
/// Cada cuánto se mira si cambió `config.toml`.
const CADA_RECARGA: Duration = Duration::from_secs(2);

/// Decrementa el contador de conexiones activas al soltarse.
struct Guarda(Arc<AtomicUsize>);
impl Drop for Guarda {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub type Compartido = Arc<Mutex<Almacen>>;

struct Mensaje {
    fuente: Fuente,
    /// Nombre del archivo de captura de esta ruta.
    captura: &'static str,
    cuerpo: Vec<u8>,
    /// Panel de la cabecera `X-Dak-Pane` (solo se usa en `/statusline`).
    panel: Option<u32>,
}

/// Liga el listener en 127.0.0.1 (puerto 0 = uno libre).
pub fn ligar(puerto: u16) -> Result<TcpListener, String> {
    TcpListener::bind(("127.0.0.1", puerto)).map_err(|e| e.to_string())
}

/// Arranca los hilos de HTTP, de aplicación y de sondeo. Devuelve el almacén compartido.
pub fn arrancar(listener: TcpListener, cfg: Config, log: Arc<Registro>, estado_dir: &Path, hub: Arc<Hub>) -> Compartido {
    arrancar_con(listener, cfg, log, estado_dir, hub, None)
}

/// Como `arrancar`; con `volcado` (el almacén que dejó el demonio anterior en un relevo) arranca con él repuesto.
pub fn arrancar_con(listener: TcpListener, cfg: Config, log: Arc<Registro>, estado_dir: &Path, hub: Arc<Hub>, volcado: Option<crate::almacen::AlmacenVolcado>) -> Compartido {
    let mut inicial = Almacen::new(cfg.umbrales.clone());
    if let Some(v) = volcado {
        inicial.restaurar(v);
    }
    let almacen: Compartido = Arc::new(Mutex::new(inicial));
    hub.registrar_escucha(crate::volcado::ESCUCHA_HTTP, std::os::fd::AsRawFd::as_raw_fd(&listener));
    let (tx, rx) = sync_channel::<Mensaje>(COLA);
    let captura = cfg.captura.then(|| Captura::new(estado_dir, TOPE_ARCHIVO));
    aplicador(rx, almacen.clone(), log.clone(), captura);
    proyectos::fijar_registro(log.clone());
    crate::espacio::fijar_carpetas_extra(cfg.espacio_carpetas_extra.clone());
    proyectos::fijar_ajustes(Some(proyectos::ruta_ajustes(&crate::cliente::home(), cfg.instalar_archivo.as_deref())));
    if let Ok(mut g) = almacen.lock() {
        g.fijar_interfaz(Interfaz { revision: cfg.pedidos_crear.is_some(), ..Interfaz::default() });
    }
    let fuente = FuenteProyectos { proyectos: cfg.proyectos.clone(), nombre_grupo: cfg.nombre_grupo.clone(), listar: cfg.espacios_listar.clone() };
    hub.fijar_config_ruta(cfg.ruta.clone());
    aplicar_fuente(&almacen, &hub, &fuente);
    crate::espacio::fijar_revision(cfg.pedidos_crear.clone().map(|crear| crate::espacio::pesos::OrdenesRevision { crear, nota: cfg.pedidos_nota.clone() }));
    sondeos(&cfg, almacen.clone(), log.clone());
    recargar_hilo(&cfg, almacen.clone(), hub.clone(), log.clone());
    let activas = Arc::new(AtomicUsize::new(0));
    let generacion = crate::relevo::generacion();
    let a = almacen.clone();
    let puerto = listener.local_addr().map(|a| a.port()).unwrap_or(cfg.puerto);
    thread::spawn(move || {
        // Un demonio que arranca tras un relevo no atiende hasta darse por bueno; un hilo de un intento fallido sale sin cerrar.
        if !crate::relevo::esperar_servicio(generacion) {
            std::mem::forget(listener);
            return;
        }
        for conn in listener.incoming() {
            let Ok(conn) = conn else {
                // Por ejemplo, descriptores agotados: sin pausa sería un bucle activo.
                thread::sleep(Duration::from_millis(50));
                continue;
            };
            if activas.fetch_add(1, Ordering::SeqCst) >= MAX_CONEXIONES {
                activas.fetch_sub(1, Ordering::SeqCst);
                continue; // se cierra al soltarla
            }
            let (tx, a, l, h) = (tx.clone(), a.clone(), log.clone(), hub.clone());
            let guarda = Guarda(activas.clone());
            thread::spawn(move || {
                let _guarda = guarda; // se decrementa también si `atender` entra en pánico
                atender(conn, puerto, &tx, &a, &l, &h);
            });
        }
    });
    almacen
}

/// De dónde salen los proyectos de la barra y cómo se llama su grupo (todo sale de `config.toml`).
#[derive(Debug, Clone, PartialEq)]
pub struct FuenteProyectos {
    /// Los `[[proyecto]]`.
    pub proyectos: Vec<Proyecto>,
    /// `[ui] nombre_grupo`.
    pub nombre_grupo: Option<String>,
    /// `espacios.listar`: la orden externa que lista los espacios, si hay.
    pub listar: Option<Vec<String>>,
}

/// Aplica la fuente de proyectos: los de la configuración si hay alguno; si no, la orden externa (la sondea su hilo)
/// si está configurada; si no, nada. Fija además lo que la ventana debe saber (`Estado.interfaz`).
pub fn aplicar_fuente(almacen: &Compartido, hub: &Hub, f: &FuenteProyectos) {
    let origen = proyectos::origen(f.proyectos.len(), f.listar.is_some());
    hub.fijar_proyectos(f.proyectos.clone());
    // «Lo que te espera» lo da solo la orden externa: sin ella no hay comando que preguntar.
    crate::esperas::fijar_comando(if origen == OrigenProyectos::Externo { f.listar.clone() } else { None });
    let Ok(mut g) = almacen.lock() else { return };
    let revision = g.interfaz().revision;
    let ajustes_instalados = proyectos::ajustes_instalados();
    let antes = g.origen_proyectos();
    g.fijar_interfaz(Interfaz { nombre_grupo: f.nombre_grupo.clone().unwrap_or_default(), origen, esperas: origen == OrigenProyectos::Externo, revision, ajustes_instalados });
    match origen {
        OrigenProyectos::Config => {
            g.fijar_espacios(proyectos::a_espacios(&f.proyectos));
            g.registrar_fuente(Fuente::Espacios, Resultado::Ok);
        }
        // Los proyectos de la configuración desaparecieron y no hay orden externa: la barra se vacía.
        OrigenProyectos::Ninguno if antes == OrigenProyectos::Config => g.fijar_espacios(vec![]),
        _ => {}
    }
}

/// Relee `config.toml` cuando cambia (cada 2 s se mira su fecha y tamaño) y aplica sus proyectos: añadir uno a mano o
/// con `dak proyecto añadir` se ve en la ventana sin reiniciar nada. Lo demás de la configuración no se recarga.
fn recargar_hilo(cfg: &Config, almacen: Compartido, hub: Arc<Hub>, log: Arc<Registro>) {
    let Some(ruta) = cfg.ruta.clone() else { return };
    let listar = cfg.espacios_listar.clone();
    // Cambia con el archivo de configuración y con que aparezca o desaparezca el de ajustes (`dak instalar` / `desinstalar`).
    let firma = |r: &Path| (std::fs::metadata(r).ok().map(|m| (m.modified().ok(), m.len())), proyectos::ajustes_instalados());
    let mut ultima = firma(&ruta);
    thread::Builder::new()
        .name("recarga-config".into())
        .spawn(move || loop {
            thread::sleep(CADA_RECARGA);
            let ahora = firma(&ruta);
            if ahora == ultima {
                continue;
            }
            ultima = ahora;
            if let Some((lista, nombre_grupo)) = crate::config::cargar_proyectos(&ruta) {
                log.escribir(&format!("config: se recargaron los proyectos ({})", lista.len()));
                aplicar_fuente(&almacen, &hub, &FuenteProyectos { proyectos: lista, nombre_grupo, listar: listar.clone() });
            } else if let Ok(mut g) = almacen.lock() {
                // El archivo de configuración no se pudo leer, pero el de ajustes pudo cambiar.
                let mut i = g.interfaz().clone();
                i.ajustes_instalados = proyectos::ajustes_instalados();
                g.fijar_interfaz(i);
            }
        })
        .ok();
}

fn aplicador(rx: Receiver<Mensaje>, almacen: Compartido, log: Arc<Registro>, mut captura: Option<Captura>) {
    thread::spawn(move || {
        while let Ok(m) = rx.recv() {
            if let Some(c) = captura.as_mut() {
                c.guardar(m.captura, &m.cuerpo, &log);
            }
            let r: Result<Vec<_>, _> = match m.fuente {
                Fuente::StatusLine => statusline::interpretar(&m.cuerpo).map(|mut c| {
                    if let Cambio::Uso { panel, .. } = &mut c {
                        *panel = m.panel;
                    }
                    vec![c]
                }),
                Fuente::Hooks => hooks::interpretar(&m.cuerpo),
                _ => otlp::interpretar(&m.cuerpo),
            };
            let Ok(mut a) = almacen.lock() else { return };
            match r {
                Ok(cambios) => {
                    let t = ahora_ms();
                    for c in cambios {
                        a.aplicar(c, t);
                    }
                    a.registrar_fuente(m.fuente, Resultado::Ok);
                }
                Err(e) => {
                    log.escribir(&format!("{:?}: {}", m.fuente, e.0));
                    a.registrar_fuente(m.fuente, Resultado::FalloFormato(e.0));
                }
            }
        }
    });
}

enum Fallo {
    Comando(String),
    Formato(String),
}
impl Fallo {
    fn mensaje(&self) -> &str {
        match self {
            Fallo::Comando(m) | Fallo::Formato(m) => m,
        }
    }
}
impl From<Fallo> for Resultado {
    fn from(f: Fallo) -> Self {
        match f {
            Fallo::Comando(m) => Resultado::FalloComando(m),
            Fallo::Formato(m) => Resultado::FalloFormato(m),
        }
    }
}

/// Corre el comando (fallo de comando) y interpreta su salida (fallo de formato).
fn sondear<T>(argv: &[String], interpretar: impl Fn(&[u8]) -> Result<T, String>) -> Result<T, Fallo> {
    let salida = comando::correr(argv, LIMITE_COMANDO).map_err(Fallo::Comando)?;
    interpretar(&salida).map_err(Fallo::Formato)
}

fn sondeos(cfg: &Config, almacen: Compartido, log: Arc<Registro>) {
    let argv = cfg.agentes_listar.clone();
    let cada = Duration::from_secs(cfg.cada_agentes_s.max(1));
    let (a, l) = (almacen.clone(), log.clone());
    let mut ultima_memoria: Option<Instant> = None;
    thread::spawn(move || loop {
        let r = sondear(&argv, |b| agentes::interpretar(b).map_err(|e| e.0));
        // La medición de /proc va fuera del candado: el socket no espera por ella.
        let memoria = match &r {
            Ok(v) if ultima_memoria.is_none_or(|t| t.elapsed() >= CADA_MEMORIA) => {
                ultima_memoria = Some(Instant::now());
                Some(memoria::medir_vivas(Path::new("/proc"), v, Instant::now() + LIMITE_MEMORIA))
            }
            _ => None,
        };
        let Ok(mut g) = a.lock() else { return };
        match r {
            Ok(v) => {
                g.fijar_vivas(v, ahora_ms());
                if let Some(m) = memoria {
                    g.fijar_memoria(m, ahora_ms());
                }
                g.registrar_fuente(Fuente::Agentes, Resultado::Ok);
            }
            Err(e) => {
                l.escribir(&format!("agentes: {}", e.mensaje()));
                g.registrar_fuente(Fuente::Agentes, e.into());
            }
        }
        drop(g);
        thread::sleep(cada);
    });
    conversaciones_hilo(cfg, almacen.clone());
    let cada = Duration::from_secs(cfg.cada_espacios_s.max(1));
    pedidos_hilo(cfg, almacen.clone(), log.clone(), cada);
    equipos_hilo(cfg, almacen.clone(), log.clone());
    let Some(argv) = cfg.espacios_listar.clone() else { return };
    thread::spawn(move || loop {
        // Con proyectos en la configuración (o sin orden externa en uso) esta fuente no manda.
        if almacen.lock().map(|g| g.origen_proyectos()).unwrap_or(OrigenProyectos::Externo) != OrigenProyectos::Externo {
            thread::sleep(cada);
            continue;
        }
        let r = sondear(&argv, |b| espacios::interpretar(b).map_err(|e| e.0));
        let Ok(mut g) = almacen.lock() else { return };
        match r {
            Ok(v) => {
                g.fijar_espacios(v);
                g.registrar_fuente(Fuente::Espacios, Resultado::Ok);
            }
            // Se conserva el último resultado bueno.
            Err(e) => {
                log.escribir(&format!("espacios: {}", e.mensaje()));
                g.registrar_fuente(Fuente::Espacios, e.into());
            }
        }
        drop(g);
        thread::sleep(cada);
    });
}

/// Hilo propio de `pedidos.listar`: si falla o cambia de formato, solo se resiente `Pedidos`.
fn pedidos_hilo(cfg: &Config, almacen: Compartido, log: Arc<Registro>, cada: Duration) {
    let Some(argv) = cfg.pedidos_listar.clone() else { return };
    // Ids ya anotados como «sin destino»: una línea como mucho por id.
    let mut anotados: std::collections::HashSet<String> = Default::default();
    thread::spawn(move || loop {
        let r = sondear(&argv, |b| pedidos::interpretar(b).map_err(|e| e.0));
        let Ok(mut g) = almacen.lock() else { return };
        match r {
            Ok(v) => {
                g.fijar_pedidos(v);
                for (id, destino) in g.pedidos_sin_destino() {
                    if anotados.len() >= 1000 {
                        anotados.clear();
                    }
                    if anotados.insert(id.clone()) {
                        log.escribir(&format!("pedido sin destino id={id} destino={destino}"));
                    }
                }
                g.registrar_fuente(Fuente::Pedidos, Resultado::Ok);
            }
            // Se conserva el último resultado bueno.
            Err(e) => {
                log.escribir(&format!("pedidos: {}", e.mensaje()));
                g.registrar_fuente(Fuente::Pedidos, e.into());
            }
        }
        drop(g);
        thread::sleep(cada);
    });
}

/// Hilo propio de los equipos de agentes nativos (`~/.claude/teams` y `tasks`, solo lectura): si las
/// carpetas no existen la fuente queda `SinDatos`; si el formato no se entiende, solo se resiente `Equipos`.
fn equipos_hilo(cfg: &Config, almacen: Compartido, log: Arc<Registro>) {
    let Some(raiz) = cfg.equipos_raiz.clone() else { return };
    let cada = Duration::from_secs(cfg.cada_equipos_s.max(1));
    thread::spawn(move || {
        bajar_prioridad();
        // El error de formato persiste entre sondeos: se anota solo cuando cambia.
        let mut ultimo = SoloCambios::default();
        loop {
            let r = equipos::leer(&raiz);
            let Ok(mut g) = almacen.lock() else { return };
            match r {
                Ok(Some(v)) => {
                    ultimo.limpiar();
                    g.fijar_equipos(v);
                    g.registrar_fuente(Fuente::Equipos, Resultado::Ok);
                }
                Ok(None) => {
                    ultimo.limpiar();
                    g.fijar_equipos_ausentes()
                }
                // Se conserva el último resultado bueno.
                Err(e) => {
                    if ultimo.nuevo(&e.0) {
                        log.escribir(&e.0);
                    }
                    g.registrar_fuente(Fuente::Equipos, Resultado::FalloFormato(e.0));
                }
            }
            drop(g);
            thread::sleep(cada);
        }
    });
}

/// Hilo propio y de baja prioridad que mide (solo metadatos) las conversaciones de cada proyecto.
fn conversaciones_hilo(cfg: &Config, almacen: Compartido) {
    let Some(raiz) = cfg.conversaciones_raiz.clone() else { return };
    thread::spawn(move || {
        bajar_prioridad();
        loop {
            // Los espacios llegan del sondeo de la orden externa: hasta entonces no hay nada que medir.
            let espacios = match almacen.lock() {
                Ok(g) => g.espacios_fuente(),
                Err(_) => return,
            };
            if espacios.is_empty() {
                thread::sleep(Duration::from_secs(5));
                continue;
            }
            // La medición va fuera del candado. Si se pasa de los topes se conserva la última buena.
            if let Some(m) = conversaciones::medir(&raiz, &espacios, Instant::now() + LIMITE_CONVERSACIONES, MAX_ARCHIVOS_CONVERSACIONES) {
                let Ok(mut g) = almacen.lock() else { return };
                g.fijar_conversaciones(m);
            }
            thread::sleep(CADA_CONVERSACIONES);
        }
    });
}

/// Prioridad de CPU más baja para el hilo que llama (en Linux `nice` es por hilo).
fn bajar_prioridad() {
    #[cfg(target_os = "linux")]
    // SAFETY: llamadas de sistema sin punteros; si fallan, el hilo sigue con su prioridad.
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, 19);
    }
}

fn responder(c: &mut TcpStream, codigo: u16, razon: &str, tipo: Option<&str>, cuerpo: &[u8]) {
    let mut r = format!("HTTP/1.1 {codigo} {razon}\r\nContent-Length: {}\r\nConnection: close\r\n", cuerpo.len());
    if let Some(t) = tipo {
        r.push_str(&format!("Content-Type: {t}\r\n"));
    }
    r.push_str("\r\n");
    let _ = c.write_all(r.as_bytes());
    let _ = c.write_all(cuerpo);
    let _ = c.flush();
}

/// Responde y cierra, descartando un poco de lo que el cliente aún envíe para que no vea un RST.
/// El drenaje tiene fecha tope total (`LIMITE_CIERRE`), comprobada en cada vuelta.
fn cerrar(mut c: TcpStream, codigo: u16, razon: &str) {
    let limite = Instant::now() + LIMITE_CIERRE;
    responder(&mut c, codigo, razon, None, b"");
    let _ = c.shutdown(Shutdown::Write);
    let mut resto = 0usize;
    let mut buf = [0u8; 16384];
    while resto < 4 * MAX_CUERPO {
        let queda = limite.saturating_duration_since(Instant::now());
        if queda.is_zero() {
            break;
        }
        let _ = c.set_read_timeout(Some(queda.min(Duration::from_millis(500))));
        match c.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => resto += n,
        }
    }
}

/// Lee hasta el fin de las cabeceras. Devuelve (cabeceras, bytes de cuerpo ya leídos).
fn leer_cabeceras(c: &mut TcpStream, limite: Instant) -> Option<(String, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let cuerpo = buf.split_off(i + 4);
            buf.truncate(i);
            return Some((String::from_utf8_lossy(&buf).into_owned(), cuerpo));
        }
        if buf.len() > MAX_CABECERAS || Instant::now() >= limite {
            return None;
        }
        match c.read(&mut tmp) {
            Ok(0) | Err(_) => return None,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
        }
    }
}

enum ErrorChunked {
    Grande,
    /// Malformado, cliente callado, fecha tope vencida o conexión cortada.
    Cierre,
}

/// Lee una vez más del socket hacia `buf`; `false` si venció la fecha tope o no hay más datos.
fn llenar(c: &mut TcpStream, buf: &mut Vec<u8>, limite: Instant) -> bool {
    if Instant::now() >= limite {
        return false;
    }
    let mut tmp = [0u8; 16384];
    match c.read(&mut tmp) {
        Ok(0) | Err(_) => false,
        Ok(n) => {
            buf.extend_from_slice(&tmp[..n]);
            true
        }
    }
}

/// Saca de `buf` una línea terminada en CRLF (sin el CRLF), leyendo más si hace falta.
fn linea(c: &mut TcpStream, buf: &mut Vec<u8>, limite: Instant) -> Result<String, ErrorChunked> {
    loop {
        if let Some(i) = buf.windows(2).position(|w| w == b"\r\n") {
            let l = String::from_utf8_lossy(&buf[..i]).into_owned();
            buf.drain(..i + 2);
            return Ok(l);
        }
        if buf.len() > MAX_CABECERAS || !llenar(c, buf, limite) {
            return Err(ErrorChunked::Cierre);
        }
    }
}

/// Decodifica `Transfer-Encoding: chunked` con el tope de `MAX_CUERPO` y la fecha tope `limite`.
/// `buf` trae lo que ya se leyó tras las cabeceras.
fn decodificar_chunked(c: &mut TcpStream, mut buf: Vec<u8>, limite: Instant) -> Result<Vec<u8>, ErrorChunked> {
    let mut cuerpo = Vec::new();
    loop {
        let l = linea(c, &mut buf, limite)?;
        let n = usize::from_str_radix(l.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| ErrorChunked::Cierre)?;
        if n == 0 {
            // Tráiler opcional: líneas hasta una vacía.
            while !linea(c, &mut buf, limite)?.is_empty() {}
            return Ok(cuerpo);
        }
        if n > MAX_CUERPO || cuerpo.len() + n > MAX_CUERPO {
            return Err(ErrorChunked::Grande);
        }
        while buf.len() < n + 2 {
            if !llenar(c, &mut buf, limite) {
                return Err(ErrorChunked::Cierre);
            }
        }
        cuerpo.extend_from_slice(&buf[..n]);
        buf.drain(..n + 2);
    }
}

/// Lee el cuerpo de una petición POST (con `Content-Length` o chunked) con los topes del servidor.
fn leer_cuerpo(c: &mut TcpStream, mut cuerpo: Vec<u8>, largo: Option<usize>, chunked: bool, limite: Instant) -> Result<Vec<u8>, ErrorChunked> {
    if chunked {
        return decodificar_chunked(c, cuerpo, limite);
    }
    let n = largo.unwrap_or(0);
    if n > MAX_CUERPO {
        return Err(ErrorChunked::Grande);
    }
    let mut tmp = [0u8; 16384];
    while cuerpo.len() < n {
        if Instant::now() >= limite {
            return Err(ErrorChunked::Cierre);
        }
        match c.read(&mut tmp) {
            Ok(0) | Err(_) => return Err(ErrorChunked::Cierre),
            Ok(k) => cuerpo.extend_from_slice(&tmp[..k]),
        }
    }
    cuerpo.truncate(n);
    Ok(cuerpo)
}

static ULTIMO_RECHAZO_MS: AtomicI64 = AtomicI64::new(0);

/// Anota un 403 en el log, como mucho una línea por segundo (un ataque no debe inundarlo).
fn anotar_rechazo(log: &Registro, ruta: &str, motivo: &str, valor: &str) {
    let ahora = ahora_ms();
    let ultimo = ULTIMO_RECHAZO_MS.load(Ordering::SeqCst);
    if ahora - ultimo < 1000
        || ULTIMO_RECHAZO_MS.compare_exchange(ultimo, ahora, Ordering::SeqCst, Ordering::SeqCst).is_err()
    {
        return;
    }
    let valor: String = valor.chars().take(80).map(|c| if c.is_control() { '?' } else { c }).collect();
    let ruta: String = ruta.chars().take(80).map(|c| if c.is_control() { '?' } else { c }).collect();
    log.escribir(&format!("rechazo 403 ruta={ruta} motivo={motivo} valor={valor}"));
}

/// `Host` admitido: solo el loopback con el puerto del demonio (defensa contra DNS rebinding).
fn host_valido(v: &str, puerto: u16) -> bool {
    let v = v.to_ascii_lowercase();
    [format!("127.0.0.1:{puerto}"), format!("localhost:{puerto}"), format!("[::1]:{puerto}")].contains(&v)
}

fn atender(mut c: TcpStream, puerto: u16, tx: &SyncSender<Mensaje>, almacen: &Compartido, log: &Registro, hub: &Hub) {
    let limite = Instant::now() + LIMITE_LECTURA;
    let _ = c.set_read_timeout(Some(LIMITE_LECTURA));
    let _ = c.set_write_timeout(Some(LIMITE_LECTURA));
    let Some((cab, cuerpo)) = leer_cabeceras(&mut c, limite) else {
        return; // cliente callado, roto o con cabeceras absurdas: se cierra
    };
    let mut lineas = cab.split("\r\n");
    let mut p = lineas.next().unwrap_or("").split_whitespace();
    let (metodo, url) = (p.next().unwrap_or(""), p.next().unwrap_or(""));
    let url = url.split('?').next().unwrap_or("");
    let mut largo: Option<usize> = None;
    let mut chunked = false;
    let mut host_ajeno: Option<String> = None;
    let mut con_origin: Option<String> = None;
    let mut panel: Option<u32> = None;
    for l in lineas {
        if let Some((k, v)) = l.split_once(':') {
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
            if k == "host" {
                if host_ajeno.is_none() && !host_valido(v, puerto) {
                    host_ajeno = Some(v.to_string());
                }
            } else if k == "origin" {
                // Los clientes legítimos (Claude Code, dak, dak-statusline) no la envían; un navegador sí.
                con_origin.get_or_insert_with(|| v.to_string());
            } else if k == "x-dak-pane" {
                // Solo un número válido (>= 1); cualquier otra cosa se ignora.
                panel = v.parse().ok().filter(|&p: &u32| p >= 1); // 0 está reservado al demonio
            } else if k == "content-length" {
                largo = v.parse().ok();
            } else if k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked") {
                chunked = true;
            }
        }
    }
    let rechazo = match (&con_origin, &host_ajeno) {
        (Some(v), _) => Some(("origin", v)),
        (None, Some(v)) => Some(("host", v)),
        _ => None,
    };
    if let Some((motivo, valor)) = rechazo {
        anotar_rechazo(log, url, motivo, valor);
        return cerrar(c, 403, "Forbidden");
    }
    let fuente = match url {
        "/statusline" => Some((Fuente::StatusLine, "statusline")),
        "/hook" => Some((Fuente::Hooks, "hooks")),
        "/v1/metrics" => Some((Fuente::Telemetria, "otlp-metrics")),
        "/v1/logs" => Some((Fuente::Telemetria, "otlp-logs")),
        "/v1/traces" => Some((Fuente::Telemetria, "otlp-traces")),
        _ => None,
    };
    match (metodo, url, fuente) {
        ("POST", _, Some((fuente, captura))) => {
            let cuerpo = match leer_cuerpo(&mut c, cuerpo, largo, chunked, limite) {
                Ok(b) => b,
                Err(ErrorChunked::Grande) => return cerrar(c, 413, "Payload Too Large"),
                Err(ErrorChunked::Cierre) => return,
            };
            // Responde antes de interpretar.
            responder(&mut c, 200, "OK", None, b"");
            match tx.try_send(Mensaje { fuente, captura, cuerpo, panel }) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => log.escribir("cola llena: cuerpo descartado"),
                Err(TrySendError::Disconnected(_)) => {}
            }
        }
        ("POST", "/control", _) => {
            let cuerpo = match leer_cuerpo(&mut c, cuerpo, largo, chunked, limite) {
                Ok(b) => b,
                Err(ErrorChunked::Grande) => return cerrar(c, 413, "Payload Too Large"),
                Err(ErrorChunked::Cierre) => return,
            };
            match serde_json::from_slice::<Control>(&cuerpo) {
                Ok(ctl @ (Control::Enfocar { .. } | Control::Traer)) => {
                    let carga = serde_json::to_vec(&ctl).unwrap_or_default();
                    if hub.enviar(Trama { tipo: Tipo::Control, panel: 0, carga }) {
                        responder(&mut c, 200, "OK", None, b"");
                    } else {
                        responder(&mut c, 409, "Conflict", None, b"no hay ventana conectada");
                    }
                }
                _ => responder(&mut c, 400, "Bad Request", None, b""),
            }
        }
        ("GET", "/estado", _) => {
            let e = hub.estado_completo(almacen);
            match serde_json::to_vec(&e).ok() {
                Some(b) => responder(&mut c, 200, "OK", Some("application/json"), &b),
                None => responder(&mut c, 500, "Internal Server Error", None, b""),
            }
        }
        ("GET", "/salud", _) => {
            // `relevo`: este demonio sabe relevarse (`dakd relevar`); `relevos`, `compilacion`, `exe` y `devuelto`: ver
            // `relevo::salud_json`.
            let b = crate::relevo::salud_json(serde_json::json!({
                "version": env!("CARGO_PKG_VERSION"),
                "pid": std::process::id(),
                "ventana": hub.hay_ventana(),
                "relevo": true,
            }))
            .to_string();
            responder(&mut c, 200, "OK", Some("application/json"), b.as_bytes());
        }
        ("GET", "/compilacion", _) => responder(&mut c, 200, "OK", Some("application/json"), crate::relevo::compilacion_json().to_string().as_bytes()),
        (_, "/estado" | "/salud" | "/compilacion" | "/control", _) | (_, _, Some(_)) => responder(&mut c, 405, "Method Not Allowed", None, b""),
        _ => responder(&mut c, 404, "Not Found", None, b""),
    }
}

/// Recuerda el último error anotado de una fuente para no repetirlo en el log en cada sondeo.
#[derive(Default)]
struct SoloCambios(Option<String>);

impl SoloCambios {
    /// `true` si `msg` es distinto del último anotado (y lo recuerda).
    fn nuevo(&mut self, msg: &str) -> bool {
        if self.0.as_deref() == Some(msg) {
            return false;
        }
        self.0 = Some(msg.to_string());
        true
    }
    fn limpiar(&mut self) {
        self.0 = None;
    }
}

#[cfg(test)]
mod pruebas {
    use super::SoloCambios;

    #[test]
    fn error_repetido_se_anota_una_vez() {
        let mut s = SoloCambios::default();
        assert!(s.nuevo("a"));
        assert!(!s.nuevo("a"));
        assert!(s.nuevo("b"));
        s.limpiar();
        assert!(s.nuevo("b"));
    }
}

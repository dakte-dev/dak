//! Socket Unix donde se conecta la ventana (una sola a la vez) y el centro que une paneles y ventana.
//!
//! Las tramas de los paneles salen por un canal único; un hilo distribuidor las reenvía a la ventana
//! conectada (si no hay ninguna se descartan: el búfer de cada panel permite redibujar al reconectar).

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::atomic::{AtomicBool, Ordering as Orden};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use dak_proto::Fuente;
use dak_trama::{escribir, leer, Control, EcoAbrir, InfoEntrada, PedidoAbrir, PedidoConversaciones, PedidoEditor, PedidoFlujo, PedidoLeer, RespuestaConversaciones, Tamano, Tipo, Trama, RECHAZO_VENTANA};

use crate::abrir::{linea_abrir, resolver_proyecto_externo};
use crate::almacen::Resultado;
use crate::conversaciones::{self, es_uuid, CacheRespuestas, CacheTitulos};
use crate::editor;
use crate::flujo::{serializar_acotado, TOPE_FLUJO};
use crate::lectura::{self, Cupo};
use crate::paneles::Paneles;
use crate::registro::{ahora_ms, Registro};
use crate::servidor::Compartido;

/// Cada cuánto se mira si el estado cambió, y el mínimo entre dos `Estado` empujados.
const SONDEO_ESTADO: Duration = Duration::from_millis(250);
const ENTRE_ESTADOS: Duration = Duration::from_secs(1);
/// Mínimo entre dos tramas `Flujo` (dos por segundo como mucho).
const ENTRE_FLUJOS: Duration = Duration::from_millis(500);
/// Largo máximo de un id de sesión en una suscripción.
const MAX_ID_SESION: usize = 128;
/// Lecturas de archivo simultáneas.
const MAX_LECTURAS: usize = 2;

/// Lo que `dakd` recuerda para listar conversaciones: dónde están, los títulos ya leídos y la última
/// respuesta por proyecto.
#[derive(Default)]
struct Conversaciones {
    raiz: Option<PathBuf>,
    titulos: CacheTitulos,
    respuestas: CacheRespuestas,
}

/// A qué sesión está suscrita la ventana y lo último que se le envió de ella.
#[derive(Default)]
struct SuscripcionFlujo {
    sesion: Option<String>,
    ultimo: Vec<u8>,
    cuando: Option<Instant>,
}

struct Actual {
    id: u64,
    tx: Sender<Trama>,
}

/// Ventana conectada, paneles y último `Estado` enviado.
pub struct Hub {
    actual: Mutex<Option<Actual>>,
    paneles: Mutex<Paneles>,
    ultimo: Mutex<(Vec<u8>, Instant)>,
    flujo: Mutex<SuscripcionFlujo>,
    siguiente: Mutex<u64>,
    /// `espacios.abrir` de la configuración (con `{slug}`), para resolver `PedidoAbrir.proyecto`.
    abrir: Mutex<Option<Vec<String>>>,
    /// Proyectos de `[[proyecto]]`; si hay alguno, abrir y retomar los resuelve esta lista y no `abrir`.
    proyectos: Mutex<Vec<crate::proyectos::Proyecto>>,
    /// `editor` de la configuración (con `{ruta}` y `{linea}`); `None` = desactivado.
    editor: Mutex<Option<Vec<String>>>,
    /// Archivo `config.toml` en uso (para guardar proyectos y abrirlo en el editor).
    config_ruta: Mutex<Option<PathBuf>>,
    /// Como mucho 2 lecturas de archivo a la vez (`Tipo::Leer`).
    lecturas: Cupo,
    conversaciones: Arc<Mutex<Conversaciones>>,
    /// Sockets de escucha (tipo, descriptor) que un relevo pasa al demonio nuevo.
    escucha: Mutex<Vec<(u32, i32)>>,
    /// La ventana acusó el aviso de relevo (`RelevoListo`).
    acuse: Mutex<bool>,
    acuse_cv: Condvar,
    /// La ventana conectada saludó con `Control::Secuencia`: entiende `Entrada` y envía `DatosSec`.
    secuencia: AtomicBool,
    /// Ya se registró un error de protocolo de esta conexión (no se repite en el registro).
    aviso_protocolo: AtomicBool,
    /// Lo último que se envió en `Entrada` (para no repetirlo si nada cambió).
    ultima_entrada: Mutex<Vec<(u32, u64)>>,
}

/// El id de sesión de una suscripción, si es admisible: no vacío y de a lo sumo `MAX_ID_SESION` caracteres
/// (se cuentan caracteres, no bytes). Si no, la suscripción queda sin sesión.
pub fn sesion_suscribible(id: Option<String>) -> Option<String> {
    id.filter(|id| !id.is_empty() && id.chars().count() <= MAX_ID_SESION)
}

fn tomar<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Hub {
    pub fn new() -> Arc<Hub> {
        let (tx, rx) = channel::<Trama>();
        let mut paneles = Paneles::new(tx);
        paneles.sin_ventana();
        let hub = Arc::new(Hub {
            actual: Mutex::new(None),
            paneles: Mutex::new(paneles),
            ultimo: Mutex::new((Vec::new(), Instant::now())),
            flujo: Mutex::new(SuscripcionFlujo::default()),
            siguiente: Mutex::new(1),
            abrir: Mutex::new(crate::config::Config::default().espacios_abrir),
            proyectos: Mutex::new(Vec::new()),
            config_ruta: Mutex::new(None),
            editor: Mutex::new(crate::config::Config::default().editor),
            lecturas: Cupo::new(MAX_LECTURAS),
            conversaciones: Arc::new(Mutex::new(Conversaciones::default())),
            escucha: Mutex::new(Vec::new()),
            acuse: Mutex::new(false),
            acuse_cv: Condvar::new(),
            secuencia: AtomicBool::new(false),
            aviso_protocolo: AtomicBool::new(false),
            ultima_entrada: Mutex::new(Vec::new()),
        });
        let debil = Arc::downgrade(&hub);
        thread::spawn(move || distribuir(rx, debil));
        hub
    }

    /// Envía una trama a la ventana conectada. `false` si no hay ninguna.
    pub fn enviar(&self, t: Trama) -> bool {
        match tomar(&self.actual).as_ref() {
            Some(a) => a.tx.send(t).is_ok(),
            None => false,
        }
    }

    /// Fija `espacios.abrir` (`None` = desactivado).
    pub fn fijar_abrir(&self, abrir: Option<Vec<String>>) {
        *tomar(&self.abrir) = abrir;
    }

    /// Fija el archivo de configuración en uso.
    pub fn fijar_config_ruta(&self, r: Option<PathBuf>) {
        *tomar(&self.config_ruta) = r;
    }

    /// Fija los proyectos de la configuración (vacío = se usa `espacios.abrir`).
    pub fn fijar_proyectos(&self, p: Vec<crate::proyectos::Proyecto>) {
        *tomar(&self.proyectos) = p;
    }

    /// Fija la carpeta de las conversaciones de Claude Code (`None` = desactivado).
    pub fn fijar_conversaciones_raiz(&self, raiz: Option<PathBuf>) {
        tomar(&self.conversaciones).raiz = raiz;
    }

    /// Fija `editor` (`None` = desactivado).
    pub fn fijar_editor(&self, editor: Option<Vec<String>>) {
        *tomar(&self.editor) = editor;
    }

    /// El `Estado` del almacén con los paneles de la ventana (qué agente corre en cada uno).
    pub fn estado_completo(&self, almacen: &Compartido) -> dak_proto::Estado {
        let mut e = tomar(almacen).estado(ahora_ms());
        e.paneles = tomar(&self.paneles).estado_paneles();
        e
    }

    pub fn hay_ventana(&self) -> bool {
        tomar(&self.actual).is_some()
    }

    /// Anota un socket de escucha (tipo de `volcado::ESCUCHA_*`) para pasarlo en un relevo.
    pub fn registrar_escucha(&self, tipo: u32, fd: i32) {
        let mut e = tomar(&self.escucha);
        e.retain(|(t, _)| *t != tipo);
        e.push((tipo, fd));
    }

    pub fn escuchas(&self) -> Vec<(u32, i32)> {
        tomar(&self.escucha).clone()
    }

    /// Vuelca los paneles para un relevo (con la puerta en escritura) y devuelve además los descriptores a heredar.
    /// El cerrojo de los paneles se devuelve tomado: nadie escribe ni abre mientras dura el relevo.
    pub fn bloquear_paneles(&self) -> MutexGuard<'_, Paneles> {
        tomar(&self.paneles)
    }

    /// Avisa a la ventana conectada (`Relevo`) y espera su acuse (`RelevoListo`) hasta `limite`: mientras tanto el hilo
    /// que atiende a esa ventana sigue leyendo y procesando su entrada (todo lo que ya envió acaba en la cola de su
    /// panel), y la ventana, al avisarla, deja de enviar y guarda lo que se teclee. Con una ventana antigua que no
    /// acusa se espera el límite entero. Devuelve `true` si se avisó a una ventana (hay que cancelar si el relevo
    /// no sigue).
    pub fn avisar_relevo_y_esperar_acuse(&self, limite: Duration) -> bool {
        *tomar(&self.acuse) = false;
        if !self.avisar_relevo(b"") {
            return false;
        }
        let g = tomar(&self.acuse);
        // Si la ventana se desconecta mientras se espera (`atender` avisa a la condición), no hay a quién esperar.
        let _ = self.acuse_cv.wait_timeout_while(g, limite, |listo| !*listo && self.hay_ventana()).unwrap_or_else(|e| e.into_inner());
        true
    }

    /// La ventana acusó el aviso de relevo.
    pub fn marcar_relevo_listo(&self) {
        *tomar(&self.acuse) = true;
        self.acuse_cv.notify_all();
    }

    /// El arranque heredado salió bien: los paneles heredados empiezan a trabajar.
    pub fn liberar_paneles(&self) {
        tomar(&self.paneles).liberar();
    }

    /// Pids de los hijos de los paneles.
    pub fn pids_de_paneles(&self) -> Vec<i32> {
        tomar(&self.paneles).pids()
    }

    /// Reconstruye los paneles de un volcado heredado (al arrancar con `--heredar`).
    pub fn heredar_paneles(&self, v: &crate::volcado::Volcado) {
        tomar(&self.paneles).heredar(v);
    }

    /// Avisa a la ventana conectada con una trama `Relevo` por la cola ordenada de la conexión (sin tocar el socket
    /// compartido ni sus tiempos límite). Es una optimización: si no sale a tiempo, el relevo sigue y la entrega de lo
    /// tecleado no depende de ella (ver `dak_trama::secuencia`). `false` si no hay ventana.
    pub fn avisar_relevo(&self, carga: &[u8]) -> bool {
        self.enviar(Trama { tipo: Tipo::Relevo, panel: 0, carga: carga.to_vec() })
    }

    /// El `Entrada` de ahora: la época y lo que ha aceptado cada panel.
    pub fn info_entrada(&self) -> InfoEntrada {
        let (paneles, reenviar) = tomar(&self.paneles).entradas_y_reenvios();
        InfoEntrada { epoca: crate::relevo::epoca(), paneles, reenviar }
    }

    /// Señala (o quita) que la ventana conectada entiende la entrega por secuencia.
    fn fijar_secuencia(&self, si: bool) {
        self.secuencia.store(si, Orden::SeqCst);
        self.aviso_protocolo.store(false, Orden::SeqCst);
        tomar(&self.ultima_entrada).clear();
    }

    /// Envía `Entrada` a la ventana si saluda con secuencia y lo aceptado cambió (o `forzar`).
    fn empujar_entrada(&self, forzar: bool) {
        if !self.secuencia.load(Orden::SeqCst) {
            return;
        }
        let info = self.info_entrada();
        let mut u = tomar(&self.ultima_entrada);
        if forzar || *u != info.paneles || !info.reenviar.is_empty() {
            *u = info.paneles.clone();
            drop(u);
            self.enviar(Trama { tipo: Tipo::Entrada, panel: 0, carga: serde_json::to_vec(&info).unwrap_or_default() });
        }
    }
}

fn distribuir(rx: Receiver<Trama>, hub: Weak<Hub>) {
    while let Ok(t) = rx.recv() {
        let Some(h) = hub.upgrade() else { return };
        h.enviar(t);
    }
}

/// Ruta del socket: `$XDG_RUNTIME_DIR/dak/dakd.sock`; sin esa variable, `/run/user/<uid>/dak/dakd.sock`
/// si ese directorio existe, y si no `<estado>/dakd.sock`. La usan dakd y el puente, así coinciden.
pub fn ruta(estado_dir: &Path) -> PathBuf {
    let uid = unsafe { libc::getuid() };
    ruta_con(std::env::var_os("XDG_RUNTIME_DIR"), uid, |p| p.is_dir(), estado_dir)
}

/// Núcleo puro de [`ruta`]: entorno, uid y existencia de directorios se inyectan.
pub fn ruta_con(xdg: Option<std::ffi::OsString>, uid: u32, existe: impl Fn(&Path) -> bool, estado_dir: &Path) -> PathBuf {
    if let Some(r) = xdg.filter(|v| !v.is_empty()) {
        return PathBuf::from(r).join("dak/dakd.sock");
    }
    let run = PathBuf::from(format!("/run/user/{uid}"));
    if existe(&run) {
        return run.join("dak/dakd.sock");
    }
    estado_dir.join("dakd.sock")
}

/// Los sockets Unix admiten rutas de hasta 107 bytes (`sun_path` mide 108 con el NUL). Con un `XDG_RUNTIME_DIR`
/// largo la biblioteca solo dice «path must be shorter than SUN_LEN»: aquí se dice qué hacer.
pub fn comprobar_largo_ruta(ruta: &Path) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    let n = ruta.as_os_str().as_bytes().len();
    if n > 107 {
        return Err(format!(
            "la ruta del socket {} mide {n} bytes y los sockets Unix admiten como mucho 107 (sun_path mide 108 con el NUL): acorta XDG_RUNTIME_DIR (o DAK_ESTADO_DIR si no hay XDG_RUNTIME_DIR)",
            ruta.display()
        ));
    }
    Ok(())
}

/// Crea el directorio (0700), retira un socket huérfano y liga con permisos 0600.
fn ligar(ruta: &Path) -> io::Result<UnixListener> {
    comprobar_largo_ruta(ruta).map_err(io::Error::other)?;
    let dir = ruta.parent().ok_or_else(|| io::Error::other("ruta de socket sin directorio"))?;
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    if ruta.exists() {
        if UnixStream::connect(ruta).is_ok() {
            return Err(io::Error::new(io::ErrorKind::AddrInUse, "otro dakd ya escucha en el socket"));
        }
        std::fs::remove_file(ruta)?;
    }
    let l = UnixListener::bind(ruta)?;
    std::fs::set_permissions(ruta, std::fs::Permissions::from_mode(0o600))?;
    Ok(l)
}

/// Arranca el socket y el empuje periódico de `Estado`.
pub fn arrancar(ruta: &Path, hub: Arc<Hub>, almacen: Compartido, log: Arc<Registro>) -> io::Result<()> {
    let listener = ligar(ruta)?;
    log.escribir(&format!("socket de ventana en {}", ruta.display()));
    arrancar_con(listener, hub, almacen, log);
    Ok(())
}

/// Como `arrancar`, con el socket ya ligado (el heredado de un relevo).
pub fn arrancar_con(listener: UnixListener, hub: Arc<Hub>, almacen: Compartido, log: Arc<Registro>) {
    let generacion = crate::relevo::generacion();
    hub.registrar_escucha(crate::volcado::ESCUCHA_VENTANA, std::os::fd::AsRawFd::as_raw_fd(&listener));
    let (h, a) = (hub.clone(), almacen.clone());
    thread::spawn(move || empujar_estado(h, a));
    let (h, a) = (hub.clone(), almacen.clone());
    thread::spawn(move || empujar_flujo(h, a));
    thread::spawn(move || {
        // Un demonio que arranca tras un relevo no acepta ventanas hasta darse por bueno. Si este hilo es de un intento fallido
        // (otra generación), sale SIN cerrar la escucha (el rescate usa el mismo descriptor).
        if !crate::relevo::esperar_servicio(generacion) {
            std::mem::forget(listener);
            return;
        }
        for conn in listener.incoming() {
            let Ok(conn) = conn else {
                thread::sleep(Duration::from_millis(50));
                continue;
            };
            let (h, a, l) = (hub.clone(), almacen.clone(), log.clone());
            thread::spawn(move || atender(conn, h, a, l));
        }
    });
}

/// Ruta del socket de control (`dakd relevar`): junto al de la ventana.
pub fn ruta_control(estado_dir: &Path) -> PathBuf {
    ruta(estado_dir).with_file_name("dakd-ctl.sock")
}

/// Liga un socket Unix privado (0600) en `ruta`, como el de la ventana.
pub fn ligar_privado(ruta: &Path) -> io::Result<UnixListener> {
    ligar(ruta)
}

/// JSON del estado y la misma versión sin la sello de tiempo, para detectar cambios reales.
fn estado_json(hub: &Hub, almacen: &Compartido) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut e = hub.estado_completo(almacen);
    let completo = serde_json::to_vec(&e).ok()?;
    e.generado = 0;
    Some((completo, serde_json::to_vec(&e).ok()?))
}

fn empujar_estado(hub: Arc<Hub>, almacen: Compartido) {
    loop {
        thread::sleep(SONDEO_ESTADO);
        if !hub.hay_ventana() {
            continue;
        }
        hub.empujar_entrada(false);
        let Some((completo, comparable)) = estado_json(&hub, &almacen) else { continue };
        let mut u = tomar(&hub.ultimo);
        if u.1.elapsed() >= ENTRE_ESTADOS && comparable != comparable_de(&u.0) {
            *u = (completo.clone(), Instant::now());
            drop(u);
            hub.enviar(Trama { tipo: Tipo::Estado, panel: 0, carga: completo });
        }
    }
}

/// La trama `Flujo` de la sesión a la que está suscrita la ventana, si hay algo nuevo que enviar. `forzar`
/// (al suscribirse) ignora el mínimo entre tramas. Detalle de la sesión suscrita, nunca de otra.
fn flujo_pendiente(hub: &Hub, almacen: &Compartido, forzar: bool) -> Option<Trama> {
    let mut sub = tomar(&hub.flujo);
    let id = sub.sesion.clone()?;
    let f = tomar(almacen).flujo(&id, ahora_ms())?;
    let carga = serializar_acotado(f, TOPE_FLUJO);
    if carga == sub.ultimo {
        return None;
    }
    if !forzar && sub.cuando.is_some_and(|t| t.elapsed() < ENTRE_FLUJOS) {
        return None;
    }
    sub.ultimo = carga.clone();
    sub.cuando = Some(Instant::now());
    Some(Trama { tipo: Tipo::Flujo, panel: 0, carga })
}

fn empujar_flujo(hub: Arc<Hub>, almacen: Compartido) {
    loop {
        thread::sleep(SONDEO_ESTADO);
        if !hub.hay_ventana() {
            continue;
        }
        if let Some(t) = flujo_pendiente(&hub, &almacen, false) {
            hub.enviar(t);
        }
    }
}

/// Escribe la trama; si su carga pasa del tope de su tipo no cierra la conexión: lo registra y envía una
/// versión degradada (el `Estado`, con menos línea) o la omite.
pub fn escribir_tolerante(w: &mut impl io::Write, t: &Trama, log: &Registro) -> io::Result<()> {
    if t.carga.len() <= t.tipo.tope() {
        return escribir(w, t);
    }
    let degradada = (t.tipo == Tipo::Estado).then(|| degradar_estado(&t.carga, t.tipo.tope())).flatten();
    match degradada {
        Some(carga) => {
            log.escribir(&format!("trama {:?} de {} bytes pasa del tope de {}; se envía degradada ({} bytes)", t.tipo, t.carga.len(), t.tipo.tope(), carga.len()));
            escribir(w, &Trama { tipo: t.tipo, panel: t.panel, carga })
        }
        None => {
            log.escribir(&format!("trama {:?} de {} bytes pasa del tope de {}; se omite", t.tipo, t.carga.len(), t.tipo.tope()));
            Ok(())
        }
    }
}

/// Un `Estado` que cabe en `tope`: primero con la línea de cada sesión recortada a sus últimos eventos,
/// luego sin línea. `None` si ni así cabe.
fn degradar_estado(carga: &[u8], tope: usize) -> Option<Vec<u8>> {
    let mut e: dak_proto::Estado = serde_json::from_slice(carga).ok()?;
    for ultimos in [10usize, 0] {
        for s in e.espacios.iter_mut().flat_map(|x| x.sesiones.iter_mut()).chain(e.sin_espacio.iter_mut()) {
            let n = s.linea.len().saturating_sub(ultimos);
            s.linea.drain(..n);
        }
        let b = serde_json::to_vec(&e).ok()?;
        if b.len() <= tope {
            return Some(b);
        }
    }
    None
}

fn comparable_de(json: &[u8]) -> Vec<u8> {
    match serde_json::from_slice::<dak_proto::Estado>(json) {
        Ok(mut e) => {
            e.generado = 0;
            serde_json::to_vec(&e).unwrap_or_default()
        }
        Err(_) => Vec::new(),
    }
}

/// Envía a `tx`: `Lista`, el búfer de cada panel como `Datos` y el `Estado` actual.
fn sincronizar(hub: &Hub, almacen: &Compartido, tx: &Sender<Trama>) {
    let (lista, buferes, salidas) = {
        let mut p = tomar(&hub.paneles);
        let buferes = p.reenganchar(); // poda primero los muertos que sobran
        (p.lista(), buferes, p.salidas())
    };
    let _ = tx.send(Trama { tipo: Tipo::Lista, panel: 0, carga: serde_json::to_vec(&lista).unwrap_or_default() });
    for (panel, carga) in buferes {
        if !carga.is_empty() {
            let _ = tx.send(Trama { tipo: Tipo::Datos, panel, carga });
        }
    }
    // Los muertos conservan su búfer: tras él, su `Salida`, para que la ventana muestre cómo acabaron.
    for (panel, codigo) in salidas {
        let _ = tx.send(Trama { tipo: Tipo::Salida, panel, carga: codigo.to_le_bytes().to_vec() });
    }
    if let Some((completo, _)) = estado_json(hub, almacen) {
        *tomar(&hub.ultimo) = (completo.clone(), Instant::now());
        let _ = tx.send(Trama { tipo: Tipo::Estado, panel: 0, carga: completo });
    }
}

/// Lo que se espera el saludo de la ventana (`Control::Secuencia`) antes de dar por hecho que es antigua: 2 s (ya no quedan
/// ventanas antiguas tras instalar; una antigua ve la `Lista` 2 s más tarde). Un saludo que llegara después deja la conexión en
/// modo antiguo, coherente pero sin las garantías de la secuencia. En compilaciones de depuración se ajusta con
/// `DAKD_PRUEBA_ESPERA_HOLA_MS` (las pruebas de ventanas antiguas no esperan 2 s por conexión).
fn espera_hola() -> Duration {
    let prueba = std::env::var("DAKD_PRUEBA_ESPERA_HOLA_MS").ok().filter(|_| cfg!(debug_assertions)).and_then(|v| v.parse::<u64>().ok());
    Duration::from_millis(prueba.unwrap_or(2000))
}

/// Lo que se espera para terminar de leer una trama cuya cabecera ya empezó a llegar.
const PLAZO_TRAMA_PARTIDA: Duration = Duration::from_secs(2);

/// Negociación de la entrega por secuencia, al empezar la conexión y ANTES de enviar nada: una ventana nueva escribe su
/// saludo (`Control::Secuencia`) al enlazar el puente, antes de recibir nada. `Some((secuencia, trama))`: con secuencia si
/// el saludo llegó; `trama` es la primera trama si era otra cosa (una ventana antigua), para procesarla después. La
/// decisión vale para TODA la conexión y la ventana la ve en la primera trama que recibe (`Entrada` si hay secuencia).
/// El plazo solo vale mientras no llega NADA: una vez empezada la primera trama se termina de leer (con su propio plazo
/// corto) antes de decidir, para no desincronizar la conexión si el saludo llega partido alrededor del plazo.
/// `None` si la conexión se cerró o la trama era inválida.
fn negociar(conn: &mut UnixStream) -> Option<(bool, Option<Trama>)> {
    use std::io::Read;
    let _ = conn.set_read_timeout(Some(espera_hola()));
    let mut cab = [0u8; 9];
    let llego = loop {
        match conn.read(&mut cab[..1]) {
            Ok(0) => return None,
            Ok(_) => break true,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => break false,
            Err(_) => return None,
        }
    };
    if !llego {
        let _ = conn.set_read_timeout(None);
        return Some((false, None));
    }
    let _ = conn.set_read_timeout(Some(PLAZO_TRAMA_PARTIDA));
    let resto = (|| -> io::Result<Vec<u8>> {
        conn.read_exact(&mut cab[1..])?;
        let largo = u32::from_le_bytes(cab[5..9].try_into().unwrap_or([0; 4])) as usize;
        if largo > dak_trama::MAX_CARGA {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut carga = vec![0u8; largo];
        conn.read_exact(&mut carga)?;
        Ok(carga)
    })();
    let _ = conn.set_read_timeout(None);
    let mut bytes = cab.to_vec();
    bytes.extend(resto.ok()?);
    let t = leer(&mut std::io::Cursor::new(bytes)).ok().flatten()?;
    if t.tipo == Tipo::Control && matches!(serde_json::from_slice::<Control>(&t.carga), Ok(Control::Secuencia)) {
        Some((true, None))
    } else {
        Some((false, Some(t)))
    }
}

fn atender(mut conn: UnixStream, hub: Arc<Hub>, almacen: Compartido, log: Arc<Registro>) {
    let Some((secuencia, primera)) = negociar(&mut conn) else { return };
    let mut g = tomar(&hub.actual);
    if let Some(a) = g.as_ref() {
        // Ya hay una ventana: se le pide que se traiga al frente y la nueva se rechaza.
        let _ = a.tx.send(Trama {
            tipo: Tipo::Control,
            panel: 0,
            carga: serde_json::to_vec(&Control::Traer).unwrap_or_default(),
        });
        drop(g);
        let aviso = format!("{RECHAZO_VENTANA}; se ha traído al frente").into_bytes();
        let _ = escribir(&mut conn, &Trama { tipo: Tipo::Datos, panel: 0, carga: aviso });
        return;
    }
    let Ok(salida) = conn.try_clone() else { return };
    // El socket de salida lo comparten el hilo escritor y los hilos de lectura de archivos (que
    // escriben su respuesta ellos mismos: así el cupo de lecturas no se libera hasta que la
    // respuesta de 8 MB ha salido de verdad, y una ventana que no lee no hace acumular respuestas).
    let salida = Arc::new(Mutex::new(salida));
    let (tx, rx) = channel::<Trama>();
    let escritor = salida.clone();
    let log_escritor = log.clone();
    thread::spawn(move || {
        for t in rx {
            if escribir_tolerante(&mut *tomar(&escritor), &t, &log_escritor).is_err() {
                break;
            }
        }
        let _ = tomar(&escritor).shutdown(std::net::Shutdown::Both);
    });
    let id = {
        let mut s = tomar(&hub.siguiente);
        *s += 1;
        *s
    };
    hub.fijar_secuencia(secuencia);
    if secuencia {
        // Lo PRIMERO que recibe la ventana: el saludo con la época y lo aceptado de cada panel, antes de la `Lista` y de los
        // anillos (que tardan): sin él la ventana no envía entrada, y sin temporizadores que decidan por ella.
        if let Some(ms) = std::env::var("DAKD_PRUEBA_RETRASO_SALUDO_MS").ok().filter(|_| cfg!(debug_assertions)).and_then(|v| v.parse::<u64>().ok()) {
            thread::sleep(Duration::from_millis(ms));
        }
        let info = hub.info_entrada();
        *tomar(&hub.ultima_entrada) = info.paneles.clone();
        let _ = tx.send(Trama { tipo: Tipo::Entrada, panel: 0, carga: serde_json::to_vec(&info).unwrap_or_default() });
    }
    sincronizar(&hub, &almacen, &tx);
    *tomar(&hub.flujo) = SuscripcionFlujo::default();
    *g = Some(Actual { id, tx: tx.clone() });
    drop(g);
    log.escribir("ventana conectada");

    let mut seguir = primera.is_none_or(|t| procesar(&hub, &almacen, &tx, &salida, &log, t));
    while seguir {
        let Ok(Some(t)) = leer(&mut conn) else { break };
        seguir = procesar(&hub, &almacen, &tx, &salida, &log, t);
    }
    // Un error de protocolo cierra ESTA conexión (el resto del demonio sigue).
    let _ = conn.shutdown(std::net::Shutdown::Both);

    let mut g = tomar(&hub.actual);
    if g.as_ref().is_some_and(|a| a.id == id) {
        *g = None;
        *tomar(&hub.flujo) = SuscripcionFlujo::default();
        // Sin ventana los paneles siguen trabajando sin contrapresión (orden de cerrojos: actual, paneles).
        tomar(&hub.paneles).sin_ventana();
        hub.fijar_secuencia(false);
    }
    drop(g);
    // Quien esperaba el acuse de esta ventana ya no tiene a quién esperar. Se toma el cerrojo del acuse antes de avisar: quien
    // espera comprueba «hay ventana» con ese cerrojo tomado, así el aviso no puede caer entre su comprobación y su espera.
    drop(tomar(&hub.acuse));
    hub.acuse_cv.notify_all();
    log.escribir("ventana desconectada");
}

/// Si el pedido trae `proyecto`, arma `cwd` y `argv` con el estado y la configuración actuales.
fn resolver(hub: &Hub, almacen: &Compartido, p: PedidoAbrir) -> Result<PedidoAbrir, String> {
    if p.proyecto.is_none() {
        return Ok(p);
    }
    let estado = tomar(almacen).estado(ahora_ms());
    let abrir = tomar(&hub.abrir).clone();
    let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "bash".to_string());
    let proyectos = tomar(&hub.proyectos).clone();
    if !proyectos.is_empty() {
        // Proyectos por configuración: no hay dry-run ni orden externa; la plantilla de retomar es la del proyecto.
        if let (Some(id), Some(slug)) = (p.retomar.as_deref(), p.proyecto.as_deref()) {
            if es_uuid(id) {
                comprobar_en_la_lista(hub, almacen, slug, id)?;
            }
        }
        return crate::abrir::resolver_proyecto(p, &estado, &proyectos, &shell);
    }
    let retomando = p.retomar.clone();
    // Solo se retoma lo que la lista de ese proyecto ofrece (carpeta exacta de su workspace, 14 días).
    if let (Some(id), Some(slug)) = (retomando.as_deref(), p.proyecto.as_deref()) {
        if es_uuid(id) {
            comprobar_en_la_lista(hub, almacen, slug, id)?;
        }
    }
    let r = resolver_proyecto_externo(p, &estado, abrir.as_deref(), &shell);
    if retomando.is_some() {
        registrar_retomar(almacen, r.as_ref().map(|_| ()).map_err(|e| e.as_str()));
    }
    r
}

/// Anota cómo fue la comprobación de Retomar: bien, un fallo pasajero al ejecutar el dry-run (error,
/// tiempo agotado: `Error`, se limpia en el siguiente éxito) o un cambio de forma (`FormatoCambio`).
fn registrar_retomar(almacen: &Compartido, r: Result<(), &str>) {
    let res = match r {
        Ok(()) => Resultado::Ok,
        Err(e) if e.starts_with("retomar no disponible ahora") => Resultado::FalloComando(e.to_string()),
        Err(e) if e.starts_with("retomar no disponible") => Resultado::FormatoCambiado(e.to_string()),
        Err(_) => return,
    };
    tomar(almacen).registrar_fuente(Fuente::Retomar, res);
}

/// La lista de conversaciones del proyecto, sin tener el candado de la caché mientras se recorre el disco.
fn listar_de_la_proyecto(conv: &Mutex<Conversaciones>, almacen: &Compartido, slug: &str) -> Option<(Vec<dak_trama::ConversacionResumen>, bool)> {
    let raiz = tomar(conv).raiz.clone()?;
    let espacios = tomar(almacen).espacios_fuente();
    let conocida = espacios.iter().any(|e| e.slug == slug);
    // La caché de títulos se saca mientras se lista y se devuelve después.
    let mut titulos = std::mem::take(&mut tomar(conv).titulos);
    let lista = conversaciones::listar(&raiz, slug, &espacios, SystemTime::now(), &mut titulos);
    tomar(conv).titulos = titulos;
    Some((lista, conocida))
}

fn comprobar_en_la_lista(hub: &Hub, almacen: &Compartido, slug: &str, id: &str) -> Result<(), String> {
    match listar_de_la_proyecto(&hub.conversaciones, almacen, slug) {
        Some((lista, true)) if lista.iter().any(|c| c.id.eq_ignore_ascii_case(id)) => Ok(()),
        Some(_) => Err("retomar: esa conversaci\u{f3}n no es de este proyecto (o tiene m\u{e1}s de 14 d\u{ed}as)".to_string()),
        None => Err("retomar: las conversaciones est\u{e1}n desactivadas".to_string()),
    }
}

/// Eco de `Abrir` con el id asignado (con carga solo si el pedido traía `solicitud`).
fn eco_ok(id: u32, solicitud: Option<u32>) -> Trama {
    let carga = if solicitud.is_some() { serde_json::to_vec(&EcoAbrir { solicitud, error: None }).unwrap_or_default() } else { Vec::new() };
    Trama { tipo: Tipo::Abrir, panel: id, carga }
}

/// Atiende un `Abrir`: resuelve el proyecto, abre el panel y, si falla, responde con el error.
fn abrir_pedido(hub: &Hub, almacen: &Compartido, tx: &Sender<Trama>, carga: &[u8]) {
    let mut solicitud = None;
    let r = match serde_json::from_slice::<PedidoAbrir>(carga) {
        Ok(p) => {
            solicitud = p.solicitud;
            resolver(hub, almacen, p).and_then(|p| {
                // El eco sale por el canal común, antes de que arranque el lector del panel:
                // así llega siempre antes que sus `Datos` (el `tx` directo no garantiza orden).
                tomar(&hub.paneles).abrir_con_eco(p, |id| Some(eco_ok(id, solicitud))).map_err(|e| e.to_string())
            })
        }
        Err(e) => Err(format!("pedido de abrir inválido: {e}")),
    };
    // Los fallos no tienen panel: responden directo (nada que ordenar frente a `Datos`).
    if let Err(e) = r {
        let m = format!("dakd: no se pudo abrir el panel: {e}");
        let resp = match solicitud {
            Some(_) => Trama { tipo: Tipo::Abrir, panel: 0, carga: serde_json::to_vec(&EcoAbrir { solicitud, error: Some(m) }).unwrap_or_default() },
            None => Trama { tipo: Tipo::Datos, panel: 0, carga: m.into_bytes() },
        };
        let _ = tx.send(resp);
    }
}

/// Atiende una trama de la ventana. `false` = error de protocolo irrecuperable: se cierra esa conexión.
fn procesar(hub: &Arc<Hub>, almacen: &Compartido, tx: &Sender<Trama>, salida: &Arc<Mutex<UnixStream>>, log: &Arc<Registro>, t: Trama) -> bool {
    let secuencia = hub.secuencia.load(Orden::SeqCst);
    // Los errores que se ignoran se registran una vez por conexión; el que CIERRA la conexión se registra siempre.
    let avisar = |m: &str, fatal: bool| {
        if !hub.aviso_protocolo.swap(true, Orden::SeqCst) || fatal {
            log.escribir(&format!("error de protocolo de la ventana: {m}{}", if fatal { " (se cierra la conexión)" } else { "" }));
        }
    };
    match t.tipo {
        Tipo::DatosSec if !secuencia => {
            avisar("DatosSec sin haber anunciado la secuencia; se ignora", false);
            return true;
        }
        Tipo::DatosSec => {
            let Some((desplazamiento, salto, bytes)) = dak_trama::secuencia::leer_datos_sec_ex(&t.carga) else {
                avisar("DatosSec más corta que su desplazamiento", true);
                return false;
            };
            if let Err(e) = tomar(&hub.paneles).escribir_sec(t.panel, desplazamiento, salto, bytes) {
                avisar(&e, true);
                return false;
            }
            return true;
        }
        // Una conexión que anunció la secuencia y manda `Datos` sin numerar a un panel desfasaría la cuenta de lo aceptado:
        // error de protocolo; se registra y se ignora (no se suma a lo aceptado).
        Tipo::Datos if secuencia && t.panel != 0 => {
            avisar("Datos sin secuencia de una ventana que anunció la secuencia; se ignoran", false);
            return true;
        }
        _ => {}
    }
    procesar_trama(hub, almacen, tx, salida, log, t);
    true
}

fn procesar_trama(hub: &Arc<Hub>, almacen: &Compartido, tx: &Sender<Trama>, salida: &Arc<Mutex<UnixStream>>, log: &Arc<Registro>, t: Trama) {
    match t.tipo {
        Tipo::Datos => tomar(&hub.paneles).escribir(t.panel, &t.carga),
        Tipo::Tamano => {
            if let Some(tam) = Tamano::de_bytes(&t.carga) {
                tomar(&hub.paneles).redimensionar(t.panel, tam);
            }
        }
        Tipo::Credito => {
            if let Ok(b) = <[u8; 4]>::try_from(t.carga.as_slice()) {
                tomar(&hub.paneles).credito(t.panel, u32::from_le_bytes(b));
            }
        }
        Tipo::Cerrar => tomar(&hub.paneles).cerrar(t.panel),
        Tipo::Abrir => {
            // Retomar corre un dry-run de hasta 5 s y recorre disco: va en su propio hilo para que este
            // (el lector del socket, que también sirve a los paneles) nunca espere por él.
            let retomando = serde_json::from_slice::<PedidoAbrir>(&t.carga).is_ok_and(|p| p.retomar.is_some());
            if retomando {
                let (hub, almacen, tx) = (hub.clone(), almacen.clone(), tx.clone());
                let carga = t.carga;
                let tx_err = tx.clone();
                if thread::Builder::new().name("abrir-retomar".into()).spawn(move || abrir_pedido(&hub, &almacen, &tx, &carga)).is_err() {
                    let _ = tx_err.send(Trama { tipo: Tipo::Datos, panel: 0, carga: b"dakd: no se pudo abrir el panel: ocupado".to_vec() });
                }
            } else {
                abrir_pedido(hub, almacen, tx, &t.carga);
            }
        }
        Tipo::Control => match serde_json::from_slice::<Control>(&t.carga) {
            Ok(Control::Reenganchar) => sincronizar(hub, almacen, tx),
            // La negociación se hizo al empezar la conexión (`negociar`): un saludo tardío no cambia el modo a mitad.
            Ok(Control::Secuencia) => {}
            _ => {}
        },
        Tipo::Editor => abrir_en_editor(hub, tx, log, &t.carga),
        Tipo::PedirProyecto => pedir_proyecto(hub, almacen, tx, log, &t.carga),
        Tipo::SuscribirFlujo => {
            let Ok(p) = serde_json::from_slice::<PedidoFlujo>(&t.carga) else { return };
            let sesion = sesion_suscribible(p.session_id);
            *tomar(&hub.flujo) = SuscripcionFlujo { sesion, ..Default::default() };
            if let Some(f) = flujo_pendiente(hub, almacen, true) {
                let _ = tx.send(f);
            }
        }
        // Tipos que solo van del demonio a la ventana.
        Tipo::Salida | Tipo::Estado | Tipo::Lista | Tipo::Flujo | Tipo::Relevo | Tipo::Esperas | Tipo::RutaWin | Tipo::Espacio | Tipo::Pesos | Tipo::Limpieza | Tipo::Revision | Tipo::Proyecto => {}
        Tipo::RelevoListo => hub.marcar_relevo_listo(),
        Tipo::DatosSec | Tipo::Entrada => {}
        Tipo::PedirPesos | Tipo::Limpiar | Tipo::PedirRevision => crate::espacio::atender_accion(&hub.lecturas, almacen, tx, log, t),
        Tipo::PedirEspacio | Tipo::MedirEspacio => crate::espacio::atender(&hub.lecturas, almacen, tx, log, t),
        Tipo::PedirEsperas => pedir_esperas(hub, tx, log, &t.carga),
        Tipo::PedirRutaWin => pedir_ruta_win(hub, almacen, tx, log, &t.carga),
        Tipo::Leer => leer_archivo(hub, tx, salida, log, &t.carga),
        Tipo::Conversaciones => listar_conversaciones(hub, almacen, tx, log, &t.carga),
    }
}


/// Atiende un `Leer` en un hilo aparte (el disco puede tardar: nunca se lee en el hilo del socket,
/// que también sirve a los paneles). Con el cupo lleno responde «ocupado» al instante.
fn leer_archivo(hub: &Hub, tx: &Sender<Trama>, salida: &Arc<Mutex<UnixStream>>, log: &Arc<Registro>, carga: &[u8]) {
    let Ok(p) = serde_json::from_slice::<PedidoLeer>(carga) else {
        log.escribir("lectura: pedido ilegible");
        return;
    };
    let responder = |c: Vec<u8>| {
        let _ = tx.send(Trama { tipo: Tipo::Leer, panel: 0, carga: c });
    };
    let Some(permiso) = hub.lecturas.tomar() else {
        responder(lectura::ocupado(p.solicitud));
        return;
    };
    let (salida, log) = (salida.clone(), log.clone());
    let hilo = thread::Builder::new().name("lectura".into()).spawn(move || {
        let _permiso = permiso;
        let (carga, error) = lectura::atender(&p, &crate::cliente::home());
        if let Some(e) = error {
            // `{:?}` escapa saltos de línea y controles que pudiera traer la ruta pedida.
            log.escribir(&format!("lectura rechazada: {:?}: {e}", p.ruta));
        }
        // El permiso se suelta al terminar de escribir (o al fallar la escritura).
        let _ = escribir(&mut *tomar(&salida), &Trama { tipo: Tipo::Leer, panel: 0, carga });
    });
    if hilo.is_err() {
        responder(lectura::ocupado(0));
    }
}

/// Atiende un `PedidoConversaciones` en un hilo aparte (disco y, como mucho, un comando de 5 s: nunca
/// en el hilo del socket). Con el cupo de lecturas lleno responde sin datos. Lo calculado se reutiliza
/// 60 s por proyecto; los títulos solo se releen de los archivos cuya fecha cambió.
fn listar_conversaciones(hub: &Hub, almacen: &Compartido, tx: &Sender<Trama>, log: &Arc<Registro>, carga: &[u8]) {
    let Ok(p) = serde_json::from_slice::<PedidoConversaciones>(carga) else {
        log.escribir("conversaciones: pedido ilegible");
        return;
    };
    let vacia = |error: Option<&str>| RespuestaConversaciones { solicitud: p.solicitud, slug: p.slug.clone(), error: error.map(String::from), ..Default::default() };
    let responder = |r: RespuestaConversaciones| {
        let _ = tx.send(Trama { tipo: Tipo::Conversaciones, panel: 0, carga: serde_json::to_vec(&r).unwrap_or_default() });
    };
    let Some(permiso) = hub.lecturas.tomar() else {
        return responder(vacia(Some("ocupado")));
    };
    let (tx2, almacen, log) = (tx.clone(), almacen.clone(), log.clone());
    let abrir = tomar(&hub.abrir).clone();
    let proyectos = tomar(&hub.proyectos).clone();
    let conv = hub.conversaciones.clone();
    let reciente = tomar(&conv).respuestas.vigente(&p.slug, Instant::now());
    if let Some(r) = reciente {
        return responder(RespuestaConversaciones { solicitud: p.solicitud, ..r });
    }
    let p_hilo = p.clone();
    let hilo = thread::Builder::new().name("conversaciones".into()).spawn(move || {
        let _permiso = permiso;
        let p = p_hilo;
        let Some((lista, conocida)) = listar_de_la_proyecto(&conv, &almacen, &p.slug) else {
            let r = RespuestaConversaciones { solicitud: p.solicitud, slug: p.slug.clone(), ..Default::default() };
            let _ = tx2.send(Trama { tipo: Tipo::Conversaciones, panel: 0, carga: serde_json::to_vec(&r).unwrap_or_default() });
            return;
        };
        // El dry-run puede tardar hasta 5 s y va fuera de cualquier candado.
        let de_proyecto = proyectos.iter().find(|x| x.slug == p.slug);
        let retomar = match (&abrir, conocida) {
            // Un proyecto de la configuración retoma con su propia plantilla: nada que ejecutar para saberlo.
            _ if !proyectos.is_empty() => de_proyecto.is_some_and(|x| x.retomar.iter().any(|a| a.contains("{id}"))),
            (Some(a), true) => {
                let r = linea_abrir(a, &p.slug);
                if let Err(e) = &r {
                    log.escribir(e);
                }
                registrar_retomar(&almacen, r.as_ref().map(|_| ()).map_err(|e| e.as_str()));
                r.is_ok()
            }
            _ => false,
        };
        let r = RespuestaConversaciones { solicitud: p.solicitud, slug: p.slug.clone(), retomar, error: None, conversaciones: lista };
        tomar(&conv).respuestas.guardar(&p.slug, conocida, r.clone(), Instant::now());
        let _ = tx2.send(Trama { tipo: Tipo::Conversaciones, panel: 0, carga: serde_json::to_vec(&r).unwrap_or_default() });
    });
    if hilo.is_err() {
        responder(vacia(Some("ocupado")));
    }
}

/// Atiende un `PedirEsperas` en un hilo aparte (corre `espacios.listar`, hasta 5 s: nunca en el hilo
/// del socket). Con el cupo de lecturas lleno responde «ocupado». Solo lectura.
fn pedir_esperas(hub: &Hub, tx: &Sender<Trama>, log: &Arc<Registro>, carga: &[u8]) {
    let Ok(p) = serde_json::from_slice::<dak_trama::PedidoEsperas>(carga) else {
        log.escribir("esperas: pedido ilegible");
        return;
    };
    let responder = |tx: &Sender<Trama>, r: dak_trama::RespuestaEsperas| {
        let _ = tx.send(Trama { tipo: Tipo::Esperas, panel: 0, carga: serde_json::to_vec(&r).unwrap_or_default() });
    };
    let ocupado = |p: &dak_trama::PedidoEsperas| dak_trama::RespuestaEsperas { solicitud: p.solicitud, slug: p.slug.clone(), error: Some("ocupado".into()), ..Default::default() };
    // Una respuesta de menos de 30 s se contesta al instante, sin comando ni hilo.
    if let Some(r) = crate::esperas::de_cache(&p.slug, p.solicitud) {
        return responder(tx, r);
    }
    let Some(permiso) = hub.lecturas.tomar() else { return responder(tx, ocupado(&p)) };
    let tx2 = tx.clone();
    let p2 = p.clone();
    let hilo = thread::Builder::new().name("esperas".into()).spawn(move || {
        let _permiso = permiso;
        let cmd = crate::esperas::comando_actual();
        responder(&tx2, crate::esperas::listar_con_cache(cmd.as_deref(), &p2.slug, p2.solicitud));
    });
    if hilo.is_err() {
        responder(tx, ocupado(&p));
    }
}

/// Atiende un `PedirRutaWin`: la ruta sale del estado de dakd (workspace del proyecto o cwd del panel),
/// nunca del pedido, y se traduce con `wslpath -w` en un hilo aparte.
fn pedir_ruta_win(hub: &Hub, almacen: &Compartido, tx: &Sender<Trama>, log: &Arc<Registro>, carga: &[u8]) {
    let Ok(p) = serde_json::from_slice::<dak_trama::PedidoRutaWin>(carga) else {
        log.escribir("ruta windows: pedido ilegible");
        return;
    };
    let responder = |tx: &Sender<Trama>, r: dak_trama::RespuestaRutaWin| {
        let _ = tx.send(Trama { tipo: Tipo::RutaWin, panel: 0, carga: serde_json::to_vec(&r).unwrap_or_default() });
    };
    let ocupado = |p: &dak_trama::PedidoRutaWin| dak_trama::RespuestaRutaWin { solicitud: p.solicitud, ruta: None, error: Some("ocupado".into()) };
    let Some(permiso) = hub.lecturas.tomar() else { return responder(tx, ocupado(&p)) };
    let estado = hub.estado_completo(almacen);
    let (tx2, p2) = (tx.clone(), p.clone());
    let hilo = thread::Builder::new().name("ruta-win".into()).spawn(move || {
        let _permiso = permiso;
        let home = crate::cliente::home();
        responder(&tx2, crate::rutawin::resolver(&estado, &p2, &home.to_string_lossy(), "wslpath"));
    });
    if hilo.is_err() {
        responder(tx, ocupado(&p));
    }
}

/// Abre en el editor la ruta que pidió la ventana (Ctrl+clic). Todo fallo —ruta no permitida,
/// editor desactivado, el comando no arranca o sale con error— llega a la ventana como un `Datos`
/// de panel 0, que ella muestra como aviso, y queda en el registro.
fn abrir_en_editor(hub: &Hub, tx: &Sender<Trama>, log: &Arc<Registro>, carga: &[u8]) {
    let Ok(p) = serde_json::from_slice::<PedidoEditor>(carga) else {
        log.escribir("editor: pedido ilegible");
        return;
    };
    let avisar = |tx: &Sender<Trama>, log: &Registro, m: String| {
        // `{:?}` escapa saltos de línea y controles que pudiera traer la ruta pedida.
        log.escribir(&format!("editor: {:?}: {m}", p.ruta));
        let _ = tx.send(Trama { tipo: Tipo::Datos, panel: 0, carga: format!("dakd: no se pudo abrir el editor: {m}").into_bytes() });
    };
    let plantilla = tomar(&hub.editor).clone().unwrap_or_default();
    let argv = match editor::preparar(&p, &plantilla, &crate::cliente::home()) {
        Ok(a) => a,
        Err(m) => return avisar(tx, log, m),
    };
    let (tx2, log2, ruta) = (tx.clone(), log.clone(), p.ruta.clone());
    let r = editor::lanzar(&argv, move |m| {
        log2.escribir(&format!("editor: {ruta:?}: {m}"));
        let _ = tx2.send(Trama { tipo: Tipo::Datos, panel: 0, carga: format!("dakd: no se pudo abrir el editor: {m}").into_bytes() });
    });
    if let Err(m) = r {
        avisar(tx, log, m);
    }
}

/// Atiende un `PedirProyecto`: guarda la carpeta de una sesión como proyecto o abre `config.toml` en el editor.
/// La ventana nunca manda una ruta: la carpeta sale de la sesión que dakd conoce y el archivo es el de la configuración.
fn pedir_proyecto(hub: &Hub, almacen: &Compartido, tx: &Sender<Trama>, log: &Arc<Registro>, carga: &[u8]) {
    use dak_trama::{AccionProyecto, PedidoProyecto, RespuestaProyecto};
    let Ok(p) = serde_json::from_slice::<PedidoProyecto>(carga) else {
        log.escribir("proyecto: pedido ilegible");
        return;
    };
    let base = RespuestaProyecto { solicitud: p.solicitud, accion: p.accion, ..Default::default() };
    let r = match p.accion {
        AccionProyecto::Guardar => guardar_proyecto(hub, almacen, p.session_id.as_deref()),
        AccionProyecto::AbrirConfiguracion => abrir_configuracion(hub, tx, log),
    };
    let resp = match r {
        Ok(m) => RespuestaProyecto { mensaje: Some(m), ..base },
        Err(e) => {
            log.escribir(&format!("proyecto: {e}"));
            RespuestaProyecto { error: Some(e), ..base }
        }
    };
    let _ = tx.send(Trama { tipo: Tipo::Proyecto, panel: 0, carga: serde_json::to_vec(&resp).unwrap_or_default() });
}

fn guardar_proyecto(hub: &Hub, almacen: &Compartido, session_id: Option<&str>) -> Result<String, String> {
    use crate::proyectos::{self, Anadido};
    let id = session_id.filter(|s| !s.is_empty()).ok_or("falta la sesión")?;
    let ruta = tomar(&hub.config_ruta).clone().ok_or("no sé dónde está config.toml")?;
    let estado = tomar(almacen).estado(ahora_ms());
    if estado.interfaz.origen == dak_proto::OrigenProyectos::Externo {
        return Err("la lista de proyectos viene de la orden externa `espacios.listar`; quítala de config.toml para usar proyectos propios".to_string());
    }
    let cwd = estado
        .espacios
        .iter()
        .flat_map(|e| e.sesiones.iter())
        .chain(estado.sin_espacio.iter())
        .find(|s| s.session_id == id)
        .map(|s| s.cwd.clone())
        .ok_or("no conozco esa sesi\u{f3}n")?;
    if cwd.is_empty() {
        return Err("la sesi\u{f3}n no tiene carpeta conocida".to_string());
    }
    let home = crate::cliente::home();
    let r = proyectos::anadir(&ruta, Path::new(&cwd), &home)?;
    // Se aplica ya (el hilo de recarga lo repetiría en unos segundos con el mismo resultado).
    if let Some((lista, nombre_grupo)) = crate::config::cargar_proyectos(&ruta) {
        crate::servidor::aplicar_fuente(almacen, hub, &crate::servidor::FuenteProyectos { proyectos: lista, nombre_grupo, listar: None });
    }
    Ok(match r {
        Anadido::Nuevo(p) => format!("Proyecto '{}' guardado en config.toml", p.nombre),
        Anadido::Existente(p) => format!("'{}' ya estaba como proyecto", p.nombre),
    })
}

fn abrir_configuracion(hub: &Hub, tx: &Sender<Trama>, log: &Arc<Registro>) -> Result<String, String> {
    let ruta = tomar(&hub.config_ruta).clone().ok_or("no sé dónde está config.toml")?;
    crate::proyectos::asegurar_config(&ruta)?;
    let donde = ruta.display().to_string();
    let plantilla = tomar(&hub.editor).clone().unwrap_or_default();
    if plantilla.is_empty() {
        return Err(format!("el editor est\u{e1} desactivado (clave `editor`); abre a mano {donde}"));
    }
    let argv = editor::editor_argv(&plantilla, &donde, 1);
    let (tx2, log2, d2) = (tx.clone(), log.clone(), donde.clone());
    editor::lanzar(&argv, move |m| {
        log2.escribir(&format!("editor: {d2:?}: {m}"));
        let _ = tx2.send(Trama { tipo: Tipo::Datos, panel: 0, carga: format!("dakd: no se pudo abrir el editor: {m}. El archivo est\u{e1} en {d2}").into_bytes() });
    })
    .map_err(|m| format!("{m}. El archivo est\u{e1} en {donde}"))?;
    Ok(format!("Abriendo {donde}"))
}

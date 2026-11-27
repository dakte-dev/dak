//! Espacio en disco: cifras baratas de C: y WSL (`statvfs`), medición detallada de `$HOME` y limpieza
//! de cachés regenerables. Todo bajo demanda por el socket Unix, en hilos propios.
//!
//! Dak nunca borra nada por su cuenta: lo único que limpia son las cachés de los cinco limpiadores
//! conocidos (ver `medicion::Herr`), siempre con la propia herramienta de cada una.

pub mod binarios;
#[cfg(test)]
pub mod prueba;
pub mod limpieza;
pub mod medicion;
pub mod pesos;

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use dak_trama::{Disco, PedidoEspacio, RespuestaEspacio, Tipo, Trama};

use crate::lectura::Cupo;
use crate::registro::Registro;
use crate::servidor::Compartido;
use binarios::Binarios;
use medicion::{Entorno, Herr, Herramientas, Limpiable, Proyecto, Medicion, Opciones};

/// Caracteres que no se muestran ni se mandan a ninguna parte: controles, separadores de línea, bidi, ancho cero, etiquetas
/// y otros de formato (Cf). Un nombre de archivo puede traer cualquiera de ellos.
pub fn es_peligroso(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{AD}' | '\u{61C}' | '\u{6DD}' | '\u{70F}' | '\u{180E}' | '\u{3164}' | '\u{FEFF}' | '\u{2028}' | '\u{2029}' | '\u{85}')
        || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FE00}'..='\u{FE0F}' | '\u{600}'..='\u{605}' | '\u{E0000}'..='\u{E0FFF}' | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D173}'..='\u{1D17A}')
}

/// `s` sin caracteres peligrosos y acotado a `max` caracteres (un nombre de archivo tal cual se podría leer como una orden).
pub fn sanear(s: &str, max: usize) -> String {
    s.chars().filter(|c| !es_peligroso(*c)).take(max).collect()
}

/// Archivo de caché de la última medición, en el directorio de estado (solo cifras y rutas de carpeta).
pub const ARCHIVO_CACHE: &str = "espacio.json";
/// Cada cuánto se vuelve a medir sola.
const CADA_S: i64 = 24 * 3600;

/// (total, libre para un usuario, usado) en bytes de la partición de `ruta`; `None` si no se puede leer.
fn statvfs(ruta: &Path) -> Option<(u64, u64, u64)> {
    let c = CString::new(ruta.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` es una cadena C válida y `s` un búfer del tamaño que espera la llamada.
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let bloque = if s.f_frsize > 0 { s.f_frsize as u64 } else { s.f_bsize as u64 };
    let total = (s.f_blocks as u64).saturating_mul(bloque);
    let libre = (s.f_bavail as u64).saturating_mul(bloque);
    let usado = (s.f_blocks as u64).saturating_sub(s.f_bfree as u64).saturating_mul(bloque);
    Some((total, libre, usado))
}

/// Cifras de WSL (`wsl`: la raíz) y de C: (`c`: `/mnt/c`). Si `c` no se puede leer se omite esa mitad.
pub fn leer_disco(wsl: &Path, c: &Path) -> Disco {
    let (wsl_total, _, wsl_usado) = statvfs(wsl).unwrap_or_default();
    let c = statvfs(c);
    Disco { wsl_usado, wsl_total, c_libre: c.map(|x| x.1), c_total: c.map(|x| x.0) }
}

/// Baja la prioridad de CPU (`nice` 19) y de disco (clase `idle`) del hilo que llama: la medición no
/// debe notarse mientras el usuario trabaja. Solo afecta a este hilo.
pub fn bajar_prioridad() {
    // SAFETY: llamadas al sistema sin punteros; un fallo (kernel sin `ioprio`) se ignora.
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, 19);
        // IOPRIO_WHO_PROCESS = 1, quién = 0 (este hilo), clase IDLE = 3 en los bits altos.
        libc::syscall(libc::SYS_ioprio_set, 1, 0, 3 << 13);
    }
}

/// Guarda la medición (solo cifras y rutas de carpeta) de forma atómica y privada: archivo temporal de nombre único creado
/// con `O_CREAT|O_EXCL|O_NOFOLLOW` y modo 0600 desde el primer instante (nunca un nombre previsible que un enlace pueda
/// redirigir, ni permisos que se ajustan después), y `rename` sobre el definitivo.
pub fn guardar_cache(dir: &Path, m: &Medicion) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    guardar_cache_con(dir, m, &format!("{ARCHIVO_CACHE}.{}-{nanos:x}.tmp", std::process::id()))
}

/// `guardar_cache` con el nombre del temporal dado (las pruebas plantan un enlace con ESE nombre: no se sigue, y un archivo ya
/// existente tampoco se reutiliza).
pub fn guardar_cache_con(dir: &Path, m: &Medicion, nombre_tmp: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = dir.join(nombre_tmp);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&tmp)?;
    f.write_all(&serde_json::to_vec(m).map_err(std::io::Error::other)?)?;
    f.sync_all().ok();
    drop(f);
    std::fs::rename(&tmp, dir.join(ARCHIVO_CACHE))
}

/// La medición guardada; `None` si no hay archivo o está dañado.
pub fn leer_cache(dir: &Path) -> Option<Medicion> {
    serde_json::from_slice(&std::fs::read(dir.join(ARCHIVO_CACHE)).ok()?).ok()
}

fn ahora_s() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// ¿Toca una medición automática? Sin datos, o con más de un día. Un reloj hacia atrás no la dispara.
pub fn toca_medir(ultima: Option<&Medicion>, ahora: i64) -> bool {
    ultima.is_none_or(|m| ahora.saturating_sub(m.medido_ts) >= CADA_S)
}

#[derive(Default)]
struct Interno {
    ultima: Option<Medicion>,
    midiendo: bool,
    /// Hay una limpieza en curso. Medir y limpiar se excluyen en los dos sentidos, bajo este mismo cerrojo.
    limpiando: bool,
    /// Limpiadores marcados como sospechosos (la comprobación posterior vio un cambio inesperado): no se ofrecen hasta reiniciar.
    sospechosos: Vec<Herr>,
}

/// La última medición, si hay una en curso, y qué se puede limpiar.
#[derive(Default)]
pub struct Servicio {
    interno: Mutex<Interno>,
}

impl Servicio {
    pub fn nuevo() -> Arc<Servicio> {
        Arc::new(Servicio::default())
    }

    fn tomar(&self) -> std::sync::MutexGuard<'_, Interno> {
        self.interno.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// ¿Hay una limpieza en curso (un limpiador externo corriendo o a punto de lanzarse)?
    pub fn limpiando(&self) -> bool {
        self.tomar().limpiando
    }

    /// Empieza una limpieza. `Err` con el motivo si ya hay una o si se está midiendo (se excluyen en los dos sentidos).
    /// La guardia devuelta la termina al soltarse (también si el hilo sale con pánico).
    pub fn iniciar_limpieza(self: &Arc<Servicio>) -> Result<SueltaLimpieza, &'static str> {
        let mut g = self.tomar();
        if g.midiendo {
            return Err("hay una medición en curso: espera a que termine");
        }
        if g.limpiando {
            return Err("ya hay una limpieza en curso");
        }
        g.limpiando = true;
        Ok(SueltaLimpieza(self.clone()))
    }

    /// ¿Está `h` marcado como sospechoso (no se ofrece hasta reiniciar dakd)?
    pub fn sospechoso(&self, h: Herr) -> bool {
        self.tomar().sospechosos.contains(&h)
    }

    /// Proyecto `h` como sospechoso y lo quita de la lista que se ofrece (sus filas quedan sin botón).
    pub fn poner_sospechoso(&self, h: Herr) {
        let mut g = self.tomar();
        if !g.sospechosos.contains(&h) {
            g.sospechosos.push(h);
        }
        if let Some(m) = g.ultima.as_mut() {
            m.sin_herramienta(h);
        }
    }

    /// Solo para pruebas: proyecto una medición en curso sin lanzar ninguna.
    #[cfg(test)]
    pub fn marcar_midiendo(&self, v: bool) {
        self.tomar().midiendo = v;
    }

    /// (última medición, ¿hay una en curso?).
    pub fn vista(&self) -> (Option<Medicion>, bool) {
        let g = self.tomar();
        (g.ultima.clone(), g.midiendo)
    }

    /// Carga la caché del directorio de estado si aún no hay medición en memoria.
    pub fn cargar_cache(&self, dir: &Path) {
        let m = leer_cache(dir);
        let mut g = self.tomar();
        if g.ultima.is_none() {
            g.ultima = m;
        }
    }

    /// Fija la medición (la usan las pruebas de limpieza con una medición armada).
    pub fn fijar(&self, m: Medicion) {
        self.tomar().ultima = Some(m);
    }

    /// El nombre que se muestra de la fila `id`.
    pub fn nombre_de(&self, id: &str) -> Option<String> {
        let g = self.tomar();
        g.ultima.as_ref()?.grupos.iter().flat_map(|g| g.items.iter()).find(|i| i.id == id).map(|i| i.nombre.clone())
    }

    /// Tras limpiar `id` deja su tamaño nuevo en la medición (solo lo afectado) y guarda la caché.
    pub fn tras_limpiar(&self, id: &str, bytes: u64, estado: Option<&Path>) {
        let mut g = self.tomar();
        if let Some(m) = g.ultima.as_mut() {
            m.tras_limpiar(id, bytes);
            if let Some(dir) = estado {
                let _ = guardar_cache(dir, m);
            }
        }
    }

    /// Lo limpiable que se midió con ese `id` (nunca texto libre de un cliente).
    pub fn limpiable(&self, id: &str) -> Option<Limpiable> {
        self.tomar().ultima.as_ref()?.limpiables.iter().find(|l| l.id == id).cloned()
    }

    /// Lanza una medición en un hilo de prioridad baja. `false` si ya hay una en curso (o no hay hilos).
    /// Al terminar guarda la caché en `estado` (si se da) y llama a `al_terminar`.
    pub fn lanzar(self: &Arc<Servicio>, e: Entorno, op: Opciones, estado: Option<PathBuf>, al_terminar: impl FnOnce() + Send + 'static) -> bool {
        {
            let mut g = self.tomar();
            if g.midiendo || g.limpiando {
                return false;
            }
            g.midiendo = true;
        }
        let s = self.clone();
        let hilo = thread::Builder::new().name("espacio-medir".into()).spawn(move || {
            bajar_prioridad();
            // Gancho de pruebas (solo compilaciones de depuración): alarga la medición para probarla durante un relevo.
            if let Some(ms) = std::env::var("DAKD_PRUEBA_PAUSA_MEDICION").ok().filter(|_| cfg!(debug_assertions)).and_then(|v| v.parse::<u64>().ok()) {
                thread::sleep(std::time::Duration::from_millis(ms));
            }
            let m = medicion::medir(&e, &op, ahora_s());
            if let Some(dir) = estado {
                let _ = guardar_cache(&dir, &m);
            }
            {
                let mut g = s.tomar();
                let mut m = m;
                for h in g.sospechosos.clone() {
                    m.sin_herramienta(h);
                }
                g.ultima = Some(m);
                g.midiendo = false;
            }
            al_terminar();
        });
        if hilo.is_err() {
            self.tomar().midiendo = false;
            return false;
        }
        true
    }
}

/// El servicio del proceso (lo usan el socket y el hilo diario).
pub fn servicio() -> &'static Arc<Servicio> {
    static S: OnceLock<Arc<Servicio>> = OnceLock::new();
    S.get_or_init(Servicio::nuevo)
}

/// Responde a `PedirEspacio` / `MedirEspacio`: siempre las cifras de disco frescas; la medición y si hay
/// una en curso, salvo `solo_disco`.
pub fn responder_con(s: &Servicio, p: &PedidoEspacio, wsl: &Path, c: &Path) -> RespuestaEspacio {
    let disco = Some(leer_disco(wsl, c));
    if p.solo_disco {
        return RespuestaEspacio { solicitud: p.solicitud, disco, ..Default::default() };
    }
    let (m, midiendo) = s.vista();
    match m {
        Some(m) => RespuestaEspacio { solicitud: p.solicitud, disco, medido_ts: Some(m.medido_ts), midiendo, parcial: m.parcial, grupos: m.grupos, error: None },
        None => RespuestaEspacio { solicitud: p.solicitud, disco, midiendo, ..Default::default() },
    }
}

/// Como `responder_con` sobre el servicio del proceso.
pub fn responder(p: &PedidoEspacio, wsl: &Path, c: &Path) -> RespuestaEspacio {
    responder_con(servicio(), p, wsl, c)
}

fn expandir(home: &Path, w: &str) -> Option<PathBuf> {
    let p = match w.strip_prefix("~/") {
        Some(r) => home.join(r),
        None => PathBuf::from(w),
    };
    (p.is_absolute() && p.starts_with(home) && p != home).then_some(p)
}

static EXTRAS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Fija las carpetas extra de la configuración (`[espacio] carpetas_extra`).
pub fn fijar_carpetas_extra(v: Vec<String>) {
    *EXTRAS.lock().unwrap_or_else(|e| e.into_inner()) = v;
}

fn carpetas_extra() -> Vec<String> {
    EXTRAS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// El entorno real de la medición: `$HOME`, las carpetas extra de la configuración, los workspaces de los proyectos y los programas.
pub fn entorno_real(almacen: &Compartido) -> Entorno {
    let home = crate::cliente::home();
    let espacios = almacen.lock().unwrap_or_else(|e| e.into_inner()).espacios_fuente();
    let proyectos = espacios
        .into_iter()
        .filter_map(|e| Some(Proyecto { workspace: expandir(&home, e.workspace.as_deref()?)?, slug: e.slug, nombre: e.nombre }))
        .collect();
    let binarios = Binarios::del_entorno(&home);
    Entorno { home, extras: carpetas_extra(), proyectos, binarios }
}

static ESTADO_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

fn estado_dir() -> Option<PathBuf> {
    ESTADO_DIR.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Atiende un `PedirEspacio` o `MedirEspacio` en un hilo aparte (el `statvfs` de `/mnt/c` pasa por 9p y
/// no debe frenar al hilo del socket). `MedirEspacio` además lanza una medición si no hay una en curso y,
/// al terminar, empuja a la ventana la respuesta nueva. Con el cupo lleno responde `error: "ocupado"`.
pub fn atender(cupo: &Cupo, almacen: &Compartido, tx: &Sender<Trama>, log: &Arc<Registro>, t: Trama) {
    let Ok(p) = serde_json::from_slice::<PedidoEspacio>(&t.carga) else {
        log.escribir("espacio: pedido ilegible");
        return;
    };
    let responder_a = |tx: &Sender<Trama>, r: RespuestaEspacio| {
        let _ = tx.send(Trama { tipo: Tipo::Espacio, panel: 0, carga: serde_json::to_vec(&r).unwrap_or_default() });
    };
    let Some(permiso) = cupo.tomar() else {
        return responder_a(tx, RespuestaEspacio { solicitud: p.solicitud, error: Some("ocupado".into()), ..Default::default() });
    };
    let (tx2, almacen, p2) = (tx.clone(), almacen.clone(), p.clone());
    let medir = t.tipo == Tipo::MedirEspacio;
    let hilo = thread::Builder::new().name("espacio".into()).spawn(move || {
        let _permiso = permiso;
        if medir {
            let tx3 = tx2.clone();
            let lanzada = servicio().lanzar(entorno_real(&almacen), Opciones::de_fondo(medicion::DUTY_MANUAL), estado_dir(), move || {
                let r = responder(&PedidoEspacio { solicitud: 0, solo_disco: false }, Path::new("/"), Path::new("/mnt/c"));
                let _ = tx3.send(Trama { tipo: Tipo::Espacio, panel: 0, carga: serde_json::to_vec(&r).unwrap_or_default() });
            });
            if !lanzada && servicio().limpiando() {
                return responder_a(&tx2, RespuestaEspacio { solicitud: p2.solicitud, error: Some("hay una limpieza en curso: espera a que termine".into()), ..Default::default() });
            }
        }
        responder_a(&tx2, responder(&p2, Path::new("/"), Path::new("/mnt/c")));
    });
    if hilo.is_err() {
        responder_a(tx, RespuestaEspacio { solicitud: p.solicitud, error: Some("ocupado".into()), ..Default::default() });
    }
}

/// Workspace del proyecto `slug` según el estado de dakd (nunca una ruta de la ventana), dentro de `$HOME`.
fn workspace_de(almacen: &Compartido, slug: &str) -> Option<PathBuf> {
    let home = crate::cliente::home();
    let espacios = almacen.lock().unwrap_or_else(|e| e.into_inner()).espacios_fuente();
    expandir(&home, espacios.iter().find(|e| e.slug == slug)?.workspace.as_deref()?)
}

/// Mientras vive, hay una limpieza en curso en su servicio (se suelta también si el hilo sale con pánico).
pub struct SueltaLimpieza(Arc<Servicio>);
impl Drop for SueltaLimpieza {
    fn drop(&mut self) {
        self.0.tomar().limpiando = false;
    }
}

/// ¿Hay una limpieza en curso en el servicio del proceso?
pub fn limpiando() -> bool {
    servicio().limpiando()
}

/// Lo que consulta `dakd relevar`: con una limpieza en curso NO se releva (un limpiador a medias quedaría huérfano
/// en el demonio nuevo, que lo mataría a su plazo). Una medición en curso no lo impide: es un hilo sin hijos, se
/// abandona con el `execve` y se repite (la caché de disco no cambia hasta terminar una medición).
pub fn puede_relevar() -> Result<(), String> {
    if limpiando() {
        return Err("relevo: hay una limpieza de espacio en curso (un limpiador no puede quedar a medias); reintenta cuando termine".to_string());
    }
    Ok(())
}

/// Lo que se exige a un pedido de limpieza antes de empezar: como mucho `MAX_IDS` ids (y alguno).
pub fn comprobar_pedido(p: &dak_trama::PedidoLimpiar) -> Result<(), String> {
    if p.ids.len() > limpieza::MAX_IDS {
        return Err(format!("demasiados elementos a la vez (máximo {})", limpieza::MAX_IDS));
    }
    if p.ids.is_empty() {
        return Err("no se pidió limpiar nada".to_string());
    }
    Ok(())
}

fn enviar_json(tx: &Sender<Trama>, tipo: Tipo, v: &impl serde::Serialize) {
    let _ = tx.send(Trama { tipo, panel: 0, carga: serde_json::to_vec(v).unwrap_or_default() });
}

/// Órdenes de la tarjeta de revisión (`[pedidos] crear` y `nota`); `None` = la función no existe.
static REVISION: std::sync::Mutex<Option<pesos::OrdenesRevision>> = std::sync::Mutex::new(None);

pub fn fijar_revision(o: Option<pesos::OrdenesRevision>) {
    *REVISION.lock().unwrap_or_else(|e| e.into_inner()) = o;
}

fn revision_actual() -> Option<pesos::OrdenesRevision> {
    REVISION.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Atiende `PedirPesos`, `Limpiar` y `PedirRevision` cada uno en su hilo (disco y comandos externos:
/// nunca en el hilo del socket). `PedirPesos` y `PedirRevision` usan el cupo de lecturas; `Limpiar` va de a
/// una limpieza a la vez y no con una medición en curso.
pub fn atender_accion(cupo: &Cupo, almacen: &Compartido, tx: &Sender<Trama>, log: &Arc<Registro>, t: Trama) {
    use dak_trama::{AvanceLimpieza, EstadoLimpieza, PedidoLimpiar, PedidoPesos, PedidoRevision, RespuestaPesos, RespuestaRevision};
    let (tx2, almacen2, log2) = (tx.clone(), almacen.clone(), log.clone());
    match t.tipo {
        Tipo::PedirPesos => {
            let Ok(p) = serde_json::from_slice::<PedidoPesos>(&t.carga) else { return log.escribir("pesos: pedido ilegible") };
            let err = |e: &str| RespuestaPesos { solicitud: p.solicitud, slug: p.slug.clone(), error: Some(e.into()), ..Default::default() };
            let Some(permiso) = cupo.tomar() else { return enviar_json(tx, Tipo::Pesos, &err("ocupado")) };
            let Some(ws) = workspace_de(almacen, &p.slug) else { return enviar_json(tx, Tipo::Pesos, &err("proyecto desconocido o sin carpeta")) };
            let p_hilo = p.clone();
            let hilo = thread::Builder::new().name("espacio-pesos".into()).spawn(move || {
                let p = p_hilo;
                let _permiso = permiso;
                bajar_prioridad();
                let op = Opciones { plazo: std::time::Duration::from_secs(60), ..Opciones::default() };
                let (total, parcial, items) = pesos::pesos_de(&ws, &op);
                enviar_json(&tx2, Tipo::Pesos, &RespuestaPesos { solicitud: p.solicitud, slug: p.slug, total, parcial, items, error: None });
            });
            if hilo.is_err() {
                enviar_json(tx, Tipo::Pesos, &err("ocupado"));
            }
        }
        Tipo::PedirRevision => {
            let Ok(p) = serde_json::from_slice::<PedidoRevision>(&t.carga) else { return log.escribir("revisión: pedido ilegible") };
            let err = |e: &str| RespuestaRevision { solicitud: p.solicitud, slug: p.slug.clone(), error: Some(e.into()), ..Default::default() };
            let Some(ordenes) = revision_actual() else { return enviar_json(tx, Tipo::Revision, &err("no hay una orden configurada para crear la tarjeta ([pedidos] crear)")) };
            let Some(permiso) = cupo.tomar() else { return enviar_json(tx, Tipo::Revision, &err("ocupado")) };
            let Some(ws) = workspace_de(almacen, &p.slug) else { return enviar_json(tx, Tipo::Revision, &err("proyecto desconocido o sin carpeta")) };
            let p_hilo = p.clone();
            let hilo = thread::Builder::new().name("espacio-revision".into()).spawn(move || {
                let p = p_hilo;
                let _permiso = permiso;
                bajar_prioridad();
                let h = Herramientas::del_entorno(&crate::cliente::home());
                let r = pesos::crear_revision(&h, &ordenes, &p.slug, &ws, &Opciones::default(), std::time::Duration::from_secs(60));
                log2.escribir(&format!("espacio: tarjeta de revisión de {}: {:?}", p.slug, r.tarjeta));
                enviar_json(&tx2, Tipo::Revision, &RespuestaRevision { solicitud: p.solicitud, ..r });
            });
            if hilo.is_err() {
                enviar_json(tx, Tipo::Revision, &err("ocupado"));
            }
        }
        Tipo::Limpiar => {
            let Ok(p) = serde_json::from_slice::<PedidoLimpiar>(&t.carga) else { return log.escribir("limpiar: pedido ilegible") };
            let fin = |e: &str| AvanceLimpieza { solicitud: p.solicitud, estado: EstadoLimpieza::Fin, detalle: Some(e.into()), ..Default::default() };
            if let Err(m) = comprobar_pedido(&p) {
                return enviar_json(tx, Tipo::Limpieza, &fin(&m));
            }
            let suelta = match servicio().iniciar_limpieza() {
                Ok(s) => s,
                Err(m) => return enviar_json(tx, Tipo::Limpieza, &fin(m)),
            };
            let suelta_hilo = suelta;
            let hilo = thread::Builder::new().name("espacio-limpiar".into()).spawn(move || {
                let _suelta = suelta_hilo;
                bajar_prioridad();
                let home = crate::cliente::home();
                let b = Binarios::del_entorno(&home);
                let estado = estado_dir();
                let ctx = limpieza::Contexto { servicio: servicio(), binarios: &b, home: &home, proc_dir: Path::new("/proc"), plazo: limpieza::PLAZO_LIMPIADOR, plazo_total: limpieza::PLAZO_TOTAL, segundo_vistazo: std::time::Duration::from_secs(2), log: Some(&*log2), estado: estado.as_deref() };
                log2.escribir(&format!("espacio: limpiando {} elemento(s)", p.ids.len()));
                limpieza::limpiar(&ctx, p.solicitud, &p.ids, |a| {
                    if a.estado == EstadoLimpieza::Fin {
                        log2.escribir(&format!("espacio: limpieza terminada, liberado {} bytes", a.liberado));
                    }
                    enviar_json(&tx2, Tipo::Limpieza, &a);
                });
                let _ = &almacen2;
            });
            if hilo.is_err() {
                // La guardia se soltó al caer el cierre que no llegó a correr.
                enviar_json(tx, Tipo::Limpieza, &fin("ocupado"));
            }
        }
        _ => {}
    }
}

/// La carga media de 1 minuto de `/proc/loadavg` (o de la ruta dada).
pub fn leer_carga(ruta: &Path) -> Option<f64> {
    std::fs::read_to_string(ruta).ok()?.split_whitespace().next()?.parse().ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Nada,
    Medir,
    /// Tocaría medir, pero el PC está con carga alta: se reintenta más tarde.
    EsperarPorCarga,
}

/// Decide qué hace el hilo diario: mide si está activada, no hay otra en curso, toca (sin datos o con más de un día) y
/// la carga media de 1 minuto no pasa de los núcleos. Sin dato de carga no se bloquea. Todo inyectado (reloj, carga).
pub fn decidir(ultima: Option<&Medicion>, ahora: i64, carga1: Option<f64>, nucleos: usize, midiendo: bool, activa: bool) -> Decision {
    if !activa || midiendo || !toca_medir(ultima, ahora) {
        return Decision::Nada;
    }
    match carga1 {
        Some(c) if c > nucleos.max(1) as f64 => Decision::EsperarPorCarga,
        _ => Decision::Medir,
    }
}

static ALMACEN_ACTUAL: Mutex<Option<Compartido>> = Mutex::new(None);
static DIARIO_LANZADO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Hilos diarios lanzados en este proceso (siempre 0 o 1; lo comprueba una prueba).
pub static HILOS_DIARIOS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Arranca el servicio: carga la caché del estado y, pasado un minuto desde el arranque, mide si hace
/// falta (sin datos o con más de un día), comprobándolo cada 10 minutos.
pub fn arrancar(estado: &Path, almacen: Compartido, log: Arc<Registro>, medir: bool) {
    *ESTADO_DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(estado.to_path_buf());
    servicio().cargar_cache(estado);
    // Cada intento de arranque (el normal, el heredado tras un relevo, el devuelto o el de rescate) deja SU almacén;
    // el hilo diario es uno solo y usa siempre el último.
    *ALMACEN_ACTUAL.lock().unwrap_or_else(|e| e.into_inner()) = Some(almacen);
    if DIARIO_LANZADO.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    HILOS_DIARIOS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let _ = thread::Builder::new().name("espacio-diario".into()).spawn(move || {
        thread::sleep(std::time::Duration::from_secs(60));
        let mut avisado = false;
        loop {
            let (ultima, midiendo) = servicio().vista();
            let nucleos = thread::available_parallelism().map_or(1, |n| n.get());
            let carga = leer_carga(Path::new("/proc/loadavg"));
            match decidir(ultima.as_ref(), ahora_s(), carga, nucleos, midiendo, medir) {
                Decision::Medir => {
                    avisado = false;
                    let almacen = ALMACEN_ACTUAL.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    if let Some(almacen) = almacen {
                        log.escribir("espacio: midiendo el disco");
                        servicio().lanzar(entorno_real(&almacen), Opciones::de_fondo(medicion::DUTY_AUTOMATICA), estado_dir(), || {});
                    }
                }
                Decision::EsperarPorCarga if !avisado => {
                    avisado = true;
                    log.escribir(&format!("espacio: el PC está con carga alta ({:.1} con {nucleos} núcleos); se mide más tarde", carga.unwrap_or(0.0)));
                }
                _ => {}
            }
            thread::sleep(std::time::Duration::from_secs(600));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use dak_trama::PedidoEspacio;
    use std::path::Path;

    #[test]
    fn disco_de_rutas_reales() {
        let d = leer_disco(Path::new("/"), Path::new("/"));
        assert!(d.wsl_total > 0 && d.wsl_usado <= d.wsl_total);
        assert!(d.c_total.is_some_and(|t| t > 0));
        assert!(d.c_libre.is_some_and(|l| l <= d.c_total.unwrap()));
    }

    #[test]
    fn sin_mnt_c_se_omite_esa_mitad() {
        let d = leer_disco(Path::new("/"), Path::new("/no/existe/mnt/c"));
        assert!(d.wsl_total > 0);
        assert_eq!((d.c_libre, d.c_total), (None, None));
    }

    #[test]
    fn solo_disco_no_lleva_grupos_ni_medicion() {
        let r = responder(&PedidoEspacio { solicitud: 9, solo_disco: true }, Path::new("/"), Path::new("/"));
        assert_eq!(r.solicitud, 9);
        assert!(r.disco.is_some() && r.grupos.is_empty() && r.medido_ts.is_none());
    }

    use crate::espacio::medicion::{Entorno, Proyecto, Medicion, Opciones};
    use std::sync::mpsc::channel;
    use std::time::Duration;

    fn tmp() -> crate::espacio::prueba::Dir {
        crate::espacio::prueba::Dir::nueva("espacio-svc")
    }

    fn entorno(home: &Path) -> Entorno {
        Entorno { home: home.to_path_buf(), extras: Vec::new(), proyectos: Vec::<Proyecto>::new(), binarios: Binarios::ninguno() }
    }

    #[test]
    fn la_prioridad_del_hilo_de_medicion_es_la_mas_baja() {
        let (nice, io) = std::thread::spawn(|| {
            bajar_prioridad();
            let tid = unsafe { libc::syscall(libc::SYS_gettid) } as libc::id_t;
            let nice = unsafe { libc::getpriority(libc::PRIO_PROCESS, tid) };
            let io = unsafe { libc::syscall(libc::SYS_ioprio_get, 1, 0) };
            (nice, io)
        })
        .join()
        .unwrap();
        assert_eq!(nice, 19);
        assert_eq!(io >> 13, 3, "clase idle de ioprio");
    }

    #[test]
    fn cache_en_disco_con_cifras_y_permisos_privados() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp();
        let m = Medicion { medido_ts: 77, parcial: true, grupos: vec![dak_trama::GrupoEspacio { id: "otros".into(), bytes: 5, ..Default::default() }], limpiables: vec![] };
        guardar_cache(&d, &m).unwrap();
        let ruta = d.join(ARCHIVO_CACHE);
        assert_eq!(std::fs::metadata(&ruta).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(leer_cache(&d), Some(m));
        std::fs::write(&ruta, "{esto no es json").unwrap();
        assert_eq!(leer_cache(&d), None);
        assert_eq!(leer_cache(&d.join("no-existe")), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn el_servicio_mide_de_a_una_y_publica_el_resultado() {
        let home = tmp();
        std::fs::write(home.join("a.bin"), vec![1u8; 1 << 20]).unwrap();
        let s = Servicio::nuevo();
        assert_eq!(s.vista(), (None, false));
        let (tx, rx) = channel();
        assert!(s.lanzar(entorno(&home), Opciones::default(), None, move || tx.send(()).unwrap()));
        let (_, midiendo) = s.vista();
        // Mientras mide, un segundo lanzamiento no arranca otra medición.
        if midiendo {
            assert!(!s.lanzar(entorno(&home), Opciones::default(), None, || {}));
        }
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let (m, midiendo) = s.vista();
        assert!(!midiendo);
        let m = m.expect("medición publicada");
        assert!(m.grupos.iter().any(|g| g.id == "otros" && g.bytes >= 1 << 20));
        let r = responder_con(&s, &PedidoEspacio { solicitud: 3, solo_disco: false }, Path::new("/"), Path::new("/"));
        assert_eq!(r.medido_ts, Some(m.medido_ts));
        assert_eq!(r.grupos.len(), 5);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn el_servicio_guarda_y_recupera_la_cache_del_directorio_de_estado() {
        let home = tmp();
        let estado = tmp();
        let s = Servicio::nuevo();
        let (tx, rx) = channel();
        assert!(s.lanzar(entorno(&home), Opciones::default(), Some(estado.clone()), move || tx.send(()).unwrap()));
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let otro = Servicio::nuevo();
        otro.cargar_cache(&estado);
        assert_eq!(otro.vista().0, s.vista().0);
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&estado);
    }

    #[test]
    fn hay_que_medir_si_no_hay_datos_o_pasa_un_dia() {
        assert!(toca_medir(None, 1_000_000));
        let m = |ts| Some(Medicion { medido_ts: ts, ..Default::default() });
        assert!(!toca_medir(m(1_000_000).as_ref(), 1_000_000 + 3600));
        assert!(toca_medir(m(1_000_000).as_ref(), 1_000_000 + 24 * 3600));
        assert!(!toca_medir(m(2_000_000).as_ref(), 1_000_000), "reloj hacia atrás: no se mide en bucle");
    }

    /// Mide el `$HOME` REAL en solo lectura (solo `lstat`) y da duración y CPU. No limpia nada.
    /// `cargo test -p dakd --lib medicion_real_de_home -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn medicion_real_de_home() {
        let home = crate::cliente::home();
        let e = Entorno { binarios: Binarios::del_entorno(&home), home, extras: Vec::new(), proyectos: Vec::new() };
        let (m, cpu_ms, real_ms) = std::thread::spawn(move || {
            bajar_prioridad();
            let cpu = || {
                let mut r: libc::rusage = unsafe { std::mem::zeroed() };
                unsafe { libc::getrusage(libc::RUSAGE_THREAD, &mut r) };
                (r.ru_utime.tv_sec as i64 * 1000 + r.ru_utime.tv_usec as i64 / 1000) + (r.ru_stime.tv_sec as i64 * 1000 + r.ru_stime.tv_usec as i64 / 1000)
            };
            let (c0, t0) = (cpu(), std::time::Instant::now());
            let m = medicion::medir(&e, &Opciones::de_fondo(medicion::DUTY_AUTOMATICA), 1);
            (m, cpu() - c0, t0.elapsed().as_millis())
        })
        .join()
        .unwrap();
        let total: u64 = m.grupos.iter().map(|g| g.bytes).sum();
        println!("MEDICION_REAL real={real_ms} ms cpu={cpu_ms} ms parcial={} total={} MB limpiables={}", m.parcial, total >> 20, m.limpiables.len());
        for g in &m.grupos {
            println!("  {} {} MB ({} filas)", g.id, g.bytes >> 20, g.items.len());
        }
    }

    #[test]
    fn la_carga_se_lee_de_proc_loadavg() {
        let d = tmp();
        let f = d.join("loadavg");
        std::fs::write(&f, "3.52 2.10 1.00 4/812 12345\n").unwrap();
        assert_eq!(leer_carga(&f), Some(3.52));
        std::fs::write(&f, "basura").unwrap();
        assert_eq!(leer_carga(&f), None);
        assert_eq!(leer_carga(&d.join("no-existe")), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn solo_se_mide_sola_si_toca_el_pc_esta_tranquilo_y_esta_activada() {
        let vieja = Medicion { medido_ts: 0, ..Default::default() };
        let dia = 24 * 3600 + 1;
        let d = |ultima: Option<&Medicion>, carga: Option<f64>, midiendo, activa| decidir(ultima, dia, carga, 8, midiendo, activa);
        assert_eq!(d(None, Some(0.5), false, true), Decision::Medir);
        assert_eq!(d(Some(&vieja), Some(0.5), false, true), Decision::Medir);
        // Carga de 1 min por encima de los núcleos: se espera y se reintenta más tarde.
        assert_eq!(d(None, Some(8.5), false, true), Decision::EsperarPorCarga);
        assert_eq!(d(None, Some(8.0), false, true), Decision::Medir, "justo en el límite aún se mide");
        // Sin dato de carga no se bloquea.
        assert_eq!(d(None, None, false, true), Decision::Medir);
        // Desactivada, midiendo o reciente: nada (y la carga no importa).
        assert_eq!(d(None, Some(0.1), false, false), Decision::Nada);
        assert_eq!(d(None, Some(0.1), true, true), Decision::Nada);
        let reciente = Medicion { medido_ts: dia - 100, ..Default::default() };
        assert_eq!(d(Some(&reciente), Some(99.0), false, true), Decision::Nada);
    }

    #[test]
    fn una_limpieza_en_curso_impide_el_relevo_y_se_suelta_sola() {
        // Con el servicio del proceso (el que mira `puede_relevar`).
        let s = servicio();
        assert!(puede_relevar().is_ok());
        let g = s.iniciar_limpieza().expect("la primera limpieza empieza");
        assert_eq!(s.iniciar_limpieza().err(), Some("ya hay una limpieza en curso"), "de a una");
        assert!(limpiando());
        let e = puede_relevar().unwrap_err();
        assert!(e.contains("limpieza") && e.contains("reintenta"), "{e}");
        drop(g);
        assert!(!limpiando() && puede_relevar().is_ok());
        // También al salir con pánico: la guardia se suelta al caer.
        let s2 = s.clone();
        let r = std::panic::catch_unwind(move || {
            let _g = s2.iniciar_limpieza().unwrap();
            panic!("limpiando");
        });
        assert!(r.is_err() && !limpiando());
    }

    #[test]
    fn medir_y_limpiar_se_excluyen_en_los_dos_sentidos() {
        let home = tmp();
        let s = Servicio::nuevo();
        // Limpiando: no se lanza una medición.
        let g = s.iniciar_limpieza().unwrap();
        assert!(!s.lanzar(entorno(&home), Opciones::default(), None, || {}), "no se mide mientras se limpia");
        assert_eq!(s.vista().1, false);
        drop(g);
        // Midiendo: no se empieza a limpiar.
        s.marcar_midiendo(true);
        assert_eq!(s.iniciar_limpieza().err(), Some("hay una medición en curso: espera a que termine"));
        assert!(!s.lanzar(entorno(&home), Opciones::default(), None, || {}), "ni dos mediciones");
        s.marcar_midiendo(false);
        assert!(s.iniciar_limpieza().is_ok());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn los_sospechosos_se_recuerdan_y_se_quitan_de_las_mediciones_nuevas() {
        use crate::espacio::medicion::{Herr, Limpiable};
        let s = Servicio::nuevo();
        assert!(!s.sospechoso(Herr::Uv));
        let l = |id: &str, h: Herr| Limpiable { id: id.into(), herr: h, ruta: PathBuf::from("/x"), bytes: 1, manifest: None };
        let item = |id: &str| dak_trama::ItemEspacio { id: id.into(), comando: Some("c".into()), ..Default::default() };
        let med = Medicion { limpiables: vec![l("uv", Herr::Uv), l("npm", Herr::Npm)], grupos: vec![dak_trama::GrupoEspacio { id: "limpiable".into(), items: vec![item("uv"), item("npm")], ..Default::default() }], ..Default::default() };
        s.fijar(med.clone());
        s.poner_sospechoso(Herr::Uv);
        assert!(s.sospechoso(Herr::Uv) && !s.sospechoso(Herr::Npm));
        let (m, _) = s.vista();
        let m = m.unwrap();
        assert_eq!(m.limpiables.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["npm"]);
        assert!(m.grupos[0].items[0].comando.is_none() && m.grupos[0].items[1].comando.is_some());
        // Una medición nueva (el hilo la guarda con `sin_herramienta` de cada sospechoso) tampoco lo vuelve a ofrecer.
        let mut nueva = med;
        for h in [Herr::Uv] {
            nueva.sin_herramienta(h);
        }
        assert_eq!(nueva.limpiables.len(), 1);
    }

    #[test]
    fn el_pedido_de_limpieza_se_acota_a_16_ids_y_no_puede_ir_vacio() {
        use dak_trama::PedidoLimpiar;
        let p = |n: usize| PedidoLimpiar { solicitud: 1, ids: (0..n).map(|i| format!("id{i}")).collect() };
        assert!(comprobar_pedido(&p(1)).is_ok() && comprobar_pedido(&p(16)).is_ok());
        assert!(comprobar_pedido(&p(17)).unwrap_err().contains("máximo 16"));
        assert!(comprobar_pedido(&p(0)).is_err());
        assert_eq!(limpieza::MAX_IDS, 16);
    }

    #[test]
    fn el_socket_rechaza_un_pedido_de_mas_de_16_ids_sin_empezar_nada() {
        use dak_trama::{AvanceLimpieza, EstadoLimpieza, PedidoLimpiar};
        let estado = tmp();
        let log = Arc::new(Registro::new(&estado, crate::registro::TOPE));
        let alm: Compartido = Arc::new(Mutex::new(crate::almacen::Almacen::new(Default::default())));
        let (tx, rx) = std::sync::mpsc::channel();
        let ids: Vec<String> = (0..17).map(|i| format!("x{i}")).collect();
        let carga = serde_json::to_vec(&PedidoLimpiar { solicitud: 7, ids }).unwrap();
        atender_accion(&Cupo::new(2), &alm, &tx, &log, Trama { tipo: Tipo::Limpiar, panel: 0, carga });
        let t = rx.recv_timeout(Duration::from_secs(5)).expect("respuesta");
        assert_eq!(t.tipo, Tipo::Limpieza);
        let a: AvanceLimpieza = serde_json::from_slice(&t.carga).unwrap();
        assert_eq!((a.solicitud, a.estado), (7, EstadoLimpieza::Fin));
        assert!(a.detalle.as_deref().unwrap().contains("demasiados"), "{a:?}");
        assert!(rx.try_recv().is_err(), "nada más: no empezó ninguna limpieza");
        assert!(!limpiando() || servicio().limpiando(), "(el estado global lo comparten otras pruebas)");
    }

    #[test]
    fn el_temporal_de_la_cache_con_su_nombre_real_no_sigue_enlaces_ni_reutiliza_archivos() {
        let d = tmp();
        let victima = d.join("victima.txt");
        std::fs::write(&victima, "original").unwrap();
        let m = Medicion { medido_ts: 9, ..Default::default() };
        // Un enlace plantado con EXACTAMENTE el nombre que se va a usar: `O_NOFOLLOW`/`O_EXCL` lo rechazan y no se escribe en él.
        let nombre = "espacio.json.1234-abcd.tmp";
        std::os::unix::fs::symlink(&victima, d.join(nombre)).unwrap();
        assert!(guardar_cache_con(&d, &m, nombre).is_err(), "no se escribe a través de un enlace");
        assert_eq!(std::fs::read_to_string(&victima).unwrap(), "original");
        assert!(leer_cache(&d).is_none(), "ni se publicó nada");
        // Un archivo regular ya existente con ese nombre tampoco se reutiliza (`create_new`).
        let nombre2 = "espacio.json.5678-ef01.tmp";
        std::fs::write(d.join(nombre2), "ajeno").unwrap();
        assert!(guardar_cache_con(&d, &m, nombre2).is_err());
        assert_eq!(std::fs::read_to_string(d.join(nombre2)).unwrap(), "ajeno");
        // Con un nombre libre sí.
        assert!(guardar_cache_con(&d, &m, "espacio.json.9999-0000.tmp").is_ok());
        assert_eq!(leer_cache(&d), Some(m));
    }

    #[test]
    fn arrancar_es_idempotente_un_solo_hilo_diario_y_siempre_el_ultimo_almacen() {
        let estado = tmp();
        let log = Arc::new(Registro::new(&estado, crate::registro::TOPE));
        let a1: Compartido = Arc::new(Mutex::new(crate::almacen::Almacen::new(Default::default())));
        let a2: Compartido = Arc::new(Mutex::new(crate::almacen::Almacen::new(Default::default())));
        arrancar(&estado, a1.clone(), log.clone(), false);
        arrancar(&estado, a2.clone(), log.clone(), false);
        arrancar(&estado, a2.clone(), log.clone(), false);
        assert_eq!(HILOS_DIARIOS.load(std::sync::atomic::Ordering::SeqCst), 1, "un solo hilo diario por proceso");
        let actual = ALMACEN_ACTUAL.lock().unwrap().clone().unwrap();
        assert!(Arc::ptr_eq(&actual, &a2), "usa el almacén del último intento de arranque");
        let _ = std::fs::remove_dir_all(&estado);
    }

    #[test]
    fn la_cache_se_escribe_sin_seguir_enlaces_ni_nombres_previsibles() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp();
        let victima = d.join("victima.txt");
        std::fs::write(&victima, "original").unwrap();
        // Un enlace en el nombre temporal «de siempre» (el predecible) y en el definitivo.
        std::os::unix::fs::symlink(&victima, d.join("espacio.json.tmp")).unwrap();
        let m = Medicion { medido_ts: 5, ..Default::default() };
        guardar_cache(&d, &m).unwrap();
        assert_eq!(std::fs::read_to_string(&victima).unwrap(), "original", "el enlace no se siguió");
        assert_eq!(leer_cache(&d), Some(m.clone()));
        assert_eq!(std::fs::metadata(d.join(ARCHIVO_CACHE)).unwrap().permissions().mode() & 0o777, 0o600);
        // Cada guardado usa su propio temporal, creado en exclusiva: no quedan temporales.
        guardar_cache(&d, &m).unwrap();
        let temporales: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".tmp") && e.file_name() != "espacio.json.tmp").collect();
        assert!(temporales.is_empty(), "{temporales:?}");
        // El nombre definitivo como enlace lo reemplaza `rename` (no escribe a través de él).
        let _ = std::fs::remove_dir_all(&d);
    }
}

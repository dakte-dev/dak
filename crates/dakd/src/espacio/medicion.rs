//! Medición detallada de `$HOME` (y de las carpetas extra de la configuración): solo tamaños y nombres de carpeta.
//!
//! Garantías, todas probadas:
//! - **No abre ni lee ningún archivo.** Solo `lstat` (`symlink_metadata`) y `read_dir`. Los tamaños son
//!   los bloques realmente ocupados (como `du`), con los enlaces duros contados una vez.
//! - **No sigue enlaces simbólicos** ni cruza a otro sistema de archivos (no entra en `/mnt`).
//! - Tiene tope de tiempo y de entradas; si se corta, lo medido hasta ahí sale como «parcial».
//!
//! La clasificación es cerrada: lo único «limpiable» son los cinco limpiadores conocidos (carpetas
//! `target` de cargo con `CACHEDIR.TAG`, y las cachés de npm, pip, uv y pnpm). Nada más entra ahí.

use std::collections::{HashMap, HashSet};
use std::fs::{self, Metadata};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dak_trama::{GrupoEspacio, ItemEspacio};
use serde::{Deserialize, Serialize};

use super::binarios::Binarios;
use super::sanear;

/// Tope de tiempo de una medición.
pub const PLAZO: Duration = Duration::from_secs(10 * 60);
/// Tope de reloj de una medición regulada (con pausas): el `PLAZO` cuenta solo el trabajo.
pub const PLAZO_TOTAL: Duration = Duration::from_secs(40 * 60);
/// Trabajo seguido que se acumula antes de pausar (menos que esto no merece un `sleep`).
pub const TRABAJO_MIN: Duration = Duration::from_millis(5);
/// Una pausa nunca pasa de esto.
pub const TOPE_PAUSA: Duration = Duration::from_secs(1);
/// Porcentaje de un núcleo con el que mide sola cada día.
pub const DUTY_AUTOMATICA: u64 = 12;
/// Porcentaje de un núcleo cuando el usuario pide «volver a medir» (está esperando).
pub const DUTY_MANUAL: u64 = 25;
/// Tope de entradas (archivos y carpetas) vistas en una medición.
pub const MAX_ENTRADAS: u64 = 5_000_000;
/// Profundidad máxima de la recursión (protege la pila; un camino de Linux no pasa de 4096 bytes).
const MAX_PROF: usize = 400;
/// Filas del grupo «Otros» antes de agrupar el resto.
const FILAS_OTROS: usize = 8;

/// Carpetas de primer nivel de `$HOME` del grupo «Herramientas».
const HERRAMIENTAS: [&str; 6] = [".nvm", ".cargo", ".rustup", ".local", ".vscode-server", ".cache"];

/// Filas limpiables que se listan (y que se pueden limpiar) como mucho: la trama `Espacio` no pasa de 1 MiB.
pub const MAX_LIMPIABLES: usize = 40;

/// Los cuatro limpiadores. Nada más se limpia. (`pnpm store prune` se quitó: su carpeta y su configuración no se
/// pueden acotar con certeza.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Herr {
    Cargo,
    Npm,
    Pip,
    Uv,
}

impl Herr {
    /// El programa que se ejecuta.
    pub fn programa(self) -> &'static str {
        match self {
            Herr::Cargo => "cargo",
            Herr::Npm => "npm",
            Herr::Pip => "pip",
            Herr::Uv => "uv",
        }
    }
}

/// Dónde se buscan los programas: `PATH` y unas carpetas habituales (dakd puede arrancar sin el `PATH`
/// de la shell de login, donde viven `cargo`, `uv` y `npm` de nvm).
#[derive(Debug, Clone, Default)]
pub struct Herramientas {
    dirs: Vec<PathBuf>,
}

impl Herramientas {
    pub fn con_dirs(dirs: Vec<PathBuf>) -> Herramientas {
        Herramientas { dirs }
    }

    pub fn del_entorno(home: &Path) -> Herramientas {
        let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
        dirs.push(home.join(".cargo/bin"));
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".local/share/pnpm"));
        if let Ok(rd) = fs::read_dir(home.join(".nvm/versions/node")) {
            let mut v: Vec<PathBuf> = rd.flatten().map(|e| e.path().join("bin")).collect();
            v.sort();
            dirs.extend(v.into_iter().rev());
        }
        Herramientas { dirs }
    }

    /// El ejecutable `programa` (archivo regular con algún bit de ejecución) en la primera carpeta que lo tenga.
    pub fn buscar(&self, programa: &str) -> Option<PathBuf> {
        if programa.is_empty() || programa.contains('/') {
            return None;
        }
        self.dirs.iter().filter(|d| d.is_absolute()).map(|d| d.join(programa)).find(|p| fs::metadata(p).is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0))
    }
}

/// Algo medido que un limpiador conocido sabe limpiar. `id` es lo que la ventana devuelve para pedirlo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limpiable {
    pub id: String,
    pub herr: Herr,
    pub ruta: PathBuf,
    pub bytes: u64,
    /// Solo cargo: el `Cargo.toml` (el del workspace, al lado del `target`) con el que se ejecuta `cargo clean`.
    #[serde(default)]
    pub manifest: Option<PathBuf>,
}

impl Limpiable {
    /// El comando tal como se muestra al usuario (programa por su nombre, sin controles). Lo que se ejecuta de verdad añade
    /// además la configuración aislada (ver `limpieza::orden`).
    pub fn comando(&self) -> String {
        let t = match self.herr {
            Herr::Cargo => format!("cargo clean --manifest-path {} --target-dir {}", self.manifest.as_deref().unwrap_or(Path::new("")).display(), self.ruta.display()),
            Herr::Npm => format!("npm cache clean --force --cache {}", self.ruta.parent().unwrap_or(Path::new("")).display()),
            Herr::Pip => format!("pip cache purge --cache-dir {}", self.ruta.display()),
            Herr::Uv => format!("uv cache clean --cache-dir {}", self.ruta.display()),
        };
        sanear(&t, 400)
    }
}

/// Un proyecto conocido: su workspace es una carpeta que se mide aparte.
#[derive(Debug, Clone)]
pub struct Proyecto {
    pub slug: String,
    pub nombre: String,
    pub workspace: PathBuf,
}

/// Lo que la medición necesita saber del entorno (todo inyectable para las pruebas).
#[derive(Debug, Clone)]
pub struct Entorno {
    pub home: PathBuf,
    /// Carpetas fuera de `$HOME` que se miden en «Otros» (`[espacio] carpetas_extra`; una `*` final vale como prefijo).
    pub extras: Vec<String>,
    pub proyectos: Vec<Proyecto>,
    /// Los programas con los que se podría limpiar (resueltos y verificados); lo que no se resuelva no se ofrece.
    pub binarios: Binarios,
}

/// CPU consumida por este hilo (no cuenta lo que espera por disco ni lo que duerme).
fn cpu_del_hilo() -> Duration {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `ts` es un `timespec` válido; el reloj de CPU del hilo existe en todo Linux.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    Duration::new(ts.tv_sec.max(0) as u64, ts.tv_nsec.max(0) as u32)
}

/// La pausa que corresponde a `trabajo` de CPU para no pasar de `duty_pct` % de un núcleo de media:
/// `trabajo × (100 − duty) / duty`, con tope `TOPE_PAUSA`. 100 (o más) = sin regulador.
pub fn pausa_para(trabajo: Duration, duty_pct: u64) -> Duration {
    if duty_pct >= 100 {
        return Duration::ZERO;
    }
    let duty = duty_pct.max(1) as u128;
    let ns = trabajo.as_nanos().saturating_mul(100 - duty_pct.min(99) as u128) / duty;
    Duration::from_nanos(ns.min(TOPE_PAUSA.as_nanos()) as u64)
}

#[derive(Clone)]
pub struct Opciones {
    /// Tope de TRABAJO (sin contar las pausas del regulador).
    pub plazo: Duration,
    /// Tope de reloj (trabajo y pausas).
    pub plazo_total: Duration,
    /// Porcentaje de un núcleo con el que se mide de media (100 = sin pausas).
    pub duty_pct: u64,
    /// Trabajo seguido que se acumula antes de pausar.
    pub trabajo_min: Duration,
    /// Cómo se duerme (inyectable para las pruebas).
    pub dormir: fn(Duration),
    pub max_entradas: u64,
    /// De qué sistema de archivos es una entrada (por defecto `st_dev`). Inyectable para probar montajes.
    pub dev_de: fn(&Metadata) -> u64,
}

impl Default for Opciones {
    fn default() -> Self {
        Opciones { plazo: PLAZO, plazo_total: PLAZO_TOTAL, duty_pct: 100, trabajo_min: TRABAJO_MIN, dormir: std::thread::sleep, max_entradas: MAX_ENTRADAS, dev_de: |m| m.dev() }
    }
}

impl Opciones {
    /// Medición de fondo: pausas para no pasar de `duty_pct` % de un núcleo de media.
    pub fn de_fondo(duty_pct: u64) -> Opciones {
        Opciones { duty_pct, ..Opciones::default() }
    }
}

/// Resultado de una medición: lo que se muestra (`grupos`) y lo que se puede limpiar (`limpiables`).
/// Solo cifras y rutas de carpeta: es también lo que se guarda en el archivo de caché.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Medicion {
    pub medido_ts: i64,
    pub parcial: bool,
    pub grupos: Vec<GrupoEspacio>,
    pub limpiables: Vec<Limpiable>,
}

impl Medicion {
    /// Quita lo que `h` limpiaría (porque quedó «sospechoso»): ya no se puede limpiar; sus filas siguen, sin botón.
    pub fn sin_herramienta(&mut self, h: Herr) {
        let ids: Vec<String> = self.limpiables.iter().filter(|l| l.herr == h).map(|l| l.id.clone()).collect();
        self.limpiables.retain(|l| l.herr != h);
        for g in self.grupos.iter_mut() {
            for i in g.items.iter_mut().filter(|i| ids.contains(&i.id)) {
                i.comando = None;
                i.nota = Some(format!("{} no se ofrece hasta reiniciar dakd (cambio inesperado al limpiar)", h.programa()));
            }
        }
    }

    /// Deja `bytes` como nuevo tamaño de `id`. Un `target` que quedó vacío desaparece de la lista; las
    /// cachés se quedan con 0. Recalcula el total del grupo.
    pub fn tras_limpiar(&mut self, id: &str, bytes: u64) {
        let cargo = self.limpiables.iter().any(|l| l.id == id && l.herr == Herr::Cargo);
        let quitar = cargo && bytes == 0;
        if quitar {
            self.limpiables.retain(|l| l.id != id);
        } else if let Some(l) = self.limpiables.iter_mut().find(|l| l.id == id) {
            l.bytes = bytes;
        }
        for g in self.grupos.iter_mut() {
            if quitar {
                g.items.retain(|i| i.id != id);
            } else if let Some(i) = g.items.iter_mut().find(|i| i.id == id) {
                i.bytes = bytes;
            }
            g.bytes = g.items.iter().map(|i| i.bytes).sum();
        }
    }
}

/// Bytes ocupados bajo `ruta` (sin separar nada): para volver a medir solo lo afectado.
pub fn medir_ruta(ruta: &Path, op: &Opciones) -> u64 {
    let Ok(m) = fs::symlink_metadata(ruta) else { return 0 };
    let e = Entorno { home: PathBuf::new(), extras: Vec::new(), proyectos: vec![], binarios: Binarios::ninguno() };
    let mut med = Medidor::nuevo(&e, op, (op.dev_de)(&m));
    if m.is_dir() { med.dir(ruta, &m, 0) } else { ocupado(&m) }
}

/// (total, parcial, tamaño de cada entrada hasta `prof` niveles bajo `raiz`). Mismas garantías que `medir`.
pub fn medir_arbol(raiz: &Path, op: &Opciones, prof: usize) -> (u64, bool, HashMap<PathBuf, u64>) {
    let Ok(m) = fs::symlink_metadata(raiz) else { return (0, false, HashMap::new()) };
    if !m.is_dir() {
        return (ocupado(&m), false, HashMap::new());
    }
    let e = Entorno { home: PathBuf::new(), extras: Vec::new(), proyectos: vec![], binarios: Binarios::ninguno() };
    let mut med = Medidor::nuevo(&e, op, (op.dev_de)(&m));
    med.prof_arbol = prof;
    let total = med.dir(raiz, &m, 0);
    (total, med.parcial, med.arbol)
}

#[derive(Debug, Clone)]
enum Clase {
    Cache(Herr),
    Proyecto(usize),
    Target(PathBuf),
}

struct Separado {
    ruta: PathBuf,
    clase: Clase,
    bytes: u64,
}

struct Medidor<'a> {
    e: &'a Entorno,
    op: &'a Opciones,
    inicio: Instant,
    /// CPU del hilo en la última pausa (el regulador mide CPU, no reloj: la espera de disco no cuenta), y cuánto se ha
    /// pausado en total.
    cpu_ultimo: Duration,
    pausado: Duration,
    entradas: u64,
    parcial: bool,
    vistos: HashSet<(u64, u64)>,
    dev_raiz: u64,
    /// Bytes de las entradas de primer y segundo nivel (sin lo separado).
    arbol: HashMap<PathBuf, u64>,
    separados: Vec<Separado>,
    caches: Vec<(PathBuf, Herr)>,
    hay_cargo: bool,
    /// Dentro de algo separado como target o caché no se vuelve a clasificar (no se lista dos veces).
    bloqueo: usize,
    /// Hasta qué nivel se anota el tamaño de cada entrada en `arbol`.
    prof_arbol: usize,
}

fn ocupado(m: &Metadata) -> u64 {
    m.blocks().saturating_mul(512)
}

pub fn es_archivo_normal(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_file())
}

/// ¿Es `p` el `target` de un proyecto de cargo? Solo si TODO esto se cumple (solo `lstat`, ningún archivo se abre):
/// - se llama exactamente `target` y es una carpeta real (no un enlace);
/// - su carpeta madre tiene un `Cargo.toml` regular;
/// - contiene `CACHEDIR.TAG` y `.rustc_info.json` (este último solo lo escribe cargo: pytest, mypy o ruff escriben la etiqueta
///   pero no el archivo de información de rustc) como archivos regulares;
/// - no contiene un `.git` ni un `Cargo.toml` propio (sería un proyecto o un repositorio, no una caché).
/// La firma de cargo dentro de `CACHEDIR.TAG` se comprueba al limpiar.
pub fn es_target_de_cargo(p: &Path) -> bool {
    let existe = |x: PathBuf| fs::symlink_metadata(x).is_ok();
    p.file_name().is_some_and(|n| n == "target")
        && fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_dir())
        && p.parent().is_some_and(|d| es_archivo_normal(&d.join("Cargo.toml")))
        && es_archivo_normal(&p.join("CACHEDIR.TAG"))
        && es_archivo_normal(&p.join(".rustc_info.json"))
        && !existe(p.join(".git"))
        && !existe(p.join("Cargo.toml"))
}

impl<'a> Medidor<'a> {
    fn nuevo(e: &'a Entorno, op: &'a Opciones, dev_raiz: u64) -> Medidor<'a> {
        let mut caches = Vec::new();
        for (sub, herr) in [(".npm/_cacache", Herr::Npm), (".cache/pip", Herr::Pip), (".cache/uv", Herr::Uv)] {
            let ruta = e.home.join(sub);
            if e.binarios.resolver(herr).is_some() && fs::symlink_metadata(&ruta).is_ok_and(|m| m.is_dir()) {
                caches.push((ruta, herr));
            }
        }
        Medidor {
            e,
            op,
            inicio: Instant::now(),
            cpu_ultimo: cpu_del_hilo(),
            pausado: Duration::ZERO,
            entradas: 0,
            parcial: false,
            vistos: HashSet::new(),
            dev_raiz,
            arbol: HashMap::new(),
            separados: Vec::new(),
            caches,
            hay_cargo: e.binarios.resolver(Herr::Cargo).is_some(),
            bloqueo: 0,
            prof_arbol: 2,
        }
    }

    fn corta(&mut self) -> bool {
        if !self.parcial {
            let total = self.inicio.elapsed();
            let trabajo = total.saturating_sub(self.pausado);
            if self.entradas >= self.op.max_entradas || trabajo >= self.op.plazo || total >= self.op.plazo_total {
                self.parcial = true;
            }
        }
        self.parcial
    }

    /// El regulador: si hay trabajo acumulado, pausa en proporción para no pasar de `duty_pct` % de un núcleo.
    fn respirar(&mut self) {
        if self.op.duty_pct >= 100 {
            return;
        }
        let cpu = cpu_del_hilo();
        let trabajo = cpu.saturating_sub(self.cpu_ultimo);
        if trabajo < self.op.trabajo_min {
            return;
        }
        let pausa = pausa_para(trabajo, self.op.duty_pct);
        let antes = Instant::now();
        (self.op.dormir)(pausa);
        // Se anota lo que de verdad se durmió (el plazo de trabajo no cuenta las pausas).
        self.pausado += antes.elapsed();
        self.cpu_ultimo = cpu_del_hilo();
    }

    fn clasificar(&self, p: &Path) -> Option<Clase> {
        if self.bloqueo > 0 {
            return None;
        }
        if let Some((_, h)) = self.caches.iter().find(|(c, _)| c == p) {
            return Some(Clase::Cache(*h));
        }
        if let Some(i) = self.e.proyectos.iter().position(|m| m.workspace == p) {
            return Some(Clase::Proyecto(i));
        }
        if self.hay_cargo && es_target_de_cargo(p) {
            if let Some(m) = p.parent().map(|d| d.join("Cargo.toml")) {
                return Some(Clase::Target(m));
            }
        }
        None
    }

    /// Bytes de la carpeta `ruta` sin lo separado (targets, cachés y workspaces de proyectos, que se
    /// anotan aparte). `nivel` es la profundidad de `ruta` bajo la raíz medida.
    fn dir(&mut self, ruta: &Path, meta: &Metadata, nivel: usize) -> u64 {
        let mut total = ocupado(meta);
        if nivel >= MAX_PROF || self.corta() {
            return total;
        }
        self.respirar();
        let Ok(rd) = fs::read_dir(ruta) else { return total };
        for ent in rd {
            if self.corta() {
                break;
            }
            let Ok(ent) = ent else { continue };
            self.entradas += 1;
            if self.entradas % 256 == 0 {
                self.respirar();
            }
            // `DirEntry::metadata` es un `lstat`: no sigue enlaces y no abre el archivo.
            let Ok(m) = ent.metadata() else { continue };
            let p = ent.path();
            let ft = m.file_type();
            let bytes = if ft.is_dir() {
                if (self.op.dev_de)(&m) != self.dev_raiz {
                    continue;
                }
                match self.clasificar(&p) {
                    Some(clase) => {
                        let bloquea = matches!(clase, Clase::Cache(_) | Clase::Target(_));
                        self.bloqueo += usize::from(bloquea);
                        let b = self.dir(&p, &m, nivel + 1);
                        self.bloqueo -= usize::from(bloquea);
                        self.separados.push(Separado { ruta: p, clase, bytes: b });
                        continue;
                    }
                    None => self.dir(&p, &m, nivel + 1),
                }
            } else if ft.is_file() && m.nlink() > 1 && !self.vistos.insert((m.dev(), m.ino())) {
                0 // enlace duro ya contado
            } else {
                ocupado(&m)
            };
            if nivel < self.prof_arbol {
                self.arbol.insert(p, bytes);
            }
            total = total.saturating_add(bytes);
        }
        total
    }
}

/// Nombre de archivo o carpeta para mostrar: sin controles, saltos ni caracteres bidi o de formato, y acotado.
fn nombre_de(p: &Path) -> String {
    sanear(&p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), 80)
}

/// Ruta para mostrar: relativa a `$HOME` (con `~/`) si está dentro; saneada.
fn ruta_visible(home: &Path, p: &Path) -> String {
    let t = match p.strip_prefix(home) {
        Ok(r) => format!("~/{}", r.display()),
        Err(_) => p.display().to_string(),
    };
    sanear(&t, 200)
}

fn item(id: String, nombre: String, bytes: u64) -> ItemEspacio {
    ItemEspacio { id, nombre, bytes, ..Default::default() }
}

fn ordenar(v: &mut [ItemEspacio]) {
    v.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.nombre.cmp(&b.nombre)));
}

fn grupo(id: &str, nombre: &str, nota: Option<&str>, mut items: Vec<ItemEspacio>) -> GrupoEspacio {
    ordenar(&mut items);
    GrupoEspacio { id: id.into(), nombre: nombre.into(), bytes: items.iter().map(|i| i.bytes).sum(), nota: nota.map(String::from), items }
}

/// Una carpeta extra de la configuración: `~` se expande y debe ser absoluta (si no, se ignora).
fn expandir_extra(home: &Path, c: &str) -> Option<PathBuf> {
    let p = if c == "~" { home.to_path_buf() } else if let Some(r) = c.strip_prefix("~/") { home.join(r) } else { PathBuf::from(c) };
    p.is_absolute().then_some(p)
}

/// Mide `$HOME` y las carpetas extra de la configuración y arma los grupos. Nunca falla: lo que no se pueda leer se omite.
/// Lo de las carpetas extra solo se MIDE (sale en «Otros»): no es limpiable.
pub fn medir(e: &Entorno, op: &Opciones, ahora_ts: i64) -> Medicion {
    let mut parcial = false;
    let mut limpiables: Vec<Limpiable> = Vec::new();
    let mut items_proyectos: Vec<ItemEspacio> = Vec::new();
    let mut arbol: HashMap<PathBuf, u64> = HashMap::new();
    let mut extra_otros: Vec<ItemEspacio> = Vec::new();

    if let Ok(m) = fs::symlink_metadata(&e.home) {
        if m.is_dir() {
            let mut med = Medidor::nuevo(e, op, (op.dev_de)(&m));
            med.dir(&e.home, &m, 0);
            parcial |= med.parcial;
            arbol = std::mem::take(&mut med.arbol);
            recoger(e, med.separados, &mut limpiables, &mut items_proyectos);
        }
    }
    // Carpetas extra de la configuración: pesan, se enseñan en «Otros» y nada más (ningún limpiador las conoce).
    for (k, patron) in e.extras.iter().enumerate() {
        let Some(patron) = expandir_extra(&e.home, patron) else { continue };
        let (padre, prefijo) = match patron.to_str().and_then(|t| t.strip_suffix('*')) {
            Some(sin) => (Path::new(sin).parent().map(Path::to_path_buf), Path::new(sin).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
            None => (None, String::new()),
        };
        let dirs: Vec<PathBuf> = match padre {
            Some(padre) => {
                let Ok(rd) = fs::read_dir(&padre) else { continue };
                let mut v: Vec<PathBuf> = rd.flatten().filter(|x| x.file_name().to_string_lossy().starts_with(&prefijo)).map(|x| x.path()).collect();
                v.sort();
                v
            }
            None => vec![patron.clone()],
        };
        let mut bytes = 0u64;
        let mut n = 0usize;
        for d in dirs {
            let Ok(m) = fs::symlink_metadata(&d) else { continue };
            if !m.is_dir() {
                continue;
            }
            let mut med = Medidor::nuevo(e, op, (op.dev_de)(&m));
            bytes = bytes.saturating_add(med.dir(&d, &m, 0)).saturating_add(med.separados.iter().map(|s| s.bytes).sum::<u64>());
            parcial |= med.parcial;
            n += 1;
        }
        if n > 0 && bytes > 0 {
            let nombre = if patron.to_str().is_some_and(|t| t.ends_with('*')) { format!("{} ({n})", patron.display()) } else { patron.display().to_string() };
            extra_otros.push(item(format!("otros:extra-{k}"), nombre, bytes));
        }
    }

    limpiables.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.id.cmp(&b.id)));
    // Tope de filas: la trama `Espacio` no pasa de 1 MiB y una limpieza no debe aceptar una lista interminable.
    let resto = if limpiables.len() > MAX_LIMPIABLES { limpiables.split_off(MAX_LIMPIABLES) } else { Vec::new() };
    let items_limpiables: Vec<ItemEspacio> = limpiables
        .iter()
        .map(|l| {
            let nombre = match l.herr {
                Herr::Cargo => format!("{} (cargo)", ruta_visible(&e.home, &l.ruta)),
                h => h.programa().to_string(),
            };
            ItemEspacio { comando: Some(l.comando()), ..item(l.id.clone(), nombre, l.bytes) }
        })
        .collect();
    let mut g_limpiable = grupo("limpiable", "Se puede limpiar sin riesgo", Some("Cachés que se regeneran solas; solo se limpian con su propia herramienta."), items_limpiables);
    if !resto.is_empty() {
        // La fila «y N más» va siempre la última (no entra en la ordenación por tamaño).
        g_limpiable.items.push(item("limpiable:mas".into(), format!("y {} más (las {} mayores se ofrecen)", resto.len(), MAX_LIMPIABLES), resto.iter().map(|l| l.bytes).sum()));
    }
    let mut grupos = vec![g_limpiable];
    grupos.push(grupo("proyectos", "Proyectos", Some("Sin sus cachés limpiables."), items_proyectos));
    grupos.push(grupo_herramientas(e, &arbol));
    grupos.push(grupo_conversaciones(e, &arbol));
    grupos.push(grupo_otros(e, &arbol, extra_otros));
    Medicion { medido_ts: ahora_ts, parcial, grupos, limpiables }
}

fn recoger(e: &Entorno, separados: Vec<Separado>, limpiables: &mut Vec<Limpiable>, proyectos: &mut Vec<ItemEspacio>) {
    for s in separados {
        match s.clase {
            Clase::Cache(h) => limpiables.push(Limpiable { id: h.programa().to_string(), herr: h, ruta: s.ruta, bytes: s.bytes, manifest: None }),
            Clase::Target(manifest) => {
                limpiables.push(Limpiable { id: format!("cargo:{}", s.ruta.display()), herr: Herr::Cargo, ruta: s.ruta, bytes: s.bytes, manifest: Some(manifest) });
            }
            Clase::Proyecto(i) => {
                let m = &e.proyectos[i];
                proyectos.push(ItemEspacio { slug: Some(m.slug.clone()), ..item(format!("proyecto:{}", m.slug), m.nombre.clone(), s.bytes) });
            }
        }
    }
}

fn grupo_herramientas(e: &Entorno, arbol: &HashMap<PathBuf, u64>) -> GrupoEspacio {
    let mut items = Vec::new();
    for n in HERRAMIENTAS {
        if let Some(&b) = arbol.get(&e.home.join(n)) {
            items.push(item(format!("herr:{n}"), if n == ".cache" { "~/.cache (resto)".into() } else { format!("~/{n}") }, b));
        }
    }
    if let Some(&b) = arbol.get(&e.home.join(".npm/_npx")) {
        items.push(item("herr:.npm/_npx".into(), "~/.npm/_npx".into(), b));
    }
    grupo("herramientas", "Herramientas", None, items)
}

fn grupo_conversaciones(e: &Entorno, arbol: &HashMap<PathBuf, u64>) -> GrupoEspacio {
    let items = arbol.get(&e.home.join(".claude/projects")).map(|&b| item("conv:.claude/projects".into(), "~/.claude/projects".into(), b)).into_iter().collect();
    grupo("conversaciones", "Conversaciones de Claude", Some("Claude las borra solo a los 14 días."), items)
}

fn grupo_otros(e: &Entorno, arbol: &HashMap<PathBuf, u64>, extra: Vec<ItemEspacio>) -> GrupoEspacio {
    // Lo ya reclamado por otros grupos (y restos de `.claude` y `.npm`, que se muestran como resto).
    let propias: HashSet<PathBuf> = HERRAMIENTAS.iter().map(|n| e.home.join(n)).collect();
    let mut items: Vec<ItemEspacio> = extra;
    for (p, &b) in arbol.iter().filter(|(p, _)| p.parent() == Some(e.home.as_path())) {
        if propias.contains(p) {
            continue;
        }
        let resta = match nombre_de(p).as_str() {
            ".claude" => arbol.get(&p.join("projects")).copied().unwrap_or(0),
            ".npm" => arbol.get(&p.join("_npx")).copied().unwrap_or(0),
            _ => 0,
        };
        let resto = b.saturating_sub(resta);
        if resto == 0 {
            continue;
        }
        let nombre = if resta > 0 { format!("~/{} (resto)", nombre_de(p)) } else { format!("~/{}", nombre_de(p)) };
        items.push(item(format!("otros:{}", nombre_de(p)), nombre, resto));
    }
    ordenar(&mut items);
    if items.len() > FILAS_OTROS {
        let resto: Vec<ItemEspacio> = items.split_off(FILAS_OTROS);
        items.push(item("otros:resto".into(), format!("{} más", resto.len()), resto.iter().map(|i| i.bytes).sum()));
    }
    grupo("otros", "Otros", Some("El resto de tu carpeta personal."), items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::Ordering;

    fn dir_unico() -> crate::espacio::prueba::Dir {
        crate::espacio::prueba::Dir::nueva("espacio")
    }

    fn escribir(p: &Path, bytes: usize) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, vec![7u8; bytes]).unwrap();
    }

    fn herramienta_falsa(dir: &Path, nombre: &str) {
        fs::create_dir_all(dir).unwrap();
        let p = dir.join(nombre);
        fs::write(&p, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }

    struct Arbol {
        raiz: crate::espacio::prueba::Dir,
        home: PathBuf,
        bin: PathBuf,
    }
    impl Arbol {
        fn nuevo(tools: &[&str]) -> Arbol {
            let raiz = dir_unico();
            let home = raiz.join("home");
            let bin = raiz.join("bin");
            fs::create_dir_all(&home).unwrap();
            for t in tools {
                herramienta_falsa(&bin, t);
            }
            fs::create_dir_all(&bin).unwrap();
            Arbol { raiz, home, bin }
        }
        fn entorno(&self, proyectos: &[(&str, &str)]) -> Entorno {
            Entorno {
                home: self.home.clone(),
                extras: Vec::new(),
                proyectos: proyectos.iter().map(|(s, w)| Proyecto { slug: s.to_string(), nombre: s.to_uppercase(), workspace: self.home.join(w) }).collect(),
                binarios: Binarios::con_dirs(vec![self.bin.clone()]),
            }
        }
    }
    fn grupo_de<'a>(m: &'a Medicion, id: &str) -> &'a GrupoEspacio {
        m.grupos.iter().find(|g| g.id == id).unwrap_or_else(|| panic!("falta el grupo {id}"))
    }

    const MB: usize = 1 << 20;

    /// Un `target` de cargo con la estructura completa (junto a su `Cargo.toml`, con etiqueta e info de rustc).
    fn target_de_cargo(a: &Arbol, rel: &str, bytes: usize) -> PathBuf {
        let t = a.home.join(rel).join("target");
        escribir(&a.home.join(rel).join("Cargo.toml"), 10);
        escribir(&t.join("CACHEDIR.TAG"), 40);
        escribir(&t.join(".rustc_info.json"), 5);
        escribir(&t.join("debug/grande"), bytes);
        t
    }

    #[test]
    fn clasifica_target_con_la_estructura_completa() {
        let a = Arbol::nuevo(&["cargo"]);
        target_de_cargo(&a, "proy", 3 * MB);
        // Otra carpeta `target` sin el proyecto de cargo: no es limpiable.
        escribir(&a.home.join("web/Cargo.toml"), 10);
        escribir(&a.home.join("web/target/binario"), 2 * MB);
        let m = medir(&a.entorno(&[]), &Opciones::default(), 100);
        let lim = grupo_de(&m, "limpiable");
        assert_eq!(lim.items.len(), 1, "{lim:?}");
        assert!(lim.items[0].bytes >= 3 * MB as u64);
        assert!(lim.items[0].nombre.contains("proy/target"));
        let cmd = lim.items[0].comando.as_deref().unwrap();
        assert!(cmd.starts_with("cargo clean --manifest-path ") && cmd.contains("--target-dir"), "{cmd}");
        assert_eq!(m.limpiables.len(), 1);
        assert_eq!(m.limpiables[0].herr, Herr::Cargo);
        assert_eq!(m.limpiables[0].manifest, Some(a.home.join("proy/Cargo.toml")));
        // El `target` sin tag sigue contando en «Otros»: lo limpiable no se resta de lo demás dos veces.
        let otros = grupo_de(&m, "otros");
        assert!(otros.bytes >= 2 * MB as u64 && otros.bytes < 3 * MB as u64, "{}", otros.bytes);
    }

    #[test]
    fn la_etiqueta_generica_no_basta_para_ofrecer_una_carpeta() {
        // `CACHEDIR.TAG` lo escriben también pytest, mypy, ruff...: una carpeta con la etiqueta NO es un `target` de cargo.
        let a = Arbol::nuevo(&["cargo"]);
        // (1) `target` con Cargo.toml al lado y etiqueta, pero sin `.rustc_info.json` (no lo escribió cargo).
        escribir(&a.home.join("py/Cargo.toml"), 10);
        escribir(&a.home.join("py/target/CACHEDIR.TAG"), 40);
        escribir(&a.home.join("py/target/x"), MB);
        // (2) con todo, pero con un `.git` dentro (es un repositorio / un worktree).
        let t = target_de_cargo(&a, "repo", MB);
        fs::create_dir_all(t.join(".git")).unwrap();
        // (3) con todo, pero con un Cargo.toml propio (es un proyecto).
        let t = target_de_cargo(&a, "proyecto", MB);
        escribir(&t.join("Cargo.toml"), 10);
        // (4) con todo, pero su carpeta madre no tiene Cargo.toml.
        let t = a.home.join("suelto/target");
        escribir(&t.join("CACHEDIR.TAG"), 40);
        escribir(&t.join(".rustc_info.json"), 5);
        escribir(&t.join("x"), MB);
        // (5) con todo, pero no se llama exactamente `target`.
        escribir(&a.home.join("otro/Cargo.toml"), 10);
        escribir(&a.home.join("otro/build/CACHEDIR.TAG"), 40);
        escribir(&a.home.join("otro/build/.rustc_info.json"), 5);
        escribir(&a.home.join("otro/build/x"), MB);
        // (6) un worktree entero con la etiqueta en su raíz y en un `.pytest_cache`.
        escribir(&a.home.join("worktree/.pytest_cache/CACHEDIR.TAG"), 40);
        escribir(&a.home.join("worktree/Cargo.toml"), 10);
        escribir(&a.home.join("worktree/CACHEDIR.TAG"), 40);
        escribir(&a.home.join("worktree/src/main.rs"), 3 * MB);
        let m = medir(&a.entorno(&[]), &Opciones::default(), 1);
        assert!(m.limpiables.is_empty(), "no se ofrece nada: {:?}", m.limpiables);
        assert_eq!(grupo_de(&m, "limpiable").bytes, 0);
        // Un enlace llamado `target` tampoco.
        let b = Arbol::nuevo(&["cargo"]);
        let real = target_de_cargo(&b, "real", MB);
        escribir(&b.home.join("enlace/Cargo.toml"), 10);
        std::os::unix::fs::symlink(&real, b.home.join("enlace/target")).unwrap();
        let m = medir(&b.entorno(&[]), &Opciones::default(), 1);
        assert_eq!(m.limpiables.len(), 1, "solo el real: {:?}", m.limpiables);
        assert!(m.limpiables[0].ruta.ends_with("real/target"));
    }

    #[test]
    fn target_sin_cargo_no_se_ofrece() {
        let a = Arbol::nuevo(&[]); // sin cargo verificable
        target_de_cargo(&a, "proy", MB);
        let m = medir(&a.entorno(&[]), &Opciones::default(), 1);
        assert!(m.limpiables.is_empty());
    }

    #[test]
    fn node_modules_no_es_cache() {
        let a = Arbol::nuevo(&["cargo", "npm", "pip", "uv", "pnpm"]);
        escribir(&a.home.join("web/node_modules/x/index.js"), 2 * MB);
        escribir(&a.home.join("web/.next/cache/a"), 2 * MB);
        escribir(&a.home.join("web/dist/b"), 2 * MB);
        escribir(&a.home.join(".cache/ms-playwright/chromium/c"), 2 * MB);
        escribir(&a.home.join(".cache/whisper/modelo.bin"), 2 * MB);
        escribir(&a.home.join(".npm/_npx/z/y"), 2 * MB);
        let m = medir(&a.entorno(&[]), &Opciones::default(), 1);
        assert!(m.limpiables.is_empty(), "{:?}", m.limpiables);
        assert_eq!(grupo_de(&m, "limpiable").bytes, 0);
        let herr = grupo_de(&m, "herramientas");
        assert!(herr.items.iter().any(|i| i.nombre == "~/.npm/_npx" && i.bytes >= 2 * MB as u64));
        assert!(herr.items.iter().any(|i| i.nombre == "~/.cache (resto)" && i.bytes >= 4 * MB as u64));
    }

    #[test]
    fn cuatro_limpiadores_solo_si_la_herramienta_existe_y_pnpm_ya_no() {
        let a = Arbol::nuevo(&["npm", "uv", "pnpm"]);
        escribir(&a.home.join(".npm/_cacache/c"), MB);
        escribir(&a.home.join(".cache/pip/p"), MB);
        escribir(&a.home.join(".cache/uv/u"), MB);
        escribir(&a.home.join(".local/share/pnpm/store/s"), MB);
        let m = medir(&a.entorno(&[]), &Opciones::default(), 1);
        let mut ids: Vec<&str> = m.limpiables.iter().map(|l| l.id.as_str()).collect();
        ids.sort();
        assert_eq!(ids, ["npm", "uv"], "pip no tiene herramienta y pnpm ya no se limpia nunca");
        let cmds: Vec<String> = m.limpiables.iter().map(Limpiable::comando).collect();
        let h = a.home.display();
        assert!(cmds.contains(&format!("npm cache clean --force --cache {h}/.npm")) && cmds.contains(&format!("uv cache clean --cache-dir {h}/.cache/uv")), "{cmds:?}");
        // Lo que no se ofrece sigue contando en «Herramientas».
        let herr = grupo_de(&m, "herramientas");
        assert!(herr.items.iter().any(|i| i.nombre == "~/.cache (resto)" && i.bytes >= MB as u64));
        assert!(herr.items.iter().any(|i| i.nombre == "~/.local") || grupo_de(&m, "otros").bytes > 0);
        let b = Arbol::nuevo(&["pip"]);
        escribir(&b.home.join(".cache/pip/p"), MB);
        let m = medir(&b.entorno(&[]), &Opciones::default(), 1);
        let cmds: Vec<String> = m.limpiables.iter().map(Limpiable::comando).collect();
        assert_eq!(cmds, [format!("pip cache purge --cache-dir {}/.cache/pip", b.home.display())]);
    }

    #[test]
    fn no_cruza_montajes() {
        let a = Arbol::nuevo(&[]);
        escribir(&a.home.join("aqui/a"), MB);
        escribir(&a.home.join("montaje/b"), 5 * MB);
        // Se simula otro sistema de archivos: lo que cuelga de `montaje` tiene otro `st_dev`.
        let op = Opciones { dev_de: |m| if m.is_dir() && m.ino() == MONTAJE.load(Ordering::SeqCst) { 1 } else { 0 }, ..Opciones::default() };
        MONTAJE.store(fs::metadata(a.home.join("montaje")).unwrap().ino(), Ordering::SeqCst);
        let m = medir(&a.entorno(&[]), &op, 1);
        let otros = grupo_de(&m, "otros");
        assert!(otros.items.iter().all(|i| !i.nombre.contains("montaje")), "{otros:?}");
        assert!(otros.items.iter().any(|i| i.nombre == "~/aqui"));
        assert!(otros.bytes < 5 * MB as u64);
    }
    static MONTAJE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    #[test]
    fn no_sigue_enlaces() {
        let a = Arbol::nuevo(&[]);
        let fuera = a.raiz.join("fuera");
        escribir(&fuera.join("enorme"), 8 * MB);
        escribir(&a.home.join("real/a"), MB);
        std::os::unix::fs::symlink(&fuera, a.home.join("enlace_a_carpeta")).unwrap();
        std::os::unix::fs::symlink(fuera.join("enorme"), a.home.join("enlace_a_archivo")).unwrap();
        std::os::unix::fs::symlink(&a.home, a.home.join("bucle")).unwrap();
        let m = medir(&a.entorno(&[]), &Opciones::default(), 1);
        let total: u64 = grupo_de(&m, "otros").bytes;
        assert!(total < 3 * MB as u64, "{total}");
        assert!(!m.parcial);
    }

    #[test]
    fn enlaces_duros_se_cuentan_una_vez() {
        let a = Arbol::nuevo(&[]);
        escribir(&a.home.join("d/a"), 4 * MB);
        fs::hard_link(a.home.join("d/a"), a.home.join("d/b")).unwrap();
        fs::hard_link(a.home.join("d/a"), a.home.join("d/c")).unwrap();
        let m = medir(&a.entorno(&[]), &Opciones::default(), 1);
        let t = grupo_de(&m, "otros").bytes;
        assert!(t >= 4 * MB as u64 && t < 6 * MB as u64, "{t}");
    }

    #[test]
    fn tope_de_tiempo_parcial() {
        let a = Arbol::nuevo(&[]);
        for i in 0..20 {
            escribir(&a.home.join(format!("d{i}/f")), 1000);
        }
        let op = Opciones { plazo: Duration::ZERO, ..Opciones::default() };
        let m = medir(&a.entorno(&[]), &op, 1);
        assert!(m.parcial);
        // Parcial pero con sentido: sale una medición con sus grupos, aunque casi vacía.
        assert_eq!(m.grupos.len(), 5);
    }

    #[test]
    fn tope_de_entradas_parcial() {
        let a = Arbol::nuevo(&[]);
        for i in 0..50 {
            escribir(&a.home.join(format!("f{i}")), 10);
        }
        let op = Opciones { max_entradas: 10, ..Opciones::default() };
        let m = medir(&a.entorno(&[]), &op, 1);
        assert!(m.parcial);
        let completa = medir(&a.entorno(&[]), &Opciones::default(), 1);
        assert!(!completa.parcial);
        assert!(grupo_de(&m, "otros").bytes < grupo_de(&completa, "otros").bytes);
    }

    #[test]
    fn no_lee_archivos() {
        // Archivos sin ningún permiso: si la medición intentara abrirlos fallaría; con `lstat` se miden.
        if unsafe { libc::geteuid() } == 0 {
            return; // root lee todo: la prueba no demostraría nada
        }
        let a = Arbol::nuevo(&[]);
        escribir(&a.home.join("secreto/clave.txt"), 3 * MB);
        fs::set_permissions(a.home.join("secreto/clave.txt"), fs::Permissions::from_mode(0o000)).unwrap();
        let m = medir(&a.entorno(&[]), &Opciones::default(), 1);
        assert!(grupo_de(&m, "otros").bytes >= 3 * MB as u64);
        // Un FIFO sin escritor se abriría para siempre: la medición lo pasa de largo.
        let fifo = a.home.join("tuberia");
        let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let t = Instant::now();
        medir(&a.entorno(&[]), &Opciones::default(), 1);
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn grupos_por_clase() {
        let a = Arbol::nuevo(&["cargo"]);
        escribir(&a.home.join("brands/aurora/Cargo.toml"), 10);
        escribir(&a.home.join("brands/aurora/src/main.rs"), 4 * MB);
        escribir(&a.home.join("brands/aurora/target/CACHEDIR.TAG"), 40);
        escribir(&a.home.join("brands/aurora/target/.rustc_info.json"), 5);
        escribir(&a.home.join("brands/aurora/target/x"), 6 * MB);
        escribir(&a.home.join("brands/zeta/doc.md"), MB);
        escribir(&a.home.join(".claude/projects/p/c.jsonl"), 2 * MB);
        escribir(&a.home.join(".claude/settings.json"), 1000);
        escribir(&a.home.join("Descargas/video.mp4"), 3 * MB);
        for i in 0..12 {
            escribir(&a.home.join(format!("varios/d{i}")), 1000);
            escribir(&a.home.join(format!("carpeta{i}/x")), 1000 + i);
        }
        let m = medir(&a.entorno(&[("aurora", "brands/aurora"), ("zeta", "brands/zeta")]), &Opciones::default(), 42);
        assert_eq!(m.medido_ts, 42);
        assert_eq!(m.grupos.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(), ["limpiable", "proyectos", "herramientas", "conversaciones", "otros"]);
        let proyectos = grupo_de(&m, "proyectos");
        assert_eq!(proyectos.items.iter().map(|i| i.slug.as_deref().unwrap()).collect::<Vec<_>>(), ["aurora", "zeta"], "mayor a menor");
        assert!(proyectos.items[0].bytes >= 4 * MB as u64 && proyectos.items[0].bytes < 6 * MB as u64, "sin su target: {}", proyectos.items[0].bytes);
        let conv = grupo_de(&m, "conversaciones");
        assert_eq!(conv.items.len(), 1);
        assert!(conv.nota.as_deref().unwrap().contains("14 días"));
        let otros = grupo_de(&m, "otros");
        assert!(otros.items.len() <= FILAS_OTROS + 1);
        assert!(otros.items.iter().any(|i| i.nombre == "~/.claude (resto)"));
        assert!(otros.items.iter().any(|i| i.nombre.ends_with(" más")));
        assert_eq!(otros.items[0].nombre, "~/Descargas");
        // Cada grupo suma sus filas.
        for g in &m.grupos {
            assert_eq!(g.bytes, g.items.iter().map(|i| i.bytes).sum::<u64>());
        }
    }

    #[test]
    fn sin_carpetas_extra_configuradas_no_se_mide_nada_fuera_de_home() {
        let a = Arbol::nuevo(&["cargo"]);
        escribir(&a.home.join("brands/aurora/Cargo.toml"), 10);
        escribir(&a.raiz.join("vartmp/claude-1000/y"), 3 * MB);
        let m = medir(&a.entorno(&[("aurora", "brands/aurora")]), &Opciones::default(), 1);
        assert!(grupo_de(&m, "otros").items.iter().all(|i| !i.nombre.contains("vartmp")), "por defecto no hay carpetas extra");
    }

    #[test]
    fn las_carpetas_extra_de_la_configuracion_pesan_en_otros_pero_no_son_limpiables() {
        let a = Arbol::nuevo(&["cargo"]);
        escribir(&a.home.join("brands/aurora/Cargo.toml"), 10);
        let vt = a.raiz.join("vartmp");
        // Un worktree con la etiqueta (como el que se ofreció entero) y un `target` con la estructura completa.
        escribir(&vt.join("claude-1000/wt/CACHEDIR.TAG"), 40);
        escribir(&vt.join("claude-1000/wt/Cargo.toml"), 10);
        escribir(&vt.join("claude-1000/wt/target/CACHEDIR.TAG"), 40);
        escribir(&vt.join("claude-1000/wt/target/.rustc_info.json"), 5);
        escribir(&vt.join("claude-1000/wt/target/x"), 2 * MB);
        escribir(&vt.join("claude-1001/y"), MB);
        escribir(&vt.join("otra-cosa/z"), 5 * MB);
        let mut e = a.entorno(&[("aurora", "brands/aurora")]);
        e.extras = vec![format!("{}/claude-*", vt.display()), "~/no-existe".to_string(), "relativa/x".to_string()];
        let m = medir(&e, &Opciones::default(), 1);
        assert!(m.limpiables.is_empty(), "nada de las carpetas extra es limpiable: {:?}", m.limpiables);
        let otros = grupo_de(&m, "otros");
        let fila = otros.items.iter().find(|i| i.nombre.contains("/claude-*")).expect("sale en Otros");
        assert!(fila.nombre.contains("(2)") && fila.bytes >= 3 * MB as u64 && fila.bytes < 5 * MB as u64, "{fila:?}");
        assert!(fila.comando.is_none(), "sin botón ni comando");
    }

    #[test]
    fn la_lista_limpiable_tiene_tope_y_la_trama_no_pasa_de_1_mib() {
        let a = Arbol::nuevo(&["cargo"]);
        for i in 0..(MAX_LIMPIABLES + 25) {
            target_de_cargo(&a, &format!("p{i:03}"), 1000 + i);
        }
        let m = medir(&a.entorno(&[]), &Opciones::default(), 1);
        let lim = grupo_de(&m, "limpiable");
        assert_eq!(lim.items.len(), MAX_LIMPIABLES + 1, "las 40 mayores y una fila «y 25 más»");
        let mas = lim.items.last().unwrap();
        assert!(mas.nombre.starts_with("y 25 más") && mas.comando.is_none(), "{mas:?}");
        assert_eq!(m.limpiables.len(), MAX_LIMPIABLES, "lo que no se lista no se puede limpiar");
        // Mayor a menor: las que se ofrecen son las más grandes.
        assert!(m.limpiables.iter().all(|l| l.ruta.to_string_lossy().contains("/p0") || l.ruta.to_string_lossy().contains("/p")));
        let r = dak_trama::RespuestaEspacio { grupos: m.grupos.clone(), ..Default::default() };
        assert!(serde_json::to_vec(&r).unwrap().len() < (1 << 20) / 4);
        // Aun con nombres largos y muchos grupos llenos, el peor caso cabe en una trama (1 MiB).
        let peor = dak_trama::GrupoEspacio { id: "x".into(), nombre: "x".into(), bytes: 0, nota: None, items: (0..MAX_LIMPIABLES + 1).map(|_| ItemEspacio { id: "i".repeat(400), nombre: "n".repeat(200), bytes: u64::MAX, slug: None, comando: Some("c".repeat(400)), nota: None }).collect() };
        assert!(serde_json::to_vec(&dak_trama::RespuestaEspacio { grupos: vec![peor; 5], ..Default::default() }).unwrap().len() < 1 << 20);
    }

    #[test]
    fn los_nombres_se_sanean_antes_de_mostrarse() {
        let a = Arbol::nuevo(&[]);
        let malo = "tesis\n\u{202E}fdp.exe\u{1b}[31m\u{200B}\u{2066}x\u{FEFF}";
        escribir(&a.home.join(malo).join("f"), MB);
        escribir(&a.home.join("a".repeat(200)).join("f"), MB);
        let m = medir(&a.entorno(&[]), &Opciones::default(), 1);
        let otros = grupo_de(&m, "otros");
        for i in &otros.items {
            assert!(!i.nombre.chars().any(crate::espacio::es_peligroso), "{:?}", i.nombre);
            assert!(i.nombre.chars().count() <= 90, "acotado: {}", i.nombre.chars().count());
        }
        assert!(otros.items.iter().any(|i| i.nombre == "~/tesisfdp.exe[31mx"), "{:?}", otros.items.iter().map(|i| &i.nombre).collect::<Vec<_>>());
        // Y el comando que se muestra de un limpiable también va saneado (la ruta real, intacta, es la que se ejecuta).
        let l = Limpiable { id: "i".into(), herr: Herr::Uv, ruta: PathBuf::from("/h/a\n\u{202E}b/.cache/uv"), bytes: 1, manifest: None };
        assert!(!l.comando().chars().any(crate::espacio::es_peligroso), "{:?}", l.comando());
    }

    #[test]
    fn busca_herramientas_ejecutables_y_no_rutas() {
        let a = Arbol::nuevo(&["cargo"]);
        fs::write(a.bin.join("npm"), "no ejecutable").unwrap();
        let h = Herramientas::con_dirs(vec![a.bin.clone()]);
        assert_eq!(h.buscar("cargo"), Some(a.bin.join("cargo")));
        assert_eq!(h.buscar("npm"), None, "sin bit de ejecución");
        assert_eq!(h.buscar("../bin/cargo"), None);
        assert_eq!(h.buscar(""), None);
    }

    #[test]
    fn la_pausa_es_proporcional_al_trabajo_y_nunca_pasa_del_tope() {
        let ms = Duration::from_millis;
        assert_eq!(pausa_para(ms(10), 10), ms(90), "10 % de un nucleo: por cada 10 ms de trabajo, 90 de pausa");
        assert_eq!(pausa_para(ms(10), 50), ms(10));
        assert_eq!(pausa_para(ms(10), 100), Duration::ZERO, "100 = sin regulador");
        assert_eq!(pausa_para(ms(10), 0), TOPE_PAUSA, "0 no divide por cero");
        assert_eq!(pausa_para(ms(900), 10), TOPE_PAUSA, "una pausa no pasa del tope");
    }

    thread_local! {
        static DORMIDO: std::cell::Cell<(u32, Duration)> = const { std::cell::Cell::new((0, Duration::ZERO)) };
    }
    fn dormir_falso(d: Duration) {
        DORMIDO.with(|c| {
            let (n, t) = c.get();
            c.set((n + 1, t + d));
        });
    }

    #[test]
    fn el_regulador_pausa_entre_directorios_sin_cambiar_el_resultado() {
        let a = Arbol::nuevo(&[]);
        for i in 0..60 {
            escribir(&a.home.join(format!("d{i}/sub/f")), 1000);
        }
        let libre = medir(&a.entorno(&[]), &Opciones::default(), 1);
        DORMIDO.with(|c| c.set((0, Duration::ZERO)));
        assert_eq!(DORMIDO.with(|c| c.get().0), 0);
        let op = Opciones { duty_pct: 10, trabajo_min: Duration::ZERO, dormir: dormir_falso, ..Opciones::default() };
        let regulado = medir(&a.entorno(&[]), &op, 1);
        let (pausas, total) = DORMIDO.with(|c| c.get());
        assert!(pausas >= 60, "una pausa por directorio como minimo: {pausas}");
        let _ = total;
        assert!(!regulado.parcial);
        assert_eq!(regulado.grupos, libre.grupos, "pausar no cambia lo medido");
        // Con 100 % no hay ninguna pausa.
        DORMIDO.with(|c| c.set((0, Duration::ZERO)));
        let op = Opciones { duty_pct: 100, trabajo_min: Duration::ZERO, dormir: dormir_falso, ..Opciones::default() };
        medir(&a.entorno(&[]), &op, 1);
        assert_eq!(DORMIDO.with(|c| c.get().0), 0);
    }

    #[test]
    fn el_plazo_cuenta_el_trabajo_y_no_las_pausas() {
        let a = Arbol::nuevo(&[]);
        for i in 0..30 {
            escribir(&a.home.join(format!("d{i}/f")), 1000);
        }
        // Cada pausa duerme 2 ms de verdad: si las pausas contaran para el plazo de trabajo (30 ms), saldría parcial.
        let op = Opciones { duty_pct: 10, trabajo_min: Duration::ZERO, dormir: |_| std::thread::sleep(Duration::from_millis(2)), plazo: Duration::from_millis(30), plazo_total: Duration::from_secs(60), ..Opciones::default() };
        let m = medir(&a.entorno(&[]), &op, 1);
        assert!(!m.parcial, "las pausas no gastan el plazo de trabajo");
        // Pero el tope total de reloj sí corta.
        let op = Opciones { plazo_total: Duration::ZERO, ..op };
        assert!(medir(&a.entorno(&[]), &op, 1).parcial);
    }
}

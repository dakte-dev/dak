//! Proyectos por configuración: los `[[proyecto]]` de `~/.config/dak/config.toml`.
//!
//! Son la fuente de la barra cuando existe alguno. Abrir o retomar uno arma el comando sin que ningún shell
//! interprete los argumentos: el shell del usuario (login, para tener su `PATH`) solo ejecuta `exec "$@"` y los
//! argumentos le llegan como parámetros posicionales. El `{id}` de retomar se valida como uuid y la carpeta
//! debe existir y ser un directorio.

use std::io::Write;
use std::path::{Path, PathBuf};

use dak_proto::OrigenProyectos;
use serde::Deserialize;

use crate::almacen::EspacioFuente;
use crate::conversaciones::es_uuid;
use crate::fuentes::{limpiar, TOPE_RUTA, TOPE_TEXTO};

/// Proyectos que se leen como mucho.
pub const MAX_PROYECTOS: usize = 32;
/// Largo máximo de un slug.
const MAX_SLUG: usize = 40;

/// Un proyecto ya normalizado (slug único, `~` expandida, valores por defecto aplicados).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proyecto {
    pub nombre: String,
    pub slug: String,
    pub carpeta: PathBuf,
    /// Programa y argumentos que se ejecutan en `carpeta` para abrir; vacío = abrir desactivado.
    pub abrir: Vec<String>,
    /// Lo mismo para retomar una conversación; `{id}` se sustituye por su uuid. Vacío = no se puede retomar.
    pub retomar: Vec<String>,
}

/// Un `[[proyecto]]` tal como está escrito.
#[derive(Debug, Deserialize, Default)]
pub struct CrudoProyecto {
    nombre: Option<String>,
    slug: Option<String>,
    carpeta: Option<String>,
    abrir: Option<Vec<String>>,
    retomar: Option<Vec<String>>,
}

fn v(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

/// `~` y `~/...` van al directorio personal; cualquier otra cosa se deja como está.
pub fn expandir(ruta: &str, home: &Path) -> PathBuf {
    if ruta == "~" {
        return home.to_path_buf();
    }
    match ruta.strip_prefix("~/") {
        Some(resto) => home.join(resto),
        None => PathBuf::from(ruta),
    }
}

fn sin_acento(c: char) -> char {
    match c {
        'á' | 'à' | 'ä' | 'â' => 'a',
        'é' | 'è' | 'ë' | 'ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' => 'o',
        'ú' | 'ù' | 'ü' | 'û' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        c => c,
    }
}

/// Un identificador corto y estable a partir de un nombre: minúsculas, sin acentos, letras y cifras separadas
/// por un guion. Sin nada aprovechable, `proyecto`.
pub fn slug_de(nombre: &str) -> String {
    let mut s = String::new();
    for c in nombre.chars().flat_map(|c| c.to_lowercase()).map(sin_acento) {
        if c.is_ascii_alphanumeric() {
            s.push(c);
        } else if !s.is_empty() && !s.ends_with('-') {
            s.push('-');
        }
    }
    let s: String = s.trim_end_matches('-').chars().take(MAX_SLUG).collect();
    let s = s.trim_end_matches('-').to_string();
    if s.is_empty() {
        "proyecto".to_string()
    } else {
        s
    }
}

/// Un slug que no esté en `usados`: el pedido, o con `-2`, `-3`...
fn slug_unico(base: &str, usados: &[String]) -> String {
    if !usados.iter().any(|u| u == base) {
        return base.to_string();
    }
    (2..)
        .map(|n| {
            let sufijo = format!("-{n}");
            let cabe: String = base.chars().take(MAX_SLUG.saturating_sub(sufijo.len())).collect();
            format!("{cabe}{sufijo}")
        })
        .find(|c| !usados.contains(c))
        .unwrap_or_else(|| base.to_string())
}

/// Aplica valores por defecto, expande la carpeta, descarta lo incompleto (sin nombre o sin carpeta) y hace
/// únicos los slugs en el orden del archivo.
pub fn normalizar(crudos: Vec<CrudoProyecto>, home: &Path) -> Vec<Proyecto> {
    let mut v_out: Vec<Proyecto> = Vec::new();
    let mut usados: Vec<String> = Vec::new();
    for c in crudos {
        let nombre = limpiar(c.nombre.as_deref().unwrap_or("").trim(), TOPE_TEXTO);
        let carpeta = limpiar(c.carpeta.as_deref().unwrap_or("").trim(), TOPE_RUTA);
        if nombre.is_empty() || carpeta.is_empty() {
            continue;
        }
        if v_out.len() >= MAX_PROYECTOS {
            break;
        }
        let base = match c.slug.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => slug_de(s),
            None => slug_de(&nombre),
        };
        let slug = slug_unico(&base, &usados);
        usados.push(slug.clone());
        v_out.push(Proyecto {
            nombre,
            slug,
            carpeta: expandir(&carpeta, home),
            abrir: c.abrir.unwrap_or_else(|| v(&["claude"])),
            retomar: c.retomar.unwrap_or_else(|| v(&["claude", "--resume", "{id}"])),
        });
    }
    v_out
}

/// Los proyectos como espacios de la barra: sin esperas, avisos ni cierres (eso solo lo da una fuente externa).
pub fn a_espacios(proyectos: &[Proyecto]) -> Vec<EspacioFuente> {
    proyectos
        .iter()
        .map(|p| EspacioFuente {
            slug: p.slug.clone(),
            nombre: p.nombre.clone(),
            workspace: Some(p.carpeta.to_string_lossy().into_owned()),
            repos: vec![],
            esperando: 0,
            dias_espera_max: None,
            ultimo_cierre: None,
            avisos: vec![],
        })
        .collect()
}

/// De dónde sale la lista: los proyectos de la configuración si hay alguno; si no, la orden externa si está
/// configurada; si no, nada.
pub fn origen(proyectos: usize, hay_orden_externa: bool) -> OrigenProyectos {
    match (proyectos > 0, hay_orden_externa) {
        (true, _) => OrigenProyectos::Config,
        (false, true) => OrigenProyectos::Externo,
        (false, false) => OrigenProyectos::Ninguno,
    }
}

fn comprobar_carpeta(p: &Proyecto) -> Result<String, String> {
    let meta = std::fs::metadata(&p.carpeta).map_err(|_| format!("la carpeta '{}' no existe", p.carpeta.display()))?;
    if !meta.is_dir() {
        return Err(format!("'{}' no es una carpeta", p.carpeta.display()));
    }
    Ok(p.carpeta.to_string_lossy().into_owned())
}

/// `<shell> -lic 'exec "$@"' dak <programa> <args...>`: el shell de login aporta el `PATH` del usuario y no ve los
/// argumentos como texto de shell.
fn argv_sin_shell(shell: &str, orden: Vec<String>) -> Vec<String> {
    let mut a = vec![shell.to_string(), "-lic".to_string(), "exec \"$@\"".to_string(), "dak".to_string()];
    a.extend(orden);
    a
}

fn programa_valido(orden: &[String], cual: &str) -> Result<(), String> {
    match orden.first() {
        Some(p) if !p.is_empty() && !orden.iter().any(|a| a.contains('\0')) => Ok(()),
        Some(_) => Err(format!("el comando `{cual}` del proyecto no es válido")),
        None => Err(format!("el proyecto no tiene comando `{cual}`")),
    }
}

/// Qué pasó con `--settings` al preparar una orden.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ajustes {
    /// Se añadió `--settings <archivo de Dak>`.
    Anadidos,
    /// La orden ya traía su propio `--settings`: se respeta y no se duplica.
    Propios,
    /// El programa no es `claude`: no se toca.
    NoAplica,
    /// No hay archivo de ajustes de Dak (o la ruta no vale): no se añade nada.
    SinArchivo,
}

/// Archivo de ajustes de Dak: el que dice `[instalar] archivo` (`~` se expande) o `~/.config/dak/claude-settings.json`.
pub fn ruta_ajustes(home: &Path, configurado: Option<&str>) -> PathBuf {
    match configurado.map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => expandir(c, home),
        None => home.join(".config/dak/claude-settings.json"),
    }
}

/// Archivo de ajustes en uso (lo fija `dakd` al arrancar); sin él, las órdenes no llevan `--settings` automático.
static AJUSTES: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

pub fn fijar_ajustes(ruta: Option<PathBuf>) {
    *AJUSTES.lock().unwrap_or_else(|e| e.into_inner()) = ruta;
}

pub fn ajustes_actual() -> Option<PathBuf> {
    AJUSTES.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// ¿Existe el archivo de ajustes en uso? (lo que la ventana necesita saber para avisar de que falta `dak instalar`).
pub fn ajustes_instalados() -> bool {
    ajustes_actual().is_some_and(|r| r.is_absolute() && r.is_file())
}

/// Si el programa de la orden es `claude` (solo o con ruta) y existe el archivo de ajustes, le pone
/// `--settings <archivo>` justo tras el programa, para que la sesión informe a Dak. Si la orden ya trae `--settings`
/// no hace nada. Sin shell: es un argumento más, y la ruta debe ser absoluta, sin controles y de un archivo real.
pub fn con_ajustes(mut orden: Vec<String>, ajustes: Option<&Path>) -> (Vec<String>, Ajustes) {
    let es_claude = orden.first().is_some_and(|p| Path::new(p).file_name().is_some_and(|n| n == "claude"));
    if !es_claude {
        return (orden, Ajustes::NoAplica);
    }
    if orden.iter().skip(1).any(|a| a == "--settings" || a.starts_with("--settings=")) {
        return (orden, Ajustes::Propios);
    }
    let Some(ruta) = ajustes.filter(|r| r.is_absolute() && r.is_file()).and_then(|r| r.to_str()).filter(|r| !r.chars().any(char::is_control)) else {
        return (orden, Ajustes::SinArchivo);
    };
    orden.splice(1..1, ["--settings".to_string(), ruta.to_string()]);
    (orden, Ajustes::Anadidos)
}

/// `true` solo la primera vez que se pide: el aviso de «tu orden ya trae --settings» sale una vez en el registro.
pub fn aviso_settings_propio() -> bool {
    static AVISADO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    !AVISADO.swap(true, std::sync::atomic::Ordering::SeqCst)
}

/// `cwd` y `argv` con los que abrir el proyecto (con los ajustes de Dak en uso).
pub fn orden_abrir(p: &Proyecto, shell: &str) -> Result<(String, Vec<String>), String> {
    orden_abrir_con(p, shell, ajustes_actual().as_deref())
}

/// Como `orden_abrir`, con el archivo de ajustes que se indique.
pub fn orden_abrir_con(p: &Proyecto, shell: &str, ajustes: Option<&Path>) -> Result<(String, Vec<String>), String> {
    programa_valido(&p.abrir, "abrir")?;
    let cwd = comprobar_carpeta(p)?;
    let (orden, r) = con_ajustes(p.abrir.clone(), ajustes);
    avisar_si_propios(r, &p.slug);
    Ok((cwd, argv_sin_shell(shell, orden)))
}

static REGISTRO: std::sync::OnceLock<std::sync::Arc<crate::registro::Registro>> = std::sync::OnceLock::new();

/// El registro de `dakd` donde se escribe el aviso de `--settings` propio.
pub fn fijar_registro(r: std::sync::Arc<crate::registro::Registro>) {
    let _ = REGISTRO.set(r);
}

fn avisar_si_propios(r: Ajustes, slug: &str) {
    if r == Ajustes::Propios && aviso_settings_propio() {
        let m = format!("el proyecto '{slug}' ya trae su propio --settings: se respeta y Dak no añade el suyo (sus sesiones pueden no informar)");
        match REGISTRO.get() {
            Some(l) => l.escribir(&m),
            None => eprintln!("dakd: {m}"),
        }
    }
}

/// `cwd` y `argv` con los que retomar la conversación `id` (uuid estricto) del proyecto.
pub fn orden_retomar(p: &Proyecto, id: &str, shell: &str) -> Result<(String, Vec<String>), String> {
    orden_retomar_con(p, id, shell, ajustes_actual().as_deref())
}

/// Como `orden_retomar`, con el archivo de ajustes que se indique.
pub fn orden_retomar_con(p: &Proyecto, id: &str, shell: &str, ajustes: Option<&Path>) -> Result<(String, Vec<String>), String> {
    if !es_uuid(id) {
        return Err(format!("retomar: {id:?} no es un uuid"));
    }
    programa_valido(&p.retomar, "retomar")?;
    if !p.retomar.iter().any(|a| a.contains("{id}")) {
        return Err("el comando `retomar` del proyecto no usa {id}".to_string());
    }
    let cwd = comprobar_carpeta(p)?;
    let (orden, r) = con_ajustes(p.retomar.iter().map(|a| a.replace("{id}", id)).collect(), ajustes);
    avisar_si_propios(r, &p.slug);
    Ok((cwd, argv_sin_shell(shell, orden)))
}

/// Resultado de `anadir`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Anadido {
    /// Se escribió en el archivo.
    Nuevo(Proyecto),
    /// La carpeta ya era un proyecto: no se toca nada.
    Existente(Proyecto),
}

/// Texto TOML entre comillas dobles, con los caracteres especiales escapados.
fn cadena_toml(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if c.is_control() => o.push_str(&format!("\\u{:04X}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// Añade `carpeta` como proyecto al final de `ruta` (se crea si no existe). Lo que ya estaba, comentarios
/// incluidos, no se toca: solo se agrega un bloque `[[proyecto]]`. Si el archivo no es un TOML válido, no se escribe nada.
pub fn anadir(ruta: &Path, carpeta: &Path, home: &Path) -> Result<Anadido, String> {
    let canonica = std::fs::canonicalize(carpeta).map_err(|_| format!("la carpeta '{}' no existe", carpeta.display()))?;
    if !canonica.is_dir() {
        return Err(format!("'{}' no es una carpeta", canonica.display()));
    }
    let texto_ruta = canonica.to_str().ok_or("la ruta de la carpeta no es texto UTF-8")?.to_string();
    let previo = match std::fs::read_to_string(ruta) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("no se pudo leer {}: {e}", ruta.display())),
    };
    let crudo: Result<CrudoArchivo, _> = toml::from_str(&previo);
    let existentes = match crudo {
        Ok(c) => normalizar(c.proyecto, home),
        Err(e) => return Err(format!("{} no es válido ({e}); corrígelo antes de añadir proyectos", ruta.display())),
    };
    if let Some(p) = existentes.iter().find(|p| std::fs::canonicalize(&p.carpeta).is_ok_and(|c| c == canonica)) {
        return Ok(Anadido::Existente(p.clone()));
    }
    let nombre = limpiar(&canonica.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "proyecto".to_string()), TOPE_TEXTO);
    let nombre = if nombre.trim().is_empty() { "proyecto".to_string() } else { nombre };
    let mut bloque = String::new();
    if !previo.is_empty() {
        if !previo.ends_with('\n') {
            bloque.push('\n');
        }
        bloque.push('\n');
    }
    bloque.push_str(&format!("[[proyecto]]\nnombre = {}\ncarpeta = {}\n", cadena_toml(&nombre), cadena_toml(&texto_ruta)));
    let nuevo = format!("{previo}{bloque}");
    let proyectos = match toml::from_str::<CrudoArchivo>(&nuevo) {
        Ok(c) => normalizar(c.proyecto, home),
        Err(e) => return Err(format!("el bloque nuevo no es válido: {e}")),
    };
    let Some(p) = proyectos.last().filter(|_| proyectos.len() == existentes.len() + 1).cloned() else {
        return Err("no se pudo añadir: ya hay demasiados proyectos".to_string());
    };
    if let Some(dir) = ruta.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("no se pudo crear {}: {e}", dir.display()))?;
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(ruta).map_err(|e| format!("no se pudo escribir {}: {e}", ruta.display()))?;
    f.write_all(bloque.as_bytes()).map_err(|e| format!("no se pudo escribir {}: {e}", ruta.display()))?;
    Ok(Anadido::Nuevo(p))
}

/// Solo la parte del archivo que interesa aquí.
#[derive(Deserialize, Default)]
struct CrudoArchivo {
    #[serde(default)]
    proyecto: Vec<CrudoProyecto>,
}

/// Lo que se escribe en un `config.toml` nuevo: todo comentado, solo explica cómo añadir proyectos.
pub const PLANTILLA_CONFIG: &str = "\
# Configuración de Dak (~/.config/dak/config.toml). Todo es opcional.
#
# Tus proyectos: cada uno es una carpeta donde se abre Claude Code. Se añaden a mano, con
# `dak proyecto añadir` (dentro de la carpeta) o con clic derecho en una sesión de la ventana
# -> «Guardar como proyecto». Los cambios se ven en unos segundos, sin reiniciar nada.
#
# [[proyecto]]
# nombre = \"Mi tienda\"
# carpeta = \"~/proyectos/tienda\"
# # abrir = [\"claude\"]                          # por defecto; se ejecuta en `carpeta`
# # retomar = [\"claude\", \"--resume\", \"{id}\"]  # por defecto
#
# El nombre del grupo que ve la ventana (por defecto, \"Proyectos\"):
# [ui]
# nombre_grupo = \"Proyectos\"
";

/// Crea `ruta` con `PLANTILLA_CONFIG` si no existe (y su carpeta). `true` = se creó; un archivo que ya existe no se toca.
pub fn asegurar_config(ruta: &Path) -> Result<bool, String> {
    if ruta.exists() {
        return Ok(false);
    }
    if let Some(dir) = ruta.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("no se pudo crear {}: {e}", dir.display()))?;
    }
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(ruta).map_err(|e| format!("no se pudo crear {}: {e}", ruta.display()))?;
    f.write_all(PLANTILLA_CONFIG.as_bytes()).map_err(|e| format!("no se pudo escribir {}: {e}", ruta.display()))?;
    Ok(true)
}

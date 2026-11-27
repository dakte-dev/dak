//! Cuánto ocupan las conversaciones de Claude Code de cada proyecto, en `~/.claude/projects`, y la
//! lista de las recientes (para «Retomar»).
//!
//! Privacidad: las transcripciones son internas. `medir` solo lista directorios y consulta metadatos
//! (tamaño y fecha de modificación). `listar` es lo único que abre archivos: solo los primeros 64 KB
//! de cada conversación reciente, con la lectura segura de `lectura`, y de ahí solo guarda un título
//! saneado de 80 caracteres como mucho. Los enlaces simbólicos no se siguen. No se borra ni se
//! modifica nada.
//!
//! Claude Code nombra la carpeta de cada proyecto con la ruta absoluta cambiando por `-` todo
//! carácter que no sea alfanumérico (`/home/u/granito` -> `-home-u-granito`).

use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dak_proto::Conversaciones;
use dak_trama::{ConversacionResumen, RespuestaConversaciones};

use crate::almacen::EspacioFuente;

/// Ruta tal como Claude Code la convierte en nombre de carpeta.
pub fn codificar(ruta: &str) -> String {
    ruta.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// Índice del espacio al que pertenece la carpeta `carpeta` (nombre ya codificado): la ruta
/// codificada de su workspace o de uno de sus repos, igual o seguida de `-` (Claude abierto en
/// una subcarpeta). Con varias candidatas gana la ruta más larga.
pub fn emparejar(carpeta: &str, espacios: &[EspacioFuente]) -> Option<usize> {
    let mut mejor: Option<(usize, usize)> = None;
    for (i, e) in espacios.iter().enumerate() {
        for ruta in e.workspace.iter().chain(e.repos.iter()) {
            let p = Path::new(ruta);
            // Vacía, `/` o relativa casaría con cualquier carpeta: se ignora.
            if !p.is_absolute() || p.components().count() < 2 {
                continue;
            }
            let c = codificar(ruta);
            let casa = carpeta == c || carpeta.strip_prefix(c.as_str()).is_some_and(|r| r.starts_with('-'));
            if casa && mejor.is_none_or(|(_, n)| c.len() > n) {
                mejor = Some((i, c.len()));
            }
        }
    }
    mejor.map(|(i, _)| i)
}

#[derive(Default)]
struct Acumulado {
    archivos: u32,
    bytes: u64,
    mas_antigua: Option<SystemTime>,
    /// No se pudo leer alguna carpeta del proyecto: la medida no vale.
    fallo: bool,
}

/// Algo que desaparece entre `read_dir` y `metadata` es normal (Claude escribe a la vez).
fn desaparecio(e: &std::io::Error) -> bool {
    e.kind() == ErrorKind::NotFound
}

/// Suma los metadatos de todo lo que hay bajo `dir`. `None` si se pasa del tope de archivos o de
/// tiempo. Un error al leer una carpeta (que no sea que desapareció) proyecto `acc.fallo`.
fn recorrer(dir: &Path, acc: &mut Acumulado, total: &mut usize, limite: Instant, max_archivos: usize) -> Option<()> {
    let mut pendientes: Vec<PathBuf> = vec![dir.to_path_buf()];
    while let Some(d) = pendientes.pop() {
        let rd = match fs::read_dir(&d) {
            Ok(rd) => rd,
            Err(e) => {
                acc.fallo |= !desaparecio(&e);
                continue;
            }
        };
        for ent in rd {
            if Instant::now() >= limite {
                return None;
            }
            let ent = match ent {
                Ok(e) => e,
                Err(e) => {
                    acc.fallo |= !desaparecio(&e);
                    continue;
                }
            };
            // `DirEntry::metadata` no sigue enlaces simbólicos.
            let m = match ent.metadata() {
                Ok(m) => m,
                Err(e) => {
                    acc.fallo |= !desaparecio(&e);
                    continue;
                }
            };
            if m.is_dir() {
                pendientes.push(ent.path());
            } else if m.is_file() {
                *total += 1;
                if *total > max_archivos {
                    return None;
                }
                acc.archivos += 1;
                acc.bytes += m.len();
                if let Ok(t) = m.modified() {
                    acc.mas_antigua = Some(acc.mas_antigua.map_or(t, |a| a.min(t)));
                }
            }
        }
    }
    Some(())
}

/// Mide las carpetas de `raiz` y las reparte entre los espacios (clave: `slug`). Los espacios sin
/// carpeta no aparecen; `Some(None)` = el proyecto tiene carpeta pero no se pudo leer entera (quien
/// llama conserva su última medida buena).
///
/// `None` si no hay medida fiable de nada: la raíz no se pudo leer (que no exista no es error: no
/// hay conversaciones) o se pasó del tope de tiempo o de archivos. Una medida parcial engañaría, así
/// que no se publica y se conserva la última buena.
pub fn medir(raiz: &Path, espacios: &[EspacioFuente], limite: Instant, max_archivos: usize) -> Option<HashMap<String, Option<Conversaciones>>> {
    let mut por_espacio: HashMap<usize, Acumulado> = HashMap::new();
    let mut total = 0usize;
    let rd = match fs::read_dir(raiz) {
        Ok(rd) => rd,
        Err(e) if desaparecio(&e) => return Some(HashMap::new()),
        Err(_) => return None,
    };
    for ent in rd {
        let Ok(ent) = ent else { return None };
        let Ok(tipo) = ent.file_type() else { continue };
        if !tipo.is_dir() {
            continue;
        }
        let nombre = ent.file_name();
        let Some(i) = nombre.to_str().and_then(|n| emparejar(n, espacios)) else { continue };
        recorrer(&ent.path(), por_espacio.entry(i).or_default(), &mut total, limite, max_archivos)?;
    }
    Some(
        por_espacio
            .into_iter()
            .filter(|(_, a)| a.fallo || a.archivos > 0)
            .map(|(i, a)| {
                let c = (!a.fallo).then(|| Conversaciones { archivos: a.archivos, mb: a.bytes as f32 / 1_048_576.0, mas_antigua: a.mas_antigua.map(fecha) });
                (espacios[i].slug.clone(), c)
            })
            .collect(),
    )
}

/// `AAAA-MM-DD` (UTC) de un instante.
fn fecha(t: SystemTime) -> String {
    let dias = t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86_400) as i64;
    let z = dias + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Cuántos días atrás se listan conversaciones (lo que conserva `cleanupPeriodDays`).
pub const DIAS_RECIENTES: u64 = 14;
/// Máximo de conversaciones por proyecto en la lista.
pub const MAX_LISTA: usize = 15;
/// Lo único que se lee de cada conversación para sacar su título.
pub const LECTURA_TITULO: usize = 64 * 1024;
const MAX_TITULO: usize = 80;

/// Títulos ya leídos, por ruta y fecha de modificación: un archivo que no cambió no se vuelve a abrir.
#[derive(Default)]
pub struct CacheTitulos {
    por_ruta: HashMap<PathBuf, (SystemTime, String)>,
    /// Archivos abiertos desde que existe la caché (para las pruebas).
    pub lecturas: usize,
    /// Bytes leídos en total (para las pruebas).
    pub bytes_leidos: usize,
}

/// `8-4-4-4-12` cifras hexadecimales: lo único que se acepta como id de conversación.
pub fn es_uuid(s: &str) -> bool {
    s.len() == 36
        && s.char_indices().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { c == '-' } else { c.is_ascii_hexdigit() })
}

/// Título limpio: separadores y controles pasan a espacio, se quitan las caracteres invisibles y
/// bidireccionales, se juntan los espacios y se recorta.
fn sanear_titulo(t: &str) -> String {
    let mut sin: String = t
        .chars()
        .filter_map(|c| match c {
            '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' => None,
            c if c.is_whitespace() => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect();
    sin = sin.split(' ').filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ");
    crate::fuentes::limpiar(&sin, MAX_TITULO).trim().to_string()
}

/// Texto de un mensaje de usuario: una cadena o el primer bloque de texto.
fn texto_de_mensaje(v: &serde_json::Value) -> Option<&str> {
    let c = v.get("message")?.get("content")?;
    match c {
        serde_json::Value::String(s) => Some(s),
        serde_json::Value::Array(b) => b.iter().find_map(|x| (x.get("type")?.as_str()? == "text").then(|| x.get("text")?.as_str()).flatten()),
        _ => None,
    }
}

/// Título de una conversación a partir de su comienzo: el `summary` si hay una línea
/// `{"type":"summary"}`; si no, el título que le puso el usuario; si no, su primer mensaje de usuario
/// (sin los de sistema ni los de meta). Vacío si no hay nada legible.
fn titulo_de(inicio: &[u8], cortado: bool) -> String {
    let (mut resumen, mut titulo_usuario, mut primero): (Option<String>, Option<String>, Option<String>) = (None, None, None);
    for linea in inicio.split(|&b| b == b'\n') {
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(linea) else { continue };
        match v.get("type").and_then(|t| t.as_str()) {
            Some("summary") if resumen.is_none() => resumen = v.get("summary").and_then(|s| s.as_str()).map(sanear_titulo).filter(|t| !t.is_empty()),
            Some("custom-title") if titulo_usuario.is_none() => titulo_usuario = v.get("customTitle").and_then(|s| s.as_str()).map(sanear_titulo).filter(|t| !t.is_empty()),
            Some("user") if primero.is_none() && v.get("isMeta").and_then(|m| m.as_bool()) != Some(true) => {
                primero = texto_de_mensaje(&v).filter(|t| !t.trim_start().starts_with('<')).map(sanear_titulo).filter(|t| !t.is_empty());
            }
            _ => {}
        }
    }
    let hallado = resumen.or(titulo_usuario).or(primero);
    if hallado.is_some() || !cortado {
        return hallado.unwrap_or_default();
    }
    // Se leyó hasta el tope y no hay título: la primera línea útil viene cortada. Se busca el texto
    // del mensaje de usuario en el trozo que sí llegó; si no hay, «(mensaje largo)».
    let ultima = inicio.rsplit(|&b| b == b'\n').next().unwrap_or(&[]);
    texto_de_linea_cortada(ultima).unwrap_or_else(|| "(mensaje largo)".to_string())
}

/// Texto de un mensaje de usuario en una línea JSON cortada: lo que hay tras `"content":"` o
/// `"text":"` hasta la comilla de cierre o el corte, con los escapes habituales deshechos.
fn texto_de_linea_cortada(linea: &[u8]) -> Option<String> {
    let l = String::from_utf8_lossy(linea);
    // El corte puede dejar fuera `"type":"user"` (según el orden de las claves): basta con que lo visible
    // no diga que es del asistente ni de meta.
    if l.contains("\"assistant\"") || l.contains("\"isMeta\":true") {
        return None;
    }
    let desde = ["\"content\":\"", "\"text\":\""].iter().filter_map(|k| l.find(k).map(|i| i + k.len())).min()?;
    let mut out = String::new();
    let mut it = l[desde..].chars();
    while let Some(c) = it.next() {
        match c {
            '"' => break,
            '\\' => match it.next() {
                Some('n') | Some('t') | Some('r') => out.push(' '),
                Some('u') => {
                    let _ = (0..4).for_each(|_| {
                        it.next();
                    });
                }
                Some(o) => out.push(o),
                None => break,
            },
            c => out.push(c),
        }
        if out.chars().count() > 4 * MAX_TITULO {
            break;
        }
    }
    let t = sanear_titulo(&out);
    (!t.is_empty() && !t.starts_with('<')).then_some(t)
}

/// Conversaciones del proyecto `slug` (carpeta exacta de su workspace) de los últimos `DIAS_RECIENTES` días, las más recientes
/// primero y como mucho `MAX_LISTA`. Solo cuentan los `.jsonl` directos de sus carpetas cuyo nombre
/// es un uuid (los demás no se pueden retomar).
pub fn listar(raiz: &Path, slug: &str, espacios: &[EspacioFuente], ahora: SystemTime, cache: &mut CacheTitulos) -> Vec<ConversacionResumen> {
    let Some(desde) = ahora.checked_sub(std::time::Duration::from_secs(DIAS_RECIENTES * 86_400)) else { return Vec::new() };
    let Ok(rd) = fs::read_dir(raiz) else { return Vec::new() };
    let mut candidatas: Vec<(SystemTime, u64, String, PathBuf)> = Vec::new();
    // Solo la carpeta exacta del workspace: las de subcarpetas y worktrees (`<ws>-...`) cuentan para
    // medir MB, pero retomar una conversación de otra rama en este proyecto sería un error.
    let Some(exacta) = espacios.iter().find(|e| e.slug == slug).and_then(|e| e.workspace.as_deref()).filter(|w| Path::new(w).is_absolute()).map(codificar) else {
        return Vec::new();
    };
    for ent in rd.flatten() {
        let Ok(tipo) = ent.file_type() else { continue };
        let nombre = ent.file_name();
        let de_la_proyecto = tipo.is_dir() && nombre.to_str() == Some(exacta.as_str());
        if !de_la_proyecto {
            continue;
        }
        let Ok(archivos) = fs::read_dir(ent.path()) else { continue };
        for a in archivos.flatten() {
            let ruta = a.path();
            let Some(id) = ruta.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".jsonl")).filter(|i| es_uuid(i)).map(String::from) else { continue };
            // `DirEntry::metadata` no sigue enlaces: un enlace no cuenta como archivo.
            let Ok(m) = a.metadata() else { continue };
            let Ok(t) = m.modified() else { continue };
            if m.is_file() && t >= desde {
                candidatas.push((t, m.len(), id, ruta));
            }
        }
    }
    candidatas.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.cmp(&b.2)));
    candidatas.truncate(MAX_LISTA);
    let mut vivas: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    let lista = candidatas
        .into_iter()
        .map(|(t, len, id, ruta)| {
            let titulo = match cache.por_ruta.get(&ruta) {
                Some((mt, tit)) if *mt == t => tit.clone(),
                _ => {
                    cache.lecturas += 1;
                    let tit = match crate::lectura::leer_inicio_bajo(raiz, &ruta, LECTURA_TITULO) {
                        Ok(b) => {
                            cache.bytes_leidos += b.len();
                            titulo_de(&b, b.len() >= LECTURA_TITULO)
                        }
                        Err(_) => String::new(),
                    };
                    cache.por_ruta.insert(ruta.clone(), (t, tit.clone()));
                    tit
                }
            };
            vivas.insert(ruta);
            ConversacionResumen {
                id,
                fecha_mod: t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64),
                kb: len.div_ceil(1024).min(u32::MAX as u64) as u32,
                titulo,
            }
        })
        .collect();
    // La caché no crece con archivos que ya no se listan (de este proyecto u otra: se reconstruye al volver).
    if cache.por_ruta.len() > 512 {
        cache.por_ruta.retain(|r, _| vivas.contains(r));
    }
    lista
}

/// Cuánto vale una lista calculada antes de recalcularla.
pub const VIGENCIA: Duration = Duration::from_secs(60);
/// Tope de proyectos guardadas en la caché de respuestas.
const MAX_RESPUESTAS: usize = 64;

/// Última respuesta buena por proyecto. Solo guarda proyectos conocidos y respuestas con Retomar
/// disponible (un fallo pasajero se vuelve a probar en el siguiente pedido) y se poda sola.
#[derive(Default)]
pub struct CacheRespuestas {
    por_slug: HashMap<String, (Instant, RespuestaConversaciones)>,
}

impl CacheRespuestas {
    pub fn len(&self) -> usize {
        self.por_slug.len()
    }

    pub fn is_empty(&self) -> bool {
        self.por_slug.is_empty()
    }

    pub fn vigente(&self, slug: &str, ahora: Instant) -> Option<RespuestaConversaciones> {
        self.por_slug.get(slug).filter(|(t, _)| ahora.saturating_duration_since(*t) < VIGENCIA).map(|(_, r)| r.clone())
    }

    pub fn guardar(&mut self, slug: &str, conocida: bool, r: RespuestaConversaciones, ahora: Instant) {
        self.por_slug.retain(|_, (t, _)| ahora.saturating_duration_since(*t) < VIGENCIA);
        if !conocida || !r.retomar {
            return;
        }
        if self.por_slug.len() >= MAX_RESPUESTAS && !self.por_slug.contains_key(slug) {
            if let Some(vieja) = self.por_slug.iter().min_by_key(|(_, (t, _))| *t).map(|(k, _)| k.clone()) {
                self.por_slug.remove(&vieja);
            }
        }
        self.por_slug.insert(slug.to_string(), (ahora, r));
    }
}

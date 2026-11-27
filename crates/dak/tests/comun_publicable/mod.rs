//! Motor para buscar en los archivos de un árbol términos no permitidos y direcciones de correo ajenas. Lo usan
//! `publicable.rs` (con una lista externa opcional) y las pruebas que solo existen en el repositorio privado.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

fn es_letra(c: char) -> bool {
    c.is_alphanumeric()
}

/// El primer término de `terminos` que aparece en `texto`. Se ignoran las mayúsculas; un término que empieza (o acaba)
/// en letra o cifra solo cuenta como palabra entera por ese lado (`_` y `-` separan).
pub fn buscar(texto: &str, terminos: &[String]) -> Option<String> {
    let t = texto.to_lowercase();
    for term in terminos {
        let term = term.to_lowercase();
        let (Some(primero), Some(ultimo)) = (term.chars().next(), term.chars().last()) else { continue };
        let mut desde = 0;
        while let Some(i) = t[desde..].find(&term) {
            let ini = desde + i;
            let fin = ini + term.len();
            let antes_ok = !es_letra(primero) || t[..ini].chars().next_back().is_none_or(|c| !es_letra(c));
            let despues_ok = !es_letra(ultimo) || t[fin..].chars().next().is_none_or(|c| !es_letra(c));
            if antes_ok && despues_ok {
                return Some(term);
            }
            desde = ini + primero.len_utf8();
        }
    }
    None
}

/// Dominios de correo que no son de nadie: el `noreply` del autor del repositorio público y los reservados para ejemplos.
fn dominio_permitido(d: &str) -> bool {
    let d = d.to_lowercase();
    ["users.noreply.github.com", "localhost"].contains(&d.as_str())
        || [".example", ".invalid", ".test"].iter().any(|t| d.ends_with(t))
        || ["example.com", "example.org", "example.net"].iter().any(|e| d == *e || d.ends_with(&format!(".{e}")))
}

/// Direcciones de correo que no son de las permitidas.
pub fn correos(texto: &str) -> Vec<String> {
    let mut v = Vec::new();
    for (i, _) in texto.match_indices('@') {
        let local: String = texto[..i].chars().rev().take_while(|c| c.is_ascii_alphanumeric() || "._%+-".contains(*c)).collect::<Vec<_>>().into_iter().rev().collect();
        let dominio: String = texto[i + 1..].chars().take_while(|c| c.is_ascii_alphanumeric() || ".-".contains(*c)).collect();
        let dominio = dominio.trim_end_matches('.');
        let tld_ok = dominio.rsplit_once('.').is_some_and(|(_, t)| t.len() >= 2 && t.chars().all(|c| c.is_ascii_alphabetic()));
        if !local.is_empty() && tld_ok && !dominio_permitido(dominio) {
            v.push(format!("{local}@{dominio}"));
        }
    }
    v
}

/// Quita del texto las frases permitidas (sin distinguir mayúsculas; deben ser ASCII).
pub fn sin_permitidos(texto: &str, permitidos: &[&str]) -> String {
    let mut t = texto.to_string();
    for p in permitidos {
        let p = p.to_ascii_lowercase();
        while let Some(i) = t.to_ascii_lowercase().find(&p) {
            t.replace_range(i..i + p.len(), "");
        }
    }
    t
}

/// Líneas que arman texto a trozos con `concat!` y que, juntando los trozos, forman un término: es ofuscar para esquivar la lista.
pub fn ofuscados(texto: &str, terminos: &[String]) -> Vec<String> {
    let compacto = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect::<String>();
    let terminos: Vec<(String, String)> = terminos.iter().map(|t| (t.clone(), compacto(t))).filter(|(_, c)| c.len() >= 3).collect();
    texto
        .lines()
        .filter(|l| l.contains("concat!("))
        .filter_map(|l| terminos.iter().find(|(_, c)| compacto(l).contains(c.as_str())).map(|(t, _)| t.clone()))
        .collect()
}

/// Reglas de una revisión.
pub struct Reglas<'a> {
    pub terminos: &'a [String],
    /// Frases que se quitan del texto antes de buscar (el nombre público del proyecto, compatibilidad documentada...).
    pub permitidos: &'a [&'a str],
    /// Rutas (desde la raíz) que no se miran aunque cuelguen de una raíz de búsqueda.
    pub excluidos: &'a [&'a str],
    /// Los archivos de pruebas que empiezan por este prefijo no se miran (existen solo en un repositorio privado).
    pub prefijo_excluido: Option<&'a str>,
}

pub fn recorrer(raiz: &Path, p: &Path, r: &Reglas, salida: &mut Vec<PathBuf>) {
    let nombre = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if matches!(nombre.as_str(), "target" | ".git" | ".claude") {
        return;
    }
    if r.excluidos.iter().any(|e| raiz.join(e) == p) || r.prefijo_excluido.is_some_and(|pre| nombre.starts_with(pre) && p.is_file()) {
        return;
    }
    if p.is_dir() {
        let mut hijos: Vec<PathBuf> = std::fs::read_dir(p).map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).collect()).unwrap_or_default();
        hijos.sort();
        for h in hijos {
            recorrer(raiz, &h, r, salida);
        }
    } else {
        salida.push(p.to_path_buf());
    }
}

/// Cada problema encontrado: `ruta: motivo`. Se miran los nombres de archivo y, si son texto, su contenido.
pub fn revisar(raiz: &Path, raices: &[PathBuf], r: &Reglas) -> Vec<String> {
    let mut archivos = Vec::new();
    for ruta in raices.iter().filter(|p| p.exists()) {
        recorrer(raiz, ruta, r, &mut archivos);
    }
    let mut problemas = Vec::new();
    for a in archivos {
        let rel = a.strip_prefix(raiz).unwrap_or(&a).to_string_lossy().replace('\\', "/");
        if let Some(t) = buscar(&rel, r.terminos) {
            problemas.push(format!("{rel}: el nombre contiene «{t}»"));
        }
        let Ok(bytes) = std::fs::read(&a) else { continue };
        let Ok(texto) = String::from_utf8(bytes) else { continue };
        for t in ofuscados(&texto, r.terminos) {
            problemas.push(format!("{rel}: arma «{t}» a trozos con concat!"));
        }
        let texto = sin_permitidos(&texto, r.permitidos);
        if let Some(t) = buscar(&texto, r.terminos) {
            problemas.push(format!("{rel}: contiene «{t}»"));
        }
        for c in correos(&texto) {
            problemas.push(format!("{rel}: correo {c}"));
        }
    }
    problemas
}

pub fn lista(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// Los términos de un archivo (uno por línea; `#` comenta).
pub fn leer_lista(ruta: &Path) -> Vec<String> {
    let Ok(t) = std::fs::read_to_string(ruta) else { return Vec::new() };
    t.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect()
}

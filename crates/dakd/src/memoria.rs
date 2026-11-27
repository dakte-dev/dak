//! Memoria (RSS) por sesión de Claude y por hijo directo (servidores MCP incluidos), medida en
//! `/proc`. Solo lectura, con tope de tiempo y tolerante: un proceso que desaparece a mitad de la
//! lectura se salta, no es un error.
//!
//! Privacidad: la línea de comandos de un proceso puede llevar tokens (`--api-key=...`, URLs con
//! credenciales), así que NUNCA se expone. El nombre visible sale de una regla fija: el nombre de
//! paquete sin versión si es un MCP conocido (`@upstash/context7-mcp` -> `context7`) o, si no, el
//! ejecutable (`comm`). No se lee `environ`.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::time::Instant;

use dak_proto::{MemoriaSesion, ProcesoMem};

use crate::almacen::SesionViva;

/// Hijos directos que se listan; el resto se agrupa en `otros`.
const MAX_PROCESOS: usize = 8;
/// De la línea de comandos solo se lee esto.
const MAX_CMDLINE: u64 = 4096;
const MAX_NOMBRE: usize = 24;
const SECRETOS: [&str; 4] = ["token", "key", "secret", "password"];

struct Proc {
    ppid: u32,
    comm: String,
}

/// Lee `contenido` de un archivo de `/proc` hasta `tope` bytes; `None` si falla (p. ej. desapareció).
fn leer(ruta: &Path, tope: u64) -> Option<Vec<u8>> {
    let mut v = Vec::new();
    fs::File::open(ruta).ok()?.take(tope).read_to_end(&mut v).ok()?;
    Some(v)
}

/// `pid (comm) S ppid ...`; el `comm` puede llevar espacios y paréntesis: se corta en el último `)`.
fn parsear_stat(s: &str) -> Option<Proc> {
    let (a, b) = (s.find('(')?, s.rfind(')')?);
    if b < a {
        return None;
    }
    let ppid = s[b + 1..].split_whitespace().nth(1)?.parse().ok()?;
    Some(Proc { ppid, comm: s[a + 1..b].to_string() })
}

/// Memoria de un proceso en kB: `Pss` de `smaps_rollup` (reparte las páginas compartidas entre
/// quienes las usan, así la suma de un árbol no cuenta dos veces lo compartido) y, si no existe o
/// no se puede leer, `VmRSS` de `status`.
fn memoria_kb(proc_: &Path, pid: u32) -> Option<u64> {
    let dir = proc_.join(pid.to_string());
    let pss = leer(&dir.join("smaps_rollup"), 4096).and_then(|t| {
        let t = String::from_utf8_lossy(&t).into_owned();
        let l = t.lines().find_map(|l| l.strip_prefix("Pss:"))?;
        l.split_whitespace().next()?.parse::<u64>().ok()
    });
    pss.or_else(|| vm_rss_kb(&dir))
}

/// RSS en kB según `status`.
fn vm_rss_kb(dir: &Path) -> Option<u64> {
    let t = leer(&dir.join("status"), 8192)?;
    let t = String::from_utf8_lossy(&t);
    let l = t.lines().find_map(|l| l.strip_prefix("VmRSS:"))?;
    l.split_whitespace().next()?.parse().ok()
}

fn tiene_secreto(s: &str) -> bool {
    let m = s.to_ascii_lowercase();
    SECRETOS.iter().any(|k| m.contains(k))
}

/// Solo `[a-z0-9._-]`, corto, y sin nada que huela a secreto.
fn sanear(s: &str) -> String {
    let limpio: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .take(MAX_NOMBRE)
        .collect::<String>()
        .to_ascii_lowercase();
    if limpio.is_empty() || tiene_secreto(&limpio) {
        "proceso".to_string()
    } else {
        limpio
    }
}

/// Nombre corto de un paquete MCP: `@upstash/context7-mcp@1.2` -> `context7`.
/// `None` si el argumento no tiene forma de nombre de paquete.
fn nombre_paquete(arg: &str) -> Option<String> {
    if arg.starts_with('-') || tiene_secreto(arg) {
        return None;
    }
    if !arg.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '@' | '/' | '.' | '_' | '-')) {
        return None; // `=`, `:`, espacios...: asignaciones, URLs, rutas con credenciales
    }
    // Versión: el `@` que no es el primero carácter.
    let sin_version = match arg[1.min(arg.len())..].find('@') {
        Some(i) => &arg[..i + 1],
        None => arg,
    };
    let (alcance, nombre) = match sin_version.strip_prefix('@') {
        Some(r) => {
            let (a, n) = r.split_once('/')?;
            (Some(a), n)
        }
        None if sin_version.contains('/') => return None, // ruta, no paquete
        None => (None, sin_version),
    };
    if nombre.contains('/') {
        return None;
    }
    let mut corto = nombre.to_ascii_lowercase();
    for suf in ["-mcp-server", "-mcp", "-server"] {
        if let Some(r) = corto.strip_suffix(suf) {
            corto = r.to_string();
        }
    }
    for pre in ["mcp-server-", "server-", "mcp-"] {
        if let Some(r) = corto.strip_prefix(pre) {
            corto = r.to_string();
        }
    }
    if corto.is_empty() || corto == "mcp" || corto == "server" {
        corto = alcance.unwrap_or("").to_ascii_lowercase();
    }
    let n = sanear(&corto);
    (n != "proceso").then_some(n)
}

/// `(nombre visible, es_mcp)` de un hijo directo. La línea de comandos se examina pero solo
/// sale de aquí un nombre de paquete o el `comm`.
fn nombre_y_mcp(comm: &str, cmdline: &[u8]) -> (String, bool) {
    let partes: Vec<String> =
        cmdline.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    let es_mcp = partes.iter().any(|a| a.to_ascii_lowercase().contains("mcp"));
    if !es_mcp {
        return (sanear(comm), false);
    }
    let paquete = partes.iter().skip(1).filter(|a| a.to_ascii_lowercase().contains("mcp")).find_map(|a| nombre_paquete(a));
    (format!("{} (mcp)", paquete.unwrap_or_else(|| sanear(comm))), true)
}

/// Foto de los procesos: `pid -> (ppid, comm)`. `None` si se acaba el tiempo o `/proc` no se lee.
struct Foto {
    procs: HashMap<u32, Proc>,
    hijos: HashMap<u32, Vec<u32>>,
}

impl Foto {
    fn tomar(proc_: &Path, limite: Instant) -> Option<Foto> {
        let mut procs = HashMap::new();
        for e in fs::read_dir(proc_).ok()? {
            if Instant::now() >= limite {
                return None;
            }
            let Ok(e) = e else { continue };
            let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
            let Some(b) = leer(&e.path().join("stat"), 1024) else { continue };
            if let Some(p) = parsear_stat(&String::from_utf8_lossy(&b)) {
                procs.insert(pid, p);
            }
        }
        let mut hijos: HashMap<u32, Vec<u32>> = HashMap::new();
        for (pid, p) in &procs {
            hijos.entry(p.ppid).or_default().push(*pid);
        }
        for v in hijos.values_mut() {
            v.sort_unstable();
        }
        Some(Foto { procs, hijos })
    }

    /// `raíz` y todos sus descendientes (sin ciclos, con tope).
    fn subarbol(&self, raiz: u32) -> Vec<u32> {
        let mut vistos = vec![raiz];
        let mut i = 0;
        while i < vistos.len() && vistos.len() < 4096 {
            for h in self.hijos.get(&vistos[i]).into_iter().flatten() {
                if !vistos.contains(h) {
                    vistos.push(*h);
                }
            }
            i += 1;
        }
        vistos
    }
}

fn mb(kb: u64) -> f32 {
    kb as f32 / 1024.0
}

/// Se acabó el tiempo a mitad de la medición.
struct Corte;

/// `Ok(None)`: el proceso ya no existe. `Err(Corte)`: no hubo tiempo.
fn medir_con(proc_: &Path, foto: &Foto, pid: u32, limite: Instant) -> Result<Option<MemoriaSesion>, Corte> {
    let Some(propia) = foto.procs.get(&pid) else { return Ok(None) };
    let suma = |raiz: u32| -> Result<u64, Corte> {
        let mut t = 0;
        for p in foto.subarbol(raiz) {
            if Instant::now() >= limite {
                return Err(Corte);
            }
            t += memoria_kb(proc_, p).unwrap_or(0); // desapareció: cuenta 0
        }
        Ok(t)
    };
    let mut procesos = vec![ProcesoMem { nombre: sanear(&propia.comm), mb: mb(memoria_kb(proc_, pid).unwrap_or(0)), es_mcp: false }];
    for h in foto.hijos.get(&pid).into_iter().flatten() {
        let Some(hijo) = foto.procs.get(h) else { continue };
        let cmd = leer(&proc_.join(h.to_string()).join("cmdline"), MAX_CMDLINE).unwrap_or_default();
        let (nombre, es_mcp) = nombre_y_mcp(&hijo.comm, &cmd);
        procesos.push(ProcesoMem { nombre, mb: mb(suma(*h)?), es_mcp });
    }
    let total_mb = procesos.iter().map(|p| p.mb).sum();
    procesos.sort_by(|a, b| b.mb.total_cmp(&a.mb));
    if procesos.len() > MAX_PROCESOS {
        let resto = procesos.split_off(MAX_PROCESOS);
        let n = resto.len();
        procesos.push(ProcesoMem { nombre: format!("otros ({n})"), mb: resto.iter().map(|p| p.mb).sum(), es_mcp: false });
    }
    Ok(Some(MemoriaSesion { total_mb, procesos }))
}

/// Memoria del árbol de `pid` en el `/proc` dado; `None` si no existe o se acaba el tiempo.
pub fn medir_arbol(proc_: &Path, pid: u32, limite: Instant) -> Option<MemoriaSesion> {
    let foto = Foto::tomar(proc_, limite)?;
    medir_con(proc_, &foto, pid, limite).ok().flatten()
}

/// Memoria de cada sesión viva con `pid` (una sola foto de `/proc` para todas).
/// `Some(m)`: medida. `None`: sin memoria (no tiene `pid` o su proceso ya no existe). Una sesión
/// que NO aparece en el mapa no se pudo medir (se acabó el tiempo o `/proc` no se leyó): quien
/// llama conserva su último valor bueno.
pub fn medir_vivas(proc_: &Path, vivas: &[SesionViva], limite: Instant) -> HashMap<String, Option<MemoriaSesion>> {
    let mut r = HashMap::new();
    let Some(foto) = Foto::tomar(proc_, limite) else { return r };
    for v in vivas {
        match v.pid.filter(|p| *p > 1) {
            None => {
                r.insert(v.session_id.clone(), None);
            }
            Some(pid) => match medir_con(proc_, &foto, pid, limite) {
                Ok(m) => {
                    r.insert(v.session_id.clone(), m);
                }
                Err(Corte) => {}
            },
        }
    }
    r
}

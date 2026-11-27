//! Equipos de agentes nativos de Claude Code, en solo lectura.
//!
//! El formato de `~/.claude/teams/<equipo>/config.json` y de `~/.claude/tasks/<equipo>/*.json` no
//! está documentado campo a campo (la documentación solo dice que `config.json` trae `members` con
//! nombre, id y tipo, y que el equipo se llama `session-` + los 8 primeros caracteres del id de la
//! sesión líder), así que el contrato es tolerante: se lee solo lo que se necesita (`members[].name`,
//! `status` de cada tarea, y opcionalmente `leadSessionId` y `cwd`) y lo demás se ignora. Si un
//! `config.json` no se entiende, la lectura entera falla con `ErrorFormato` y solo se apaga esta fuente; una tarea ilegible se salta.
//!
//! Disciplina de lectura como la de `lectura`: se abre con `O_NOFOLLOW`, solo archivos regulares,
//! 64 KB por archivo, 200 tareas por equipo (si hay más, el conteo es parcial) y 20 equipos. No se mira nada de `~/.claude` fuera de `teams` y
//! `tasks`. Las descripciones de tareas y los mensajes no se guardan: solo conteos y nombres.

use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use serde::Deserialize;

use super::{limpiar, ErrorFormato, TOPE_ID, TOPE_RUTA};
use crate::almacen::EquipoFuente;

/// Tope de bytes por archivo; uno mayor se ignora.
pub const MAX_ARCHIVO: u64 = 64 * 1024;
/// Entradas de `teams` miradas como mucho.
pub const MAX_ENTRADAS_EQUIPOS: usize = 200;
/// Tareas leídas como mucho por equipo; si hay más, el conteo es parcial.
pub const MAX_TAREAS_EQUIPO: usize = 200;
const MAX_EQUIPOS: usize = 20;
const MAX_MIEMBROS: usize = 20;
const TOPE_NOMBRE: usize = 32;

#[derive(Deserialize)]
struct Config {
    #[serde(default, rename = "leadSessionId")]
    lead_session_id: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    members: Vec<Miembro>,
}

#[derive(Deserialize)]
struct Miembro {
    #[serde(default)]
    name: String,
    #[serde(default, rename = "agentType")]
    agent_type: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
}

#[derive(Deserialize)]
struct Tarea {
    #[serde(default)]
    status: String,
}

enum Archivo {
    Texto(Vec<u8>),
    /// No existe, es un enlace o no es regular, o pasa del tope: se ignora.
    Ignorado,
}

fn err(e: impl std::fmt::Display) -> ErrorFormato {
    ErrorFormato(format!("equipos: {e}"))
}

/// ¿Es `ruta` una carpeta de verdad (no un enlace)?
fn carpeta(ruta: &Path) -> bool {
    fs::symlink_metadata(ruta).is_ok_and(|m| m.is_dir())
}

fn leer_archivo(ruta: &Path) -> Archivo {
    // O_NONBLOCK: abrir un FIFO no se queda esperando.
    let Ok(f) = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(ruta) else {
        return Archivo::Ignorado;
    };
    let Ok(m) = f.metadata() else { return Archivo::Ignorado };
    if !m.is_file() || m.size() > MAX_ARCHIVO {
        return Archivo::Ignorado;
    }
    let mut v = Vec::new();
    // Por si creció entre la comprobación y la lectura.
    if File::take(f, MAX_ARCHIVO + 1).read_to_end(&mut v).is_err() || v.len() as u64 > MAX_ARCHIVO {
        return Archivo::Ignorado;
    }
    Archivo::Texto(v)
}

/// Nombres de las entradas de una carpeta que pasan `filtro`, ordenados (resultado estable), y si
/// había más que `tope` (entonces se devuelven `tope`, las primeras en orden de disco).
fn entradas(dir: &Path, tope: usize, filtro: impl Fn(&str) -> bool) -> (Vec<String>, bool) {
    // El tope se aplica mientras se lee: una carpeta enorme no se junta entera en memoria.
    let mut v: Vec<String> = fs::read_dir(dir)
        .map(|rd| rd.filter_map(|e| e.ok()).filter_map(|e| e.file_name().into_string().ok()).filter(|n| filtro(n)).take(tope + 1).collect())
        .unwrap_or_default();
    let parcial = v.len() > tope;
    v.truncate(tope);
    v.sort();
    (v, parcial)
}

/// Lee los equipos bajo `raiz` (`~/.claude`): solo `raiz/teams` y `raiz/tasks`.
/// `Ok(None)`: ninguna de las dos carpetas existe (la fuente queda sin datos).
pub fn leer(raiz: &Path) -> Result<Option<Vec<EquipoFuente>>, ErrorFormato> {
    let (teams, tasks) = (raiz.join("teams"), raiz.join("tasks"));
    // `carpeta` no sigue enlaces: si `teams` o `tasks` es un enlace, cuenta como ausente.
    let (hay_teams, hay_tasks) = (carpeta(&teams), carpeta(&tasks));
    if !hay_teams && !hay_tasks {
        return Ok(None);
    }
    let mut equipos = Vec::new();
    for nombre in if hay_teams { entradas(&teams, MAX_ENTRADAS_EQUIPOS, |_| true).0 } else { vec![] } {
        if equipos.len() >= MAX_EQUIPOS {
            break;
        }
        let dir = teams.join(&nombre);
        // Los nombres vienen de `read_dir` (un solo componente), pero se descartan los raros.
        if nombre.starts_with('.') || !carpeta(&dir) {
            continue;
        }
        let Archivo::Texto(cfg) = leer_archivo(&dir.join("config.json")) else { continue };
        let cfg: Config = serde_json::from_slice(&cfg).map_err(|e| err(format!("{nombre}/config.json: {e}")))?;
        let lider = cfg.members.iter().find(|m| m.agent_type.as_deref() == Some("team-lead"));
        let cwd = cfg.cwd.clone().or_else(|| lider.and_then(|m| m.cwd.clone())).map(|c| limpiar(&c, TOPE_RUTA)).filter(|c| !c.is_empty());
        let miembros: Vec<String> = cfg
            .members
            .iter()
            .map(|m| limpiar(&m.name, TOPE_NOMBRE))
            .filter(|n| !n.is_empty())
            .take(MAX_MIEMBROS)
            .collect();
        let (mut abiertas, mut hechas, mut parcial) = (0u32, 0u32, false);
        let tdir = tasks.join(&nombre);
        if hay_tasks && carpeta(&tdir) {
            let (fs_, mas) = entradas(&tdir, MAX_TAREAS_EQUIPO, |f| f.ends_with(".json") && !f.starts_with('.'));
            parcial = mas;
            for f in fs_ {
                let Archivo::Texto(t) = leer_archivo(&tdir.join(&f)) else { continue };
                // Una tarea ilegible se salta: no apaga la lectura de todos los equipos.
                let Ok(t) = serde_json::from_slice::<Tarea>(&t) else { continue };
                match t.status.as_str() {
                    "pending" | "in_progress" => abiertas += 1,
                    "completed" => hechas += 1,
                    _ => {}
                }
            }
        }
        equipos.push(EquipoFuente {
            nombre: limpiar(&nombre, TOPE_ID),
            miembros,
            abiertas,
            hechas,
            parcial,
            sesion_lider: cfg.lead_session_id.map(|s| limpiar(&s, TOPE_ID)).filter(|s| !s.is_empty()),
            cwd,
        });
    }
    Ok(Some(equipos))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn carpeta_con(n: usize, sufijo: &str) -> (std::path::PathBuf, String) {
        let d = std::env::temp_dir().join(format!("dakd-entradas-{}-{sufijo}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        for i in 0..n {
            fs::write(d.join(format!("{i}.json")), "{}").unwrap();
        }
        let nombre = d.to_string_lossy().into_owned();
        (d, nombre)
    }

    #[test]
    fn entradas_se_recorta_al_leer_y_avisa() {
        let (d, _) = carpeta_con(MAX_TAREAS_EQUIPO + 300, "a");
        let (v, parcial) = entradas(&d, MAX_TAREAS_EQUIPO, |_| true);
        let _ = fs::remove_dir_all(&d);
        assert_eq!((v.len(), parcial), (MAX_TAREAS_EQUIPO, true));
    }

    #[test]
    fn entradas_justo_en_el_tope_no_es_parcial() {
        let (d, _) = carpeta_con(MAX_TAREAS_EQUIPO, "b");
        let (v, parcial) = entradas(&d, MAX_TAREAS_EQUIPO, |_| true);
        let _ = fs::remove_dir_all(&d);
        assert_eq!((v.len(), parcial), (MAX_TAREAS_EQUIPO, false));
    }
}

//! Intérprete de `claude agents --json`.

use serde::Deserialize;

use super::{limpiar, ErrorFormato, TOPE_ID, TOPE_RUTA, TOPE_TEXTO};
use crate::almacen::SesionViva;

#[derive(Deserialize)]
struct Agente {
    #[serde(default)]
    cwd: String,
    #[serde(default)]
    kind: String,
    #[serde(default, rename = "sessionId")]
    session_id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    status: String,
    #[serde(default)]
    pid: Option<u32>,
}

/// Sesiones de `claude agents` que se leen como mucho.
const MAX_AGENTES: usize = 128;

pub fn interpretar(json: &[u8]) -> Result<Vec<SesionViva>, ErrorFormato> {
    let lista: Vec<Agente> =
        serde_json::from_slice(json).map_err(|e| ErrorFormato(format!("agents: {e}")))?;
    Ok(lista
        .into_iter()
        .filter(|a| a.kind == "interactive" && !a.session_id.is_empty())
        .take(MAX_AGENTES)
        .map(|a| SesionViva {
            session_id: limpiar(&a.session_id, TOPE_ID),
            cwd: limpiar(&a.cwd, TOPE_RUTA),
            nombre: a.name.map(|n| limpiar(&n, TOPE_TEXTO)).filter(|n| !n.is_empty()),
            ocupada: a.status == "busy",
            pid: a.pid,
        })
        .collect())
}

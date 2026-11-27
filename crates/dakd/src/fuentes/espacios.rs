//! Intérprete de `espacios.listar`.

use dak_proto::Aviso;
use serde::Deserialize;

use super::{limpiar, ErrorFormato, TOPE_AVISO, TOPE_FECHA, TOPE_RUTA, TOPE_TEXTO};
use crate::almacen::EspacioFuente;

#[derive(Deserialize)]
struct Resumen {
    version: u32,
    #[serde(default)]
    proyectos: Vec<Proyecto>,
}

#[derive(Deserialize)]
struct Proyecto {
    slug: String,
    #[serde(default)]
    nombre: Option<String>,
    #[serde(default)]
    workspace: Option<String>,
    #[serde(default)]
    repos: Vec<String>,
    #[serde(default)]
    esperando: Vec<Tarjeta>,
    #[serde(default)]
    ultimo_cierre: Option<String>,
    #[serde(default)]
    avisos: Vec<Aviso>,
}

#[derive(Deserialize)]
struct Tarjeta {
    #[serde(default)]
    dias_sin_cambio: Option<u32>,
}

/// Espacios, repos por espacio y avisos por espacio que se leen como mucho.
const MAX_ESPACIOS: usize = 32;
const MAX_REPOS: usize = 20;
const MAX_AVISOS: usize = 20;

pub fn interpretar(json: &[u8]) -> Result<Vec<EspacioFuente>, ErrorFormato> {
    let r: Resumen =
        serde_json::from_slice(json).map_err(|e| ErrorFormato(format!("resumen: {e}")))?;
    if r.version != 1 {
        return Err(ErrorFormato(format!("resumen: versión {} no soportada", r.version)));
    }
    Ok(r.proyectos
        .into_iter()
        .take(MAX_ESPACIOS)
        .map(|p| {
            let slug = limpiar(&p.slug, TOPE_TEXTO);
            EspacioFuente {
                nombre: p.nombre.map(|n| limpiar(&n, TOPE_TEXTO)).unwrap_or_else(|| slug.clone()),
                slug,
                workspace: p.workspace.map(|w| limpiar(&w, TOPE_RUTA)),
                repos: p.repos.iter().take(MAX_REPOS).map(|r| limpiar(r, TOPE_RUTA)).collect(),
                esperando: p.esperando.len() as u32,
                dias_espera_max: p.esperando.iter().filter_map(|t| t.dias_sin_cambio).max(),
                ultimo_cierre: p.ultimo_cierre.map(|c| limpiar(&c, TOPE_FECHA)),
                avisos: p
                    .avisos
                    .into_iter()
                    .take(MAX_AVISOS)
                    .map(|a| Aviso { texto: limpiar(&a.texto, TOPE_AVISO), nivel: a.nivel, fecha: a.fecha.map(|f| limpiar(&f, TOPE_FECHA)) })
                    .collect(),
            }
        })
        .collect())
}

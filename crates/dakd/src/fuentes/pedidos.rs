//! Intérprete de la salida de `pedidos.listar`: los pedidos que unos proyectos le hacen a otras.

use serde::Deserialize;

use super::{limpiar, ErrorFormato, TOPE_ID, TOPE_TEXTO};
use crate::almacen::PedidoFuente;

#[derive(Deserialize)]
struct Lista {
    version: u32,
    /// Cada tarjeta se interpreta por separado: una con un campo raro se salta sin tirar las demás.
    tarjetas: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct Tarjeta {
    #[serde(default)]
    id: String,
    #[serde(default)]
    proyecto: String,
    #[serde(default)]
    titulo: String,
    #[serde(default)]
    estado: String,
    #[serde(default)]
    pedido_por: Option<String>,
    #[serde(default)]
    dias_sin_cambio: Option<u32>,
}

/// Tope de cordura de pedidos abiertos guardados en total. El tope que se ve es por proyecto destino
/// (`almacen`), que cuenta el total antes de recortar; este solo protege la memoria.
const MAX_PEDIDOS: usize = 5000;

/// Solo cuentan los pedidos que esperan algo: los cerrados no.
fn abierto(estado: &str) -> bool {
    matches!(estado, "pendiente" | "esperando")
}

pub fn interpretar(json: &[u8]) -> Result<Vec<PedidoFuente>, ErrorFormato> {
    let l: Lista = serde_json::from_slice(json).map_err(|e| ErrorFormato(format!("pedidos.listar: {e}")))?;
    if l.version != 1 {
        return Err(ErrorFormato(format!("pedidos.listar: versión {} no soportada", l.version)));
    }
    let mut abiertas: Vec<Tarjeta> = l
        .tarjetas
        .into_iter()
        .filter_map(|v| serde_json::from_value::<Tarjeta>(v).ok())
        .filter(|t| abierto(&t.estado))
        .collect();
    // Las más recientes primero (estable; sin dato al final) para que el tope no deje fuera las nuevas.
    abiertas.sort_by_key(|t| t.dias_sin_cambio.unwrap_or(u32::MAX));
    Ok(abiertas
        .into_iter()
        .filter_map(|t| {
            let de = limpiar(t.pedido_por.as_deref()?, TOPE_TEXTO);
            let destino = limpiar(&t.proyecto, TOPE_TEXTO);
            // Sin quien pide, sin destino, o un proyecto pidiéndose a sí misma: no es un pedido.
            if de.is_empty() || destino.is_empty() || de == destino {
                return None;
            }
            Some(PedidoFuente {
                id: limpiar(&t.id, TOPE_ID),
                titulo: limpiar(&t.titulo, TOPE_TEXTO),
                destino,
                de,
                dias: t.dias_sin_cambio,
                estado: limpiar(&t.estado, TOPE_TEXTO),
            })
        })
        .take(MAX_PEDIDOS)
        .collect())
}

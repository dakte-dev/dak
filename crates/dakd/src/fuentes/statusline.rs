//! Intérprete de la status line de Claude Code. Lectura por rutas sobre `Value`:
//! un campo nuevo o ausente no rompe; solo `session_id` es obligatorio.

use super::{limpiar, Cambio, ErrorFormato, TOPE_ID, TOPE_RUTA, TOPE_TEXTO};
use dak_proto::Limite;
use serde_json::Value;

fn ruta<'a>(v: &'a Value, partes: &[&str]) -> Option<&'a Value> {
    partes.iter().try_fold(v, |acc, p| acc.get(p)).filter(|x| !x.is_null())
}

fn texto(v: &Value, partes: &[&str], max: usize) -> Option<String> {
    ruta(v, partes)?.as_str().map(|s| limpiar(s, max))
}

fn limite(v: &Value, ventana: &str) -> Option<Limite> {
    let usado_pct = ruta(v, &["rate_limits", ventana, "used_percentage"])?.as_f64()? as f32;
    let reinicia = ruta(v, &["rate_limits", ventana, "resets_at"])?.as_f64()? as i64;
    Some(Limite { usado_pct, reinicia })
}

fn tokens_contexto(v: &Value) -> Option<u64> {
    let uso = ruta(v, &["context_window", "current_usage"])?;
    let suma: u64 = ["input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens"]
        .iter()
        .filter_map(|k| uso.get(k).and_then(Value::as_u64))
        .sum();
    // Tras /compact llega todo en cero hasta la siguiente llamada: se trata como vacío.
    (suma > 0).then_some(suma)
}

pub fn interpretar(json: &[u8]) -> Result<Cambio, ErrorFormato> {
    let v: Value = serde_json::from_slice(json).map_err(|e| ErrorFormato(format!("JSON inválido: {e}")))?;
    let session_id = texto(&v, &["session_id"], TOPE_ID)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ErrorFormato("falta session_id".into()))?;
    Ok(Cambio::Uso {
        session_id,
        cwd: texto(&v, &["cwd"], TOPE_RUTA).or_else(|| texto(&v, &["workspace", "current_dir"], TOPE_RUTA)),
        modelo: texto(&v, &["model", "display_name"], TOPE_TEXTO),
        contexto_pct: ruta(&v, &["context_window", "used_percentage"]).and_then(Value::as_f64).map(|x| x as f32),
        contexto_tokens: tokens_contexto(&v),
        costo_usd: ruta(&v, &["cost", "total_cost_usd"]).and_then(Value::as_f64),
        limite_5h: limite(&v, "five_hour"),
        limite_7d: limite(&v, "seven_day"),
        panel: None,
    })
}

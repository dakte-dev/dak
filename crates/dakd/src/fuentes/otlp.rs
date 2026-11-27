//! Intérprete de OTLP/HTTP JSON (`/v1/*`). Solo produce `Cambio::Tokens` (costo por sesión y agente).
//!
//! Única fuente de costo: la métrica `claude_code.cost.usage`. El log `api_request` (`cost_usd`)
//! se ignora para no contar dos veces. Todo se lee con rutas sobre `Value`, tolerando las dos formas del exportador:
//! `asInt`/`asDouble` (o `intValue`/`doubleValue`), números o cadenas, y atributos como
//! `{key, value:{stringValue}}`, `{key, stringValue}` o un objeto plano.

use super::{limpiar, Cambio, ErrorFormato, TOPE_ID, TOPE_TEXTO};
use serde_json::Value;
use std::collections::BTreeMap;

const METRICA_COSTO: &str = "claude_code.cost.usage";

/// Valor escalar de un `AnyValue` (o del propio valor si ya es escalar).
fn escalar(v: &Value) -> Option<Value> {
    if let Some(o) = v.as_object() {
        for k in ["stringValue", "intValue", "doubleValue", "boolValue", "asInt", "asDouble"] {
            if let Some(x) = o.get(k) {
                return Some(x.clone());
            }
        }
        return None;
    }
    (!v.is_null() && !v.is_array()).then(|| v.clone())
}

fn numero(v: &Value) -> Option<f64> {
    match escalar(v)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok().filter(|x: &f64| x.is_finite()),
        _ => None,
    }
}

fn cadena(v: &Value) -> Option<String> {
    match escalar(v)? {
        Value::String(s) => Some(s),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Atributos como lista de pares `{key, value|stringValue|…}` o como objeto plano.
fn atributos(v: Option<&Value>) -> BTreeMap<String, Value> {
    let mut m = BTreeMap::new();
    match v {
        Some(Value::Array(l)) => {
            for a in l {
                let Some(k) = a.get("key").and_then(Value::as_str) else { continue };
                let valor = a.get("value").cloned().unwrap_or_else(|| a.clone());
                m.insert(k.to_owned(), valor);
            }
        }
        Some(Value::Object(o)) => {
            for (k, x) in o {
                m.insert(k.clone(), x.clone());
            }
        }
        _ => {}
    }
    m
}

fn texto_attr(m: &BTreeMap<String, Value>, k: &str, max: usize) -> Option<String> {
    m.get(k).and_then(cadena).map(|s| limpiar(&s, max)).filter(|s| !s.is_empty())
}

fn lista<'a>(v: &'a Value, clave: &str) -> &'a [Value] {
    v.get(clave).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

fn tiempo(p: &Value) -> f64 {
    p.get("timeUnixNano").and_then(numero).unwrap_or(0.0)
}

fn es_delta(sum: &Value) -> bool {
    match sum.get("aggregationTemporality") {
        Some(Value::Number(n)) => n.as_i64() == Some(1),
        Some(Value::String(s)) => s == "1" || s.to_ascii_uppercase().contains("DELTA"),
        _ => false,
    }
}

/// Acumulador por (sesión, agente, temporalidad). Cada serie (conjunto completo de atributos) es
/// acumulativa por su cuenta: de ella vale el último punto; las series se suman entre sí (p. ej.
/// por modelo). En delta se suman todos los puntos. No se acumula entre cuerpos.
#[derive(Default)]
struct Grupo {
    /// serie → (tiempo del último punto, valor)
    series: BTreeMap<String, (f64, f64)>,
    suma_delta: f64,
}

type Grupos = BTreeMap<(String, Option<String>, bool), Grupo>;

fn metricas(r: &Value, recurso: &BTreeMap<String, Value>, grupos: &mut Grupos) {
    for sm in lista(r, "scopeMetrics") {
        for m in lista(sm, "metrics") {
            if m.get("name").and_then(Value::as_str) != Some(METRICA_COSTO) {
                continue;
            }
            let Some(serie) = m.get("sum").or_else(|| m.get("gauge")) else { continue };
            let delta = es_delta(serie);
            for p in lista(serie, "dataPoints") {
                let mut attrs = recurso.clone();
                attrs.extend(atributos(p.get("attributes")));
                let Some(sesion) = texto_attr(&attrs, "session.id", TOPE_ID) else { continue };
                let valor = ["asDouble", "asInt", "doubleValue", "intValue"]
                    .iter()
                    .find_map(|k| p.get(k).and_then(numero));
                let Some(valor) = valor else { continue };
                let g = grupos.entry((sesion, texto_attr(&attrs, "agent.name", TOPE_TEXTO), delta)).or_default();
                if delta {
                    g.suma_delta += valor;
                } else {
                    let clave = serde_json::to_string(&attrs).unwrap_or_default();
                    let t = tiempo(p);
                    let e = g.series.entry(clave).or_insert((t, valor));
                    if t >= e.0 {
                        *e = (t, valor);
                    }
                }
            }
        }
    }
}

pub fn interpretar(json: &[u8]) -> Result<Vec<Cambio>, ErrorFormato> {
    let v: Value = serde_json::from_slice(json).map_err(|e| ErrorFormato(format!("JSON inválido: {e}")))?;
    let claves = ["resourceMetrics", "resourceLogs", "resourceSpans"];
    if !claves.iter().any(|k| v.get(k).is_some_and(Value::is_array)) {
        return Err(ErrorFormato("no es OTLP: falta resourceMetrics, resourceLogs o resourceSpans".into()));
    }
    let mut grupos = Grupos::new();
    for r in lista(&v, "resourceMetrics") {
        let recurso = atributos(r.get("resource").and_then(|x| x.get("attributes")));
        metricas(r, &recurso, &mut grupos);
    }
    Ok(grupos
        .into_iter()
        .map(|((session_id, agente, delta), g)| Cambio::Tokens {
            session_id,
            agente,
            costo_usd: if delta { g.suma_delta } else { g.series.values().map(|(_, x)| x).sum() },
            delta,
        })
        .collect())
}

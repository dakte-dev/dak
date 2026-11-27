use dakd::fuentes::{otlp::interpretar, Cambio};

const METRICAS: &[u8] = include_bytes!("fixtures/otlp-metricas.json");
const DELTA: &[u8] = include_bytes!("fixtures/otlp-metricas-delta.json");
const FORMAS: &[u8] = include_bytes!("fixtures/otlp-metricas-formas.json");
const TOKENS: &[u8] = include_bytes!("fixtures/otlp-metricas-tokens.json");
const LOGS: &[u8] = include_bytes!("fixtures/otlp-logs.json");

/// (sesión, agente, costo, delta) de cada `Tokens`, ordenados para comparar sin depender del orden.
fn costos(c: Vec<Cambio>) -> Vec<(String, Option<String>, f64, bool)> {
    let mut v: Vec<_> = c
        .into_iter()
        .map(|c| match c {
            Cambio::Tokens { session_id, agente, costo_usd, delta } => (session_id, agente, costo_usd, delta),
            otro => panic!("solo se esperaba Tokens, llegó {otro:?}"),
        })
        .collect();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v
}

fn s(x: &str) -> Option<String> {
    Some(x.to_string())
}

#[test]
fn costo_por_agente() {
    // Acumulativo: manda el último punto de cada serie (0.05, no 0.02 ni 0.07).
    assert_eq!(
        costos(interpretar(METRICAS).unwrap()),
        vec![
            ("sesion-otlp-0001".into(), None, 0.05, false),
            ("sesion-otlp-0001".into(), s("Explore"), 0.03, false),
            ("sesion-otlp-0002".into(), s("Plan"), 0.5, false),
        ]
    );
}

#[test]
fn sin_agente() {
    let c = costos(interpretar(METRICAS).unwrap());
    assert!(c.iter().any(|(sid, a, _, _)| sid == "sesion-otlp-0001" && a.is_none()));
}

#[test]
fn session_id_en_el_recurso() {
    let c = costos(interpretar(METRICAS).unwrap());
    assert!(c.iter().any(|(sid, a, x, _)| sid == "sesion-otlp-0002" && a.as_deref() == Some("Plan") && *x == 0.5));
}

#[test]
fn temporalidad_delta_suma() {
    let c = costos(interpretar(DELTA).unwrap());
    assert_eq!(c.len(), 1);
    assert!(c[0].3, "debe marcarse delta");
    assert_eq!(c[0].0, "sesion-otlp-0003");
    assert_eq!(c[0].1.as_deref(), Some("Explore"));
    assert!((c[0].2 - 0.03).abs() < 1e-12);
}

#[test]
fn formas_int_double_y_atributos_planos() {
    assert_eq!(
        costos(interpretar(FORMAS).unwrap()),
        vec![
            ("12345".into(), s("Explore"), 2.0, false),
            ("12345".into(), s("Plan"), 0.25, false),
            ("12345".into(), s("Review"), 3.0, false),
        ]
    );
}

#[test]
fn metrica_ajena_se_ignora() {
    assert_eq!(interpretar(TOKENS).unwrap(), vec![]);
}

#[test]
fn cuerpo_no_otlp_es_error() {
    assert!(interpretar(br#"{"x":1}"#).is_err());
    assert!(interpretar(b"{").is_err());
}

#[test]
fn trazas_se_ignoran() {
    assert_eq!(interpretar(br#"{"resourceSpans":[]}"#).unwrap(), vec![]);
}

#[test]
fn api_request_en_logs_se_ignora() {
    assert_eq!(interpretar(LOGS).unwrap(), vec![]);
}

#[test]
fn punto_sin_sesion_se_descarta() {
    let j = br#"{"resourceMetrics":[{"scopeMetrics":[{"metrics":[{"name":"claude_code.cost.usage","sum":{"dataPoints":[{"asDouble":1.0}]}}]}]}]}"#;
    assert_eq!(interpretar(j).unwrap(), vec![]);
}

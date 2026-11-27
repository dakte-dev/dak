#![allow(dead_code)]
//! Estados de prueba compartidos.
use dak_proto::Estado;

pub fn estado(json: &str) -> Estado {
    serde_json::from_str(json).unwrap()
}

/// Cuatro espacios, uno por símbolo, más "Sin proyecto", alerta y fuente rota opcionales.
pub fn completo() -> Estado {
    estado(
        r#"{"version":1,"generado":0,
        "espacios":[
         {"slug":"granito","nombre":"Granito","esperando":2,"dias_espera_max":3,
          "ultimo_cierre":"2026-11-20 cierre de sprint",
          "avisos":[{"texto":"revisar contrato","nivel":"urgente"}],
          "sesiones":[{"session_id":"a","cwd":"/x/granito","nombre":"principal","actividad":"quieta",
            "contexto_pct":62.0,"costo_usd":4.1,"limite_5h":{"usado_pct":38.0,"reinicia":1},
            "limite_7d":{"usado_pct":12.0,"reinicia":1},"skills":["tdd","revision"],"alerta_cara":true}]},
         {"slug":"obra","nombre":"Obra","sesiones":[{"session_id":"b","actividad":"trabajando"}]},
         {"slug":"casa","nombre":"Casa","sesiones":[{"session_id":"c","actividad":"quieta"}]},
         {"slug":"vacio","nombre":"Vacío"}
        ],
        "sin_espacio":[{"session_id":"d","cwd":"/tmp/suelta","actividad":"quieta"}],
        "fuentes":[{"fuente":"status_line","estado":"formato_cambio"}]}"#,
    )
}

//! Formato de la línea de status: `contexto 62% · ≈$4,10 · 5h 38%` (+ aviso si hay alerta).

use dakd::almacen::Umbrales;
use dakd::fuentes::Cambio;

const AVISO: &str = "⚠ conversación larga: abre una nueva";

pub fn formatear(cambio: &Cambio, umbrales: &Umbrales) -> String {
    let Cambio::Uso { contexto_pct, contexto_tokens, costo_usd, limite_5h, .. } = cambio else {
        return String::new();
    };
    let mut partes: Vec<String> = vec![];
    if let Some(p) = contexto_pct {
        partes.push(format!("contexto {p:.0}%"));
    }
    if let Some(c) = costo_usd {
        partes.push(format!("≈${:.2}", c).replace('.', ","));
    }
    if let Some(l) = limite_5h {
        partes.push(format!("5h {:.0}%", l.usado_pct));
    }
    if umbrales.alerta(*contexto_pct, *contexto_tokens) {
        partes.push(AVISO.to_string());
    }
    partes.join(" · ")
}

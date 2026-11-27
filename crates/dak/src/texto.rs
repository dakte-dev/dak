//! Texto puro derivado del estado: lo usan `dak status` y la vista.

use dak_proto::{Actividad, Espacio, Estado, Sesion};

pub const AVISO_LARGA: &str = "⚠ conversación larga: abre una nueva";

/// ● necesita al usuario, ◐ trabajando, ○ quieta, · sin sesión.
pub fn simbolo(esperando: u32, sesiones: &[Sesion]) -> char {
    if esperando > 0 || sesiones.iter().any(|s| s.actividad == Actividad::EsperandoRespuesta) {
        '●'
    } else if sesiones.iter().any(|s| s.actividad == Actividad::Trabajando) {
        '◐'
    } else if sesiones.is_empty() {
        '·'
    } else {
        '○'
    }
}

fn detalle(esperando: u32, dias: Option<u32>, sesiones: usize) -> String {
    let mut p = vec![];
    if esperando > 0 {
        p.push(format!("espera {esperando}"));
        if let Some(d) = dias {
            p.push(format!("{d} d"));
        }
    }
    if sesiones > 0 {
        p.push(format!("{sesiones} ses."));
    }
    p.join(" · ")
}

pub fn fila_espacio(e: &Espacio) -> String {
    let base = format!("{} {:<9}", simbolo(e.esperando, &e.sesiones), e.slug);
    format!("{base} {}", detalle(e.esperando, e.dias_espera_max, e.sesiones.len())).trim_end().to_string()
}

pub fn fila_sin_proyecto(s: &[Sesion]) -> String {
    format!("{} {:<9} {}", simbolo(0, s), "Sin proyecto", detalle(0, None, s.len())).trim_end().to_string()
}

/// `contexto 62% · ≈$4,10 · 5h 38% · 7d 12%` (omite lo que falte).
pub fn metricas(s: &Sesion) -> String {
    let mut p = vec![];
    if let Some(c) = s.contexto_pct {
        p.push(format!("contexto {c:.0}%"));
    }
    if let Some(c) = s.costo_usd {
        p.push(format!("≈${c:.2}").replace('.', ","));
    }
    if let Some(l) = &s.limite_5h {
        p.push(format!("5h {:.0}%", l.usado_pct));
    }
    if let Some(l) = &s.limite_7d {
        p.push(format!("7d {:.0}%", l.usado_pct));
    }
    p.join(" · ")
}

/// Una línea por espacio (y una más para "Sin proyecto" si existe).
pub fn resumen(e: &Estado) -> String {
    let mut l: Vec<String> = e.espacios.iter().map(fila_espacio).collect();
    if !e.sin_espacio.is_empty() {
        l.push(fila_sin_proyecto(&e.sin_espacio));
    }
    if l.is_empty() {
        return "sin espacios".to_string();
    }
    l.join("\n")
}

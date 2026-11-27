//! Dibujo del panel (sin estilo final). Funciones puras sobre el `Frame`.

use dak_proto::{Espacio, Estado, EstadoFuente, Fuente, NivelAviso, Sesion, VERSION_ESTADO};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

use crate::texto::{self, AVISO_LARGA};

const AYUDA: &str = "↑/↓ j/k mover · Enter abrir · q salir";

/// Número de filas seleccionables: los espacios y, si existe, "Sin proyecto".
pub fn filas(e: &Estado) -> usize {
    e.espacios.len() + usize::from(!e.sin_espacio.is_empty())
}

pub fn dibujar(f: &mut Frame, estado: &Estado, sel: usize) {
    dibujar_con(f, estado, sel, None);
}

/// Como `dibujar`, con un mensaje opcional que ocupa el lugar de la ayuda en la última línea.
pub fn dibujar_con(f: &mut Frame, estado: &Estado, sel: usize, mensaje: Option<&str>) {
    let n = filas(estado);
    let sel = sel.min(n.saturating_sub(1));
    let [cuerpo, avisos, ayuda] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(1), Constraint::Length(1)]).areas(f.area());
    let [izq, der] = Layout::horizontal([Constraint::Length(36), Constraint::Min(10)]).areas(cuerpo);

    // Izquierda: una fila por espacio y el grupo "Sin proyecto".
    let mut filas_txt: Vec<Line> = estado.espacios.iter().map(|e| Line::from(texto::fila_espacio(e))).collect();
    if !estado.sin_espacio.is_empty() {
        filas_txt.push(Line::from(texto::fila_sin_proyecto(&estado.sin_espacio)));
    }
    if n == 0 {
        filas_txt.push(Line::from("sin espacios"));
    } else {
        filas_txt[sel] = filas_txt[sel].clone().style(Style::new().add_modifier(Modifier::REVERSED));
    }
    f.render_widget(Paragraph::new(filas_txt).block(Block::new().borders(Borders::RIGHT).title("Espacios")), izq);

    // Derecha: detalle del elegido.
    let detalle = if n == 0 {
        vec![]
    } else if sel < estado.espacios.len() {
        detalle_espacio(&estado.espacios[sel])
    } else {
        sesiones_lineas(&estado.sin_espacio)
    };
    f.render_widget(Paragraph::new(detalle), der);

    f.render_widget(Paragraph::new(linea_avisos(estado)), avisos);
    f.render_widget(Paragraph::new(mensaje.unwrap_or(AYUDA).to_string()), ayuda);
}

fn nombre_sesion(s: &Sesion) -> String {
    s.nombre
        .clone()
        .filter(|n| !n.is_empty())
        .or_else(|| s.cwd.rsplit('/').find(|p| !p.is_empty()).map(String::from))
        .unwrap_or_else(|| s.session_id.clone())
}

fn sesiones_lineas(ses: &[Sesion]) -> Vec<Line<'static>> {
    let mut l = vec![];
    for s in ses {
        l.push(Line::from(format!("{}  {}", nombre_sesion(s), texto::metricas(s)).trim_end().to_string()));
        if !s.skills.is_empty() {
            l.push(Line::from(format!("  skills: {}", s.skills.join(", "))));
        }
        if s.alerta_cara {
            l.push(Line::from(format!("  {AVISO_LARGA}")));
        }
    }
    l
}

fn detalle_espacio(e: &Espacio) -> Vec<Line<'static>> {
    let titulo = if e.nombre.is_empty() { e.slug.clone() } else { e.nombre.clone() };
    let mut l = vec![Line::from(titulo).style(Style::new().add_modifier(Modifier::BOLD))];
    if e.sesiones.is_empty() {
        l.push(Line::from("sin sesiones"));
    }
    l.extend(sesiones_lineas(&e.sesiones));
    if !e.avisos.is_empty() {
        l.push(Line::from(""));
        for a in &e.avisos {
            let nivel = match a.nivel {
                NivelAviso::Urgente => "urgente",
                NivelAviso::Atencion => "atención",
                NivelAviso::Info => "info",
            };
            l.push(Line::from(format!("[{nivel}] {}", a.texto)));
        }
    }
    if let Some(c) = &e.ultimo_cierre {
        l.push(Line::from(""));
        l.push(Line::from(format!("último cierre: {c}")));
    }
    l
}

fn nombre_fuente(f: Fuente) -> &'static str {
    match f {
        Fuente::StatusLine => "costo",
        Fuente::Hooks => "actividad",
        Fuente::Telemetria => "telemetría",
        Fuente::Agentes => "agentes",
        Fuente::Espacios => "espacios",
        Fuente::Pedidos => "pedidos",
        Fuente::Equipos => "equipos",
        Fuente::Retomar => "retomar",
        Fuente::Otra => "otra fuente",
    }
}

/// Fuentes en `Error` o `FormatoCambio` (`SinDatos` es ruido al arrancar) y aviso de versión del estado.
pub fn linea_avisos(e: &Estado) -> String {
    let mut p = vec![];
    if e.version != VERSION_ESTADO {
        p.push(format!("⚠ versión de estado {} (se esperaba {VERSION_ESTADO})", e.version));
    }
    for s in e.fuentes.iter().filter(|s| matches!(s.estado, EstadoFuente::Error | EstadoFuente::FormatoCambio)) {
        let motivo = match (&s.detalle, s.estado) {
            (Some(d), _) if !d.is_empty() => d.clone(),
            (_, EstadoFuente::FormatoCambio) => "formato cambió".into(),
            _ => "error".into(),
        };
        p.push(format!("sin datos de {}: {motivo}", nombre_fuente(s.fuente)));
    }
    p.join(" | ")
}

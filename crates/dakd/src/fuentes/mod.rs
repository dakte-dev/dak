//! Intérpretes de las fuentes de datos. `Cambio` es el vocabulario común.

pub mod agentes;
pub mod equipos;
pub mod espacios;
pub mod hooks;
pub mod otlp;
pub mod pedidos;
pub mod statusline;

use dak_proto::{Actividad, Limite};

/// Topes de largo (en caracteres) de los textos que llegan de fuera: nada de lo que mande una fuente
/// debe poder hinchar el almacén ni el JSON del Estado.
pub const TOPE_TEXTO: usize = 96;
pub const TOPE_ID: usize = 128;
pub const TOPE_RUTA: usize = 256;
pub const TOPE_AVISO: usize = 256;
pub const TOPE_FECHA: usize = 64;
/// Primeras palabras del mensaje del usuario que se guardan (solo en memoria).
pub const TOPE_PEDIDO: usize = 120;
/// Resumen de lo que hace una herramienta (solo memoria).
pub const TOPE_RESUMEN: usize = 60;
/// Primera línea del resultado de un subagente (solo memoria).
pub const TOPE_RESULTADO: usize = 120;

/// Quita los caracteres de control y recorta a `max` caracteres (siempre en un límite de `char`).
pub fn limpiar(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// Texto de una sola línea para mostrar: los escapes de terminal (CSI y OSC) se quitan enteros, los
/// separadores y controles pasan a un espacio, las caracteres invisibles y bidireccionales se quitan, los
/// espacios se juntan y se recorta a `max` caracteres (por carácter, nunca a media letra). Vacío = nada visible.
pub fn una_linea(s: &str, max: usize) -> String {
    // Los textos largos se cortan antes: solo importan los primeros caracteres.
    let s: String = s.chars().take(max.saturating_mul(8).max(64)).collect();
    let s = s.as_str();
    let mut sal = String::new();
    let mut it = s.chars().peekable();
    let mut espacio = true; // evita un espacio inicial
    while let Some(c) = it.next() {
        if c == '\u{1b}' {
            match it.peek() {
                Some('[') => {
                    it.next();
                    while let Some(x) = it.next() {
                        if ('\u{40}'..='\u{7e}').contains(&x) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    it.next();
                    while let Some(x) = it.next() {
                        if x == '\u{7}' {
                            break;
                        }
                        if x == '\u{1b}' && it.peek() == Some(&'\\') {
                            it.next();
                            break;
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        if matches!(c, '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{AD}' | '\u{180E}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}' | '\u{E0000}'..='\u{E007F}' | '\u{E0100}'..='\u{E01EF}') {
            continue;
        }
        if c.is_whitespace() || c.is_control() {
            if !espacio {
                sal.push(' ');
                espacio = true;
            }
            continue;
        }
        sal.push(c);
        espacio = false;
    }
    let sal: String = sal.trim_end().chars().take(max).collect();
    sal.trim_end().to_string()
}

#[derive(Debug, Clone, PartialEq)]
pub enum Cambio {
    Uso {
        session_id: String,
        cwd: Option<String>,
        modelo: Option<String>,
        contexto_pct: Option<f32>,
        contexto_tokens: Option<u64>,
        costo_usd: Option<f64>,
        limite_5h: Option<Limite>,
        limite_7d: Option<Limite>,
        /// Panel de la ventana (cabecera `X-Dak-Pane`); lo rellena el servidor, no el intérprete.
        panel: Option<u32>,
    },
    Actividad { session_id: String, cwd: Option<String>, actividad: Actividad },
    Skill { session_id: String, nombre: String },
    /// `agente_id`/`tipo` vienen de `agent_id`/`agent_type` del hook; pueden faltar. `resultado`: al
    /// terminar, la primera línea no vacía de su respuesta final (`last_assistant_message`).
    Subagente { session_id: String, inicio: bool, agente_id: Option<String>, tipo: Option<String>, ts_ms: i64, resultado: Option<String> },
    /// Una herramienta que empieza (PreToolUse). `agente_id` si la usa un subagente; `resumen` corto
    /// y sin contenido (ver `hooks::resumen_herramienta`). Las herramientas `Skill` y `Agent` no vienen
    /// aquí: tienen su propio cambio.
    Herramienta { session_id: String, agente_id: Option<String>, nombre: String, resumen: Option<String> },
    /// Se llama a la herramienta `Agent`: lo que se pidió, antes de que el subagente arranque
    /// (SubagentStart no trae ni tarea ni modelo).
    /// `segundo_plano`: la llamada trae `run_in_background`; `tool_use_id`: para emparejarla con su respuesta.
    LlamadaAgente { session_id: String, tipo: Option<String>, descripcion: Option<String>, modelo: Option<String>, segundo_plano: bool, tool_use_id: Option<String> },
    /// La llamada a `Agent` terminó sin que arrancara ningún subagente (permiso denegado, hook que
    /// bloquea, tipo inválido): su entrada en la cola de llamadas ya no vale.
    LlamadaTerminada { session_id: String, tool_use_id: Option<String>, descripcion: Option<String> },
    /// `Stop`: terminó el turno. Cierra el pedido y los subagentes de primer plano que sigan abiertos.
    Parada { session_id: String },
    /// `SessionStart` (también al reanudar o compactar): se olvida lo pendiente y se cierra lo abierto.
    Inicio { session_id: String },
    /// Respuesta de `Agent` en segundo plano: el id del subagente con su tarea y el modelo ya resuelto.
    /// Llega antes que su SubagentStart (comprobado con claude 2.1.332).
    /// `segundo_plano`: el lanzamiento fue asíncrono (`isAsync`).
    AgenteLanzado { session_id: String, agente_id: String, descripcion: Option<String>, modelo: Option<String>, segundo_plano: bool, tool_use_id: Option<String> },
    /// Un pedido del usuario (UserPromptSubmit). `texto`: solo sus primeras palabras (`TOPE_PEDIDO`),
    /// saneadas y sin etiquetas pegadas; vive únicamente en memoria.
    Pedido { session_id: String, ts_ms: i64, texto: Option<String> },
    Fin { session_id: String },
    /// Costo de una serie (sesión y agente) tal como llegó en un cuerpo OTLP; el intérprete no
    /// acumula entre cuerpos. Si `delta`, `costo_usd` es un incremento y el almacén lo suma;
    /// si no, es el total acumulado y el almacén reemplaza el valor anterior.
    Tokens { session_id: String, agente: Option<String>, costo_usd: f64, delta: bool },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ErrorFormato(pub String);

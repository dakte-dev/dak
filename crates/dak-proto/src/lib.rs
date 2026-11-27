//! Tipos del estado que `dakd` publica y que consumen el panel y el resto de crates.
//! Contrato tolerante: sin `deny_unknown_fields`, y `Option`/`Vec` con `default`.

use serde::{Deserialize, Serialize};

pub const VERSION_ESTADO: u32 = 1;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Estado {
    #[serde(default)]
    pub version: u32,
    /// epoch ms
    #[serde(default)]
    pub generado: i64,
    #[serde(default)]
    pub espacios: Vec<Espacio>,
    #[serde(default)]
    pub sin_espacio: Vec<Sesion>,
    #[serde(default)]
    pub fuentes: Vec<SaludFuente>,
    /// Paneles de la ventana que corren un agente (Claude, Codex, Gemini) y los abiertos con una
    /// proyecto. Las consolas sueltas no aparecen: sin entrada, un panel es una consola.
    #[serde(default)]
    pub paneles: Vec<PanelEstado>,
    /// Cómo se presenta la lista de proyectos y qué funciones opcionales ofrece la fuente.
    #[serde(default)]
    pub interfaz: Interfaz,
}

/// De dónde sale la lista de proyectos de la barra.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum OrigenProyectos {
    /// Los `[[proyecto]]` de `config.toml`.
    Config,
    /// La orden externa configurada en `espacios.listar`.
    Externo,
    /// Ninguna: la barra está vacía y la ventana explica cómo añadir proyectos.
    #[default]
    #[serde(other)]
    Ninguno,
}

/// Lo que la ventana necesita saber de la configuración para presentarse (nada secreto).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Default)]
pub struct Interfaz {
    /// Etiqueta (plural) del grupo de proyectos (`[ui] nombre_grupo`); vacía = la de siempre, «Proyectos».
    #[serde(default)]
    pub nombre_grupo: String,
    #[serde(default)]
    pub origen: OrigenProyectos,
    /// La fuente da lo que espera cada proyecto: «Ver lo que te espera» solo aparece si es `true`.
    #[serde(default)]
    pub esperas: bool,
    /// Hay una orden configurada para crear la tarjeta de revisión («Pedir al proyecto que lo revise»).
    #[serde(default)]
    pub revision: bool,
    /// Existe el archivo de ajustes de Dak para Claude Code (`dak instalar`). Sin él Dak no recibe datos de las sesiones.
    #[serde(default)]
    pub ajustes_instalados: bool,
}

/// Un panel de la ventana tal como lo ve el demonio (proceso en primer plano de su PTY).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct PanelEstado {
    #[serde(default)]
    pub panel: u32,
    #[serde(default)]
    pub agente: TipoAgente,
    /// Proyecto (slug) con la que se abrió el panel, si se abrió pidiendo una.
    #[serde(default, alias = "marca")]
    pub proyecto: Option<String>,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub titulo: Option<String>,
}

/// Qué programa corre en primer plano en un panel.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TipoAgente {
    Claude,
    Codex,
    Gemini,
    #[default]
    #[serde(other)]
    Consola,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Espacio {
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub nombre: String,
    #[serde(default)]
    pub workspace: Option<String>,
    #[serde(default)]
    pub esperando: u32,
    #[serde(default)]
    pub dias_espera_max: Option<u32>,
    #[serde(default)]
    pub ultimo_cierre: Option<String>,
    #[serde(default)]
    pub avisos: Vec<Aviso>,
    #[serde(default)]
    pub sesiones: Vec<Sesion>,
    /// Lo que ocupan en disco las conversaciones de Claude Code del proyecto; `None` sin dato.
    #[serde(default)]
    pub conversaciones: Option<Conversaciones>,
    /// Pedidos que otros proyectos le hacen a esta (los más recientes primero).
    #[serde(default)]
    pub pedidos: Vec<PedidoEntreProyectos>,
    /// Pedidos abiertos a este proyecto antes de recortar `pedidos` (tope por destino); 0 si el
    /// demonio no lo informa. La barra de estado cuenta con este número, no con `pedidos.len()`.
    #[serde(default)]
    pub pedidos_total: u32,
}

/// Un pedido abierto de un proyecto (`de`) a otra.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct PedidoEntreProyectos {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub titulo: String,
    /// Slug del proyecto que pide.
    #[serde(default)]
    pub de: String,
    /// Nombre visible de ese proyecto, si se conoce.
    #[serde(default)]
    pub de_nombre: Option<String>,
    #[serde(default)]
    pub dias: Option<u32>,
    #[serde(default)]
    pub estado: String,
}

/// Tamaño de las conversaciones de un proyecto (solo metadatos: nunca se lee su contenido).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Conversaciones {
    #[serde(default)]
    pub archivos: u32,
    #[serde(default)]
    pub mb: f32,
    /// Fecha (`AAAA-MM-DD`, UTC) de modificación del archivo más antiguo.
    #[serde(default)]
    pub mas_antigua: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Aviso {
    #[serde(default)]
    pub texto: String,
    #[serde(default)]
    pub nivel: NivelAviso,
    #[serde(default)]
    pub fecha: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum NivelAviso {
    Atencion,
    Urgente,
    #[default]
    #[serde(other)]
    Info,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Sesion {
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub nombre: Option<String>,
    #[serde(default)]
    pub actividad: Actividad,
    #[serde(default)]
    pub modelo: Option<String>,
    #[serde(default)]
    pub contexto_pct: Option<f32>,
    #[serde(default)]
    pub contexto_tokens: Option<u64>,
    #[serde(default)]
    pub costo_usd: Option<f64>,
    #[serde(default)]
    pub limite_5h: Option<Limite>,
    #[serde(default)]
    pub limite_7d: Option<Limite>,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub subagentes_activos: u32,
    #[serde(default)]
    pub alerta_cara: bool,
    /// Qué umbral disparó `alerta_cara` (el porcentaje si saltan los dos); `None` sin alerta o si el
    /// demonio no lo dice.
    #[serde(default)]
    pub alerta_motivo: Option<MotivoAlerta>,
    /// Panel de la ventana cuya status line informó por última vez esta sesión.
    #[serde(default)]
    pub panel: Option<u32>,
    #[serde(default)]
    pub ultima_actividad: i64,
    /// Línea de tiempo acotada de la sesión, de la más antigua a la más reciente.
    #[serde(default)]
    pub linea: Vec<EventoLinea>,
    /// Memoria (RSS) del árbol de procesos de la sesión; `None` si no se pudo medir.
    #[serde(default)]
    pub memoria: Option<MemoriaSesion>,
    /// Equipo de agentes nativo de Claude Code al que pertenece la sesión (solo lectura); `None` si no hay.
    #[serde(default)]
    pub equipo: Option<EquipoNativo>,
}

/// Por qué una conversación se considera larga.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum MotivoAlerta {
    /// Se pasó del umbral de tokens (ventanas de 1M: el porcentaje puede seguir bajo).
    Tokens,
    /// Se pasó del umbral de porcentaje de contexto.
    Pct,
    #[default]
    #[serde(other)]
    Otro,
}

/// Resumen de un equipo de agentes nativo: nunca descripciones ni mensajes, solo nombres y conteos.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct EquipoNativo {
    #[serde(default)]
    pub nombre: String,
    #[serde(default)]
    pub miembros: Vec<String>,
    /// Tareas pendientes o en curso.
    #[serde(default)]
    pub tareas_abiertas: u32,
    #[serde(default)]
    pub tareas_hechas: u32,
    /// Se leyeron solo parte de las tareas (tope por equipo): los conteos son un mínimo («≥»).
    #[serde(default)]
    pub parcial: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct MemoriaSesion {
    #[serde(default)]
    pub total_mb: f32,
    /// Un elemento por hijo directo de la sesión, de mayor a menor.
    #[serde(default)]
    pub procesos: Vec<ProcesoMem>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ProcesoMem {
    /// Nombre corto y saneado (nunca argumentos).
    #[serde(default)]
    pub nombre: String,
    #[serde(default)]
    pub mb: f32,
    #[serde(default)]
    pub es_mcp: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct EventoLinea {
    #[serde(default)]
    pub ts_ms: i64,
    #[serde(default)]
    pub tipo: TipoEvento,
    /// Nombre de la skill o tipo del subagente.
    #[serde(default)]
    pub etiqueta: Option<String>,
    /// Cierre del evento; `None` si sigue abierto o no tiene duración.
    #[serde(default)]
    pub fin_ms: Option<i64>,
    #[serde(default)]
    pub costo_usd: Option<f64>,
    #[serde(default)]
    pub agente_id: Option<String>,
    /// `Pedido`: las primeras palabras del mensaje del usuario (120 caracteres como mucho, saneadas).
    /// Solo vive en la memoria de `dakd` y en el `Estado` que sirve: nunca se escribe a disco.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texto: Option<String>,
    /// `Pedido`: costo total de la sesión al empezar (el del turno es el del siguiente pedido, o el actual de la sesión, menos este).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub costo_base: Option<f64>,
    /// `Pedido`: cuántas veces usó cada herramienta el agente principal en este turno (las de los
    /// subagentes van en sus `acciones`). Mismo ciclo de vida que `texto`: solo memoria.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub herramientas: Vec<ConteoHerramienta>,
    /// `Subagente`: modelo (el ya resuelto si se conoce, si no el pedido) y tarea en pocas palabras.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modelo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub descripcion: Option<String>,
    /// `Subagente`: primera línea no vacía de su respuesta final (120 caracteres), cuando terminó.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resultado: Option<String>,
    /// `Subagente`: sus últimas acciones (8 como mucho), de la más antigua a la más reciente.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acciones: Vec<AccionAgente>,
    /// `Subagente`: lanzado en segundo plano (sobrevive al `Stop` de la sesión; se cierra con su `SubagentStop`).
    #[serde(default, skip_serializing_if = "es_falso")]
    pub segundo_plano: bool,
    /// `Subagente`: se cerró sin que llegara su `SubagentStop` (el `Stop` de la sesión, otro pedido, un
    /// reinicio o 30 minutos sin noticias de un subagente en segundo plano).
    #[serde(default, skip_serializing_if = "es_falso")]
    pub sin_cierre: bool,
    /// `Subagente`: última vez (ms) que se supo de él (cada herramienta que usa); 0 = solo su arranque.
    #[serde(default, skip_serializing_if = "es_cero")]
    pub ultimo_ms: i64,
}

fn es_falso(b: &bool) -> bool {
    !*b
}

fn es_cero(n: &i64) -> bool {
    *n == 0
}

/// Detalle del flujo de una sesión (texto de los pedidos, herramientas, tareas y resultados de los
/// subagentes). Va en su propia trama `Flujo`, solo por el socket Unix y solo para la sesión a la que
/// la ventana se suscribe: nunca en el `Estado` ni por HTTP.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct FlujoSesion {
    #[serde(default)]
    pub session_id: String,
    /// La misma línea del `Estado`, con todo el detalle.
    #[serde(default)]
    pub linea: Vec<EventoLinea>,
}

/// Una herramienta y las veces que se usó.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct ConteoHerramienta {
    #[serde(default)]
    pub nombre: String,
    #[serde(default)]
    pub n: u32,
}

/// Una acción de un subagente: la herramienta y un resumen corto (nunca contenido de archivos ni el comando entero).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct AccionAgente {
    #[serde(default)]
    pub herramienta: String,
    #[serde(default)]
    pub texto: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TipoEvento {
    Pedido,
    Skill,
    Subagente,
    Espera,
    Fin,
    #[default]
    #[serde(other)]
    Otro,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Limite {
    #[serde(default)]
    pub usado_pct: f32,
    /// epoch s
    #[serde(default)]
    pub reinicia: i64,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Actividad {
    Trabajando,
    Quieta,
    EsperandoRespuesta,
    #[default]
    #[serde(other)]
    Desconocida,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct SaludFuente {
    #[serde(default)]
    pub fuente: Fuente,
    #[serde(default)]
    pub estado: EstadoFuente,
    #[serde(default)]
    pub detalle: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Fuente {
    StatusLine,
    Hooks,
    Telemetria,
    Agentes,
    Espacios,
    Pedidos,
    Equipos,
    /// Que `espacios.abrir --dry-run` siga dando la línea esperada (lo que necesita «Retomar»).
    Retomar,
    #[default]
    #[serde(other)]
    Otra,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum EstadoFuente {
    Ok,
    SinDatos,
    FormatoCambio,
    #[default]
    #[serde(other)]
    Error,
}

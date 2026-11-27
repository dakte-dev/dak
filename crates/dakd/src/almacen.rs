//! El almacén: aplica los cambios de las fuentes, une sesiones con espacios y produce el `Estado`.
//! El tiempo siempre llega como parámetro (ms desde epoch); aquí nunca se lee el reloj.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use dak_proto::{
    Actividad, Aviso, Conversaciones, EquipoNativo, Interfaz, OrigenProyectos, MotivoAlerta, EstadoFuente, Espacio, Estado, EventoLinea, Fuente, Limite, MemoriaSesion, PedidoEntreProyectos,
    SaludFuente, Sesion, TipoEvento, VERSION_ESTADO, AccionAgente, ConteoHerramienta, FlujoSesion,
};

use crate::fuentes::Cambio;

const CADUCA_SOLO_HOOKS_MS: i64 = 10 * 60 * 1000;
const QUIETA_TRAS_MS: i64 = 60_000;
const MAX_SKILLS: usize = 20;
/// Tope de sesiones guardadas. Solo las que no aparecen en `claude agents` se descartan por él.
const MAX_SESIONES: usize = 64;
/// Tope de eventos de la línea de tiempo por sesión.
const MAX_LINEA: usize = 60;
/// Tope global del detalle del flujo (textos de pedidos, resúmenes, tareas y resultados) entre todas las
/// sesiones. Al pasarlo se descarta el detalle de las sesiones más antiguas sin actividad.
pub const TOPE_DETALLE_BYTES: usize = 8 << 20;
/// Acciones que se recuerdan por subagente.
const MAX_ACCIONES: usize = 8;
/// Herramientas distintas que se cuentan por turno.
const MAX_CONTEOS: usize = 16;
/// Llamadas a `Agent` que esperan a su subagente, y subagentes lanzados que esperan su arranque (por sesión).
const MAX_LLAMADAS: usize = 8;
const MAX_LANZADOS: usize = 16;
/// Una llamada a `Agent` o un lanzamiento que no se emparejan con un `SubagentStart` en este tiempo caducan.
const CADUCA_LLAMADA_MS: i64 = 60_000;
/// Un subagente en segundo plano sin ninguna noticia suya en este tiempo se da por cerrado.
const CADUCA_SEGUNDO_PLANO_MS: i64 = 30 * 60 * 1000;
/// Tope de agentes distintos con costo acumulado por sesión.
const MAX_AGENTES_COSTO: usize = 50;
/// Dos pedidos de la misma sesión más juntos que esto son uno (un `/skill` dispara dos hooks).
const FUSION_PEDIDO_MS: i64 = 2_000;
const ERRORES_PARA_FORMATO: u32 = 3;
const FUENTES: [Fuente; 8] = [
    Fuente::StatusLine,
    Fuente::Hooks,
    Fuente::Telemetria,
    Fuente::Agentes,
    Fuente::Espacios,
    Fuente::Pedidos,
    Fuente::Equipos,
    Fuente::Retomar,
];
/// Pedidos que se guardan por proyecto destino (la ventana enseña unos pocos y cuenta el resto).
const MAX_PEDIDOS_POR_PROYECTO: usize = 20;

#[derive(Debug, Clone, PartialEq)]
pub struct Umbrales {
    pub contexto_pct: f32,
    pub contexto_tokens: u64,
}

impl Default for Umbrales {
    fn default() -> Self {
        Umbrales { contexto_pct: 60.0, contexto_tokens: 150_000 }
    }
}

impl Umbrales {
    /// Única definición de "conversación cara": el límite exacto ya cuenta (>=).
    pub fn alerta(&self, contexto_pct: Option<f32>, contexto_tokens: Option<u64>) -> bool {
        self.motivo(contexto_pct, contexto_tokens).is_some()
    }

    /// Qué umbral salta (el porcentaje si saltan los dos, que es el que se ve en la barra).
    pub fn motivo(&self, contexto_pct: Option<f32>, contexto_tokens: Option<u64>) -> Option<MotivoAlerta> {
        if contexto_pct.is_some_and(|p| p >= self.contexto_pct) {
            Some(MotivoAlerta::Pct)
        } else if contexto_tokens.is_some_and(|t| t >= self.contexto_tokens) {
            Some(MotivoAlerta::Tokens)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EspacioFuente {
    pub slug: String,
    pub nombre: String,
    pub workspace: Option<String>,
    pub repos: Vec<String>,
    pub esperando: u32,
    pub dias_espera_max: Option<u32>,
    pub ultimo_cierre: Option<String>,
    pub avisos: Vec<Aviso>,
}

/// Un pedido abierto según `pedidos.listar`: el proyecto `de` le pide algo a `destino`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PedidoFuente {
    pub id: String,
    pub titulo: String,
    pub destino: String,
    pub de: String,
    pub dias: Option<u32>,
    pub estado: String,
}

/// Un equipo de agentes nativo leído de `~/.claude/teams` y `~/.claude/tasks` (solo nombres y conteos).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EquipoFuente {
    /// Nombre del equipo (el de su carpeta: `session-` y los 8 primeros caracteres del id de la sesión líder).
    pub nombre: String,
    pub miembros: Vec<String>,
    pub abiertas: u32,
    pub hechas: u32,
    /// Hubo más tareas que el tope por equipo: los conteos son un mínimo.
    pub parcial: bool,
    /// Id de sesión de la líder, si la configuración lo trae.
    pub sesion_lider: Option<String>,
    /// Directorio de trabajo de la líder, si la configuración lo trae.
    pub cwd: Option<String>,
}

/// Una sesión según `claude agents --json`.
#[derive(Debug, Clone, PartialEq)]
pub struct SesionViva {
    pub session_id: String,
    pub cwd: String,
    pub nombre: Option<String>,
    pub ocupada: bool,
    /// Proceso de la sesión (`pid` de `claude agents`).
    pub pid: Option<u32>,
}

/// Lo que pidió una llamada a `Agent`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Llamada {
    tipo: Option<String>,
    descripcion: Option<String>,
    modelo: Option<String>,
    segundo_plano: bool,
    tool_use_id: Option<String>,
    ts_ms: i64,
}

/// Lo que dijo la respuesta de `Agent` sobre un subagente que aún no ha arrancado.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Lanzado {
    id: String,
    descripcion: Option<String>,
    modelo: Option<String>,
    segundo_plano: bool,
    ts_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct SesionInterna {
    cwd: String,
    nombre: Option<String>,
    modelo: Option<String>,
    contexto_pct: Option<f32>,
    contexto_tokens: Option<u64>,
    costo_usd: Option<f64>,
    limite_5h: Option<Limite>,
    limite_7d: Option<Limite>,
    panel: Option<u32>,
    skills: Vec<String>,
    ultimo_hook: Option<(Actividad, i64)>,
    linea: Vec<EventoLinea>,
    /// Llamadas a `Agent` cuyo subagente aún no arrancó, de la más antigua a la más reciente.
    llamadas: Vec<Llamada>,
    /// Subagentes lanzados (con su tarea y modelo) cuyo SubagentStart aún no llegó.
    lanzados: Vec<Lanzado>,
    /// Costo acumulado por nombre de agente (el `agent.name` de la telemetría).
    costo_agentes: HashMap<String, f64>,
    ocupada: Option<bool>,
    /// Último valor bueno de memoria y cuándo se midió (ms).
    memoria: Option<(MemoriaSesion, i64)>,
    /// Ya apareció en alguna lista de `claude agents`.
    vista_en_agentes: bool,
    /// Último cambio, ms.
    ultimo_cambio: i64,
    /// Bytes de detalle del flujo que guarda la línea (se recalcula al cambiarla).
    detalle_bytes: usize,
}

/// Resultado de un intento de leer una fuente.
#[derive(Debug, Clone, PartialEq)]
pub enum Resultado {
    Ok,
    /// El comando no existe, tardó demasiado o salió con código distinto de 0 (→ `Error`).
    FalloComando(String),
    /// La salida no se pudo interpretar (tras varios seguidos → `FormatoCambio`).
    FalloFormato(String),
    /// El formato ya no es el esperado: `FormatoCambio` al instante, sin esperar varios fallos seguidos.
    FormatoCambiado(String),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct SaludInterna {
    recibido: bool,
    registrado: Option<EstadoFuente>,
    errores: u32,
    detalle: Option<String>,
}

pub struct Almacen {
    umbrales: Umbrales,
    sesiones: HashMap<String, SesionInterna>,
    espacios: Vec<EspacioFuente>,
    pedidos: Vec<PedidoFuente>,
    equipos: Vec<EquipoFuente>,
    salud: Vec<SaludInterna>,
    /// Tamaño de las conversaciones por `slug` de espacio.
    conversaciones: HashMap<String, Conversaciones>,
    /// Presentación y funciones opcionales (sale de la configuración; no viaja en el relevo).
    interfaz: Interfaz,
}

/// Todo lo que el almacén guarda en memoria, para pasárselo al demonio nuevo en un relevo (`dakd relevar`).
/// Lleva los textos del flujo (pedidos, descripciones...), que por eso solo viajan por un `memfd` y nunca
/// tocan disco. Los umbrales no van: salen de la configuración.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AlmacenVolcado {
    sesiones: HashMap<String, SesionInterna>,
    espacios: Vec<EspacioFuente>,
    pedidos: Vec<PedidoFuente>,
    equipos: Vec<EquipoFuente>,
    salud: Vec<SaludInterna>,
    conversaciones: HashMap<String, Conversaciones>,
}

impl Almacen {
    /// Copia del contenido del almacén para el relevo.
    pub fn volcar(&self) -> AlmacenVolcado {
        AlmacenVolcado {
            sesiones: self.sesiones.clone(),
            espacios: self.espacios.clone(),
            pedidos: self.pedidos.clone(),
            equipos: self.equipos.clone(),
            salud: self.salud.clone(),
            conversaciones: self.conversaciones.clone(),
        }
    }

    /// Repone lo volcado por el demonio anterior. La salud solo se toma si trae una entrada por fuente.
    pub fn restaurar(&mut self, v: AlmacenVolcado) {
        self.sesiones = v.sesiones;
        self.espacios = v.espacios;
        self.pedidos = v.pedidos;
        self.equipos = v.equipos;
        if v.salud.len() == self.salud.len() {
            self.salud = v.salud;
        }
        self.conversaciones = v.conversaciones;
    }

    pub fn new(umbrales: Umbrales) -> Self {
        Almacen { umbrales, sesiones: HashMap::new(), espacios: vec![], pedidos: vec![], equipos: vec![], salud: FUENTES.iter().map(|_| SaludInterna::default()).collect(), conversaciones: HashMap::new(), interfaz: Interfaz::default() }
    }

    fn recibido(&mut self, f: Fuente) {
        if let Some(i) = indice(f) {
            self.salud[i].recibido = true;
        }
    }

    fn purgar(&mut self, ahora_ms: i64) {
        self.sesiones.retain(|_, s| !caducada(s, ahora_ms));
        for s in self.sesiones.values_mut() {
            vencer(&mut s.linea, ahora_ms);
            s.llamadas.retain(|l| ahora_ms - l.ts_ms <= CADUCA_LLAMADA_MS);
            s.lanzados.retain(|l| ahora_ms - l.ts_ms <= CADUCA_LLAMADA_MS);
        }
    }

    /// Deja sitio para una sesión nueva: si se llegó al tope, descarta la sin `claude agents` con la
    /// actividad más antigua. `false` si no hay ninguna descartable (todas están en `claude agents`).
    fn hacer_sitio(&mut self) -> bool {
        if self.sesiones.len() < MAX_SESIONES {
            return true;
        }
        let vieja = self
            .sesiones
            .iter()
            .filter(|(_, s)| !s.vista_en_agentes)
            .min_by(|a, b| a.1.ultimo_cambio.cmp(&b.1.ultimo_cambio).then_with(|| a.0.cmp(b.0)))
            .map(|(id, _)| id.clone());
        match vieja {
            Some(id) => self.sesiones.remove(&id).is_some(),
            None => false,
        }
    }

    pub fn aplicar(&mut self, c: Cambio, ahora_ms: i64) {
        let (fuente, id) = match &c {
            Cambio::Uso { session_id, .. } => (Fuente::StatusLine, session_id),
            Cambio::Tokens { session_id, .. } => (Fuente::Telemetria, session_id),
            Cambio::Actividad { session_id, .. }
            | Cambio::Skill { session_id, .. }
            | Cambio::Subagente { session_id, .. }
            | Cambio::Pedido { session_id, .. }
            | Cambio::Herramienta { session_id, .. }
            | Cambio::LlamadaAgente { session_id, .. }
            | Cambio::LlamadaTerminada { session_id, .. }
            | Cambio::Parada { session_id }
            | Cambio::Inicio { session_id }
            | Cambio::AgenteLanzado { session_id, .. }
            | Cambio::Fin { session_id } => (Fuente::Hooks, session_id),
        };
        let id = id.clone();
        self.recibido(fuente);
        self.purgar(ahora_ms);

        if let Cambio::Fin { .. } = c {
            self.sesiones.remove(&id);
            return;
        }
        if !self.sesiones.contains_key(&id) && !self.hacer_sitio() {
            return; // tope lleno de sesiones de `claude agents`: la nueva (solo por hooks) no entra
        }
        let s = self.sesiones.entry(id.clone()).or_default();
        s.ultimo_cambio = ahora_ms;
        match c {
            Cambio::Uso {
                cwd, modelo, contexto_pct, contexto_tokens, costo_usd, limite_5h, limite_7d, panel, ..
            } => {
                poner_cwd(s, cwd);
                s.modelo = modelo.or(s.modelo.take());
                s.contexto_pct = contexto_pct.or(s.contexto_pct);
                s.contexto_tokens = contexto_tokens.or(s.contexto_tokens);
                s.costo_usd = costo_usd.or(s.costo_usd);
                s.limite_5h = limite_5h.or(s.limite_5h.take());
                s.limite_7d = limite_7d.or(s.limite_7d.take());
                s.panel = panel.or(s.panel);
            }
            Cambio::Actividad { cwd, actividad, .. } => {
                poner_cwd(s, cwd);
                s.ultimo_hook = Some((actividad, ahora_ms));
                if actividad == Actividad::EsperandoRespuesta {
                    if !s.linea.iter().any(|e| e.tipo == TipoEvento::Espera && e.fin_ms.is_none()) {
                        poner_evento(&mut s.linea, evento(ahora_ms, TipoEvento::Espera, None, None));
                    }
                } else {
                    cerrar_esperas(&mut s.linea, ahora_ms);
                }
            }
            Cambio::Skill { nombre, .. } => {
                poner_evento(
                    &mut s.linea,
                    evento(ahora_ms, TipoEvento::Skill, Some(nombre.clone()), None),
                );
                if s.skills.len() < MAX_SKILLS && !s.skills.contains(&nombre) {
                    s.skills.push(nombre);
                }
            }
            // Stop: el turno terminó. Se cierra el pedido y lo de primer plano que quedara abierto (su
            // SubagentStop se perdió); lo de segundo plano sigue hasta su propio SubagentStop.
            Cambio::Parada { .. } => {
                cerrar_pedido(&mut s.linea, ahora_ms);
                cerrar_primer_plano(&mut s.linea, ahora_ms);
            }
            // SessionStart: reinicia todo (también la compactación a mitad de turno), pero no cierra el pedido.
            Cambio::Inicio { .. } => {
                cerrar_subagentes(&mut s.linea, ahora_ms, false);
                s.llamadas.clear();
                s.lanzados.clear();
            }
            Cambio::Subagente { inicio, agente_id, tipo, ts_ms, resultado, .. } => {
                if inicio {
                    let mut e = evento(ts_ms, TipoEvento::Subagente, tipo, agente_id);
                    asignar_tarea(s, &mut e);
                    poner_evento(&mut s.linea, e);
                } else if let Some(i) = cerrar_subagente(&mut s.linea, agente_id.as_deref(), tipo.as_deref(), ts_ms) {
                    s.linea[i].resultado = resultado;
                }
            }
            // El costo por agente no se suma al total de la sesión (ya está en `Uso`).
            Cambio::Tokens { agente, costo_usd, delta, .. } => {
                if let Some(a) = agente.filter(|a| !a.is_empty()) {
                    if s.costo_agentes.contains_key(&a) || s.costo_agentes.len() < MAX_AGENTES_COSTO {
                        let v = s.costo_agentes.entry(a).or_insert(0.0);
                        *v = if delta { *v + costo_usd } else { costo_usd };
                    }
                }
            }
            Cambio::Herramienta { agente_id, nombre, resumen, .. } => match agente_id {
                // La usa un subagente: va a sus últimas acciones (si su evento ya no está, se pierde).
                Some(id) => {
                    if let Some(e) = s.linea.iter_mut().rev().find(|e| e.tipo == TipoEvento::Subagente && e.agente_id.as_deref() == Some(id.as_str())) {
                        e.ultimo_ms = ahora_ms;
                        if e.acciones.len() >= MAX_ACCIONES {
                            e.acciones.remove(0);
                        }
                        e.acciones.push(AccionAgente { herramienta: nombre, texto: resumen });
                    }
                }
                // La usa el agente principal: se cuenta en el turno en curso (el último pedido).
                None => {
                    if let Some(e) = s.linea.iter_mut().rev().find(|e| e.tipo == TipoEvento::Pedido) {
                        if let Some(i) = e.herramientas.iter().position(|c| c.nombre == nombre) {
                            e.herramientas[i].n = e.herramientas[i].n.saturating_add(1);
                        } else if e.herramientas.len() < MAX_CONTEOS {
                            e.herramientas.push(ConteoHerramienta { nombre, n: 1 });
                        }
                    }
                }
            },
            Cambio::LlamadaAgente { tipo, descripcion, modelo, segundo_plano, tool_use_id, .. } => {
                if s.llamadas.len() >= MAX_LLAMADAS {
                    s.llamadas.remove(0);
                }
                s.llamadas.push(Llamada { tipo, descripcion, modelo, segundo_plano, tool_use_id, ts_ms: ahora_ms });
            }
            Cambio::LlamadaTerminada { tool_use_id, descripcion, .. } => quitar_llamada(&mut s.llamadas, tool_use_id.as_deref(), descripcion.as_deref()),
            Cambio::AgenteLanzado { agente_id, descripcion, modelo, segundo_plano, tool_use_id, .. } => {
                // Su llamada ya tiene dueño: no debe tocarle al siguiente subagente.
                quitar_llamada(&mut s.llamadas, tool_use_id.as_deref(), descripcion.as_deref());
                let arrancado = s.linea.iter_mut().rev().find(|e| e.tipo == TipoEvento::Subagente && e.agente_id.as_deref() == Some(agente_id.as_str()));
                match arrancado {
                    Some(e) => {
                        e.descripcion = descripcion.or(e.descripcion.take());
                        e.modelo = modelo.or(e.modelo.take());
                        e.segundo_plano |= segundo_plano;
                    }
                    None => {
                        if s.lanzados.len() >= MAX_LANZADOS {
                            s.lanzados.remove(0);
                        }
                        s.lanzados.push(Lanzado { id: agente_id, descripcion, modelo, segundo_plano, ts_ms: ahora_ms });
                    }
                }
            }
            Cambio::Pedido { ts_ms, texto, .. } => {
                cerrar_esperas(&mut s.linea, ts_ms);
                let reciente = s.linea.iter_mut().rev().find(|e| e.tipo == TipoEvento::Pedido);
                match reciente {
                    // Fusionado: si el primero no traía texto (la expansión de un `/skill`), se completa.
                    Some(e) if (ts_ms - e.ts_ms).abs() < FUSION_PEDIDO_MS => {
                        if e.texto.is_none() {
                            e.texto = texto;
                        }
                    }
                    _ => {
                        cerrar_pedido(&mut s.linea, ts_ms); // sin Stop (se interrumpió): el turno anterior acaba aquí
                        // Un pedido nuevo no cabe con un subagente de primer plano en marcha: es que se perdió su fin.
                        cerrar_primer_plano(&mut s.linea, ts_ms);
                        s.llamadas.retain(|l| l.segundo_plano);
                        let mut e = evento(ts_ms, TipoEvento::Pedido, None, None);
                        e.texto = texto;
                        e.costo_base = s.costo_usd;
                        poner_evento(&mut s.linea, e);
                    }
                }
            }
            Cambio::Fin { .. } => unreachable!(),
        }
        if let Some(s) = self.sesiones.get_mut(&id) {
            s.detalle_bytes = bytes_detalle_linea(&s.linea);
        }
        self.acotar_detalle(&id);
    }

    /// Bytes de detalle del flujo que guarda el almacén (todas las sesiones).
    pub fn bytes_detalle(&self) -> usize {
        self.sesiones.values().map(|s| s.detalle_bytes).sum()
    }

    /// Mantiene el detalle total bajo `TOPE_DETALLE_BYTES`: descarta el de las sesiones con la actividad
    /// más antigua (nunca la de `actual`, salvo que sea la única con detalle). La línea ligera se conserva.
    fn acotar_detalle(&mut self, actual: &str) {
        while self.bytes_detalle() > TOPE_DETALLE_BYTES {
            let vieja = self
                .sesiones
                .iter()
                .filter(|(id, s)| s.detalle_bytes > 0 && id.as_str() != actual)
                .min_by(|a, b| a.1.ultimo_cambio.cmp(&b.1.ultimo_cambio).then_with(|| a.0.cmp(b.0)))
                .map(|(id, _)| id.clone());
            let Some(id) = vieja else {
                // Solo queda la sesión en curso (acotada por su línea de 60 eventos): nada más que soltar.
                break;
            };
            if let Some(s) = self.sesiones.get_mut(&id) {
                s.linea.iter_mut().for_each(quitar_detalle);
                s.detalle_bytes = 0;
            }
        }
    }

    /// El detalle del flujo de la sesión `id` (trama `Flujo`); `None` si no existe o caducó.
    pub fn flujo(&self, id: &str, ahora_ms: i64) -> Option<FlujoSesion> {
        let s = self.sesiones.get(id)?;
        if caducada(s, ahora_ms) {
            return None;
        }
        Some(FlujoSesion { session_id: id.to_string(), linea: linea_con_costo(&linea_vigente(s, ahora_ms), &s.costo_agentes) })
    }

    pub fn fijar_espacios(&mut self, e: Vec<EspacioFuente>) {
        self.espacios = e;
        self.recibido(Fuente::Espacios);
    }

    /// Fija lo que la ventana debe saber de la configuración (etiqueta, origen de la lista, funciones opcionales).
    pub fn fijar_interfaz(&mut self, i: Interfaz) {
        self.interfaz = i;
    }

    /// Lo que la ventana debe saber de la configuración.
    pub fn interfaz(&self) -> &Interfaz {
        &self.interfaz
    }

    /// El origen de los proyectos que se está usando ahora.
    pub fn origen_proyectos(&self) -> OrigenProyectos {
        self.interfaz.origen
    }

    pub fn fijar_pedidos(&mut self, p: Vec<PedidoFuente>) {
        self.pedidos = p;
        self.recibido(Fuente::Pedidos);
    }

    /// Los equipos nativos leídos; `recibido` se activa aunque no haya ninguno (las carpetas existen).
    pub fn fijar_equipos(&mut self, e: Vec<EquipoFuente>) {
        self.equipos = e;
        self.recibido(Fuente::Equipos);
    }

    /// Las carpetas de equipos no existen (o dejaron de existir): sin equipos y la fuente vuelve a `SinDatos`.
    pub fn fijar_equipos_ausentes(&mut self) {
        self.equipos.clear();
        if let Some(i) = indice(Fuente::Equipos) {
            self.salud[i] = SaludInterna::default();
        }
    }

    /// Equipo de cada sesión. Primero por la sesión líder (su id o el nombre `session-<8 primeros>`);
    /// el equipo que no se pudo asociar así va a la sesión más reciente con su mismo `cwd`.
    fn equipos_por_sesion(&self, ahora_ms: i64) -> HashMap<String, EquipoNativo> {
        let vivas: Vec<(&String, &SesionInterna)> = self.sesiones.iter().filter(|(_, s)| !caducada(s, ahora_ms)).collect();
        let mut r: HashMap<String, EquipoNativo> = HashMap::new();
        let resumen = |e: &EquipoFuente| EquipoNativo {
            nombre: e.nombre.clone(),
            miembros: e.miembros.clone(),
            tareas_abiertas: e.abiertas,
            tareas_hechas: e.hechas,
            parcial: e.parcial,
        };
        for e in &self.equipos {
            let prefijo = e.nombre.strip_prefix("session-").filter(|p| p.len() == 8);
            let id = vivas
                .iter()
                .filter(|(id, _)| e.sesion_lider.as_deref() == Some(id.as_str()) || prefijo.is_some_and(|p| id.starts_with(p)))
                .map(|(id, _)| (*id).clone())
                .min();
            if let Some(id) = id {
                r.entry(id).or_insert_with(|| resumen(e));
            } else if let Some(cwd) = e.cwd.as_deref().filter(|c| !c.is_empty()) {
                let id = vivas
                    .iter()
                    .filter(|(id, s)| s.cwd == cwd && !r.contains_key(id.as_str()))
                    .max_by(|a, b| a.1.ultimo_cambio.cmp(&b.1.ultimo_cambio).then_with(|| b.0.cmp(a.0)))
                    .map(|(id, _)| (*id).clone());
                if let Some(id) = id {
                    r.insert(id, resumen(e));
                }
            }
        }
        r
    }

    /// Los espacios conocidos (para medir sus conversaciones fuera del candado).
    pub fn espacios_fuente(&self) -> Vec<EspacioFuente> {
        self.espacios.clone()
    }

    /// Medida de conversaciones por `slug`. `Some(c)` fija el valor; `None` (el proyecto no se pudo leer
    /// entera) conserva el último valor bueno; sin entrada (ya no hay carpeta) = sin dato.
    pub fn fijar_conversaciones(&mut self, c: HashMap<String, Option<Conversaciones>>) {
        let mut nuevo = HashMap::new();
        for (slug, v) in c {
            if let Some(v) = v.or_else(|| self.conversaciones.get(&slug).cloned()) {
                nuevo.insert(slug, v);
            }
        }
        self.conversaciones = nuevo;
    }

    pub fn fijar_vivas(&mut self, v: Vec<SesionViva>, ahora_ms: i64) {
        self.recibido(Fuente::Agentes);
        let ids: HashSet<&str> = v.iter().map(|x| x.session_id.as_str()).collect();
        // Estuvo en una lista anterior y ya no está: se cerró sin SessionEnd.
        self.sesiones.retain(|id, s| !s.vista_en_agentes || ids.contains(id.as_str()));
        self.purgar(ahora_ms);
        for x in v {
            if !self.sesiones.contains_key(&x.session_id) {
                self.hacer_sitio(); // las vivas entran siempre, aunque se pase del tope
            }
            let s = self.sesiones.entry(x.session_id).or_default();
            if !s.vista_en_agentes {
                s.ultimo_cambio = ahora_ms;
            }
            s.vista_en_agentes = true;
            s.ocupada = Some(x.ocupada);
            if !x.cwd.is_empty() {
                s.cwd = x.cwd;
            }
            if x.nombre.is_some() {
                s.nombre = x.nombre;
            }
        }
    }

    /// Memoria medida. `Some(m)` fija el valor; `None` la quita (sin pid o proceso desaparecido).
    /// La sesión que no viene en el mapa no se pudo medir esta vez: conserva su último valor
    /// bueno (con su sello de tiempo) hasta que desaparezca la sesión.
    pub fn fijar_memoria(&mut self, m: HashMap<String, Option<MemoriaSesion>>, ahora_ms: i64) {
        for (id, v) in m {
            if let Some(s) = self.sesiones.get_mut(&id) {
                s.memoria = v.map(|x| (x, ahora_ms));
            }
        }
    }

    pub fn registrar_fuente(&mut self, f: Fuente, r: Resultado) {
        let Some(i) = indice(f) else { return };
        let h = &mut self.salud[i];
        match r {
            Resultado::Ok => {
                h.errores = 0;
                h.registrado = Some(EstadoFuente::Ok);
                h.detalle = None;
            }
            // El comando no corrió o no terminó: no dice nada sobre el formato.
            Resultado::FalloComando(msg) => {
                h.registrado = Some(EstadoFuente::Error);
                h.detalle = Some(msg);
            }
            Resultado::FormatoCambiado(msg) => {
                h.errores = ERRORES_PARA_FORMATO;
                h.registrado = Some(EstadoFuente::FormatoCambio);
                h.detalle = Some(msg);
            }
            Resultado::FalloFormato(msg) => {
                h.errores += 1;
                h.registrado = Some(if h.errores >= ERRORES_PARA_FORMATO {
                    EstadoFuente::FormatoCambio
                } else {
                    EstadoFuente::Error
                });
                h.detalle = Some(msg);
            }
        }
    }

    pub fn estado(&self, ahora_ms: i64) -> Estado {
        let mut espacios: Vec<Espacio> = self
            .espacios
            .iter()
            .map(|e| Espacio {
                slug: e.slug.clone(),
                nombre: e.nombre.clone(),
                workspace: e.workspace.clone(),
                esperando: e.esperando,
                dias_espera_max: e.dias_espera_max,
                ultimo_cierre: e.ultimo_cierre.clone(),
                avisos: e.avisos.clone(),
                sesiones: vec![],
                conversaciones: self.conversaciones.get(&e.slug).cloned(),
                pedidos: self.pedidos_de(&e.slug),
                pedidos_total: self.pedidos.iter().filter(|p| p.destino == e.slug).count() as u32,
            })
            .collect();
        let mut sin_espacio = vec![];
        let mut equipos = self.equipos_por_sesion(ahora_ms);

        let mut ids: Vec<&String> = self.sesiones.keys().collect();
        ids.sort();
        for id in ids {
            let s = &self.sesiones[id];
            if caducada(s, ahora_ms) {
                continue;
            }
            let mut sesion = self.construir(id, s, ahora_ms);
            sesion.equipo = equipos.remove(id.as_str());
            match self.espacio_de(&s.cwd) {
                Some(i) => espacios[i].sesiones.push(sesion),
                None => sin_espacio.push(sesion),
            }
        }

        let fuentes = FUENTES
            .iter()
            .map(|&f| {
                let h = indice(f).map(|i| &self.salud[i]);
                let estado = match h {
                    Some(h) => h
                        .registrado
                        .unwrap_or(if h.recibido { EstadoFuente::Ok } else { EstadoFuente::SinDatos }),
                    None => EstadoFuente::SinDatos,
                };
                SaludFuente { fuente: f, estado, detalle: h.and_then(|h| h.detalle.clone()) }
            })
            .collect();

        Estado { version: VERSION_ESTADO, generado: ahora_ms, espacios, sin_espacio, fuentes, paneles: vec![], interfaz: self.interfaz.clone() }
    }

    /// Pedidos cuyo destino no es un proyecto conocido (vacío mientras no haya proyectos: aún no se sabe).
    pub fn pedidos_sin_destino(&self) -> Vec<(String, String)> {
        if self.espacios.is_empty() {
            return vec![];
        }
        self.pedidos
            .iter()
            .filter(|p| !self.espacios.iter().any(|e| e.slug == p.destino))
            .map(|p| (p.id.clone(), p.destino.clone()))
            .collect()
    }

    /// Pedidos abiertos al proyecto `slug`, los más recientes primero. Los que van a un proyecto
    /// desconocida no salen en ninguna parte.
    fn pedidos_de(&self, slug: &str) -> Vec<PedidoEntreProyectos> {
        let mut v: Vec<&PedidoFuente> = self.pedidos.iter().filter(|p| p.destino == slug).collect();
        // Estable: a igualdad de días se conserva el orden de la orden externa; sin dato va al final.
        v.sort_by_key(|p| p.dias.unwrap_or(u32::MAX));
        v.into_iter()
            .take(MAX_PEDIDOS_POR_PROYECTO)
            .map(|p| PedidoEntreProyectos {
                id: p.id.clone(),
                titulo: p.titulo.clone(),
                de: p.de.clone(),
                de_nombre: self.espacios.iter().find(|e| e.slug == p.de).map(|e| e.nombre.clone()),
                dias: p.dias,
                estado: p.estado.clone(),
            })
            .collect()
    }

    fn construir(&self, id: &str, s: &SesionInterna, ahora_ms: i64) -> Sesion {
        let actividad = match (s.ultimo_hook, s.ocupada) {
            (Some((_, t)), Some(false)) if ahora_ms - t > QUIETA_TRAS_MS => Actividad::Quieta,
            (Some((a, _)), _) => a,
            (None, Some(true)) => Actividad::Trabajando,
            (None, Some(false)) => Actividad::Quieta,
            (None, None) => Actividad::Desconocida,
        };
        let alerta_motivo = self.umbrales.motivo(s.contexto_pct, s.contexto_tokens);
        Sesion {
            session_id: id.to_string(),
            cwd: s.cwd.clone(),
            nombre: s.nombre.clone(),
            actividad,
            modelo: s.modelo.clone(),
            contexto_pct: s.contexto_pct,
            contexto_tokens: s.contexto_tokens,
            costo_usd: s.costo_usd,
            limite_5h: s.limite_5h.clone(),
            limite_7d: s.limite_7d.clone(),
            skills: s.skills.clone(),
            subagentes_activos: abiertos(&linea_vigente(s, ahora_ms)),
            alerta_cara: alerta_motivo.is_some(),
            alerta_motivo,
            ultima_actividad: s.ultimo_cambio,
            panel: s.panel,
            linea: linea_con_costo(&linea_vigente(s, ahora_ms), &s.costo_agentes).iter().map(ligera).collect(),
            memoria: s.memoria.as_ref().map(|(m, _)| m.clone()),
            equipo: None,
        }
    }

    /// Índice del espacio cuya ruta (workspace o repo) contiene a `cwd`; gana la más larga.
    fn espacio_de(&self, cwd: &str) -> Option<usize> {
        if cwd.is_empty() {
            return None;
        }
        let cwd = Path::new(cwd);
        let mut mejor: Option<(usize, usize)> = None;
        for (i, e) in self.espacios.iter().enumerate() {
            for ruta in e.workspace.iter().chain(e.repos.iter()) {
                let p = Path::new(ruta);
                // Vacía, `/` o relativa casaría con cualquier cwd: se ignora.
                if !p.is_absolute() || p.components().count() < 2 {
                    continue;
                }
                if cwd.starts_with(p) {
                    let n = p.components().count();
                    if mejor.map_or(true, |(_, m)| n > m) {
                        mejor = Some((i, n));
                    }
                }
            }
        }
        mejor.map(|(i, _)| i)
    }
}

/// El evento sin detalle del flujo: lo que lleva el `Estado` (nada de textos ni de herramientas).
fn ligera(e: &EventoLinea) -> EventoLinea {
    EventoLinea { ts_ms: e.ts_ms, tipo: e.tipo, etiqueta: e.etiqueta.clone(), fin_ms: e.fin_ms, costo_usd: e.costo_usd, agente_id: e.agente_id.clone(), ..Default::default() }
}

/// Quita del evento SOLO los textos del detalle (pedido, modelo, descripción, resultado, herramientas y
/// acciones: justo lo que cuenta `bytes_detalle_evento`). El estado del evento (`segundo_plano`,
/// `sin_cierre`, `ultimo_ms`, `costo_base`, cierre, costo...) se conserva: decide qué se cierra y cuándo.
fn quitar_detalle(e: &mut EventoLinea) {
    e.texto = None;
    e.modelo = None;
    e.descripcion = None;
    e.resultado = None;
    e.herramientas.clear();
    e.acciones.clear();
}

/// Bytes de texto que ocupa el detalle de un evento.
fn bytes_detalle_evento(e: &EventoLinea) -> usize {
    let o = |t: &Option<String>| t.as_ref().map_or(0, |t| t.len());
    o(&e.texto)
        + o(&e.modelo)
        + o(&e.descripcion)
        + o(&e.resultado)
        + e.herramientas.iter().map(|c| c.nombre.len() + 16).sum::<usize>()
        + e.acciones.iter().map(|a| a.herramienta.len() + o(&a.texto) + 48).sum::<usize>()
}

fn bytes_detalle_linea(l: &[EventoLinea]) -> usize {
    l.iter().map(bytes_detalle_evento).sum()
}

fn indice(f: Fuente) -> Option<usize> {
    FUENTES.iter().position(|&x| x == f)
}

fn caducada(s: &SesionInterna, ahora_ms: i64) -> bool {
    !s.vista_en_agentes && ahora_ms - s.ultimo_cambio >= CADUCA_SOLO_HOOKS_MS
}

fn poner_cwd(s: &mut SesionInterna, cwd: Option<String>) {
    if let Some(c) = cwd.filter(|c| !c.is_empty()) {
        s.cwd = c;
    }
}

fn evento(ts_ms: i64, tipo: TipoEvento, etiqueta: Option<String>, agente_id: Option<String>) -> EventoLinea {
    EventoLinea { ts_ms, tipo, etiqueta, agente_id, ..Default::default() }
}

/// Añade un evento y, si se pasa del tope, descarta los más antiguos salvo el último `Pedido`.
fn poner_evento(linea: &mut Vec<EventoLinea>, e: EventoLinea) {
    linea.push(e);
    while linea.len() > MAX_LINEA {
        let protegido = linea.iter().rposition(|e| e.tipo == TipoEvento::Pedido);
        let i = if protegido == Some(0) { 1 } else { 0 };
        linea.remove(i);
    }
}

/// Cierra el último pedido si sigue abierto.
fn cerrar_pedido(linea: &mut [EventoLinea], ts_ms: i64) {
    if let Some(e) = linea.iter_mut().rev().find(|e| e.tipo == TipoEvento::Pedido) {
        e.fin_ms.get_or_insert(ts_ms);
    }
}

/// Pone tarea y modelo a un subagente que arranca: primero lo que informó su lanzamiento (por id); si no,
/// la llamada más antigua (FIFO) de su tipo, o sin tipo, que esperaba.
fn asignar_tarea(s: &mut SesionInterna, e: &mut EventoLinea) {
    if let Some(i) = e.agente_id.as_ref().and_then(|id| s.lanzados.iter().position(|l| &l.id == id)) {
        let l = s.lanzados.remove(i);
        (e.descripcion, e.modelo, e.segundo_plano) = (l.descripcion, l.modelo, l.segundo_plano);
        return;
    }
    let i = s.llamadas.iter().position(|l| l.tipo.is_some() && l.tipo == e.etiqueta).or_else(|| s.llamadas.iter().position(|l| l.tipo.is_none()));
    if let Some(i) = i {
        let l = s.llamadas.remove(i);
        (e.descripcion, e.modelo, e.segundo_plano) = (l.descripcion, l.modelo, l.segundo_plano);
    }
}

/// Quita la llamada con ese `tool_use_id` (o, sin él, la más antigua con esa descripción).
fn quitar_llamada(llamadas: &mut Vec<Llamada>, tool_use_id: Option<&str>, descripcion: Option<&str>) {
    let i = match tool_use_id {
        Some(t) => llamadas.iter().position(|l| l.tool_use_id.as_deref() == Some(t)),
        None => descripcion.and_then(|d| llamadas.iter().position(|l| l.descripcion.as_deref() == Some(d))),
    };
    if let Some(i) = i {
        llamadas.remove(i);
    }
}

/// Subagentes que siguen abiertos.
fn abiertos(linea: &[EventoLinea]) -> u32 {
    linea.iter().filter(|e| e.tipo == TipoEvento::Subagente && e.fin_ms.is_none()).count() as u32
}

/// Cierra (sin su SubagentStop) los subagentes abiertos; con `solo_primer_plano`, no los de segundo plano.
fn cerrar_subagentes(linea: &mut [EventoLinea], ts_ms: i64, solo_primer_plano: bool) {
    for e in linea.iter_mut().filter(|e| e.tipo == TipoEvento::Subagente && e.fin_ms.is_none() && !(solo_primer_plano && e.segundo_plano)) {
        e.fin_ms = Some(ts_ms);
        e.sin_cierre = true;
    }
}

fn cerrar_primer_plano(linea: &mut [EventoLinea], ts_ms: i64) {
    cerrar_subagentes(linea, ts_ms, true);
}

/// Da por cerrado (sin cierre) al subagente en segundo plano con más de 30 minutos sin ninguna noticia suya.
fn vencer(linea: &mut [EventoLinea], ahora_ms: i64) {
    for e in linea.iter_mut().filter(|e| e.tipo == TipoEvento::Subagente && e.fin_ms.is_none() && e.segundo_plano) {
        let ultimo = e.ts_ms.max(e.ultimo_ms);
        if ahora_ms - ultimo > CADUCA_SEGUNDO_PLANO_MS {
            e.fin_ms = Some(ultimo);
            e.sin_cierre = true;
        }
    }
}

/// La línea de la sesión con lo que ya venció a `ahora_ms` (sin tocar el almacén).
fn linea_vigente(s: &SesionInterna, ahora_ms: i64) -> Vec<EventoLinea> {
    let mut l = s.linea.clone();
    vencer(&mut l, ahora_ms);
    l
}

fn cerrar_esperas(linea: &mut [EventoLinea], ts_ms: i64) {
    for e in linea.iter_mut().filter(|e| e.tipo == TipoEvento::Espera && e.fin_ms.is_none()) {
        e.fin_ms = Some(ts_ms);
    }
}

/// Cierra el subagente con ese `agente_id`; sin coincidencia por id (o sin id), el más antiguo
/// abierto sin id del mismo tipo (o de cualquier tipo si el fin tampoco lo trae).
fn cerrar_subagente(linea: &mut [EventoLinea], id: Option<&str>, tipo: Option<&str>, ts_ms: i64) -> Option<usize> {
    let abierto = |e: &EventoLinea| e.tipo == TipoEvento::Subagente && e.fin_ms.is_none();
    let por_id = id.and_then(|id| {
        linea.iter().position(|e| abierto(e) && e.agente_id.as_deref() == Some(id))
    });
    let i = por_id.or_else(|| {
        linea.iter().position(|e| {
            abierto(e)
                && (id.is_none() || e.agente_id.is_none())
                && (tipo.is_none() || e.etiqueta.as_deref() == tipo)
        })
    });
    if let Some(i) = i {
        linea[i].fin_ms = Some(ts_ms);
    }
    i
}

/// Copia de la línea con el costo de cada subagente. La telemetría trae `agent.name`, que coincide
/// con el `agent_type` del hook (no con `agent_id`, que no viaja en OTLP); por eso se empareja por
/// tipo y, si por casualidad hay costo bajo el `agent_id`, ese gana. Si varios subagentes
/// comparten tipo, el costo del tipo se reparte a partes iguales: la suma no se duplica.
fn linea_con_costo(linea: &[EventoLinea], costos: &HashMap<String, f64>) -> Vec<EventoLinea> {
    let mut v = linea.to_vec();
    for i in 0..v.len() {
        if v[i].tipo != TipoEvento::Subagente {
            continue;
        }
        if let Some(c) = v[i].agente_id.as_ref().and_then(|id| costos.get(id)) {
            v[i].costo_usd = Some(*c);
        } else if let Some(t) = &v[i].etiqueta {
            if let Some(c) = costos.get(t) {
                let n = linea
                    .iter()
                    .filter(|e| {
                        e.tipo == TipoEvento::Subagente
                            && e.etiqueta.as_ref() == Some(t)
                            && !e.agente_id.as_ref().is_some_and(|id| costos.contains_key(id))
                    })
                    .count();
                v[i].costo_usd = Some(*c / n.max(1) as f64);
            }
        }
    }
    v
}

//! Vista modelo pura: `Estado` de `dakd` -> filas, franja y textos listos para pintar. Textos,
//! formatos y umbrales son los del diseño de la interfaz.

use dak_proto::{Actividad, Conversaciones, EstadoFuente, Estado, Fuente, Limite, NivelAviso, PedidoEntreProyectos, Sesion, TipoAgente};
use std::collections::HashMap;
use std::sync::atomic::{AtomicI32, Ordering};

/// Desfase horario local respecto a UTC en minutos; lo fija la ventana al arrancar.
static TZ_MIN: AtomicI32 = AtomicI32::new(0);

pub fn fijar_tz(minutos: i32) {
    TZ_MIN.store(minutos, Ordering::Relaxed);
}

fn tz() -> i32 {
    TZ_MIN.load(Ordering::Relaxed)
}

/// La zona horaria que fijó la ventana al arrancar (minutos respecto a UTC).
pub fn tz_actual() -> i32 {
    tz()
}

/// Estado de un proyecto o de una sesión (el indicador de 10 px).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EstadoProyecto {
    Necesita,
    Trabajando,
    Quieta,
    /// Sin sesión viva, pero otro proyecto le ha hecho un pedido.
    TePiden,
    Cerrada,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AvisoVista {
    pub texto: String,
    pub urgente: bool,
    /// Nivel atención o urgente (los informativos no suben un proyecto cerrado).
    pub atencion: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FilaProyecto {
    pub slug: String,
    pub nombre: String,
    pub estado: EstadoProyecto,
    /// `te necesita`, `trabajando`, `quieta`, `te piden` o `cerrada`.
    pub etiqueta: &'static str,
    pub espera: u32,
    /// `2 te esperan · la más vieja hace 6 d` (o `1 te espera · hace 6 d`), con su indicador de «viejo»
    /// (más de 7 días, en ámbar); `None` si nada espera.
    pub espera_texto: Option<(String, bool)>,
    /// Última actividad de sus sesiones (epoch ms; 0 sin sesión): ordena las activas.
    pub actividad: i64,
    /// `cierre ayer` / `cierre 19 nov`, solo en las cerradas sin nada esperando.
    pub cierre: Option<String>,
    pub avisos: Vec<AvisoVista>,
    /// Paneles de la ventana con una sesión de este proyecto.
    pub paneles: Vec<u32>,
    /// `conversaciones 612 MB`, en ámbar: solo si pasan de 500 MB.
    pub conversaciones: Option<String>,
    /// Hasta 3 líneas `↳ Granito pide: <título> · 2 d`, las más recientes primero.
    pub pedidos: Vec<String>,
    /// Agente de la sesión más urgente del proyecto (`None` sin sesión viva): decide su icono.
    pub agente: Option<TipoAgente>,
    /// Modelo de esa sesión, tal como lo informa Claude (ver `etiqueta_modelo`).
    pub modelo: Option<String>,
    /// Sesiones del proyecto, de la más urgente a la menos (para saber si alguna terminó hace poco).
    pub session_ids: Vec<String>,
    /// Pedidos que no caben en `pedidos` («+N»).
    pub mas_pedidos: u32,
    /// Proyectos que piden (sin repetir, la del pedido más reciente primero), para la confirmación
    /// de «Levantar».
    pub de_todos: Vec<String>,
    /// «Levantar» (sin sesión viva), «Ir» (con pestaña de Dak) o «Abrir aquí» (sesión fuera de Dak);
    /// solo si hay pedidos.
    pub boton: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Barra {
    pub pct: f32,
    /// Por encima del 80 %: ámbar.
    pub alto: bool,
    pub texto: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub barra: Barra,
    pub reinicio: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Chip {
    pub texto: String,
    pub subagente: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Franja {
    pub contexto: Option<Barra>,
    pub gasto: Option<String>,
    pub plan_5h: Option<Plan>,
    pub plan_7d: Option<Plan>,
    pub chips: Vec<Chip>,
    /// Texto de la alerta de conversación larga, con su razón.
    pub alerta: Option<String>,
    /// `mem 412 MB`: memoria del árbol de procesos de la sesión.
    pub memoria: Option<String>,
    /// Etiqueta del modelo («Opus», «Sonnet»...), al principio de la franja junto al icono.
    pub modelo: Option<EtiquetaModelo>,
}

/// Lo que enseña la barra vacía cuando falta `dak instalar`.
pub const AVISO_FALTA_INSTALAR: &str = "Dak a\u{fa}n no recibe datos de Claude Code: ejecuta `dak instalar`";

/// Lo derivado del último `Estado`, calculado solo cuando cambia (llega hasta una vez por segundo).
#[derive(Default)]
pub struct Modelo {
    estado: Option<Estado>,
    pub filas: Vec<FilaProyecto>,
    /// Qué filas van arriba (activas y cerradas con aviso, en su orden) y cuáles en «Cerradas».
    pub grupos: Agrupacion,
    /// Sesiones vivas que no son de ningún proyecto.
    pub otras: Vec<OtraSesion>,
    /// Sesiones que pasaron de trabajando a quietas en el último `Estado` recibido (para el verde de
    /// «terminó hace poco»). Solo vale justo después de un `recibir` que devolvió `true`.
    pub recien_terminadas: Vec<String>,
    info_paneles: HashMap<u32, InfoPanel>,
    pub pie: (String, String),
    franjas: HashMap<u32, Franja>,
    estados: HashMap<u32, EstadoProyecto>,
}

/// Qué corre en un panel que es un agente (para el icono de su pestaña y de su franja).
#[derive(Debug, Clone, PartialEq)]
pub struct InfoPanel {
    pub agente: TipoAgente,
    pub modelo: Option<String>,
    pub session_id: Option<String>,
}

/// Familia de modelo para la etiqueta pequeña junto al nombre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TipoModelo {
    Opus,
    Sonnet,
    Haiku,
    /// Fable y lo que no sea de las tres anteriores pero tenga nombre propio.
    Otro,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EtiquetaModelo {
    pub texto: &'static str,
    pub tipo: TipoModelo,
}

/// «Opus», «Sonnet», «Haiku» o «Fable» a partir de `Sesion.modelo` (un id como `claude-opus-4-5` o un
/// nombre como `Opus 4.5`). Un modelo desconocido no lleva etiqueta.
pub fn etiqueta_modelo(modelo: Option<&str>) -> Option<EtiquetaModelo> {
    let m = modelo?.to_ascii_lowercase();
    [("opus", "Opus", TipoModelo::Opus), ("sonnet", "Sonnet", TipoModelo::Sonnet), ("haiku", "Haiku", TipoModelo::Haiku), ("fable", "Fable", TipoModelo::Otro)]
        .into_iter()
        .find(|(clave, ..)| m.contains(clave))
        .map(|(_, texto, tipo)| EtiquetaModelo { texto, tipo })
}

/// Agente de una sesión: el del panel donde corre si se detectó uno; si no, Claude (las sesiones que
/// informan por la status line o los hooks lo son aunque el proceso no se detecte).
fn agente_de(estado: &Estado, s: &Sesion) -> TipoAgente {
    s.panel
        .and_then(|p| estado.paneles.iter().find(|x| x.panel == p))
        .map(|x| x.agente)
        .filter(|a| *a != TipoAgente::Consola)
        .unwrap_or(TipoAgente::Claude)
}

impl Modelo {
    /// Toma la carga de una trama `Estado`. `true` si cambió algo (sin contar `generado`).
    pub fn recibir(&mut self, json: &[u8]) -> bool {
        let Ok(nuevo) = serde_json::from_slice::<Estado>(json) else { return false };
        if let Some(ant) = &self.estado {
            let igual = Estado { generado: 0, ..ant.clone() } == Estado { generado: 0, ..nuevo.clone() };
            if igual {
                return false;
            }
        }
        self.recien_terminadas = match &self.estado {
            Some(ant) => terminadas(ant, &nuevo),
            None => Vec::new(),
        };
        self.info_paneles = info_paneles(&nuevo);
        self.filas = filas(&nuevo);
        self.grupos = agrupar(&self.filas);
        self.otras = otras_sesiones(&nuevo);
        self.pie = pie_lateral(&nuevo);
        self.franjas.clear();
        self.estados.clear();
        for s in nuevo.espacios.iter().flat_map(|e| e.sesiones.iter()).chain(nuevo.sin_espacio.iter()) {
            if let Some(p) = s.panel {
                if let Some(mejor) = sesion_de_panel(&nuevo, p) {
                    self.franjas.entry(p).or_insert_with(|| franja(mejor));
                    self.estados.entry(p).or_insert_with(|| estado_sesion(mejor));
                }
            }
        }
        self.estado = Some(nuevo);
        true
    }

    /// ¿Falta el archivo de ajustes de Dak (`dak instalar`)? Sin él las sesiones no le cuentan nada.
    pub fn falta_instalar(&self) -> bool {
        self.estado.as_ref().is_some_and(|e| !e.interfaz.ajustes_instalados)
    }

    /// Lo que la configuración dice de la presentación (etiqueta del grupo, origen de la lista, funciones opcionales).
    pub fn interfaz(&self) -> dak_proto::Interfaz {
        self.estado.as_ref().map(|e| e.interfaz.clone()).unwrap_or_default()
    }

    /// ¿Hay que enseñar la ayuda de «aún no hay proyectos»? Solo con la lista de proyectos vacía, sin ninguna fuente
    /// que la llene y sin una búsqueda en marcha.
    pub fn ayuda_vacia(&self, filtrando: bool) -> bool {
        !filtrando && self.estado.as_ref().is_some_and(|e| e.interfaz.origen == dak_proto::OrigenProyectos::Ninguno) && self.filas.is_empty()
    }

    /// Agente que corre en el panel `id`; `None` si es una consola.
    pub fn info_panel(&self, id: u32) -> Option<&InfoPanel> {
        self.info_paneles.get(&id)
    }

    /// ¿Hay algo trabajando a la vista (y por tanto animado)? Cuenta lo que muestra la barra lateral
    /// (proyectos vivos y «otras sesiones», solo si está visible) y las pestañas (`paneles_en_pestanas`:
    /// ids de los paneles de la ventana). Sin nada, la ventana no necesita temporizador.
    pub fn hay_trabajando_visible(&self, lateral: bool, paneles_en_pestanas: &[u32]) -> bool {
        paneles_en_pestanas.iter().any(|&p| self.estados.get(&p) == Some(&EstadoProyecto::Trabajando))
            || (lateral
                && (self.grupos.arriba.iter().any(|&i| self.filas[i].estado == EstadoProyecto::Trabajando)
                    || self.otras.iter().any(|o| o.estado == EstadoProyecto::Trabajando)))
    }

    pub fn estado(&self) -> Option<&Estado> {
        self.estado.as_ref()
    }

    /// Franja del panel `id`; `None` si ninguna sesión informa desde él.
    pub fn franja(&self, id: u32) -> Option<&Franja> {
        self.franjas.get(&id)
    }

    /// Indicador de la sesión del panel `id` (el de las pestañas).
    pub fn estado_panel(&self, id: u32) -> Option<EstadoProyecto> {
        self.estados.get(&id).copied()
    }
}

impl EstadoProyecto {
    fn urgencia(self) -> u8 {
        match self {
            EstadoProyecto::Necesita => 0,
            EstadoProyecto::Trabajando => 1,
            EstadoProyecto::Quieta => 2,
            EstadoProyecto::TePiden => 3,
            EstadoProyecto::Cerrada => 4,
        }
    }
}

/// Sesiones que estaban trabajando en `ant` y ahora están quietas (terminaron).
fn terminadas(ant: &Estado, nuevo: &Estado) -> Vec<String> {
    let todas = |e: &'_ Estado| e.espacios.iter().flat_map(|x| x.sesiones.iter()).chain(e.sin_espacio.iter()).map(|s| (s.session_id.clone(), s.actividad)).collect::<HashMap<_, _>>();
    let antes = todas(ant);
    let mut v: Vec<String> = todas(nuevo)
        .into_iter()
        .filter(|(id, a)| *a == Actividad::Quieta && antes.get(id) == Some(&Actividad::Trabajando))
        .map(|(id, _)| id)
        .collect();
    v.sort();
    v
}

/// Agente, modelo y sesión de cada panel que corre algo distinto de una consola.
fn info_paneles(estado: &Estado) -> HashMap<u32, InfoPanel> {
    let mut m: HashMap<u32, InfoPanel> = estado
        .paneles
        .iter()
        .filter(|x| x.agente != TipoAgente::Consola)
        .map(|x| (x.panel, InfoPanel { agente: x.agente, modelo: None, session_id: None }))
        .collect();
    for s in estado.espacios.iter().flat_map(|e| e.sesiones.iter()).chain(estado.sin_espacio.iter()) {
        let Some(p) = s.panel else { continue };
        if sesion_de_panel(estado, p).is_some_and(|mejor| mejor.session_id == s.session_id) {
            m.insert(p, InfoPanel { agente: agente_de(estado, s), modelo: s.modelo.clone(), session_id: Some(s.session_id.clone()) });
        }
    }
    m
}

/// El estado más urgente de varios (indicador de una pestaña con varios paneles).
pub fn mas_urgente(estados: impl IntoIterator<Item = EstadoProyecto>) -> Option<EstadoProyecto> {
    estados.into_iter().min_by_key(|e| e.urgencia())
}

/// Franja de sesión de un panel. Todo panel con sesión reserva su altura, tenga o no el foco,
/// para que cambiar el foco no redimensione ningún PTY: el enfocado la muestra completa y los
/// demás atenuada (con la opacidad del panel sin foco). Sin sesión no se reserva nada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FranjaPanel {
    Ninguna,
    Completa,
    Atenuada,
}

impl FranjaPanel {
    pub fn alto(self) -> f32 {
        match self {
            FranjaPanel::Ninguna => 0.0,
            _ => crate::tema::FRANJA_ALTO,
        }
    }
}

pub fn franja_de_panel(tiene_sesion: bool, con_foco: bool) -> FranjaPanel {
    match (tiene_sesion, con_foco) {
        (false, _) => FranjaPanel::Ninguna,
        (true, true) => FranjaPanel::Completa,
        (true, false) => FranjaPanel::Atenuada,
    }
}

/// Desde aquí las conversaciones de un proyecto se mencionan (en ámbar): por debajo no son ruido útil.
const MB_CONVERSACIONES_GRANDES: f32 = 500.0;

/// Un día más que esto sin atender, y lo que te espera se pinta en ámbar.
const DIAS_ESPERA_VIEJA: u32 = 7;

/// `conversaciones 612 MB` (de 1 GB en adelante, `1,6 GB`); `None` si no pasan de 500 MB.
fn texto_conversaciones(c: &Conversaciones) -> Option<String> {
    if c.mb <= MB_CONVERSACIONES_GRANDES {
        return None;
    }
    let tam = if c.mb >= 1024.0 { format!("{:.1} GB", c.mb / 1024.0).replace('.', ",") } else { format!("{:.0} MB", c.mb) };
    Some(format!("conversaciones {tam}"))
}

/// «2 te esperan · la más vieja hace 6 d», «1 te espera · hace 6 d»; ámbar si pasa de 7 días.
fn texto_espera(n: u32, dias: Option<u32>) -> Option<(String, bool)> {
    if n == 0 {
        return None;
    }
    let uno = n == 1;
    let base = if uno { "1 te espera".to_string() } else { format!("{n} te esperan") };
    let cola = match (dias, uno) {
        (None, _) => String::new(),
        (Some(0), true) => " \u{b7} de hoy".to_string(),
        (Some(0), false) => " \u{b7} la m\u{e1}s vieja es de hoy".to_string(),
        (Some(d), true) => format!(" \u{b7} hace {d} d"),
        (Some(d), false) => format!(" \u{b7} la m\u{e1}s vieja hace {d} d"),
    };
    Some((format!("{base}{cola}"), dias.is_some_and(|d| d > DIAS_ESPERA_VIEJA)))
}

const MAX_PEDIDOS: usize = 3;

fn nombre_de(p: &PedidoEntreProyectos) -> String {
    let n = p.de_nombre.as_deref().filter(|n| !n.is_empty()).unwrap_or(&p.de);
    crate::saneado::sanear(n, None)
}

fn linea_pedido(p: &PedidoEntreProyectos) -> String {
    let titulo = crate::saneado::sanear(&p.titulo, Some(' '));
    let sufijo = p.dias.map(|d| format!(" \u{b7} {d} d")).unwrap_or_default();
    let titulo = if titulo.trim().is_empty() { "(sin t\u{ed}tulo)" } else { titulo.trim() };
    format!("\u{21b3} {} pide: {titulo}{sufijo}", nombre_de(p))
}

pub fn filas(estado: &Estado) -> Vec<FilaProyecto> {
    filas_tz(estado, tz())
}

pub fn filas_tz(estado: &Estado, tz_min: i32) -> Vec<FilaProyecto> {
    let hoy = dias_locales(estado.generado / 1000, tz_min);
    estado
        .espacios
        .iter()
        .map(|e| {
            let necesita = e.sesiones.iter().any(|s| s.actividad == Actividad::EsperandoRespuesta);
            let est = if necesita {
                EstadoProyecto::Necesita
            } else if e.sesiones.iter().any(|s| s.actividad == Actividad::Trabajando) {
                EstadoProyecto::Trabajando
            } else if !e.sesiones.is_empty() {
                EstadoProyecto::Quieta
            } else if !e.pedidos.is_empty() {
                EstadoProyecto::TePiden
            } else {
                EstadoProyecto::Cerrada
            };
            let etiqueta = match est {
                EstadoProyecto::Necesita => "te necesita",
                EstadoProyecto::Trabajando => "trabajando",
                EstadoProyecto::Quieta => "quieta",
                EstadoProyecto::TePiden => "te piden",
                EstadoProyecto::Cerrada => "cerrada",
            };
            let mut ped: Vec<&PedidoEntreProyectos> = e.pedidos.iter().collect();
            // Más recientes primero (menos días); sin dato cuenta como el más antiguo (igual que dakd).
            ped.sort_by_key(|p| p.dias.unwrap_or(u32::MAX));
            let pedidos: Vec<String> = ped.iter().take(MAX_PEDIDOS).map(|p| linea_pedido(p)).collect();
            let mut de_todos: Vec<String> = Vec::new();
            for p in &ped {
                let n = nombre_de(p);
                if !de_todos.contains(&n) {
                    de_todos.push(n);
                }
            }
            // «Ir» solo con una pestaña de Dak para el proyecto; con la sesión viva fuera de Dak, «Abrir
            // aquí» (con confirmación); sin sesión, «Levantar».
            let boton = (!e.pedidos.is_empty()).then(|| {
                if e.sesiones.is_empty() {
                    "Levantar"
                } else if e.sesiones.iter().any(|s| s.panel.is_some()) {
                    "Ir"
                } else {
                    "Abrir aqu\u{ed}"
                }
            });
            let espera_texto = texto_espera(e.esperando, e.dias_espera_max);
            let cierre = e.ultimo_cierre.as_deref().filter(|_| est == EstadoProyecto::Cerrada && espera_texto.is_none()).map(|c| match fecha_iso(c) {
                Some(d) if d == hoy => "cierre hoy".to_string(),
                Some(d) if d == hoy - 1 => "cierre ayer".to_string(),
                Some(d) => format!("cierre {}", dia_mes(d)),
                None => format!("cierre {c}"),
            });
            let avisos = e
                .avisos
                .iter()
                .map(|a| {
                    let texto = match a.fecha.as_deref().filter(|f| !f.is_empty()) {
                        Some(f) => format!("{} · {}", a.texto, fecha_iso(f).map(dia_mes).unwrap_or_else(|| f.to_string())),
                        None => a.texto.clone(),
                    };
                    AvisoVista { texto, urgente: a.nivel == NivelAviso::Urgente, atencion: a.nivel != NivelAviso::Info }
                })
                .collect();
            let mut por_urgencia: Vec<&Sesion> = e.sesiones.iter().collect();
            por_urgencia.sort_by_key(|s| (estado_sesion(s).urgencia(), std::cmp::Reverse(s.ultima_actividad)));
            FilaProyecto {
                agente: por_urgencia.first().map(|s| agente_de(estado, s)),
                modelo: por_urgencia.first().and_then(|s| s.modelo.clone()),
                session_ids: por_urgencia.iter().map(|s| s.session_id.clone()).collect(),
                slug: e.slug.clone(),
                nombre: e.nombre.clone(),
                estado: est,
                etiqueta,
                espera: e.esperando,
                espera_texto,
                actividad: e.sesiones.iter().map(|s| s.ultima_actividad).max().unwrap_or(0),
                cierre,
                avisos,
                paneles: e.sesiones.iter().filter_map(|s| s.panel).collect(),
                conversaciones: e.conversaciones.as_ref().and_then(texto_conversaciones),
                mas_pedidos: (e.pedidos_total as usize).max(ped.len()).saturating_sub(MAX_PEDIDOS) as u32,
                pedidos,
                de_todos,
                boton,
            }
        })
        .collect()
}

/// Cómo se reparten las filas en la barra lateral.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Agrupacion {
    /// Índices (en `filas`) de lo que va arriba, en este orden: los proyectos con sesión viva (te esperan,
    /// trabajando, quietas; en cada grupo la de actividad más reciente) y luego las cerradas que piden
    /// atención (aviso de nivel atención o urgente, o pedidos de otro proyecto; las urgentes antes).
    pub arriba: Vec<usize>,
    /// Índices de las cerradas sin nada urgente: el grupo plegable «Cerradas (N)».
    pub cerradas: Vec<usize>,
}

pub fn agrupar(filas: &[FilaProyecto]) -> Agrupacion {
    let viva = |f: &FilaProyecto| matches!(f.estado, EstadoProyecto::Necesita | EstadoProyecto::Trabajando | EstadoProyecto::Quieta);
    let pide_atencion = |f: &FilaProyecto| f.estado == EstadoProyecto::TePiden || f.avisos.iter().any(|a| a.atencion);
    let mut activas: Vec<usize> = (0..filas.len()).filter(|&i| viva(&filas[i])).collect();
    activas.sort_by_key(|&i| (filas[i].estado.urgencia(), std::cmp::Reverse(filas[i].actividad)));
    let mut con_aviso: Vec<usize> = (0..filas.len()).filter(|&i| !viva(&filas[i]) && pide_atencion(&filas[i])).collect();
    con_aviso.sort_by_key(|&i| u8::from(!filas[i].avisos.iter().any(|a| a.urgente)));
    let cerradas = (0..filas.len()).filter(|&i| !viva(&filas[i]) && !pide_atencion(&filas[i])).collect();
    activas.extend(con_aviso);
    Agrupacion { arriba: activas, cerradas }
}

/// Minúsculas y sin acentos (los del español), para comparar nombres al buscar.
pub fn plegar(s: &str) -> String {
    s.chars()
        .flat_map(|c| c.to_lowercase())
        .map(|c| match c {
            '\u{e1}' | '\u{e0}' | '\u{e4}' | '\u{e2}' => 'a',
            '\u{e9}' | '\u{e8}' | '\u{eb}' | '\u{ea}' => 'e',
            '\u{ed}' | '\u{ec}' | '\u{ef}' | '\u{ee}' => 'i',
            '\u{f3}' | '\u{f2}' | '\u{f6}' | '\u{f4}' => 'o',
            '\u{fa}' | '\u{f9}' | '\u{fc}' | '\u{fb}' => 'u',
            '\u{f1}' => 'n',
            c => c,
        })
        .collect()
}

/// Lo que enseña la barra lateral, ya filtrado por la búsqueda y con las fijadas arriba.
/// Todo son índices: `activas`, `atencion` y `cerradas` en `Modelo::filas`; `otras` en `Modelo::otras`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Secciones {
    /// Proyectos con sesión viva («Activas N»).
    pub activas: Vec<usize>,
    /// Cerradas con aviso de atención o pedidos: se ven aunque «Cerradas» esté plegado.
    pub atencion: Vec<usize>,
    /// Cerradas sin nada que decir: dentro del pliegue.
    pub cerradas: Vec<usize>,
    /// «Otras sesiones».
    pub otras: Vec<usize>,
}

impl Secciones {
    /// Número del encabezado «Cerradas (N)»: todas, también las que están fuera del pliegue.
    pub fn total_cerradas(&self) -> usize {
        self.atencion.len() + self.cerradas.len()
    }
}

/// Reparte las filas en secciones. `fijadas`: slugs que van primero dentro de su grupo (el resto
/// conserva su orden); `consulta`: texto de la búsqueda (vacío o solo espacios = sin filtro).
pub fn secciones(filas: &[FilaProyecto], otras: &[OtraSesion], g: &Agrupacion, fijadas: &[String], consulta: &str) -> Secciones {
    let q = plegar(consulta.trim());
    let coincide = |nombre: &str| q.is_empty() || plegar(nombre).contains(&q);
    let viva = |f: &FilaProyecto| matches!(f.estado, EstadoProyecto::Necesita | EstadoProyecto::Trabajando | EstadoProyecto::Quieta);
    let fijar = |mut v: Vec<usize>| {
        // `sort_by_key` es estable: las no fijadas siguen en su orden.
        v.sort_by_key(|&i| !fijadas.contains(&filas[i].slug));
        v
    };
    let arriba = |viva_: bool| g.arriba.iter().copied().filter(|&i| viva(&filas[i]) == viva_ && coincide(&filas[i].nombre)).collect::<Vec<_>>();
    Secciones {
        activas: fijar(arriba(true)),
        atencion: fijar(arriba(false)),
        cerradas: fijar(g.cerradas.iter().copied().filter(|&i| coincide(&filas[i].nombre)).collect()),
        otras: (0..otras.len()).filter(|&k| coincide(&otras[k].nombre)).collect(),
    }
}

/// Contadores del encabezado «Cerradas»: avisos de atención y pedidos de otros proyectos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ResumenCerradas {
    pub avisos: u32,
    pub pedidos: u32,
}

impl ResumenCerradas {
    /// `1 aviso`, `2 pedidos`...; solo los que no son cero.
    pub fn textos(&self) -> Vec<String> {
        let plural = |n: u32, uno: &str, varios: &str| format!("{n} {}", if n == 1 { uno } else { varios });
        let mut v = Vec::new();
        if self.avisos > 0 {
            v.push(plural(self.avisos, "aviso", "avisos"));
        }
        if self.pedidos > 0 {
            v.push(plural(self.pedidos, "pedido", "pedidos"));
        }
        v
    }
}

/// Cuenta, entre las filas `idx`, los proyectos con aviso de atención y los pedidos que les hacen.
pub fn resumen_cerradas(filas: &[FilaProyecto], idx: &[usize]) -> ResumenCerradas {
    let mut r = ResumenCerradas::default();
    for &i in idx {
        let f = &filas[i];
        if f.avisos.iter().any(|a| a.atencion) {
            r.avisos += 1;
        }
        r.pedidos += f.pedidos.len() as u32 + f.mas_pedidos;
    }
    r
}

/// Nombre con el que se enseña cada «otra sesión»: el título de su panel (saneado, 80 caracteres; el
/// por defecto «Terminal» o uno vacío no cuenta) o, si no hay, el que ya traía (la última carpeta de su
/// cwd). Si dos se llaman igual, se añade el número de su pestaña (desde 1) o, sin pestaña, su orden.
pub fn nombres_de_otras(base: &[String], titulos: &[Option<String>], pestanas: &[Option<usize>]) -> Vec<String> {
    let mut v: Vec<String> = base
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let t = titulos.get(i).cloned().flatten().map(|t| nombre_visible(&t)).filter(|t| !t.is_empty() && t != "Terminal");
            t.unwrap_or_else(|| b.clone())
        })
        .collect();
    let originales = v.clone();
    let mut visto: HashMap<String, usize> = HashMap::new();
    for (i, n) in originales.iter().enumerate() {
        if originales.iter().filter(|x| *x == n).count() > 1 {
            let orden = visto.entry(n.clone()).or_insert(0);
            *orden += 1;
            v[i] = match pestanas.get(i).copied().flatten() {
                Some(p) => format!("{n} \u{b7} pesta\u{f1}a {}", p + 1),
                None => format!("{n} \u{b7} {orden}"),
            };
        }
    }
    v
}

/// Etiqueta de una «otra sesión»: el modelo si se conoce; si no, el nombre del agente (Codex, Gemini...).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EtiquetaOtra {
    pub texto: &'static str,
    /// Familia de modelo (da el tono); `None` si es el nombre del agente.
    pub tipo: Option<TipoModelo>,
}

pub fn etiqueta_otra(o: &OtraSesion) -> EtiquetaOtra {
    if let Some(e) = etiqueta_modelo(o.modelo.as_deref()) {
        return EtiquetaOtra { texto: e.texto, tipo: Some(e.tipo) };
    }
    let texto = match o.agente {
        TipoAgente::Claude => "Claude",
        TipoAgente::Codex => "Codex",
        TipoAgente::Gemini => "Gemini",
        TipoAgente::Consola => "Consola",
    };
    EtiquetaOtra { texto, tipo: None }
}

/// Una sesión viva que no es de ningún proyecto (fila del grupo «Otras sesiones»).
#[derive(Debug, Clone, PartialEq)]
pub struct OtraSesion {
    pub nombre: String,
    pub estado: EstadoProyecto,
    pub agente: TipoAgente,
    pub modelo: Option<String>,
    /// Panel de la ventana donde corre, si lo hay: el clic enfoca su pestaña.
    pub panel: Option<u32>,
    pub actividad: i64,
    /// Sesión del demonio que la representa (`None` si solo se conoce el panel).
    pub session_id: Option<String>,
}

/// Última carpeta de una ruta (`/a/b/` -> `b`).
fn carpeta(cwd: &str) -> &str {
    cwd.trim_end_matches('/').rsplit('/').next().unwrap_or("")
}

const MAX_NOMBRE: usize = 80;

fn nombre_visible(s: &str) -> String {
    crate::saneado::sanear(s, Some(' ')).trim().chars().take(MAX_NOMBRE).collect()
}

/// Sesiones vivas sin proyecto: `estado.sin_espacio` del demonio más los paneles de la ventana que
/// corren un agente y no son de ningún proyecto ni tienen ya una sesión que los represente. Las
/// consolas sueltas no entran (ya están en las pestañas). Primero las que te esperan, luego
/// trabajando, luego quietas; en cada grupo, la de actividad más reciente.
pub fn otras_sesiones(estado: &Estado) -> Vec<OtraSesion> {
    let panel_de = |p: u32| estado.paneles.iter().find(|x| x.panel == p);
    let con_proyecto = |p: u32| panel_de(p).is_some_and(|x| x.proyecto.is_some());
    let cubiertos: Vec<u32> = estado.espacios.iter().flat_map(|e| e.sesiones.iter()).chain(estado.sin_espacio.iter()).filter_map(|s| s.panel).collect();
    let mut v: Vec<OtraSesion> = Vec::new();
    for s in &estado.sin_espacio {
        if s.panel.is_some_and(con_proyecto) {
            continue;
        }
        let px = s.panel.and_then(panel_de);
        let nombre = [s.nombre.as_deref(), px.and_then(|x| x.titulo.as_deref()), Some(carpeta(&s.cwd))]
            .into_iter()
            .flatten()
            .map(nombre_visible)
            .find(|n| !n.is_empty())
            .unwrap_or_else(|| "sesi\u{f3}n".to_string());
        v.push(OtraSesion {
            nombre,
            estado: estado_sesion(s),
            agente: agente_de(estado, s),
            modelo: s.modelo.clone(),
            panel: s.panel,
            actividad: s.ultima_actividad,
            session_id: Some(s.session_id.clone()),
        });
    }
    for x in &estado.paneles {
        if x.agente == TipoAgente::Consola || x.proyecto.is_some() || cubiertos.contains(&x.panel) {
            continue;
        }
        let nombre = [x.titulo.as_deref(), Some(carpeta(&x.cwd))]
            .into_iter()
            .flatten()
            .map(nombre_visible)
            .find(|n| !n.is_empty())
            .unwrap_or_else(|| "sesi\u{f3}n".to_string());
        v.push(OtraSesion { nombre, estado: EstadoProyecto::Quieta, agente: x.agente, modelo: None, panel: Some(x.panel), actividad: 0, session_id: None });
    }
    v.sort_by_key(|o| (o.estado.urgencia(), std::cmp::Reverse(o.actividad)));
    v
}

pub fn franja(sesion: &Sesion) -> Franja {
    franja_tz(sesion, tz())
}

fn barra(pct: f32) -> Barra {
    let pct = pct.clamp(0.0, 100.0);
    Barra { pct, alto: pct > 80.0, texto: format!("{pct:.0} %") }
}

fn plan(l: &Limite, con_dia: bool, tz_min: i32) -> Plan {
    let reinicio = (l.reinicia > 0).then(|| {
        let (hh, mm) = hora_local(l.reinicia, tz_min);
        if con_dia {
            format!("reinicia {} {hh:02}:{mm:02}", DIAS[(dias_locales(l.reinicia, tz_min) + 3).rem_euclid(7) as usize])
        } else {
            format!("reinicia {hh:02}:{mm:02}")
        }
    });
    Plan { barra: barra(l.usado_pct), reinicio }
}

pub fn franja_tz(s: &Sesion, tz_min: i32) -> Franja {
    let mut chips: Vec<Chip> = s.skills.iter().map(|k| Chip { texto: k.clone(), subagente: false }).collect();
    match s.subagentes_activos {
        0 => {}
        1 => chips.push(Chip { texto: "1 subagente".into(), subagente: true }),
        n => chips.push(Chip { texto: format!("{n} subagentes"), subagente: true }),
    }
    Franja {
        contexto: s.contexto_pct.map(|p| contexto(p, s.contexto_tokens)),
        gasto: s.costo_usd.map(|c| format!("≈${c:.2}").replace('.', ",")),
        plan_5h: s.limite_5h.as_ref().map(|l| plan(l, false, tz_min)),
        plan_7d: s.limite_7d.as_ref().map(|l| plan(l, true, tz_min)),
        chips,
        alerta: s.alerta_cara.then(|| texto_alerta(s)),
        memoria: s.memoria.as_ref().map(|m| format!("mem {}", mb_texto(m.total_mb))),
        modelo: etiqueta_modelo(s.modelo.as_deref()),
    }
}

/// Tokens en miles, `160 k` (sin miles, el número tal cual).
fn tokens_k(t: u64) -> String {
    if t < 1000 {
        t.to_string()
    } else {
        format!("{} k", (t as f64 / 1000.0).round() as u64)
    }
}

/// Barra de contexto con su texto: `16 % · 160 k` (solo el porcentaje si no se conocen los tokens).
fn contexto(pct: f32, tokens: Option<u64>) -> Barra {
    let mut b = barra(pct);
    if let Some(t) = tokens {
        b.texto = format!("{} \u{b7} {}", b.texto, tokens_k(t));
    }
    b
}

/// Alerta de conversación larga diciendo qué umbral la dispara: así «contexto 16 %» y la alerta no
/// parecen contradecirse cuando salta por tokens (ventanas de 1M).
fn texto_alerta(s: &Sesion) -> String {
    use dak_proto::MotivoAlerta;
    match (s.alerta_motivo, s.contexto_tokens, s.contexto_pct) {
        (Some(dak_proto::MotivoAlerta::Tokens), Some(t), _) => format!("{} tokens: cada mensaje relee todo \u{b7} abre una nueva", tokens_k(t)),
        (Some(MotivoAlerta::Pct), _, Some(p)) => format!("contexto al {:.0} % \u{b7} abre una nueva", p.clamp(0.0, 100.0)),
        _ => "Conversaci\u{f3}n larga: abre una nueva".to_string(),
    }
}

/// `≈412 MB`; desde 1024 MB, `≈1,2 GB`. Aproximado: es la memoria proporcional (Pss) y no la
/// suma exacta de lo que ocupa cada proceso.
pub fn mb_texto(mb: f32) -> String {
    if mb >= 1024.0 {
        format!("≈{:.1} GB", mb / 1024.0).replace('.', ",")
    } else {
        format!("≈{:.0} MB", mb.max(0.0))
    }
}

/// Qué partes de la franja se dibujan según el ancho del panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Disposicion {
    pub reinicios: bool,
    pub chips: bool,
    pub memoria: bool,
    /// El motivo de la alerta («contexto al 62 %») detrás de «Conversación larga». Es lo último que se
    /// quita: la etiqueta y el botón «Abrir nueva» no se acortan nunca.
    pub motivo: bool,
}

// Estimaciones de ancho (px lógicos): mono de 12,5 px ≈ 7,5 por carácter; UI de 11 px ≈ 6,2.
const MONO: f32 = 7.5;
const UI: f32 = 6.2;
const GAP: f32 = 20.0;
const RELLENO: f32 = 32.0;

fn ancho_dato(etiqueta: &str, valor: f32) -> f32 {
    (etiqueta.chars().count() as f32 * UI).max(valor)
}

fn ancho_barra(b: &Barra, nota: Option<&str>) -> f32 {
    64.0 + 8.0 + b.texto.chars().count() as f32 * MONO + nota.map_or(0.0, |n| 8.0 + n.chars().count() as f32 * UI)
}

/// Título y motivo de la alerta de conversación larga: «Conversación larga» y, si el demonio dice por
/// qué (`contexto al 62 %`), el motivo; se quita el «abre una nueva», que ahora lo dice el botón.
pub fn alerta_partes(a: &str) -> (String, Option<String>) {
    let t = a.trim_start_matches('\u{26a0}').trim();
    let motivo = t.strip_suffix("\u{b7} abre una nueva").map(|m| m.trim().to_string()).filter(|m| !m.is_empty());
    ("Conversaci\u{f3}n larga".to_string(), motivo)
}

fn ancho_alerta(f: &Franja, con_motivo: bool) -> f32 {
    let texto = f.alerta.as_deref().map_or(0, |a| {
        let (t, m) = alerta_partes(a);
        t.chars().count() + m.filter(|_| con_motivo).map_or(0, |m| 3 + m.chars().count()) + "Abrir nueva".chars().count()
    });
    // relleno 17 + icono 14 + huecos 18 + boton (relleno 18) + texto a 12 px.
    67.0 + texto as f32 * 6.8
}

/// Ancho que ocupa la franja con esa disposición.
fn ancho_total(f: &Franja, d: &Disposicion) -> f32 {
    let mut hijos: Vec<f32> = Vec::new();
    if f.modelo.is_some() {
        // Icono de 16 px, hueco y etiqueta de 11,5 px (hasta «Sonnet»).
        hijos.push(16.0 + 6.0 + 6.5 * 6.0);
    }
    if let Some(c) = &f.contexto {
        hijos.push(ancho_dato("Contexto", ancho_barra(c, None)));
    }
    if let Some(g) = &f.gasto {
        hijos.push(ancho_dato("Gasto", g.chars().count() as f32 * MONO));
    }
    if let Some(m) = f.memoria.as_ref().filter(|_| d.memoria) {
        hijos.push(ancho_dato("Sesión", m.chars().count() as f32 * MONO));
    }
    let nota = |p: &Plan| p.reinicio.clone().filter(|_| d.reinicios);
    let planes = f.plan_5h.is_some() || f.plan_7d.is_some();
    if hijos.len() > 0 || planes {
        hijos.push(1.0); // separador
    }
    // Los dos planes van apilados en una columna: la etiqueta («5 h») y la barra con su texto.
    let ancho_plan = |p: &Plan| 22.0 + 8.0 + ancho_barra(&p.barra, nota(p).as_deref());
    let col = f.plan_5h.iter().chain(f.plan_7d.iter()).map(ancho_plan).fold(0.0_f32, f32::max);
    if col > 0.0 {
        hijos.push(col);
    }
    if d.chips && !f.chips.is_empty() {
        hijos.push(1.0);
        hijos.push(f.chips.iter().map(|c| c.texto.chars().count() as f32 * 7.0 + 18.0 + 6.0).sum::<f32>());
    }
    if f.alerta.is_some() {
        hijos.push(ancho_alerta(f, d.motivo));
    }
    RELLENO + hijos.iter().sum::<f32>() + GAP * hijos.len().saturating_sub(1) as f32
}

/// Qué cabe en una franja de `ancho` px. Se quitan, por este orden, las horas de reinicio, los chips, la
/// memoria y el motivo de la alerta. El plan de 7 d no se quita (va apilado bajo el de 5 h y no cuesta
/// ancho) y la etiqueta «Conversación larga» con su botón nunca se acorta: se acorta lo demás.
pub fn disposicion(f: &Franja, ancho: f32) -> Disposicion {
    let pasos = [(true, true, true, true), (false, true, true, true), (false, false, true, true), (false, false, false, true), (false, false, false, false)];
    for (reinicios, chips, memoria, motivo) in pasos {
        let d = Disposicion { reinicios, chips, memoria, motivo };
        if ancho_total(f, &d) <= ancho {
            return d;
        }
    }
    Disposicion { reinicios: false, chips: false, memoria: false, motivo: false }
}

pub fn estado_sesion(s: &Sesion) -> EstadoProyecto {
    match s.actividad {
        Actividad::EsperandoRespuesta => EstadoProyecto::Necesita,
        Actividad::Trabajando => EstadoProyecto::Trabajando,
        Actividad::Quieta | Actividad::Desconocida => EstadoProyecto::Quieta,
    }
}

/// Sesión que informa desde el panel `id` (la de actividad más reciente si hay varias).
pub fn sesion_de_panel(estado: &Estado, id: u32) -> Option<&Sesion> {
    estado
        .espacios
        .iter()
        .flat_map(|e| e.sesiones.iter())
        .chain(estado.sin_espacio.iter())
        .filter(|s| s.panel == Some(id))
        .max_by_key(|s| s.ultima_actividad)
}

pub fn estado_barra(estado: &Estado, mem_mb: f32) -> Vec<String> {
    let mut v: Vec<String> = estado
        .fuentes
        .iter()
        .filter_map(|f| {
            let que = match f.estado {
                EstadoFuente::Error => "error",
                EstadoFuente::FormatoCambio => "formato cambiado",
                EstadoFuente::Ok | EstadoFuente::SinDatos => return None,
            };
            let nombre = match f.fuente {
                Fuente::StatusLine => "status line",
                Fuente::Hooks => "hooks",
                Fuente::Telemetria => "telemetría",
                Fuente::Agentes => "agentes",
                Fuente::Espacios => "espacios",
                Fuente::Pedidos => "pedidos",
                Fuente::Equipos => "equipos",
                Fuente::Retomar => "retomar",
                Fuente::Otra => "otra fuente",
            };
            // Un fallo al ejecutar el dry-run de Retomar es pasajero: no es lo mismo que un cambio de formato.
            let que = if f.fuente == Fuente::Retomar && f.estado == EstadoFuente::Error { "no disponible ahora" } else { que };
            Some(format!("{nombre}: {que}"))
        })
        .collect();
    // El total viene de dakd antes de recortar por proyecto; sin él (demonio viejo), lo que llegó.
    match estado.espacios.iter().map(|e| (e.pedidos_total as usize).max(e.pedidos.len())).sum::<usize>() {
        0 => {}
        1 => v.push(format!("1 pedido entre {}", crate::vocab::plural_min())),
        n => v.push(format!("{n} pedidos entre {}", crate::vocab::plural_min())),
    }
    if mem_mb > 0.0 {
        v.push(format!("Dak {mem_mb:.0} MB"));
    }
    v
}

/// Pie de la barra lateral: «N te esperan ya» y «actualizado HH:MM».
pub fn pie_lateral(estado: &Estado) -> (String, String) {
    pie_lateral_tz(estado, tz())
}

pub fn pie_lateral_tz(estado: &Estado, tz_min: i32) -> (String, String) {
    let n = filas_tz(estado, tz_min).iter().filter(|f| f.estado == EstadoProyecto::Necesita).count();
    let izq = match n {
        0 => "nadie te espera".to_string(),
        1 => "1 te espera ya".to_string(),
        n => format!("{n} te esperan ya"),
    };
    let (hh, mm) = hora_local(estado.generado / 1000, tz_min);
    (izq, format!("actualizado {hh:02}:{mm:02}"))
}

const DIAS: [&str; 7] = ["lun", "mar", "mié", "jue", "vie", "sáb", "dom"];
const MESES: [&str; 12] = ["ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic"];

/// Días desde 1970-01-01 en hora local para un instante en epoch s.
fn dias_locales(epoch_s: i64, tz_min: i32) -> i64 {
    (epoch_s + tz_min as i64 * 60).div_euclid(86_400)
}

fn hora_local(epoch_s: i64, tz_min: i32) -> (i64, i64) {
    let s = (epoch_s + tz_min as i64 * 60).rem_euclid(86_400);
    (s / 3600, s % 3600 / 60)
}

/// `YYYY-MM-DD…` como días desde 1970-01-01.
fn fecha_iso(t: &str) -> Option<i64> {
    let b = t.get(..10)?;
    let mut it = b.split('-');
    let (y, m, d): (i64, i64, i64) = (it.next()?.parse().ok()?, it.next()?.parse().ok()?, it.next()?.parse().ok()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || it.next().is_some() {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// `19 nov` para unos días desde 1970-01-01.
fn dia_mes(dias: i64) -> String {
    let z = dias + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{d} {}", MESES[(m - 1) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;
    use dak_proto::{Aviso, Espacio, SaludFuente};

    /// 2026-11-24 12:00 UTC en ms.
    const AHORA: i64 = 1_795_521_600_000;

    fn espacio(nombre: &str) -> Espacio {
        Espacio {
            slug: nombre.to_lowercase(),
            nombre: nombre.into(),
            workspace: None,
            esperando: 0,
            dias_espera_max: None,
            ultimo_cierre: None,
            avisos: vec![],
            sesiones: vec![],
            pedidos: vec![],
            pedidos_total: 0,
            conversaciones: None,
        }
    }

    fn sesion(act: Actividad) -> Sesion {
        let mut s: Sesion = serde_json::from_str("{}").unwrap();
        s.actividad = act;
        s
    }

    fn estado(espacios: Vec<Espacio>) -> Estado {
        Estado { version: 1, generado: AHORA, espacios, sin_espacio: vec![], fuentes: vec![], paneles: vec![], interfaz: Default::default() }
    }

    #[test]
    fn la_franja_reserva_la_misma_altura_con_o_sin_foco() {
        // Cambiar el foco no cambia el tamaño de ningún PTY: el panel con sesión reserva la franja
        // tenga el foco (completa) o no (atenuada); sin sesión no reserva nada.
        assert_eq!(franja_de_panel(true, true), FranjaPanel::Completa);
        assert_eq!(franja_de_panel(true, false), FranjaPanel::Atenuada);
        assert_eq!(franja_de_panel(false, true), FranjaPanel::Ninguna);
        assert_eq!(franja_de_panel(false, false), FranjaPanel::Ninguna);
        assert_eq!(FranjaPanel::Completa.alto(), crate::tema::FRANJA_ALTO);
        assert_eq!(FranjaPanel::Atenuada.alto(), FranjaPanel::Completa.alto());
        assert_eq!(FranjaPanel::Ninguna.alto(), 0.0);
    }

    fn pedido(id: &str, de: &str, titulo: &str, dias: Option<u32>) -> dak_proto::PedidoEntreProyectos {
        dak_proto::PedidoEntreProyectos {
            id: id.into(),
            titulo: titulo.into(),
            de: de.to_lowercase(),
            de_nombre: Some(de.into()),
            dias,
            estado: "pendiente".into(),
        }
    }

    #[test]
    fn pedido_se_muestra_en_destino() {
        let mut e = espacio("Helice");
        e.pedidos.push(pedido("1", "Granito", "Revisar el contrato\u{202e}", Some(2)));
        let f = &filas_tz(&estado(vec![e]), 0)[0];
        assert_eq!(f.pedidos, vec!["\u{21b3} Granito pide: Revisar el contrato \u{b7} 2 d".to_string()]);
        assert_eq!(f.mas_pedidos, 0);
        // Sin días no se inventa el sufijo; sin nombre se usa el slug.
        let mut e = espacio("Helice");
        let mut p = pedido("2", "Granito", "Hola", None);
        p.de_nombre = None;
        e.pedidos.push(p);
        let f = &filas_tz(&estado(vec![e]), 0)[0];
        assert_eq!(f.pedidos, vec!["\u{21b3} granito pide: Hola".to_string()]);
    }

    #[test]
    fn titulo_vacio_tras_sanear() {
        let mut e = espacio("Helice");
        e.pedidos.push(pedido("1", "Granito", "\u{202e}\u{200b} ", Some(1)));
        let f = &filas_tz(&estado(vec![e]), 0)[0];
        assert_eq!(f.pedidos, vec!["\u{21b3} Granito pide: (sin t\u{ed}tulo) \u{b7} 1 d".to_string()]);
    }

    #[test]
    fn de_todos_sin_repetir_el_mas_reciente_primero() {
        let mut e = espacio("Helice");
        e.pedidos.push(pedido("1", "Brisa", "a", Some(5)));
        e.pedidos.push(pedido("2", "Granito", "b", Some(1)));
        e.pedidos.push(pedido("3", "Granito", "c", Some(3)));
        let f = &filas_tz(&estado(vec![e]), 0)[0];
        assert_eq!(f.de_todos, vec!["Granito".to_string(), "Brisa".to_string()]);
    }

    #[test]
    fn la_barra_y_el_mas_cuentan_el_total_antes_de_recortar() {
        let mut e = espacio("Helice");
        for i in 0..20u32 {
            e.pedidos.push(pedido(&i.to_string(), "Granito", "x", Some(i)));
        }
        e.pedidos_total = 500;
        assert_eq!(estado_barra(&estado(vec![e.clone()]), 0.0), vec!["500 pedidos entre proyectos".to_string()]);
        assert_eq!(filas_tz(&estado(vec![e]), 0)[0].mas_pedidos, 497);
    }

    #[test]
    fn pedido_sin_dias_es_el_mas_antiguo() {
        // Mismo criterio que dakd: sin días va al final (el más antiguo), no al principio.
        let mut e = espacio("Helice");
        e.pedidos.push(pedido("1", "Granito", "sin-dias", None));
        e.pedidos.push(pedido("2", "Granito", "viejo", Some(40)));
        e.pedidos.push(pedido("3", "Granito", "nuevo", Some(1)));
        let f = &filas_tz(&estado(vec![e]), 0)[0];
        assert!(f.pedidos[0].contains("nuevo") && f.pedidos[1].contains("viejo") && f.pedidos[2].contains("sin-dias"), "{:?}", f.pedidos);
    }

    #[test]
    fn ir_solo_si_hay_pestana_de_dak() {
        let mut e = espacio("Helice");
        e.pedidos.push(pedido("1", "Granito", "x", Some(1)));
        // Sesión viva fuera de Dak (sin panel): no se puede «ir».
        e.sesiones.push(sesion(Actividad::Quieta));
        let f = &filas_tz(&estado(vec![e.clone()]), 0)[0];
        assert_eq!(f.boton, Some("Abrir aqu\u{ed}"));
        // Con una sesión en un panel de Dak, «Ir».
        e.sesiones[0].panel = Some(3);
        let f = &filas_tz(&estado(vec![e]), 0)[0];
        assert_eq!(f.boton, Some("Ir"));
    }

    #[test]
    fn pedidos_acotados() {
        let mut e = espacio("Helice");
        for i in 0..30u32 {
            e.pedidos.push(pedido(&i.to_string(), "Granito", &format!("p{i}"), Some(30 - i)));
        }
        let f = &filas_tz(&estado(vec![e]), 0)[0];
        // Los 3 m\u{e1}s recientes (menos d\u{ed}as) y «+27».
        assert_eq!(f.pedidos.len(), 3);
        assert!(f.pedidos[0].contains("p29") && f.pedidos[1].contains("p28") && f.pedidos[2].contains("p27"));
        assert_eq!(f.mas_pedidos, 27);
    }

    #[test]
    fn estado_te_piden() {
        let mut e = espacio("Helice");
        e.pedidos.push(pedido("1", "Granito", "x", Some(1)));
        let f = &filas_tz(&estado(vec![e.clone()]), 0)[0];
        assert_eq!((f.estado, f.etiqueta, f.boton), (EstadoProyecto::TePiden, "te piden", Some("Levantar")));
        // El pie no cambia: solo cuentan las que te necesitan.
        assert_eq!(pie_lateral_tz(&estado(vec![e.clone()]), 0).0, "nadie te espera");
        // Con sesi\u{f3}n viva sigue su estado y el bot\u{f3}n es «Ir».
        e.sesiones.push(sesion(Actividad::Quieta));
        e.sesiones[0].panel = Some(1);
        let f = &filas_tz(&estado(vec![e]), 0)[0];
        assert_eq!((f.estado, f.boton), (EstadoProyecto::Quieta, Some("Ir")));
        // Sin pedidos y cerrada: ni bot\u{f3}n ni «te piden».
        let f = &filas_tz(&estado(vec![espacio("Delta")]), 0)[0];
        assert_eq!((f.estado, f.boton), (EstadoProyecto::Cerrada, None));
    }

    #[test]
    fn barra_de_estado_cuenta_pedidos() {
        let mut a = espacio("Helice");
        a.pedidos.push(pedido("1", "Granito", "x", None));
        assert_eq!(estado_barra(&estado(vec![a.clone()]), 0.0), vec!["1 pedido entre proyectos".to_string()]);
        a.pedidos.push(pedido("2", "Granito", "y", None));
        assert_eq!(estado_barra(&estado(vec![a]), 0.0), vec!["2 pedidos entre proyectos".to_string()]);
        assert!(estado_barra(&estado(vec![espacio("Delta")]), 0.0).is_empty());
    }

    #[test]
    fn te_necesita_por_sesion() {
        let mut e = espacio("Faro");
        e.sesiones.push(sesion(Actividad::Trabajando));
        e.sesiones.push(sesion(Actividad::EsperandoRespuesta));
        let f = &filas_tz(&estado(vec![e]), 0)[0];
        assert_eq!(f.estado, EstadoProyecto::Necesita);
        assert_eq!(f.etiqueta, "te necesita");
    }

    #[test]
    fn las_tarjetas_no_activan_te_necesita() {
        // Con sesión viva, las tarjetas solo se ven en «2 te esperan · la más vieja hace 1 d».
        let mut e = espacio("Faro");
        e.esperando = 2;
        e.dias_espera_max = Some(1);
        e.sesiones.push(sesion(Actividad::Quieta));
        let f = &filas_tz(&estado(vec![e]), 0)[0];
        assert_eq!((f.estado, f.etiqueta, f.espera), (EstadoProyecto::Quieta, "quieta", 2));
        assert_eq!(f.espera_texto, Some(("2 te esperan \u{b7} la m\u{e1}s vieja hace 1 d".to_string(), false)));
        // Sin sesión viva: cerrada aunque tenga tarjetas (y muestra sus días, sin «cierre»).
        let mut c = espacio("Hélice");
        c.esperando = 4;
        c.dias_espera_max = Some(9);
        c.ultimo_cierre = Some("2026-11-20".into());
        let f = &filas_tz(&estado(vec![c]), 0)[0];
        assert_eq!((f.estado, f.etiqueta), (EstadoProyecto::Cerrada, "cerrada"));
        assert_eq!(f.espera_texto, Some(("4 te esperan \u{b7} la m\u{e1}s vieja hace 9 d".to_string(), true)));
        assert_eq!(f.cierre, None);
    }

    #[test]
    fn estados_sin_espera() {
        let mut a = espacio("Aurora");
        a.sesiones.push(sesion(Actividad::Trabajando));
        let mut b = espacio("Brisa");
        b.sesiones.push(sesion(Actividad::Quieta));
        let c = espacio("Delta");
        let f = filas_tz(&estado(vec![a, b, c]), 0);
        assert_eq!(f.iter().map(|x| x.etiqueta).collect::<Vec<_>>(), ["trabajando", "quieta", "cerrada"]);
        assert_eq!(f[2].estado, EstadoProyecto::Cerrada);
    }

    #[test]
    fn aviso_urgente_rojo() {
        let mut e = espacio("Helice");
        e.avisos.push(Aviso { texto: "Renovar dominio".into(), nivel: NivelAviso::Urgente, fecha: Some("2026-11-28".into()) });
        e.avisos.push(Aviso { texto: "Token vence".into(), nivel: NivelAviso::Atencion, fecha: None });
        let f = &filas_tz(&estado(vec![e]), 0)[0];
        assert_eq!(f.avisos[0], AvisoVista { texto: "Renovar dominio · 28 nov".into(), urgente: true, atencion: true });
        assert_eq!(f.avisos[1], AvisoVista { texto: "Token vence".into(), urgente: false, atencion: true });
    }

    #[test]
    fn cierre_relativo() {
        let mut ayer = espacio("Delta");
        ayer.ultimo_cierre = Some("2026-11-23".into());
        let mut corto = espacio("Granito");
        corto.ultimo_cierre = Some("2026-11-19T18:02:00Z".into());
        let mut hoy = espacio("Hoy");
        hoy.ultimo_cierre = Some("2026-11-24".into());
        let f = filas_tz(&estado(vec![ayer, corto, hoy]), 0);
        assert_eq!(f[0].cierre.as_deref(), Some("cierre ayer"));
        assert_eq!(f[1].cierre.as_deref(), Some("cierre 19 nov"));
        assert_eq!(f[2].cierre.as_deref(), Some("cierre hoy"));
    }

    #[test]
    fn cierre_solo_en_cerradas_sin_dias() {
        let mut e = espacio("Ebano");
        e.ultimo_cierre = Some("2026-11-23".into());
        e.sesiones.push(sesion(Actividad::Quieta));
        assert_eq!(filas_tz(&estado(vec![e]), 0)[0].cierre, None);
    }

    fn viva(nombre: &str, act: Actividad, ultima: i64) -> Espacio {
        let mut e = espacio(nombre);
        let mut s = sesion(act);
        s.ultima_actividad = ultima;
        e.sesiones.push(s);
        e
    }

    fn nombres(f: &[FilaProyecto], idx: &[usize]) -> Vec<String> {
        idx.iter().map(|&i| f[i].nombre.clone()).collect()
    }

    #[test]
    fn orden_activas_primero() {
        // Primero las que te esperan, luego trabajando, luego quietas; en cada grupo, la más reciente.
        let est = estado(vec![
            viva("Aurora", Actividad::Quieta, 100),
            viva("Brisa", Actividad::EsperandoRespuesta, 50),
            viva("Cobre", Actividad::Trabajando, 10),
            viva("Dalia", Actividad::Trabajando, 90),
            espacio("Delta"),
            viva("Elena", Actividad::EsperandoRespuesta, 70),
        ]);
        let f = filas_tz(&est, 0);
        let g = agrupar(&f);
        assert_eq!(nombres(&f, &g.arriba), ["Elena", "Brisa", "Dalia", "Cobre", "Aurora"]);
        assert_eq!(nombres(&f, &g.cerradas), ["Delta"]);
    }

    #[test]
    fn cerradas_plegadas() {
        // Las cerradas sin nada que decir no ocupan la parte de arriba: van al grupo plegable.
        let mut a = espacio("Alfa");
        a.avisos.push(Aviso { texto: "solo informa".into(), nivel: NivelAviso::Info, fecha: None });
        let mut b = espacio("Beta");
        b.esperando = 2;
        b.dias_espera_max = Some(3);
        let f = filas_tz(&estado(vec![a, b, espacio("Gamma"), viva("Zeta", Actividad::Quieta, 1)]), 0);
        let g = agrupar(&f);
        assert_eq!(nombres(&f, &g.arriba), ["Zeta"]);
        assert_eq!(nombres(&f, &g.cerradas), ["Alfa", "Beta", "Gamma"], "con tarjetas esperando o aviso informativo siguen plegadas");
        // El número ámbar de la línea plegada es lo que te espera.
        assert_eq!(f[g.cerradas[1]].espera, 2);
    }

    #[test]
    fn cerrada_con_aviso_sube() {
        let mut urgente = espacio("Urge");
        urgente.avisos.push(Aviso { texto: "x".into(), nivel: NivelAviso::Urgente, fecha: None });
        let mut atencion = espacio("Atiende");
        atencion.avisos.push(Aviso { texto: "x".into(), nivel: NivelAviso::Atencion, fecha: None });
        let mut pide = espacio("Pide");
        pide.pedidos.push(pedido("1", "Granito", "x", Some(1)));
        let est = estado(vec![espacio("Callada"), atencion, pide, viva("Viva", Actividad::Quieta, 1), urgente]);
        let f = filas_tz(&est, 0);
        let g = agrupar(&f);
        // Las vivas primero; luego las cerradas con aviso (urgentes antes) y con pedidos, como fila completa.
        assert_eq!(nombres(&f, &g.arriba), ["Viva", "Urge", "Atiende", "Pide"]);
        assert_eq!(nombres(&f, &g.cerradas), ["Callada"]);
    }

    #[test]
    fn texto_te_esperan() {
        let t = |n: u32, d: Option<u32>| {
            let mut e = espacio("X");
            e.esperando = n;
            e.dias_espera_max = d;
            filas_tz(&estado(vec![e]), 0)[0].espera_texto.clone()
        };
        assert_eq!(t(1, Some(6)), Some(("1 te espera \u{b7} hace 6 d".to_string(), false)));
        assert_eq!(t(2, Some(6)), Some(("2 te esperan \u{b7} la m\u{e1}s vieja hace 6 d".to_string(), false)));
        assert_eq!(t(1, Some(0)), Some(("1 te espera \u{b7} de hoy".to_string(), false)));
        assert_eq!(t(3, Some(0)), Some(("3 te esperan \u{b7} la m\u{e1}s vieja es de hoy".to_string(), false)));
        assert_eq!(t(2, None), Some(("2 te esperan".to_string(), false)));
        assert_eq!(t(0, Some(9)), None, "sin nada esperando no se muestra nada");
        // Ámbar solo cuando la más vieja pasa de 7 días.
        assert!(!t(1, Some(7)).unwrap().1);
        assert!(t(1, Some(8)).unwrap().1);
    }

    #[test]
    fn sin_linea_mb_salvo_grande() {
        let mut e = espacio("Cobre");
        let c = |mb: f32| Some(Conversaciones { archivos: 9, mb, mas_antigua: Some("2026-09-03".into()) });
        let linea = |e: &Espacio| filas_tz(&estado(vec![e.clone()]), 0)[0].conversaciones.clone();
        assert_eq!(linea(&e), None, "sin dato");
        e.conversaciones = c(121.0);
        assert_eq!(linea(&e), None, "121 MB ya no se enseña");
        e.conversaciones = c(500.0);
        assert_eq!(linea(&e), None, "el umbral es «pasan de 500 MB»");
        e.conversaciones = c(612.4);
        assert_eq!(linea(&e).as_deref(), Some("conversaciones 612 MB"));
        e.conversaciones = c(1700.0);
        assert_eq!(linea(&e).as_deref(), Some("conversaciones 1,7 GB"));
    }

    #[test]
    fn otras_sesiones_de_la_barra() {
        use dak_proto::{PanelEstado, TipoAgente};
        let mut est = estado(vec![viva("Proyecto", Actividad::Quieta, 5)]);
        // Sesión del demonio sin proyecto, con nombre (claude agents).
        let mut a = sesion(Actividad::Trabajando);
        a.session_id = "a".into();
        a.nombre = Some("revision".into());
        a.cwd = "/home/x/proyectos/uno".into();
        a.modelo = Some("claude-opus-4-5".into());
        a.ultima_actividad = 10;
        // Otra, en el panel 5 de la ventana, sin nombre: se llama como su carpeta.
        let mut b = sesion(Actividad::EsperandoRespuesta);
        b.session_id = "b".into();
        b.cwd = "/home/x/proyectos/dos/".into();
        b.panel = Some(5);
        b.ultima_actividad = 20;
        est.sin_espacio = vec![a, b];
        est.paneles = vec![
            // Mismo panel 5: no sale dos veces.
            PanelEstado { panel: 5, agente: TipoAgente::Claude, proyecto: None, cwd: "/home/x/proyectos/dos".into(), titulo: None },
            // Panel con Codex y sin sesión del demonio: sí, con su título saneado.
            PanelEstado { panel: 7, agente: TipoAgente::Codex, proyecto: None, cwd: "/home/x/otro".into(), titulo: Some("tarea\u{202e}x".into()) },
            // De un proyecto: no es de «otras».
            PanelEstado { panel: 8, agente: TipoAgente::Claude, proyecto: Some("proyecto".into()), cwd: "/m".into(), titulo: None },
            // Consola suelta: ya está en las pestañas.
            PanelEstado { panel: 9, agente: TipoAgente::Consola, proyecto: None, cwd: "/c".into(), titulo: None },
        ];
        let v = otras_sesiones(&est);
        let r: Vec<_> = v.iter().map(|o| (o.nombre.as_str(), o.estado, o.agente, o.panel)).collect();
        assert_eq!(
            r,
            [
                ("dos", EstadoProyecto::Necesita, TipoAgente::Claude, Some(5)),
                ("revision", EstadoProyecto::Trabajando, TipoAgente::Claude, None),
                ("tarea x", EstadoProyecto::Quieta, TipoAgente::Codex, Some(7)),
            ]
        );
        assert_eq!(v[1].modelo.as_deref(), Some("claude-opus-4-5"));
        // Sin ninguna, no hay nada que enseñar (el encabezado no aparece).
        assert!(otras_sesiones(&estado(vec![])).is_empty());
    }

    #[test]
    fn el_modelo_guarda_la_agrupacion() {
        let mut est = estado(vec![viva("Uno", Actividad::Quieta, 1), espacio("Dos")]);
        est.sin_espacio.push(sesion(Actividad::Quieta));
        let mut m = Modelo::default();
        assert!(m.recibir(&serde_json::to_vec(&est).unwrap()));
        assert_eq!((m.grupos.arriba.len(), m.grupos.cerradas.len(), m.otras.len()), (1, 1, 1));
    }


    #[test]
    fn etiquetas_de_modelo() {
        let e = |m: &str| etiqueta_modelo(Some(m)).map(|x| (x.texto, x.tipo));
        assert_eq!(e("claude-opus-4-5-20251101"), Some(("Opus", TipoModelo::Opus)));
        assert_eq!(e("Sonnet 4.5"), Some(("Sonnet", TipoModelo::Sonnet)));
        assert_eq!(e("claude-haiku-4-5"), Some(("Haiku", TipoModelo::Haiku)));
        assert_eq!(e("Fable 1"), Some(("Fable", TipoModelo::Otro)));
        assert_eq!(e("OPUS"), Some(("Opus", TipoModelo::Opus)), "sin distinguir mayúsculas");
        assert_eq!(e("gpt-5"), None, "un modelo desconocido no pone etiqueta");
        assert_eq!(e(""), None);
        assert_eq!(etiqueta_modelo(None), None);
    }

    #[test]
    fn la_fila_lleva_agente_modelo_y_sesiones() {
        use dak_proto::{PanelEstado, TipoAgente};
        let mut e = espacio("Proyecto");
        let mut quieta = sesion(Actividad::Quieta);
        quieta.session_id = "q".into();
        quieta.modelo = Some("claude-haiku-4-5".into());
        quieta.ultima_actividad = 99;
        let mut espera = sesion(Actividad::EsperandoRespuesta);
        espera.session_id = "e".into();
        espera.modelo = Some("claude-opus-4-5".into());
        espera.panel = Some(3);
        e.sesiones = vec![quieta, espera];
        let mut est = estado(vec![e, espacio("Sola")]);
        // Sin dato del panel, una sesión del demonio es de Claude.
        let f = filas_tz(&est, 0);
        assert_eq!((f[0].agente, f[0].modelo.as_deref()), (Some(TipoAgente::Claude), Some("claude-opus-4-5")), "manda la que te espera");
        assert_eq!(f[0].session_ids, ["e", "q"]);
        assert_eq!((f[1].agente, f[1].modelo.clone(), f[1].session_ids.len()), (None, None, 0));
        // Si el panel corre otro agente, ese.
        est.paneles = vec![PanelEstado { panel: 3, agente: TipoAgente::Codex, proyecto: None, cwd: String::new(), titulo: None }];
        assert_eq!(filas_tz(&est, 0)[0].agente, Some(TipoAgente::Codex));
    }

    #[test]
    fn info_de_cada_panel() {
        use dak_proto::{PanelEstado, TipoAgente};
        let mut e = espacio("Proyecto");
        let mut s = sesion(Actividad::Trabajando);
        s.session_id = "s".into();
        s.panel = Some(4);
        s.modelo = Some("claude-sonnet-4-5".into());
        e.sesiones.push(s);
        let mut est = estado(vec![e]);
        est.paneles = vec![
            PanelEstado { panel: 7, agente: TipoAgente::Gemini, proyecto: None, cwd: String::new(), titulo: None },
            PanelEstado { panel: 9, agente: TipoAgente::Consola, proyecto: Some("m".into()), cwd: String::new(), titulo: None },
        ];
        let mut m = Modelo::default();
        m.recibir(&serde_json::to_vec(&est).unwrap());
        let i = m.info_panel(4).unwrap();
        assert_eq!((i.agente, i.modelo.as_deref(), i.session_id.as_deref()), (TipoAgente::Claude, Some("claude-sonnet-4-5"), Some("s")));
        let i = m.info_panel(7).unwrap();
        assert_eq!((i.agente, i.modelo.clone(), i.session_id.clone()), (TipoAgente::Gemini, None, None));
        assert!(m.info_panel(9).is_none(), "una consola no es un agente");
        assert!(m.info_panel(1).is_none());
    }

    #[test]
    fn recien_terminadas_son_las_que_pasan_de_trabajar_a_quieta() {
        let con = |id: &str, a: Actividad| {
            let mut e = espacio("M");
            let mut s = sesion(a);
            s.session_id = id.into();
            e.sesiones.push(s);
            e
        };
        let mut m = Modelo::default();
        m.recibir(&serde_json::to_vec(&estado(vec![con("a", Actividad::Trabajando)])).unwrap());
        assert!(m.recien_terminadas.is_empty(), "la primera vez no hay con qué comparar");
        // Trabajando -> Quieta: terminó.
        m.recibir(&serde_json::to_vec(&estado(vec![con("a", Actividad::Quieta)])).unwrap());
        assert_eq!(m.recien_terminadas, ["a"]);
        // Quieta -> Quieta con otro cambio: ya no.
        let mut est = estado(vec![con("a", Actividad::Quieta)]);
        est.espacios[0].sesiones[0].costo_usd = Some(1.0);
        m.recibir(&serde_json::to_vec(&est).unwrap());
        assert!(m.recien_terminadas.is_empty());
        // Trabajando -> te espera: pide atención (ámbar), no «terminó».
        m.recibir(&serde_json::to_vec(&estado(vec![con("b", Actividad::Trabajando)])).unwrap());
        m.recibir(&serde_json::to_vec(&estado(vec![con("b", Actividad::EsperandoRespuesta)])).unwrap());
        assert!(m.recien_terminadas.is_empty());
        // La sesión desaparece mientras trabajaba: tampoco.
        m.recibir(&serde_json::to_vec(&estado(vec![con("c", Actividad::Trabajando)])).unwrap());
        m.recibir(&serde_json::to_vec(&estado(vec![])).unwrap());
        assert!(m.recien_terminadas.is_empty());
    }

    #[test]
    fn la_animacion_solo_existe_con_algo_trabajando_a_la_vista() {
        let mut m = Modelo::default();
        assert!(!m.hay_trabajando_visible(true, &[]));
        // Un proyecto con una sesión trabajando se ve en la barra lateral.
        let mut e = espacio("M");
        let mut s = sesion(Actividad::Trabajando);
        s.panel = Some(4);
        e.sesiones.push(s);
        let mut est = estado(vec![e, viva("Q", Actividad::Quieta, 1)]);
        m.recibir(&serde_json::to_vec(&est).unwrap());
        assert!(m.hay_trabajando_visible(true, &[]));
        // Sin barra lateral, solo cuenta si su panel está en una pestaña.
        assert!(!m.hay_trabajando_visible(false, &[]));
        assert!(!m.hay_trabajando_visible(false, &[9]));
        assert!(m.hay_trabajando_visible(false, &[9, 4]));
        // Quietas: nada que animar.
        est.espacios[0].sesiones[0].actividad = Actividad::Quieta;
        m.recibir(&serde_json::to_vec(&est).unwrap());
        assert!(!m.hay_trabajando_visible(true, &[4]));
        // Una «otra sesión» que trabaja también.
        est.sin_espacio.push(sesion(Actividad::Trabajando));
        m.recibir(&serde_json::to_vec(&est).unwrap());
        assert!(m.hay_trabajando_visible(true, &[]));
        assert!(!m.hay_trabajando_visible(false, &[]));
    }

    #[test]
    fn proyecto_lista_los_paneles_de_sus_sesiones() {
        let mut e = espacio("Cobalto");
        let mut s = sesion(Actividad::Quieta);
        s.panel = Some(7);
        e.sesiones.push(s);
        assert_eq!(filas_tz(&estado(vec![e]), 0)[0].paneles, vec![7]);
    }

    #[test]
    fn franja_formato() {
        let mut s = sesion(Actividad::Trabajando);
        s.contexto_pct = Some(62.0);
        s.costo_usd = Some(4.1);
        // 2026-11-24 17:40 UTC (martes) y lunes 2026-11-30 09:00 UTC.
        s.limite_5h = Some(Limite { usado_pct: 38.0, reinicia: 1_795_542_000 });
        s.limite_7d = Some(Limite { usado_pct: 12.0, reinicia: 1_796_029_200 });
        s.skills = vec!["planificar".into(), "brainstorming".into()];
        s.subagentes_activos = 2;
        let f = franja_tz(&s, 0);
        assert_eq!(f.contexto, Some(Barra { pct: 62.0, alto: false, texto: "62 %".into() }));
        assert_eq!(f.gasto.as_deref(), Some("≈$4,10"));
        let p5 = f.plan_5h.unwrap();
        assert_eq!((p5.barra.texto.as_str(), p5.reinicio.as_deref()), ("38 %", Some("reinicia 17:40")));
        let p7 = f.plan_7d.unwrap();
        assert_eq!((p7.barra.texto.as_str(), p7.reinicio.as_deref()), ("12 %", Some("reinicia lun 09:00")));
        let chips: Vec<_> = f.chips.iter().map(|c| (c.texto.as_str(), c.subagente)).collect();
        assert_eq!(chips, [("planificar", false), ("brainstorming", false), ("2 subagentes", true)]);
        assert_eq!(f.alerta, None);
    }

    #[test]
    fn contexto_muestra_porcentaje_y_tokens() {
        let mut s = sesion(Actividad::Quieta);
        s.contexto_pct = Some(16.0);
        s.contexto_tokens = Some(160_000);
        assert_eq!(franja_tz(&s, 0).contexto.unwrap().texto, "16 % \u{b7} 160 k");
        s.contexto_tokens = Some(159_600);
        assert_eq!(franja_tz(&s, 0).contexto.unwrap().texto, "16 % \u{b7} 160 k", "k redondeado");
        s.contexto_tokens = Some(900);
        assert_eq!(franja_tz(&s, 0).contexto.unwrap().texto, "16 % \u{b7} 900");
        s.contexto_tokens = None;
        assert_eq!(franja_tz(&s, 0).contexto.unwrap().texto, "16 %", "sin tokens, solo el porcentaje");
        // La barra no cambia por los tokens.
        s.contexto_tokens = Some(160_000);
        let b = franja_tz(&s, 0).contexto.unwrap();
        assert_eq!((b.pct, b.alto), (16.0, false));
    }

    #[test]
    fn la_alerta_dice_la_razon() {
        use dak_proto::MotivoAlerta;
        let mut s = sesion(Actividad::Quieta);
        s.alerta_cara = true;
        s.contexto_pct = Some(16.0);
        s.contexto_tokens = Some(160_000);
        s.alerta_motivo = Some(dak_proto::MotivoAlerta::Tokens);
        assert_eq!(franja_tz(&s, 0).alerta.as_deref(), Some("160 k tokens: cada mensaje relee todo \u{b7} abre una nueva"));
        s.contexto_pct = Some(62.4);
        s.alerta_motivo = Some(MotivoAlerta::Pct);
        assert_eq!(franja_tz(&s, 0).alerta.as_deref(), Some("contexto al 62 % \u{b7} abre una nueva"));
        // Un demonio que no dice el motivo: el texto de siempre, sin inventar una razón.
        s.alerta_motivo = None;
        assert_eq!(franja_tz(&s, 0).alerta.as_deref(), Some("Conversaci\u{f3}n larga: abre una nueva"));
        s.alerta_cara = false;
        assert_eq!(franja_tz(&s, 0).alerta, None);
    }

    #[test]
    fn franja_zona_horaria_y_umbral() {
        let mut s = sesion(Actividad::Quieta);
        s.contexto_pct = Some(91.0);
        s.costo_usd = Some(11.6);
        s.alerta_cara = true;
        s.subagentes_activos = 1;
        s.limite_5h = Some(Limite { usado_pct: 81.0, reinicia: 1_795_542_000 });
        let f = franja_tz(&s, -120);
        assert!(f.contexto.as_ref().unwrap().alto);
        assert_eq!(f.gasto.as_deref(), Some("≈$11,60"));
        assert!(f.plan_5h.as_ref().unwrap().barra.alto);
        assert_eq!(f.plan_5h.unwrap().reinicio.as_deref(), Some("reinicia 15:40"));
        assert_eq!(f.chips[0].texto, "1 subagente");
        assert_eq!(f.alerta.as_deref(), Some("Conversación larga: abre una nueva"));
    }

    #[test]
    fn franja_muestra_la_memoria() {
        use dak_proto::MemoriaSesion;
        let mut s = sesion(Actividad::Quieta);
        s.memoria = Some(MemoriaSesion { total_mb: 412.4, procesos: vec![] });
        assert_eq!(franja_tz(&s, 0).memoria.as_deref(), Some("mem ≈412 MB"));
        s.memoria = Some(MemoriaSesion { total_mb: 1536.0, procesos: vec![] });
        assert_eq!(franja_tz(&s, 0).memoria.as_deref(), Some("mem ≈1,5 GB"));
        s.memoria = None;
        assert_eq!(franja_tz(&s, 0).memoria, None);
    }

    fn franja_llena() -> Franja {
        use dak_proto::MemoriaSesion;
        let mut s = sesion(Actividad::Quieta);
        s.contexto_pct = Some(62.0);
        s.costo_usd = Some(4.1);
        s.limite_5h = Some(Limite { usado_pct: 38.0, reinicia: 1_795_542_000 });
        s.limite_7d = Some(Limite { usado_pct: 12.0, reinicia: 1_796_029_200 });
        s.skills = vec!["planificar".into(), "brainstorming".into()];
        s.subagentes_activos = 2;
        s.alerta_cara = true;
        s.memoria = Some(MemoriaSesion { total_mb: 583.0, procesos: vec![] });
        franja_tz(&s, 0)
    }

    #[test]
    fn la_franja_se_adapta_al_ancho_por_prioridad() {
        let f = franja_llena();
        let completa = Disposicion { reinicios: true, chips: true, memoria: true, motivo: true };
        assert_eq!(disposicion(&f, 2000.0), completa);
        // Al estrechar: primero las horas, luego los chips, luego la memoria y por último el motivo de la
        // alerta. El plan de 7 d no se quita (apilado no cuesta ancho) ni se acorta «Conversación larga».
        let mut anterior = completa;
        let mut orden = Vec::new();
        let mut w = 2000.0;
        while w > 100.0 {
            let d = disposicion(&f, w);
            for (nombre, antes, ahora) in [
                ("reinicios", anterior.reinicios, d.reinicios),
                ("chips", anterior.chips, d.chips),
                ("memoria", anterior.memoria, d.memoria),
                ("motivo", anterior.motivo, d.motivo),
            ] {
                assert!(!(ahora && !antes), "{nombre} reaparece al estrechar a {w}");
                if antes && !ahora {
                    orden.push(nombre);
                }
            }
            anterior = d;
            w -= 5.0;
        }
        assert_eq!(orden, ["reinicios", "chips", "memoria", "motivo"]);
    }

    #[test]
    fn la_franja_con_el_panel_de_flujo_abierto_no_corta_la_alerta() {
        // Ventana de 1550 px (el diseño: 1550 x 850 ), lateral 264 y flujo 320 -> panel de ~966 px
        // (el caso de la captura: con todo no cabia y la alerta salia cortada).
        let f = franja_llena();
        let ancho = 1550.0 - crate::tema::LATERAL_ANCHO - crate::tema::FLUJO_ANCHO;
        let d = disposicion(&f, ancho);
        assert!(ancho_total(&f, &d) <= ancho, "{d:?}");
        assert!(!d.reinicios, "{d:?}");
        // Cualquier ancho razonable: o todo cabe o se ha quitado todo lo quitable; la etiqueta de la alerta
        // («Conversación larga» y su botón) nunca se acorta.
        let minima = Disposicion { reinicios: false, chips: false, memoria: false, motivo: false };
        for w in [300.0, 400.0, 500.0, 700.0, ancho] {
            let d = disposicion(&f, w);
            assert!(ancho_total(&f, &d) <= w.max(ancho_total(&f, &minima)), "{w}: {d:?}");
        }
        assert_eq!(disposicion(&f, 300.0), minima);
        // Con el flujo abierto (975 px) hay sitio para la etiqueta completa y el motivo se queda fuera.
        assert!(!disposicion(&f, 975.0).motivo || ancho_total(&f, &disposicion(&f, 975.0)) <= 975.0);
    }

    #[test]
    fn la_franja_lleva_la_etiqueta_del_modelo() {
        let mut s = sesion(Actividad::Quieta);
        s.modelo = Some("claude-opus-4-5".into());
        let f = franja_tz(&s, 0);
        assert_eq!(f.modelo.map(|m| (m.texto, m.tipo)), Some(("Opus", TipoModelo::Opus)));
        // Cabe aunque sea lo único que hay, y ocupa sitio al calcular qué cabe.
        assert_ne!(f, Franja::default());
        let sin = Franja { modelo: None, ..franja_llena() };
        let con = Franja { modelo: f.modelo, ..franja_llena() };
        let d = Disposicion { reinicios: true, chips: true, memoria: true, motivo: true };
        assert!(ancho_total(&con, &d) > ancho_total(&sin, &d));
        s.modelo = Some("desconocido".into());
        assert_eq!(franja_tz(&s, 0), Franja::default());
    }

    #[test]
    fn franja_sin_datos_queda_vacia() {
        assert_eq!(franja_tz(&sesion(Actividad::Desconocida), 0), Franja::default());
    }

    #[test]
    fn estado_de_sesion() {
        assert_eq!(estado_sesion(&sesion(Actividad::EsperandoRespuesta)), EstadoProyecto::Necesita);
        assert_eq!(estado_sesion(&sesion(Actividad::Trabajando)), EstadoProyecto::Trabajando);
        assert_eq!(estado_sesion(&sesion(Actividad::Quieta)), EstadoProyecto::Quieta);
    }

    #[test]
    fn sesion_de_panel_elige_la_mas_reciente() {
        let mut a = sesion(Actividad::Quieta);
        a.panel = Some(3);
        a.session_id = "a".into();
        a.ultima_actividad = 10;
        let mut b = a.clone();
        b.session_id = "b".into();
        b.ultima_actividad = 20;
        let mut e = espacio("X");
        e.sesiones = vec![a, b];
        let mut est = estado(vec![e]);
        let mut c = sesion(Actividad::Quieta);
        c.panel = Some(9);
        c.session_id = "c".into();
        est.sin_espacio.push(c);
        assert_eq!(sesion_de_panel(&est, 3).unwrap().session_id, "b");
        assert_eq!(sesion_de_panel(&est, 9).unwrap().session_id, "c");
        assert!(sesion_de_panel(&est, 1).is_none());
    }

    #[test]
    fn barra_estado_oculta_sin_datos() {
        let mut e = estado(vec![]);
        e.fuentes = vec![
            SaludFuente { fuente: Fuente::Hooks, estado: EstadoFuente::Ok, detalle: None },
            SaludFuente { fuente: Fuente::Telemetria, estado: EstadoFuente::SinDatos, detalle: None },
        ];
        assert_eq!(estado_barra(&e, 61.4), vec!["Dak 61 MB".to_string()]);
        assert!(estado_barra(&e, 0.0).is_empty());
    }

    #[test]
    fn barra_estado_muestra_fuentes_con_problema() {
        let mut e = estado(vec![]);
        e.fuentes = vec![
            SaludFuente { fuente: Fuente::Telemetria, estado: EstadoFuente::FormatoCambio, detalle: None },
            SaludFuente { fuente: Fuente::Espacios, estado: EstadoFuente::Error, detalle: None },
        ];
        assert_eq!(
            estado_barra(&e, 61.0),
            vec!["telemetría: formato cambiado".to_string(), "espacios: error".to_string(), "Dak 61 MB".to_string()]
        );
    }

    #[test]
    fn barra_estado_nombra_la_fuente_pedidos() {
        let mut e = estado(vec![]);
        e.fuentes = vec![SaludFuente { fuente: Fuente::Pedidos, estado: EstadoFuente::FormatoCambio, detalle: None }];
        assert_eq!(estado_barra(&e, 61.0), vec!["pedidos: formato cambiado".to_string(), "Dak 61 MB".to_string()]);
    }

    #[test]
    fn retomar_fallo_pasajero_y_cambio_de_formato_se_dicen_distinto() {
        let mut e = estado(vec![]);
        e.fuentes = vec![SaludFuente { fuente: Fuente::Retomar, estado: EstadoFuente::Error, detalle: None }];
        assert_eq!(estado_barra(&e, 0.0), vec!["retomar: no disponible ahora".to_string()]);
        e.fuentes[0].estado = EstadoFuente::FormatoCambio;
        assert_eq!(estado_barra(&e, 0.0), vec!["retomar: formato cambiado".to_string()]);
        e.fuentes[0].estado = EstadoFuente::Ok;
        assert!(estado_barra(&e, 0.0).is_empty(), "se limpia al siguiente éxito");
    }

    #[test]
    fn barra_estado_equipos_sin_datos_no_se_muestra() {
        let mut e = estado(vec![]);
        e.fuentes = vec![SaludFuente { fuente: Fuente::Equipos, estado: EstadoFuente::SinDatos, detalle: None }];
        assert!(estado_barra(&e, 0.0).is_empty());
        e.fuentes[0].estado = EstadoFuente::FormatoCambio;
        assert_eq!(estado_barra(&e, 0.0), vec!["equipos: formato cambiado".to_string()]);
    }

    #[test]
    fn pie_cuenta_las_proyectos_que_te_necesitan() {
        let mut a = espacio("A");
        a.esperando = 1; // las tarjetas no cuentan
        a.sesiones.push(sesion(Actividad::Quieta));
        let mut b = espacio("B");
        b.sesiones.push(sesion(Actividad::EsperandoRespuesta));
        let mut c = espacio("C");
        c.sesiones.push(sesion(Actividad::EsperandoRespuesta));
        let (izq, der) = pie_lateral(&estado(vec![a, b, c]));
        assert_eq!(izq, "2 te esperan ya");
        assert!(der.starts_with("actualizado "), "{der}");
    }

    #[test]
    fn el_modelo_no_recalcula_si_el_estado_no_cambio() {
        let mut e = espacio("Cobalto");
        let mut s = sesion(Actividad::Trabajando);
        s.panel = Some(4);
        s.costo_usd = Some(4.1);
        e.sesiones.push(s);
        let mut est = estado(vec![e]);
        let mut m = Modelo::default();
        assert!(m.recibir(&serde_json::to_vec(&est).unwrap()));
        assert_eq!(m.franja(4).unwrap().gasto.as_deref(), Some("≈$4,10"));
        assert_eq!(m.estado_panel(4), Some(EstadoProyecto::Trabajando));
        assert_eq!(m.filas.len(), 1);
        assert!(m.franja(5).is_none());
        // Mismo contenido con otra sello de tiempo: nada que repintar.
        est.generado += 1000;
        assert!(!m.recibir(&serde_json::to_vec(&est).unwrap()));
        // Cambia el gasto: sí.
        est.espacios[0].sesiones[0].costo_usd = Some(5.0);
        assert!(m.recibir(&serde_json::to_vec(&est).unwrap()));
        assert_eq!(m.franja(4).unwrap().gasto.as_deref(), Some("≈$5,00"));
        // JSON ilegible: se ignora y se conserva lo anterior.
        assert!(!m.recibir(b"{no es json"));
        assert_eq!(m.filas.len(), 1);
    }

    #[test]
    fn la_pestana_muestra_el_estado_mas_urgente() {
        use EstadoProyecto::*;
        assert_eq!(mas_urgente([Quieta, Trabajando]), Some(Trabajando));
        assert_eq!(mas_urgente([Quieta, Necesita, Trabajando]), Some(Necesita));
        assert_eq!(mas_urgente([]), None);
    }

    // ---- Barra lateral: secciones, fijadas, busqueda ----

    fn con_aviso(nombre: &str, nivel: NivelAviso) -> Espacio {
        let mut e = espacio(nombre);
        e.avisos.push(Aviso { texto: "x".into(), nivel, fecha: None });
        e
    }

    fn con_pedido(nombre: &str) -> Espacio {
        let mut e = espacio(nombre);
        e.pedidos.push(pedido("1", "Granito", "x", Some(1)));
        e
    }

    fn mundo() -> (Vec<FilaProyecto>, Agrupacion) {
        let est = estado(vec![
            viva("Aurora", Actividad::Trabajando, 100),
            viva("Brisa", Actividad::EsperandoRespuesta, 50),
            viva("Faro", Actividad::Quieta, 20),
            con_aviso("Delta", NivelAviso::Urgente),
            con_pedido("Ébano"),
            espacio("Gris"),
            espacio("Hielo"),
        ]);
        let f = filas_tz(&est, 0);
        let g = agrupar(&f);
        (f, g)
    }

    #[test]
    fn las_secciones_separan_activas_atencion_y_cerradas() {
        let (f, g) = mundo();
        let s = secciones(&f, &[], &g, &[], "");
        assert_eq!(nombres(&f, &s.activas), ["Brisa", "Aurora", "Faro"]);
        assert_eq!(nombres(&f, &s.atencion), ["Delta", "Ébano"], "las cerradas con aviso o pedido se ven fuera del pliegue");
        assert_eq!(nombres(&f, &s.cerradas), ["Gris", "Hielo"]);
        assert_eq!(s.total_cerradas(), 4, "el encabezado cuenta todas las cerradas");
    }

    #[test]
    fn las_fijadas_van_primero_dentro_de_su_grupo() {
        let (f, g) = mundo();
        let fijadas = ["faro".to_string(), "hielo".to_string(), "\u{e9}bano".to_string()];
        let s = secciones(&f, &[], &g, &fijadas, "");
        assert_eq!(nombres(&f, &s.activas), ["Faro", "Brisa", "Aurora"], "la fijada sube sin saltarse su grupo");
        assert_eq!(nombres(&f, &s.atencion), ["Ébano", "Delta"]);
        assert_eq!(nombres(&f, &s.cerradas), ["Hielo", "Gris"]);
        // Dos fijadas conservan el orden normal entre ellas.
        let s = secciones(&f, &[], &g, &["faro".to_string(), "aurora".to_string()], "");
        assert_eq!(nombres(&f, &s.activas), ["Aurora", "Faro", "Brisa"]);
    }

    #[test]
    fn la_busqueda_filtra_por_nombre_sin_mayusculas_ni_acentos() {
        let (f, g) = mundo();
        let s = secciones(&f, &[], &g, &[], "EBANO");
        assert_eq!(nombres(&f, &s.atencion), ["Ébano"]);
        assert!(s.activas.is_empty() && s.cerradas.is_empty());
        let s = secciones(&f, &[], &g, &[], "  a ");
        // «a» (sin espacios sobrantes) esta en Aurora, Brisa, Faro, Delta y Ébano pero no en Gris ni Hielo.
        assert_eq!(nombres(&f, &s.activas), ["Brisa", "Aurora", "Faro"]);
        assert_eq!(nombres(&f, &s.atencion), ["Delta", "Ébano"]);
        assert!(s.cerradas.is_empty());
        let s = secciones(&f, &[], &g, &[], "zzz");
        assert!(s.activas.is_empty() && s.atencion.is_empty() && s.cerradas.is_empty());
        // Una consulta vacia o de solo espacios no filtra.
        assert_eq!(secciones(&f, &[], &g, &[], "   ").activas.len(), 3);
    }

    #[test]
    fn buscar_tambien_filtra_otras_sesiones() {
        let (f, g) = mundo();
        let otras = vec![
            OtraSesion { nombre: "pruebas-api".into(), estado: EstadoProyecto::Trabajando, agente: TipoAgente::Codex, modelo: None, panel: None, actividad: 0, session_id: None },
            OtraSesion { nombre: "borrador-web".into(), estado: EstadoProyecto::Quieta, agente: TipoAgente::Gemini, modelo: None, panel: None, actividad: 0, session_id: None },
        ];
        assert_eq!(secciones(&f, &otras, &g, &[], "").otras, [0, 1]);
        assert_eq!(secciones(&f, &otras, &g, &[], "BORR").otras, [1]);
    }

    #[test]
    fn el_resumen_de_cerradas_cuenta_avisos_y_pedidos() {
        let (f, g) = mundo();
        let s = secciones(&f, &[], &g, &[], "");
        let r = resumen_cerradas(&f, &s.atencion);
        assert_eq!(r, ResumenCerradas { avisos: 1, pedidos: 1 });
        assert_eq!(r.textos(), ["1 aviso", "1 pedido"]);
        assert_eq!(ResumenCerradas { avisos: 2, pedidos: 0 }.textos(), ["2 avisos"]);
        assert_eq!(ResumenCerradas { avisos: 0, pedidos: 3 }.textos(), ["3 pedidos"]);
        assert!(ResumenCerradas::default().textos().is_empty());
        // Un aviso solo informativo no cuenta como aviso.
        let est = estado(vec![con_aviso("Info", NivelAviso::Info), con_aviso("Urge", NivelAviso::Atencion)]);
        let f = filas_tz(&est, 0);
        let todas: Vec<usize> = (0..f.len()).collect();
        assert_eq!(resumen_cerradas(&f, &todas).avisos, 1);
    }

    #[test]
    fn otras_sesiones_muestran_el_modelo_o_si_no_el_agente() {
        let o = |agente, modelo: Option<&str>| OtraSesion { nombre: "x".into(), estado: EstadoProyecto::Quieta, agente, modelo: modelo.map(String::from), panel: None, actividad: 0, session_id: None };
        let t = etiqueta_otra(&o(TipoAgente::Claude, Some("claude-sonnet-4-5")));
        assert_eq!((t.texto, t.tipo), ("Sonnet", Some(TipoModelo::Sonnet)));
        // Sin modelo conocido: el nombre del agente, sin tono de modelo.
        assert_eq!(etiqueta_otra(&o(TipoAgente::Codex, None)).texto, "Codex");
        assert_eq!(etiqueta_otra(&o(TipoAgente::Gemini, None)).texto, "Gemini");
        assert_eq!(etiqueta_otra(&o(TipoAgente::Consola, None)).texto, "Consola");
        assert_eq!(etiqueta_otra(&o(TipoAgente::Claude, None)).texto, "Claude");
        assert_eq!(etiqueta_otra(&o(TipoAgente::Codex, None)).tipo, None);
        // Un modelo que no es de Claude (p. ej. de Codex) no se inventa: cae al agente.
        assert_eq!(etiqueta_otra(&o(TipoAgente::Codex, Some("gpt-5"))).texto, "Codex");
    }

    #[test]
    fn plegar_texto_quita_acentos_y_mayusculas() {
        assert_eq!(plegar("ÉBANO Ñandú"), "ebano nandu");
        assert_eq!(plegar("Café"), "cafe");
    }

    #[test]
    fn la_alerta_se_parte_en_titulo_y_motivo() {
        assert_eq!(alerta_partes("contexto al 62 % \u{b7} abre una nueva"), ("Conversaci\u{f3}n larga".to_string(), Some("contexto al 62 %".to_string())));
        assert_eq!(
            alerta_partes("160 k tokens: cada mensaje relee todo \u{b7} abre una nueva"),
            ("Conversaci\u{f3}n larga".to_string(), Some("160 k tokens: cada mensaje relee todo".to_string()))
        );
        assert_eq!(alerta_partes("Conversaci\u{f3}n larga: abre una nueva"), ("Conversaci\u{f3}n larga".to_string(), None));
        // El triangulo de aviso de versiones anteriores no pasa al texto.
        assert_eq!(alerta_partes("\u{26a0} contexto al 90 % \u{b7} abre una nueva").1.as_deref(), Some("contexto al 90 %"));
    }

    #[test]
    fn los_dos_planes_comparten_columna_y_la_franja_es_mas_estrecha() {
        // En el diseño los planes de 5 h y 7 d van apilados (una sola columna), con barras de 64 px.
        let f = franja_llena();
        let d = Disposicion { reinicios: true, chips: true, memoria: true, motivo: true };
        let sin_7d = Franja { plan_7d: None, ..f.clone() };
        // Apilado, el plan de 7 d no suma una columna (unos 160 px): como mucho ensancha la del de 5 h.
        assert!(ancho_total(&f, &d) - ancho_total(&sin_7d, &d) < 40.0, "{} frente a {}", ancho_total(&f, &d), ancho_total(&sin_7d, &d));
        // Con la alerta, el motivo es lo primero que sobra; la etiqueta y el boton siempre van.
        let con = Franja { alerta: Some("contexto al 62 % \u{b7} abre una nueva".into()), ..f.clone() };
        assert!(ancho_alerta(&con, true) > ancho_alerta(&con, false));
        assert!(ancho_alerta(&f, false) >= 67.0 + ("Conversaci\u{f3}n larga".chars().count() + "Abrir nueva".chars().count()) as f32 * 6.8 - 0.1);
        assert_eq!(crate::tema::FRANJA_ALTO, 56.0);
        assert_eq!(crate::tema::LATERAL_ANCHO, 272.0);
    }

    #[test]
    fn otras_sesiones_usan_el_titulo_del_panel_y_distinguen_las_repetidas() {
        let base = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let t = |v: &[Option<&str>]| v.iter().map(|x| x.map(String::from)).collect::<Vec<_>>();
        // El titulo del panel manda sobre la carpeta; el titulo por defecto («Terminal») o vacio no cuenta.
        assert_eq!(
            nombres_de_otras(&base(&["home", "home", "api"]), &t(&[Some("pruebas-api"), Some("Terminal"), Some("  ")]), &[Some(4), Some(5), None]),
            ["pruebas-api", "home", "api"]
        );
        // Dos con el mismo nombre: se anade el numero de pestana (desde 1).
        assert_eq!(nombres_de_otras(&base(&["home", "home", "otro"]), &t(&[None, None, None]), &[Some(4), Some(5), None]), ["home \u{b7} pesta\u{f1}a 5", "home \u{b7} pesta\u{f1}a 6", "otro"]);
        // Sin pestana en esta ventana, el orden entre las repetidas.
        assert_eq!(nombres_de_otras(&base(&["x", "x", "x"]), &t(&[None, None, None]), &[None, None, None]), ["x \u{b7} 1", "x \u{b7} 2", "x \u{b7} 3"]);
        // El titulo se sanea (controles, caracteres bidireccionales) y se acota a 80 caracteres.
        let n = nombres_de_otras(&base(&["a"]), &t(&[Some("ti\u{1b}[31mt\u{202e}ulo")]), &[None]);
        assert_eq!(n, ["ti [31mt ulo"]);
        let largo = "z".repeat(200);
        assert_eq!(nombres_de_otras(&base(&["a"]), &t(&[Some(&largo)]), &[None])[0].chars().count(), 80);
        assert!(nombres_de_otras(&[], &[], &[]).is_empty());
    }

    // ---- Origen de los proyectos y barra vacía ----

    fn con_origen(origen: dak_proto::OrigenProyectos, espacios: Vec<dak_proto::Espacio>) -> Modelo {
        let mut e = estado(espacios);
        e.interfaz.origen = origen;
        let mut m = Modelo::default();
        assert!(m.recibir(&serde_json::to_vec(&e).unwrap()));
        m
    }

    #[test]
    fn la_ayuda_de_barra_vacia_solo_sale_sin_proyectos_ni_fuente() {
        use dak_proto::OrigenProyectos::*;
        assert!(con_origen(Ninguno, vec![]).ayuda_vacia(false));
        assert!(!con_origen(Ninguno, vec![]).ayuda_vacia(true), "con una busqueda en marcha se dice «sin coincidencias»");
        assert!(!con_origen(Ninguno, vec![espacio("Aurora")]).ayuda_vacia(false), "hay un proyecto");
        // Con una orden externa o con proyectos de config, una lista vacia es otra cosa (aun no llegaron).
        assert!(!con_origen(Externo, vec![]).ayuda_vacia(false));
        assert!(!con_origen(Config, vec![]).ayuda_vacia(false));
        assert!(!Modelo::default().ayuda_vacia(false), "sin Estado todavia no se sabe");
    }

    #[test]
    fn el_aviso_de_que_falta_dak_instalar_sale_solo_sin_ajustes() {
        use dak_proto::OrigenProyectos::*;
        let con = |ajustes: bool| {
            let mut e = estado(vec![]);
            e.interfaz = dak_proto::Interfaz { origen: Ninguno, ajustes_instalados: ajustes, ..Default::default() };
            let mut m = Modelo::default();
            m.recibir(&serde_json::to_vec(&e).unwrap());
            m
        };
        assert!(con(false).falta_instalar());
        assert!(!con(true).falta_instalar());
        assert!(!Modelo::default().falta_instalar(), "sin Estado no se sabe");
        assert_eq!(AVISO_FALTA_INSTALAR, "Dak a\u{fa}n no recibe datos de Claude Code: ejecuta `dak instalar`");
    }

    #[test]
    fn la_interfaz_del_estado_se_expone() {
        use dak_proto::OrigenProyectos::*;
        let mut e = estado(vec![]);
        e.interfaz = dak_proto::Interfaz { nombre_grupo: "Obras".into(), origen: Externo, esperas: true, revision: true, ajustes_instalados: false };
        let mut m = Modelo::default();
        assert_eq!(m.interfaz(), dak_proto::Interfaz::default());
        m.recibir(&serde_json::to_vec(&e).unwrap());
        assert_eq!(m.interfaz().nombre_grupo, "Obras");
        assert!(m.interfaz().esperas && m.interfaz().revision);
        assert_eq!(m.interfaz().origen, Externo);
    }
}

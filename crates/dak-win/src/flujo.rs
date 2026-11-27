//! Panel de flujo de la sesión (sección 8 del diseño): cada mensaje del usuario es una tarjeta con lo que
//! provocó (herramientas, skills, subagentes, duración y costo); cada subagente dice su tarea, modelo
//! y estado, y al tocarlo enseña sus últimas acciones y su resultado. La vista modelo es pura (corre
//! en Linux); el pintado solo existe en Windows.

use crate::saneado::sanear;
use crate::vista_modelo::{etiqueta_modelo, EtiquetaModelo};
use dak_proto::{Actividad, ConteoHerramienta, EventoLinea, FlujoSesion, Sesion, TipoEvento};
use dak_trama::PedidoFlujo;
use std::collections::HashMap;

/// Lo que dice el panel cuando la sesión no tiene eventos.
pub const SIN_ACTIVIDAD: &str = "Sin actividad";

/// Un proceso del desglose de memoria (`412 MB`).
#[derive(Debug, Clone, PartialEq)]
pub struct FilaMem {
    pub nombre: String,
    pub texto: String,
    pub es_mcp: bool,
}

/// Equipo de agentes nativo de la sesión (solo lectura): nombre, miembros y el resumen de tareas.
#[derive(Debug, Clone, PartialEq)]
pub struct EquipoVista {
    pub nombre: String,
    pub miembros: Vec<String>,
    /// `3 abiertas · 5 hechas`.
    pub tareas: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Flujo {
    /// Sesión de la que sale (para recordar qué tarjetas están plegadas).
    pub sesion: String,
    /// Tarjetas de turno y filas de mensajes sin herramientas, la más reciente arriba.
    pub filas: Vec<Fila>,
    /// La sesión trabaja: sus subagentes vivos llevan el icono animado.
    pub trabajando: bool,
    pub skills: Vec<String>,
    /// Desglose de memoria, de mayor a menor; vacío si no se midió.
    pub memoria: Vec<FilaMem>,
    pub equipo: Option<EquipoVista>,
}

fn tareas_texto(abiertas: u32, hechas: u32, parcial: bool) -> String {
    let cota = if parcial { "\u{2265}" } else { "" };
    match (abiertas, hechas) {
        (0, 0) => "sin tareas".to_string(),
        (a, h) => format!("{cota}{a} {} \u{b7} {cota}{h} {}", if a == 1 { "abierta" } else { "abiertas" }, if h == 1 { "hecha" } else { "hechas" }),
    }
}

/// `45 s`, `1m 13s`, `2 h 5 m`.
pub fn duracion_formateada(ms: i64) -> String {
    let s = (ms / 1000).max(0);
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{}m {}s", s / 60, s % 60)
    } else {
        format!("{} h {} m", s / 3600, (s % 3600) / 60)
    }
}

fn costo(c: f64) -> String {
    format!("${c:.2}").replace('.', ",")
}

/// El flujo de una sesión, con la hora y la zona de ahora.
pub fn flujo(s: &Sesion) -> Flujo {
    let ahora_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    flujo_en(s, ahora_ms, crate::vista_modelo::tz_actual())
}

/// Igual, con el instante (ms desde epoch) y la zona horaria (minutos) que se indiquen.
pub fn flujo_en(s: &Sesion, ahora_ms: i64, tz_min: i32) -> Flujo {
    let filas = agrupar_turnos(s, ahora_ms, tz_min);
    let memoria = s
        .memoria
        .iter()
        .flat_map(|m| m.procesos.iter())
        .map(|p| FilaMem { nombre: p.nombre.clone(), texto: crate::vista_modelo::mb_texto(p.mb), es_mcp: p.es_mcp })
        .collect();
    // Todo texto que viene de fuera se sanea otra vez aquí (nombres de miembros).
    let equipo = s.equipo.as_ref().map(|e| EquipoVista {
        nombre: crate::saneado::sanear(&e.nombre, None),
        miembros: e.miembros.iter().map(|m| crate::saneado::sanear(m, None)).collect(),
        tareas: tareas_texto(e.tareas_abiertas, e.tareas_hechas, e.parcial),
    });
    Flujo { sesion: s.session_id.clone(), filas, trabajando: s.actividad == Actividad::Trabajando, skills: s.skills.clone(), memoria, equipo }
}

impl Flujo {
    /// Texto para cuando no hay nada que mostrar.
    pub fn mensaje_vacio(&self) -> Option<&'static str> {
        self.filas.is_empty().then_some(SIN_ACTIVIDAD)
    }
}

// ---------------------------------------------------------------------------------------------
// Turnos: cada mensaje del usuario es una tarjeta con lo que provocó. Todo puro; el pintado los toma hechos.
// ---------------------------------------------------------------------------------------------

/// Letras del pedido que caben en una tarjeta (dos renglones del panel).
const MAX_TITULO: usize = 80;
/// Letras de la tarea de un subagente y del resultado (dos renglones).
const MAX_DESCRIPCION: usize = 100;
const MAX_DETALLE: usize = 44;
/// Acciones de un subagente que se muestran al desplegarlo.
const ACCIONES_VISTAS: usize = 5;
/// Grupos de herramientas que se nombran en el resumen de un turno; el resto se cuenta.
const GRUPOS_VISIBLES: usize = 4;
/// Estados de plegado que se recuerdan (solo en memoria).
const MAX_PLEGADO: usize = 256;
/// Costo mínimo que se enseña (por debajo es ruido de redondeo).
const COSTO_MINIMO: f64 = 0.005;

/// Una línea de la lista: una tarjeta de turno o varios mensajes sin nada que contar.
#[derive(Debug, Clone, PartialEq)]
pub enum Fila {
    Turno(Turno),
    /// `n` mensajes seguidos sin herramientas, skills ni subagentes; `hora` la del más reciente.
    SinHerramientas { n: usize, hora: String },
}

impl Fila {
    /// El texto de una fila de mensajes sin herramientas.
    pub fn etiqueta(&self) -> Option<String> {
        match self {
            Fila::SinHerramientas { n: 1, .. } => Some("1 mensaje sin herramientas".to_string()),
            Fila::SinHerramientas { n, .. } => Some(format!("{n} mensajes sin herramientas")),
            Fila::Turno(_) => None,
        }
    }
}

/// Un mensaje del usuario y todo lo que pasó hasta el siguiente.
#[derive(Debug, Clone, PartialEq)]
pub struct Turno {
    /// Identifica el turno para recordar si está plegado (sesión y hora del pedido).
    pub clave: String,
    /// `«las primeras palabras»`, o `mensaje` si no se conocen.
    pub titulo: String,
    /// `08:20`, o `ahora` si es el turno en curso.
    pub hora: String,
    /// Plegado de origen: solo el más reciente empieza abierto.
    pub abierto: bool,
    pub en_curso: bool,
    /// `Bash ×3 · Editar ×2 · 1 skill`; vacío si no hubo nada.
    pub resumen: String,
    /// `trabajando · 40 s · $0,30`; vacío si no hay nada que decir.
    pub estado: String,
    pub subagentes: Vec<Sub>,
}

/// Un subagente dentro de un turno.
#[derive(Debug, Clone, PartialEq)]
pub struct Sub {
    pub clave: String,
    /// Nombre corto del tipo (sin el prefijo `plugin:`); `subagente` si no se conoce.
    pub nombre: String,
    pub modelo: Option<EtiquetaModelo>,
    pub corriendo: bool,
    pub duracion: Option<String>,
    pub costo: Option<String>,
    pub descripcion: Option<String>,
    /// Se cerró sin que llegara su `SubagentStop`.
    pub sin_cierre: bool,
    /// Lo que se ve al desplegarlo: sus últimas acciones y, si terminó, su resultado.
    pub detalle: Vec<Detalle>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Detalle {
    /// Cierra la rama (`└`); los demás llevan `├`.
    pub ultimo: bool,
    /// Lo que está haciendo ahora (la última acción de un subagente vivo).
    pub ahora: bool,
    pub texto: String,
}

/// Qué turnos y subagentes están desplegados, según lo que el usuario tocó; lo demás sigue el valor de origen.
#[derive(Debug, Default)]
pub struct Plegado {
    manual: HashMap<String, bool>,
}

impl Plegado {
    /// ¿Está abierto? Lo que se tocó a mano manda; si no, `de_origen`.
    pub fn abierto(&self, clave: &str, de_origen: bool) -> bool {
        self.manual.get(clave).copied().unwrap_or(de_origen)
    }

    /// Invierte lo que se ve ahora (`visible`: lo que se estaba mostrando).
    pub fn alternar(&mut self, clave: &str, visible: bool) {
        if self.manual.len() >= MAX_PLEGADO {
            self.manual.clear();
        }
        self.manual.insert(clave.to_string(), !visible);
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.manual.len()
    }
}

/// A qué sesión está suscrita la ventana (trama `SuscribirFlujo`) y el último detalle que llegó de ella.
/// La suscripción vale para una conexión: al reconectar se repite.
#[derive(Debug, Default)]
pub struct Suscripcion {
    actual: Option<String>,
    detalle: Option<FlujoSesion>,
}

impl Suscripcion {
    /// El pedido que hay que enviar a dakd, si lo que conviene ahora (la sesión del panel enfocado mientras
    /// el panel de flujo está abierto; si no, ninguna) no es lo que ya está pedido. Cambiar de sesión olvida
    /// el detalle anterior.
    pub fn pedir(&mut self, panel_abierto: bool, sesion: Option<&str>) -> Option<PedidoFlujo> {
        let deseada = if panel_abierto { sesion.map(String::from) } else { None };
        if deseada == self.actual {
            return None;
        }
        self.actual = deseada.clone();
        self.detalle = None;
        Some(PedidoFlujo { session_id: deseada })
    }

    /// Guarda el detalle que llega, solo si es de la sesión a la que se está suscrito (uno que llegó tarde,
    /// tras cambiar de panel, se descarta).
    pub fn recibir(&mut self, f: FlujoSesion) {
        if self.actual.as_deref() == Some(f.session_id.as_str()) {
            self.detalle = Some(f);
        }
    }

    /// La sesión con la línea detallada si el detalle es suyo; si no, tal cual (la ligera del `Estado`).
    pub fn aplicar(&self, s: &Sesion) -> Sesion {
        let mut r = s.clone();
        if let Some(d) = self.detalle.as_ref().filter(|d| d.session_id == s.session_id) {
            r.linea = d.linea.clone();
        }
        r
    }

    /// Nueva conexión: dakd no recuerda la suscripción anterior.
    pub fn al_conectar(&mut self) {
        *self = Suscripcion::default();
    }
}

/// Hora local `HH:MM` de un instante (ms desde epoch) con el desfase de la zona en minutos.
pub fn hora_local(ts_ms: i64, tz_min: i32) -> String {
    let dia = (ts_ms.div_euclid(1000) + i64::from(tz_min) * 60).rem_euclid(86_400);
    format!("{:02}:{:02}", dia / 3600, (dia % 3600) / 60)
}

/// Texto de una línea, saneado y con los espacios juntos (todo lo que llega de fuera pasa por aquí).
fn limpio(t: &str) -> String {
    sanear(t, None).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Recorta a `max` caracteres sin partir una palabra y con `…` al final; sin recorte si cabe.
pub fn recortar_palabras(t: &str, max: usize) -> String {
    let t = t.trim();
    if t.chars().count() <= max {
        return t.to_string();
    }
    let cabeza: Vec<char> = t.chars().take(max.saturating_sub(1)).collect();
    let en_limite = t.chars().nth(cabeza.len()).is_some_and(char::is_whitespace);
    let mut fin = cabeza.len();
    if !en_limite {
        if let Some(i) = cabeza.iter().rposition(|c| c.is_whitespace()) {
            fin = i;
        }
    }
    let cuerpo: String = cabeza[..fin].iter().collect();
    format!("{}\u{2026}", cuerpo.trim_end())
}

/// `plantillas:code-reviewer` -> `code-reviewer`; sin nada reconocible, `subagente`.
pub fn nombre_corto(tipo: &str) -> String {
    let limpio = limpio(tipo);
    let corto = limpio.rsplit(':').find(|p| !p.is_empty()).unwrap_or("");
    if corto.is_empty() { "subagente".to_string() } else { corto.to_string() }
}

/// Cómo se llama una herramienta en el panel (los nombres de Claude Code, en español).
fn nombre_herramienta(n: &str) -> String {
    let n = limpio(n);
    match n.as_str() {
        "Edit" | "MultiEdit" | "NotebookEdit" => "Editar".to_string(),
        "Write" => "Escribir".to_string(),
        "Read" | "NotebookRead" => "Leer".to_string(),
        "Grep" | "Glob" => "Buscar".to_string(),
        "WebFetch" | "WebSearch" => "Web".to_string(),
        "TodoWrite" => "Tareas".to_string(),
        _ => match n.strip_prefix("mcp__") {
            // `mcp__servidor__herramienta`: solo la herramienta.
            Some(r) => r.rsplit("__").next().filter(|x| !x.is_empty()).unwrap_or(r).to_string(),
            None => n,
        },
    }
}

/// Tipo de una ficha del resumen de un turno (decide su icono).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TipoFicha {
    Herramienta,
    Skill,
    /// `+2`: lo que no se nombra.
    Mas,
}

/// Parte `Bash ×3 · Editar ×2 · 1 skill` (ver `resumen_conteos`) en fichas, cada una con su tipo: las
/// herramientas y las skills llevan icono, el `+N` no. Vacío si no hubo nada.
pub fn fichas_resumen(resumen: &str) -> Vec<(String, TipoFicha)> {
    resumen
        .split(" \u{b7} ")
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| {
            let es_skill = p.strip_suffix(" skill").or_else(|| p.strip_suffix(" skills")).is_some_and(|n| n.parse::<u32>().is_ok());
            let tipo = if es_skill {
                TipoFicha::Skill
            } else if p.starts_with('+') && p[1..].parse::<u32>().is_ok() {
                TipoFicha::Mas
            } else {
                TipoFicha::Herramienta
            };
            (p.to_string(), tipo)
        })
        .collect()
}

/// `Bash ×3 · Editar ×2 · 1 skill`: lo más usado primero, hasta cuatro grupos y el resto contado.
pub fn resumen_conteos(herramientas: &[ConteoHerramienta], skills: u32) -> String {
    let mut grupos: Vec<(String, u32)> = Vec::new();
    for h in herramientas {
        let nombre = nombre_herramienta(&h.nombre);
        if nombre.is_empty() {
            continue;
        }
        match grupos.iter_mut().find(|(n, _)| *n == nombre) {
            Some((_, c)) => *c = c.saturating_add(h.n),
            None => grupos.push((nombre, h.n)),
        }
    }
    grupos.sort_by(|a, b| b.1.cmp(&a.1)); // estable: a igualdad, el orden en que aparecieron
    let resto = grupos.len().saturating_sub(GRUPOS_VISIBLES);
    let mut partes: Vec<String> =
        grupos.iter().take(GRUPOS_VISIBLES).map(|(n, c)| if *c > 1 { format!("{n} \u{d7}{c}") } else { n.clone() }).collect();
    match skills {
        0 => {}
        1 => partes.push("1 skill".to_string()),
        n => partes.push(format!("{n} skills")),
    }
    if resto > 0 {
        partes.push(format!("+{resto}"));
    }
    partes.join(" \u{b7} ")
}

fn costo_texto(c: f64) -> Option<String> {
    (c >= COSTO_MINIMO).then(|| costo(c))
}

fn modelo_de(e: &EventoLinea) -> Option<EtiquetaModelo> {
    etiqueta_modelo(e.modelo.as_deref())
}

/// Un subagente tal como lo ve el panel. `ahora_ms` pone la duración de los que siguen vivos.
fn sub(sesion: &Sesion, e: &EventoLinea, clave: String, ahora_ms: i64) -> Sub {
    let corriendo = e.fin_ms.is_none() && sesion.subagentes_activos > 0;
    let mut detalle: Vec<Detalle> = Vec::new();
    let desde = e.acciones.len().saturating_sub(ACCIONES_VISTAS);
    for a in &e.acciones[desde..] {
        let nombre = nombre_herramienta(&a.herramienta);
        // Sin repetir el nombre (Grep y Glob traen «buscar», que ya es como se llama).
        let detalle_a = a.texto.as_deref().map(limpio).filter(|t| !t.eq_ignore_ascii_case(&nombre)).unwrap_or_default();
        let texto = [nombre, detalle_a].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ");
        detalle.push(Detalle { ultimo: false, ahora: false, texto: recortar_palabras(&texto, MAX_DETALLE) });
    }
    let resultado = e.resultado.as_deref().map(limpio).filter(|r| !r.is_empty());
    match (corriendo, resultado) {
        (true, _) => {
            if let Some(u) = detalle.last_mut() {
                (u.ultimo, u.ahora) = (true, true);
            }
        }
        (false, Some(r)) => detalle.push(Detalle { ultimo: true, ahora: false, texto: format!("\u{ab}{}\u{bb}", recortar_palabras(&r, MAX_DESCRIPCION)) }),
        (false, None) => {
            if let Some(u) = detalle.last_mut() {
                u.ultimo = true;
            }
        }
    }
    let duracion = match (e.fin_ms, corriendo) {
        (Some(f), _) => Some(duracion_formateada(f - e.ts_ms)),
        (None, true) => Some(duracion_formateada(ahora_ms - e.ts_ms)),
        (None, false) => None,
    };
    Sub {
        clave,
        sin_cierre: e.sin_cierre,
        nombre: nombre_corto(e.etiqueta.as_deref().unwrap_or("")),
        modelo: modelo_de(e),
        corriendo,
        duracion,
        costo: e.costo_usd.and_then(costo_texto),
        descripcion: e.descripcion.as_deref().map(limpio).filter(|d| !d.is_empty()).map(|d| recortar_palabras(&d, MAX_DESCRIPCION)),
        detalle,
    }
}

/// Lo que ocurrió entre un pedido y el siguiente.
struct Corte<'a> {
    pedido: Option<&'a EventoLinea>,
    inicio_ms: i64,
    skills: u32,
    /// Cada subagente con su clave única.
    subs: Vec<(&'a EventoLinea, String)>,
}

impl Corte<'_> {
    fn con_herramientas(&self) -> bool {
        self.pedido.is_some_and(|p| !p.herramientas.is_empty()) || self.skills > 0 || !self.subs.is_empty()
    }
}

/// Agrupa la línea de tiempo en turnos, el más reciente arriba. Los turnos seguidos sin herramientas,
/// skills ni subagentes se juntan en una sola fila, salvo el más reciente, que siempre es una tarjeta.
/// `ahora_ms` pone duraciones y «ahora»; `tz_min`, las horas locales.
pub fn agrupar_turnos(s: &Sesion, ahora_ms: i64, tz_min: i32) -> Vec<Fila> {
    let mut cortes: Vec<Corte> = Vec::new();
    // Un subagente reanudado reutiliza su agent_id: la clave lleva cuántos eventos con ese id hubo antes.
    let mut repetidos: HashMap<String, u32> = HashMap::new();
    for e in &s.linea {
        match e.tipo {
            TipoEvento::Pedido => cortes.push(Corte { pedido: Some(e), inicio_ms: e.ts_ms, skills: 0, subs: Vec::new() }),
            TipoEvento::Skill | TipoEvento::Subagente => {
                // Lo que pasó antes del primer pedido que se vio (la sesión ya corría) forma un turno sin texto.
                if cortes.is_empty() {
                    cortes.push(Corte { pedido: None, inicio_ms: e.ts_ms, skills: 0, subs: Vec::new() });
                }
                let c = cortes.last_mut().expect("recién creado");
                if e.tipo == TipoEvento::Skill {
                    c.skills += 1;
                } else {
                    let id = e.agente_id.clone().unwrap_or_else(|| e.ts_ms.to_string());
                    let n = repetidos.entry(id.clone()).or_insert(0);
                    c.subs.push((e, format!("{}/a/{}#{}", s.session_id, id, n)));
                    *n += 1;
                }
            }
            TipoEvento::Espera | TipoEvento::Fin | TipoEvento::Otro => {}
        }
    }
    let ultimo = cortes.len().saturating_sub(1);
    let mut filas: Vec<Fila> = Vec::new();
    for (i, c) in cortes.iter().enumerate().rev() {
        if i != ultimo && !c.con_herramientas() {
            let hora = hora_local(c.inicio_ms, tz_min);
            match filas.last_mut() {
                Some(Fila::SinHerramientas { n, .. }) => *n += 1,
                _ => filas.push(Fila::SinHerramientas { n: 1, hora }),
            }
            continue;
        }
        let siguiente = cortes.get(i + 1);
        filas.push(Fila::Turno(turno(s, c, siguiente, i == ultimo, ahora_ms, tz_min)));
    }
    filas
}

fn turno(s: &Sesion, c: &Corte, siguiente: Option<&Corte>, es_ultimo: bool, ahora_ms: i64, tz_min: i32) -> Turno {
    let vivo = matches!(s.actividad, Actividad::Trabajando | Actividad::EsperandoRespuesta);
    let abierto_el_pedido = c.pedido.is_none_or(|p| p.fin_ms.is_none());
    let en_curso = es_ultimo && vivo && abierto_el_pedido;
    let fin_ms = c.pedido.and_then(|p| p.fin_ms).or_else(|| siguiente.map(|n| n.inicio_ms));
    let duracion = match (en_curso, fin_ms) {
        (true, _) => Some(duracion_formateada(ahora_ms - c.inicio_ms)),
        (false, Some(f)) => Some(duracion_formateada(f - c.inicio_ms)),
        (false, None) => None,
    };
    // Costo del turno: el de la sesión al acabar (o ahora) menos el de cuando empezó.
    let final_ = siguiente.and_then(|n| n.pedido).and_then(|p| p.costo_base).or(if siguiente.is_none() { s.costo_usd } else { None });
    let costo = c.pedido.and_then(|p| p.costo_base).zip(final_).and_then(|(a, b)| costo_texto(b - a));
    let estado = [en_curso.then(|| if s.actividad == Actividad::Trabajando { "trabajando" } else { "te espera" }.to_string()), duracion, costo]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" \u{b7} ");
    let titulo = match c.pedido.and_then(|p| p.texto.as_deref()).map(limpio).filter(|t| !t.is_empty()) {
        Some(t) => format!("\u{ab}{}\u{bb}", recortar_palabras(&t, MAX_TITULO)),
        None => "mensaje".to_string(),
    };
    let herramientas: &[ConteoHerramienta] = c.pedido.map_or(&[], |p| p.herramientas.as_slice());
    Turno {
        clave: format!("{}/t/{}", s.session_id, c.inicio_ms),
        titulo,
        hora: if en_curso { "ahora".to_string() } else { hora_local(c.inicio_ms, tz_min) },
        abierto: es_ultimo,
        en_curso,
        resumen: resumen_conteos(herramientas, c.skills),
        estado,
        subagentes: c.subs.iter().map(|(e, clave)| sub(s, e, clave.clone(), ahora_ms)).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sesion(linea: Vec<EventoLinea>) -> Sesion {
        let mut s: Sesion = serde_json::from_str("{}").unwrap();
        s.linea = linea;
        s
    }

    #[test]
    fn duracion_formateada_usa_el_formato_del_diseno() {
        assert_eq!(duracion_formateada(45_000), "45 s");
        assert_eq!(duracion_formateada(73_000), "1m 13s");
        assert_eq!(duracion_formateada(7_500_000), "2 h 5 m");
        assert_eq!(duracion_formateada(0), "0 s");
        assert_eq!(duracion_formateada(-5), "0 s");
        assert_eq!(duracion_formateada(60_000), "1m 0s");
    }

    #[test]
    fn desglose_de_memoria() {
        use dak_proto::{MemoriaSesion, ProcesoMem};
        let mut s = sesion(vec![]);
        assert!(flujo(&s).memoria.is_empty());
        let p = |n: &str, mb: f32, m: bool| ProcesoMem { nombre: n.into(), mb, es_mcp: m };
        s.memoria = Some(MemoriaSesion { total_mb: 560.0, procesos: vec![p("claude", 500.0, false), p("context7 (mcp)", 60.0, true)] });
        let m = flujo(&s).memoria;
        assert_eq!(
            m,
            [
                FilaMem { nombre: "claude".into(), texto: "≈500 MB".into(), es_mcp: false },
                FilaMem { nombre: "context7 (mcp)".into(), texto: "≈60 MB".into(), es_mcp: true },
            ]
        );
    }

    #[test]
    fn seccion_equipo() {
        use dak_proto::EquipoNativo;
        let mut s = sesion(vec![]);
        assert_eq!(flujo(&s).equipo, None);
        s.equipo = Some(EquipoNativo { nombre: "session-abcd1234".into(), miembros: vec!["lider".into(), "inve\u{1b}stigador".into()], tareas_abiertas: 3, tareas_hechas: 5, parcial: false });
        let e = flujo(&s).equipo.unwrap();
        assert_eq!(e.nombre, "session-abcd1234");
        assert_eq!(e.miembros, ["lider", "investigador"]);
        assert_eq!(e.tareas, "3 abiertas \u{b7} 5 hechas");
        s.equipo.as_mut().unwrap().tareas_abiertas = 1;
        s.equipo.as_mut().unwrap().tareas_hechas = 1;
        assert_eq!(flujo(&s).equipo.unwrap().tareas, "1 abierta \u{b7} 1 hecha");
        s.equipo.as_mut().unwrap().tareas_abiertas = 0;
        s.equipo.as_mut().unwrap().tareas_hechas = 0;
        assert_eq!(flujo(&s).equipo.unwrap().tareas, "sin tareas");
    }

    #[test]
    fn equipo_parcial_se_muestra_con_cota() {
        let mut s = sesion(vec![]);
        s.equipo = Some(dak_proto::EquipoNativo { nombre: "e".into(), tareas_abiertas: 3, tareas_hechas: 197, parcial: true, ..Default::default() });
        assert_eq!(flujo(&s).equipo.unwrap().tareas, "\u{2265}3 abiertas \u{b7} \u{2265}197 hechas");
        s.equipo.as_mut().unwrap().tareas_abiertas = 0;
        s.equipo.as_mut().unwrap().tareas_hechas = 0;
        assert_eq!(flujo(&s).equipo.unwrap().tareas, "sin tareas");
    }

    #[test]
    fn el_equipo_no_cuenta_como_actividad() {
        let mut s = sesion(vec![]);
        s.equipo = Some(dak_proto::EquipoNativo { nombre: "e".into(), ..Default::default() });
        assert_eq!(flujo(&s).mensaje_vacio(), Some("Sin actividad"));
    }

    #[test]
    fn vacio_dice_sin_actividad() {
        let f = flujo_en(&sesion(vec![]), 0, 0);
        assert_eq!(f.mensaje_vacio(), Some("Sin actividad"));
        // Solo esperas y fines: nada que contar.
        let e = EventoLinea { tipo: TipoEvento::Espera, ..Default::default() };
        assert_eq!(flujo_en(&sesion(vec![e]), 0, 0).mensaje_vacio(), Some("Sin actividad"));
        let p = EventoLinea { tipo: TipoEvento::Pedido, texto: Some("hola".into()), ..Default::default() };
        assert_eq!(flujo_en(&sesion(vec![p]), 0, 0).mensaje_vacio(), None);
    }

    #[test]
    fn el_flujo_trae_turnos_y_secciones_de_abajo() {
        let p = EventoLinea { ts_ms: 1_700_000_000_000, tipo: TipoEvento::Pedido, texto: Some("haz algo".into()), ..Default::default() };
        let mut s = sesion(vec![p]);
        s.skills = vec!["brainstorming".into()];
        s.actividad = dak_proto::Actividad::Trabajando;
        let f = flujo_en(&s, 1_700_000_005_000, 0);
        assert_eq!(f.filas.len(), 1);
        assert!(matches!(&f.filas[0], Fila::Turno(t) if t.titulo == "\u{ab}haz algo\u{bb}" && t.hora == "ahora"));
        assert_eq!(f.skills, ["brainstorming"]);
        assert!(f.trabajando);
        assert_eq!(f.sesion, s.session_id);
        s.actividad = dak_proto::Actividad::Quieta;
        assert!(!flujo_en(&s, 1_700_000_005_000, 0).trabajando);
    }

}

#[cfg(test)]
mod tests_turnos {
    use super::*;
    use dak_proto::{AccionAgente, ConteoHerramienta};

    /// 2023-11-14 22:13:20 UTC.
    const T0: i64 = 1_700_000_000_000;

    fn pedido(ts: i64, texto: Option<&str>, herr: &[(&str, u32)]) -> EventoLinea {
        EventoLinea {
            ts_ms: ts,
            tipo: TipoEvento::Pedido,
            texto: texto.map(String::from),
            herramientas: herr.iter().map(|(n, c)| ConteoHerramienta { nombre: (*n).into(), n: *c }).collect(),
            ..Default::default()
        }
    }

    fn skill(ts: i64, n: &str) -> EventoLinea {
        EventoLinea { ts_ms: ts, tipo: TipoEvento::Skill, etiqueta: Some(n.into()), ..Default::default() }
    }

    fn agente(ts: i64, fin: Option<i64>, tipo: &str, id: &str) -> EventoLinea {
        EventoLinea { ts_ms: ts, tipo: TipoEvento::Subagente, etiqueta: Some(tipo.into()), fin_ms: fin, agente_id: Some(id.into()), ..Default::default() }
    }

    fn sesion(linea: Vec<EventoLinea>, act: Actividad) -> Sesion {
        let mut s: Sesion = serde_json::from_str(r#"{"session_id":"s1"}"#).unwrap();
        s.linea = linea;
        s.actividad = act;
        s
    }

    fn turnos(f: &[Fila]) -> Vec<&Turno> {
        f.iter().filter_map(|x| if let Fila::Turno(t) = x { Some(t) } else { None }).collect()
    }

    #[test]
    fn turnos_por_pedido() {
        let s = sesion(
            vec![
                pedido(T0, Some("primer pedido"), &[("Bash", 2)]),
                skill(T0 + 1000, "brainstorming"),
                pedido(T0 + 600_000, Some("segundo pedido"), &[("Edit", 1)]),
                agente(T0 + 601_000, Some(T0 + 700_000), "ayudante", "a1"),
            ],
            Actividad::Quieta,
        );
        let f = agrupar_turnos(&s, T0 + 800_000, 0);
        let t = turnos(&f);
        assert_eq!(t.len(), 2);
        // El más reciente arriba; cada turno solo lo que pasó entre su pedido y el siguiente.
        assert_eq!(t[0].titulo, "«segundo pedido»");
        assert_eq!(t[0].subagentes.len(), 1);
        assert_eq!(t[0].resumen, "Editar");
        assert_eq!(t[1].titulo, "«primer pedido»");
        assert!(t[1].subagentes.is_empty());
        assert_eq!(t[1].resumen, "Bash \u{d7}2 \u{b7} 1 skill");
        // Horas locales (UTC) y claves distintas.
        assert_eq!((t[1].hora.as_str(), t[0].hora.as_str()), ("22:13", "22:23"));
        assert_ne!(t[0].clave, t[1].clave);
    }

    #[test]
    fn el_mas_reciente_esta_abierto_y_los_demas_plegados() {
        let s = sesion(vec![pedido(T0, Some("a"), &[("Bash", 1)]), pedido(T0 + 60_000, Some("b"), &[("Bash", 1)])], Actividad::Quieta);
        let f = agrupar_turnos(&s, T0 + 120_000, 0);
        let t = turnos(&f);
        assert_eq!((t[0].abierto, t[1].abierto), (true, false));
    }

    #[test]
    fn reciente_arriba() {
        let linea: Vec<_> = (0..5).map(|i| pedido(T0 + i * 60_000, Some(&format!("p{i}")), &[("Bash", 1)])).collect();
        let f = agrupar_turnos(&sesion(linea, Actividad::Quieta), T0 + 600_000, 0);
        let titulos: Vec<_> = turnos(&f).iter().map(|t| t.titulo.clone()).collect();
        assert_eq!(titulos, ["«p4»", "«p3»", "«p2»", "«p1»", "«p0»"]);
    }

    #[test]
    fn mensajes_vacios_se_juntan() {
        // De más antiguo a más reciente: 2 vacíos, uno con herramientas, 3 vacíos, y el actual (vacío).
        let s = sesion(
            vec![
                pedido(T0, Some("v1"), &[]),
                pedido(T0 + 60_000, Some("v2"), &[]),
                pedido(T0 + 120_000, Some("con"), &[("Bash", 1)]),
                pedido(T0 + 180_000, Some("v9"), &[]),
                pedido(T0 + 240_000, Some("v4"), &[]),
                pedido(T0 + 300_000, Some("v5"), &[]),
                pedido(T0 + 360_000, Some("actual"), &[]),
            ],
            Actividad::Trabajando,
        );
        let f = agrupar_turnos(&s, T0 + 400_000, 0);
        // Arriba el actual (siempre su tarjeta, aunque aún no tenga herramientas), luego 3 sin
        // herramientas juntos, la tarjeta con herramientas y los 2 primeros juntos.
        assert_eq!(f.len(), 4, "{f:#?}");
        assert!(matches!(&f[0], Fila::Turno(t) if t.titulo == "«actual»"));
        assert!(matches!(&f[1], Fila::SinHerramientas { n: 3, hora } if hora == "22:18"));
        assert!(matches!(&f[2], Fila::Turno(t) if t.titulo == "«con»"));
        assert!(matches!(&f[3], Fila::SinHerramientas { n: 2, .. }));
        // Un solo mensaje: en singular.
        assert_eq!(Fila::SinHerramientas { n: 1, hora: "x".into() }.etiqueta().as_deref(), Some("1 mensaje sin herramientas"));
        assert_eq!(f[1].etiqueta().as_deref(), Some("3 mensajes sin herramientas"));
        assert_eq!(f[2].etiqueta(), None);
    }

    #[test]
    fn un_turno_con_skill_o_subagente_no_es_vacio() {
        let s = sesion(
            vec![pedido(T0, Some("a"), &[]), skill(T0 + 1, "x"), pedido(T0 + 1000, Some("b"), &[]), agente(T0 + 1001, None, "t", "i"), pedido(T0 + 2000, Some("c"), &[])],
            Actividad::Quieta,
        );
        let f = agrupar_turnos(&s, T0 + 3000, 0);
        assert_eq!(turnos(&f).len(), 3);
    }

    #[test]
    fn conteo_herramientas() {
        let c = |v: &[(&str, u32)]| v.iter().map(|(n, c)| ConteoHerramienta { nombre: (*n).into(), n: *c }).collect::<Vec<_>>();
        assert_eq!(resumen_conteos(&c(&[("Bash", 3), ("Edit", 2)]), 1), "Bash \u{d7}3 \u{b7} Editar \u{d7}2 \u{b7} 1 skill");
        // Los nombres de Claude Code se muestran en español y los que coinciden se suman.
        assert_eq!(resumen_conteos(&c(&[("Edit", 1), ("MultiEdit", 1), ("Write", 1), ("Read", 4)]), 0), "Leer \u{d7}4 \u{b7} Editar \u{d7}2 \u{b7} Escribir");
        assert_eq!(resumen_conteos(&c(&[("Grep", 1), ("Glob", 1), ("WebFetch", 1)]), 0), "Buscar \u{d7}2 \u{b7} Web");
        // MCP: solo la herramienta, no el servidor.
        assert_eq!(resumen_conteos(&c(&[("mcp__context7__resolve-library-id", 2)]), 0), "resolve-library-id \u{d7}2");
        assert_eq!(resumen_conteos(&c(&[]), 2), "2 skills");
        assert_eq!(resumen_conteos(&c(&[]), 0), "");
        // Más de cuatro grupos: los demás se cuentan, no se pintan.
        let muchas = c(&[("Bash", 9), ("Read", 8), ("Edit", 7), ("Write", 6), ("Grep", 5), ("WebFetch", 4)]);
        assert_eq!(resumen_conteos(&muchas, 0), "Bash \u{d7}9 \u{b7} Leer \u{d7}8 \u{b7} Editar \u{d7}7 \u{b7} Escribir \u{d7}6 \u{b7} +2");
        // Texto raro: saneado.
        assert_eq!(resumen_conteos(&c(&[("Ba\u{1b}sh\u{202e}", 2)]), 0), "Bash \u{d7}2");
    }

    #[test]
    fn nombre_corto_subagente() {
        assert_eq!(nombre_corto("plantillas:code-reviewer"), "code-reviewer");
        assert_eq!(nombre_corto("general-purpose"), "general-purpose");
        assert_eq!(nombre_corto("a:b:c"), "c");
        assert_eq!(nombre_corto("plugin:"), "plugin");
        assert_eq!(nombre_corto(""), "subagente");
        assert_eq!(nombre_corto("x\u{1b}[31my:ok\u{202e}"), "ok");
    }

    #[test]
    fn recorte_sin_media_palabra() {
        assert_eq!(recortar_palabras("corto", 20), "corto");
        assert_eq!(recortar_palabras("cómo arreglarías este lateral derecho que se ve mal", 30), "cómo arreglarías este lateral\u{2026}");
        // Una sola palabra enorme: se corta en el límite, pero con «…».
        assert_eq!(recortar_palabras("abcdefghijklmnopqrstuvwxyz", 10), "abcdefghi\u{2026}");
        assert_eq!(recortar_palabras("justo diez", 10), "justo diez");
        assert_eq!(recortar_palabras("", 10), "");
    }

    #[test]
    fn titulo_sin_texto_dice_mensaje_y_el_largo_se_recorta() {
        let largo = "palabra ".repeat(40);
        let s = sesion(vec![pedido(T0, None, &[("Bash", 1)]), pedido(T0 + 60_000, Some(&largo), &[("Bash", 1)])], Actividad::Quieta);
        let f = agrupar_turnos(&s, T0 + 100_000, 0);
        let t = turnos(&f);
        assert_eq!(t[1].titulo, "mensaje");
        assert!(t[0].titulo.starts_with('\u{ab}') && t[0].titulo.ends_with("\u{2026}\u{bb}"), "{}", t[0].titulo);
        assert!(t[0].titulo.chars().count() <= 84, "{}", t[0].titulo);
        assert!(!t[0].titulo.contains("palabr\u{2026}"), "cortó a media palabra: {}", t[0].titulo);
    }

    #[test]
    fn el_turno_actual_dice_ahora_y_cuenta_duracion_y_costo() {
        let mut p = pedido(T0, Some("haz esto"), &[]);
        p.costo_base = Some(1.0);
        let mut s = sesion(vec![p], Actividad::Trabajando);
        s.costo_usd = Some(1.3);
        let f = agrupar_turnos(&s, T0 + 40_000, 0);
        let t = turnos(&f)[0];
        assert_eq!(t.hora, "ahora");
        assert!(t.en_curso);
        assert_eq!(t.estado, "trabajando \u{b7} 40 s \u{b7} $0,30");
        // Esperándote.
        s.actividad = Actividad::EsperandoRespuesta;
        let f = agrupar_turnos(&s, T0 + 40_000, 0);
        assert_eq!(turnos(&f)[0].estado, "te espera \u{b7} 40 s \u{b7} $0,30");
        // Terminado (Stop): la hora, la duración fija y el costo; ya no es «ahora».
        s.actividad = Actividad::Quieta;
        s.linea[0].fin_ms = Some(T0 + 95_000);
        let f = agrupar_turnos(&s, T0 + 900_000, 0);
        let t = turnos(&f)[0];
        assert_eq!((t.hora.as_str(), t.en_curso), ("22:13", false));
        assert_eq!(t.estado, "1m 35s \u{b7} $0,30");
        // Sin costo conocido o sin cambio: se omite, sin inventarlo.
        s.costo_usd = None;
        assert_eq!(turnos(&agrupar_turnos(&s, T0 + 900_000, 0))[0].estado, "1m 35s");
        s.costo_usd = Some(1.0);
        assert_eq!(turnos(&agrupar_turnos(&s, T0 + 900_000, 0))[0].estado, "1m 35s");
    }

    #[test]
    fn el_costo_de_un_turno_viejo_acaba_donde_empieza_el_siguiente() {
        let mut a = pedido(T0, Some("a"), &[("Bash", 1)]);
        a.costo_base = Some(2.0);
        a.fin_ms = Some(T0 + 10_000);
        let mut b = pedido(T0 + 60_000, Some("b"), &[("Bash", 1)]);
        b.costo_base = Some(2.75);
        let mut s = sesion(vec![a, b], Actividad::Quieta);
        s.costo_usd = Some(9.0);
        let f = agrupar_turnos(&s, T0 + 120_000, 0);
        let t = turnos(&f);
        assert_eq!(t[1].estado, "10 s \u{b7} $0,75");
    }

    #[test]
    fn la_hora_sigue_la_zona_horaria() {
        assert_eq!(hora_local(T0, 0), "22:13");
        assert_eq!(hora_local(T0, -300), "17:13");
        assert_eq!(hora_local(T0, 120), "00:13");
    }

    #[test]
    fn subagente_con_tarea_modelo_estado_y_detalle() {
        let mut a = agente(T0 + 1000, None, "plantillas:programador", "a1");
        a.modelo = Some("claude-sonnet-5".into());
        a.descripcion = Some("Barra ordenada y vida visual".into());
        a.costo_usd = Some(1.1);
        a.acciones = vec![
            AccionAgente { herramienta: "Bash".into(), texto: Some("cargo test --workspace".into()) },
            AccionAgente { herramienta: "Edit".into(), texto: Some("lateral.rs".into()) },
            AccionAgente { herramienta: "Grep".into(), texto: None },
        ];
        let mut b = agente(T0 + 2000, Some(T0 + 482_000), "ayudante", "a2");
        b.modelo = Some("opus".into());
        b.resultado = Some("Listo con cambios menores".into());
        b.costo_usd = Some(1.59);
        b.acciones = vec![AccionAgente { herramienta: "Read".into(), texto: Some("flujo.rs".into()) }];
        let mut s = sesion(vec![pedido(T0, Some("dale"), &[]), a, b], Actividad::Trabajando);
        s.subagentes_activos = 1;
        let f = agrupar_turnos(&s, T0 + 721_000, 0);
        let t = turnos(&f)[0];
        let (x, y) = (&t.subagentes[0], &t.subagentes[1]);
        assert_eq!(x.nombre, "programador");
        assert_eq!(x.modelo.map(|m| m.texto), Some("Sonnet"));
        assert!(x.corriendo);
        assert_eq!((x.duracion.as_deref(), x.costo.as_deref()), (Some("12m 0s"), Some("$1,10")));
        assert_eq!(x.descripcion.as_deref(), Some("Barra ordenada y vida visual"));
        let d: Vec<_> = x.detalle.iter().map(|d| (d.ultimo, d.ahora, d.texto.as_str())).collect();
        assert_eq!(d, [(false, false, "Bash cargo test --workspace"), (false, false, "Editar lateral.rs"), (true, true, "Buscar")]);
        // Terminado: duración fija, resultado al final.
        assert_eq!(y.nombre, "ayudante");
        assert!(!y.corriendo);
        assert_eq!((y.duracion.as_deref(), y.costo.as_deref()), (Some("8m 0s"), Some("$1,59")));
        let d: Vec<_> = y.detalle.iter().map(|d| (d.ultimo, d.ahora, d.texto.as_str())).collect();
        assert_eq!(d, [(false, false, "Leer flujo.rs"), (true, false, "\u{ab}Listo con cambios menores\u{bb}")]);
        assert_ne!(x.clave, y.clave);
    }

    #[test]
    fn la_accion_no_repite_el_nombre_de_la_herramienta() {
        // Grep y Glob llegan con el resumen «buscar», que ya es el nombre que se muestra.
        let mut a = agente(T0 + 1, None, "t", "a1");
        a.acciones = vec![AccionAgente { herramienta: "Grep".into(), texto: Some("buscar".into()) }, AccionAgente { herramienta: "Bash".into(), texto: Some("bash".into()) }];
        let mut s = sesion(vec![pedido(T0, Some("x"), &[]), a], Actividad::Trabajando);
        s.subagentes_activos = 1;
        let f = agrupar_turnos(&s, T0 + 9000, 0);
        let d: Vec<_> = turnos(&f)[0].subagentes[0].detalle.iter().map(|d| d.texto.as_str()).collect();
        assert_eq!(d, ["Buscar", "Bash"]);
    }

    #[test]
    fn datos_que_no_llegan_se_omiten_sin_inventar() {
        let mut s = sesion(vec![pedido(T0, Some("x"), &[]), agente(T0 + 1, Some(T0 + 5001), "t", "a1")], Actividad::Quieta);
        let f = agrupar_turnos(&s, T0 + 9000, 0);
        let x = &turnos(&f)[0].subagentes[0];
        assert_eq!((x.modelo, x.descripcion.clone(), x.costo.clone()), (None, None, None));
        assert!(x.detalle.is_empty());
        // Un modelo que no se reconoce tampoco lleva etiqueta.
        s.linea[1].modelo = Some("inherit".into());
        let f = agrupar_turnos(&s, T0 + 9000, 0);
        assert_eq!(turnos(&f)[0].subagentes[0].modelo, None);
        // Sin etiqueta de tipo: «subagente».
        s.linea[1].etiqueta = None;
        let f = agrupar_turnos(&s, T0 + 9000, 0);
        assert_eq!(turnos(&f)[0].subagentes[0].nombre, "subagente");
    }

    #[test]
    fn un_subagente_sin_fin_no_corre_si_la_sesion_dice_que_no_hay_ninguno() {
        // SubagentStop perdido: el contador de la sesión manda.
        let mut s = sesion(vec![pedido(T0, Some("x"), &[]), agente(T0 + 1, None, "t", "a1")], Actividad::Quieta);
        s.subagentes_activos = 0;
        let f = agrupar_turnos(&s, T0 + 9000, 0);
        let x = &turnos(&f)[0].subagentes[0];
        assert!(!x.corriendo);
        assert_eq!(x.duracion, None);
    }

    #[test]
    fn todo_texto_de_fuera_se_sanea() {
        let mut a = agente(T0 + 1, Some(T0 + 2), "t\u{1b}[1m", "a1");
        a.descripcion = Some("des\u{202e}cripci\u{200b}\u{f3}n\u{7}".into());
        a.resultado = Some("res\u{1b}[0multado".into());
        a.acciones = vec![AccionAgente { herramienta: "Ba\u{7}sh".into(), texto: Some("ls\u{202e} -la".into()) }];
        let s = sesion(vec![pedido(T0, Some("ped\u{1b}[31mido\u{202e}"), &[]), a], Actividad::Quieta);
        let f = agrupar_turnos(&s, T0 + 9000, 0);
        let t = turnos(&f)[0];
        assert_eq!(t.titulo, "\u{ab}ped[31mido\u{bb}");
        let x = &t.subagentes[0];
        assert_eq!(x.descripcion.as_deref(), Some("descripci\u{f3}n"));
        assert_eq!(x.detalle[0].texto, "Bash ls -la");
        assert_eq!(x.detalle[1].texto, "\u{ab}res[0multado\u{bb}");
    }

    #[test]
    fn eventos_antes_del_primer_pedido_forman_un_turno_sin_texto() {
        let s = sesion(vec![skill(T0, "x"), pedido(T0 + 60_000, Some("a"), &[("Bash", 1)])], Actividad::Quieta);
        let f = agrupar_turnos(&s, T0 + 120_000, 0);
        let t = turnos(&f);
        assert_eq!(t.len(), 2);
        assert_eq!((t[1].titulo.as_str(), t[1].resumen.as_str()), ("mensaje", "1 skill"));
    }

    #[test]
    fn sin_eventos_no_hay_filas() {
        assert!(agrupar_turnos(&sesion(vec![], Actividad::Quieta), T0, 0).is_empty());
        // Solo esperas y fines: nada que contar.
        let e = EventoLinea { ts_ms: T0, tipo: TipoEvento::Espera, ..Default::default() };
        assert!(agrupar_turnos(&sesion(vec![e], Actividad::Quieta), T0, 0).is_empty());
    }

    #[test]
    fn la_clave_de_un_subagente_reanudado_es_unica() {
        // Reanudar un subagente reutiliza su agent_id: dos eventos, dos claves (si no, ids repetidos en la vista).
        let s = sesion(vec![pedido(T0, Some("x"), &[]), agente(T0 + 1, Some(T0 + 5), "t", "mismo"), agente(T0 + 10, None, "t", "mismo"), agente(T0 + 20, None, "t", "otro")], Actividad::Trabajando);
        let f = agrupar_turnos(&s, T0 + 9000, 0);
        let claves: Vec<_> = turnos(&f)[0].subagentes.iter().map(|x| x.clave.clone()).collect();
        assert_eq!(claves.len(), 3);
        let mut u = claves.clone();
        u.sort();
        u.dedup();
        assert_eq!(u.len(), 3, "{claves:?}");
        // Y no cambian al llegar más eventos por detrás (el plegado se recuerda por clave).
        let mut s2 = s.clone();
        s2.linea.push(agente(T0 + 30, None, "t", "mismo"));
        let f2 = agrupar_turnos(&s2, T0 + 9000, 0);
        let claves2: Vec<_> = turnos(&f2)[0].subagentes.iter().map(|x| x.clave.clone()).take(3).collect();
        assert_eq!(claves, claves2);
    }

    #[test]
    fn un_subagente_cerrado_sin_su_stop_se_ve_distinto() {
        let mut a = agente(T0 + 1, Some(T0 + 5001), "t", "a1");
        a.sin_cierre = true;
        let b = agente(T0 + 2, Some(T0 + 5002), "t", "a2");
        let s = sesion(vec![pedido(T0, Some("x"), &[]), a, b], Actividad::Quieta);
        let f = agrupar_turnos(&s, T0 + 9000, 0);
        let t = turnos(&f)[0];
        assert!(t.subagentes[0].sin_cierre && !t.subagentes[0].corriendo);
        assert!(!t.subagentes[1].sin_cierre);
    }

    fn detalle_de(id: &str, texto: &str) -> dak_proto::FlujoSesion {
        dak_proto::FlujoSesion { session_id: id.into(), linea: vec![pedido(T0, Some(texto), &[("Bash", 2)])] }
    }

    #[test]
    fn la_suscripcion_sigue_al_panel_de_flujo_y_a_la_sesion_enfocada() {
        let mut sus = Suscripcion::default();
        // Con el panel cerrado no se pide nada.
        assert_eq!(sus.pedir(false, Some("s1")), None);
        // Al abrirlo, la sesión del panel enfocado; una sola vez.
        assert_eq!(sus.pedir(true, Some("s1")).unwrap().session_id.as_deref(), Some("s1"));
        assert_eq!(sus.pedir(true, Some("s1")), None);
        // Cambiar de panel cambia la suscripción.
        assert_eq!(sus.pedir(true, Some("s2")).unwrap().session_id.as_deref(), Some("s2"));
        // Un panel sin sesión, o cerrar el panel de flujo, la quita (`None`).
        assert_eq!(sus.pedir(true, None).unwrap().session_id, None);
        assert_eq!(sus.pedir(true, None), None);
        sus.pedir(true, Some("s3"));
        assert_eq!(sus.pedir(false, Some("s3")).unwrap().session_id, None);
        assert_eq!(sus.pedir(false, Some("s3")), None);
    }

    #[test]
    fn el_detalle_se_aplica_solo_a_su_sesion_y_se_descarta_el_ajeno() {
        let mut sus = Suscripcion::default();
        sus.pedir(true, Some("s1"));
        // Un Flujo de otra sesión (llegó tarde, tras cambiar de panel) no se guarda.
        sus.recibir(detalle_de("s0", "ajeno"));
        let s = sesion(vec![], Actividad::Quieta);
        let mut s1 = s.clone();
        s1.session_id = "s1".into();
        assert!(sus.aplicar(&s1).linea.is_empty());
        sus.recibir(detalle_de("s1", "mío"));
        assert_eq!(sus.aplicar(&s1).linea[0].texto.as_deref(), Some("mío"));
        // A otra sesión no se le pone el detalle de s1.
        let mut s2 = s.clone();
        s2.session_id = "s2".into();
        assert!(sus.aplicar(&s2).linea.is_empty());
        // Cambiar de sesión olvida el detalle anterior (no se enseña el de otra mientras llega el nuevo).
        sus.pedir(true, Some("s2"));
        assert!(sus.aplicar(&s1).linea.is_empty());
    }

    #[test]
    fn un_flujo_ajeno_que_llega_despues_del_propio_no_lo_pisa() {
        let mut sus = Suscripcion::default();
        sus.pedir(true, Some("s1"));
        sus.recibir(detalle_de("s1", "mío"));
        // Llega tarde el de la sesión anterior: el detalle propio se queda como estaba.
        sus.recibir(detalle_de("s0", "ajeno"));
        let mut s1 = sesion(vec![], Actividad::Quieta);
        s1.session_id = "s1".into();
        assert_eq!(sus.aplicar(&s1).linea[0].texto.as_deref(), Some("mío"));
        let mut s0 = s1.clone();
        s0.session_id = "s0".into();
        assert!(sus.aplicar(&s0).linea.is_empty(), "el ajeno no se guardó");
        // Sin suscripción (panel cerrado) tampoco se guarda nada.
        sus.pedir(false, Some("s1"));
        sus.recibir(detalle_de("s1", "tarde"));
        assert!(sus.aplicar(&s1).linea.is_empty());
    }

    #[test]
    fn al_reconectar_hay_que_pedirlo_otra_vez() {
        let mut sus = Suscripcion::default();
        sus.pedir(true, Some("s1"));
        sus.recibir(detalle_de("s1", "x"));
        sus.al_conectar();
        let mut s1 = sesion(vec![], Actividad::Quieta);
        s1.session_id = "s1".into();
        assert!(sus.aplicar(&s1).linea.is_empty());
        assert_eq!(sus.pedir(true, Some("s1")).unwrap().session_id.as_deref(), Some("s1"));
    }

    #[test]
    fn plegado_manual_gana_al_de_origen_y_esta_acotado() {
        let mut p = Plegado::default();
        assert!(p.abierto("t1", true));
        assert!(!p.abierto("t1", false));
        p.alternar("t1", true);
        assert!(!p.abierto("t1", true), "el que se cerró a mano sigue cerrado aunque pase a ser el último");
        p.alternar("t1", false);
        assert!(p.abierto("t1", false));
        for i in 0..1000 {
            p.alternar(&format!("k{i}"), false);
        }
        assert!(p.len() <= 256);
    }

    #[test]
    fn el_resumen_se_parte_en_fichas_con_su_tipo() {
        let f = |s: &str| fichas_resumen(s);
        assert_eq!(
            f("Bash \u{d7}3 \u{b7} Editar \u{d7}2 \u{b7} 1 skill"),
            vec![("Bash \u{d7}3".to_string(), TipoFicha::Herramienta), ("Editar \u{d7}2".to_string(), TipoFicha::Herramienta), ("1 skill".to_string(), TipoFicha::Skill)]
        );
        assert_eq!(f("2 skills"), vec![("2 skills".to_string(), TipoFicha::Skill)]);
        assert_eq!(f("Bash \u{b7} +2"), vec![("Bash".to_string(), TipoFicha::Herramienta), ("+2".to_string(), TipoFicha::Mas)]);
        assert!(f("").is_empty());
        // Un nombre de herramienta que acaba en «skill» no se confunde con el recuento de skills.
        assert_eq!(f("Skill \u{d7}2"), vec![("Skill \u{d7}2".to_string(), TipoFicha::Herramienta)]);
    }
}

#[cfg(windows)]
pub use pintado::panel_flujo;

#[cfg(windows)]
mod pintado {
    use super::{fichas_resumen, Detalle, EquipoVista, Fila, FilaMem, Flujo, Plegado, Sub, TipoFicha, Turno};
    use crate::ficha;
    use crate::iconos::Icono;
    use crate::lateral::{etiqueta_vista, icono_agente};
    use crate::tema;
    use crate::vista_modelo::{Chip, EstadoProyecto};
    use dak_proto::TipoAgente;
    use gpui::{div, prelude::*, px, rgb, rgba, AnyElement, App, ClickEvent, FontWeight, SharedString, Transformation, Window};

    /// Lo que pasa al tocar una tarjeta o un subagente.
    pub type AlClic = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

    fn texto(s: &str) -> SharedString {
        SharedString::from(s.to_string())
    }

    fn base() -> gpui::Div {
        div().flex().items_baseline().gap(px(8.)).font_family(tema::FUENTE_TERM).text_size(px(12.)).line_height(px(18.)).whitespace_nowrap()
    }

    /// Chevron de plegado: hacia abajo si está abierto, hacia la derecha si no.
    fn triangulo(abierto: bool) -> AnyElement {
        let mut c = ficha::icono(Icono::Plegar, 12., tema::p().texto_3);
        if !abierto {
            c = c.with_transformation(Transformation::rotate(gpui::radians(-std::f32::consts::FRAC_PI_2)));
        }
        div().flex_none().w(px(12.)).child(c).into_any_element()
    }

    /// Ficha de herramienta o skill: píldora con su icono (la de skill, en el acento).
    fn ficha_resumen(t: &str, tipo: TipoFicha) -> AnyElement {
        let (icono, color) = match tipo {
            TipoFicha::Herramienta => (Some(Icono::Herramienta), tema::p().texto_2),
            TipoFicha::Skill => (Some(Icono::Skill), tema::p().acento),
            TipoFicha::Mas => (None, tema::p().texto_3),
        };
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(5.))
            .px(px(7.))
            .py(px(1.))
            .rounded(px(7.))
            .bg(rgb(tema::p().superficie))
            .border_1()
            .border_color(rgb(tema::p().borde))
            .font_family(tema::FUENTE_UI)
            .text_size(px(11.5))
            .text_color(rgb(color))
            .children(icono.map(|i| ficha::icono(i, 12., color)))
            .child(texto(t))
            .into_any_element()
    }

    fn linea_detalle(d: &Detalle) -> AnyElement {
        let color = if d.ahora { tema::p().trabajando_t } else { tema::p().texto_2 };
        let t = if d.ahora { format!("ahora: {}", d.texto) } else { d.texto.clone() };
        div()
            .flex()
            .gap(px(6.))
            .pl(px(22.))
            .font_family(tema::FUENTE_TERM)
            .text_size(px(11.5))
            .line_height(px(16.))
            .child(div().flex_none().text_color(rgb(tema::p().texto_3)).child(if d.ultimo { "\u{2514}" } else { "\u{251c}" }))
            .child(div().flex_1().min_w_0().text_color(rgb(color)).child(texto(&t)))
            .into_any_element()
    }

    fn fila_sub(f: &Flujo, x: &Sub, plegado: &Plegado, al_clic: AlClic) -> AnyElement {
        let abierto = plegado.abierto(&x.clave, false);
        let estado = if x.corriendo { EstadoProyecto::Trabajando } else { EstadoProyecto::Quieta };
        let mut cifras = div().flex_none().flex().gap(px(6.)).font_family(tema::FUENTE_TERM).text_size(px(11.5)).text_color(rgb(tema::p().texto_2));
        if x.sin_cierre {
            cifras = cifras.child(div().text_color(rgb(tema::p().texto_3)).child("sin cierre"));
        } else if !x.corriendo {
            cifras = cifras.child(div().text_color(rgb(tema::p().correcto_t)).child("\u{2713}"));
        }
        cifras = cifras.children(x.duracion.as_ref().map(|d| div().child(texto(d)))).children(x.costo.as_ref().map(|c| div().child(texto(c))));
        let mut cabeza = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(icono_agente(TipoAgente::Claude, estado, false, f.trabajando))
            .child(div().flex_1().min_w_0().font_weight(FontWeight::MEDIUM).text_size(px(12.)).text_color(rgb(tema::p().texto_ui)).child(texto(&x.nombre)));
        if let Some(m) = x.modelo {
            cabeza = cabeza.child(etiqueta_vista(m));
        }
        let mut fila = div()
            .id(texto(&x.clave))
            .cursor_pointer()
            .on_click(al_clic)
            .flex()
            .flex_col()
            .gap(px(2.))
            .ml(px(14.))
            .mt(px(4.))
            .px(px(8.))
            .py(px(6.))
            .rounded(px(8.))
            .bg(rgb(tema::p().fondo_ventana))
            .border_1()
            .border_color(if x.corriendo { rgba(tema::con_alfa(tema::p().trabajando, 0x59)) } else { rgba(tema::con_alfa(tema::p().borde, 0xff)) })
            .hover(|s| s.bg(rgb(tema::p().superficie)))
            .child(cabeza.child(cifras));
        if let Some(d) = &x.descripcion {
            fila = fila.child(div().pl(px(22.)).text_size(px(11.5)).line_height(px(16.)).text_color(rgb(tema::p().texto_2)).child(texto(d)));
        }
        if abierto {
            fila = fila.children(x.detalle.iter().map(linea_detalle));
        }
        fila.into_any_element()
    }

    fn tarjeta(f: &Flujo, t: &Turno, plegado: &Plegado, al_turno: AlClic, mut al_sub: impl FnMut(&str, bool) -> AlClic) -> AnyElement {
        let abierto = plegado.abierto(&t.clave, t.abierto);
        let color_hora = if t.en_curso { tema::p().trabajando_t } else { tema::p().texto_3 };
        let cabeza = div()
            .flex()
            .items_start()
            .gap(px(6.))
            .child(div().pt(px(3.)).child(triangulo(abierto)))
            .child(div().flex_1().min_w_0().font_weight(FontWeight::MEDIUM).text_size(px(12.5)).line_height(px(17.)).text_color(rgb(tema::p().texto_ui)).child(texto(&t.titulo)))
            .child(div().flex_none().pt(px(1.)).text_size(px(11.)).text_color(rgb(color_hora)).child(texto(&t.hora)));
        let mut card = div()
            .id(texto(&t.clave))
            .cursor_pointer()
            .on_click(al_turno)
            .flex()
            .flex_col()
            .gap(px(4.))
            .px(px(8.))
            .py(px(7.))
            .rounded(px(9.))
            .bg(rgb(tema::p().fondo_ventana))
            .border_1()
            .border_color(if t.en_curso { rgba(tema::con_alfa(tema::p().trabajando, 0x59)) } else { rgb(tema::p().borde).into() })
            .hover(|s| s.bg(rgb(tema::p().superficie)))
            .child(cabeza);
        let fichas = fichas_resumen(&t.resumen);
        if !fichas.is_empty() {
            card = card.child(div().pl(px(18.)).flex().flex_wrap().gap(px(5.)).children(fichas.iter().map(|(x, tipo)| ficha_resumen(x, *tipo))));
        }
        if !t.estado.is_empty() {
            let c = if t.en_curso { tema::p().trabajando_t } else { tema::p().texto_3 };
            card = card.child(div().pl(px(16.)).text_size(px(11.)).line_height(px(15.)).text_color(rgb(c)).child(texto(&t.estado)));
        }
        // Solo la cabecera despliega el turno; los subagentes de debajo tienen su propio clic.
        let mut conjunto = div().flex().flex_col().child(card);
        if abierto {
            for x in &t.subagentes {
                let visible = plegado.abierto(&x.clave, false);
                conjunto = conjunto.child(fila_sub(f, x, plegado, al_sub(&x.clave, visible)));
            }
        }
        conjunto.into_any_element()
    }

    fn fila_vacios(i: usize, f: &Fila) -> AnyElement {
        let Fila::SinHerramientas { hora, .. } = f else { return div().into_any_element() };
        div()
            .id(("sin-herramientas", i))
            .flex()
            .gap(px(6.))
            .px(px(8.))
            .py(px(6.))
            .text_size(px(12.))
            .text_color(rgb(tema::p().texto_3))
            .child(div().flex_none().w(px(10.)).child(triangulo(false)))
            .child(div().flex_1().min_w_0().child(texto(&f.etiqueta().unwrap_or_default())))
            .child(div().flex_none().text_size(px(11.)).child(texto(hora)))
            .into_any_element()
    }

    fn fila_mem(m: &FilaMem) -> AnyElement {
        base()
            .px(px(10.))
            .child(div().flex_1().min_w_0().overflow_hidden().text_color(rgb(if m.es_mcp { tema::p().trabajando_t } else { tema::p().texto_ui })).child(texto(&m.nombre)))
            .child(div().flex_none().text_color(rgb(tema::p().texto_2)).child(texto(&m.texto)))
            .into_any_element()
    }

    fn titulo(t: &str) -> gpui::Div {
        div().px(px(10.)).pb(px(8.)).font_weight(FontWeight::MEDIUM).text_size(px(12.)).text_color(rgb(tema::p().texto_3)).child(texto(t))
    }

    fn seccion_equipo(e: &EquipoVista) -> AnyElement {
        let lista = if e.miembros.is_empty() { "sin miembros".to_string() } else { e.miembros.join(", ") };
        div()
            .flex_none()
            .mt(px(8.))
            .pt(px(10.))
            .border_t_1()
            .border_color(rgb(tema::p().borde))
            .child(titulo("Equipo"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .px(px(10.))
                    .font_family(tema::FUENTE_TERM)
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .child(div().overflow_hidden().text_color(rgb(tema::p().texto_ui)).child(texto(&e.nombre)))
                    .child(div().text_color(rgb(tema::p().texto_2)).child(texto(&lista)))
                    .child(div().text_color(rgb(tema::p().texto_3)).child(texto(&e.tareas))),
            )
            .into_any_element()
    }

    /// El panel derecho completo (320 px). `f`: flujo de la sesión del panel enfocado. `al_clic(clave, visible)`
    /// da el manejador que despliega o pliega la tarjeta o el subagente con esa clave (`visible`: cómo se ve ahora).
    pub fn panel_flujo(f: Option<&Flujo>, plegado: &Plegado, mut al_clic: impl FnMut(&str, bool) -> AlClic) -> AnyElement {
        let mut cuerpo = div().id("flujo").flex_1().min_h_0().overflow_y_scroll().px(px(6.)).flex().flex_col().gap(px(2.));
        match f {
            Some(f) if f.mensaje_vacio().is_none() => {
                for (i, fila) in f.filas.iter().enumerate() {
                    cuerpo = cuerpo.child(match fila {
                        Fila::Turno(t) => {
                            let visible = plegado.abierto(&t.clave, t.abierto);
                            let al_turno = al_clic(&t.clave, visible);
                            tarjeta(f, t, plegado, al_turno, &mut al_clic)
                        }
                        otra => fila_vacios(i, otra),
                    });
                }
            }
            _ => cuerpo = cuerpo.child(div().px(px(4.)).text_size(px(12.5)).text_color(rgb(tema::p().texto_3)).child(texto(super::SIN_ACTIVIDAD))),
        }
        let mut panel = div()
            .w(px(tema::FLUJO_ANCHO))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .pt(px(12.))
            .pb(px(8.))
            .bg(rgb(tema::p().fondo_barras))
            .border_l_1()
            .border_color(rgb(tema::p().borde))
            .font_family(tema::FUENTE_UI)
            .child(
                div()
                    .flex()
                    .items_center()
                    .px(px(10.))
                    .pb(px(8.))
                    .gap(px(8.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(12.5)).text_color(rgb(tema::p().texto_ui)).child("Flujo"))
                    .children(f.map(|f| f.filas.iter().filter(|x| matches!(x, Fila::Turno(_))).count()).filter(|n| *n > 0).map(|n| div().text_size(px(12.)).text_color(rgb(tema::p().texto_3)).child(SharedString::from(n.to_string()))))
                    .child(div().ml_auto().font_family(tema::FUENTE_TERM).text_size(px(11.)).text_color(rgb(tema::p().texto_3)).child("Ctrl+Shift+L")),
            )
            .child(cuerpo);
        if let Some(f) = f.filter(|f| !f.skills.is_empty()) {
            panel = panel.child(
                div()
                    .flex_none()
                    .mt(px(8.))
                    .pt(px(10.))
                    .border_t_1()
                    .border_color(rgb(tema::p().borde))
                    .child(titulo("Skills usadas"))
                    .child(div().flex().flex_wrap().gap(px(6.)).px(px(10.)).children(f.skills.iter().map(|s| crate::franja::chip(&Chip { texto: s.clone(), subagente: false })))),
            );
        }
        if let Some(f) = f.filter(|f| !f.memoria.is_empty()) {
            panel = panel.child(
                div()
                    .flex_none()
                    .mt(px(8.))
                    .pt(px(10.))
                    .border_t_1()
                    .border_color(rgb(tema::p().borde))
                    .child(titulo("Memoria"))
                    .child(div().flex().flex_col().gap(px(3.)).children(f.memoria.iter().map(fila_mem))),
            );
        }
        if let Some(e) = f.and_then(|f| f.equipo.as_ref()) {
            panel = panel.child(seccion_equipo(e));
        }
        panel.into_any_element()
    }
}

//! Iconos de la interfaz y su animación: tabla de SVG embebidos, punto de estado y tiempos puros
//! (sin GPUI); el dibujo está en `lateral` y la carga de activos en `activos`.
//!
//! Los iconos usan una rejilla de 16 px, trazo de 1,5 y `stroke="currentColor"`: GPUI los pinta como máscara tintada con el color del tema. El de Claude es
//! el símbolo oficial de Anthropic (`recursos/claude.svg`, Claude Spark de los recursos de prensa de
//! anthropic.com/press-kit) y solo se incluye con la característica `icono-claude` (desactivada por
//! defecto: el logotipo no se distribuye con Dak, hay que poner el archivo); sin ella, o para otros agentes
//! sin símbolo, se usa el glifo neutro `Agente`. Nunca se
//! dibujan ni se aproximan logos de terceros. Solo se anima una sesión que trabaja: el punto de estado
//! late y un hilo fino recorre la base de la fila; nada gira (a pocos cuadros por segundo no se ve bien).

use crate::vista_modelo::EstadoProyecto;
use dak_proto::TipoAgente;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Instant;

/// Duración del ciclo de latido del punto.
pub const CICLO_PULSO_MS: u64 = 1600;
/// Opacidad más baja del latido (la más alta es 1).
pub const OPACIDAD_MIN: f32 = 0.55;
/// Tiempo en verde tras terminar de trabajar.
pub const VERDE_MS: u64 = 5000;
/// Intervalo del temporizador de animación (2,5 cuadros por segundo). Cada cuadro repinta la ventana
/// y cuesta ~25 ms de CPU (medido: ~3 % de un núcleo por cuadro/s), así que se anima poco: el ciclo
/// de latido (1,6 s) son 4 cuadros exactos y el hilo da una vuelta cada 8.
pub const INTERVALO_MS: u64 = 400;
/// Duración de una vuelta del hilo.
pub const CICLO_HILO_MS: u64 = 8 * INTERVALO_MS;
/// Largo del hilo, como fracción del ancho de la fila.
pub const LARGO_HILO: f32 = 0.3;

/// Un icono del juego.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icono {
    /// Símbolo oficial de Claude (solo con la característica `icono-claude`).
    #[cfg(feature = "icono-claude")]
    Claude,
    Agente,
    Codex,
    Gemini,
    Consola,
    Subagente,
    Skill,
    Herramienta,
    Aviso,
    Pedido,
    Retomar,
    Plegar,
    Ir,
    Chat,
    Ojo,
    Carpeta,
    Copiar,
    Pin,
    Cerrar,
    Lapiz,
    DividirDerecha,
    DividirAbajo,
    Enlace,
    Imagen,
    Documento,
    Mas,
    Buscar,
    Memoria,
    Ok,
    Rama,
}

/// Sin la característica no existe `Icono::Claude`; este alias lo mantiene como ruta aunque no se use.
#[cfg(not(feature = "icono-claude"))]
impl Icono {
    #[allow(non_upper_case_globals)]
    pub const Claude: Icono = Icono::Agente;
}

impl Icono {
    /// Todos los iconos (con Claude solo si está la característica).
    pub const TODOS: &'static [Icono] = &[
        #[cfg(feature = "icono-claude")]
        Icono::Claude,
        Icono::Agente,
        Icono::Codex,
        Icono::Gemini,
        Icono::Consola,
        Icono::Subagente,
        Icono::Skill,
        Icono::Herramienta,
        Icono::Aviso,
        Icono::Pedido,
        Icono::Retomar,
        Icono::Plegar,
        Icono::Ir,
        Icono::Chat,
        Icono::Ojo,
        Icono::Carpeta,
        Icono::Copiar,
        Icono::Pin,
        Icono::Cerrar,
        Icono::Lapiz,
        Icono::DividirDerecha,
        Icono::DividirAbajo,
        Icono::Enlace,
        Icono::Imagen,
        Icono::Documento,
        Icono::Mas,
        Icono::Buscar,
        Icono::Memoria,
        Icono::Ok,
        Icono::Rama,
    ];

    /// Ruta del activo (`iconos/<nombre>.svg`) con la que GPUI lo pide a `activos`.
    pub fn ruta(self) -> &'static str {
        match self {
            #[cfg(feature = "icono-claude")]
            Icono::Claude => "iconos/claude.svg",
            Icono::Agente => "iconos/agente.svg",
            Icono::Codex => "iconos/codex.svg",
            Icono::Gemini => "iconos/gemini.svg",
            Icono::Consola => "iconos/consola.svg",
            Icono::Subagente => "iconos/subagente.svg",
            Icono::Skill => "iconos/skill.svg",
            Icono::Herramienta => "iconos/herramienta.svg",
            Icono::Aviso => "iconos/aviso.svg",
            Icono::Pedido => "iconos/pedido.svg",
            Icono::Retomar => "iconos/retomar.svg",
            Icono::Plegar => "iconos/plegar.svg",
            Icono::Ir => "iconos/ir.svg",
            Icono::Chat => "iconos/chat.svg",
            Icono::Ojo => "iconos/ojo.svg",
            Icono::Carpeta => "iconos/carpeta.svg",
            Icono::Copiar => "iconos/copiar.svg",
            Icono::Pin => "iconos/pin.svg",
            Icono::Cerrar => "iconos/cerrar.svg",
            Icono::Lapiz => "iconos/lapiz.svg",
            Icono::DividirDerecha => "iconos/div-d.svg",
            Icono::DividirAbajo => "iconos/div-a.svg",
            Icono::Enlace => "iconos/enlace.svg",
            Icono::Imagen => "iconos/imagen.svg",
            Icono::Documento => "iconos/doc.svg",
            Icono::Mas => "iconos/mas.svg",
            Icono::Buscar => "iconos/buscar.svg",
            Icono::Memoria => "iconos/memoria.svg",
            Icono::Ok => "iconos/ok.svg",
            Icono::Rama => "iconos/rama.svg",
        }
    }

    /// El SVG embebido.
    pub fn svg(self) -> &'static [u8] {
        match self {
            #[cfg(feature = "icono-claude")]
            Icono::Claude => include_bytes!("../recursos/claude.svg"),
            Icono::Agente => include_bytes!("../recursos/iconos/agente.svg"),
            Icono::Codex => include_bytes!("../recursos/iconos/codex.svg"),
            Icono::Gemini => include_bytes!("../recursos/iconos/gemini.svg"),
            Icono::Consola => include_bytes!("../recursos/iconos/consola.svg"),
            Icono::Subagente => include_bytes!("../recursos/iconos/subagente.svg"),
            Icono::Skill => include_bytes!("../recursos/iconos/skill.svg"),
            Icono::Herramienta => include_bytes!("../recursos/iconos/herramienta.svg"),
            Icono::Aviso => include_bytes!("../recursos/iconos/aviso.svg"),
            Icono::Pedido => include_bytes!("../recursos/iconos/pedido.svg"),
            Icono::Retomar => include_bytes!("../recursos/iconos/retomar.svg"),
            Icono::Plegar => include_bytes!("../recursos/iconos/plegar.svg"),
            Icono::Ir => include_bytes!("../recursos/iconos/ir.svg"),
            Icono::Chat => include_bytes!("../recursos/iconos/chat.svg"),
            Icono::Ojo => include_bytes!("../recursos/iconos/ojo.svg"),
            Icono::Carpeta => include_bytes!("../recursos/iconos/carpeta.svg"),
            Icono::Copiar => include_bytes!("../recursos/iconos/copiar.svg"),
            Icono::Pin => include_bytes!("../recursos/iconos/pin.svg"),
            Icono::Cerrar => include_bytes!("../recursos/iconos/cerrar.svg"),
            Icono::Lapiz => include_bytes!("../recursos/iconos/lapiz.svg"),
            Icono::DividirDerecha => include_bytes!("../recursos/iconos/div-d.svg"),
            Icono::DividirAbajo => include_bytes!("../recursos/iconos/div-a.svg"),
            Icono::Enlace => include_bytes!("../recursos/iconos/enlace.svg"),
            Icono::Imagen => include_bytes!("../recursos/iconos/imagen.svg"),
            Icono::Documento => include_bytes!("../recursos/iconos/doc.svg"),
            Icono::Mas => include_bytes!("../recursos/iconos/mas.svg"),
            Icono::Buscar => include_bytes!("../recursos/iconos/buscar.svg"),
            Icono::Memoria => include_bytes!("../recursos/iconos/memoria.svg"),
            Icono::Ok => include_bytes!("../recursos/iconos/ok.svg"),
            Icono::Rama => include_bytes!("../recursos/iconos/rama.svg"),
        }
    }
}

/// El SVG que corresponde a una ruta de activo, o `None` (también para cualquier ruta que no esté en la
/// tabla: no se lee nada del disco).
pub fn activo(ruta: &str) -> Option<&'static [u8]> {
    Icono::TODOS.iter().find(|i| i.ruta() == ruta).map(|i| i.svg())
}

/// Icono de un agente: Claude usa el símbolo oficial si está la característica; sin ella, el genérico.
pub fn icono_de_agente(a: TipoAgente) -> Icono {
    match a {
        TipoAgente::Claude if cfg!(feature = "icono-claude") => Icono::Claude,
        TipoAgente::Claude => Icono::Agente,
        TipoAgente::Codex => Icono::Codex,
        TipoAgente::Gemini => Icono::Gemini,
        TipoAgente::Consola => Icono::Consola,
    }
}

/// Forma del punto de estado de 12 px de la ficha: el estado nunca va solo en color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Punto {
    /// Relleno del color del estado (trabajando = azul que late, te necesita = ámbar).
    Lleno(ColorIcono),
    /// Anillo hueco (quieta).
    Anillo,
}

/// Punto de estado de una sesión; `None` sin sesión viva (cerrada o con un pedido encima): sin punto.
pub fn punto(e: EstadoProyecto) -> Option<Punto> {
    match e {
        EstadoProyecto::Trabajando => Some(Punto::Lleno(ColorIcono::Trabajando)),
        EstadoProyecto::Necesita => Some(Punto::Lleno(ColorIcono::Necesita)),
        EstadoProyecto::Quieta => Some(Punto::Anillo),
        EstadoProyecto::Cerrada | EstadoProyecto::TePiden => None,
    }
}

/// Cómo se ve la animación de una fila en un instante.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fase {
    /// Opacidad del punto de estado (latido).
    pub opacidad: f32,
    /// Posición del hilo en su recorrido (0..1); `None` si no hay hilo (nada trabaja).
    pub hilo: Option<f32>,
}

/// Latido y hilo en el instante `ms`. Quieto (opaco, sin hilo) salvo `trabajando`.
pub fn fase(ms: u64, trabajando: bool) -> Fase {
    if !trabajando {
        return Fase { opacidad: 1.0, hilo: None };
    }
    let t = std::f32::consts::TAU * (ms % CICLO_PULSO_MS) as f32 / CICLO_PULSO_MS as f32;
    Fase {
        opacidad: OPACIDAD_MIN + (1.0 - OPACIDAD_MIN) * (0.5 + 0.5 * t.cos()),
        hilo: Some((ms % CICLO_HILO_MS) as f32 / CICLO_HILO_MS as f32),
    }
}

/// Tramo `(x0, x1)` del hilo dentro de una fila de `ancho` px: un rectángulo del 30 % del ancho que
/// entra por la izquierda y sale por la derecha, siempre recortado a la fila.
pub fn tramo_hilo(hilo: f32, ancho: f32) -> (f32, f32) {
    let largo = ancho * LARGO_HILO;
    let ini = -largo + hilo * (ancho + largo);
    (ini.clamp(0.0, ancho), (ini + largo).clamp(0.0, ancho))
}

/// Qué token de color lleva el icono.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorIcono {
    Trabajando,
    Necesita,
    Quieta,
    /// Acaba de terminar: verde un momento.
    Correcto,
}

/// Color del icono de una sesión en ese estado. Una sesión que terminó hace menos de `VERDE_MS` y
/// está quieta se ve verde; trabajando o esperándote manda su propio color.
pub fn color(estado: EstadoProyecto, termino_hace_poco: bool) -> ColorIcono {
    match estado {
        EstadoProyecto::Trabajando => ColorIcono::Trabajando,
        EstadoProyecto::Necesita | EstadoProyecto::TePiden => ColorIcono::Necesita,
        EstadoProyecto::Quieta if termino_hace_poco => ColorIcono::Correcto,
        EstadoProyecto::Quieta | EstadoProyecto::Cerrada => ColorIcono::Quieta,
    }
}

/// ¿Terminó hace menos de `VERDE_MS`?
pub fn terminada_reciente(desde_ms: u64, ahora_ms: u64) -> bool {
    ahora_ms.saturating_sub(desde_ms) < VERDE_MS
}

/// Milisegundos desde la primera vez que se pide (el arranque, en la práctica): el reloj de todas las
/// animaciones. Es el reloj real, no un valor que fije cada cuadro: así un icono pintado por su cuenta
/// lleva la misma fase que los demás.
pub fn reloj() -> u64 {
    static INICIO: OnceLock<Instant> = OnceLock::new();
    INICIO.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// ¿Se anima este icono? Solo si la sesión trabaja y el icono está a la vista (barra lateral, franja y
/// pestaña activa); el de una pestaña oculta se ve quieto, con su color.
pub fn anima(estado: EstadoProyecto, a_la_vista: bool) -> bool {
    a_la_vista && estado == EstadoProyecto::Trabajando
}

/// ¿Alguna de estas sesiones terminó hace menos de `VERDE_MS`? `terminadas`: id -> instante (ms).
pub fn verde(ids: &[String], terminadas: &HashMap<String, u64>, ahora_ms: u64) -> bool {
    ids.iter().any(|id| terminadas.get(id).is_some_and(|&t| terminada_reciente(t, ahora_ms)))
}

/// Quita las que ya pasaron de `VERDE_MS`.
pub fn purgar(terminadas: &mut HashMap<String, u64>, ahora_ms: u64) {
    terminadas.retain(|_, &mut t| terminada_reciente(t, ahora_ms));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texto(i: Icono) -> &'static str {
        std::str::from_utf8(i.svg()).unwrap()
    }

    #[test]
    fn todos_los_svg_son_de_16_px_con_trazo_de_1_5() {
        for i in Icono::TODOS.iter().filter(|i| i.ruta() != "iconos/claude.svg") {
            let t = texto(*i);
            assert!(t.starts_with("<svg ") && t.trim_end().ends_with("</svg>"), "{i:?}");
            assert!(t.contains("viewBox=\"0 0 16 16\"") && t.contains("stroke-width=\"1.5\""), "{i:?}");
            assert!(!t.contains("<script") && !t.contains("href"), "{i:?}: un icono no lleva scripts ni referencias");
        }
    }

    #[test]
    fn las_rutas_de_los_activos_son_unicas_y_se_resuelven() {
        let mut rutas: Vec<&str> = Icono::TODOS.iter().map(|i| i.ruta()).collect();
        rutas.sort_unstable();
        rutas.dedup();
        assert_eq!(rutas.len(), Icono::TODOS.len());
        for i in Icono::TODOS {
            assert_eq!(activo(i.ruta()), Some(i.svg()), "{i:?}");
        }
        assert_eq!(activo("iconos/no-existe.svg"), None);
        assert_eq!(activo("../Cargo.toml"), None);
    }

    #[test]
    fn el_icono_de_claude_es_el_oficial_solo_con_la_caracteristica() {
        let g = icono_de_agente(TipoAgente::Claude);
        if cfg!(feature = "icono-claude") {
            assert_eq!(g, Icono::Claude);
            let t = texto(Icono::Claude);
            // Archivo de la carpeta de recursos de proyecto de Anthropic (Claude Spark), sin tocar.
            assert!(t.contains("viewBox=\"0 0 94 94\"") && t.contains("<path"), "{t}");
        } else {
            assert_eq!(g, Icono::Agente, "sin la caracteristica se usa el icono generico");
        }
    }

    #[cfg(not(feature = "icono-claude"))]
    #[test]
    fn sin_la_caracteristica_no_hay_svg_ni_ruta_de_claude() {
        assert!(Icono::TODOS.iter().all(|i| i.ruta() != "iconos/claude.svg"));
        assert_eq!(activo("iconos/claude.svg"), None);
        assert_eq!(icono_de_agente(TipoAgente::Claude), Icono::Agente);
    }

    #[test]
    fn cada_agente_tiene_su_icono() {
        assert_eq!(icono_de_agente(TipoAgente::Codex), Icono::Codex);
        assert_eq!(icono_de_agente(TipoAgente::Gemini), Icono::Gemini);
        assert_eq!(icono_de_agente(TipoAgente::Consola), Icono::Consola);
    }

    #[test]
    fn el_punto_de_estado_lleva_forma_y_no_solo_color() {
        use EstadoProyecto::*;
        assert_eq!(punto(Trabajando), Some(Punto::Lleno(ColorIcono::Trabajando)));
        assert_eq!(punto(Necesita), Some(Punto::Lleno(ColorIcono::Necesita)));
        assert_eq!(punto(Quieta), Some(Punto::Anillo));
        assert_eq!(punto(Cerrada), None);
        assert_eq!(punto(TePiden), None, "sin sesion no hay punto: el pedido se dice con su linea");
    }

    #[test]
    fn el_hilo_solo_corre_en_lo_que_trabaja_y_nunca_se_sale_de_la_fila() {
        assert_eq!(fase(1234, false).hilo, None);
        for ms in (0..7000).step_by(53) {
            let h = fase(ms, true).hilo.expect("trabajando lleva hilo");
            assert!((0.0..1.0).contains(&h), "{ms}: {h}");
            let (x0, x1) = tramo_hilo(h, 200.0);
            assert!(0.0 <= x0 && x0 <= x1 && x1 <= 200.0, "{h}: {x0}..{x1}");
        }
        // Al empezar el recorrido no se ve; a mitad si, y mide el 30 % de la fila.
        let (a, b) = tramo_hilo(0.0, 200.0);
        assert_eq!(a, b);
        let (a, b) = tramo_hilo(0.5, 200.0);
        assert!((b - a - 60.0).abs() < 1e-3, "{a}..{b}");
    }

    #[test]
    fn el_hilo_da_una_vuelta_cada_8_cuadros() {
        assert_eq!(CICLO_HILO_MS, 8 * INTERVALO_MS);
        let h: Vec<f32> = (0..8).map(|k| fase(k * INTERVALO_MS, true).hilo.unwrap()).collect();
        assert!(h.windows(2).all(|w| w[1] > w[0]), "{h:?}");
    }

    #[test]
    fn solo_se_anima_lo_que_trabaja() {
        for ms in [0, 123, 5000, 99_999] {
            assert_eq!(fase(ms, false), Fase { opacidad: 1.0, hilo: None }, "quieta en {ms}");
        }
    }

    #[test]
    fn el_pulso_dura_1_6_s_y_nunca_baja_del_minimo() {
        assert_eq!(fase(0, true).opacidad, 1.0);
        assert!((fase(800, true).opacidad - OPACIDAD_MIN).abs() < 1e-4, "el punto más bajo es a mitad del ciclo");
        assert!((fase(CICLO_PULSO_MS, true).opacidad - fase(0, true).opacidad).abs() < 1e-4);
        assert!((fase(CICLO_PULSO_MS * 5 + 300, true).opacidad - fase(300, true).opacidad).abs() < 1e-4);
        for ms in (0..4000).step_by(37) {
            let o = fase(ms, true).opacidad;
            assert!((OPACIDAD_MIN - 1e-4..=1.0 + 1e-4).contains(&o), "{ms}: {o}");
        }
    }

    #[test]
    fn el_pulso_cae_en_cuatro_pasos_exactos_por_ciclo() {
        // Cada cuadro cuesta ~25 ms de CPU: se anima a 2,5 cuadros/s y el ciclo de 1,6 s son 4 cuadros,
        // así que el pulso cae siempre en las mismas fases (nada de saltos irregulares).
        assert_eq!(CICLO_PULSO_MS, 4 * INTERVALO_MS);
        let medio = OPACIDAD_MIN + (1.0 - OPACIDAD_MIN) / 2.0;
        let o: Vec<f32> = (0..4).map(|k| fase(k * INTERVALO_MS, true).opacidad).collect();
        assert!((o[0] - 1.0).abs() < 1e-4 && (o[1] - medio).abs() < 1e-4 && (o[2] - OPACIDAD_MIN).abs() < 1e-4 && (o[3] - medio).abs() < 1e-4, "{o:?}");
    }


    #[test]
    fn colores_por_estado() {
        use EstadoProyecto::*;
        assert_eq!(color(Trabajando, false), ColorIcono::Trabajando);
        assert_eq!(color(Trabajando, true), ColorIcono::Trabajando);
        assert_eq!(color(Necesita, false), ColorIcono::Necesita);
        assert_eq!(color(Necesita, true), ColorIcono::Necesita, "te espera manda sobre el verde");
        assert_eq!(color(Quieta, false), ColorIcono::Quieta);
        assert_eq!(color(Quieta, true), ColorIcono::Correcto);
    }

    #[test]
    fn el_verde_dura_5_segundos() {
        assert!(terminada_reciente(1000, 1000));
        assert!(terminada_reciente(1000, 5999));
        assert!(!terminada_reciente(1000, 6000));
        assert!(!terminada_reciente(1000, 60_000));
        // Un reloj que va hacia atrás no rompe nada.
        assert!(terminada_reciente(5000, 1000));
    }

    #[test]
    fn verde_si_alguna_sesion_termino_hace_poco() {
        let mut t: HashMap<String, u64> = HashMap::new();
        t.insert("a".into(), 10_000);
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(verde(&ids(&["x", "a"]), &t, 12_000));
        assert!(!verde(&ids(&["a"]), &t, 15_000), "pasados 5 s vuelve a quieta");
        assert!(!verde(&ids(&["x"]), &t, 12_000));
        assert!(!verde(&[], &t, 12_000));
        // Lo caducado se retira.
        t.insert("b".into(), 1_000);
        purgar(&mut t, 12_000);
        assert_eq!(t.len(), 1);
        assert!(t.contains_key("a"));
        purgar(&mut t, 16_000);
        assert!(t.is_empty());
    }

    #[test]
    fn el_reloj_avanza_solo() {
        let a = reloj();
        std::thread::sleep(std::time::Duration::from_millis(30));
        let b = reloj();
        assert!(b >= a + 25, "{a} -> {b}");
    }

    #[test]
    fn solo_anima_el_que_esta_a_la_vista() {
        use EstadoProyecto::*;
        assert!(anima(Trabajando, true));
        assert!(!anima(Trabajando, false), "una pestaña oculta se ve quieta aunque trabaje");
        assert!(!anima(Quieta, true) && !anima(Necesita, true));
    }

}

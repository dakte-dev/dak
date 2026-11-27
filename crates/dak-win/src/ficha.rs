//! Ficha de agente (`.tile` con su punto `.pt`) e iconos SVG tintados con el tema.
//!
//! La ficha es un cuadrado redondeado con el icono del agente y, en la esquina, un punto de estado de
//! 12 px (a 32 px de ficha) con borde del color del fondo: trabajando = azul que late, te necesita =
//! ámbar, quieta = anillo hueco, cerrada = sin punto. El estado nunca va solo en color: la fila
//! también lo dice con una palabra.

use crate::iconos::{self, ColorIcono, Icono, Punto};
use crate::tema;
use crate::vista_modelo::EstadoProyecto;
use dak_proto::TipoAgente;
use gpui::{div, prelude::*, px, rgb, svg, AnyElement, Svg};

/// Un icono del juego, de `tam` px y del color `color` (`0xRRGGBB`).
pub fn icono(i: Icono, tam: f32, color: u32) -> Svg {
    svg().path(i.ruta()).size(px(tam)).flex_none().text_color(rgb(color))
}

/// Color del tema de un `ColorIcono`.
pub fn color_de(c: ColorIcono) -> u32 {
    match c {
        ColorIcono::Trabajando => tema::p().trabajando,
        ColorIcono::Necesita => tema::p().necesita,
        ColorIcono::Quieta => tema::p().quieta,
        ColorIcono::Correcto => tema::p().correcto,
    }
}

/// Punto de estado de `d` px; `anillo`: color del fondo sobre el que se apoya (el borde lo recorta de
/// la ficha). `None` si el estado no lleva punto. `animar`: late solo si trabaja y está a la vista.
pub fn punto_estado(estado: EstadoProyecto, verde: bool, animar: bool, anillo: u32, d: f32) -> Option<AnyElement> {
    let borde = (d * 0.2).max(1.5);
    let base = div().size(px(d)).flex_none().rounded_full().border(px(borde)).border_color(rgb(anillo));
    let fase = iconos::fase(iconos::reloj(), iconos::anima(estado, animar));
    let color = color_de(iconos::color(estado, verde));
    Some(match iconos::punto(estado)? {
        Punto::Lleno(_) => base.bg(rgb(color)).opacity(fase.opacidad).into_any_element(),
        // Quieta: anillo hueco (relleno del fondo y un aro de 1,5 px del color). Recién terminada, aro verde.
        Punto::Anillo => base
            .bg(rgb(anillo))
            .child(div().size_full().rounded_full().border(px(1.5)).border_color(rgb(color)))
            .into_any_element(),
    })
}

/// Ficha de agente de `tam` px. `fondo_ficha`: relleno del cuadrado (`None` = transparente, para las
/// cerradas). Sin sesión viva (`Cerrada`, `TePiden`) el icono se atenúa y no hay punto.
pub fn ficha(agente: TipoAgente, estado: EstadoProyecto, verde: bool, animar: bool, anillo: u32, fondo_ficha: Option<u32>, tam: f32) -> AnyElement {
    let viva = iconos::punto(estado).is_some();
    let glifo = iconos::icono_de_agente(agente);
    // El color de proyecto solo existe (y solo se usa) con la característica `icono-claude`.
    #[cfg(feature = "icono-claude")]
    let color = if glifo == Icono::Claude { tema::p().logo_claude } else { tema::p().texto_2 };
    #[cfg(not(feature = "icono-claude"))]
    let color = tema::p().texto_2;
    let radio = (tam * 0.28).round();
    let mut f = div()
        .relative()
        .size(px(tam))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(radio))
        .border_1()
        .border_color(if fondo_ficha.is_some() { rgb(tema::p().borde) } else { gpui::rgba(0) });
    if let Some(bg) = fondo_ficha {
        f = f.bg(rgb(bg));
    }
    let ico = icono(glifo, (tam * 0.5).round(), color);
    f = f.child(div().opacity(if viva { 1.0 } else { 0.55 }).child(ico));
    if let Some(p) = punto_estado(estado, verde, animar, anillo, (tam * 0.375).round()) {
        let fuera = -(tam * 0.125).round();
        f = f.child(div().absolute().right(px(fuera)).bottom(px(fuera)).child(p));
    }
    f.into_any_element()
}

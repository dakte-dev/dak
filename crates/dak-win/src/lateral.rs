//! Barra lateral de proyectos (diseño, dirección A «Calma»: `.lat`, `.fila`, `.tile`, `.grp`).
//!
//! Plana: bordes de 1 px y rellenos, sin sombras. Cada proyecto es una fila de dos líneas con su ficha de
//! agente, el nombre, la píldora de modelo y el estado a la derecha; debajo, lo que te espera. Las
//! secciones («Activas», «Otras sesiones», «Cerradas») se pliegan. Los datos ya vienen repartidos,
//! filtrados por la búsqueda y con las fijadas arriba (`vista_modelo::secciones`).

use crate::busqueda::Busqueda;
use crate::ficha;
use crate::iconos::{self, Icono};
use crate::tema;
use crate::vista_modelo::{etiqueta_modelo, etiqueta_otra, resumen_cerradas, EstadoProyecto, EtiquetaModelo, FilaProyecto, Modelo, OtraSesion, Secciones, TipoModelo};
use dak_proto::TipoAgente;
use gpui::{div, prelude::*, px, relative, rgb, rgba, AnyElement, App, ClickEvent, FontWeight, MouseButton, MouseDownEvent, SharedString, Transformation, Window};
use std::collections::HashMap;

/// Un grupo plegable de la barra.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grupo {
    Activas,
    Otras,
    Cerradas,
}

pub type AlClic = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
/// Manejador del clic derecho (abre el menú contextual en la posición del ratón).
pub type AlMenu = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;

/// Icono del agente en una ficha pequeña (22 px) con su punto de estado; las fichas grandes de la barra
/// lateral se piden directamente a `ficha::ficha`. Claude usa el símbolo oficial (ver `iconos`).
pub fn icono_agente(agente: TipoAgente, estado: EstadoProyecto, verde: bool, animar: bool) -> AnyElement {
    ficha::ficha(agente, estado, verde, animar, tema::p().fondo_barras, Some(tema::p().superficie), 22.0)
}

fn color_modelo(t: TipoModelo) -> u32 {
    match t {
        TipoModelo::Opus => tema::p().modelo_opus,
        TipoModelo::Sonnet => tema::p().modelo_sonnet,
        TipoModelo::Haiku => tema::p().modelo_haiku,
        TipoModelo::Otro => tema::p().modelo_otro,
    }
}

/// Píldora de texto pequeño: relleno del color al 14 % (préstamo de la dirección C).
fn pildora(texto: &'static str, color: u32) -> AnyElement {
    div()
        .flex_none()
        .px(px(7.))
        .rounded(px(9.))
        .bg(rgba(tema::con_alfa(color, 0x24)))
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(11.))
        .line_height(px(17.))
        .text_color(rgb(color))
        .child(texto)
        .into_any_element()
}

/// Etiqueta de modelo («Opus», «Sonnet»...) como píldora con el tono de su familia.
pub fn etiqueta_vista(e: EtiquetaModelo) -> AnyElement {
    pildora(e.texto, color_modelo(e.tipo))
}

/// Como `etiqueta_vista`, a partir del modelo tal como lo informa Claude; sin etiqueta si no se conoce.
pub fn etiqueta_modelo_vista(modelo: Option<&str>) -> Option<AnyElement> {
    etiqueta_modelo(modelo).map(etiqueta_vista)
}

fn texto(s: &str) -> SharedString {
    SharedString::from(s.to_string())
}

/// Color del texto de estado (los `*_t`, AA en cada tema).
fn color_estado(e: EstadoProyecto, verde: bool) -> u32 {
    match e {
        EstadoProyecto::Necesita | EstadoProyecto::TePiden => tema::p().necesita_t,
        EstadoProyecto::Trabajando => tema::p().trabajando_t,
        EstadoProyecto::Quieta if verde => tema::p().correcto_t,
        EstadoProyecto::Quieta => tema::p().texto_2,
        EstadoProyecto::Cerrada => tema::p().texto_3,
    }
}

/// Hilo fino que recorre la base de la fila mientras la sesión trabaja (solo si hay que animar).
fn hilo(estado: EstadoProyecto, animar: bool) -> Option<AnyElement> {
    let h = iconos::fase(iconos::reloj(), iconos::anima(estado, animar)).hilo?;
    let (a, b) = iconos::tramo_hilo(h, 1.0);
    Some(
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(px(2.))
            .child(div().absolute().left(relative(a)).w(relative(b - a)).h_full().bg(rgb(tema::p().trabajando)))
            .into_any_element(),
    )
}

/// «Retomar…»: botón discreto que abre la lista de conversaciones recientes del proyecto. Solo se ve al
/// pasar el ratón por la fila (grupo `proyecto-fila`), para no ensuciar la barra ni tapar sus textos.
fn boton_retomar(id: (&'static str, usize), al_clic: AlClic) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(4.))
        .px(px(6.))
        .py(px(1.))
        .rounded(px(6.))
        .bg(rgb(tema::p().superficie_2))
        .border_1()
        .border_color(rgb(tema::p().borde_fuerte))
        .text_size(px(11.5))
        .text_color(rgb(tema::p().texto_2))
        // Oculto (no se pinta) salvo con el ratón sobre la fila: con opacidad 0 se pintaría igual en cada cuadro.
        .invisible()
        .group_hover("proyecto-fila", |s| s.visible())
        .hover(|s| s.text_color(rgb(tema::p().texto_ui)))
        .on_click(al_clic)
        .child(ficha::icono(Icono::Retomar, 12., tema::p().texto_2))
        .child("Retomar")
}

/// Segunda línea «2 te esperan · la más vieja hace 6 d»: si es vieja, el último tramo («6 d») va en ámbar.
fn linea_espera(t: &str, vieja: bool) -> AnyElement {
    let base = div().mt(px(2.)).text_size(px(11.5)).line_height(px(15.5)).text_color(rgb(tema::p().texto_2));
    if vieja {
        if let Some(i) = t.rfind("hace ") {
            let (a, b) = t.split_at(i + 5);
            return base.flex().child(texto(a)).child(div().font_weight(FontWeight::MEDIUM).text_color(rgb(tema::p().necesita_t)).child(texto(b))).into_any_element();
        }
        return base.text_color(rgb(tema::p().necesita_t)).child(texto(t)).into_any_element();
    }
    base.child(texto(t)).into_any_element()
}

/// Línea con icono (aviso o pedido) y texto del color dado.
fn linea_con_icono(icono: Icono, color: u32, t: &str, mt: f32) -> AnyElement {
    div()
        .flex()
        .items_start()
        .gap(px(6.))
        .mt(px(mt))
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(rgb(color))
        .child(div().mt(px(1.5)).child(ficha::icono(icono, 13., color)))
        .child(div().flex_1().min_w_0().line_clamp(2).text_ellipsis().child(texto(t)))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn fila(i: usize, f: &FilaProyecto, seleccionada: bool, verde: bool, fijada: bool, al_clic: AlClic, al_boton: AlClic, al_retomar: AlClic, al_menu: AlMenu) -> AnyElement {
    let cerrada = matches!(f.estado, EstadoProyecto::Cerrada | EstadoProyecto::TePiden);
    let anillo = if seleccionada { tema::p().superficie } else { tema::p().fondo_barras };
    let fondo_ficha = if cerrada { None } else { Some(if seleccionada { tema::p().superficie_2 } else { tema::p().superficie }) };
    let tile = ficha::ficha(f.agente.unwrap_or(TipoAgente::Claude), f.estado, verde, true, anillo, fondo_ficha, 32.);
    let mut cuerpo = div()
        .flex_1()
        .min_w_0()
        .flex_col()
        .flex()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .font_weight(if cerrada { FontWeight::MEDIUM } else { FontWeight::SEMIBOLD })
                        .text_size(px(13.5))
                        .line_height(px(19.))
                        .text_color(rgb(if cerrada { tema::p().texto_2 } else { tema::p().texto_ui }))
                        .child(texto(&f.nombre)),
                )
                .children(fijada.then(|| div().flex_none().child(ficha::icono(Icono::Pin, 11., tema::p().texto_3))))
                .children(etiqueta_modelo_vista(f.modelo.as_deref()))
                .child(
                    div()
                        .ml_auto()
                        .flex_none()
                        .text_size(px(11.5))
                        .text_color(rgb(color_estado(f.estado, verde)))
                        .child(SharedString::from(f.etiqueta)),
                ),
        );
    if let Some((t, vieja)) = &f.espera_texto {
        cuerpo = cuerpo.child(linea_espera(t, *vieja));
    }
    if let Some(c) = &f.cierre {
        cuerpo = cuerpo.child(div().mt(px(2.)).text_size(px(11.5)).line_height(px(15.5)).text_color(rgb(tema::p().texto_3)).child(texto(c)));
    }
    // Solo aparece si pasa de 500 MB, y entonces en ámbar.
    if let Some(c) = &f.conversaciones {
        cuerpo = cuerpo.child(div().mt(px(2.)).text_size(px(11.5)).line_height(px(15.5)).text_color(rgb(tema::p().necesita_t)).whitespace_nowrap().overflow_hidden().child(texto(c)));
    }
    for a in &f.avisos {
        let color = if a.urgente { tema::p().urgente_t } else { tema::p().necesita_t };
        cuerpo = cuerpo.child(linea_con_icono(Icono::Aviso, color, &a.texto, 3.));
    }
    // Pedidos de otros proyectos, en ámbar, bajo la fila; el botón actúa sobre el proyecto.
    for linea in &f.pedidos {
        cuerpo = cuerpo.child(linea_con_icono(Icono::Pedido, tema::p().necesita_t, linea.trim_start_matches('\u{21b3}').trim_start(), 6.));
    }
    if f.mas_pedidos > 0 {
        cuerpo = cuerpo.child(div().mt(px(2.)).text_size(px(12.)).text_color(rgb(tema::p().necesita_t)).child(SharedString::from(format!("+{}", f.mas_pedidos))));
    }
    if let Some(b) = f.boton {
        cuerpo = cuerpo.child(
            div().mt(px(7.)).flex().child(
                div()
                    .id(("proyecto-boton", i))
                    .cursor_pointer()
                    .px(px(11.))
                    .py(px(3.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(rgba(tema::con_alfa(tema::p().necesita, 0xb3)))
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(tema::p().necesita_t))
                    .hover(|s| s.bg(rgba(tema::con_alfa(tema::p().necesita, 0x29))))
                    .on_click(al_boton)
                    .child(b),
            ),
        );
    }
    div()
        .id(("proyecto", i))
        .group("proyecto-fila")
        .cursor_pointer()
        .hover(|s| s.bg(rgba(tema::con_alfa(tema::p().superficie, 0xa6))))
        .on_click(al_clic)
        .on_mouse_down(MouseButton::Right, al_menu)
        .relative()
        .overflow_hidden()
        .flex()
        // La ficha va arriba, con la primera línea (el nombre), como en el diseño: si la fila es alta (con
        // pedidos o avisos) no se centra respecto a todo el bloque.
        .items_start()
        .gap(px(10.))
        .pl(px(10.))
        .pr(px(8.))
        .py(px(if cerrada { 6. } else { 8. }))
        .my(px(1.))
        .rounded(px(9.))
        .when(seleccionada, |d| {
            // Fondo y barra de acento de 3 px a la izquierda.
            d.bg(rgb(tema::p().superficie)).child(div().absolute().left_0().top(px(11.)).bottom(px(11.)).w(px(3.)).rounded_r(px(3.)).bg(rgb(tema::p().acento)))
        })
        .child(tile)
        .child(cuerpo)
        .children(hilo(f.estado, true))
        .child(boton_retomar(("retomar", i), al_retomar).absolute().right(px(8.)).bottom(px(6.)))
        .into_any_element()
}

/// Encabezado de grupo plegable: chevron, título, y a la derecha un contador o los chips.
fn encabezado(id: &'static str, titulo: &str, cuenta: Option<String>, chips: Vec<(String, u32)>, abierto: bool, al_clic: AlClic) -> AnyElement {
    let mut chevron = ficha::icono(Icono::Plegar, 12., tema::p().texto_3);
    if !abierto {
        chevron = chevron.with_transformation(Transformation::rotate(gpui::radians(-std::f32::consts::FRAC_PI_2)));
    }
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(6.))
        .mx(px(0.))
        .px(px(10.))
        .pt(px(12.))
        .pb(px(5.))
        .rounded(px(6.))
        .cursor_pointer()
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(11.5))
        .text_color(rgb(tema::p().texto_3))
        .hover(|s| s.text_color(rgb(tema::p().texto_2)))
        .on_click(al_clic)
        .child(chevron)
        .child(texto(titulo))
        .children((!chips.is_empty()).then(|| {
            div().ml_auto().flex().items_center().gap(px(6.)).children(chips.into_iter().map(|(t, c)| {
                div().px(px(6.)).rounded(px(9.)).bg(rgba(tema::con_alfa(c, 0x29))).text_size(px(10.5)).line_height(px(16.)).font_weight(FontWeight::MEDIUM).text_color(rgb(c)).child(SharedString::from(t))
            }))
        }))
        .children(cuenta.map(|c| div().ml_auto().child(SharedString::from(c))))
        .into_any_element()
}

/// Una sesión viva que no es de ningún proyecto: ficha, nombre, etiqueta (modelo o agente) y estado.
fn fila_otra(k: usize, o: &OtraSesion, nombre: &str, verde: bool, al_clic: AlClic, al_menu: AlMenu) -> AnyElement {
    let anillo = tema::p().fondo_barras;
    let tile = ficha::ficha(o.agente, o.estado, verde, true, anillo, Some(tema::p().superficie), 32.);
    let etiqueta = match o.estado {
        EstadoProyecto::Necesita => "te necesita",
        EstadoProyecto::Trabajando => "trabajando",
        _ => "quieta",
    };
    let e = etiqueta_otra(o);
    let color_pildora = e.tipo.map(color_modelo).unwrap_or(tema::p().texto_2);
    div()
        .id(("otra", k))
        .when(o.panel.is_some(), |d| d.cursor_pointer().on_click(al_clic))
        .on_mouse_down(MouseButton::Right, al_menu)
        .hover(|s| s.bg(rgba(tema::con_alfa(tema::p().superficie, 0xa6))))
        .relative()
        .overflow_hidden()
        .flex()
        .items_center()
        .gap(px(10.))
        .pl(px(10.))
        .pr(px(8.))
        .py(px(8.))
        .my(px(1.))
        .rounded(px(9.))
        .child(tile)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().overflow_hidden().whitespace_nowrap().font_weight(FontWeight::SEMIBOLD).text_size(px(13.5)).text_color(rgb(tema::p().texto_ui)).child(texto(nombre)))
                .child(pildora(e.texto, color_pildora))
                .child(div().ml_auto().flex_none().text_size(px(11.5)).text_color(rgb(color_estado(o.estado, verde))).child(SharedString::from(etiqueta))),
        )
        .children(hilo(o.estado, true))
        .into_any_element()
}

/// Línea de un proyecto cerrado del pliegue: nombre y, si algo le espera, un número ámbar.
fn fila_cerrada(i: usize, f: &FilaProyecto, fijada: bool, al_clic: AlClic, al_retomar: AlClic, al_menu: AlMenu) -> AnyElement {
    let tile = ficha::ficha(TipoAgente::Claude, EstadoProyecto::Cerrada, false, false, tema::p().fondo_barras, None, 32.);
    div()
        .id(("cerrada", i))
        .group("proyecto-fila")
        .cursor_pointer()
        .hover(|s| s.bg(rgba(tema::con_alfa(tema::p().superficie, 0xa6))))
        .on_click(al_clic)
        .on_mouse_down(MouseButton::Right, al_menu)
        .flex()
        .items_center()
        .gap(px(10.))
        .pl(px(10.))
        .pr(px(8.))
        .py(px(6.))
        .rounded(px(9.))
        .child(tile)
        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().font_weight(FontWeight::MEDIUM).text_size(px(13.5)).text_color(rgb(tema::p().texto_2)).child(texto(&f.nombre)))
        .children(fijada.then(|| div().flex_none().child(ficha::icono(Icono::Pin, 11., tema::p().texto_3))))
        .when(f.espera > 0, |d| {
            d.child(
                div()
                    .flex_none()
                    .px(px(7.))
                    .rounded(px(9.))
                    .bg(rgba(tema::con_alfa(tema::p().necesita, 0x29)))
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(11.))
                    .line_height(px(17.))
                    .text_color(rgb(tema::p().necesita_t))
                    .child(SharedString::from(f.espera.to_string())),
            )
        })
        .child(boton_retomar(("retomar-cerrada", i), al_retomar))
        .into_any_element()
}

/// Botón cuadrado de 26 px con un icono (buscar, nuevo proyecto) de la cabecera.
fn boton_icono(id: &'static str, icono: Icono, al_clic: AlClic) -> AnyElement {
    div()
        .id(id)
        .size(px(26.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(7.))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(tema::p().superficie)))
        .on_click(al_clic)
        .child(ficha::icono(icono, 15., tema::p().texto_2))
        .into_any_element()
}

/// Campo de búsqueda: texto escrito (o la sugerencia), con un cursor mientras tiene el teclado.
fn campo_busqueda(b: &Busqueda) -> AnyElement {
    let abierta = b.abierta();
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(30.))
        .mx(px(4.))
        .mb(px(6.))
        .px(px(9.))
        .rounded(px(8.))
        .bg(rgb(tema::p().superficie))
        .border_1()
        .border_color(rgb(if abierta { tema::p().acento } else { tema::p().borde_fuerte }))
        .text_size(px(12.5))
        .child(ficha::icono(Icono::Buscar, 14., tema::p().texto_3))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(rgb(if b.texto().is_empty() { tema::p().texto_3 } else { tema::p().texto_ui }))
                .child(if b.texto().is_empty() { SharedString::from(format!("Buscar {}\u{2026}", crate::vocab::singular_min())) } else { texto(b.texto()) }),
        )
        .children(abierta.then(|| div().w(px(1.5)).h(px(14.)).bg(rgb(tema::p().acento))))
        .child(div().flex_none().font_family(tema::FUENTE_TERM).text_size(px(10.5)).text_color(rgb(tema::p().texto_3)).child(if abierta { "Esc" } else { "\u{d7}" }))
        .into_any_element()
}

/// Lo que la barra necesita para pintarse.
pub struct Entrada<'a> {
    pub modelo: &'a Modelo,
    /// Ya repartido, filtrado y con las fijadas arriba.
    pub secciones: &'a Secciones,
    /// Panel con foco: su proyecto va seleccionado.
    pub foco: Option<u32>,
    pub fijadas: &'a [String],
    pub terminadas: &'a HashMap<String, u64>,
    pub activas_abiertas: bool,
    pub otras_abiertas: bool,
    pub cerradas_abiertas: bool,
    pub busqueda: &'a Busqueda,
    /// Nombre que se enseña de cada sesión de `modelo.otras` (título del panel; repetidas con su pestaña).
    pub nombres_otras: &'a [String],
    /// La lista de proyectos está vacía y no hay fuente que la llene: se enseña cómo añadirlos.
    pub ayuda_vacia: bool,
    /// Falta el archivo de ajustes de Dak: la ayuda de la barra vacía lo dice.
    pub falta_instalar: bool,
}

/// Ayuda de la barra vacía: dónde se añaden los proyectos y un botón que abre `config.toml`.
fn ayuda_vacia(al_configuracion: AlClic, falta_instalar: bool) -> AnyElement {
    div()
        .mx(px(4.))
        .mt(px(4.))
        .mb(px(8.))
        .p(px(12.))
        .rounded(px(10.))
        .border_1()
        .border_color(rgb(tema::p().borde))
        .bg(rgb(tema::p().superficie))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(13.)).text_color(rgb(tema::p().texto_ui)).child(SharedString::from(format!("A\u{fa}n no hay {}", crate::vocab::plural_min()))))
        .child(
            div()
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(rgb(tema::p().texto_2))
                .child("A\u{f1}ade tus proyectos en config.toml, o escribe \u{ab}dak proyecto a\u{f1}adir\u{bb} dentro de la carpeta de cada uno. Tambi\u{e9}n puedes guardar una sesi\u{f3}n de \u{ab}Otras sesiones\u{bb} con clic derecho."),
        )
        .children(falta_instalar.then(|| {
            div().text_size(px(12.)).line_height(px(17.)).text_color(rgb(tema::p().necesita_t)).child(crate::vista_modelo::AVISO_FALTA_INSTALAR)
        }))
        .child(
            div().flex().child(
                div()
                    .id("abrir-configuracion")
                    .cursor_pointer()
                    .px(px(11.))
                    .py(px(4.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(rgb(tema::p().acento))
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(tema::p().acento))
                    .hover(|s| s.bg(rgba(tema::con_alfa(tema::p().acento, 0x29))))
                    .on_click(al_configuracion)
                    .child("Abrir configuraci\u{f3}n"),
            ),
        )
        .into_any_element()
}

/// La barra lateral completa. `al_clic(i)` da el manejador del clic en la fila `i` de `modelo.filas`
/// (enfocar o abrir el proyecto); `al_boton(i)`, el de «Levantar» / «Ir»; `al_retomar(i)`, el de
/// «Retomar…»; `al_otra(k)`, el de la otra sesión `k`; `al_grupo(g)`, el de plegar o desplegar un
/// grupo; `al_buscar`, el del botón de la lupa; `al_nueva`, el del «+»; `al_menu_proyecto(i)` y
/// `al_menu_otra(k)`, los del clic derecho sobre un proyecto o una otra sesión; `al_configuracion`, el del
/// botón «Abrir configuración» de la ayuda de la barra vacía.
#[allow(clippy::too_many_arguments)]
pub fn barra_lateral(
    e: &Entrada,
    mut al_clic: impl FnMut(usize) -> AlClic,
    mut al_boton: impl FnMut(usize) -> AlClic,
    mut al_retomar: impl FnMut(usize) -> AlClic,
    mut al_otra: impl FnMut(usize) -> AlClic,
    mut al_grupo: impl FnMut(Grupo) -> AlClic,
    al_buscar: AlClic,
    al_nueva: AlClic,
    mut al_menu_proyecto: impl FnMut(usize) -> AlMenu,
    mut al_menu_otra: impl FnMut(usize) -> AlMenu,
    al_configuracion: AlClic,
) -> AnyElement {
    let ahora = iconos::reloj();
    let (izq, der) = &e.modelo.pie;
    let s = e.secciones;
    let filas = &e.modelo.filas;
    let filtrando = e.busqueda.filtrando();
    let fijada = |i: usize| e.fijadas.contains(&filas[i].slug);
    let verde = |i: usize| iconos::verde(&filas[i].session_ids, e.terminadas, ahora);
    let completa = |i: usize, al_clic: AlClic, al_boton: AlClic, al_retomar: AlClic, al_menu: AlMenu| {
        let f = &filas[i];
        fila(i, f, e.foco.is_some_and(|p| f.paneles.contains(&p)), verde(i), fijada(i), al_clic, al_boton, al_retomar, al_menu)
    };

    let mut lista = div().id("proyectos").flex_1().min_h_0().overflow_y_scroll();
    if e.ayuda_vacia {
        lista = lista.child(ayuda_vacia(al_configuracion, e.falta_instalar));
    }
    if !s.activas.is_empty() {
        lista = lista.child(encabezado("activas-cab", "Activas", Some(s.activas.len().to_string()), vec![], e.activas_abiertas, al_grupo(Grupo::Activas)));
        if e.activas_abiertas {
            for &i in &s.activas {
                lista = lista.child(completa(i, al_clic(i), al_boton(i), al_retomar(i), al_menu_proyecto(i)));
            }
        }
    }
    if !s.otras.is_empty() {
        lista = lista.child(encabezado("otras-cab", "Otras sesiones", Some(s.otras.len().to_string()), vec![], e.otras_abiertas, al_grupo(Grupo::Otras)));
        if e.otras_abiertas {
            for &k in &s.otras {
                let o = &e.modelo.otras[k];
                let v = iconos::verde(&o.session_id.iter().cloned().collect::<Vec<_>>(), e.terminadas, ahora);
                lista = lista.child(fila_otra(k, o, e.nombres_otras.get(k).map_or(o.nombre.as_str(), String::as_str), v, al_otra(k), al_menu_otra(k)));
            }
        }
    }
    if s.total_cerradas() > 0 {
        // Con una búsqueda en marcha se despliega todo: así se encuentra también lo que está plegado.
        let abierto = e.cerradas_abiertas || filtrando;
        let r = resumen_cerradas(filas, &s.atencion);
        let chips: Vec<(String, u32)> = r
            .textos()
            .into_iter()
            .enumerate()
            .map(|(n, t)| (t, if n == 0 && r.avisos > 0 { tema::p().urgente_t } else { tema::p().necesita_t }))
            .collect();
        lista = lista.child(encabezado("cerradas-cab", &format!("Cerradas ({})", s.total_cerradas()), None, chips, abierto, al_grupo(Grupo::Cerradas)));
        // Las cerradas con aviso o pedido se ven aunque el grupo esté plegado.
        for &i in &s.atencion {
            lista = lista.child(completa(i, al_clic(i), al_boton(i), al_retomar(i), al_menu_proyecto(i)));
        }
        if abierto {
            for &i in &s.cerradas {
                lista = lista.child(fila_cerrada(i, &filas[i], fijada(i), al_clic(i), al_retomar(i), al_menu_proyecto(i)));
            }
        }
    }
    if filtrando && s.activas.is_empty() && s.otras.is_empty() && s.total_cerradas() == 0 {
        lista = lista.child(div().px(px(10.)).py(px(12.)).text_size(px(12.5)).text_color(rgb(tema::p().texto_3)).child("Sin coincidencias"));
    }
    div()
        .w(px(tema::LATERAL_ANCHO))
        .flex_none()
        .h_full()
        .flex()
        .flex_col()
        .pt(px(12.))
        .px(px(8.))
        .bg(rgb(tema::p().fondo_barras))
        .border_r_1()
        .border_color(rgb(tema::p().borde))
        .font_family(tema::FUENTE_UI)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .pl(px(10.))
                .pr(px(4.))
                .pb(px(6.))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(13.)).text_color(rgb(tema::p().texto_ui)).child(SharedString::from(crate::vocab::plural())))
                .child(div().ml(px(6.)).text_size(px(12.)).text_color(rgb(tema::p().texto_3)).child(SharedString::from(filas.len().to_string())))
                .child(div().ml_auto().flex().gap(px(2.)).child(boton_icono("proyectos-buscar", Icono::Buscar, al_buscar)).child(boton_icono("proyectos-nueva", Icono::Mas, al_nueva))),
        )
        .children((e.busqueda.abierta() || filtrando).then(|| campo_busqueda(e.busqueda)))
        .child(lista)
        .child(
            div()
                .flex_none()
                .flex()
                .justify_between()
                .pt(px(10.))
                .px(px(10.))
                .pb(px(12.))
                .border_t_1()
                .border_color(rgb(tema::p().borde))
                .text_size(px(12.))
                .text_color(rgb(tema::p().texto_3))
                .child(texto(izq))
                .child(texto(der)),
        )
        .into_any_element()
}

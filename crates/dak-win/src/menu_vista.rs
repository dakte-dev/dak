//! Vistas flotantes del menú contextual, de la lista «Ver lo que te espera» y del campo de renombrar
//! (contenedor de 262 px, entradas de 30 px, radio 12 y una sola sombra). Solo pintan;
//! el estado vive en `menu`, `lista_esperas` y `renombrar`.

use crate::ficha;
use crate::lista_esperas::{FilaVista, Vista};
use crate::menu::{self, Entrada, VistaMenu};
use crate::panel_espacio::{Linea, Nivel, Vista as VistaEspacio};
use crate::tema;
use gpui::{div, point, prelude::*, px, rgb, rgba, AnyElement, App, BoxShadow, ClickEvent, FontWeight, MouseButton, MouseDownEvent, SharedString, Window};

/// La única sombra de un flotante: una capa difuminada.
fn sombra() -> Vec<BoxShadow> {
    vec![BoxShadow { color: rgba(tema::SOMBRA).into(), offset: point(px(0.), px(14.)), blur_radius: px(36.), spread_radius: px(0.), inset: false }]
}

pub fn separador() -> AnyElement {
    div().h(px(menu::ALTO_SEP)).flex().items_center().child(div().w_full().h(px(1.)).mx(px(4.)).bg(rgb(tema::p().borde))).into_any_element()
}

/// Una entrada del menú. `seleccionada`: la del teclado o el ratón. Las desactivadas se ven atenuadas
/// y no reaccionan.
pub fn item(
    i: usize,
    e: &Entrada,
    seleccionada: bool,
    al_clic: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    al_pasar: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let color = if e.peligro { tema::p().urgente_t } else { tema::p().texto_ui };
    let icono = if e.peligro { tema::p().urgente } else { tema::p().texto_2 };
    div()
        .id(("menu-item", i))
        .flex()
        .items_center()
        .gap(px(10.))
        .h(px(menu::ALTO_ITEM))
        .px(px(10.))
        .rounded(px(7.))
        .text_size(px(13.))
        .text_color(rgb(color))
        .opacity(if e.activa { 1.0 } else { 0.45 })
        .when(seleccionada && e.activa, |d| d.bg(rgb(tema::p().superficie_2)))
        .when(e.activa, |d| d.cursor_pointer().on_click(al_clic).on_hover(al_pasar))
        .child(ficha::icono(e.icono, 16., icono))
        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(SharedString::from(e.texto.clone())))
        .children(e.atajo.map(|a| div().flex_none().font_family(tema::FUENTE_TERM).text_size(px(11.)).text_color(rgb(tema::p().texto_3)).child(a)))
        .into_any_element()
}

/// El menú con su cabecera y un fondo transparente que cierra al hacer clic fuera (con cualquier botón).
pub fn flotante(
    v: &VistaMenu,
    items: Vec<AnyElement>,
    fuera_izq: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    fuera_der: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .occlude()
        .on_mouse_down(MouseButton::Left, fuera_izq)
        .on_mouse_down(MouseButton::Right, fuera_der)
        .child(
            div()
                .absolute()
                .left(px(v.pos.0))
                .top(px(v.pos.1))
                .w(px(menu::ANCHO))
                .occlude()
                .flex()
                .flex_col()
                .py(px(menu::RELLENO))
                .px(px(6.))
                .rounded(px(12.))
                .bg(rgb(tema::p().superficie))
                .border_1()
                .border_color(rgb(tema::p().borde_fuerte))
                .shadow(sombra())
                .font_family(tema::FUENTE_UI)
                // Un clic dentro no llega al fondo (que cerraría el menú).
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .h(px(menu::CABECERA - menu::RELLENO))
                        .flex()
                        .items_baseline()
                        .gap(px(8.))
                        .px(px(10.))
                        .pt(px(6.))
                        .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_size(px(12.5)).text_color(rgb(tema::p().texto_ui)).child(SharedString::from(v.cabecera.0.clone())))
                        .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_size(px(11.5)).text_color(rgb(tema::p().texto_3)).child(SharedString::from(v.cabecera.1.clone()))),
                )
                .children(items),
        )
        .into_any_element()
}

/// Fila de «Ver lo que te espera»: id, título y días.
pub fn fila_espera(i: usize, f: &FilaVista, seleccionada: bool, al_clic: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> AnyElement {
    div()
        .id(("espera", i))
        .flex()
        .items_center()
        .gap(px(10.))
        .h(px(30.))
        .px(px(10.))
        .rounded(px(7.))
        .cursor_pointer()
        .when(seleccionada, |d| d.bg(rgb(tema::p().superficie)))
        .hover(|s| s.bg(rgb(tema::p().superficie)))
        .on_click(al_clic)
        .child(div().flex_none().w(px(72.)).font_family(tema::FUENTE_TERM).text_size(px(11.5)).text_color(rgb(tema::p().texto_3)).child(SharedString::from(f.id.clone())))
        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_size(px(13.)).text_color(rgb(tema::p().texto_ui)).child(SharedString::from(f.titulo.clone())))
        .child(div().flex_none().text_size(px(11.5)).text_color(rgb(tema::p().texto_2)).child(SharedString::from(f.dias.clone())))
        .into_any_element()
}

/// La lista centrada sobre la zona de paneles (como «Retomar…»). Solo lectura: Enter copia el id.
pub fn esperas_flotante(v: &Vista, filas: Vec<AnyElement>, ancho_lateral: f32, ancho_flujo: f32) -> AnyElement {
    let tecla = |t: &'static str| {
        div().px(px(6.)).py(px(1.)).rounded(px(5.)).bg(rgb(tema::p().superficie)).border_1().border_color(rgb(tema::p().borde_fuerte)).font_family(tema::FUENTE_TERM).text_size(px(11.)).child(t)
    };
    let nota = |t: String| div().px(px(10.)).py(px(6.)).text_size(px(12.5)).text_color(rgb(tema::p().texto_2)).child(SharedString::from(t));
    div()
        .absolute()
        .top(px(tema::BARRA_PESTANAS + 16.))
        .left(px(ancho_lateral))
        .right(px(ancho_flujo))
        .flex()
        .justify_center()
        .child(
            div()
                .occlude()
                .flex()
                .flex_col()
                .gap(px(4.))
                .w(px(560.))
                .p(px(8.))
                .rounded(px(12.))
                .bg(rgb(tema::p().superficie_2))
                .border_1()
                .border_color(rgb(tema::p().borde_fuerte))
                .shadow(sombra())
                .font_family(tema::FUENTE_UI)
                .text_size(px(13.))
                .child(div().px(px(10.)).pb(px(4.)).font_weight(FontWeight::MEDIUM).text_color(rgb(tema::p().texto_2)).child(SharedString::from(format!("Lo que te espera en {}", v.nombre))))
                .children(v.cargando.then(|| nota("cargando\u{2026}".to_string())))
                .children(filas)
                .children((v.mas > 0).then(|| nota(format!("y {} m\u{e1}s", v.mas))))
                .children(v.aviso.clone().map(nota))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(10.))
                        .pt(px(6.))
                        .text_size(px(11.5))
                        .text_color(rgb(tema::p().texto_3))
                        .child(tecla("\u{2191}\u{2193}"))
                        .child("elegir")
                        .child(tecla("Enter"))
                        .child("copiar el id")
                        .child(tecla("Esc"))
                        .child("cerrar"),
                ),
        )
        .into_any_element()
}

/// Campo de edición en línea del nombre de una pestaña (con cursor).
pub fn campo_renombrar(texto: &str) -> AnyElement {
    div()
        .flex_1()
        .min_w_0()
        .h(px(22.))
        .flex()
        .items_center()
        .px(px(6.))
        .rounded(px(5.))
        .bg(rgb(tema::p().fondo_term))
        .border_1()
        .border_color(rgb(tema::p().acento))
        .text_size(px(12.5))
        .text_color(rgb(tema::p().texto_ui))
        .overflow_hidden()
        .whitespace_nowrap()
        .child(SharedString::from(texto.to_string()))
        .child(div().flex_none().w(px(1.5)).h(px(13.)).ml(px(1.)).bg(rgb(tema::p().acento)))
        .into_any_element()
}

fn color_nivel(n: Nivel) -> u32 {
    match n {
        Nivel::Normal => tema::p().texto_2,
        Nivel::Atencion => tema::p().necesita_t,
        Nivel::Critico => tema::p().urgente_t,
    }
}

/// Una línea del panel «Espacio». `i`: su número (para el id). `indice`: el seleccionable del teclado.
/// `al_clic`: solo en las líneas seleccionables.
pub fn linea_espacio(i: usize, l: &Linea, indice: usize, al_clic: Option<Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>>) -> AnyElement {
    match l {
        Linea::Titulo(t) => div().px(px(10.)).pt(px(4.)).font_weight(FontWeight::MEDIUM).text_size(px(12.5)).text_color(rgb(tema::p().texto_ui)).child(SharedString::from(t.clone())).into_any_element(),
        Linea::Nota(t) => div().px(px(10.)).py(px(3.)).text_size(px(12.)).text_color(rgb(tema::p().texto_2)).child(SharedString::from(t.clone())).into_any_element(),
        Linea::Separador => div().h(px(1.)).mx(px(10.)).my(px(4.)).bg(rgb(tema::p().borde)).into_any_element(),
        Linea::Boton { texto, seleccionable } => {
            let sel = *seleccionable == indice;
            let mut b = div()
                .id(("espacio-boton", i))
                .flex_none()
                .px(px(12.))
                .h(px(28.))
                .flex()
                .items_center()
                .rounded(px(7.))
                .border_1()
                .border_color(rgb(if sel { tema::p().acento } else { tema::p().borde_fuerte }))
                .bg(rgb(if sel { tema::p().superficie } else { tema::p().superficie_2 }))
                .text_size(px(12.5))
                .text_color(rgb(tema::p().texto_ui))
                .child(SharedString::from(texto.clone()));
            if let Some(f) = al_clic {
                b = b.cursor_pointer().hover(|s| s.bg(rgb(tema::p().superficie))).on_click(f);
            }
            div().flex().px(px(10.)).my(px(2.)).child(b).into_any_element()
        }
        Linea::Fila { texto, valor, seleccionable, caja, nivel, detalle } => {
            let sel = seleccionable.is_some_and(|s| s == indice);
            let mut fila = div()
                .id(("espacio-fila", i))
                .flex()
                .flex_col()
                .px(px(10.))
                .py(px(3.))
                .rounded(px(7.))
                .when(sel, |d| d.bg(rgb(tema::p().superficie)));
            let mut arriba = div().flex().items_center().gap(px(10.)).h(px(22.));
            if let Some(m) = caja {
                arriba = arriba.child(
                    div()
                        .flex_none()
                        .size(px(13.))
                        .rounded(px(3.))
                        .border_1()
                        .border_color(rgb(if *m { tema::p().acento } else { tema::p().borde_fuerte }))
                        .when(*m, |d| d.bg(rgb(tema::p().acento))),
                );
            }
            arriba = arriba
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_size(px(13.)).text_color(rgb(tema::p().texto_ui)).child(SharedString::from(texto.clone())))
                .child(div().flex_none().font_family(tema::FUENTE_TERM).text_size(px(12.)).text_color(rgb(color_nivel(*nivel))).child(SharedString::from(valor.clone())));
            fila = fila.child(arriba);
            if let Some(d) = detalle {
                fila = fila.child(div().pl(px(if caja.is_some() { 23. } else { 0. })).overflow_hidden().whitespace_nowrap().font_family(tema::FUENTE_TERM).text_size(px(10.5)).text_color(rgb(tema::p().texto_3)).child(SharedString::from(d.clone())));
            }
            if let Some(f) = al_clic {
                fila = fila.cursor_pointer().hover(|s| s.bg(rgb(tema::p().superficie))).on_click(f);
            }
            fila.into_any_element()
        }
    }
}

/// El panel «Espacio» centrado sobre la zona de paneles (como «Retomar…»). Con muchas líneas se desplaza con la rueda.
pub fn espacio_flotante(v: &VistaEspacio, lineas: Vec<AnyElement>, scroll: &gpui::ScrollHandle, ancho_lateral: f32, ancho_flujo: f32) -> AnyElement {
    let tecla = |t: &'static str| {
        div().px(px(6.)).py(px(1.)).rounded(px(5.)).bg(rgb(tema::p().superficie)).border_1().border_color(rgb(tema::p().borde_fuerte)).font_family(tema::FUENTE_TERM).text_size(px(11.)).child(t)
    };
    let mut pie = div().flex().items_center().gap(px(6.)).px(px(10.)).pt(px(6.)).text_size(px(11.5)).text_color(rgb(tema::p().texto_3));
    for (t, q) in &v.teclas {
        pie = pie.child(tecla(*t)).child(*q);
    }
    div()
        .absolute()
        .top(px(tema::BARRA_PESTANAS + 16.))
        .left(px(ancho_lateral))
        .right(px(ancho_flujo))
        .flex()
        .justify_center()
        .child(
            div()
                .occlude()
                .flex()
                .flex_col()
                .gap(px(4.))
                .w(px(620.))
                .p(px(8.))
                .rounded(px(12.))
                .bg(rgb(tema::p().superficie_2))
                .border_1()
                .border_color(rgb(tema::p().borde_fuerte))
                .shadow(sombra())
                .font_family(tema::FUENTE_UI)
                .text_size(px(13.))
                .child(div().px(px(10.)).pb(px(4.)).font_weight(FontWeight::MEDIUM).text_color(rgb(tema::p().texto_2)).child(SharedString::from(v.titulo.clone())))
                .child(div().id("espacio-lista").flex().flex_col().max_h(px(640.)).overflow_y_scroll().track_scroll(scroll).children(lineas))
                .child(pie),
        )
        .into_any_element()
}

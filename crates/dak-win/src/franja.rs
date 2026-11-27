//! Franja de sesión bajo el panel enfocado (`.franja`, 56 px) y barra de estado (26 px).

use crate::ficha;
use crate::iconos::Icono;
use crate::lateral::AlClic;
use crate::tema;
use crate::vista_modelo::{alerta_partes, disposicion, Barra, Chip, Disposicion, Franja, Plan};
use gpui::{div, prelude::*, px, rgb, rgba, AnyElement, App, ClickEvent, FontWeight, SharedString, Window};

fn texto(s: &str) -> SharedString {
    SharedString::from(s.to_string())
}

/// Barra de 64 px y 5 de alto: relleno azul (ámbar por encima del 80 %) sobre `superficie_2`.
fn barra(b: &Barra) -> AnyElement {
    let color = if b.alto { tema::p().necesita } else { tema::p().trabajando };
    div()
        .w(px(64.))
        .h(px(5.))
        .flex_none()
        .rounded(px(3.))
        .bg(rgb(tema::p().superficie_2))
        .child(div().h_full().w(px(64. * b.pct.clamp(0., 100.) / 100.)).rounded(px(3.)).bg(rgb(color)))
        .into_any_element()
}

/// Etiqueta de 11 px sobre un valor mono de 12,5 px.
fn dato(etiqueta: &str, valor: impl IntoElement) -> AnyElement {
    div()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(div().text_size(px(11.)).line_height(px(14.)).text_color(rgb(tema::p().texto_3)).child(texto(etiqueta)))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .font_family(tema::FUENTE_TERM)
                .font_weight(FontWeight::MEDIUM)
                .text_size(px(12.5))
                .line_height(px(16.))
                .text_color(rgb(tema::p().texto_ui))
                .child(valor),
        )
        .into_any_element()
}

fn con_barra(b: &Barra) -> AnyElement {
    div().flex().items_center().gap(px(8.)).child(barra(b)).child(texto(&b.texto)).into_any_element()
}

/// Una fila del plan: `5 h`, su barra, el porcentaje y, si cabe, la hora de reinicio.
fn fila_plan(etiqueta: &str, p: &Plan, reinicios: bool) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .font_family(tema::FUENTE_TERM)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(12.))
        .line_height(px(15.))
        .text_color(rgb(tema::p().texto_ui))
        .child(div().min_w(px(22.)).font_family(tema::FUENTE_UI).font_weight(FontWeight::NORMAL).text_size(px(11.)).text_color(rgb(tema::p().texto_3)).child(texto(etiqueta)))
        .child(barra(&p.barra))
        .child(texto(&p.barra.texto))
        .children(p.reinicio.as_deref().filter(|_| reinicios).map(|n| {
            div().font_family(tema::FUENTE_UI).font_weight(FontWeight::NORMAL).text_size(px(11.)).text_color(rgb(tema::p().texto_3)).child(texto(n))
        }))
        .into_any_element()
}

fn sep() -> AnyElement {
    div().w(px(1.)).h(px(28.)).flex_none().bg(rgb(tema::p().borde_fuerte)).into_any_element()
}

pub fn chip(c: &Chip) -> AnyElement {
    div()
        .flex_none()
        .py(px(2.))
        .px(px(8.))
        .rounded(px(5.))
        .bg(rgb(tema::p().superficie_2))
        .border_1()
        .border_color(if c.subagente { rgba(tema::con_alfa(tema::p().trabajando, 0x4d)) } else { rgba(tema::con_alfa(tema::p().borde, 0xff)) })
        .font_family(tema::FUENTE_TERM)
        .text_size(px(11.5))
        .text_color(rgb(if c.subagente { tema::p().trabajando_t } else { tema::p().texto_2 }))
        .child(texto(&c.texto))
        .into_any_element()
}

/// ¿Hay algo que mostrar? Sin datos no se reserva la franja.
pub fn hay_datos(f: &Franja) -> bool {
    *f != Franja::default()
}

/// Aviso «Conversación larga» con el botón «Abrir nueva» (hoy solo abre la confirmación de conversación
/// nueva en ese proyecto; nunca abre sola).
fn alerta(a: &str, con_motivo: bool, al_nueva: Option<AlClic>) -> AnyElement {
    let (titulo, motivo) = alerta_partes(a);
    let color = tema::p().necesita_t;
    let mut boton = div()
        .id("franja-abrir-nueva")
        .flex_none()
        .px(px(9.))
        .py(px(2.))
        .rounded(px(5.))
        .bg(rgb(tema::p().necesita))
        .text_color(rgb(tema::p().texto_sobre_necesita))
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(12.))
        .child("Abrir nueva");
    if let Some(f) = al_nueva {
        boton = boton.cursor_pointer().on_click(f);
    }
    div()
        .ml_auto()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(9.))
        .py(px(5.))
        .pl(px(11.))
        .pr(px(6.))
        .rounded(px(8.))
        .bg(rgba(tema::con_alfa(tema::p().necesita, 0x24)))
        .border_1()
        .border_color(rgba(tema::con_alfa(tema::p().necesita, 0x80)))
        .text_color(rgb(color))
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(12.))
        .child(ficha::icono(Icono::Aviso, 14., color))
        .child(texto(&titulo))
        .children(motivo.filter(|_| con_motivo).map(|m| div().font_weight(FontWeight::NORMAL).child(SharedString::from(format!("\u{b7} {m}")))))
        .child(boton)
        .into_any_element()
}

/// `ancho`: el del panel; la franja muestra lo que cabe (ver `vista_modelo::disposicion`). `al_nueva`:
/// el del botón «Abrir nueva» de la alerta.
pub fn franja(f: &Franja, ancho: f32, icono: Option<AnyElement>, al_nueva: Option<AlClic>) -> AnyElement {
    let Disposicion { reinicios, chips, memoria, motivo } = disposicion(f, ancho);
    let mut fila = div()
        .w_full()
        .h(px(tema::FRANJA_ALTO))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(18.))
        .px(px(16.))
        .overflow_hidden()
        .whitespace_nowrap()
        .bg(rgb(tema::p().superficie))
        .border_t_1()
        .border_color(rgb(tema::p().borde_fuerte))
        .font_family(tema::FUENTE_UI);
    // Icono del agente y píldora del modelo, al principio.
    if icono.is_some() || f.modelo.is_some() {
        fila = fila.child(div().flex_none().flex().items_center().gap(px(8.)).children(icono).children(f.modelo.map(crate::lateral::etiqueta_vista)));
        fila = fila.child(sep());
    }
    if let Some(c) = &f.contexto {
        fila = fila.child(dato("Contexto", con_barra(c)));
    }
    if let Some(g) = &f.gasto {
        fila = fila.child(dato("Gasto", texto(g)));
    }
    if let Some(m) = f.memoria.as_ref().filter(|_| memoria) {
        let valor = m.strip_prefix("mem ").unwrap_or(m);
        fila = fila.child(dato("Memoria", div().flex().items_center().gap(px(6.)).child(ficha::icono(Icono::Memoria, 14., tema::p().texto_2)).child(texto(valor))));
    }
    let planes = f.plan_5h.is_some() || f.plan_7d.is_some();
    if planes && (f.contexto.is_some() || f.gasto.is_some() || (f.memoria.is_some() && memoria)) {
        fila = fila.child(sep());
    }
    if planes {
        // Los dos planes, apilados.
        let mut col = div().flex_none().flex().flex_col().gap(px(5.));
        if let Some(p) = &f.plan_5h {
            col = col.child(fila_plan("5 h", p, reinicios));
        }
        if let Some(p) = f.plan_7d.as_ref() {
            col = col.child(fila_plan("7 d", p, reinicios));
        }
        fila = fila.child(col);
    }
    if planes && chips && !f.chips.is_empty() {
        fila = fila.child(sep());
    }
    if chips && !f.chips.is_empty() {
        // Los chips ceden sitio a la alerta si no caben.
        fila = fila.child(div().flex().items_center().gap(px(6.)).min_w_0().overflow_hidden().children(f.chips.iter().map(chip)));
    }
    if let Some(a) = &f.alerta {
        fila = fila.child(alerta(a, motivo, al_nueva));
    }
    fila.into_any_element()
}

/// Indicador de disco de la barra de estado (`disco: C: 32 GB libres \u{b7} WSL 119 GB`): normal, ámbar bajo 20 GB
/// libres en C: y rojo bajo 8 GB (tokens del tema). Un clic abre el panel «Espacio».
pub fn indicador_disco(texto_i: &str, nivel: crate::panel_espacio::Nivel, al_clic: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> AnyElement {
    use crate::panel_espacio::Nivel;
    let color = match nivel {
        Nivel::Normal => tema::p().texto_3,
        Nivel::Atencion => tema::p().necesita_t,
        Nivel::Critico => tema::p().urgente_t,
    };
    let hover = match nivel {
        Nivel::Normal => tema::p().texto_ui,
        _ => color,
    };
    div().id("disco-estado").cursor_pointer().text_color(rgb(color)).hover(move |s| s.text_color(rgb(hover))).on_click(al_clic).child(texto(texto_i)).into_any_element()
}

/// Barra de estado: problemas de las fuentes a la izquierda (ámbar con punto) y, a la derecha, el
/// tema activo (`tema_texto`; un clic abre el selector, `al_clic`) y la memoria de la ventana en
/// mono (la última cadena, `Dak N MB`).
pub fn barra_estado(textos: &[String], tema_texto: &str, disco: Option<AnyElement>, al_clic: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> AnyElement {
    let (izq, der) = match textos.split_last() {
        Some((u, resto)) if u.starts_with("Dak ") => (resto, Some(u)),
        _ => (textos, None),
    };
    let mut b = div()
        .w_full()
        .h(px(tema::BARRA_ESTADO))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(18.))
        .px(px(14.))
        .bg(rgb(tema::p().fondo_barras))
        .border_t_1()
        .border_color(rgb(tema::p().borde))
        .font_family(tema::FUENTE_UI)
        .text_size(px(11.5))
        .text_color(rgb(tema::p().texto_3));
    for t in izq {
        b = b.child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_color(rgb(tema::p().necesita_t))
                .child(div().size(px(6.)).rounded_full().bg(rgb(tema::p().necesita)))
                .child(texto(t)),
        );
    }
    let mut derecha = div().ml_auto().flex().items_center().gap(px(16.)).children(disco).child(
        div()
            .id("tema-estado")
            .cursor_pointer()
            .hover(|s| s.text_color(rgb(tema::p().texto_ui)))
            .on_click(al_clic)
            .child(texto(tema_texto)),
    );
    if let Some(d) = der {
        derecha = derecha.child(div().font_family(tema::FUENTE_TERM).child(texto(d)));
    }
    b.child(derecha).into_any_element()
}

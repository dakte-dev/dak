//! Dibujo de la rejilla del terminal: colores, geometria de celdas y el elemento GPUI.

use crate::bloques::{duracion_texto, fila_de, Bloque};
use crate::celda::{celda_desde_metricas, celdas};
use crate::panel::Panel;
use crate::seleccion::tramo_en_fila;
use crate::tema;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::Point as Punto;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Rgb};
use gpui::{
    fill, font, point, Corners, px, relative, size, App, Bounds, Element, ElementId, ElementInputHandler, Entity, FontStyle,
    FontWeight, GlobalElementId, Hsla, InspectorElementId, LayoutId, PaintQuad, Pixels, Point,
    ShapedLine, SharedString, StrikethroughStyle, Style, TextAlign, TextRun, UnderlineStyle, Window,
};

/// Geometria del ultimo pintado, para ratón e IME.
#[derive(Clone, Copy)]
pub struct Geom {
    pub origen: Point<Pixels>,
    pub ancho_celda: Pixels,
    pub alto_celda: Pixels,
    /// Esquina superior izquierda de la celda del cursor.
    pub cursor: Point<Pixels>,
}

/// Color por defecto de la paleta (indices de alacritty: 0..=255 ANSI, 256+ nombrados).
pub fn paleta(indice: usize) -> Rgb {
    let hex = |h: u32| Rgb { r: (h >> 16) as u8, g: (h >> 8) as u8, b: h as u8 };
    match indice {
        0..=15 => hex(tema::p().ansi[indice]),
        16..=231 => {
            let n = indice - 16;
            let nivel = |v: usize| if v == 0 { 0 } else { (55 + 40 * v) as u8 };
            Rgb { r: nivel(n / 36), g: nivel(n / 6 % 6), b: nivel(n % 6) }
        }
        232..=255 => {
            let v = (8 + 10 * (indice - 232)) as u8;
            Rgb { r: v, g: v, b: v }
        }
        257 => hex(tema::p().fondo_term),
        // El cursor es el unico uso del acento en la terminal.
        258 => hex(tema::p().cursor),
        259..=266 => oscurecer(paleta(indice - 259)),
        268 => oscurecer(hex(tema::p().texto_term)),
        // Foreground, BrightForeground y cualquier otro nombrado desconocido.
        _ => hex(tema::p().texto_term),
    }
}

/// Resuelve el color de una celda: el del programa si lo cambio (OSC 4/10/11), si no la paleta.
pub fn resolver(color: Color, colores: &Colors) -> Rgb {
    match color {
        Color::Spec(rgb) => rgb,
        Color::Indexed(i) => colores[i as usize].unwrap_or_else(|| paleta(i as usize)),
        Color::Named(n) => colores[n as usize].unwrap_or_else(|| paleta(n as usize)),
    }
}

fn color_de_rgb(c: Rgb) -> Hsla {
    gpui::rgb((u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b)).into()
}

fn oscurecer(c: Rgb) -> Rgb {
    Rgb { r: (c.r as u16 * 2 / 3) as u8, g: (c.g as u16 * 2 / 3) as u8, b: (c.b as u16 * 2 / 3) as u8 }
}

/// Atributos que cambian el aspecto de un tramo de texto.
#[derive(PartialEq, Clone, Copy)]
struct Estilo {
    fg: Rgb,
    negrita: bool,
    cursiva: bool,
    subrayado: bool,
    ondulado: bool,
    tachado: bool,
}

fn run(e: Estilo, len: usize) -> TextRun {
    let mut f = font(tema::FUENTE_TERM);
    if e.negrita {
        f.weight = FontWeight::BOLD;
    }
    if e.cursiva {
        f.style = FontStyle::Italic;
    }
    let color = color_de_rgb(e.fg);
    TextRun {
        len,
        font: f,
        color,
        background_color: None,
        underline: e.subrayado.then(|| UnderlineStyle { color: Some(color), thickness: px(1.0), wavy: e.ondulado }),
        strikethrough: e.tachado.then(|| StrikethroughStyle { thickness: px(1.0), color: Some(color) }),
    }
}

/// Tramo de texto contiguo que se dibuja con una sola llamada a `shape_line`.
struct Tramo {
    fila: usize,
    col: usize,
    texto: String,
    runs: Vec<(Estilo, usize)>,
}

impl Tramo {
    fn vacio(&self) -> bool {
        self.texto.is_empty()
    }

    fn solo_espacios_lisos(&self) -> bool {
        self.texto.chars().all(|c| c == ' ') && self.runs.iter().all(|(e, _)| !e.subrayado && !e.tachado)
    }

    fn anadir(&mut self, c: char, extra: &[char], e: Estilo) {
        let antes = self.texto.len();
        self.texto.push(c);
        self.texto.extend(extra);
        let n = self.texto.len() - antes;
        match self.runs.last_mut() {
            Some((u, len)) if *u == e => *len += n,
            _ => self.runs.push((e, n)),
        }
    }
}

pub struct Dibujo {
    /// Cabeceras y bordes de los bloques: sobre el fondo y bajo las celdas.
    bloques: Vec<PaintQuad>,
    fondos: Vec<PaintQuad>,
    /// Selección y coincidencias de la búsqueda: sobre el fondo y bajo el texto.
    resaltes: Vec<PaintQuad>,
    lineas: Vec<(Point<Pixels>, ShapedLine, Pixels)>,
    cursor: Vec<PaintQuad>,
    fondo: Hsla,
    /// El fondo de la rejilla difiere del que ya pinta el panel debajo (si no, no se repinta: ver `celda`).
    pinta_fondo: bool,
    /// ascent - descent de la fuente base: referencia para alinear la linea base de todas las filas.
    base: Pixels,
}

pub struct Rejilla {
    pub panel: Entity<Panel>,
}

impl Element for Rejilla {
    type RequestLayoutState = ();
    type PrepaintState = Dibujo;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _insp: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _insp: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _rl: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Dibujo {
        let _m = crate::perfil::medir("rejilla.prepintado");
        let tamano = px(tema::TAM_FUENTE);
        let ts = window.text_system().clone();
        let fid = ts.resolve_font(&font(tema::FUENTE_TERM));
        let avance = ts.advance(fid, tamano, 'm').map(|s| f32::from(s.width)).unwrap_or(8.0);
        // La metrica de descenso de la fuente viene con signo negativo: la altura es ceil(asc + |desc|)
        // (o la interlinea del diseño si es mayor).
        let ascent_f = ts.ascent(fid, tamano);
        let descent_f = ts.descent(fid, tamano).abs();
        let celda = celda_desde_metricas(f32::from(ascent_f), f32::from(descent_f), avance, tema::INTERLINEA);
        let (ancho_celda, alto_celda) = (px(celda.ancho), px(celda.alto));
        let (cols, filas) = celdas(f32::from(bounds.size.width), f32::from(bounds.size.height), &celda);
        self.panel.update(cx, |p, cx| p.ajustar(cols, filas, cx));

        let panel = self.panel.read(cx);
        // Se dibuja con el tamano ya aplicado al Term, no con el pendiente.
        let filas = panel.filas;
        let enfocado = panel.focus.is_focused(window);
        let content = panel.term.renderable_content();
        let colores = content.colors;
        let desplaz = content.display_offset as i32;
        let fondo_rgb = resolver(Color::Named(NamedColor::Background), colores);
        let mut d = Dibujo { bloques: Vec::new(), fondos: Vec::new(), resaltes: Vec::new(), lineas: Vec::new(), cursor: Vec::new(), fondo: color_de_rgb(fondo_rgb), pinta_fondo: crate::celda::fondo_distinto_del_panel((fondo_rgb.r, fondo_rgb.g, fondo_rgb.b), tema::p().fondo_term), base: ascent_f - descent_f };
        let celda_origen = |col: usize, fila: usize| bounds.origin + point(ancho_celda * col as f32, alto_celda * fila as f32);

        // Bloques por comando: nada con la pantalla alterna (vim, htop). Las filas de la orden de
        // cada bloque se ocultan y las sustituye su cabecera.
        let mut oculta = vec![false; filas as usize];
        if !content.mode.contains(TermMode::ALT_SCREEN) {
            let hist = panel.term.grid().history_size();
            let cursor_abs = panel.linea_cursor();
            let cols_px = ancho_celda * panel.cols as f32;
            for b in panel.bloques.iter() {
                let Some(sal) = b.salida else { continue };
                let fin = b.fin.unwrap_or(cursor_abs + 1);
                let f = |l: usize| fila_de(l, panel.base, hist, desplaz as usize);
                let (r_cab, r_sal, r_fin) = (f(b.cabecera), f(sal), f(fin));
                if r_fin <= 0 || r_cab >= filas as i64 {
                    continue;
                }
                let (c0, c1) = (r_cab.max(0), r_fin.min(filas as i64));
                let x = bounds.origin.x - px(tema::BLOQUE_SALIENTE);
                let ancho = cols_px + px(2. * tema::BLOQUE_SALIENTE);
                let y0 = bounds.origin.y + alto_celda * c0 as f32;
                let marco = Bounds::new(point(x, y0), size(ancho, alto_celda * (c1 - c0) as f32));
                // Cabecera: la fila de la orden (más filas si la orden ocupa varias).
                let h0 = c0;
                let h1 = r_sal.min(filas as i64).max(h0);
                if r_cab >= 0 && h1 > h0 {
                    let alto_cab = alto_celda * (h1 - h0) as f32;
                    d.bloques.push(
                        fill(Bounds::new(point(x + px(1.), y0 + px(1.)), size(ancho - px(2.), alto_cab - px(1.))), gpui::rgb(tema::p().superficie))
                            .corner_radii(Corners { top_left: px(tema::BLOQUE_RADIO - 1.), top_right: px(tema::BLOQUE_RADIO - 1.), bottom_right: px(0.), bottom_left: px(0.) }),
                    );
                    cabecera_bloque(b, bounds.origin.x, x, ancho, y0, alto_cab, alto_celda, panel.cols as usize, &ts, &mut d);
                }
                for r in h0..h1 {
                    oculta[r as usize] = true;
                }
                let color = if b.mal() { gpui::rgba(tema::p().bloque_borde_mal()).into() } else { gpui::rgb(tema::p().borde).into() };
                let mut q = fill(marco, gpui::rgba(0)).corner_radii(px(tema::BLOQUE_RADIO));
                q.border_widths = px(1.0).into();
                q.border_color = color;
                d.bloques.push(q);
            }
        }

        let mut tramo: Option<Tramo> = None;
        let mut bg_run: Option<(usize, usize, usize, Rgb)> = None; // fila, col0, ncols, color
        let vaciar_tramo = |t: &mut Option<Tramo>, d: &mut Dibujo| {
            if let Some(t) = t.take() {
                if t.vacio() || t.solo_espacios_lisos() {
                    return;
                }
                let runs: Vec<TextRun> = t.runs.iter().map(|(e, n)| run(*e, *n)).collect();
                let linea = ts.shape_line(SharedString::from(t.texto), tamano, &runs, Some(ancho_celda));
                d.lineas.push((celda_origen(t.col, t.fila), linea, alto_celda));
            }
        };
        let vaciar_bg = |b: &mut Option<(usize, usize, usize, Rgb)>, d: &mut Dibujo| {
            if let Some((fila, col, n, c)) = b.take() {
                let o = celda_origen(col, fila);
                d.fondos.push(fill(Bounds::new(o, size(ancho_celda * n as f32, alto_celda)), color_de_rgb(c)));
            }
        };

        for ic in content.display_iter {
            let fila = ic.point.line.0 + desplaz;
            if fila < 0 || fila >= filas as i32 {
                continue;
            }
            let fila = fila as usize;
            if oculta[fila] {
                continue;
            }
            let col = ic.point.column.0;
            let celda = ic.cell;
            let inv = celda.flags.contains(Flags::INVERSE);
            let (mut fg, bg) = {
                let f = resolver(celda.fg, colores);
                let b = resolver(celda.bg, colores);
                if inv { (b, f) } else { (f, b) }
            };
            if celda.flags.contains(Flags::DIM) {
                fg = oscurecer(fg);
            }

            // Fondo: se fusionan celdas contiguas del mismo color; el fondo por defecto no se pinta.
            let con_fondo = inv || celda.bg != Color::Named(NamedColor::Background);
            match (&mut bg_run, con_fondo) {
                (Some((f, c0, n, c)), true) if *f == fila && *c0 + *n == col && *c == bg => *n += 1,
                _ => {
                    vaciar_bg(&mut bg_run, &mut d);
                    if con_fondo {
                        bg_run = Some((fila, col, 1, bg));
                    }
                }
            }

            if celda.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            if tramo.as_ref().is_some_and(|t| t.fila != fila) {
                vaciar_tramo(&mut tramo, &mut d);
            }
            let estilo = Estilo {
                fg,
                negrita: celda.flags.contains(Flags::BOLD),
                cursiva: celda.flags.contains(Flags::ITALIC),
                subrayado: celda.flags.intersects(Flags::ALL_UNDERLINES),
                ondulado: celda.flags.contains(Flags::UNDERCURL),
                tachado: celda.flags.contains(Flags::STRIKEOUT),
            };
            let c = if celda.flags.contains(Flags::HIDDEN) { ' ' } else { celda.c };
            let extra = celda.zerowidth().unwrap_or(&[]);
            if celda.flags.contains(Flags::WIDE_CHAR) {
                // Un caracter ancho ocupa dos celdas: su propio tramo, para no desalinear el resto.
                vaciar_tramo(&mut tramo, &mut d);
                let mut t = Tramo { fila, col, texto: String::new(), runs: Vec::new() };
                t.anadir(c, extra, estilo);
                let runs: Vec<TextRun> = t.runs.iter().map(|(e, n)| run(*e, *n)).collect();
                let linea = ts.shape_line(SharedString::from(t.texto), tamano, &runs, Some(ancho_celda * 2.0));
                d.lineas.push((celda_origen(col, fila), linea, alto_celda));
            } else {
                let t = tramo.get_or_insert_with(|| Tramo { fila, col, texto: String::new(), runs: Vec::new() });
                t.anadir(c, extra, estilo);
            }
        }
        vaciar_tramo(&mut tramo, &mut d);
        vaciar_bg(&mut bg_run, &mut d);

        // Selección y coincidencias de la búsqueda.
        let cols = panel.cols as usize;
        let resaltar = |ini: Punto, fin: Punto, color: Hsla, d: &mut Dibujo| {
            // Fuera de la zona visible no hay nada que pintar.
            if fin.line.0 + desplaz < 0 || ini.line.0 + desplaz >= filas as i32 {
                return;
            }
            for fila in 0..filas as usize {
                if let Some((a, b)) = tramo_en_fila(ini, fin, fila as i32 - desplaz, cols) {
                    let o = celda_origen(a, fila);
                    d.resaltes.push(fill(Bounds::new(o, size(ancho_celda * (b - a + 1) as f32, alto_celda)), color));
                }
            }
        };
        if let Some(b) = &panel.busqueda {
            for (i, m) in b.coincidencias.iter().enumerate() {
                let color = if i == b.actual { gpui::rgba(tema::p().acento_coincidencia()) } else { gpui::rgba(tema::p().acento_suave()) };
                resaltar(*m.start(), *m.end(), color.into(), &mut d);
            }
        }
        if let Some(s) = content.selection {
            resaltar(s.start, s.end, gpui::rgba(tema::p().acento_seleccion()).into(), &mut d);
        }

        // Ruta bajo el ratón con Ctrl pulsado: subrayada con el acento.
        if let Some(h) = panel.hover.as_ref().filter(|h| h.subrayar) {
            let ancho = ancho_celda * (h.ruta.fin - h.ruta.inicio) as f32;
            let o = celda_origen(h.ruta.inicio, h.fila) + point(px(0.), alto_celda - px(4.));
            d.cursor.push(fill(Bounds::new(o, size(ancho, px(1.))), gpui::rgb(tema::p().acento)));
        }

        // Texto en composicion (IME / tecla muerta) en la posicion del cursor.
        let cur = content.cursor;
        let cfila = cur.point.line.0 + desplaz;
        let ccol = cur.point.column.0;
        let pos_cursor = celda_origen(ccol, cfila.max(0) as usize);
        if let Some(m) = panel.marcado.as_deref() {
            let e = Estilo { fg: paleta(256), negrita: false, cursiva: false, subrayado: true, ondulado: false, tachado: false };
            let n = m.chars().count();
            let runs = [run(e, m.len())];
            let linea = ts.shape_line(SharedString::from(m.to_string()), tamano, &runs, Some(ancho_celda));
            d.fondos.push(fill(Bounds::new(pos_cursor, size(ancho_celda * n as f32, alto_celda)), d.fondo));
            d.lineas.push((pos_cursor, linea, alto_celda));
        }

        // Cursor: bloque relleno si hay foco, contorno si no.
        if content.mode.contains(TermMode::SHOW_CURSOR) && cur.shape != CursorShape::Hidden && (0..filas as i32).contains(&cfila) {
            let color = color_de_rgb(resolver(Color::Named(NamedColor::Cursor), colores));
            let b = match cur.shape {
                CursorShape::Underline => Bounds::new(pos_cursor + point(px(0.), alto_celda - px(2.)), size(ancho_celda, px(2.))),
                CursorShape::Beam => Bounds::new(pos_cursor, size(px(2.), alto_celda)),
                _ => Bounds::new(pos_cursor, size(ancho_celda, alto_celda)),
            };
            let q = if enfocado && cur.shape != CursorShape::HollowBlock {
                fill(b, if cur.shape == CursorShape::Block { color.opacity(0.6) } else { color })
            } else {
                let mut q = fill(b, gpui::rgba(0));
                q.border_widths = px(1.0).into();
                q.border_color = color;
                q
            };
            d.cursor.push(q);
        }

        self.panel.update(cx, |p, _| {
            p.geom = Some(Geom { origen: bounds.origin, ancho_celda, alto_celda, cursor: pos_cursor });
        });
        d
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _insp: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _rl: &mut (),
        d: &mut Dibujo,
        window: &mut Window,
        cx: &mut App,
    ) {
        let _m = crate::perfil::medir("rejilla.pintado");
        let focus = self.panel.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.panel.clone()), cx);
        if d.pinta_fondo {
            window.paint_quad(fill(bounds, d.fondo));
        }
        for q in d.bloques.drain(..) {
            window.paint_quad(q);
        }
        for q in d.fondos.drain(..) {
            window.paint_quad(q);
        }
        for q in d.resaltes.drain(..) {
            window.paint_quad(q);
        }
        for (mut origen, linea, alto) in d.lineas.drain(..) {
            // Una fila con un glifo de otra fuente (p. ej. U+276F) trae otro ascent/descent y GPUI
            // centra por ahi la linea base: se corrige para que todas las filas compartan la base.
            origen.y += (d.base - (linea.ascent - linea.descent)) / 2.0;
            let _ = linea.paint(origen, alto, TextAlign::Left, None, window, cx);
        }
        for q in d.cursor.drain(..) {
            window.paint_quad(q);
        }
        self.panel.read(cx).registrar_pintado(window);
    }
}

/// Texto de la cabecera de un bloque: glifo, orden a la izquierda y duración (con el código si
/// salió mal) a la derecha. Todo entra en `d.lineas` y se pinta con el resto del texto.
#[allow(clippy::too_many_arguments)]
fn cabecera_bloque(
    b: &Bloque,
    x_texto: Pixels,
    x_marco: Pixels,
    ancho_marco: Pixels,
    y: Pixels,
    alto: Pixels,
    alto_celda: Pixels,
    cols: usize,
    ts: &std::rc::Rc<gpui::WindowTextSystem>,
    d: &mut Dibujo,
) {
    let (glifo, color_glifo) = match (b.en_curso(), b.mal()) {
        (true, _) => ("◐", tema::p().trabajando_t),
        (false, true) => ("✗", tema::p().urgente_t),
        (false, false) => ("✓", tema::p().correcto_t),
    };
    let meta = match (b.duracion, b.codigo) {
        _ if b.en_curso() => "ejecutando".to_string(),
        (Some(t), Some(c)) if c != 0 => format!("{} · salida {}", duracion_texto(t), c),
        (Some(t), _) => duracion_texto(t),
        (None, Some(c)) if c != 0 => format!("salida {c}"),
        _ => String::new(),
    };
    let run = |familia: &str, color: u32, len: usize| TextRun {
        len,
        font: font(familia.to_string()),
        color: Hsla::from(gpui::rgb(color)),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let y_texto = y + (alto - alto_celda) / 2.0;
    let mut meta_ancho = px(0.);
    if !meta.is_empty() {
        let l = ts.shape_line(SharedString::from(meta.clone()), px(tema::BLOQUE_TAM_META), &[run(tema::FUENTE_UI, tema::p().texto_3, meta.len())], None);
        meta_ancho = l.width;
        let origen = point(x_marco + ancho_marco - px(tema::BLOQUE_RELLENO) - l.width, y_texto);
        d.lineas.push((origen, l, alto_celda));
    }
    let l = ts.shape_line(SharedString::from(glifo), px(tema::TAM_FUENTE), &[run(tema::FUENTE_TERM, color_glifo, glifo.len())], None);
    d.lineas.push((point(x_texto + px(4.), y_texto), l, alto_celda));
    // La orden, recortada con «…» para no pisar la duración.
    let ancho_celda = ancho_celda_aprox(ts);
    let libres = (f32::from(ancho_marco) - f32::from(meta_ancho) - 2.0 * tema::BLOQUE_RELLENO - 3.0 * ancho_celda) / ancho_celda;
    let max = (libres.floor().max(1.0) as usize).min(cols);
    let orden: String = if b.orden.chars().count() > max { b.orden.chars().take(max.saturating_sub(1)).chain(std::iter::once('…')).collect() } else { b.orden.clone() };
    if !orden.is_empty() {
        let l = ts.shape_line(SharedString::from(orden.clone()), px(tema::TAM_FUENTE), &[run(tema::FUENTE_TERM, tema::p().texto_ui, orden.len())], Some(px(ancho_celda)));
        d.lineas.push((point(x_texto + px(4. + 2.0 * ancho_celda), y_texto), l, alto_celda));
    }
}

fn ancho_celda_aprox(ts: &std::rc::Rc<gpui::WindowTextSystem>) -> f32 {
    let fid = ts.resolve_font(&font(tema::FUENTE_TERM));
    ts.advance(fid, px(tema::TAM_FUENTE), 'm').map(|s| f32::from(s.width)).unwrap_or(8.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::vte::ansi::NamedColor;

    fn rgb(r: u8, g: u8, b: u8) -> Rgb {
        Rgb { r, g, b }
    }

    #[test]
    fn paleta_ansi_cubo_y_grises() {
        assert_eq!(paleta(1), rgb(0xff, 0x6b, 0x6b)); // rojo = URGENTE del diseño
        assert_eq!(paleta(4), rgb(0x5a, 0xb0, 0xff)); // azul = TRABAJANDO
        assert_eq!(paleta(196), rgb(255, 0, 0));
        assert_eq!(paleta(16), rgb(0, 0, 0));
        assert_eq!(paleta(232), rgb(8, 8, 8));
        assert_eq!(paleta(255), rgb(238, 238, 238));
    }

    #[test]
    fn colores_nombrados_por_defecto() {
        let c = Colors::default();
        assert_eq!(resolver(Color::Named(NamedColor::Foreground), &c), rgb(0xe9, 0xeb, 0xf0));
        assert_eq!(resolver(Color::Named(NamedColor::Background), &c), rgb(0x0c, 0x0d, 0x10));
        assert_eq!(resolver(Color::Named(NamedColor::Cursor), &c), rgb(0xa5, 0x8b, 0xff));
        assert_eq!(resolver(Color::Named(NamedColor::Red), &c), paleta(1));
        assert_eq!(resolver(Color::Spec(rgb(9, 8, 7)), &c), rgb(9, 8, 7));
        assert_eq!(resolver(Color::Indexed(196), &c), rgb(255, 0, 0));
        // Dim: dos tercios del color normal.
        assert_eq!(resolver(Color::Named(NamedColor::DimWhite), &c), {
            let p = paleta(7);
            rgb((p.r as u16 * 2 / 3) as u8, (p.g as u16 * 2 / 3) as u8, (p.b as u16 * 2 / 3) as u8)
        });
    }
}

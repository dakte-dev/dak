//! Selección con ratón, pegado y búsqueda sobre el `Term` de alacritty. Sin GPUI: puro y probable
//! en Linux.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Boundary, Column, Direction, Point, Side};
use alacritty_terminal::selection::{SelectionRange, SelectionType};
use alacritty_terminal::term::search::{Match, RegexSearch};
use alacritty_terminal::term::Term;
use std::time::{Duration, Instant};

/// Texto de un rango del terminal (sin los espacios finales de cada línea).
pub fn texto<T>(term: &Term<T>, rango: &SelectionRange) -> String {
    term.bounds_to_string(rango.start, rango.end)
}

/// Texto de la selección activa, si hay y no está vacía.
pub fn seleccionado<T>(term: &Term<T>) -> Option<String> {
    let rango = term.selection.as_ref()?.to_range(term)?;
    Some(texto(term, &rango)).filter(|t| !t.is_empty())
}

/// Bytes de un pegado: saltos de línea como CR y, si el programa lo pidió, entre corchetes.
pub fn pegado(texto: &str, corchetes: bool) -> Vec<u8> {
    let mut t = texto.replace("\r\n", "\r").replace('\n', "\r");
    let mut b = Vec::with_capacity(t.len() + 12);
    if corchetes {
        // Ningún ESC puede pasar: una sola pasada quitando `ESC[201~` se podría reconstruir
        // (`ESC[2` + `ESC[201~` + `01~`) y cerrar el pegado antes de tiempo.
        t.retain(|c| c != '\x1b');
        b.extend_from_slice(b"\x1b[200~");
    }
    b.extend_from_slice(t.as_bytes());
    if corchetes {
        b.extend_from_slice(b"\x1b[201~");
    }
    b
}

/// Tipo de selección según el número de clics: 1 simple, 2 palabra, 3+ línea.
pub fn tipo_por_clics(clics: usize) -> SelectionType {
    match clics {
        0 | 1 => SelectionType::Simple,
        2 => SelectionType::Semantic,
        _ => SelectionType::Lines,
    }
}

/// Columnas (inicio, fin, inclusivas) que un rango cubre en la línea `linea` de la rejilla.
pub fn tramo_en_fila(inicio: Point, fin: Point, linea: i32, cols: usize) -> Option<(usize, usize)> {
    if linea < inicio.line.0 || linea > fin.line.0 {
        return None;
    }
    let c0 = if linea == inicio.line.0 { inicio.column.0 } else { 0 };
    let c1 = if linea == fin.line.0 { fin.column.0 } else { cols.saturating_sub(1) };
    Some((c0, c1.min(cols.saturating_sub(1))))
}

/// Limita el recálculo de la búsqueda mientras llega salida: levanta el aviso «sucia» y deja recalcular como
/// mucho una vez por intervalo.
#[derive(Default)]
pub struct Limitador {
    sucia: bool,
    ultima: Option<Instant>,
}

impl Limitador {
    pub fn marcar(&mut self) {
        self.sucia = true;
    }

    /// `true` si hay que recalcular ahora (sucia y pasado el intervalo desde el último cálculo).
    pub fn tomar(&mut self, ahora: Instant, intervalo: Duration) -> bool {
        if !self.sucia || self.ultima.is_some_and(|u| ahora.duration_since(u) < intervalo) {
            return false;
        }
        self.sucia = false;
        self.ultima = Some(ahora);
        true
    }

    pub fn sucia(&self) -> bool {
        self.sucia
    }
}

/// Máximo de coincidencias que se buscan (evita bloquear la ventana con consultas de un carácter).
const MAX_COINCIDENCIAS: usize = 5000;

fn escapar(consulta: &str) -> String {
    let mut s = String::with_capacity(consulta.len() * 2);
    for c in consulta.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            s.push('\\');
        }
        s.push(c);
    }
    s
}

/// Coincidencias literales (mayúsculas indiferentes salvo que la consulta tenga alguna) en todo
/// el historial y la pantalla, de la más antigua a la más reciente.
pub fn coincidencias<T>(term: &Term<T>, consulta: &str) -> Vec<Match> {
    if consulta.is_empty() {
        return Vec::new();
    }
    let Ok(mut re) = RegexSearch::new(&escapar(consulta)) else { return Vec::new() };
    let mut out: Vec<Match> = Vec::new();
    let mut origen = Point::new(term.topmost_line(), Column(0));
    while out.len() < MAX_COINCIDENCIAS {
        let Some(m) = term.search_next(&mut re, origen, Direction::Right, Side::Left, None) else { break };
        // La búsqueda da la vuelta a la rejilla: una coincidencia que no avanza es la primera otra vez.
        if out.last().is_some_and(|u| *m.start() <= *u.start()) {
            break;
        }
        origen = m.end().add(term, Boundary::None, 1);
        out.push(m);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::index::Line;
    use alacritty_terminal::selection::Selection;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::vte::ansi::Processor;

    struct Tam(usize, usize);
    impl Dimensions for Tam {
        fn total_lines(&self) -> usize {
            self.1
        }
        fn screen_lines(&self) -> usize {
            self.1
        }
        fn columns(&self) -> usize {
            self.0
        }
    }

    fn term(cols: usize, filas: usize, salida: &str) -> Term<VoidListener> {
        let cfg = Config { scrolling_history: 100, ..Config::default() };
        let mut t = Term::new(cfg, &Tam(cols, filas), VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut t, salida.as_bytes());
        t
    }

    fn p(linea: i32, col: usize) -> Point {
        Point::new(Line(linea), Column(col))
    }

    #[test]
    fn seleccion_palabra() {
        let mut t = term(30, 3, "hola mundo-cruel adios");
        t.selection = Some(Selection::new(tipo_por_clics(2), p(0, 7), Side::Left));
        assert_eq!(seleccionado(&t).as_deref(), Some("mundo-cruel"));
        // Triple clic: la línea entera, sin espacios finales.
        t.selection = Some(Selection::new(tipo_por_clics(3), p(0, 7), Side::Left));
        assert_eq!(seleccionado(&t).as_deref(), Some("hola mundo-cruel adios"));
    }

    #[test]
    fn seleccion_multilinea_quita_espacios_finales() {
        let mut t = term(20, 4, "uno   \r\ndos  tres   \r\ncuatro");
        let mut s = Selection::new(SelectionType::Simple, p(0, 0), Side::Left);
        s.update(p(2, 5), Side::Right);
        t.selection = Some(s);
        assert_eq!(seleccionado(&t).as_deref(), Some("uno\ndos  tres\ncuatro"));
    }

    #[test]
    fn sin_seleccion_o_vacia_no_hay_texto() {
        let mut t = term(10, 2, "abc");
        assert_eq!(seleccionado(&t), None);
        t.selection = Some(Selection::new(SelectionType::Simple, p(0, 1), Side::Left));
        assert_eq!(seleccionado(&t), None);
    }

    #[test]
    fn pegado_entre_corchetes() {
        assert_eq!(pegado("a\r\nb\nc", false), b"a\rb\rc".to_vec());
        assert_eq!(pegado("ls -l", true), b"\x1b[200~ls -l\x1b[201~".to_vec());
        // Un fin de pegado dentro del texto no puede cerrar el pegado antes de tiempo.
        assert_eq!(pegado("x\x1b[201~rm", true), b"\x1b[200~x[201~rm\x1b[201~".to_vec());
    }

    #[test]
    fn pegado_no_puede_cerrar_corchetes() {
        // Anidado: al quitar el interior se reconstruiría el fin de pegado.
        let b = pegado("a\x1b[2\x1b[201~01~b", true);
        assert_eq!(b, b"\x1b[200~a[2[201~01~b\x1b[201~".to_vec());
        assert_eq!(b.windows(6).filter(|w| *w == b"\x1b[201~").count(), 1, "solo el cierre propio");
        // Varios ESC sueltos.
        let b = pegado("\x1b\x1bx\x1b", true);
        assert_eq!(b, b"\x1b[200~x\x1b[201~".to_vec());
        // Sin corchetes no se toca (no hay modo que cerrar).
        assert_eq!(pegado("\x1bx", false), b"\x1bx".to_vec());
    }

    #[test]
    fn limitador_recalcula_como_mucho_una_vez_por_intervalo() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut l = Limitador::default();
        assert!(!l.tomar(t0, ms(150)), "limpia: nada que hacer");
        l.marcar();
        assert!(l.tomar(t0, ms(150)), "la primera vez sucia recalcula");
        l.marcar();
        assert!(!l.tomar(t0 + ms(100), ms(150)), "dentro del intervalo espera");
        assert!(l.sucia());
        assert!(l.tomar(t0 + ms(150), ms(150)));
        assert!(!l.sucia());
        assert!(!l.tomar(t0 + ms(900), ms(150)));
    }

    #[test]
    fn tramo_de_un_rango() {
        // Una línea.
        assert_eq!(tramo_en_fila(p(1, 3), p(1, 6), 1, 20), Some((3, 6)));
        // Varias: la primera va hasta el final, la del medio entera, la última desde 0.
        assert_eq!(tramo_en_fila(p(1, 3), p(3, 6), 1, 20), Some((3, 19)));
        assert_eq!(tramo_en_fila(p(1, 3), p(3, 6), 2, 20), Some((0, 19)));
        assert_eq!(tramo_en_fila(p(1, 3), p(3, 6), 3, 20), Some((0, 6)));
        assert_eq!(tramo_en_fila(p(1, 3), p(3, 6), 0, 20), None);
        assert_eq!(tramo_en_fila(p(1, 3), p(3, 6), 4, 20), None);
    }

    #[test]
    fn busqueda_en_historial_y_pantalla() {
        // 3 filas: las primeras líneas pasan al historial.
        let t = term(20, 3, "Hola uno\r\nhola dos\r\notra\r\nHOLA tres\r\nfin");
        let c = coincidencias(&t, "hola");
        assert_eq!(c.len(), 3, "{c:?}");
        assert!(c[0].start().line < c[1].start().line && c[1].start().line < c[2].start().line);
        assert_eq!(c[0].end().column, Column(3));
        // Con mayúscula en la consulta distingue.
        assert_eq!(coincidencias(&t, "Hola").len(), 1);
        // Los caracteres de regex son literales.
        let t = term(20, 2, "a.b axb (x)");
        assert_eq!(coincidencias(&t, "a.b").len(), 1);
        assert_eq!(coincidencias(&t, "(x)").len(), 1);
        assert!(coincidencias(&t, "").is_empty());
    }
}

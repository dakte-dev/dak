//! Saneado de texto ajeno antes de pintarlo (vista de código y orden de los bloques): una sola
//! función para los dos sitios.

/// Controles C0 y C1 (con DEL) y los de formato (Cf) que cambian lo que se lee sin verse: caracteres
/// bidireccionales (LRM, RLM, ALM, U+202A–202E, U+2066–2069), de ancho cero (U+200B–200F) y las
/// invisibles de U+2060–206F.
fn es_peligroso(c: char) -> bool {
    c.is_control() || matches!(c, '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{AD}' | '\u{180E}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}' | '\u{E0000}'..='\u{E007F}' | '\u{E0100}'..='\u{E01EF}')
}

/// Quita los caracteres peligrosos (o los cambia por `sustituto`, si se da) y cambia los separadores
/// de línea y de párrafo Unicode (U+2028/2029) por un espacio. Los saltos y tabuladores habituales
/// (`\n`, `\r`, `\t`) son controles: quien los quiera como espacio debe cambiarlos antes.
pub fn sanear(s: &str, sustituto: Option<char>) -> String {
    s.chars()
        .filter_map(|c| match c {
            '\u{2028}' | '\u{2029}' => Some(' '),
            c if es_peligroso(c) => sustituto,
            c => Some(c),
        })
        .collect()
}

#[cfg(test)]
mod pruebas {
    use super::sanear;

    #[test]
    fn sanear_quita_controles_formato_y_separadores() {
        // C0, DEL y C1.
        assert_eq!(sanear("a\x1b[1mb\x07\x00c\x7fd\u{85}e\u{9f}", None), "a[1mbcde");
        // Bidi (incluidos LRM, RLM, ALM) y ancho cero.
        assert_eq!(sanear("a\u{202A}\u{202B}\u{202C}\u{202D}\u{202E}b\u{2066}\u{2067}\u{2068}\u{2069}c\u{200E}\u{200F}\u{061C}d\u{200B}\u{200C}\u{200D}e", None), "abcde");
        // Etiquetas Unicode, guion blando, selectores de variación, mongol y hangul de relleno.
        assert_eq!(sanear("a\u{E0041}b\u{AD}c\u{FE0F}d\u{E0100}e\u{180E}f\u{3164}g", None), "abcdefg");
        // U+2028/2029 pasan a espacio, no se quitan.
        assert_eq!(sanear("a\u{2028}b\u{2029}c", None), "a b c");
        // Con sustituto, cada peligroso se sustituye; el texto normal (acentos, emoji, CJK) queda igual.
        assert_eq!(sanear("ñ日本😀\u{202E}x\x1b", Some('\u{b7}')), "ñ日本😀\u{b7}x\u{b7}");
        assert_eq!(sanear("", None), "");
    }
}

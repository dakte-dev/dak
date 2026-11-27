//! Codificación de teclas y ratón hacia el PTY (xterm). Funciones puras, sin GPUI.
//!
//! Los caracteres de control (`Enter`, `Backspace`, `Ctrl+x`) no llegan por WM_CHAR en Windows:
//! se codifican desde el `KeyDownEvent`. El texto normal (y las teclas muertas) llega por el
//! manejador de entrada y aquí devuelve `None`.

/// Modificadores relevantes para codificar una tecla.
#[derive(Clone, Copy, Default, Debug)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// Bytes que se envian al PTY para una tecla. `None` = no la manejamos aqui (texto normal:
/// llega por el manejador de entrada como texto compuesto).
pub fn tecla_a_bytes(key: &str, key_char: Option<&str>, m: Mods, app_cursor: bool) -> Option<Vec<u8>> {
    let un_char = key_char.filter(|c| c.chars().count() == 1);
    // Modificador xterm: 1 + shift + 2*alt + 4*ctrl.
    let xmod = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.ctrl as u8;
    let con_mod = xmod > 1;
    let csi = |fin: &str| -> Vec<u8> {
        if con_mod {
            format!("\x1b[1;{xmod}{fin}").into_bytes()
        } else {
            format!("\x1b[{fin}").into_bytes()
        }
    };
    let tilde = |n: u8| -> Vec<u8> {
        if con_mod {
            format!("\x1b[{n};{xmod}~").into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        }
    };
    let esc_si_alt = |mut b: Vec<u8>| -> Vec<u8> {
        if m.alt {
            b.insert(0, 0x1b);
        }
        b
    };
    let cursor = |fin: &str| -> Vec<u8> {
        if app_cursor && !con_mod {
            format!("\x1bO{fin}").into_bytes()
        } else {
            csi(fin)
        }
    };
    let b = match key {
        "enter" if m.shift || m.alt => b"\x1b\r".to_vec(),
        "enter" if m.ctrl => b"\n".to_vec(),
        "enter" => b"\r".to_vec(),
        "tab" if m.shift => b"\x1b[Z".to_vec(),
        "tab" => esc_si_alt(b"\t".to_vec()),
        "backspace" => esc_si_alt(vec![if m.ctrl { 0x08 } else { 0x7f }]),
        "escape" => vec![0x1b],
        "up" => cursor("A"),
        "down" => cursor("B"),
        "right" => cursor("C"),
        "left" => cursor("D"),
        "home" => cursor("H"),
        "end" => cursor("F"),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" => csi_f(xmod, "P", "OP"),
        "f2" => csi_f(xmod, "Q", "OQ"),
        "f3" => csi_f(xmod, "R", "OR"),
        "f4" => csi_f(xmod, "S", "OS"),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        _ => {
            // Teclas con caracter: solo las manejamos con Ctrl o Alt; el resto es texto.
            if !m.ctrl && !m.alt {
                return None;
            }
            let c = if key == "space" { ' ' } else { un_char.or(Some(key)).filter(|k| k.chars().count() == 1)?.chars().next()? };
            if m.ctrl {
                let byte = match c {
                    'a'..='z' => c as u8 - b'a' + 1,
                    'A'..='Z' => c as u8 - b'A' + 1,
                    ' ' | '@' | '2' => 0,
                    '[' | '3' => 0x1b,
                    '\\' | '4' => 0x1c,
                    ']' | '5' => 0x1d,
                    '^' | '6' => 0x1e,
                    '_' | '/' | '7' => 0x1f,
                    _ => return None,
                };
                esc_si_alt(vec![byte])
            } else {
                esc_si_alt(c.to_string().into_bytes())
            }
        }
    };
    Some(b)
}

/// F1-F4: sin modificadores `ESC O x`; con modificadores `ESC [ 1 ; m x`.
fn csi_f(xmod: u8, fin: &str, sin_mod: &str) -> Vec<u8> {
    if xmod > 1 {
        format!("\x1b[1;{xmod}{fin}").into_bytes()
    } else {
        format!("\x1b{sin_mod}").into_bytes()
    }
}

/// Informe de raton para el programa de dentro. `boton`: 0 izq, 1 medio, 2 der, 64 rueda arriba,
/// 65 rueda abajo. `col`/`fila` empiezan en 0.
pub fn raton_a_bytes(boton: u8, col: usize, fila: usize, pulsado: bool, movimiento: bool, sgr: bool, m: Mods) -> Option<Vec<u8>> {
    let mut b = boton;
    if m.shift {
        b += 4;
    }
    if m.alt {
        b += 8;
    }
    if m.ctrl {
        b += 16;
    }
    if movimiento {
        b += 32;
    }
    if sgr {
        let fin = if pulsado { 'M' } else { 'm' };
        return Some(format!("\x1b[<{b};{};{}{fin}", col + 1, fila + 1).into_bytes());
    }
    // Modo clasico: coordenadas en un byte (+33), maximo 222; soltar = boton 3.
    if col + 33 > 255 || fila + 33 > 255 {
        return None;
    }
    let b = if pulsado || boton >= 64 { b } else { (b & !3) | 3 };
    Some(vec![0x1b, b'[', b'M', b + 32, (col + 33) as u8, (fila + 33) as u8])
}

#[cfg(test)]
mod tests {
    use super::*;

    const NADA: Mods = Mods { ctrl: false, alt: false, shift: false };
    const CTRL: Mods = Mods { ctrl: true, alt: false, shift: false };
    const ALT: Mods = Mods { ctrl: false, alt: true, shift: false };
    const SHIFT: Mods = Mods { ctrl: false, alt: false, shift: true };

    fn t(key: &str, kc: Option<&str>, m: Mods) -> Option<Vec<u8>> {
        tecla_a_bytes(key, kc, m, false)
    }

    #[test]
    fn texto_normal_no_se_maneja_aqui() {
        assert_eq!(t("a", Some("a"), NADA), None);
        assert_eq!(t("a", Some("A"), SHIFT), None);
        assert_eq!(t("space", Some(" "), NADA), None);
        // Letra acentuada por tecla muerta: sigue siendo texto.
        assert_eq!(t("a", Some("\u{e1}"), NADA), None);
    }

    #[test]
    fn teclas_de_control_basicas() {
        assert_eq!(t("enter", None, NADA), Some(b"\r".to_vec()));
        assert_eq!(t("tab", None, NADA), Some(b"\t".to_vec()));
        assert_eq!(t("tab", None, SHIFT), Some(b"\x1b[Z".to_vec()));
        assert_eq!(t("backspace", None, NADA), Some(vec![0x7f]));
        assert_eq!(t("escape", None, NADA), Some(vec![0x1b]));
    }

    #[test]
    fn shift_enter_envia_esc_cr() {
        assert_eq!(t("enter", None, SHIFT), Some(b"\x1b\r".to_vec()));
    }

    #[test]
    fn ctrl_letra_y_alt_letra() {
        assert_eq!(t("c", Some("c"), CTRL), Some(vec![3]));
        assert_eq!(t("z", Some("z"), CTRL), Some(vec![26]));
        assert_eq!(t("space", Some(" "), CTRL), Some(vec![0]));
        assert_eq!(t("b", Some("b"), ALT), Some(b"\x1bb".to_vec()));
        assert_eq!(t("enter", None, ALT), Some(b"\x1b\r".to_vec()));
    }

    #[test]
    fn flechas_normales_y_con_cursor_de_aplicacion() {
        assert_eq!(t("up", None, NADA), Some(b"\x1b[A".to_vec()));
        assert_eq!(tecla_a_bytes("up", None, NADA, true), Some(b"\x1bOA".to_vec()));
        assert_eq!(t("left", None, CTRL), Some(b"\x1b[1;5D".to_vec()));
        assert_eq!(t("right", None, ALT), Some(b"\x1b[1;3C".to_vec()));
        assert_eq!(t("home", None, NADA), Some(b"\x1b[H".to_vec()));
        assert_eq!(tecla_a_bytes("end", None, NADA, true), Some(b"\x1bOF".to_vec()));
    }

    #[test]
    fn navegacion_y_funciones() {
        assert_eq!(t("delete", None, NADA), Some(b"\x1b[3~".to_vec()));
        assert_eq!(t("pageup", None, NADA), Some(b"\x1b[5~".to_vec()));
        assert_eq!(t("delete", None, CTRL), Some(b"\x1b[3;5~".to_vec()));
        assert_eq!(t("f1", None, NADA), Some(b"\x1bOP".to_vec()));
        assert_eq!(t("f5", None, NADA), Some(b"\x1b[15~".to_vec()));
        assert_eq!(t("f12", None, SHIFT), Some(b"\x1b[24;2~".to_vec()));
    }

    #[test]
    fn raton_sgr_y_clasico() {
        assert_eq!(raton_a_bytes(0, 4, 9, true, false, true, NADA), Some(b"\x1b[<0;5;10M".to_vec()));
        assert_eq!(raton_a_bytes(0, 4, 9, false, false, true, NADA), Some(b"\x1b[<0;5;10m".to_vec()));
        assert_eq!(raton_a_bytes(64, 0, 0, true, false, true, CTRL), Some(b"\x1b[<80;1;1M".to_vec()));
        assert_eq!(raton_a_bytes(0, 0, 0, true, true, true, NADA), Some(b"\x1b[<32;1;1M".to_vec()));
        // Clasico: ESC [ M (b+32) (x+33) (y+33); soltar = boton 3.
        assert_eq!(raton_a_bytes(0, 4, 9, true, false, false, NADA), Some(vec![0x1b, b'[', b'M', 32, 37, 42]));
        assert_eq!(raton_a_bytes(0, 4, 9, false, false, false, NADA), Some(vec![0x1b, b'[', b'M', 35, 37, 42]));
        // Fuera de rango del modo clasico (>222): no se informa.
        assert_eq!(raton_a_bytes(0, 300, 0, true, false, false, NADA), None);
    }


    #[test]
    fn teclas_basicas() {
        assert_eq!(t("enter", None, NADA), Some(b"\r".to_vec()));
        assert_eq!(t("backspace", None, NADA), Some(vec![0x7f]));
        assert_eq!(t("c", Some("c"), CTRL), Some(vec![0x03]));
        assert_eq!(t("up", None, NADA), Some(b"\x1b[A".to_vec()));
        assert_eq!(t("down", None, NADA), Some(b"\x1b[B".to_vec()));
        assert_eq!(t("right", None, NADA), Some(b"\x1b[C".to_vec()));
        assert_eq!(t("left", None, NADA), Some(b"\x1b[D".to_vec()));
        // Shift+Enter = ESC CR (salto de línea sin enviar en Claude Code).
        assert_eq!(t("enter", None, SHIFT), Some(vec![0x1b, 0x0d]));
    }
}

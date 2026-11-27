//! Edición en línea del nombre de una pestaña (máquina de estados pura): escribe, Enter guarda, Esc
//! cancela; un nombre vacío vuelve al automático. Solo vive en la ventana (memoria y `estado.json`):
//! no cambia nada en `dakd`. Mientras edita se queda con todas las teclas.

/// Letras que admite un nombre.
pub const MAX_NOMBRE: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Efecto {
    Nada,
    /// Guardar el nombre (`None` = volver al nombre automático).
    Guardar { panel: u32, nombre: Option<String> },
    Cancelar,
}

#[derive(Debug, Default)]
pub struct Renombrar {
    activo: Option<(u32, String)>,
}

/// Recorta a `MAX_NOMBRE` caracteres y quita controles.
fn limpio(s: &str) -> String {
    crate::saneado::sanear(s, None).chars().take(MAX_NOMBRE).collect()
}

impl Renombrar {
    pub fn activo(&self) -> bool {
        self.activo.is_some()
    }

    pub fn consume_teclas(&self) -> bool {
        self.activo()
    }

    /// Empieza a editar la pestaña que contiene el panel local `panel` (una identidad, no una posición) partiendo de su nombre actual.
    pub fn abrir(&mut self, panel: u32, nombre: &str) {
        self.activo = Some((panel, limpio(nombre)));
    }

    pub fn cerrar(&mut self) {
        self.activo = None;
    }

    /// Lo que se pinta: el texto y la pestaña que se edita.
    pub fn vista(&self) -> Option<(String, u32)> {
        self.activo.as_ref().map(|(i, t)| (t.clone(), *i))
    }

    /// Tecla durante la edición. `texto`: el carácter que produce (`key_char` de GPUI).
    pub fn tecla(&mut self, key: &str, texto: Option<&str>, ctrl: bool) -> Efecto {
        let Some((panel, t)) = self.activo.as_mut() else { return Efecto::Nada };
        match key {
            "escape" => {
                self.activo = None;
                Efecto::Cancelar
            }
            "enter" => {
                let panel = *panel;
                let nombre = t.trim().to_string();
                self.activo = None;
                Efecto::Guardar { panel, nombre: (!nombre.is_empty()).then_some(nombre) }
            }
            "backspace" => {
                if ctrl {
                    t.clear();
                } else {
                    t.pop();
                }
                Efecto::Nada
            }
            _ => {
                if let Some(x) = texto.filter(|x| !ctrl && !x.is_empty() && !x.chars().any(char::is_control)) {
                    let sitio = MAX_NOMBRE.saturating_sub(t.chars().count());
                    t.extend(x.chars().take(sitio));
                }
                Efecto::Nada
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn escribe(r: &mut Renombrar, s: &str) {
        for c in s.chars() {
            r.tecla(&c.to_string(), Some(&c.to_string()), false);
        }
    }

    #[test]
    fn empieza_con_el_nombre_actual_y_se_queda_con_las_teclas() {
        let mut r = Renombrar::default();
        assert!(!r.activo() && !r.consume_teclas());
        r.abrir(2, "Brisa");
        assert!(r.activo() && r.consume_teclas());
        assert_eq!(r.vista().unwrap(), ("Brisa".to_string(), 2));
    }

    #[test]
    fn escribir_y_enter_guarda() {
        let mut r = Renombrar::default();
        r.abrir(0, "Aurora");
        r.tecla("backspace", None, true);
        escribe(&mut r, "Tienda");
        assert_eq!(r.tecla("enter", None, false), Efecto::Guardar { panel: 0, nombre: Some("Tienda".into()) });
        assert!(!r.activo());
    }

    #[test]
    fn un_nombre_vacio_restablece_el_automatico() {
        let mut r = Renombrar::default();
        r.abrir(1, "Algo");
        r.tecla("backspace", None, true);
        assert_eq!(r.tecla("enter", None, false), Efecto::Guardar { panel: 1, nombre: None });
        // Solo espacios cuenta como vacio.
        r.abrir(1, "");
        escribe(&mut r, "   ");
        assert_eq!(r.tecla("enter", None, false), Efecto::Guardar { panel: 1, nombre: None });
    }

    #[test]
    fn esc_cancela_sin_guardar() {
        let mut r = Renombrar::default();
        r.abrir(0, "Aurora");
        escribe(&mut r, "xx");
        assert_eq!(r.tecla("escape", None, false), Efecto::Cancelar);
        assert!(!r.activo());
        assert_eq!(r.tecla("enter", None, false), Efecto::Nada, "ya cerrado");
    }

    #[test]
    fn el_nombre_tiene_como_maximo_40_caracteres_y_nada_de_controles() {
        let mut r = Renombrar::default();
        r.abrir(0, "");
        escribe(&mut r, &"a".repeat(100));
        assert_eq!(r.vista().unwrap().0.chars().count(), MAX_NOMBRE);
        assert_eq!(MAX_NOMBRE, 40);
        r.tecla("backspace", None, true);
        assert_eq!(r.tecla("x", Some("\u{1b}[A"), false), Efecto::Nada);
        assert_eq!(r.tecla("c", Some("c"), true), Efecto::Nada, "Ctrl+C no escribe");
        assert_eq!(r.tecla("tab", Some("\t"), false), Efecto::Nada);
        assert_eq!(r.vista().unwrap().0, "", "ni el borrado ni los controles dejan basura");
    }

    #[test]
    fn un_nombre_inicial_largo_se_recorta() {
        let mut r = Renombrar::default();
        r.abrir(0, &"b".repeat(90));
        assert_eq!(r.vista().unwrap().0.chars().count(), MAX_NOMBRE);
    }

    #[test]
    fn el_nombre_guardado_va_sin_espacios_en_los_bordes() {
        let mut r = Renombrar::default();
        r.abrir(0, "");
        escribe(&mut r, "  Hola mundo  ");
        assert_eq!(r.tecla("enter", None, false), Efecto::Guardar { panel: 0, nombre: Some("Hola mundo".into()) });
    }

    #[test]
    fn mover_el_cursor_o_pulsar_otra_cosa_no_cierra() {
        let mut r = Renombrar::default();
        r.abrir(0, "A");
        for k in ["left", "right", "up", "down", "home", "end", "f5"] {
            assert_eq!(r.tecla(k, None, false), Efecto::Nada, "{k}");
            assert!(r.activo(), "{k}");
        }
    }
}

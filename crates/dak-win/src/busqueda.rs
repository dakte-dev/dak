//! Campo de búsqueda de la barra lateral (máquina de estados pura): se abre con el botón de la cabecera
//! o con Ctrl+Shift+K, filtra la lista de proyectos por nombre mientras se escribe, Enter deja el filtro
//! y devuelve el teclado a la terminal, y Esc lo limpia. Mientras está abierto ninguna tecla llega al
//! shell (lo decide `selector_temas::destino_tecla`).

/// Letras que admite el campo.
pub const MAX_LARGO: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Efecto {
    /// Nada que repintar.
    Nada,
    /// Cambió el texto del filtro (hay que repintar la lista).
    Cambio,
    /// El campo se cierra: el teclado vuelve a la terminal (con `Cambio` implícito si se limpió).
    Cerrar,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Busqueda {
    abierta: bool,
    texto: String,
}

impl Busqueda {
    /// ¿El campo tiene el teclado?
    pub fn abierta(&self) -> bool {
        self.abierta
    }

    /// Texto del filtro (también aplica con el campo cerrado, hasta que se limpia con Esc).
    pub fn texto(&self) -> &str {
        &self.texto
    }

    /// ¿Hay un filtro puesto?
    pub fn filtrando(&self) -> bool {
        !self.texto.trim().is_empty()
    }

    pub fn abrir(&mut self) {
        self.abierta = true;
    }

    /// Cierra y limpia (p. ej. al perder la conexión).
    pub fn limpiar(&mut self) {
        self.abierta = false;
        self.texto.clear();
    }

    /// Procesa una tecla con el campo abierto. `texto`: el carácter que produce (`key_char` de GPUI), si
    /// lo hay. Con el campo cerrado no hace nada.
    pub fn tecla(&mut self, key: &str, texto: Option<&str>, ctrl: bool) -> Efecto {
        if !self.abierta {
            return Efecto::Nada;
        }
        match key {
            "escape" => {
                self.limpiar();
                Efecto::Cerrar
            }
            "enter" => {
                self.abierta = false;
                Efecto::Cerrar
            }
            "backspace" => {
                if ctrl {
                    self.texto.clear();
                    return Efecto::Cambio;
                }
                if self.texto.pop().is_some() { Efecto::Cambio } else { Efecto::Nada }
            }
            _ => {
                let Some(t) = texto.filter(|t| !ctrl && !t.is_empty() && !t.chars().any(char::is_control)) else { return Efecto::Nada };
                let antes = self.texto.chars().count();
                self.texto.extend(t.chars().take(MAX_LARGO.saturating_sub(antes)));
                if self.texto.chars().count() == antes { Efecto::Nada } else { Efecto::Cambio }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn escribe(b: &mut Busqueda, s: &str) {
        for c in s.chars() {
            b.tecla(&c.to_string(), Some(&c.to_string()), false);
        }
    }

    #[test]
    fn cerrada_no_hace_nada() {
        let mut b = Busqueda::default();
        assert_eq!(b.tecla("a", Some("a"), false), Efecto::Nada);
        assert_eq!(b.texto(), "");
        assert!(!b.abierta() && !b.filtrando());
    }

    #[test]
    fn escribir_filtra_y_retroceso_borra() {
        let mut b = Busqueda::default();
        b.abrir();
        assert!(b.abierta());
        assert_eq!(b.tecla("a", Some("a"), false), Efecto::Cambio);
        escribe(&mut b, "ur");
        assert_eq!((b.texto(), b.filtrando()), ("aur", true));
        assert_eq!(b.tecla("backspace", None, false), Efecto::Cambio);
        assert_eq!(b.texto(), "au");
        assert_eq!(b.tecla("backspace", None, true), Efecto::Cambio, "Ctrl+Retroceso borra todo");
        assert_eq!(b.texto(), "");
        assert_eq!(b.tecla("backspace", None, false), Efecto::Nada, "nada que borrar");
    }

    #[test]
    fn enter_deja_el_filtro_y_cierra() {
        let mut b = Busqueda::default();
        b.abrir();
        escribe(&mut b, "fa");
        assert_eq!(b.tecla("enter", None, false), Efecto::Cerrar);
        assert!(!b.abierta());
        assert_eq!((b.texto(), b.filtrando()), ("fa", true), "el filtro sigue aplicado");
        // Reabrir conserva el texto; Esc limpia del todo.
        b.abrir();
        assert_eq!(b.texto(), "fa");
        assert_eq!(b.tecla("escape", None, false), Efecto::Cerrar);
        assert_eq!((b.abierta(), b.texto(), b.filtrando()), (false, "", false));
    }

    #[test]
    fn esc_con_el_campo_vacio_solo_cierra() {
        let mut b = Busqueda::default();
        b.abrir();
        assert_eq!(b.tecla("escape", None, false), Efecto::Cerrar);
        assert!(!b.abierta());
    }

    #[test]
    fn las_teclas_de_control_y_los_atajos_no_escriben() {
        let mut b = Busqueda::default();
        b.abrir();
        assert_eq!(b.tecla("c", Some("c"), true), Efecto::Nada, "Ctrl+C no escribe una c");
        assert_eq!(b.tecla("tab", Some("\t"), false), Efecto::Nada);
        assert_eq!(b.tecla("left", None, false), Efecto::Nada);
        assert_eq!(b.tecla("x", Some("\u{1b}[A"), false), Efecto::Nada, "nada de secuencias de control");
        assert_eq!(b.texto(), "");
        assert!(b.abierta(), "sigue con el teclado");
    }

    #[test]
    fn el_largo_esta_acotado() {
        let mut b = Busqueda::default();
        b.abrir();
        escribe(&mut b, &"a".repeat(100));
        assert_eq!(b.texto().chars().count(), MAX_LARGO);
        assert_eq!(b.tecla("b", Some("b"), false), Efecto::Nada, "lleno: no cambia");
        // Los espacios solos no cuentan como filtro.
        let mut c = Busqueda::default();
        c.abrir();
        escribe(&mut c, "   ");
        assert!(!c.filtrando());
    }

    #[test]
    fn limpiar_cierra_y_borra() {
        let mut b = Busqueda::default();
        b.abrir();
        escribe(&mut b, "x");
        b.limpiar();
        assert_eq!((b.abierta(), b.texto()), (false, ""));
    }
}

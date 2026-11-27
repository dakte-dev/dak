//! Selector de temas (Ctrl+Shift+P): máquina de estados pura, sin GPUI, como `proyectos::Confirmacion`.
//! La ventana le pasa teclas y clics y ejecuta el `Efecto` que devuelve: previsualizar un tema,
//! guardarlo o volver al que había. Mientras está abierto se queda con todas las teclas (ninguna
//! llega al shell).

use crate::proyectos::ventana_consume_teclas;
use crate::pestanas::{atajo, Atajo};

/// Lo que la ventana debe hacer tras una tecla o un clic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Efecto {
    /// Nada que hacer.
    Nada,
    /// Aplicar el tema `i` del catálogo sin guardarlo (vista previa en vivo).
    Previsualizar(usize),
    /// Dejar el tema `i` y recordarlo en `estado.json`; el selector se cierra.
    Guardar(usize),
    /// Volver al tema `i` (el que había al abrir); el selector se cierra.
    Restaurar(usize),
}

#[derive(Debug, Clone, Copy)]
struct Abierto {
    /// Tema que había al abrir (al que se vuelve con Esc).
    original: usize,
    /// Fila seleccionada (y tema que se está viendo).
    indice: usize,
}

#[derive(Debug, Default)]
pub struct SelectorTema {
    abierto: Option<Abierto>,
}

/// Quién se queda con una tecla en la ventana.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Destino {
    /// El selector de temas (abierto): flechas, Enter, Esc; el resto se descarta.
    Selector,
    /// Ctrl+Shift+P con el selector abierto: lo cierra cancelando.
    AlternarSelector,
    /// La lista «Retomar…» (abierta): flechas, Enter, Esc; el resto se descarta.
    Retomar,
    /// La confirmación de abrir un proyecto (Enter/Esc).
    Confirmacion,
    /// El campo de búsqueda de la barra lateral: escribe, Enter deja el filtro, Esc lo limpia.
    Busqueda,
    /// El menú contextual (abierto): flechas, Enter, Esc; el resto se descarta.
    Menu,
    /// La lista «Ver lo que te espera» (abierta): flechas, Enter (copia el id), Esc.
    Esperas,
    /// El panel «Espacio» (abierto): flechas, Enter, Espacio, Esc; el resto se descarta.
    Espacio,
    /// La edición en línea del nombre de una pestaña: escribe, Enter guarda, Esc cancela.
    Renombrar,
    /// La confirmación de cerrar una sesión (Enter/Esc).
    Cierre,
    /// Un atajo de la ventana.
    Atajo(Atajo),
    /// Nadie de la ventana: la tecla sigue al panel con foco (el shell).
    Panel,
}

/// Qué modales tienen el teclado en este momento.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modales {
    pub selector: bool,
    pub retomar: bool,
    pub confirmacion: bool,
    /// Tostada de aviso: no consume teclas por sí sola (ver `proyectos::ventana_consume_teclas`).
    pub aviso: bool,
    pub busqueda: bool,
    pub menu: bool,
    pub esperas: bool,
    pub espacio: bool,
    pub renombrar: bool,
    pub cierre: bool,
}

/// Decide quién se queda la tecla. El selector abierto tiene prioridad sobre todo (también sobre
/// la confirmación) y no deja pasar nada al shell ni a los atajos; después la lista «Retomar…», con
/// el mismo trato; después «Ver lo que te espera», el menú, el renombrado, la confirmación de cerrar y la de
/// abrir; después el campo de búsqueda; después los atajos. Una
/// tostada de aviso no consume teclas (ver `proyectos::ventana_consume_teclas`).
pub fn destino_con(m: Modales, key: &str, ctrl: bool, shift: bool, alt: bool) -> Destino {
    let a = atajo(key, ctrl, shift, alt);
    if m.selector {
        return if a == Some(Atajo::Temas) { Destino::AlternarSelector } else { Destino::Selector };
    }
    if m.retomar {
        return Destino::Retomar;
    }
    if m.esperas {
        return Destino::Esperas;
    }
    if m.espacio {
        return Destino::Espacio;
    }
    if m.menu {
        return Destino::Menu;
    }
    if m.renombrar {
        return Destino::Renombrar;
    }
    if m.cierre {
        return Destino::Cierre;
    }
    if ventana_consume_teclas(m.confirmacion, m.aviso) {
        return Destino::Confirmacion;
    }
    if m.busqueda {
        return Destino::Busqueda;
    }
    match a {
        Some(a) => Destino::Atajo(a),
        None => Destino::Panel,
    }
}

/// Como `destino_con` con los modales sueltos (la forma original, que usan las pruebas antiguas).
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn destino_tecla(selector_abierto: bool, retomar_abierto: bool, confirmacion_activa: bool, aviso: bool, key: &str, ctrl: bool, shift: bool, alt: bool) -> Destino {
    destino_con(Modales { selector: selector_abierto, retomar: retomar_abierto, confirmacion: confirmacion_activa, aviso, ..Default::default() }, key, ctrl, shift, alt)
}

/// Texto de la barra de estado que abre el selector.
pub fn texto_barra(nombre: &str) -> String {
    format!("tema: {nombre}")
}

impl SelectorTema {
    pub fn abierto(&self) -> bool {
        self.abierto.is_some()
    }

    /// Fila seleccionada, si está abierto.
    pub fn indice(&self) -> Option<usize> {
        self.abierto.map(|a| a.indice)
    }

    /// ¿La ventana se queda con todas las teclas? Sí mientras esté abierto.
    pub fn consume_teclas(&self) -> bool {
        self.abierto()
    }

    /// Abre con `actual` (tema en uso) seleccionado. Si ya estaba abierto no cambia nada.
    pub fn abrir(&mut self, actual: usize) {
        if self.abierto.is_none() {
            self.abierto = Some(Abierto { original: actual, indice: actual });
        }
    }

    /// Ctrl+Shift+P: abre si está cerrado; si está abierto, cancela (vuelve al tema de antes).
    pub fn alternar(&mut self, actual: usize) -> Efecto {
        match self.abierto.take() {
            Some(a) => Efecto::Restaurar(a.original),
            None => {
                self.abrir(actual);
                Efecto::Nada
            }
        }
    }

    /// Tecla con el selector abierto (`key` como la entrega GPUI; `repetida`: autorrepetición de
    /// una tecla mantenida). `total` = temas del catálogo. Las flechas dan la vuelta por los extremos.
    pub fn tecla(&mut self, key: &str, repetida: bool, total: usize) -> Efecto {
        let Some(a) = self.abierto.as_mut() else { return Efecto::Nada };
        if total == 0 {
            return Efecto::Nada;
        }
        match key {
            "down" | "up" => {
                a.indice = if key == "down" { (a.indice + 1) % total } else { (a.indice + total - 1) % total };
                Efecto::Previsualizar(a.indice)
            }
            // Un Enter mantenido (p. ej. el de un comando anterior) no acepta nada.
            "enter" if repetida => Efecto::Nada,
            "enter" => {
                let i = a.indice;
                self.abierto = None;
                Efecto::Guardar(i)
            }
            "escape" => {
                let o = a.original;
                self.abierto = None;
                Efecto::Restaurar(o)
            }
            _ => Efecto::Nada,
        }
    }

    /// La conexión cayó (pantalla de error): se cierra y se vuelve al tema de antes de abrir.
    pub fn cerrar_restaurando(&mut self) -> Efecto {
        match self.abierto.take() {
            Some(a) => Efecto::Restaurar(a.original),
            None => Efecto::Nada,
        }
    }

    /// Clic en la fila `i`: elegir y guardar.
    pub fn elegir(&mut self, i: usize, total: usize) -> Efecto {
        if self.abierto.is_none() || i >= total {
            return Efecto::Nada;
        }
        self.abierto = None;
        Efecto::Guardar(i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: usize = 6;

    fn abierto_en(i: usize) -> SelectorTema {
        let mut s = SelectorTema::default();
        s.abrir(i);
        s
    }

    #[test]
    fn flechas_previsualizan() {
        let mut s = abierto_en(0);
        assert_eq!(s.tecla("down", false, N), Efecto::Previsualizar(1));
        assert_eq!(s.tecla("down", true, N), Efecto::Previsualizar(2), "la autorrepetición de las flechas sí cuenta");
        assert_eq!(s.tecla("up", false, N), Efecto::Previsualizar(1));
        assert_eq!(s.indice(), Some(1));
        // Dan la vuelta por los extremos.
        let mut s = abierto_en(0);
        assert_eq!(s.tecla("up", false, N), Efecto::Previsualizar(N - 1));
        assert_eq!(s.tecla("down", false, N), Efecto::Previsualizar(0));
        assert!(s.abierto(), "mover no cierra");
    }

    #[test]
    fn esc_restaura() {
        let mut s = abierto_en(2);
        s.tecla("down", false, N);
        s.tecla("down", false, N);
        assert_eq!(s.tecla("escape", false, N), Efecto::Restaurar(2));
        assert!(!s.abierto());
        // Cerrado, Esc ya no hace nada (llega al shell).
        assert_eq!(s.tecla("escape", false, N), Efecto::Nada);
    }

    #[test]
    fn enter_guarda() {
        let mut s = abierto_en(0);
        s.tecla("down", false, N);
        s.tecla("down", false, N);
        assert_eq!(s.tecla("enter", false, N), Efecto::Guardar(2));
        assert!(!s.abierto());
        assert_eq!(s.tecla("enter", false, N), Efecto::Nada, "Enter cerrado no hace nada");
    }

    #[test]
    fn enter_repetido_se_ignora() {
        let mut s = abierto_en(3);
        assert_eq!(s.tecla("enter", true, N), Efecto::Nada);
        assert!(s.abierto());
        assert_eq!(s.tecla("enter", false, N), Efecto::Guardar(3));
    }

    #[test]
    fn ctrl_shift_p_alterna() {
        let mut s = SelectorTema::default();
        assert_eq!(s.alternar(4), Efecto::Nada);
        assert_eq!((s.abierto(), s.indice()), (true, Some(4)));
        s.tecla("up", false, N);
        // Pulsarlo otra vez cancela y vuelve al tema de antes de abrir.
        assert_eq!(s.alternar(3), Efecto::Restaurar(4));
        assert!(!s.abierto());
        assert_eq!(s.alternar(4), Efecto::Nada, "vuelve a abrir");
        assert!(s.abierto());
    }

    #[test]
    fn teclas_no_llegan_al_shell() {
        let mut s = SelectorTema::default();
        assert!(!s.consume_teclas(), "cerrado no se queda con nada");
        s.abrir(0);
        assert!(s.consume_teclas());
        for k in ["a", "tab", "space", "backspace", "left", "1"] {
            assert_eq!(s.tecla(k, false, N), Efecto::Nada, "{k}");
            assert!(s.consume_teclas() && s.indice() == Some(0), "{k} no cierra ni mueve");
        }
        s.tecla("enter", false, N);
        assert!(!s.consume_teclas(), "al cerrar, las teclas vuelven al shell");
    }

    #[test]
    fn clic_elige_y_guarda() {
        let mut s = abierto_en(0);
        assert_eq!(s.elegir(4, N), Efecto::Guardar(4));
        assert!(!s.abierto());
        assert_eq!(s.elegir(1, N), Efecto::Nada, "cerrado, un clic suelto no hace nada");
        let mut s = abierto_en(0);
        assert_eq!(s.elegir(N, N), Efecto::Nada, "fila inexistente");
        assert!(s.abierto());
    }

    #[test]
    fn texto_de_la_barra() {
        assert_eq!(texto_barra("Dak noche"), "tema: Dak noche");
    }

    #[test]
    fn caida_de_la_conexion_cierra_y_restaura() {
        let mut s = abierto_en(1);
        s.tecla("down", false, N);
        s.tecla("down", false, N);
        assert_eq!(s.cerrar_restaurando(), Efecto::Restaurar(1));
        assert!(!s.abierto());
        assert_eq!(s.cerrar_restaurando(), Efecto::Nada, "cerrado no hay nada que restaurar");
    }

    fn dest(selector: bool, confirmacion: bool, aviso: bool, key: &str, ctrl: bool, shift: bool, alt: bool) -> Destino {
        destino_tecla(selector, false, confirmacion, aviso, key, ctrl, shift, alt)
    }

    #[test]
    fn con_la_lista_de_retomar_abierta_nada_va_al_shell_ni_a_los_atajos() {
        for key in ["a", "enter", "escape", "tab", "down", "1", "space"] {
            for (ctrl, shift, alt) in [(false, false, false), (true, false, false), (true, true, false), (false, false, true)] {
                for aviso in [false, true] {
                    assert_eq!(destino_tecla(false, true, false, aviso, key, ctrl, shift, alt), Destino::Retomar, "{key} {ctrl}{shift}{alt}");
                }
            }
        }
        // El selector de temas manda sobre ella; la confirmación nunca coincide (la lista se cierra al elegir).
        assert!(matches!(destino_tecla(true, true, false, false, "enter", false, false, false), Destino::Selector));
        assert_eq!(destino_tecla(false, true, true, false, "t", true, true, false), Destino::Retomar, "Ctrl+Shift+T no abre pestañas con la lista abierta");
    }

    #[test]
    fn con_el_selector_abierto_nada_va_al_shell() {
        for key in ["a", "enter", "escape", "tab", "down", "left", "1", "space"] {
            for (ctrl, shift, alt) in [(false, false, false), (true, false, false), (true, true, false), (false, false, true)] {
                for aviso in [false, true] {
                    let d = dest(true, false, aviso, key, ctrl, shift, alt);
                    assert!(matches!(d, Destino::Selector | Destino::AlternarSelector), "{key} {ctrl}{shift}{alt}: {d:?}");
                }
            }
        }
        // Los atajos de pestañas tampoco se cuelan: Ctrl+Shift+T no abre una pestaña con el selector abierto.
        assert_eq!(dest(true, false, false, "t", true, true, false), Destino::Selector);
        assert_eq!(dest(true, false, false, "p", true, true, false), Destino::AlternarSelector);
    }

    #[test]
    fn el_selector_tiene_prioridad_sobre_la_confirmacion() {
        assert_eq!(dest(true, true, false, "enter", false, false, false), Destino::Selector);
        assert_eq!(dest(true, true, false, "escape", false, false, false), Destino::Selector);
        assert_eq!(dest(false, true, false, "enter", false, false, false), Destino::Confirmacion);
        assert_eq!(dest(false, true, false, "p", true, true, false), Destino::Confirmacion, "la confirmación se queda con todo");
    }

    #[test]
    fn sin_selector_ni_confirmacion_manda_el_atajo_o_el_panel() {
        assert_eq!(dest(false, false, false, "p", true, true, false), Destino::Atajo(Atajo::Temas));
        assert_eq!(dest(false, false, false, "t", true, true, false), Destino::Atajo(Atajo::PestanaNueva));
        assert_eq!(dest(false, false, false, "a", false, false, false), Destino::Panel);
        // Una tostada de aviso no consume teclas: Esc llega al programa.
        assert_eq!(dest(false, false, true, "escape", false, false, false), Destino::Panel);
        assert_eq!(dest(false, false, true, "p", true, false, false), Destino::Panel, "Ctrl+P llega al shell");
    }

    fn con_busqueda(key: &str, ctrl: bool, shift: bool, alt: bool) -> Destino {
        destino_con(Modales { busqueda: true, ..Default::default() }, key, ctrl, shift, alt)
    }

    #[test]
    fn con_la_busqueda_abierta_nada_va_al_shell_ni_a_los_atajos() {
        for key in ["a", "enter", "escape", "tab", "down", "1", "space", "backspace"] {
            for (ctrl, shift, alt) in [(false, false, false), (true, false, false), (true, true, false), (false, false, true)] {
                assert_eq!(con_busqueda(key, ctrl, shift, alt), Destino::Busqueda, "{key} {ctrl}{shift}{alt}");
            }
        }
        // Ctrl+Shift+K con el campo abierto sigue siendo del campo (lo cierra el propio campo).
        assert_eq!(con_busqueda("k", true, true, false), Destino::Busqueda);
    }

    #[test]
    fn la_busqueda_cede_ante_los_modales() {
        let m = |f: fn(&mut Modales)| {
            let mut m = Modales { busqueda: true, ..Default::default() };
            f(&mut m);
            destino_con(m, "enter", false, false, false)
        };
        assert_eq!(m(|m| m.selector = true), Destino::Selector);
        assert_eq!(m(|m| m.retomar = true), Destino::Retomar);
        assert_eq!(m(|m| m.confirmacion = true), Destino::Confirmacion);
    }

    #[test]
    fn destino_con_sin_modales_es_el_de_siempre() {
        let d = |k, c, s, a| destino_con(Modales::default(), k, c, s, a);
        assert_eq!(d("p", true, true, false), Destino::Atajo(Atajo::Temas));
        assert_eq!(d("k", true, true, false), Destino::Atajo(Atajo::Buscar));
        assert_eq!(d("k", true, false, false), Destino::Panel, "Ctrl+K (borrar hasta el final de la linea) llega al shell");
        assert_eq!(d("a", false, false, false), Destino::Panel);
    }

    #[test]
    fn cada_modal_nuevo_se_queda_con_todas_las_teclas() {
        let casos: [(fn(&mut Modales), Destino); 5] = [
            (|m| m.espacio = true, Destino::Espacio),
            (|m| m.menu = true, Destino::Menu),
            (|m| m.esperas = true, Destino::Esperas),
            (|m| m.renombrar = true, Destino::Renombrar),
            (|m| m.cierre = true, Destino::Cierre),
        ];
        for (poner, esperado) in casos {
            let mut m = Modales::default();
            poner(&mut m);
            for key in ["a", "enter", "escape", "tab", "down", "1", "f10", "menu", "backspace"] {
                for (ctrl, shift, alt) in [(false, false, false), (true, false, false), (true, true, false), (false, true, false), (false, false, true)] {
                    assert_eq!(destino_con(m, key, ctrl, shift, alt), esperado, "{esperado:?} {key} {ctrl}{shift}{alt}");
                }
            }
        }
    }

    #[test]
    fn prioridad_entre_modales() {
        let t = Modales { selector: true, retomar: true, esperas: true, espacio: true, menu: true, renombrar: true, cierre: true, confirmacion: true, busqueda: true, aviso: false };
        let sin = |f: fn(&mut Modales)| {
            let mut m = t;
            f(&mut m);
            m
        };
        let d = |m: Modales| destino_con(m, "enter", false, false, false);
        assert_eq!(d(t), Destino::Selector);
        let m = sin(|m| m.selector = false);
        assert_eq!(d(m), Destino::Retomar);
        let m = Modales { retomar: false, ..m };
        assert_eq!(d(m), Destino::Esperas);
        let m = Modales { esperas: false, ..m };
        assert_eq!(d(m), Destino::Espacio);
        let m = Modales { espacio: false, ..m };
        assert_eq!(d(m), Destino::Menu);
        let m = Modales { menu: false, ..m };
        assert_eq!(d(m), Destino::Renombrar);
        let m = Modales { renombrar: false, ..m };
        assert_eq!(d(m), Destino::Cierre);
        let m = Modales { cierre: false, ..m };
        assert_eq!(d(m), Destino::Confirmacion);
        let m = Modales { confirmacion: false, ..m };
        assert_eq!(d(m), Destino::Busqueda);
    }

    #[test]
    fn el_menu_contextual_se_abre_con_la_tecla_menu_o_mayus_f10() {
        let d = |k, c, s, a| destino_con(Modales::default(), k, c, s, a);
        assert_eq!(d("menu", false, false, false), Destino::Atajo(Atajo::MenuContextual));
        assert_eq!(d("f10", false, true, false), Destino::Atajo(Atajo::MenuContextual));
        assert_eq!(d("f10", false, false, false), Destino::Panel, "F10 a secas es del programa de la terminal");
        assert_eq!(d("menu", true, false, false), Destino::Panel);
    }
}

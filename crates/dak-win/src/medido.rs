//! Elemento envoltorio para el diagnóstico `DAK_PERFIL=1`: mide cuánto tarda en cada fase el
//! árbol de la ventana (petición de diseño, cálculo del diseño, prepintado y pintado) y cuenta
//! los cuadros. Sin el diagnóstico solo delega.

use crate::perfil;
use gpui::{AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId, Pixels, Window};
use std::cell::Cell;
use std::time::Instant;

thread_local! {
    /// Fin de la petición de diseño del cuadro en curso: hasta el prepintado corre el cálculo del diseño.
    static FIN_PETICION: Cell<Option<Instant>> = const { Cell::new(None) };
}

pub struct Medido {
    hijo: AnyElement,
}

pub fn medido(hijo: impl IntoElement) -> Medido {
    Medido { hijo: hijo.into_any_element() }
}

impl Element for Medido {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _id: Option<&GlobalElementId>, _insp: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let id = {
            let _m = perfil::medir("arbol.peticion");
            self.hijo.request_layout(window, cx)
        };
        if perfil::activo() {
            FIN_PETICION.with(|f| f.set(Some(Instant::now())));
        }
        (id, ())
    }

    fn prepaint(&mut self, _id: Option<&GlobalElementId>, _insp: Option<&InspectorElementId>, _b: Bounds<Pixels>, _rl: &mut (), window: &mut Window, cx: &mut App) {
        if perfil::activo() {
            if let Some(t) = FIN_PETICION.with(|f| f.take()) {
                perfil::anotar_duracion("arbol.calculo_diseno", t.elapsed());
            }
        }
        let _m = perfil::medir("arbol.prepintado");
        self.hijo.prepaint(window, cx);
    }

    fn paint(&mut self, _id: Option<&GlobalElementId>, _insp: Option<&InspectorElementId>, _b: Bounds<Pixels>, _rl: &mut (), _pp: &mut (), window: &mut Window, cx: &mut App) {
        let _m = perfil::medir("arbol.pintado");
        self.hijo.paint(window, cx);
        perfil::contar("cuadro");
    }
}

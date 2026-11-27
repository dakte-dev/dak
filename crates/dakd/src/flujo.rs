//! Trama `Flujo`: el detalle de una sesión, acotado. El tope es duro: nunca falla ni cierra el socket.

use dak_proto::{EventoLinea, FlujoSesion, TipoEvento};

/// Tope de la carga JSON de una trama `Flujo`.
pub const TOPE_FLUJO: usize = dak_trama::MAX_CARGA_FLUJO;

/// Quita lo que más pesa de un evento (resultado y acciones de un subagente).
fn quitar_resultado_y_acciones(e: &mut EventoLinea) {
    e.resultado = None;
    e.acciones = Vec::new();
}

fn tam(e: &EventoLinea) -> usize {
    serde_json::to_vec(e).map_or(0, |v| v.len())
}

/// JSON de `f` de a lo sumo `tope` bytes. Si no cabe se recorta, por este orden: resultados y acciones de
/// los eventos más antiguos; turnos enteros, del más antiguo al más reciente (siempre queda el último);
/// y, como último recurso, eventos sueltos. Si ni siquiera una línea vacía cabe, solo la sesión.
pub fn serializar_acotado(mut f: FlujoSesion, tope: usize) -> Vec<u8> {
    let entero = serde_json::to_vec(&f).unwrap_or_default();
    if entero.len() <= tope {
        return entero;
    }
    // Lo fijo (id y llaves) más una coma por evento; el resto se lleva por evento.
    let vacio = FlujoSesion { session_id: f.session_id.clone(), linea: Vec::new() };
    let fijo = serde_json::to_vec(&vacio).map_or(0, |v| v.len());
    let mut tams: Vec<usize> = f.linea.iter().map(tam).collect();
    let total = |t: &[usize]| fijo + t.iter().sum::<usize>() + t.len().saturating_sub(1);

    // 1. Resultados y acciones, de los más antiguos a los más recientes.
    for i in 0..f.linea.len() {
        if total(&tams) <= tope {
            break;
        }
        quitar_resultado_y_acciones(&mut f.linea[i]);
        tams[i] = tam(&f.linea[i]);
    }
    // 2. Turnos enteros (hasta el siguiente pedido), sin llegar al último.
    while total(&tams) > tope && f.linea.len() > 1 {
        let hasta = f.linea.iter().skip(1).position(|e| e.tipo == TipoEvento::Pedido).map_or(f.linea.len() - 1, |p| p + 1);
        let hasta = hasta.min(f.linea.len() - 1).max(1);
        f.linea.drain(..hasta);
        tams.drain(..hasta);
    }
    // 3. Último recurso: el detalle del turno que queda y, si hace falta, sus eventos más antiguos.
    for i in 0..f.linea.len() {
        if total(&tams) <= tope {
            break;
        }
        let e = &mut f.linea[i];
        *e = EventoLinea { ts_ms: e.ts_ms, tipo: e.tipo, etiqueta: None, fin_ms: e.fin_ms, ..Default::default() };
        tams[i] = tam(e);
    }
    while total(&tams) > tope && !f.linea.is_empty() {
        f.linea.remove(0);
        tams.remove(0);
    }
    serde_json::to_vec(&f).unwrap_or_default()
}

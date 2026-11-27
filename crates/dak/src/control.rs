//! `POST /control` de `dak` al demonio (que lo reenvía a la ventana conectada).

use std::time::Duration;

use dak_trama::Control;
use dakd::cliente::publicar;

const LIMITE: Duration = Duration::from_millis(1500);

/// Envía el `Control`. `Err` lleva el motivo: 409 = no hay ventana conectada.
pub fn enviar(puerto: u16, ctl: &Control) -> Result<(), String> {
    let cuerpo = serde_json::to_vec(ctl).map_err(|e| e.to_string())?;
    match publicar(puerto, "/control", &cuerpo, LIMITE)? {
        200 => Ok(()),
        409 => Err("409: no hay ventana conectada".to_string()),
        c => Err(format!("dakd respondió {c}")),
    }
}

//! `dak-statusline`: status line de Claude Code. Reenvía el JSON a `dakd`, imprime una línea
//! y, si el demonio no está, lo lanza (como mucho una vez cada 30 s). Nunca falla ni se demora.

mod linea;

use std::io::{ErrorKind, Read};
use std::time::Duration;

use dakd::cliente::{arrancar_dakd, reenviar, ruta_config};
use dakd::{config, fuentes::statusline};

const LIMITE: Duration = Duration::from_millis(300);

fn main() {
    let mut entrada = Vec::new();
    let _ = std::io::stdin().take(1 << 20).read_to_end(&mut entrada);
    let cfg = config::cargar(&ruta_config());

    let panel = std::env::var("DAK_PANE_ID").ok().and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|&p| p >= 1); // el 0 está reservado al demonio
    if let Err(ErrorKind::ConnectionRefused) = reenviar(cfg.puerto, "/statusline", &entrada, panel, LIMITE) {
        arrancar_dakd();
    }
    if let Ok(cambio) = statusline::interpretar(&entrada) {
        println!("{}", linea::formatear(&cambio, &cfg.umbrales));
    }
}

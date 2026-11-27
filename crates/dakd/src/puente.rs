//! `dakd puente`: une stdin/stdout con el socket del demonio. Lo lanza la ventana con `wsl.exe`.

use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use dak_trama::{escribir, leer, Tipo, RECHAZO_VENTANA, SALIDA_DEMONIO_CERRO, SALIDA_NO_ARRANCO, SALIDA_OK, SALIDA_RECHAZADA};
use std::time::{Duration, Instant};

use crate::{cliente, socket};

const ESPERA_ARRANQUE: Duration = Duration::from_secs(5);

fn estado_dir() -> PathBuf {
    std::env::var_os("DAK_ESTADO_DIR").map(PathBuf::from).unwrap_or_else(|| cliente::home().join(".local/state/dak"))
}

/// El proceso que lanzó el puente puede terminar enseguida (otro demonio ya estaba arrancando, p. ej. durante
/// un relevo): si nadie lo espera queda como `[dakd] <defunct>` bajo el puente mientras este viva. Un hilo lo recoge
/// cuando termine (si es el demonio de verdad, no termina y el hilo se va con el puente).
fn recoger_en_segundo_plano(mut hijo: std::process::Child) {
    thread::spawn(move || {
        let _ = hijo.wait();
    });
}

/// Conecta al socket; si no responde, arranca `dakd` (sin el límite de frecuencia) y espera hasta 5 s.
/// `Err` lleva la causa, en español.
fn conectar(ruta: &Path) -> Result<UnixStream, String> {
    if let Ok(s) = UnixStream::connect(ruta) {
        return Ok(s);
    }
    let mut hijo = cliente::lanzar_dakd().map_err(|e| format!("no se pudo lanzar el proceso: {e}"))?;
    let inicio = Instant::now();
    loop {
        match UnixStream::connect(ruta) {
            Ok(s) => {
                recoger_en_segundo_plano(hijo);
                return Ok(s);
            }
            Err(e) => {
                if let Ok(Some(st)) = hijo.try_wait() {
                    if !st.success() {
                        return Err(format!("el proceso terminó con {st}"));
                    }
                }
                if inicio.elapsed() >= ESPERA_ARRANQUE {
                    return Err(format!("no abrió el socket {} en {} s ({e})", ruta.display(), ESPERA_ARRANQUE.as_secs()));
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

/// Devuelve el código de salida (ver `dak_trama::SALIDA_*`).
pub fn correr() -> i32 {
    let ruta = socket::ruta(&estado_dir());
    let s = match conectar(&ruta) {
        Ok(s) => s,
        Err(causa) => {
            eprintln!("dakd no arrancó: {causa}; mira ~/.local/state/dak/dakd.log");
            return SALIDA_NO_ARRANCO;
        }
    };
    let Ok(mut escritor) = s.try_clone() else { return SALIDA_DEMONIO_CERRO };
    let stdin_cerrado = Arc::new(AtomicBool::new(false));
    let hito = stdin_cerrado.clone();
    // stdin -> socket; al EOF se cierra la escritura y el demonio cierra su lado.
    thread::spawn(move || {
        let mut stdin = io::stdin().lock();
        let mut buf = [0u8; 16 * 1024];
        loop {
            match stdin.read(&mut buf) {
                Ok(0) => {
                    hito.store(true, Ordering::SeqCst);
                    break;
                }
                Err(_) => break,
                Ok(n) => {
                    if escritor.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
            }
        }
        let _ = escritor.shutdown(Shutdown::Write);
    });
    // socket -> stdout por tramas, para reconocer el rechazo.
    let mut lector = s;
    let mut stdout = io::stdout().lock();
    let mut rechazada = false;
    loop {
        match leer(&mut lector) {
            Ok(Some(t)) => {
                if t.tipo == Tipo::Datos && t.panel == 0 && t.carga.starts_with(RECHAZO_VENTANA.as_bytes()) {
                    rechazada = true;
                }
                if escribir(&mut stdout, &t).is_err() {
                    return SALIDA_OK; // la ventana ya no lee
                }
            }
            Ok(None) | Err(_) => break,
        }
    }
    if rechazada {
        SALIDA_RECHAZADA
    } else if stdin_cerrado.load(Ordering::SeqCst) {
        SALIDA_OK
    } else {
        SALIDA_DEMONIO_CERRO
    }
}

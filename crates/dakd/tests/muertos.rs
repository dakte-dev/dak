//! Un panel muerto libera sus hilos y descriptores; dakd guarda como mucho 16 muertos.
//! Va en su propio binario: cuenta hilos y descriptores del proceso, y otras pruebas los alterarían.

use dak_trama::{PedidoAbrir, Tamano};
use dakd::paneles::Paneles;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

fn sh(cmd: &str) -> PedidoAbrir {
    PedidoAbrir {
        tam: Tamano { cols: 80, filas: 24 },
        cwd: None,
        argv: Some(vec!["sh".into(), "-c".into(), cmd.into()]),
        titulo: None,
        proyecto: None,
        solicitud: None,
        retomar: None,
    }
}

fn contar(dir: &str) -> usize {
    std::fs::read_dir(dir).unwrap().count()
}

fn hasta(cond: impl FnMut() -> bool, plazo: Duration) -> bool {
    let mut cond = cond;
    let fin = Instant::now() + plazo;
    while Instant::now() < fin {
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    cond()
}

#[test]
fn muertos_no_acumulan_recursos() {
    let (tx, _rx) = channel();
    let mut p = Paneles::new(tx);
    let (hilos, fds) = (contar("/proc/self/task"), contar("/proc/self/fd"));
    p.sin_ventana(); // desconexión: nadie recoge `Salida`
    let ids: Vec<u32> = (0..30).map(|_| p.abrir(sh("exit 3")).unwrap()).collect();
    assert!(hasta(|| ids.iter().all(|id| p.lista().iter().all(|v| v.panel != *id || !v.vivo)), Duration::from_secs(10)));
    let ok = hasta(|| contar("/proc/self/task") <= hilos && contar("/proc/self/fd") <= fds, Duration::from_secs(5));
    let (h2, f2) = (contar("/proc/self/task"), contar("/proc/self/fd"));
    assert!(ok, "hilos {hilos} -> {h2}, descriptores {fds} -> {f2}");
    // Tope de 16 muertos: se descarta el más antiguo.
    let l = p.lista();
    assert!(l.len() <= 16, "{} muertos guardados", l.len());
    assert!(l.iter().all(|v| !v.vivo));
    let min = l.iter().map(|v| v.panel).min().unwrap();
    assert!(min > ids[ids.len() - 17], "quedó un panel demasiado antiguo: {min}");
    // El búfer de un muerto que se conserva sigue disponible.
    assert!(p.bufer(*ids.last().unwrap()).len() <= 256 * 1024);
}

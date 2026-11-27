//! Lanzamiento de hijos durante un relevo: el cerrojo de lanzadores, el registro de sondeos en curso y el segador.

use std::process::{Command, Stdio};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

#[test]
fn con_los_lanzamientos_detenidos_un_sondeo_espera_a_que_se_reanuden() {
    let guardia = dakd::lanzar::detener_lanzamientos();
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let r = dakd::comando::correr(&["true".to_string()], Duration::from_secs(5));
        let _ = tx.send(r.is_ok());
    });
    assert!(rx.recv_timeout(Duration::from_millis(400)).is_err(), "el sondeo se lanzó con los lanzamientos detenidos");
    drop(guardia);
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(true));
}

#[test]
fn los_sondeos_en_curso_se_registran_con_su_pid_y_su_plazo() {
    // El registro es global y otras pruebas lanzan sondeos a la vez: el nuestro se reconoce por su plazo (9 s).
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(dakd::comando::correr(&["sleep".to_string(), "1".to_string()], Duration::from_secs(9)));
    });
    let t = Instant::now();
    let mio = loop {
        if let Some(s) = dakd::comando::en_curso().into_iter().find(|s| s.plazo_ms.is_some_and(|p| p > 7000)) {
            break s;
        }
        assert!(t.elapsed() < Duration::from_secs(3), "el sondeo no se registró");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(mio.pid > 0);
    assert!(mio.plazo_ms.unwrap() <= 9000, "plazo restante {:?} ms", mio.plazo_ms);
    let _ = rx.recv_timeout(Duration::from_secs(5));
    assert!(!dakd::comando::en_curso().iter().any(|s| s.pid == mio.pid), "el sondeo terminado sigue registrado");
}

fn hijo_que_sale() -> std::process::Child {
    Command::new("sh").arg("-c").arg("exit 0").stdout(Stdio::null()).spawn().unwrap()
}

#[test]
fn el_segador_solo_recoge_los_pids_del_volcado_y_nunca_roba_otros_hijos() {
    let (listado, ajeno) = (hijo_que_sale(), hijo_que_sale());
    let (p_listado, p_ajeno) = (listado.id() as i32, ajeno.id() as i32);
    std::thread::sleep(Duration::from_millis(400)); // ya son zombis
    assert_eq!(dakd::relevo::segar_ahora(&[p_listado]), 1);
    // El listado ya no existe como hijo (lo recogió el segador)...
    let mut st = 0;
    assert_eq!(unsafe { libc::waitpid(p_listado, &mut st, libc::WNOHANG) }, -1, "el segador no recogió al listado");
    // ... y el ajeno sigue ahí para quien lo espera (su `wait` no da ECHILD).
    let mut ajeno = ajeno;
    assert!(ajeno.try_wait().unwrap().is_some_and(|s| s.success()), "el segador robó al hijo ajeno {p_ajeno}");
    std::mem::forget(listado);
}

#[test]
fn el_segador_no_toca_a_un_listado_que_sigue_vivo() {
    let mut vivo = Command::new("sleep").arg("5").spawn().unwrap();
    assert_eq!(dakd::relevo::segar_ahora(&[vivo.id() as i32]), 0);
    assert!(vivo.try_wait().unwrap().is_none());
    let _ = vivo.kill();
    let _ = vivo.wait();
}

#[test]
fn un_xdg_runtime_dir_largo_da_un_mensaje_claro() {
    let largo = std::env::temp_dir().join("x".repeat(110)).join("dak/dakd-ctl.sock");
    let e = dakd::socket::comprobar_largo_ruta(&largo).unwrap_err();
    assert!(e.contains("XDG_RUNTIME_DIR") && e.contains("108"), "{e}");
    assert!(dakd::socket::comprobar_largo_ruta(std::path::Path::new("/run/user/1000/dak/dakd-ctl.sock")).is_ok());
    // Ligar con una ruta así da el mismo mensaje, no el «path must be shorter than SUN_LEN» de la biblioteca.
    let e = dakd::socket::ligar_privado(&largo).unwrap_err().to_string();
    assert!(e.contains("XDG_RUNTIME_DIR"), "{e}");
}

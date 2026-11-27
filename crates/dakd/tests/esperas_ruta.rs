//! `PedirEsperas` y `PedirRutaWin` por el socket del demonio (menú contextual de la ventana).

use dak_trama::{escribir, leer, PedidoEsperas, PedidoRutaWin, RespuestaEsperas, RespuestaRutaWin, Tipo, Trama};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

const PLAZO: Duration = Duration::from_secs(10);

fn dir_unico() -> PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    loop {
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let d = std::env::temp_dir().join(format!("dakd-esp-{}-{}", std::process::id(), n));
        if std::fs::create_dir(&d).is_ok() {
            return d;
        }
    }
}

fn puerto_libre() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

struct Demonio {
    hijo: Child,
    dir: PathBuf,
}
impl Drop for Demonio {
    fn drop(&mut self) {
        let _ = self.hijo.kill();
        let _ = self.hijo.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn salud_ok(puerto: u16) -> bool {
    use std::io::{Read, Write};
    let Ok(mut s) = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], puerto)), Duration::from_secs(1)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
    if s.write_all(format!("GET /salud HTTP/1.0\r\nHost: 127.0.0.1:{puerto}\r\n\r\n").as_bytes()).is_err() {
        return false;
    }
    let mut r = String::new();
    let _ = s.read_to_string(&mut r);
    r.contains(" 200")
}

/// Un demonio con un `espacios.listar` falso (con 40 tarjetas esperando en «aurora» y el workspace de
/// «aurora» y «sinws») y un `wslpath` falso en el PATH.
fn demonio() -> Demonio {
    let dir = dir_unico();
    std::fs::create_dir_all(dir.join("run")).unwrap();
    std::fs::create_dir_all(dir.join("ws/aurora")).unwrap();
    let tarjetas: Vec<String> = (0..40).map(|i| format!(r#"{{"id":"T-{i:03}","titulo":"Tarjeta {i}","dias_sin_cambio":{}}}"#, i % 7)).collect();
    let resumen = format!(
        r#"{{"version":1,"proyectos":[{{"slug":"aurora","nombre":"Aurora","workspace":"{}","esperando":[{}]}},{{"slug":"sinws","nombre":"Sin","esperando":[]}}]}}"#,
        dir.join("ws/aurora").display(),
        tarjetas.join(",")
    );
    std::fs::write(dir.join("resumen.json"), resumen).unwrap();
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    let wslpath = dir.join("bin/wslpath");
    std::fs::write(&wslpath, "#!/bin/sh\nprintf 'C:\\\\falso\\\\%s\\n' \"$2\"\n").unwrap();
    std::fs::set_permissions(&wslpath, std::fs::Permissions::from_mode(0o755)).unwrap();
    let puerto = puerto_libre();
    let cfg = dir.join("config.toml");
    std::fs::write(
        &cfg,
        format!("[espacios]\nlistar = [\"cat\", \"{}\"]\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n[pedidos]\nlistar = []\n", dir.join("resumen.json").display()),
    )
    .unwrap();
    let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
    let hijo = Command::new(env!("CARGO_BIN_EXE_dakd"))
        .env("HOME", &dir)
        .env("XDG_RUNTIME_DIR", dir.join("run"))
        .env("DAK_ESTADO_DIR", dir.join("estado"))
        .env("SHELL", "bash")
        .env("PATH", path)
        .args(["--config", cfg.to_str().unwrap(), "--puerto", &puerto.to_string(), "--estado-dir", dir.join("estado").to_str().unwrap()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let d = Demonio { hijo, dir };
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(20) {
        let modo = std::fs::metadata(d.dir.join("run/dak/dakd.sock")).map(|m| m.permissions().mode() & 0o777).unwrap_or(0);
        if modo == 0o600 && salud_ok(puerto) {
            return d;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("dakd no quedó listo");
}

struct Ventana {
    rx: Receiver<Trama>,
    s: UnixStream,
}
impl Ventana {
    fn conectar(d: &Demonio) -> Ventana {
        let s = UnixStream::connect(d.dir.join("run/dak/dakd.sock")).unwrap();
        let mut r = s.try_clone().unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            while let Ok(Some(t)) = leer(&mut r) {
                if tx.send(t).is_err() {
                    break;
                }
            }
        });
        let v = Ventana { rx, s };
        assert!(v.hasta(|t| t.tipo == Tipo::Lista).is_some(), "sin Lista");
        v
    }
    fn hasta(&self, f: impl Fn(&Trama) -> bool) -> Option<Trama> {
        let fin = Instant::now() + PLAZO;
        while let Some(resto) = fin.checked_duration_since(Instant::now()) {
            match self.rx.recv_timeout(resto) {
                Ok(t) if f(&t) => return Some(t),
                Ok(_) => {}
                Err(_) => return None,
            }
        }
        None
    }
    fn pedir_esperas(&mut self, solicitud: u32, slug: &str) -> RespuestaEsperas {
        let p = PedidoEsperas { solicitud, slug: slug.into() };
        escribir(&mut self.s, &Trama { tipo: Tipo::PedirEsperas, panel: 0, carga: serde_json::to_vec(&p).unwrap() }).unwrap();
        let t = self.hasta(|t| t.tipo == Tipo::Esperas).expect("sin respuesta a PedirEsperas");
        serde_json::from_slice(&t.carga).unwrap()
    }
    fn pedir_ruta(&mut self, p: &PedidoRutaWin) -> RespuestaRutaWin {
        escribir(&mut self.s, &Trama { tipo: Tipo::PedirRutaWin, panel: 0, carga: serde_json::to_vec(p).unwrap() }).unwrap();
        let t = self.hasta(|t| t.tipo == Tipo::RutaWin).expect("sin respuesta a PedirRutaWin");
        serde_json::from_slice(&t.carga).unwrap()
    }
}

/// Espera a que el `Estado` del demonio tenga el proyecto «aurora» (el sondeo de espacios es asíncrono).
fn esperar_proyecto(v: &Ventana) {
    let hay = |t: &Trama| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("\"aurora\"");
    assert!(v.hasta(hay).is_some(), "el demonio no cargó los espacios");
}

#[test]
fn esperas_de_una_proyecto_por_el_socket() {
    let d = demonio();
    let mut v = Ventana::conectar(&d);
    esperar_proyecto(&v);
    let r = v.pedir_esperas(5, "aurora");
    assert_eq!((r.solicitud, r.slug.as_str(), r.error.clone()), (5, "aurora", None));
    assert_eq!((r.items.len(), r.total), (30, 40), "30 como mucho y el total de las que hay");
    assert_eq!(r.items[0].id, "T-000");
    assert_eq!(r.items[1].titulo, "Tarjeta 1");
    let r = v.pedir_esperas(6, "nadie");
    assert_eq!((r.solicitud, r.error.as_deref(), r.items.len()), (6, Some("proyecto desconocido"), 0));
    let r = v.pedir_esperas(7, "sinws");
    assert_eq!((r.error, r.total), (None, 0));
}

#[test]
fn ruta_windows_de_una_proyecto_sin_que_la_ventana_mande_rutas() {
    let d = demonio();
    let mut v = Ventana::conectar(&d);
    esperar_proyecto(&v);
    let r = v.pedir_ruta(&PedidoRutaWin { solicitud: 1, slug: Some("aurora".into()), panel: None });
    assert_eq!(r.error, None);
    let ruta = r.ruta.expect("ruta");
    assert!(ruta.starts_with("C:\\falso\\") && ruta.ends_with("ws/aurora"), "{ruta}");
    // Sin carpeta conocida, proyecto o panel desconocidos, o sin nada: error y sin ruta.
    for p in [
        PedidoRutaWin { solicitud: 2, slug: Some("sinws".into()), panel: None },
        PedidoRutaWin { solicitud: 3, slug: Some("nadie".into()), panel: None },
        PedidoRutaWin { solicitud: 4, slug: None, panel: Some(999) },
        PedidoRutaWin { solicitud: 5, slug: None, panel: None },
    ] {
        let r = v.pedir_ruta(&p);
        assert!(r.ruta.is_none() && r.error.is_some(), "{p:?}: {r:?}");
        assert_eq!(r.solicitud, p.solicitud);
    }
}

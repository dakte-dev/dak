//! Espacio en disco por el socket del demonio: cifras, medición, pesos, limpieza y tarjeta de revisión.
//! Todo con HOME, PATH y herramientas falsos (`DAKD_PRUEBA_BINARIOS`): nunca se ejecuta un limpiador real.

use dak_trama::{escribir, leer, AvanceLimpieza, EstadoLimpieza, PedidoEspacio, PedidoLimpiar, PedidoPesos, PedidoRevision, RespuestaEspacio, RespuestaPesos, RespuestaRevision, Tipo, Trama};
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
        let d = std::env::temp_dir().join(format!("dakd-espsock-{}-{}", std::process::id(), n));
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

/// Un demonio con HOME falso: caché de npm con 1 MB, workspace de «aurora» y `npm`/`gestor` falsos.
fn demonio() -> Demonio {
    let dir = dir_unico();
    std::fs::create_dir_all(dir.join("run")).unwrap();
    std::fs::create_dir_all(dir.join("ws/aurora/grande")).unwrap();
    std::fs::write(dir.join("ws/aurora/grande/f.bin"), vec![1u8; 2 << 20]).unwrap();
    std::fs::create_dir_all(dir.join(".npm/_cacache")).unwrap();
    std::fs::write(dir.join(".npm/_cacache/a"), vec![2u8; 1 << 20]).unwrap();
    let resumen = format!(
        r#"{{"version":1,"proyectos":[{{"slug":"aurora","nombre":"Aurora","workspace":"{}","esperando":[]}}]}}"#,
        dir.join("ws/aurora").display()
    );
    std::fs::write(dir.join("resumen.json"), resumen).unwrap();
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    let herramienta = |nombre: &str, cuerpo: String| {
        let p = dir.join("bin").join(nombre);
        std::fs::write(&p, cuerpo).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    // El `npm` falso solo vacía la caché del árbol falso de esta prueba.
    herramienta("npm", format!("#!/bin/sh\nfind {}/.npm/_cacache -type f -delete\nexit 0\n", dir.display()));
    herramienta("gestor", "#!/bin/sh\ncase \"$1\" in add) echo 'TK-0042 · /x';; esac\nexit 0\n".to_string());
    let puerto = puerto_libre();
    let cfg = dir.join("config.toml");
    std::fs::write(
        &cfg,
        format!("[espacios]\nlistar = [\"cat\", \"{}\"]\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n[pedidos]\nlistar = []\ncrear = [\"gestor\", \"add\", \"{{slug}}\", \"{{titulo}}\"]\n", dir.join("resumen.json").display()),
    )
    .unwrap();
    let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
    let hijo = Command::new(env!("CARGO_BIN_EXE_dakd"))
        .env("HOME", &dir)
        .env("XDG_RUNTIME_DIR", dir.join("run"))
        .env("DAK_ESTADO_DIR", dir.join("estado"))
        .env("SHELL", "bash")
        .env("PATH", path)
        // Solo estas herramientas: ni el cargo real del PATH.
        .env("DAKD_PRUEBA_BINARIOS", dir.join("bin"))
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
    fn enviar<T: serde::Serialize>(&mut self, tipo: Tipo, p: &T) {
        escribir(&mut self.s, &Trama { tipo, panel: 0, carga: serde_json::to_vec(p).unwrap() }).unwrap();
    }
    fn esperar<T: serde::de::DeserializeOwned>(&self, tipo: Tipo, f: impl Fn(&T) -> bool) -> T {
        let t = self.hasta(|t| t.tipo == tipo && serde_json::from_slice::<T>(&t.carga).is_ok_and(|v| f(&v))).unwrap_or_else(|| panic!("sin respuesta {tipo:?}"));
        serde_json::from_slice(&t.carga).unwrap()
    }
}

fn esperar_proyecto(v: &Ventana) {
    let hay = |t: &Trama| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("\"aurora\"");
    assert!(v.hasta(hay).is_some(), "el demonio no cargó los espacios");
}

#[test]
fn cifras_medicion_pesos_limpieza_y_revision_por_el_socket() {
    let d = demonio();
    let mut v = Ventana::conectar(&d);
    esperar_proyecto(&v);

    v.enviar(Tipo::PedirEspacio, &PedidoEspacio { solicitud: 1, solo_disco: true });
    let r: RespuestaEspacio = v.esperar(Tipo::Espacio, |r: &RespuestaEspacio| r.solicitud == 1);
    assert!(r.disco.is_some_and(|d| d.wsl_total > 0) && r.grupos.is_empty());

    v.enviar(Tipo::MedirEspacio, &PedidoEspacio { solicitud: 2, solo_disco: false });
    let r: RespuestaEspacio = v.esperar(Tipo::Espacio, |r: &RespuestaEspacio| !r.midiendo && !r.grupos.is_empty());
    let lim = r.grupos.iter().find(|g| g.id == "limpiable").unwrap();
    assert_eq!(lim.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["npm"], "{lim:?}");
    assert_eq!(lim.items[0].comando, Some(format!("npm cache clean --force --cache {}/.npm", d.dir.display())));
    let proyectos = r.grupos.iter().find(|g| g.id == "proyectos").unwrap();
    assert_eq!(proyectos.items[0].slug.as_deref(), Some("aurora"));
    assert!(std::fs::metadata(d.dir.join("estado/espacio.json")).is_ok(), "caché en disco");

    v.enviar(Tipo::PedirPesos, &PedidoPesos { solicitud: 3, slug: "aurora".into() });
    let p: RespuestaPesos = v.esperar(Tipo::Pesos, |p: &RespuestaPesos| p.solicitud == 3);
    assert_eq!(p.items[0].ruta, "grande/f.bin");
    v.enviar(Tipo::PedirPesos, &PedidoPesos { solicitud: 4, slug: "../../etc".into() });
    let p: RespuestaPesos = v.esperar(Tipo::Pesos, |p: &RespuestaPesos| p.solicitud == 4);
    assert!(p.error.is_some() && p.items.is_empty());

    // Limpiar: un id medido y uno inventado.
    v.enviar(Tipo::Limpiar, &PedidoLimpiar { solicitud: 5, ids: vec!["npm".into(), "cargo:/etc".into()] });
    let mut pasos = Vec::new();
    loop {
        let a: AvanceLimpieza = v.esperar(Tipo::Limpieza, |a: &AvanceLimpieza| a.solicitud == 5);
        let fin = a.estado == EstadoLimpieza::Fin;
        pasos.push((a.id, a.estado));
        if fin {
            break;
        }
    }
    assert_eq!(
        pasos,
        [
            ("npm".to_string(), EstadoLimpieza::Limpiando),
            ("npm".to_string(), EstadoLimpieza::Hecho),
            ("cargo:/etc".to_string(), EstadoLimpieza::Omitido),
            (String::new(), EstadoLimpieza::Fin)
        ]
    );
    assert!(!d.dir.join(".npm/_cacache/a").exists(), "el npm falso vació la caché falsa");

    v.enviar(Tipo::PedirRevision, &PedidoRevision { solicitud: 6, slug: "aurora".into() });
    let r: RespuestaRevision = v.esperar(Tipo::Revision, |r: &RespuestaRevision| r.solicitud == 6);
    assert_eq!((r.tarjeta.as_deref(), r.error), (Some("TK-0042"), None));
    v.enviar(Tipo::PedirRevision, &PedidoRevision { solicitud: 7, slug: "nadie".into() });
    let r: RespuestaRevision = v.esperar(Tipo::Revision, |r: &RespuestaRevision| r.solicitud == 7);
    assert!(r.tarjeta.is_none() && r.error.is_some());
}

use dak_trama::{PedidoConversaciones, RespuestaConversaciones, desempaquetar_leer, leer, escribir, Control, PedidoLeer, RespuestaLeer, EcoAbrir, PanelVivo, PedidoAbrir, Tamano, Tipo, Trama};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

/// Puerto libre por bind a :0. Nunca devuelve dos veces el mismo en este proceso de pruebas.
fn puerto_libre() -> u16 {
    static USADOS: std::sync::Mutex<Vec<u16>> = std::sync::Mutex::new(Vec::new());
    loop {
        let p = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut u = USADOS.lock().unwrap_or_else(|e| e.into_inner());
        if !u.contains(&p) {
            u.push(p);
            return p;
        }
    }
}

/// Directorio temporal único por prueba: `create_dir` falla si ya existe, así que nunca se comparte.
fn dir_unico() -> PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    loop {
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let d = std::env::temp_dir().join(format!("dakd-sock-{}-{}", std::process::id(), n));
        if std::fs::create_dir(&d).is_ok() {
            return d;
        }
    }
}

struct Demonio {
    hijo: Child,
    puerto: u16,
    dir: PathBuf,
}
impl Demonio {
    fn socket(&self) -> PathBuf {
        self.dir.join("run/dak/dakd.sock")
    }
    fn cmd(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_dakd"));
        c.env("HOME", &self.dir)
            .env("XDG_RUNTIME_DIR", self.dir.join("run"))
            .env("DAK_ESTADO_DIR", self.dir.join("estado"))
            .env("SHELL", "bash")
            // Estas ventanas de prueba son «antiguas» (sin saludo de secuencia): que no esperen 2 s por conexión.
            .env("DAKD_PRUEBA_ESPERA_HOLA_MS", "300")
            .env("DAK_DAKD", env!("CARGO_BIN_EXE_dakd"));
        c
    }
}
impl Drop for Demonio {
    fn drop(&mut self) {
        let _ = self.hijo.kill();
        let _ = self.hijo.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn demonio() -> Demonio {
    demonio_con(|_| "[espacios]\nlistar = [\"true\"]\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n".to_string())
}

/// `config`: recibe el directorio temporal del demonio y devuelve el texto de su `config.toml`.
fn demonio_con(config: impl Fn(&std::path::Path) -> String) -> Demonio {
    let puerto = puerto_libre();
    let dir = dir_unico();
    std::fs::create_dir_all(dir.join("run")).unwrap();
    let cfg = dir.join("config.toml");
    std::fs::write(&cfg, config(&dir)).unwrap();
    let mut d = Demonio { hijo: Command::new("true").spawn().unwrap(), puerto, dir };
    let hijo = d
        .cmd()
        .args(["--config", cfg.to_str().unwrap(), "--puerto", &puerto.to_string()])
        .args(["--estado-dir", d.dir.join("estado").to_str().unwrap()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    d.hijo = hijo;
    // Sondeo sin conectarse al socket como ventana (el cupo es de una): `GET /salud` y el socket
    // ya creado con sus permisos finales. Reintenta hasta un tope.
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(20) {
        let modo = std::fs::metadata(d.socket()).map(|m| m.permissions().mode() & 0o777).unwrap_or(0);
        if modo == 0o600 && salud_ok(puerto) {
            return d;
        }
        if let Ok(Some(st)) = d.hijo.try_wait() {
            panic!("dakd terminó al arrancar: {st}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("dakd no quedó listo en 20 s");
}

fn salud_ok(puerto: u16) -> bool {
    let Ok(mut s) = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], puerto)), Duration::from_millis(500)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    if s.write_all(format!("GET /salud HTTP/1.0\r\nHost: 127.0.0.1:{puerto}\r\n\r\n").as_bytes()).is_err() {
        return false;
    }
    let mut r = String::new();
    let _ = s.read_to_string(&mut r);
    r.contains("200")
}

struct Ventana {
    rx: Receiver<Trama>,
    w: Box<dyn Write>,
    cierre: Option<UnixStream>,
}
impl Drop for Ventana {
    fn drop(&mut self) {
        // El hilo lector conserva un clon del socket: hay que cerrarlo explícitamente.
        if let Some(s) = &self.cierre {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }
}
impl Ventana {
    fn desde(r: impl Read + Send + 'static, w: impl Write + 'static) -> Ventana {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut r = r;
            while let Ok(Some(t)) = leer(&mut r) {
                if tx.send(t).is_err() {
                    break;
                }
            }
        });
        Ventana { rx, w: Box::new(w), cierre: None }
    }
    fn conectar(d: &Demonio) -> Ventana {
        let s = UnixStream::connect(d.socket()).unwrap();
        let mut v = Ventana::desde(s.try_clone().unwrap(), s.try_clone().unwrap());
        v.cierre = Some(s);
        v
    }
    /// Conecta reintentando mientras el demonio aún no suelta a la ventana anterior (hasta recibir `Lista`).
    fn reconectar(d: &Demonio) -> (Ventana, Trama) {
        let fin = Instant::now() + Duration::from_secs(10);
        loop {
            let v = Ventana::conectar(d);
            // El demonio espera 400 ms el saludo de secuencia de una ventana antes de tratarla como antigua.
            if let Some(l) = v.hasta(Duration::from_millis(1500), |t| t.tipo == Tipo::Lista) {
                return (v, l);
            }
            assert!(Instant::now() < fin, "no se pudo reconectar");
        }
    }
    fn enviar(&mut self, tipo: Tipo, panel: u32, carga: &[u8]) {
        escribir(&mut self.w, &Trama { tipo, panel, carga: carga.to_vec() }).unwrap();
    }
    /// Recibe tramas hasta la primera que cumpla `f`.
    fn hasta(&self, plazo: Duration, f: impl Fn(&Trama) -> bool) -> Option<Trama> {
        let fin = Instant::now() + plazo;
        while let Some(resto) = fin.checked_duration_since(Instant::now()) {
            match self.rx.recv_timeout(resto) {
                Ok(t) if f(&t) => return Some(t),
                Ok(_) => {}
                Err(_) => return None,
            }
        }
        None
    }
    /// Acumula los `Datos` del panel hasta que lo acumulado contenga el final explícito `fin`
    /// (o venza el plazo, o la conexión se cierre) y devuelve todo lo acumulado.
    fn datos(&self, panel: u32, fin_texto: &str, plazo: Duration) -> String {
        let fin = Instant::now() + plazo;
        let mut acc = Vec::new();
        while let Some(resto) = fin.checked_duration_since(Instant::now()) {
            match self.rx.recv_timeout(resto) {
                Ok(t) if t.tipo == Tipo::Datos && t.panel == panel => acc.extend(t.carga),
                Ok(_) => {}
                Err(_) => break,
            }
            if String::from_utf8_lossy(&acc).contains(fin_texto) {
                break;
            }
        }
        String::from_utf8_lossy(&acc).into_owned()
    }
    /// Abre un panel `cat` (eco) y devuelve su id.
    fn abrir_cat(&mut self) -> u32 {
        let p = PedidoAbrir { tam: Tamano { cols: 80, filas: 24 }, cwd: None, argv: Some(vec!["cat".into()]), titulo: Some("t".into()), proyecto: None, solicitud: None, retomar: None };
        self.enviar(Tipo::Abrir, 0, &serde_json::to_vec(&p).unwrap());
        self.hasta(Duration::from_secs(5), |t| t.tipo == Tipo::Abrir).expect("sin respuesta a Abrir").panel
    }
}

fn post(puerto: u16, ruta: &str, cuerpo: &[u8]) -> u16 {
    let mut s = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], puerto)), Duration::from_secs(2)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let cab = format!(
        "POST {ruta} HTTP/1.1\r\nHost: 127.0.0.1:{puerto}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        cuerpo.len()
    );
    s.write_all(cab.as_bytes()).unwrap();
    s.write_all(cuerpo).unwrap();
    let mut r = String::new();
    let _ = s.read_to_string(&mut r);
    r.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0)
}

const PLAZO: Duration = Duration::from_secs(5);

#[test]
fn socket_permisos_0600() {
    let d = demonio();
    let modo = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(modo(&d.socket()), 0o600);
    assert_eq!(modo(d.socket().parent().unwrap()), 0o700);
}

#[test]
fn puente_eco() {
    let d = demonio();
    let mut hijo = d.cmd().arg("puente").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let w: ChildStdin = hijo.stdin.take().unwrap();
    let r = hijo.stdout.take().unwrap();
    let mut v = Ventana::desde(r, w);
    let id = v.abrir_cat();
    v.enviar(Tipo::Datos, id, b"hola-puente\n");
    assert!(v.datos(id, "hola-puente", PLAZO).contains("hola-puente"));
    // EOF en stdin: el puente termina con 0.
    drop(v);
    let t = Instant::now();
    let estado = loop {
        if let Some(e) = hijo.try_wait().unwrap() {
            break e;
        }
        assert!(t.elapsed() < PLAZO, "el puente no terminó");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(estado.code(), Some(0));
}

#[test]
fn reengancha_y_redibuja() {
    let d = demonio();
    let mut v = Ventana::conectar(&d);
    let id = v.abrir_cat();
    v.enviar(Tipo::Datos, id, b"eco-1\n");
    assert!(v.datos(id, "eco-1", PLAZO).contains("eco-1"));
    drop(v);
    std::thread::sleep(Duration::from_millis(200));

    let mut v = Ventana::conectar(&d);
    let lista = v.hasta(PLAZO, |t| t.tipo == Tipo::Lista).expect("sin Lista");
    let paneles: Vec<PanelVivo> = serde_json::from_slice(&lista.carga).unwrap();
    assert!(paneles.iter().any(|p| p.panel == id && p.vivo));
    assert!(v.datos(id, "eco-1", PLAZO).contains("eco-1"), "no se redibujó");
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Estado).is_some(), "sin Estado tras reconectar");
    // El panel sigue vivo y con crédito tras el reenganche.
    v.enviar(Tipo::Datos, id, b"eco-2\n");
    assert!(v.datos(id, "eco-2", PLAZO).contains("eco-2"));
}

#[test]
fn segunda_ventana_rechazada() {
    let d = demonio();
    let v1 = Ventana::conectar(&d);
    assert!(v1.hasta(PLAZO, |t| t.tipo == Tipo::Lista).is_some());
    let v2 = Ventana::conectar(&d);
    let aviso = v2.hasta(PLAZO, |t| t.tipo == Tipo::Datos).expect("la segunda no recibió mensaje");
    assert!(String::from_utf8_lossy(&aviso.carga).contains("ventana"));
    assert!(v2.hasta(Duration::from_secs(2), |_| true).is_none(), "la segunda debe quedar cerrada sin más tramas");
    let traer = v1.hasta(PLAZO, |t| t.tipo == Tipo::Control).expect("la primera no recibió Traer");
    assert_eq!(serde_json::from_slice::<Control>(&traer.carga).unwrap(), Control::Traer);
}

#[test]
fn estado_empujado() {
    let d = demonio();
    let v = Ventana::conectar(&d);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Estado).is_some());
    let cuerpo = br#"{"session_id":"s-empuje","cwd":"/tmp/x","model":{"display_name":"M"}}"#;
    assert_eq!(post(d.puerto, "/statusline", cuerpo), 200);
    let e = v
        .hasta(Duration::from_millis(1500), |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("s-empuje"))
        .expect("no llegó Estado con la sesión en 1,5 s");
    let _: dak_proto::Estado = serde_json::from_slice(&e.carga).unwrap();
}

#[test]
fn control_enfocar_llega() {
    let d = demonio();
    let v = Ventana::conectar(&d);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Lista).is_some());
    let c = serde_json::to_vec(&Control::Enfocar { slug: "granito".into() }).unwrap();
    assert_eq!(post(d.puerto, "/control", &c), 200);
    let t = v.hasta(PLAZO, |t| t.tipo == Tipo::Control).expect("no llegó Control");
    assert_eq!(serde_json::from_slice::<Control>(&t.carga).unwrap(), Control::Enfocar { slug: "granito".into() });
}

#[test]
fn control_sin_ventana_o_invalido() {
    let d = demonio();
    let c = serde_json::to_vec(&Control::Enfocar { slug: "granito".into() }).unwrap();
    assert_eq!(post(d.puerto, "/control", &c), 409);
    let _v = Ventana::conectar(&d);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(post(d.puerto, "/control", b"no es json"), 400);
}

fn esperar_salida(hijo: &mut Child, plazo: Duration) -> Option<i32> {
    let t = Instant::now();
    while t.elapsed() < plazo {
        if let Some(e) = hijo.try_wait().unwrap() {
            return e.code();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

#[test]
fn puente_sin_dakd_explica() {
    let dir = std::env::temp_dir().join(format!("dakd-sin-{}-{}", std::process::id(), puerto_libre()));
    std::fs::create_dir_all(dir.join("run")).unwrap();
    let t = Instant::now();
    let mut hijo = Command::new(env!("CARGO_BIN_EXE_dakd"))
        .arg("puente")
        .env("HOME", &dir)
        .env("XDG_RUNTIME_DIR", dir.join("run"))
        .env("DAK_ESTADO_DIR", dir.join("estado"))
        .env("DAK_DAKD", "/bin/false")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut err = String::new();
    hijo.stderr.take().unwrap().read_to_string(&mut err).unwrap();
    let codigo = esperar_salida(&mut hijo, Duration::from_secs(6));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(codigo, Some(3), "stderr: {err}");
    assert!(t.elapsed() < Duration::from_secs(6));
    assert!(err.contains("dakd no arrancó") && err.contains("dakd.log"), "stderr: {err}");
}

fn puente(d: &Demonio) -> (Child, ChildStdin) {
    let mut hijo = d.cmd().arg("puente").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let w = hijo.stdin.take().unwrap();
    (hijo, w)
}

#[test]
fn codigos_de_salida_del_puente() {
    // 0: EOF limpio de la ventana.
    let d = demonio();
    let (mut h, w) = puente(&d);
    let mut r = h.stdout.take().unwrap();
    assert!(leer(&mut r).unwrap().is_some()); // Lista: ya conectó
    drop(w);
    assert_eq!(esperar_salida(&mut h, PLAZO), Some(0));
    drop(d);

    // 4: rechazada porque ya hay otra ventana.
    let d = demonio();
    let _v1 = Ventana::conectar(&d);
    std::thread::sleep(Duration::from_millis(200));
    let (mut h, _w) = puente(&d);
    assert_eq!(esperar_salida(&mut h, PLAZO), Some(4));
    drop(d);

    // 5: el demonio cierra el socket con la ventana aún abierta.
    let mut d = demonio();
    let (mut h, _w) = puente(&d);
    let mut r = h.stdout.take().unwrap();
    assert!(leer(&mut r).unwrap().is_some());
    let _ = d.hijo.kill();
    let _ = d.hijo.wait();
    assert_eq!(esperar_salida(&mut h, PLAZO), Some(5));
}

#[test]
fn sin_ventana_no_pausa() {
    let d = demonio();
    let mut v = Ventana::conectar(&d);
    let p = PedidoAbrir {
        tam: Tamano { cols: 80, filas: 24 },
        cwd: None,
        argv: Some(vec!["sh".into(), "-c".into(), "sleep 1; head -c 5M /dev/zero | tr '\\0' a".into()]),
        titulo: None,
        proyecto: None,
        solicitud: None,
        retomar: None,
    };
    v.enviar(Tipo::Abrir, 0, &serde_json::to_vec(&p).unwrap());
    let id = v.hasta(PLAZO, |t| t.tipo == Tipo::Abrir).unwrap().panel;
    drop(v);
    let inicio = Instant::now();
    // Reconecta hasta que el panel haya terminado: debe ocurrir sin ventana, en menos de ~3 s tras el sleep.
    loop {
        std::thread::sleep(Duration::from_millis(400));
        assert!(inicio.elapsed() < Duration::from_secs(4), "el panel se quedó pausado sin ventana");
        let v = Ventana::conectar(&d);
        let lista = v.hasta(PLAZO, |t| t.tipo == Tipo::Lista).expect("sin Lista");
        let paneles: Vec<PanelVivo> = serde_json::from_slice(&lista.carga).unwrap();
        if paneles.iter().any(|q| q.panel == id && !q.vivo) {
            let mut total = 0;
            while let Some(t) = v.hasta(Duration::from_millis(500), |t| t.tipo == Tipo::Datos && t.panel == id) {
                total += t.carga.len();
            }
            assert!(total > 0 && total <= 256 * 1024, "llegaron {total} bytes");
            return;
        }
        drop(v);
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn abrir_proyecto_la_resuelve_el_demonio() {
    let d = demonio_con(|dir| {
        std::fs::create_dir_all(dir.join("ws")).unwrap();
        let json = format!(r#"{{"version":1,"proyectos":[{{"slug":"granito","nombre":"Granito","workspace":"{}/ws"}}]}}"#, dir.display());
        std::fs::write(dir.join("espacios.json"), json).unwrap();
        format!(
            "[espacios]\nlistar = [\"cat\", \"{0}/espacios.json\"]\nabrir = [\"sh\", \"-c\", \"echo abriria $0; pwd\", \"{{slug}}\"]\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n",
            dir.display()
        )
    });
    let mut v = Ventana::conectar(&d);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("\"granito\"")).is_some());
    let p = PedidoAbrir { tam: Tamano { cols: 80, filas: 24 }, cwd: Some("~".into()), argv: None, titulo: Some("Granito".into()), proyecto: Some("granito".into()), solicitud: None, retomar: None };
    v.enviar(Tipo::Abrir, 0, &serde_json::to_vec(&p).unwrap());
    let id = v.hasta(PLAZO, |t| t.tipo == Tipo::Abrir).expect("sin eco de Abrir").panel;
    // El final explícito es lo último que imprime el comando: el `pwd` del workspace.
    let salida = v.datos(id, &format!("{}/ws", d.dir.display()), PLAZO);
    assert!(salida.contains("abriria granito"), "{salida}");
    assert!(salida.contains(&format!("{}/ws", d.dir.display())), "el comando no corrió en el workspace: {salida}");
}

#[test]
fn abrir_proyecto_desconocida_avisa() {
    let d = demonio();
    let mut v = Ventana::conectar(&d);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Lista).is_some());
    let p = PedidoAbrir { tam: Tamano { cols: 80, filas: 24 }, cwd: None, argv: None, titulo: None, proyecto: Some("nada".into()), solicitud: None, retomar: None };
    v.enviar(Tipo::Abrir, 0, &serde_json::to_vec(&p).unwrap());
    let t = v.hasta(PLAZO, |t| t.tipo == Tipo::Datos && t.panel == 0).expect("sin aviso");
    assert!(String::from_utf8_lossy(&t.carga).contains("nada"));
}

#[test]
fn control_traer_llega() {
    let d = demonio();
    let v = Ventana::conectar(&d);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Lista).is_some());
    let c = serde_json::to_vec(&Control::Traer).unwrap();
    assert_eq!(post(d.puerto, "/control", &c), 200);
    let t = v.hasta(PLAZO, |t| t.tipo == Tipo::Control).expect("no llegó Control");
    assert_eq!(serde_json::from_slice::<Control>(&t.carga).unwrap(), Control::Traer);
    // Reenganchar es solo de la ventana hacia el demonio: por HTTP no se acepta.
    let c = serde_json::to_vec(&Control::Reenganchar).unwrap();
    assert_eq!(post(d.puerto, "/control", &c), 400);
}

fn salud(puerto: u16) -> String {
    let mut s = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], puerto)), Duration::from_secs(2)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(format!("GET /salud HTTP/1.0\r\nHost: 127.0.0.1:{puerto}\r\n\r\n").as_bytes()).unwrap();
    let mut r = String::new();
    let _ = s.read_to_string(&mut r);
    r
}

#[test]
fn salud_informa_si_hay_ventana() {
    let d = demonio();
    assert!(salud(d.puerto).contains(r#""ventana":false"#));
    let v = Ventana::conectar(&d);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Lista).is_some());
    std::thread::sleep(Duration::from_millis(200));
    assert!(salud(d.puerto).contains(r#""ventana":true"#));
}

#[test]
fn abrir_proyecto_desconocida_responde_con_solicitud() {
    let d = demonio();
    let mut v = Ventana::conectar(&d);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Lista).is_some());
    let mut p = PedidoAbrir { tam: Tamano { cols: 80, filas: 24 }, cwd: None, argv: None, titulo: None, proyecto: Some("nada".into()), solicitud: Some(7), retomar: None };
    v.enviar(Tipo::Abrir, 0, &serde_json::to_vec(&p).unwrap());
    let t = v.hasta(PLAZO, |t| t.tipo == Tipo::Abrir).expect("sin respuesta");
    assert_eq!(t.panel, 0, "un fallo responde con panel 0");
    let e: EcoAbrir = serde_json::from_slice(&t.carga).unwrap();
    assert_eq!(e.solicitud, Some(7));
    assert!(e.error.unwrap_or_default().contains("nada"));
    // Un Abrir correcto devuelve su solicitud en el eco, con el panel asignado.
    p.proyecto = None;
    p.argv = Some(vec!["cat".into()]);
    p.solicitud = Some(8);
    v.enviar(Tipo::Abrir, 0, &serde_json::to_vec(&p).unwrap());
    let t = v.hasta(PLAZO, |t| t.tipo == Tipo::Abrir).expect("sin eco");
    assert!(t.panel > 0);
    let e: EcoAbrir = serde_json::from_slice(&t.carga).unwrap();
    assert_eq!((e.solicitud, e.error), (Some(8), None));
}

/// Procesos `yes > /dev/null` de carga; se matan por PID al soltar.
struct Carga(Vec<Child>);
impl Carga {
    fn con(n: usize) -> Carga {
        Carga((0..n).map(|_| Command::new("yes").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()).collect())
    }
}
impl Drop for Carga {
    fn drop(&mut self) {
        for h in &mut self.0 {
            let _ = h.kill();
            let _ = h.wait();
        }
    }
}

#[test]
fn eco_antes_que_datos() {
    let _carga = Carga::con(8);
    let d = demonio();
    let mut v = Ventana::conectar(&d);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Lista).is_some());
    let mut conocidos = std::collections::HashSet::new();
    for n in 0..300u32 {
        let p = PedidoAbrir {
            tam: Tamano { cols: 80, filas: 24 },
            cwd: None,
            argv: Some(vec!["printf".into(), "hola".into()]),
            titulo: None,
            proyecto: None,
            solicitud: Some(n),
            retomar: None,
        };
        v.enviar(Tipo::Abrir, 0, &serde_json::to_vec(&p).unwrap());
        // Hasta el eco de esta solicitud, ninguna trama de un panel desconocido puede aparecer antes.
        let id = loop {
            let t = v.rx.recv_timeout(PLAZO).expect("sin eco de Abrir");
            match t.tipo {
                Tipo::Abrir => {
                    let e: EcoAbrir = serde_json::from_slice(&t.carga).unwrap();
                    assert_eq!(e.solicitud, Some(n));
                    break t.panel;
                }
                Tipo::Datos | Tipo::Salida if t.panel != 0 => {
                    assert!(conocidos.contains(&t.panel), "apertura {n}: {:?} del panel {} llegó antes que su eco", t.tipo, t.panel);
                }
                _ => {}
            }
        };
        conocidos.insert(id);
        // Devuelve el crédito y cierra para no acumular paneles.
        v.enviar(Tipo::Cerrar, id, &[]);
    }
}

#[test]
fn reengancha_un_muerto_con_su_buffer_y_su_salida() {
    let d = demonio();
    let mut v = Ventana::conectar(&d);
    let p = PedidoAbrir { tam: Tamano { cols: 80, filas: 24 }, cwd: None, argv: Some(vec!["sh".into(), "-c".into(), "echo adios-final; exit 3".into()]), titulo: Some("m".into()), proyecto: None, solicitud: None, retomar: None };
    v.enviar(Tipo::Abrir, 0, &serde_json::to_vec(&p).unwrap());
    let id = v.hasta(PLAZO, |t| t.tipo == Tipo::Abrir).expect("sin eco").panel;
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Salida && t.panel == id).is_some());
    drop(v);

    let (v, lista) = Ventana::reconectar(&d);
    let paneles: Vec<PanelVivo> = serde_json::from_slice(&lista.carga).unwrap();
    assert!(paneles.iter().any(|p| p.panel == id && !p.vivo), "el muerto debe seguir en Lista: {paneles:?}");
    // Tras el búfer llega la `Salida` con el código, para que la ventana muestre cómo terminó.
    let datos = std::cell::RefCell::new(String::new());
    let salida = v
        .hasta(PLAZO, |t| {
            if t.tipo == Tipo::Datos && t.panel == id {
                datos.borrow_mut().push_str(&String::from_utf8_lossy(&t.carga));
            }
            t.tipo == Tipo::Salida && t.panel == id
        })
        .expect("sin Salida del muerto al reenganchar");
    let datos = datos.into_inner();
    assert!(datos.contains("adios-final"), "{datos:?}");
    assert_eq!(i32::from_le_bytes(salida.carga.try_into().unwrap()), 3);
}

/// `POST /control` con cabeceras a medida (sin el `Host` por defecto). Devuelve el código HTTP.
fn post_con(puerto: u16, cabeceras: &[&str], cuerpo: &[u8]) -> u16 {
    let mut s = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], puerto)), Duration::from_secs(2)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut cab = String::from("POST /control HTTP/1.1\r\nConnection: close\r\n");
    for h in cabeceras {
        cab.push_str(h);
        cab.push_str("\r\n");
    }
    cab.push_str(&format!("Content-Length: {}\r\n\r\n", cuerpo.len()));
    s.write_all(cab.as_bytes()).unwrap();
    s.write_all(cuerpo).unwrap();
    let mut r = String::new();
    let _ = s.read_to_string(&mut r);
    r.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0)
}

#[test]
fn control_con_origin_o_host_ajeno_403() {
    let d = demonio();
    let v = Ventana::conectar(&d);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Lista).is_some());
    let c = serde_json::to_vec(&Control::Traer).unwrap();
    let host = format!("Host: 127.0.0.1:{}", d.puerto);
    // Origin ajeno (aunque el Host sea el bueno).
    assert_eq!(post_con(d.puerto, &[&host, "Origin: https://evil.example"], &c), 403);
    assert_eq!(post_con(d.puerto, &[&host, "Origin: null"], &c), 403);
    // Host ajeno (DNS rebinding).
    assert_eq!(post_con(d.puerto, &["Host: evil.example"], &c), 403);
    assert_eq!(post_con(d.puerto, &["Host: 127.0.0.1.evil.com"], &c), 403);
    // Ninguno de los rechazados llegó a la ventana.
    assert!(v.hasta(Duration::from_millis(400), |t| t.tipo == Tipo::Control).is_none(), "un POST rechazado llegó a la ventana");
    // Con Host correcto y sin Origin sí pasa.
    assert_eq!(post_con(d.puerto, &[&host], &c), 200);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Control).is_some());
}

fn pedir_leer(v: &mut Ventana, solicitud: u32, ruta: &str) -> (RespuestaLeer, Vec<u8>) {
    let p = PedidoLeer { solicitud, ruta: ruta.to_string(), cwd: None, desde: None, lineas: None };
    v.enviar(Tipo::Leer, 0, &serde_json::to_vec(&p).unwrap());
    let t = v
        .hasta(PLAZO, |t| t.tipo == Tipo::Leer && desempaquetar_leer(&t.carga).is_some_and(|(j, _)| serde_json::from_slice::<RespuestaLeer>(j).is_ok_and(|r| r.solicitud == solicitud)))
        .expect("sin respuesta a Leer");
    let (json, bytes) = desempaquetar_leer(&t.carga).unwrap();
    (serde_json::from_slice(json).unwrap(), bytes.to_vec())
}

#[test]
fn leer_imagen_mayor_que_una_trama_normal() {
    let d = demonio();
    // 3 MB: más que MAX_CARGA, y con bytes que no son texto.
    let datos: Vec<u8> = (0..3 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(d.dir.join("foto.png"), &datos).unwrap();
    let mut v = Ventana::conectar(&d);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Lista).is_some());
    let (r, bytes) = pedir_leer(&mut v, 11, "~/foto.png");
    assert!(r.ok, "{r:?}");
    assert_eq!(r.tipo.as_deref(), Some("imagen"));
    assert_eq!(bytes, datos);
}

#[test]
fn leer_por_el_puente() {
    let d = demonio();
    let datos = vec![9u8; 2 * 1024 * 1024];
    std::fs::write(d.dir.join("p.png"), &datos).unwrap();
    let mut hijo = d.cmd().arg("puente").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let w: ChildStdin = hijo.stdin.take().unwrap();
    let r = hijo.stdout.take().unwrap();
    let mut v = Ventana::desde(r, w);
    let (r, bytes) = pedir_leer(&mut v, 1, "~/p.png");
    assert!(r.ok, "{r:?}");
    assert_eq!(bytes.len(), datos.len());
    drop(v);
    let _ = hijo.kill();
    let _ = hijo.wait();
}

#[test]
fn leer_sensible_no_se_lee_y_queda_en_el_registro() {
    let d = demonio();
    std::fs::create_dir_all(d.dir.join(".ssh")).unwrap();
    std::fs::write(d.dir.join(".ssh/id_falsa"), b"CLAVE-FALSA-DE-PRUEBA").unwrap();
    std::fs::write(d.dir.join(".env"), b"TOKEN=falso").unwrap();
    let mut v = Ventana::conectar(&d);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Lista).is_some());
    for (n, ruta) in [(1, "~/.ssh/id_falsa"), (2, "~/.env"), (3, "/etc/passwd")] {
        let (r, bytes) = pedir_leer(&mut v, n, ruta);
        assert!(!r.ok, "{ruta}: {r:?}");
        assert!(bytes.is_empty() && r.texto.is_none());
    }
    // El rechazo queda en el log del demonio (sin el contenido).
    let log = d.dir.join("estado/dakd.log");
    let fin = Instant::now() + PLAZO;
    let texto = loop {
        let t = std::fs::read_to_string(&log).unwrap_or_default();
        if t.matches("lectura rechazada").count() >= 3 || Instant::now() > fin {
            break t;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(texto.contains("lectura rechazada") && texto.contains(".ssh/id_falsa"), "{texto}");
    assert!(!texto.contains("CLAVE-FALSA"));
}

#[test]
fn leer_no_bloquea_los_paneles() {
    let d = demonio();
    std::fs::write(d.dir.join("a.png"), vec![1u8; 8 * 1024 * 1024]).unwrap();
    let mut v = Ventana::conectar(&d);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Lista).is_some());
    let id = v.abrir_cat();
    // Cuatro lecturas de 8 MB seguidas y, sin esperarlas, tráfico del panel: el eco llega.
    for n in 1..=4 {
        let p = PedidoLeer { solicitud: n, ruta: "~/a.png".into(), cwd: None, desde: None, lineas: None };
        v.enviar(Tipo::Leer, 0, &serde_json::to_vec(&p).unwrap());
    }
    v.enviar(Tipo::Datos, id, b"sigo-vivo\n");
    // El eco del panel llega y las cuatro lecturas se contestan (con la imagen o con «ocupado»,
    // nunca callando), en cualquier orden.
    let mut vistas = std::collections::HashSet::new();
    let mut eco = Vec::new();
    let fin = Instant::now() + Duration::from_secs(10);
    while (vistas.len() < 4 || !String::from_utf8_lossy(&eco).contains("sigo-vivo")) && Instant::now() < fin {
        let Ok(t) = v.rx.recv_timeout(Duration::from_millis(500)) else { continue };
        match t.tipo {
            Tipo::Leer => {
                let (j, _) = desempaquetar_leer(&t.carga).unwrap();
                vistas.insert(serde_json::from_slice::<RespuestaLeer>(j).unwrap().solicitud);
            }
            Tipo::Datos if t.panel == id => eco.extend(t.carga),
            _ => {}
        }
    }
    assert!(String::from_utf8_lossy(&eco).contains("sigo-vivo"), "el panel dejó de responder");
    assert_eq!(vistas.len(), 4, "faltan respuestas: {vistas:?}");
}

#[test]
fn ventana_que_no_lee_retiene_como_mucho_dos_respuestas_de_8_mb() {
    let d = demonio();
    std::fs::write(d.dir.join("a.png"), vec![1u8; 8 * 1024 * 1024]).unwrap();
    // Una ventana que pide muchas imágenes y no lee nada.
    let mut s = UnixStream::connect(d.socket()).unwrap();
    for n in 1..=10u32 {
        let p = PedidoLeer { solicitud: n, ruta: "~/a.png".into(), cwd: None, desde: None, lineas: None };
        escribir(&mut s, &Trama { tipo: Tipo::Leer, panel: 0, carga: serde_json::to_vec(&p).unwrap() }).unwrap();
        // Espaciados: cada lectura acaba antes de que llegue la siguiente, así que solo el cupo
        // ligado a la escritura (y no a la mera lectura del disco) limita lo retenido.
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(500));
    // Pico de memoria residente del demonio: 2 respuestas de 8 MB como mucho (más la base y las
    // copias del sistema), no las 10.
    let estado = std::fs::read_to_string(format!("/proc/{}/status", d.hijo.id())).unwrap();
    let pico_kb: u64 = estado.lines().find(|l| l.starts_with("VmHWM:")).and_then(|l| l.split_whitespace().nth(1)).and_then(|n| n.parse().ok()).unwrap();
    assert!(pico_kb < 32 * 1024, "dakd llegó a {pico_kb} KB reteniendo respuestas que nadie lee");
}

fn config_con_editor(editor: String) -> impl Fn(&std::path::Path) -> String {
    move |_| format!("{editor}\n[espacios]\nlistar = [\"true\"]\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n")
}

fn pedir_editor(v: &mut Ventana, ruta: &str, linea: Option<u32>) {
    let p = dak_trama::PedidoEditor { ruta: ruta.to_string(), cwd: None, linea };
    v.enviar(Tipo::Editor, 0, &serde_json::to_vec(&p).unwrap());
}

fn aviso(v: &Ventana) -> Option<String> {
    v.hasta(Duration::from_secs(3), |t| t.tipo == Tipo::Datos && t.panel == 0).map(|t| String::from_utf8_lossy(&t.carga).into_owned())
}

#[test]
fn editor_se_ejecuta_en_dakd_y_respeta_las_reglas() {
    // `editor` toca un proyecto con la línea en el nombre: inocuo y comprobable.
    let hito = std::env::temp_dir().join(format!("dak-editor-sock-{}", std::process::id()));
    let d = demonio_con(config_con_editor(format!("editor = [\"touch\", \"{}-{{linea}}\"]", hito.display())));
    std::fs::write(d.dir.join("a.rs"), "fn main() {}\n").unwrap();
    std::fs::create_dir_all(d.dir.join(".ssh")).unwrap();
    std::fs::write(d.dir.join(".ssh/id"), "x").unwrap();
    let mut v = Ventana::conectar(&d);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Lista).is_some());

    // Una ruta sensible no llega al editor y la ventana recibe el aviso.
    pedir_editor(&mut v, "~/.ssh/id", Some(5));
    let m = aviso(&v).expect("aviso de ruta rechazada");
    assert!(m.contains("no permitida"), "{m}");
    std::thread::sleep(Duration::from_millis(300));
    assert!(!std::path::Path::new(&format!("{}-5", hito.display())).exists());

    // Una ruta permitida lo ejecuta, con la línea sustituida.
    pedir_editor(&mut v, "~/a.rs", Some(7));
    let destino = PathBuf::from(format!("{}-7", hito.display()));
    let fin = Instant::now() + PLAZO;
    while !destino.exists() && Instant::now() < fin {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(destino.exists(), "el editor no se ejecutó");
    let _ = std::fs::remove_file(&destino);
}

#[test]
fn editor_que_falla_avisa_a_la_ventana() {
    let d = demonio_con(config_con_editor("editor = [\"sh\", \"-c\", \"echo sin servidor >&2; exit 2\"]".to_string()));
    std::fs::write(d.dir.join("a.rs"), "x\n").unwrap();
    let mut v = Ventana::conectar(&d);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Lista).is_some());
    pedir_editor(&mut v, "~/a.rs", None);
    let m = aviso(&v).expect("aviso del editor");
    assert!(m.contains("editor") && m.contains("sin servidor"), "{m}");
}

#[test]
fn editor_desactivado_avisa() {
    let d = demonio_con(config_con_editor("editor = []".to_string()));
    std::fs::write(d.dir.join("a.rs"), "x\n").unwrap();
    let mut v = Ventana::conectar(&d);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Lista).is_some());
    pedir_editor(&mut v, "~/a.rs", None);
    assert!(aviso(&v).expect("aviso").contains("desactivado"));
}

// ---- Conversaciones recientes y Retomar ----

const CONV_ID: &str = "0b9f3c0e-1111-4222-8333-444455556666";

/// Demonio con el proyecto `granito` (workspace `<dir>/ws`), una conversación suya en una raíz propia y un
/// lanzador falso (`equipo_cuerpo` es lo que ejecuta con `--dry-run`).
fn demonio_con_conversaciones(equipo_cuerpo: &'static str) -> Demonio {
    demonio_con(move |dir| {
        std::fs::create_dir_all(dir.join("ws")).unwrap();
        let json = format!(r#"{{"version":1,"proyectos":[{{"slug":"granito","nombre":"Granito","workspace":"{}/ws"}}]}}"#, dir.display());
        std::fs::write(dir.join("espacios.json"), json).unwrap();
        let carpeta = dir.join("proyectos").join(dakd::conversaciones::codificar(&format!("{}/ws", dir.display())));
        std::fs::create_dir_all(&carpeta).unwrap();
        std::fs::write(carpeta.join(format!("{CONV_ID}.jsonl")), "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"Hola prueba\"}}\n").unwrap();
        let eq = dir.join("lanzador");
        std::fs::write(&eq, format!("#!/bin/sh\n{equipo_cuerpo}\n")).unwrap();
        std::fs::set_permissions(&eq, std::fs::Permissions::from_mode(0o755)).unwrap();
        format!(
            "[espacios]\nlistar = [\"cat\", \"{0}/espacios.json\"]\nabrir = [\"{0}/lanzador\", \"abrir\", \"{{slug}}\"]\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n[conversaciones]\nraiz = \"{0}/proyectos\"\n",
            dir.display()
        )
    })
}

fn pedir_conversaciones(v: &mut Ventana, slug: &str) -> RespuestaConversaciones {
    let p = PedidoConversaciones { solicitud: 9, slug: slug.into() };
    v.enviar(Tipo::Conversaciones, 0, &serde_json::to_vec(&p).unwrap());
    let t = v.hasta(PLAZO, |t| t.tipo == Tipo::Conversaciones).expect("sin respuesta de conversaciones");
    serde_json::from_slice(&t.carga).unwrap()
}

#[test]
fn listar_conversaciones_responde_con_titulo_y_retomar() {
    let d = demonio_con_conversaciones("echo 'cd /x && claude --name Granito'");
    let mut v = Ventana::conectar(&d);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("\"granito\"")).is_some());
    let r = pedir_conversaciones(&mut v, "granito");
    assert_eq!((r.solicitud, r.slug.as_str(), r.retomar), (9, "granito", true), "{r:?}");
    assert_eq!(r.conversaciones.len(), 1);
    assert_eq!((r.conversaciones[0].id.as_str(), r.conversaciones[0].titulo.as_str()), (CONV_ID, "Hola prueba"));
    // Un proyecto que no existe: lista vacía y sin retomar, no un error del demonio.
    let r = pedir_conversaciones(&mut v, "nada");
    assert!(r.conversaciones.is_empty() && !r.retomar, "{r:?}");
}

#[test]
fn si_el_dry_run_cambia_retomar_se_desactiva_y_la_fuente_se_senala() {
    let d = demonio_con_conversaciones("echo 'una'; echo 'dos'");
    let mut v = Ventana::conectar(&d);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("\"granito\"")).is_some());
    let r = pedir_conversaciones(&mut v, "granito");
    assert!(!r.retomar, "{r:?}");
    assert_eq!(r.conversaciones.len(), 1, "la lista sigue, solo falta retomar");
    let t = v.hasta(PLAZO, |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("\"retomar\",\"estado\":\"formato_cambio\"")).expect("la fuente no se marcó");
    assert!(!t.carga.is_empty());
    // Pedir retomar de verdad avisa y no abre nada.
    let p = PedidoAbrir { tam: Tamano { cols: 80, filas: 24 }, cwd: None, argv: None, titulo: None, proyecto: Some("granito".into()), solicitud: None, retomar: Some(CONV_ID.into()) };
    v.enviar(Tipo::Abrir, 0, &serde_json::to_vec(&p).unwrap());
    let t = v.hasta(PLAZO, |t| t.tipo == Tipo::Datos && t.panel == 0).expect("sin aviso");
    assert!(String::from_utf8_lossy(&t.carga).contains("retomar"));
}

#[test]
fn el_estado_publica_el_agente_de_cada_panel() {
    use std::os::unix::fs::PermissionsExt;
    let d = demonio();
    let falso = d.dir.join("claude");
    std::fs::write(&falso, "#!/bin/sh\nsleep 30\n").unwrap();
    std::fs::set_permissions(&falso, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut v = Ventana::conectar(&d);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Lista).is_some());
    let p = PedidoAbrir { tam: Tamano { cols: 80, filas: 24 }, cwd: None, argv: Some(vec![falso.display().to_string()]), titulo: Some("t".into()), proyecto: None, solicitud: None, retomar: None };
    v.enviar(Tipo::Abrir, 0, &serde_json::to_vec(&p).unwrap());
    let id = v.hasta(PLAZO, |t| t.tipo == Tipo::Abrir).unwrap().panel;
    let t = v
        .hasta(Duration::from_secs(15), |t| {
            t.tipo == Tipo::Estado
                && serde_json::from_slice::<dak_proto::Estado>(&t.carga).is_ok_and(|e| e.paneles.iter().any(|x| x.panel == id && x.agente == dak_proto::TipoAgente::Claude))
        })
        .expect("el Estado no trae el agente del panel");
    assert!(!t.carga.is_empty());
}

fn abrir_retomando(v: &mut Ventana, id: &str, solicitud: Option<u32>) {
    let p = PedidoAbrir { tam: Tamano { cols: 80, filas: 24 }, cwd: None, argv: None, titulo: None, proyecto: Some("granito".into()), solicitud, retomar: Some(id.into()) };
    v.enviar(Tipo::Abrir, 0, &serde_json::to_vec(&p).unwrap());
}

#[test]
fn retomar_un_id_que_no_esta_en_la_lista_de_la_proyecto_se_rechaza() {
    let d = demonio_con_conversaciones("echo 'cd /x && claude --name Granito'");
    let mut v = Ventana::conectar(&d);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("\"granito\"")).is_some());
    // Un uuid bien formado pero que no es de este proyecto (o no existe).
    abrir_retomando(&mut v, "11111111-2222-4333-8444-555555555555", None);
    let t = v.hasta(PLAZO, |t| t.tipo == Tipo::Datos && t.panel == 0).expect("sin aviso");
    assert!(String::from_utf8_lossy(&t.carga).contains("retomar"), "{}", String::from_utf8_lossy(&t.carga));
    // El de la lista sí abre.
    abrir_retomando(&mut v, CONV_ID, Some(3));
    let t = v.hasta(PLAZO, |t| t.tipo == Tipo::Abrir).expect("sin eco");
    assert!(t.panel > 0, "el panel debe abrirse");
}

#[test]
fn un_dry_run_lento_no_bloquea_el_teclado_de_otro_panel() {
    let d = demonio_con_conversaciones("sleep 3; echo 'cd /x && claude --name Granito'");
    let mut v = Ventana::conectar(&d);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("\"granito\"")).is_some());
    let cat = v.abrir_cat();
    // Retomar con un dry-run de 3 s y, a continuación, una tecla al otro panel.
    abrir_retomando(&mut v, CONV_ID, Some(8));
    let inicio = Instant::now();
    v.enviar(Tipo::Datos, cat, b"hola\n");
    let eco = v.datos(cat, "hola", Duration::from_millis(1500));
    assert!(eco.contains("hola"), "el eco no llegó a tiempo: {eco:?}");
    assert!(inicio.elapsed() < Duration::from_millis(1500), "{:?}", inicio.elapsed());
    // La lista de conversaciones tampoco bloquea el teclado.
    let p = PedidoConversaciones { solicitud: 2, slug: "granito".into() };
    v.enviar(Tipo::Conversaciones, 0, &serde_json::to_vec(&p).unwrap());
    let inicio = Instant::now();
    v.enviar(Tipo::Datos, cat, b"otra\n");
    assert!(v.datos(cat, "otra", Duration::from_millis(1500)).contains("otra"));
    assert!(inicio.elapsed() < Duration::from_millis(1500));
}

#[test]
fn un_fallo_pasajero_del_dry_run_es_error_y_se_limpia_al_siguiente_exito() {
    // El primer dry-run sale con error; los siguientes funcionan.
    let d = demonio_con_conversaciones("if [ -f \"$0.hito\" ]; then echo 'cd /x && claude --name Granito'; else touch \"$0.hito\"; exit 1; fi");
    let mut v = Ventana::conectar(&d);
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("\"granito\"")).is_some());
    let r = pedir_conversaciones(&mut v, "granito");
    assert!(!r.retomar);
    let t = v.hasta(PLAZO, |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("\"retomar\",\"estado\":\"error\"")).expect("debe ser error, no formato_cambio");
    assert!(!String::from_utf8_lossy(&t.carga).contains("\"retomar\",\"estado\":\"formato_cambio\""));
    // Un fallo no se guarda en la caché: el siguiente pedido vuelve a probar y recupera.
    let r = pedir_conversaciones(&mut v, "granito");
    assert!(r.retomar, "{r:?}");
    assert!(v.hasta(PLAZO, |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("\"retomar\",\"estado\":\"ok\"")).is_some());
}


fn hook_post(d: &Demonio, v: serde_json::Value) {
    assert_eq!(post(d.puerto, "/hook", v.to_string().as_bytes()), 200);
}

fn suscribir(v: &mut Ventana, sesion: Option<&str>) {
    let p = dak_trama::PedidoFlujo { session_id: sesion.map(String::from) };
    v.enviar(Tipo::SuscribirFlujo, 0, &serde_json::to_vec(&p).unwrap());
}

fn flujo_de(t: &Trama) -> dak_proto::FlujoSesion {
    serde_json::from_slice(&t.carga).unwrap()
}

#[test]
fn suscripcion_solo_recibe_su_sesion() {
    let d = demonio();
    for (id, pista) in [("sesion-a", "PISTA-DE-A"), ("sesion-b", "PISTA-DE-B")] {
        hook_post(&d, serde_json::json!({"session_id": id, "cwd": "/tmp/x", "hook_event_name": "UserPromptSubmit", "prompt": format!("{pista} haz algo")}));
    }
    let mut v = Ventana::conectar(&d);
    // Los Estado que llegan nunca llevan textos.
    let e = v.hasta(PLAZO, |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("sesion-b")).expect("sin Estado");
    assert!(!String::from_utf8_lossy(&e.carga).contains("PISTA-DE-"));
    // Sin suscripción no llega ningún Flujo.
    assert!(v.hasta(Duration::from_millis(1200), |t| t.tipo == Tipo::Flujo).is_none());
    // Suscrita a A: llega solo A.
    suscribir(&mut v, Some("sesion-a"));
    let t = v.hasta(PLAZO, |t| t.tipo == Tipo::Flujo).expect("sin Flujo tras suscribirse");
    let f = flujo_de(&t);
    assert_eq!(f.session_id, "sesion-a");
    let json = String::from_utf8_lossy(&t.carga).to_string();
    assert!(json.contains("PISTA-DE-A") && !json.contains("PISTA-DE-B"), "{json}");
    // Un cambio en B no genera trama; uno en A, sí (y con el texto nuevo).
    hook_post(&d, serde_json::json!({"session_id": "sesion-b", "cwd": "/tmp/x", "hook_event_name": "PreToolUse", "tool_name": "Read", "tool_input": {"file_path": "/x/otro-b.rs"}}));
    assert!(v.hasta(Duration::from_millis(1500), |t| t.tipo == Tipo::Flujo).is_none(), "llegó un Flujo por un cambio de otra sesión");
    std::thread::sleep(Duration::from_millis(2200)); // que no se funda con el pedido anterior
    hook_post(&d, serde_json::json!({"session_id": "sesion-a", "cwd": "/tmp/x", "hook_event_name": "UserPromptSubmit", "prompt": "PISTA-NUEVA-DE-A"}));
    let t = v.hasta(PLAZO, |t| t.tipo == Tipo::Flujo && String::from_utf8_lossy(&t.carga).contains("PISTA-NUEVA-DE-A")).expect("sin Flujo del cambio en A");
    assert_eq!(flujo_de(&t).session_id, "sesion-a");
    // Cambiar de sesión: llega B (y solo B); sin suscripción, nada más.
    suscribir(&mut v, Some("sesion-b"));
    let t = v.hasta(PLAZO, |t| t.tipo == Tipo::Flujo && flujo_de(t).session_id == "sesion-b").expect("sin Flujo de B");
    assert!(!String::from_utf8_lossy(&t.carga).contains("PISTA-DE-A"));
    suscribir(&mut v, None);
    std::thread::sleep(Duration::from_millis(300));
    while v.rx.try_recv().is_ok() {}
    hook_post(&d, serde_json::json!({"session_id": "sesion-b", "cwd": "/tmp/x", "hook_event_name": "UserPromptSubmit", "prompt": "PISTA-TARDE"}));
    assert!(v.hasta(Duration::from_millis(1500), |t| t.tipo == Tipo::Flujo).is_none(), "llegó un Flujo sin suscripción");
    // Una sesión que no existe: sin trama, sin cerrar la conexión.
    suscribir(&mut v, Some("no-existe"));
    assert!(v.hasta(Duration::from_millis(800), |t| t.tipo == Tipo::Flujo).is_none());
    assert_eq!(post(d.puerto, "/hook", b"{}"), 200);
}

#[test]
fn trama_gigante_no_corta_la_conexion() {
    let d = demonio();
    // 64 sesiones con subagentes de nombre largo (96 emoji): el Estado ligero pasaría de 1 MiB.
    let tipo: String = "\u{1f600}".repeat(96);
    for n in 0..64 {
        for k in 0..60 {
            let ts_id = format!("agente-{n}-{k}-{}", "\u{1f600}".repeat(60));
            hook_post(&d, serde_json::json!({"session_id": format!("gigante-{n}"), "cwd": "/tmp/x", "hook_event_name": "SubagentStart", "agent_id": ts_id, "agent_type": tipo}));
        }
    }
    let v = Ventana::conectar(&d);
    let e = v.hasta(Duration::from_secs(10), |t| t.tipo == Tipo::Estado).expect("la conexión se cortó o no llegó Estado");
    assert!(e.carga.len() <= dak_trama::MAX_CARGA);
    let _: dak_proto::Estado = serde_json::from_slice(&e.carga).expect("el Estado degradado debe ser válido");
    // La conexión sigue viva: llega un Estado posterior con una sesión nueva.
    hook_post(&d, serde_json::json!({"session_id": "despues-del-gigante", "cwd": "/tmp/x", "hook_event_name": "SessionStart"}));
    assert!(v.hasta(Duration::from_secs(10), |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("despues-del-gigante")).is_some(), "la conexión dejó de recibir Estado");
}

#[test]
fn suscripcion_acota_el_id_de_sesion() {
    use dakd::socket::sesion_suscribible;
    let n = |c: char, n: usize| std::iter::repeat(c).take(n).collect::<String>();
    // 128 caracteres caben (aunque sean de varios bytes); 129, no; vacío o ausente, tampoco.
    assert_eq!(sesion_suscribible(Some(n('a', 128))), Some(n('a', 128)));
    assert_eq!(sesion_suscribible(Some(n('\u{e9}', 128))), Some(n('\u{e9}', 128)), "se cuentan caracteres, no bytes");
    assert_eq!(sesion_suscribible(Some(n('a', 129))), None);
    assert_eq!(sesion_suscribible(Some(n('\u{1f600}', 129))), None);
    assert_eq!(sesion_suscribible(Some(String::new())), None);
    assert_eq!(sesion_suscribible(None), None);
    assert_eq!(sesion_suscribible(Some("s".into())), Some("s".into()));
}

#[test]
fn flujo_con_ritmo_minimo_entre_tramas() {
    let d = demonio();
    hook_post(&d, serde_json::json!({"session_id": "ritmo", "cwd": "/tmp/x", "hook_event_name": "UserPromptSubmit", "prompt": "uno"}));
    let mut v = Ventana::conectar(&d);
    suscribir(&mut v, Some("ritmo"));
    v.hasta(PLAZO, |t| t.tipo == Tipo::Flujo).expect("sin el Flujo inicial");
    // Un cambio cada 60 ms durante 2,4 s: sin ritmo mínimo saldría una trama por cada sondeo (250 ms).
    let mut llegadas: Vec<Instant> = Vec::new();
    let fin = Instant::now() + Duration::from_millis(2400);
    let mut i = 0;
    while Instant::now() < fin {
        i += 1;
        hook_post(&d, serde_json::json!({"session_id": "ritmo", "cwd": "/tmp/x", "hook_event_name": "PreToolUse", "tool_name": "Read", "tool_input": {"file_path": format!("/x/archivo-{i}.rs")}}));
        while let Ok(t) = v.rx.try_recv() {
            if t.tipo == Tipo::Flujo {
                llegadas.push(Instant::now());
            }
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    assert!(llegadas.len() >= 2, "debían llegar varias tramas Flujo: {}", llegadas.len());
    for par in llegadas.windows(2) {
        let sep = par[1].duration_since(par[0]);
        assert!(sep >= Duration::from_millis(400), "dos Flujo con {sep:?} de separación: menos de lo permitido (500 ms)");
    }
    // Como mucho dos por segundo (más la que pudo quedar pendiente).
    assert!(llegadas.len() <= 7, "{} tramas en 2,4 s", llegadas.len());
}

// --- Proyectos por configuración ---

fn config_con_proyecto(dir: &std::path::Path) -> String {
    std::fs::create_dir_all(dir.join("ws")).unwrap();
    // Aunque haya una orden externa que lista otro espacio, mandan los `[[proyecto]]`.
    let json = r#"{"version":1,"proyectos":[{"slug":"externo","nombre":"Externo"}]}"#;
    std::fs::write(dir.join("espacios.json"), json).unwrap();
    format!(
        "[espacios]\nlistar = [\"cat\", \"{0}/espacios.json\"]\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n[ui]\nnombre_grupo = \"Obras\"\n[[proyecto]]\nnombre = \"Aurora\"\ncarpeta = \"{0}/ws\"\nabrir = [\"sh\", \"-c\", \"echo abriendo-$0; pwd\", \"aurora\"]\n",
        dir.display()
    )
}

#[test]
fn los_proyectos_de_la_configuracion_mandan_y_se_abren_sin_shell() {
    let d = demonio_con(config_con_proyecto);
    let mut v = Ventana::conectar(&d);
    let est = v.hasta(PLAZO, |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("\"aurora\"")).expect("el proyecto no está en el Estado");
    let texto = String::from_utf8_lossy(&est.carga).into_owned();
    assert!(!texto.contains("\"externo\""), "la orden externa no debe mezclarse: {texto}");
    assert!(texto.contains("\"origen\":\"config\""), "{texto}");
    assert!(texto.contains("\"nombre_grupo\":\"Obras\""), "{texto}");
    assert!(texto.contains("\"esperas\":false"), "sin fuente externa no hay esperas: {texto}");
    let p = PedidoAbrir { tam: Tamano { cols: 80, filas: 24 }, cwd: None, argv: None, titulo: None, proyecto: Some("aurora".into()), solicitud: None, retomar: None };
    v.enviar(Tipo::Abrir, 0, &serde_json::to_vec(&p).unwrap());
    let id = v.hasta(PLAZO, |t| t.tipo == Tipo::Abrir).expect("sin eco de Abrir").panel;
    let salida = v.datos(id, &format!("{}/ws", d.dir.display()), PLAZO);
    assert!(salida.contains("abriendo-aurora"), "{salida}");
    assert!(salida.contains(&format!("{}/ws", d.dir.display())), "no corrió en la carpeta del proyecto: {salida}");
}

#[test]
fn un_proyecto_con_carpeta_inexistente_no_se_abre() {
    let d = demonio_con(|dir| format!("[espacios]\nlistar = []\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n[[proyecto]]\nnombre = \"Brisa\"\ncarpeta = \"{}/no-existe\"\n", dir.display()));
    let mut v = Ventana::conectar(&d);
    v.hasta(PLAZO, |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("\"brisa\"")).expect("el proyecto se ve aunque su carpeta no exista");
    let p = PedidoAbrir { tam: Tamano { cols: 80, filas: 24 }, cwd: None, argv: None, titulo: None, proyecto: Some("brisa".into()), solicitud: Some(3), retomar: None };
    v.enviar(Tipo::Abrir, 0, &serde_json::to_vec(&p).unwrap());
    let t = v.hasta(PLAZO, |t| t.tipo == Tipo::Abrir).expect("sin respuesta");
    let eco: EcoAbrir = serde_json::from_slice(&t.carga).unwrap();
    assert_eq!(t.panel, 0);
    assert!(eco.error.unwrap_or_default().contains("no existe"));
}

#[test]
fn sin_proyectos_ni_orden_externa_la_barra_queda_vacia_con_origen_ninguno() {
    let d = demonio_con(|_| "[espacios]\nlistar = []\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n".to_string());
    let v = Ventana::conectar(&d);
    let est = v.hasta(PLAZO, |t| t.tipo == Tipo::Estado).expect("sin Estado");
    let texto = String::from_utf8_lossy(&est.carga).into_owned();
    assert!(texto.contains("\"origen\":\"ninguno\""), "{texto}");
    assert!(texto.contains("\"espacios\":[]"), "{texto}");
}

#[test]
fn con_la_orden_externa_y_sin_proyectos_se_usa_esa() {
    let d = demonio_con(|dir| {
        std::fs::write(dir.join("espacios.json"), r#"{"version":1,"proyectos":[{"slug":"externo","nombre":"Externo"}]}"#).unwrap();
        format!("[espacios]\nlistar = [\"cat\", \"{}/espacios.json\"]\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n", dir.display())
    });
    let v = Ventana::conectar(&d);
    let est = v.hasta(PLAZO, |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("\"externo\"")).expect("sin el espacio externo");
    let texto = String::from_utf8_lossy(&est.carga).into_owned();
    assert!(texto.contains("\"origen\":\"externo\"") && texto.contains("\"esperas\":true"), "{texto}");
}

#[test]
fn los_proyectos_nuevos_del_archivo_se_ven_sin_reiniciar() {
    let d = demonio_con(|_| "[espacios]\nlistar = []\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n".to_string());
    let v = Ventana::conectar(&d);
    v.hasta(PLAZO, |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("\"ninguno\"")).expect("sin Estado inicial");
    std::fs::create_dir_all(d.dir.join("nuevo")).unwrap();
    let mut texto = std::fs::read_to_string(d.dir.join("config.toml")).unwrap();
    texto.push_str(&format!("\n# añadido a mano\n[[proyecto]]\nnombre = \"Cobre\"\ncarpeta = \"{}/nuevo\"\n", d.dir.display()));
    std::fs::write(d.dir.join("config.toml"), texto).unwrap();
    let est = v.hasta(Duration::from_secs(15), |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("\"cobre\"")).expect("el proyecto nuevo no apareció");
    assert!(String::from_utf8_lossy(&est.carga).contains("\"origen\":\"config\""));
}

fn pedir_proyecto(v: &mut Ventana, p: &dak_trama::PedidoProyecto) -> dak_trama::RespuestaProyecto {
    v.enviar(Tipo::PedirProyecto, 0, &serde_json::to_vec(p).unwrap());
    let t = v.hasta(PLAZO, |t| t.tipo == Tipo::Proyecto).expect("sin respuesta de Proyecto");
    serde_json::from_slice(&t.carga).unwrap()
}

#[test]
fn una_sesion_se_guarda_como_proyecto_y_pasa_a_la_barra() {
    use dak_trama::{AccionProyecto, PedidoProyecto};
    let d = demonio_con(|_| "[espacios]\nlistar = []\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n# mi configuración\n".to_string());
    let app = d.dir.join("mi-app");
    std::fs::create_dir_all(&app).unwrap();
    hook_post(&d, serde_json::json!({"session_id": "sesion-1", "cwd": app.to_str().unwrap(), "hook_event_name": "UserPromptSubmit", "prompt": "hola"}));
    let mut v = Ventana::conectar(&d);
    v.hasta(PLAZO, |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("sesion-1")).expect("la sesión no llegó");
    let r = pedir_proyecto(&mut v, &PedidoProyecto { solicitud: 5, accion: AccionProyecto::Guardar, session_id: Some("sesion-1".into()) });
    assert_eq!((r.solicitud, r.error.as_deref()), (5, None), "{r:?}");
    assert!(r.mensaje.as_deref().unwrap_or_default().contains("mi-app"));
    let cfg = std::fs::read_to_string(d.dir.join("config.toml")).unwrap();
    assert!(cfg.contains("# mi configuración") && cfg.contains("[[proyecto]]") && cfg.contains("nombre = \"mi-app\""), "{cfg}");
    // La sesión pasa a colgar del proyecto nuevo.
    let est = v.hasta(Duration::from_secs(15), |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("\"slug\":\"mi-app\"")).expect("el proyecto no apareció");
    assert!(String::from_utf8_lossy(&est.carga).contains("\"origen\":\"config\""));
    // Guardarla otra vez avisa de que ya estaba.
    let r = pedir_proyecto(&mut v, &PedidoProyecto { solicitud: 6, accion: AccionProyecto::Guardar, session_id: Some("sesion-1".into()) });
    assert!(r.error.is_none() && r.mensaje.clone().unwrap_or_default().contains("ya estaba"), "{r:?}");
    assert_eq!(std::fs::read_to_string(d.dir.join("config.toml")).unwrap().matches("[[proyecto]]").count(), 1);
}

#[test]
fn guardar_una_sesion_desconocida_o_con_orden_externa_se_rechaza() {
    use dak_trama::{AccionProyecto, PedidoProyecto};
    let d = demonio();
    hook_post(&d, serde_json::json!({"session_id": "s-ext", "cwd": "/tmp", "hook_event_name": "UserPromptSubmit", "prompt": "hola"}));
    let mut v = Ventana::conectar(&d);
    v.hasta(PLAZO, |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("s-ext")).expect("la sesión no llegó");
    // Con una orden externa que lista los espacios, la lista no es de `config.toml`: no se mezcla.
    let r = pedir_proyecto(&mut v, &PedidoProyecto { solicitud: 1, accion: AccionProyecto::Guardar, session_id: Some("s-ext".into()) });
    assert!(r.error.unwrap_or_default().contains("espacios.listar"), "debe explicar por qué");
    let d2 = demonio_con(|_| "[espacios]\nlistar = []\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n".to_string());
    let mut v2 = Ventana::conectar(&d2);
    v2.hasta(PLAZO, |t| t.tipo == Tipo::Estado).expect("sin Estado");
    let r = pedir_proyecto(&mut v2, &PedidoProyecto { solicitud: 2, accion: AccionProyecto::Guardar, session_id: Some("nadie".into()) });
    assert!(r.error.unwrap_or_default().contains("sesi"), "sesión desconocida");
    let r = pedir_proyecto(&mut v2, &PedidoProyecto { solicitud: 3, accion: AccionProyecto::Guardar, session_id: None });
    assert!(r.error.is_some());
}

#[test]
fn abrir_la_configuracion_lanza_el_editor_con_su_ruta() {
    use dak_trama::{AccionProyecto, PedidoProyecto};
    let d = demonio_con(|dir| format!("editor = [\"touch\", \"{}/editado-{{linea}}\"]\n[espacios]\nlistar = []\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n", dir.display()));
    let mut v = Ventana::conectar(&d);
    v.hasta(PLAZO, |t| t.tipo == Tipo::Estado).expect("sin Estado");
    let r = pedir_proyecto(&mut v, &PedidoProyecto { solicitud: 9, accion: AccionProyecto::AbrirConfiguracion, session_id: None });
    assert!(r.error.is_none(), "{r:?}");
    let t = Instant::now();
    while !d.dir.join("editado-1").exists() && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(d.dir.join("editado-1").exists(), "el editor no se lanzó");
}

#[test]
fn abrir_la_configuracion_crea_el_archivo_con_plantilla_y_sin_editor_dice_donde_esta() {
    use dak_trama::{AccionProyecto, PedidoProyecto};
    let d = demonio_con(|_| "editor = []\n[espacios]\nlistar = []\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n".to_string());
    let mut v = Ventana::conectar(&d);
    v.hasta(PLAZO, |t| t.tipo == Tipo::Estado).expect("sin Estado");
    // El archivo de configuración existe (lo escribió la prueba); se comprueba el aviso con su ruta.
    let r = pedir_proyecto(&mut v, &PedidoProyecto { solicitud: 1, accion: AccionProyecto::AbrirConfiguracion, session_id: None });
    let e = r.error.unwrap_or_default();
    assert!(e.contains("editor") && e.contains("config.toml"), "{e}");
}

// --- Ajustes de Dak para las sesiones de Claude ---

fn config_con_claude_falso(dir: &std::path::Path, con_ajustes: bool) -> String {
    std::fs::create_dir_all(dir.join("ws")).unwrap();
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    let falso = dir.join("bin/claude");
    // Un `claude` falso que solo imprime sus argumentos.
    std::fs::write(&falso, "#!/bin/sh\necho \"ARGS:$*:FIN\"\nexec sleep 30\n").unwrap();
    std::fs::set_permissions(&falso, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    if con_ajustes {
        std::fs::write(dir.join("ajustes.json"), "{}").unwrap();
    }
    format!(
        "[espacios]\nlistar = []\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n[instalar]\narchivo = \"{0}/ajustes.json\"\n[[proyecto]]\nnombre = \"Aurora\"\ncarpeta = \"{0}/ws\"\nabrir = [\"{0}/bin/claude\", \"--model\", \"x\"]\n",
        dir.display()
    )
}

fn abrir_aurora_y_leer(d: &Demonio) -> String {
    let mut v = Ventana::conectar(d);
    v.hasta(PLAZO, |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("\"aurora\"")).expect("sin el proyecto");
    let p = PedidoAbrir { tam: Tamano { cols: 100, filas: 24 }, cwd: None, argv: None, titulo: None, proyecto: Some("aurora".into()), solicitud: None, retomar: None };
    v.enviar(Tipo::Abrir, 0, &serde_json::to_vec(&p).unwrap());
    let id = v.hasta(PLAZO, |t| t.tipo == Tipo::Abrir).expect("sin eco de Abrir").panel;
    v.datos(id, ":FIN", PLAZO)
}

#[test]
fn abrir_un_proyecto_de_claude_le_pasa_los_ajustes_de_dak_si_existen() {
    let d = demonio_con(|dir| config_con_claude_falso(dir, true));
    let salida = abrir_aurora_y_leer(&d);
    assert!(salida.contains(&format!("ARGS:--settings {}/ajustes.json --model x:FIN", d.dir.display())), "{salida}");
}

#[test]
fn sin_archivo_de_ajustes_el_comando_de_claude_no_cambia_y_el_estado_lo_dice() {
    let d = demonio_con(|dir| config_con_claude_falso(dir, false));
    let salida = abrir_aurora_y_leer(&d);
    assert!(salida.contains("ARGS:--model x:FIN"), "{salida}");
    let v = Ventana::conectar(&d);
    let est = v.hasta(PLAZO, |t| t.tipo == Tipo::Estado).expect("sin Estado");
    assert!(String::from_utf8_lossy(&est.carga).contains("\"ajustes_instalados\":false"));
}

#[test]
fn el_estado_dice_si_los_ajustes_estan_instalados_y_lo_nota_al_crearse() {
    let d = demonio_con(|dir| config_con_claude_falso(dir, true));
    let v = Ventana::conectar(&d);
    let est = v.hasta(PLAZO, |t| t.tipo == Tipo::Estado).expect("sin Estado");
    assert!(String::from_utf8_lossy(&est.carga).contains("\"ajustes_instalados\":true"));
    // Quitar el archivo (dak desinstalar) se nota sin reiniciar.
    std::fs::remove_file(d.dir.join("ajustes.json")).unwrap();
    v.hasta(Duration::from_secs(15), |t| t.tipo == Tipo::Estado && String::from_utf8_lossy(&t.carga).contains("\"ajustes_instalados\":false")).expect("no se enteró");
}

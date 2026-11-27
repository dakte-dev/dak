//! Relevo del demonio con el binario real: `dakd relevar` reemplaza el proceso por `execve` sin soltar los
//! paneles. Cada prueba usa su propio HOME, socket y puerto: nunca toca el dakd de nadie.

use dakd::volcado::{codificar, Minimo, Resto, VERSION_FORMATO};
use std::io::Write;
use std::process::{Command, Stdio};

fn comprobar(entrada: &[u8]) -> (Option<i32>, String) {
    let mut h = Command::new(env!("CARGO_BIN_EXE_dakd"))
        .arg("--comprobar-relevo")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _ = h.stdin.take().unwrap().write_all(entrada);
    let o = h.wait_with_output().unwrap();
    (o.status.code(), String::from_utf8_lossy(&o.stdout).into_owned())
}

fn volcado_valido() -> Vec<u8> {
    let m = Minimo { version: VERSION_FORMATO, relevos: 0, siguiente_panel: 1, escucha: vec![], paneles: vec![] };
    codificar(&m, &Resto::default(), b"")
}

#[test]
fn comprobar_relevo_acepta_un_volcado_valido() {
    let (codigo, salida) = comprobar(&volcado_valido());
    assert_eq!(codigo, Some(0), "{salida}");
    assert!(salida.contains("ok"), "{salida}");
}

#[test]
fn comprobar_relevo_rechaza_formato_raro() {
    // Sale con código distinto de 0: el demonio viejo no hace el `execve`.
    for raro in [&b""[..], b"hola", &[0u8; 300], &volcado_valido()[..20]] {
        let (codigo, _) = comprobar(raro);
        assert_eq!(codigo, Some(2), "entrada {:?}", &raro[..raro.len().min(8)]);
    }
}

/// Como `comprobar`, con el stderr (la causa del rechazo).
fn comprobar_con_causa(entrada: &[u8]) -> (Option<i32>, String) {
    let mut h = Command::new(env!("CARGO_BIN_EXE_dakd")).arg("--comprobar-relevo").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let _ = h.stdin.take().unwrap().write_all(entrada);
    let o = h.wait_with_output().unwrap();
    (o.status.code(), String::from_utf8_lossy(&o.stderr).into_owned())
}

#[test]
fn comprobar_relevo_valida_lo_que_heredaria_el_demonio() {
    use dakd::volcado::{Escucha, PanelMinimo, ESCUCHA_HTTP};
    // Un panel cuyo descriptor no está abierto en el binario nuevo (no lo heredaría): se rechaza.
    let m = Minimo { version: VERSION_FORMATO, relevos: 0, siguiente_panel: 2, escucha: vec![], paneles: vec![PanelMinimo { id: 1, pid: std::process::id() as i32, fd: 99 }] };
    let (codigo, causa) = comprobar_con_causa(&codificar(&m, &Resto::default(), b""));
    assert_eq!(codigo, Some(2), "{causa}");
    assert!(causa.contains("99"), "{causa}");
    // Un socket de escucha que no es un socket (aquí, la entrada estándar: un pipe).
    let m = Minimo { version: VERSION_FORMATO, relevos: 0, siguiente_panel: 1, escucha: vec![Escucha { tipo: ESCUCHA_HTTP, fd: 0 }], paneles: vec![] };
    let (codigo, causa) = comprobar_con_causa(&codificar(&m, &Resto::default(), b""));
    assert_eq!(codigo, Some(2), "{causa}");
    assert!(causa.contains("socket"), "{causa}");
}

#[test]
fn comprobar_relevo_con_formato_desconocido_pide_rescate_pero_no_rechaza() {
    let mut v = volcado_valido();
    v[8..12].copy_from_slice(&77u32.to_le_bytes());
    let (codigo, salida) = comprobar(&v);
    assert_eq!(codigo, Some(0), "{salida}");
    assert!(salida.contains("rescate") && salida.contains("77"), "{salida}");
}

// ---------------------------------------------------------------------------------------------------------
// Relevo con el binario real
// ---------------------------------------------------------------------------------------------------------

use dak_trama::{escribir, leer, PedidoAbrir, Tamano, Tipo, Trama};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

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

fn dir_unico() -> PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    loop {
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let d = std::env::temp_dir().join(format!("dakd-relevo-{}-{}", std::process::id(), n));
        if std::fs::create_dir(&d).is_ok() {
            return d;
        }
    }
}

/// Un dakd de prueba: HOME, socket, puerto y TMPDIR propios, y su propia copia del binario (para poder
/// reemplazarla como lo hace instalar.sh sin tocar el binario de la compilación).
struct Demonio {
    hijo: Child,
    puerto: u16,
    dir: PathBuf,
    /// Variables extra para el demonio (ganchos de prueba).
    env_extra: Vec<(String, String)>,
}

impl Demonio {
    fn bin(&self) -> PathBuf {
        self.dir.join("bin/dakd")
    }
    fn socket(&self) -> PathBuf {
        self.dir.join("run/dak/dakd.sock")
    }
    fn tmp(&self) -> PathBuf {
        self.dir.join("tmp")
    }
    fn entorno(&self, c: &mut Command) {
        // Las ventanas de prueba «antiguas» (sin saludo) no hacen esperar 2 s a cada conexión; los tests de la espera real lo
        // cambian con `env_extra`.
        c.env("DAKD_PRUEBA_ESPERA_HOLA_MS", "300");
        for (k, v) in &self.env_extra {
            c.env(k, v);
        }
        c.env("DAK_PRUEBA", "1").env("HOME", &self.dir)
            .env("XDG_RUNTIME_DIR", self.dir.join("run"))
            .env("DAK_ESTADO_DIR", self.dir.join("estado"))
            // `instalar.sh` con DAK_PRUEBA=1 solo releva con un puerto de prueba explícito: el de este demonio.
            .env("DAK_PUERTO_PRUEBA", self.puerto.to_string())
            .env("TMPDIR", self.tmp())
            .env("DAK_REAL", env!("CARGO_BIN_EXE_dakd"))
            .env("SHELL", "bash");
    }
    fn args(&self) -> Vec<String> {
        vec![
            "--config".into(),
            self.dir.join("config.toml").display().to_string(),
            "--puerto".into(),
            self.puerto.to_string(),
            "--estado-dir".into(),
            self.dir.join("estado").display().to_string(),
        ]
    }
    fn arrancar() -> Demonio {
        Demonio::arrancar_con_config("[espacios]\nlistar = [\"true\"]\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n")
    }
    fn arrancar_con_config(config: &str) -> Demonio {
        Demonio::arrancar_con(config, &[])
    }
    /// Arranca un dakd de prueba. El puerto «libre» se elige y se suelta antes de que dakd lo ligue: si otro proceso (otra
    /// suite, otra rama) lo ocupa en medio, dakd sale al arrancar («ya está corriendo» o puerto ocupado) y se reintenta
    /// con otro puerto y otra carpeta.
    fn arrancar_con(config: &str, env_extra: &[(&str, &str)]) -> Demonio {
        let mut ultimo = String::new();
        for _ in 0..6 {
            match Demonio::arrancar_una_vez(config, env_extra) {
                Ok(d) => return d,
                Err(e) => ultimo = e,
            }
        }
        panic!("{ultimo} (6 intentos)");
    }
    fn arrancar_una_vez(config: &str, env_extra: &[(&str, &str)]) -> Result<Demonio, String> {
        let puerto = puerto_libre();
        let dir = dir_unico();
        for d in ["run", "bin", "tmp", "estado"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join("config.toml"), config).unwrap();
        std::fs::copy(env!("CARGO_BIN_EXE_dakd"), dir.join("bin/dakd")).unwrap();
        let env_extra = env_extra.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let mut d = Demonio { hijo: Command::new("true").spawn().unwrap(), puerto, dir, env_extra };
        let mut c = Command::new(d.bin());
        d.entorno(&mut c);
        // Con varias pruebas a la vez, otro `fork` puede tener abierto para escribir el archivo recién copiado: `ETXTBSY`.
        d.hijo = (0..40)
            .find_map(|_| match c.args(d.args()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
                Ok(h) => Some(h),
                Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) => {
                    std::thread::sleep(Duration::from_millis(50));
                    None
                }
                Err(e) => panic!("no se pudo arrancar dakd: {e}"),
            })
            .expect("dakd: el binario siguió ocupado (ETXTBSY)");
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(20) {
            if salud(puerto).is_some() && d.socket().exists() && d.dir.join("run/dak/dakd-ctl.sock").exists() {
                return Ok(d);
            }
            if let Ok(Some(st)) = d.hijo.try_wait() {
                return Err(format!("dakd terminó al arrancar: {st}"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Err("dakd no quedó listo".to_string())
    }
    /// Pone en `bin/dakd` el contenido de `origen` con un `rename`, como instalar.sh: el binario en marcha pasa a
    /// ser un archivo borrado y la ruta apunta a uno nuevo.
    fn instalar_contenido(&self, contenido: &[u8], modo: u32) {
        let nuevo = self.dir.join("bin/dakd.nuevo");
        std::fs::write(&nuevo, contenido).unwrap();
        std::fs::set_permissions(&nuevo, std::fs::Permissions::from_mode(modo)).unwrap();
        std::fs::rename(&nuevo, self.bin()).unwrap();
    }
    fn reemplazar_binario(&self, origen: &Path) {
        let nuevo = self.dir.join("bin/dakd.nuevo");
        std::fs::copy(origen, &nuevo).unwrap();
        std::fs::rename(&nuevo, self.bin()).unwrap();
    }
    /// `dakd relevar` (con el binario de la compilación como cliente).
    fn relevar(&self) -> std::process::Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_dakd"));
        self.entorno(&mut c);
        c.arg("relevar").args(self.args()).output().unwrap()
    }
    fn pid(&self) -> u32 {
        self.hijo.id()
    }
    /// Inodo del ejecutable que corre ahora el proceso.
    fn inodo_exe(&self) -> u64 {
        std::fs::metadata(format!("/proc/{}/exe", self.pid())).unwrap().ino()
    }
    fn post(&self, ruta: &str, cuerpo: &[u8]) -> u16 {
        let mut s = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], self.puerto)), Duration::from_secs(2)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.write_all(format!("POST {ruta} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n", self.puerto, cuerpo.len()).as_bytes()).unwrap();
        s.write_all(cuerpo).unwrap();
        let mut r = String::new();
        let _ = std::io::Read::read_to_string(&mut s, &mut r);
        r.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0)
    }
    fn estado(&self) -> serde_json::Value {
        let mut v: serde_json::Value = serde_json::from_slice(&http_get(self.puerto, "/estado").expect("sin /estado")).unwrap();
        v["generado"] = serde_json::Value::Null;
        v
    }
    fn hook(&self, v: serde_json::Value) {
        assert_eq!(self.post("/hook", v.to_string().as_bytes()), 200);
    }
}

impl Drop for Demonio {
    fn drop(&mut self) {
        let _ = self.hijo.kill();
        let _ = self.hijo.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn http_get(puerto: u16, ruta: &str) -> Option<Vec<u8>> {
    let mut s = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], puerto)), Duration::from_millis(500)).ok()?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    s.write_all(format!("GET {ruta} HTTP/1.0\r\nHost: 127.0.0.1:{puerto}\r\n\r\n").as_bytes()).ok()?;
    let mut r = Vec::new();
    let _ = std::io::Read::read_to_end(&mut s, &mut r);
    let corte = r.windows(4).position(|w| w == b"\r\n\r\n")?;
    (r.starts_with(b"HTTP/1.") && r[..corte].windows(4).any(|w| w == b" 200")).then(|| r[corte + 4..].to_vec())
}

fn salud_con_plazo(puerto: u16) -> Option<serde_json::Value> {
    let mut s = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], puerto)), Duration::from_secs(5)).ok()?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
    s.write_all(format!("GET /salud HTTP/1.0\r\nHost: 127.0.0.1:{puerto}\r\n\r\n").as_bytes()).ok()?;
    let mut r = Vec::new();
    let _ = std::io::Read::read_to_end(&mut s, &mut r);
    let corte = r.windows(4).position(|w| w == b"\r\n\r\n")?;
    serde_json::from_slice(&r[corte + 4..]).ok()
}

fn salud(puerto: u16) -> Option<serde_json::Value> {
    serde_json::from_slice(&http_get(puerto, "/salud")?).ok()
}

struct Ventana {
    rx: Receiver<Trama>,
    s: UnixStream,
    /// La `Lista` de paneles que el demonio envió al conectar.
    lista: Vec<dak_trama::PanelVivo>,
    /// El saludo `Entrada` (primera trama de una conexión con secuencia), si lo hubo.
    saludo: Option<dak_trama::InfoEntrada>,
    /// Lo que llegó antes de la `Lista` (para comprobar el orden: lo primero debe ser el saludo).
    antes_de_lista: Vec<Tipo>,
}

impl Drop for Ventana {
    fn drop(&mut self) {
        // El hilo lector tiene un duplicado del socket: sin `shutdown`, soltar la ventana no cierra la conexión y el demonio
        // sigue creyendo que hay una ventana (y rechaza a la siguiente).
        let _ = self.s.shutdown(std::net::Shutdown::Both);
    }
}

impl Ventana {
    fn conectar(d: &Demonio) -> Ventana {
        Ventana::conectar_con(d, true)
    }
    /// `acusar`: como la ventana real, al aviso de relevo contesta `RelevoListo`.
    fn conectar_con(d: &Demonio, acusar: bool) -> Ventana {
        Ventana::conectar_modo(d, acusar, false)
    }
    /// Una ventana nueva: su saludo (`Control::Secuencia`) sale nada más conectar, antes de recibir nada.
    fn conectar_nueva(d: &Demonio) -> Ventana {
        Ventana::conectar_modo(d, true, true)
    }
    fn conectar_modo(d: &Demonio, acusar: bool, hola: bool) -> Ventana {
        let fin = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(mut s) = UnixStream::connect(d.socket()) {
                if hola {
                    let _ = escribir(&mut s, &Trama { tipo: Tipo::Control, panel: 0, carga: serde_json::to_vec(&dak_trama::Control::Secuencia).unwrap() });
                }
                let mut lector = s.try_clone().unwrap();
                let mut acuse = s.try_clone().unwrap();
                let (tx, rx) = channel();
                std::thread::spawn(move || {
                    while let Ok(Some(t)) = leer(&mut lector) {
                        // Como la ventana real: al aviso de relevo deja de enviar y lo acusa.
                        if acusar && t.tipo == Tipo::Relevo && t.carga.is_empty() {
                            let _ = escribir(&mut acuse, &Trama { tipo: Tipo::RelevoListo, panel: 0, carga: Vec::new() });
                        }
                        if tx.send(t).is_err() {
                            break;
                        }
                    }
                });
                let mut v = Ventana { rx, s, lista: Vec::new(), saludo: None, antes_de_lista: Vec::new() };
                // Una ventana rechazada recibe un `Datos` de panel 0 y se cierra; una buena recibe `Lista`.
                let limite = Instant::now() + Duration::from_secs(3);
                while let Some(resto) = limite.checked_duration_since(Instant::now()) {
                    let Ok(t) = v.rx.recv_timeout(resto) else { break };
                    if t.tipo == Tipo::Lista {
                        v.lista = serde_json::from_slice(&t.carga).unwrap();
                        return v;
                    }
                    if t.tipo == Tipo::Entrada {
                        v.saludo = serde_json::from_slice(&t.carga).ok();
                    }
                    v.antes_de_lista.push(t.tipo);
                }
            }
            assert!(Instant::now() < fin, "no se pudo conectar a la ventana del demonio");
            std::thread::sleep(Duration::from_millis(30));
        }
    }
    fn enviar(&mut self, tipo: Tipo, panel: u32, carga: &[u8]) {
        escribir(&mut self.s, &Trama { tipo, panel, carga: carga.to_vec() }).unwrap();
    }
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
    /// Acumula `Datos` del panel hasta ver `fin_texto` (o hasta el plazo).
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
    /// Todo lo que llegue en `plazo` como `Datos` del panel.
    fn datos_por(&self, panel: u32, plazo: Duration) -> Vec<u8> {
        let fin = Instant::now() + plazo;
        let mut acc = Vec::new();
        while let Some(resto) = fin.checked_duration_since(Instant::now()) {
            match self.rx.recv_timeout(resto) {
                Ok(t) if t.tipo == Tipo::Datos && t.panel == panel => acc.extend(t.carga),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        acc
    }
    fn abrir(&mut self, argv: &[&str]) -> u32 {
        let p = PedidoAbrir { tam: Tamano { cols: 80, filas: 24 }, cwd: None, argv: Some(argv.iter().map(|s| s.to_string()).collect()), titulo: Some("t".into()), proyecto: None, solicitud: None, retomar: None };
        self.enviar(Tipo::Abrir, 0, &serde_json::to_vec(&p).unwrap());
        self.hasta(Duration::from_secs(5), |t| t.tipo == Tipo::Abrir).expect("sin eco de Abrir").panel
    }
    fn escribir(&mut self, panel: u32, texto: &str) {
        self.enviar(Tipo::Datos, panel, texto.as_bytes());
    }
}

/// Abre `sh -c 'echo PID=$$; exec cat'`: el panel es un `cat` con un pid conocido.
fn abrir_cat(v: &mut Ventana) -> (u32, i32) {
    let id = v.abrir(&["sh", "-c", "echo PID=$$; exec cat"]);
    let s = v.datos(id, "\n", Duration::from_secs(10));
    let pid = s.split("PID=").nth(1).and_then(|r| r.split(['\r', '\n']).next()).and_then(|n| n.trim().parse().ok()).expect("pid del hijo");
    (id, pid)
}

fn existe_proceso(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.contains(") Z "))
}

fn ppid(pid: i32) -> Option<i32> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    s.rsplit_once(") ")?.1.split(' ').nth(1)?.parse().ok()
}

fn relevo_ok(d: &Demonio) {
    let o = d.relevar();
    assert!(o.status.success(), "dakd relevar: {} / {}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
}

#[test]
fn relevo_conserva_paneles() {
    let d = Demonio::arrancar();
    let mut v = Ventana::conectar(&d);
    let (id, pid) = abrir_cat(&mut v);
    v.escribir(id, "antes\n");
    assert!(v.datos(id, "antes", Duration::from_secs(10)).contains("antes"));
    let (pid_demonio, inodo_antes) = (d.pid(), d.inodo_exe());
    d.reemplazar_binario(Path::new(env!("CARGO_BIN_EXE_dakd")));

    relevo_ok(&d);
    // La ventana conectada recibió el aviso (y luego la conexión se cortó).
    assert!(v.hasta(Duration::from_secs(3), |t| t.tipo == Tipo::Relevo).is_some(), "no llegó la trama Relevo");

    // Mismo proceso (mismo pid), binario nuevo, mismo hijo.
    assert_eq!(salud(d.puerto).unwrap()["pid"], pid_demonio);
    assert_ne!(d.inodo_exe(), inodo_antes, "el demonio no ejecuta el binario nuevo");
    assert!(existe_proceso(pid), "el hijo murió en el relevo");
    assert_eq!(ppid(pid), Some(pid_demonio as i32), "el hijo ya no es hijo del demonio");

    // Una ventana nueva se reengancha al mismo panel: ve su historial y el eco sigue funcionando.
    let mut v2 = Ventana::conectar(&d);
    let ring = v2.datos(id, "antes", Duration::from_secs(5));
    assert!(ring.contains("antes"), "el historial no sobrevivió: {ring:?}");
    v2.escribir(id, "despues\n");
    assert!(v2.datos(id, "despues", Duration::from_secs(10)).contains("despues"));
}

#[test]
fn relevo_conserva_anillo() {
    let d = Demonio::arrancar();
    let mut v = Ventana::conectar(&d);
    // 20 000 líneas numeradas: pasan de los 256 KB del anillo, así que ya había descartado lo antiguo.
    let id = v.abrir(&["sh", "-c", "i=0; while [ $i -lt 20000 ]; do echo linea-$i-xxxxxxxxxxxxxxxxxxxx; i=$((i+1)); done; echo FIN-DE-LA-SALIDA; exec cat"]);
    // Sin ventana conectada el panel no se detiene por crédito: el anillo se llena solo.
    drop(v);
    std::thread::sleep(Duration::from_millis(2500));
    // El anillo tal como lo ve una ventana que se engancha, antes y después del relevo.
    let antes = {
        let v = Ventana::conectar(&d);
        v.datos_por(id, Duration::from_millis(800))
    };
    assert!(antes.len() > 200_000, "el anillo debía estar lleno: {} bytes", antes.len());
    assert!(String::from_utf8_lossy(&antes).contains("FIN-DE-LA-SALIDA"), "el final de la salida no llegó al anillo");
    std::thread::sleep(Duration::from_millis(1200)); // que el demonio suelte a la ventana anterior
    relevo_ok(&d);
    let despues = Ventana::conectar(&d).datos_por(id, Duration::from_millis(800));
    assert_eq!(despues.len(), antes.len());
    assert!(despues == antes, "el anillo cambió con el relevo");
}

#[test]
fn relevo_conserva_almacen() {
    let d = Demonio::arrancar();
    d.hook(serde_json::json!({"session_id": "sesion-a", "cwd": "/tmp/x", "hook_event_name": "UserPromptSubmit", "prompt": "PISTA-DEL-PEDIDO haz algo"}));
    d.hook(serde_json::json!({"session_id": "sesion-a", "cwd": "/tmp/x", "hook_event_name": "PreToolUse", "tool_name": "Read", "tool_input": {"file_path": "/x/lib.rs"}}));
    d.hook(serde_json::json!({"session_id": "sesion-b", "cwd": "/tmp/y", "hook_event_name": "SessionStart"}));
    let mut v = Ventana::conectar(&d);
    let p = dak_trama::PedidoFlujo { session_id: Some("sesion-a".into()) };
    v.enviar(Tipo::SuscribirFlujo, 0, &serde_json::to_vec(&p).unwrap());
    let antes_flujo = v.hasta(Duration::from_secs(5), |t| t.tipo == Tipo::Flujo).expect("sin Flujo");
    assert!(String::from_utf8_lossy(&antes_flujo.carga).contains("PISTA-DEL-PEDIDO"));
    drop(v);
    let antes = d.estado();
    assert!(antes["sin_espacio"].as_array().is_some_and(|s| s.len() == 2), "{antes}");
    std::thread::sleep(Duration::from_millis(1200));

    relevo_ok(&d);

    // Las sesiones, con sus líneas y textos, son idénticas (la salud de las fuentes la rehacen los sondeos).
    let despues = d.estado();
    assert_eq!(despues["sin_espacio"], antes["sin_espacio"], "las sesiones cambiaron con el relevo");
    assert_eq!(despues["espacios"], antes["espacios"]);
    // Los textos del flujo (que nunca tocan disco) siguen ahí.
    let mut v = Ventana::conectar(&d);
    v.enviar(Tipo::SuscribirFlujo, 0, &serde_json::to_vec(&p).unwrap());
    let despues_flujo = v.hasta(Duration::from_secs(5), |t| t.tipo == Tipo::Flujo).expect("sin Flujo tras el relevo");
    assert_eq!(despues_flujo.carga, antes_flujo.carga);
}

fn archivos_bajo(dir: &Path) -> Vec<PathBuf> {
    let mut v = Vec::new();
    let mut pend = vec![dir.to_path_buf()];
    while let Some(d) = pend.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let ruta = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                pend.push(ruta.clone());
            }
            v.push(ruta);
        }
    }
    v.sort();
    v
}

#[test]
fn relevo_no_toca_disco() {
    let d = Demonio::arrancar();
    let mut v = Ventana::conectar(&d);
    let (id, _) = abrir_cat(&mut v);
    v.escribir(id, "secreto-de-prueba-en-el-anillo\n");
    assert!(v.datos(id, "secreto-de-prueba", Duration::from_secs(10)).contains("secreto"));
    d.hook(serde_json::json!({"session_id": "s", "cwd": "/tmp/x", "hook_event_name": "UserPromptSubmit", "prompt": "TEXTO-QUE-NO-VA-A-DISCO"}));
    drop(v);
    std::thread::sleep(Duration::from_millis(1200));
    let (antes, tmp_antes) = (archivos_bajo(&d.dir), archivos_bajo(&d.tmp()));
    relevo_ok(&d);
    // Ningún archivo nuevo bajo el directorio del demonio ni en su TMPDIR.
    assert_eq!(archivos_bajo(&d.dir), antes, "el relevo creó o borró archivos");
    assert_eq!(archivos_bajo(&d.tmp()), tmp_antes);
    // Y ningún archivo de ese directorio contiene lo que solo vive en memoria.
    for f in archivos_bajo(&d.dir).into_iter().filter(|f| f.is_file() && !f.ends_with("bin/dakd")) {
        let b = std::fs::read(&f).unwrap_or_default();
        for malo in [&b"secreto-de-prueba"[..], b"TEXTO-QUE-NO-VA-A-DISCO"] {
            assert!(!b.windows(malo.len()).any(|w| w == malo), "{} contiene texto del relevo", f.display());
        }
    }
    // El volcado (memfd) no queda abierto en el demonio nuevo.
    let abiertos: Vec<String> = std::fs::read_dir(format!("/proc/{}/fd", d.pid())).unwrap().flatten().filter_map(|e| std::fs::read_link(e.path()).ok()).map(|p| p.display().to_string()).collect();
    assert!(!abiertos.iter().any(|a| a.contains("memfd")), "queda un memfd abierto: {abiertos:?}");
}

#[test]
fn relevo_socket_http_sigue() {
    let d = Demonio::arrancar();
    relevo_ok(&d);
    // Un hook enviado justo después llega.
    d.hook(serde_json::json!({"session_id": "justo-despues", "cwd": "/tmp/x", "hook_event_name": "SessionStart"}));
    let t = Instant::now();
    while !d.estado().to_string().contains("justo-despues") {
        assert!(t.elapsed() < Duration::from_secs(5), "el hook no llegó");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(salud(d.puerto).unwrap()["relevos"], 1);
}

#[test]
fn relevo_exec_falla_sigue_el_viejo() {
    let d = Demonio::arrancar();
    let mut v = Ventana::conectar(&d);
    let (id, pid) = abrir_cat(&mut v);
    let (pid_demonio, inodo) = (d.pid(), d.inodo_exe());
    // 1) El binario instalado desapareció.
    std::fs::remove_file(d.bin()).unwrap();
    let o = d.relevar();
    assert!(!o.status.success());
    // Un relevo que ni empieza no avisa a la ventana: no hay nada que cancelar.
    assert!(v.hasta(Duration::from_millis(300), |t| t.tipo == Tipo::Relevo).is_none(), "un relevo que no empezó no debe avisar");
    assert!(String::from_utf8_lossy(&o.stderr).contains("relevo"), "{}", String::from_utf8_lossy(&o.stderr));
    // 2) Hay un archivo, pero no es ejecutable.
    d.instalar_contenido(b"no soy un programa", 0o644);
    assert!(!d.relevar().status.success());
    // 3) Es ejecutable pero no pasa la comprobación (sale con error).
    d.instalar_contenido(b"#!/bin/sh\nexit 1\n", 0o755);
    assert!(!d.relevar().status.success());
    // El viejo sigue como si nada: mismo proceso y mismo binario, la ventana conectada ni se enteró y el panel va.
    assert_eq!(salud(d.puerto).unwrap()["pid"], pid_demonio);
    assert_eq!(d.inodo_exe(), inodo);
    assert!(existe_proceso(pid));
    v.escribir(id, "sigo-aqui\n");
    assert!(v.datos(id, "sigo-aqui", Duration::from_secs(10)).contains("sigo-aqui"));
    // Y puede relevarse más tarde, cuando el binario vuelve a ser bueno.
    d.reemplazar_binario(Path::new(env!("CARGO_BIN_EXE_dakd")));
    relevo_ok(&d);
    assert_eq!(salud(d.puerto).unwrap()["relevos"], 1);
}

#[test]
fn relevo_doble() {
    let d = Demonio::arrancar();
    let mut v = Ventana::conectar(&d);
    let (id, pid) = abrir_cat(&mut v);
    v.escribir(id, "uno\n");
    assert!(v.datos(id, "uno", Duration::from_secs(10)).contains("uno"));
    drop(v);
    std::thread::sleep(Duration::from_millis(1200));
    relevo_ok(&d);
    std::thread::sleep(Duration::from_millis(300));
    relevo_ok(&d);
    assert_eq!(salud(d.puerto).unwrap()["relevos"], 2);
    assert!(existe_proceso(pid));
    let mut v = Ventana::conectar(&d);
    assert!(v.datos(id, "uno", Duration::from_secs(5)).contains("uno"));
    v.escribir(id, "dos\n");
    assert!(v.datos(id, "dos", Duration::from_secs(10)).contains("dos"));
}

#[test]
fn cliente_conectado_recibe_relevo_y_reengancha() {
    let d = Demonio::arrancar();
    let mut v = Ventana::conectar(&d);
    let (id, _) = abrir_cat(&mut v);
    relevo_ok(&d);
    assert!(v.hasta(Duration::from_secs(3), |t| t.tipo == Tipo::Relevo).is_some(), "sin aviso de relevo");
    // Después del aviso, la conexión se cierra.
    let fin = Instant::now() + Duration::from_secs(3);
    loop {
        match v.rx.recv_timeout(Duration::from_millis(100)) {
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            _ => assert!(Instant::now() < fin, "la conexión debía haberse cerrado"),
        }
    }
    // Reengancha: el mismo panel, vivo, aparece en la `Lista`.
    let v2 = Ventana::conectar(&d);
    assert!(v2.lista.iter().any(|p| p.panel == id && p.vivo), "{:?}", v2.lista);
}

#[test]
fn hijo_que_muere_durante_relevo() {
    let d = Demonio::arrancar();
    let mut v = Ventana::conectar(&d);
    let (id2, pid2) = abrir_cat(&mut v);
    drop(v);
    std::thread::sleep(Duration::from_millis(1200));
    // El hijo muere justo antes del relevo (con distintos retrasos, para caer a uno y otro lado del volcado).
    for retraso in [0u64, 1, 3, 10, 30] {
        let mut v = Ventana::conectar(&d);
        let (idx, pidx) = abrir_cat(&mut v);
        unsafe { libc::kill(pidx, libc::SIGKILL) };
        std::thread::sleep(Duration::from_millis(retraso));
        relevo_ok(&d);
        // Se recoge: ni zombi bajo el demonio ni panel vivo.
        let t = Instant::now();
        while std::fs::metadata(format!("/proc/{pidx}")).is_ok() && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(std::fs::metadata(format!("/proc/{pidx}")).is_err(), "el hijo {pidx} quedó sin recoger (zombi)");
        // Y la ventana que se engancha lo ve muerto, con su `Salida`.
        let v = Ventana::conectar(&d);
        assert!(v.lista.iter().any(|p| p.panel == idx && !p.vivo), "{:?}", v.lista);
        assert!(v.hasta(Duration::from_secs(3), |t| t.tipo == Tipo::Salida && t.panel == idx).is_some(), "sin Salida del panel muerto");
    }
    // El otro panel, vivo, sigue vivo y su pid también.
    assert!(existe_proceso(pid2));
    let mut v = Ventana::conectar(&d);
    assert!(v.lista.iter().any(|p| p.panel == id2 && p.vivo));
    v.escribir(id2, "vivo\n");
    assert!(v.datos(id2, "vivo", Duration::from_secs(10)).contains("vivo"));
}

#[test]
fn rescate_con_formato_desconocido() {
    let d = Demonio::arrancar();
    let mut v = Ventana::conectar(&d);
    let (id, pid) = abrir_cat(&mut v);
    v.escribir(id, "antes\n");
    assert!(v.datos(id, "antes", Duration::from_secs(10)).contains("antes"));
    drop(v);
    std::thread::sleep(Duration::from_millis(1200));
    // El «binario nuevo» es un guion que pasa la comprobación pero estropea la versión del volcado antes de
    // dárselo al dakd de verdad: el resto no se entiende y hay que caer al modo rescate.
    let guion = "#!/bin/bash\n\
        if [ \"$1\" = \"--comprobar-relevo\" ]; then exec \"$DAK_REAL\" --comprobar-relevo; fi\n\
        for a in \"$@\"; do if [ \"$prev\" = \"--heredar\" ]; then N=$a; fi; prev=$a; done\n\
        cp /proc/self/fd/$N \"$TMPDIR/parcheado\"\n\
        printf '\\143\\000\\000\\000' | dd of=\"$TMPDIR/parcheado\" bs=1 seek=8 conv=notrunc 2>/dev/null\n\
        eval \"exec $N<\\\"\\$TMPDIR/parcheado\\\"\"\n\
        exec \"$DAK_REAL\" \"$@\"\n";
    d.instalar_contenido(guion.as_bytes(), 0o755);
    relevo_ok(&d);

    // Los paneles se conservan (mismo hijo, mismo id, el eco va); se pierde el historial.
    assert!(existe_proceso(pid), "el rescate soltó un PTY");
    let mut v = Ventana::conectar(&d);
    assert!(v.lista.iter().any(|p| p.panel == id && p.vivo), "{:?}", v.lista);
    let ring = v.datos_por(id, Duration::from_millis(500));
    assert!(!String::from_utf8_lossy(&ring).contains("antes"), "en rescate no debía haber historial");
    v.escribir(id, "despues\n");
    assert!(v.datos(id, "despues", Duration::from_secs(10)).contains("despues"));
    let log = std::fs::read_to_string(d.dir.join("estado/dakd.log")).unwrap();
    assert!(log.contains("modo rescate"), "{log}");
    // Un panel nuevo recibe un id que no choca con los heredados.
    let nuevo = v.abrir(&["sh", "-c", "echo hola; sleep 5"]);
    assert!(nuevo > id, "id reutilizado: {nuevo} <= {id}");
}

#[test]
fn sin_zombi_al_arrancar() {
    // `dakd puente` lanza el demonio si no hay socket. Si ese hijo termina enseguida (otro demonio ya estaba
    // arrancando, p. ej. durante un relevo), no debe quedar como `[dakd] <defunct>` bajo el puente.
    let dir = dir_unico();
    std::fs::create_dir_all(dir.join("run/dak")).unwrap();
    let guion = dir.join("lanza.sh");
    std::fs::write(&guion, "#!/bin/sh\nsleep 0.6\nexit 0\n").unwrap();
    std::fs::set_permissions(&guion, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut puente = Command::new(env!("CARGO_BIN_EXE_dakd"))
        .arg("puente")
        .env("HOME", &dir)
        .env("XDG_RUNTIME_DIR", dir.join("run"))
        .env("DAK_ESTADO_DIR", dir.join("estado"))
        .env("DAK_DAKD", &guion)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // El socket aparece a los 300 ms: el puente conecta mientras su hijo aún no ha terminado.
    let ruta = dir.join("run/dak/dakd.sock");
    let oyente = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        let l = std::os::unix::net::UnixListener::bind(&ruta).unwrap();
        let (c, _) = l.accept().unwrap();
        std::thread::sleep(Duration::from_secs(3));
        drop(c);
    });
    std::thread::sleep(Duration::from_millis(1800));
    let yo = puente.id() as i32;
    let zombis: Vec<String> = std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|e| {
            let pid: i32 = e.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            let resto = stat.rsplit_once(") ")?.1;
            let mut campos = resto.split(' ');
            let (estado, padre) = (campos.next()?, campos.next()?.parse::<i32>().ok()?);
            (padre == yo && estado == "Z").then(|| stat.clone())
        })
        .collect();
    assert!(zombis.is_empty(), "quedan zombis bajo el puente: {zombis:?}");
    assert!(puente.try_wait().unwrap().is_none(), "el puente debía seguir conectado");
    drop(puente.stdin.take());
    let _ = puente.kill();
    let _ = puente.wait();
    let _ = oyente.join();
    let _ = std::fs::remove_dir_all(&dir);
}

/// Una ventana que concede crédito por todo lo que recibe (como la real) y lo apunta por panel.
struct Consumidor {
    /// Largo del primer `Datos` de cada panel (el redibujado del anillo, al reconectar).
    primeros: std::sync::Arc<Mutex<std::collections::HashMap<u32, usize>>>,
    por_panel: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<u32, Vec<u8>>>>,
    relevo_visto: std::sync::Arc<std::sync::Mutex<Option<Instant>>>,
    fin: std::sync::Arc<std::sync::atomic::AtomicBool>,
    hilo: Option<std::thread::JoinHandle<()>>,
}

impl Consumidor {
    fn conectar(d: &Demonio) -> (Consumidor, Instant) {
        let fin = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(s) = UnixStream::connect(d.socket()) {
                let t_conexion = Instant::now();
                let mut lector = s.try_clone().unwrap();
                let mut escritor = s.try_clone().unwrap();
                let por_panel: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<u32, Vec<u8>>>> = Default::default();
                let relevo_visto: std::sync::Arc<std::sync::Mutex<Option<Instant>>> = Default::default();
                let primeros: std::sync::Arc<Mutex<std::collections::HashMap<u32, usize>>> = Default::default();
                let pr = primeros.clone();
                let parar: std::sync::Arc<std::sync::atomic::AtomicBool> = Default::default();
                let (pp, rv, pa) = (por_panel.clone(), relevo_visto.clone(), parar.clone());
                let (tx, rx) = channel::<bool>();
                let hilo = std::thread::spawn(move || {
                    let mut primera = true;
                    while let Ok(Some(t)) = leer(&mut lector) {
                        if primera {
                            primera = false;
                            let rechazada = t.tipo == Tipo::Datos && t.panel == 0;
                            let _ = tx.send(!rechazada);
                            if rechazada {
                                return; // rechazada: ya hay otra ventana
                            }
                        }
                        match t.tipo {
                            Tipo::Datos if t.panel != 0 => {
                                let n = t.carga.len() as u32;
                                pr.lock().unwrap().entry(t.panel).or_insert(t.carga.len());
                                pp.lock().unwrap().entry(t.panel).or_default().extend_from_slice(&t.carga);
                                let _ = escribir(&mut escritor, &Trama { tipo: Tipo::Credito, panel: t.panel, carga: n.to_le_bytes().to_vec() });
                            }
                            Tipo::Relevo => {
                                *rv.lock().unwrap() = Some(Instant::now());
                                let _ = escribir(&mut escritor, &Trama { tipo: Tipo::RelevoListo, panel: 0, carga: Vec::new() });
                            }
                            _ => {}
                        }
                        if pa.load(std::sync::atomic::Ordering::SeqCst) {
                            break;
                        }
                    }
                });
                if rx.recv_timeout(Duration::from_secs(3)) == Ok(true) {
                    return (Consumidor { primeros, por_panel, relevo_visto, fin: parar, hilo: Some(hilo) }, t_conexion);
                }
            }
            assert!(Instant::now() < fin, "no se pudo conectar");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    fn texto(&self, panel: u32) -> Vec<u8> {
        self.por_panel.lock().unwrap().get(&panel).cloned().unwrap_or_default()
    }
}

impl Drop for Consumidor {
    fn drop(&mut self) {
        self.fin.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = self.hilo.take();
    }
}

/// Los números enteros de una salida de líneas (la primera línea puede estar cortada: se descarta si `descartar_primera`).
fn numeros(b: &[u8], descartar_primera: bool) -> Vec<u64> {
    let t = String::from_utf8_lossy(b);
    let mut l = t.split(['\r', '\n']).filter(|l| !l.is_empty());
    if descartar_primera {
        l.next();
    }
    l.filter_map(|l| l.trim().parse().ok()).collect()
}

/// Memoria residente (kB) de un proceso.
fn rss_kb(pid: u32) -> u64 {
    let s = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    s.lines().find_map(|l| l.strip_prefix("VmRSS:")).and_then(|v| v.split_whitespace().next()?.parse().ok()).unwrap_or(0)
}

#[test]
fn relevo_con_tres_paneles_escribiendo_no_pierde_bytes_y_corta_poco() {
    let d = Demonio::arrancar();
    let mut v = Ventana::conectar(&d);
    // Tres paneles que escriben sin parar números consecutivos, uno por línea.
    let bucle = "i=0; while :; do echo $i; i=$((i+1)); done";
    let ids: Vec<u32> = (0..3).map(|_| v.abrir(&["sh", "-c", bucle])).collect();
    drop(v);
    std::thread::sleep(Duration::from_millis(1300));
    let (antes, _) = Consumidor::conectar(&d);
    std::thread::sleep(Duration::from_millis(1500));
    let rss_antes = rss_kb(d.pid());
    // `dakd relevar` en otro hilo; la ventana, como la real, se reconecta por su cuenta en cuanto recibe el aviso.
    let relevo = {
        let (dir, puerto) = (d.dir.clone(), d.puerto);
        std::thread::spawn(move || {
            let d2 = std::mem::ManuallyDrop::new(Demonio { hijo: Command::new("true").spawn().unwrap(), puerto, dir, env_extra: Vec::new() });
            d2.relevar()
        })
    };
    let t = Instant::now();
    let t_aviso = loop {
        if let Some(t) = *antes.relevo_visto.lock().unwrap() {
            break t;
        }
        assert!(t.elapsed() < Duration::from_secs(10), "la ventana no recibió Relevo");
        std::thread::sleep(Duration::from_millis(1));
    };
    // Corte medido desde la ventana: del aviso de relevo a la reconexión que ya recibe datos.
    let (despues, t_conectada) = Consumidor::conectar(&d);
    let corte_ventana = t_conectada.duration_since(t_aviso);
    let o = relevo.join().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let salida = String::from_utf8_lossy(&o.stdout).into_owned();
    let rss_despues = rss_kb(d.pid());
    std::thread::sleep(Duration::from_millis(1500));
    let log = std::fs::read_to_string(d.dir.join("estado/dakd.log")).unwrap_or_default();
    let listo_ms = log.lines().find_map(|l| l.split("volcado listo en ").nth(1)?.split(' ').next()?.parse::<u64>().ok()).unwrap_or(0);
    eprintln!("MEDIDA volcado_listo_ms={listo_ms}");
    eprintln!("MEDIDA corte_ventana_ms={} rss_kb_antes={rss_antes} rss_kb_despues={rss_despues} cliente=«{}»", corte_ventana.as_millis(), salida.trim());
    assert!(rss_despues < rss_antes * 2 + 4096, "la memoria se disparó con el relevo: {rss_antes} -> {rss_despues} kB");
    // El corte es, casi entero, lo que tarda el demonio viejo en estar listo (`volcado_listo_ms`: acuse, volcado y, sobre todo, lanzar
    // el binario nuevo con `--comprobar-relevo`: un ejecutable de depuración de 38 MB, a ratos 100 a 400 ms con la máquina
    // ocupada por otras compilaciones). En compilaciones de uso y sin carga son decenas de ms. Con el umbral en 900 ms (el acuse
    // espera 1 s como mucho) la prueba sigue cazando lo que importa: una espera fija de acuse, de escritor o de cerrojo.
    assert!(corte_ventana < Duration::from_millis(900), "el corte fue de {corte_ventana:?} (el demonio viejo tardó {listo_ms} ms en estar listo)");
    for &id in &ids {
        // La primera línea de cada lado puede venir cortada por el anillo (se descarta).
        let a = numeros(&antes.texto(id), true);
        let b = numeros(&despues.texto(id), true);
        assert!(a.len() > 500 && b.len() > 500, "panel {id}: {} y {} líneas", a.len(), b.len());
        // Sin huecos: lo que llegó antes del corte y lo que llega después (el anillo y lo nuevo) se enlazan.
        let ultimo_a = *a.last().unwrap();
        // El redibujado es el anillo (256 KB): si la ventana iba tan retrasada que lo pendiente de enviar y lo que había
        // en el aire pasaban de 256 KB, lo más antiguo ya no existe (límite del anillo, no del relevo). Con un anillo
        // que no estaba lleno, no puede haber hueco.
        let anillo_lleno = despues.primeros.lock().unwrap().get(&id).is_some_and(|&n| n >= 256 * 1024);
        assert!(b[0] <= ultimo_a + 1 || anillo_lleno, "panel {id}: se perdieron bytes en el corte (antes llegó hasta {ultimo_a}, después empieza en {})", b[0]);
        assert!(b.windows(2).all(|w| w[1] == w[0] + 1), "panel {id}: hay huecos en la salida de después del relevo");
        assert!(a.windows(2).all(|w| w[1] == w[0] + 1), "panel {id}: hay huecos en la salida de antes");
        assert!(*b.last().unwrap() > ultimo_a, "panel {id}: no avanzó tras el relevo");
    }
}

// ---------------------------------------------------------------------------------------------------------
// scripts/instalar.sh
// ---------------------------------------------------------------------------------------------------------

/// ÚNICO camino para lanzar `instalar.sh` en las pruebas: entorno limpio, `DAK_PRUEBA=1` (el script se niega a escribir fuera de
/// /tmp) y TODAS las rutas (HOME, DAK_BIN, XDG_RUNTIME_DIR, DAK_WIN_DESTINO) dentro de `dir`. Nunca hereda el entorno real.
fn instalador(dir: &Path, origen: &Path, destino: &Path) -> Command {
    let mut c = Command::new("bash");
    c.arg(instalar_sh())
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap())
        .env("DAK_PRUEBA", "1")
        .env("HOME", dir)
        .env("XDG_RUNTIME_DIR", dir.join("run"))
        .env("DAK_ESTADO_DIR", dir.join("estado"))
        .env("DAK_BIN", destino)
        .env("DAK_BIN_ORIGEN", origen)
        .env("DAK_WIN_DESTINO", dir.join("win"))
        .env("DAK_SIN_COMPILAR", "1")
        .env("DAK_SIN_WIN", "1");
    c
}

fn instalar_sh() -> String {
    std::env::var("DAK_INSTALAR_SH").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/instalar.sh").to_string())
}

/// Ejecuta `cuerpo` en un bash que ha cargado las funciones de instalar.sh (sin instalar nada).
fn con_funciones(cuerpo: &str, entorno: impl FnOnce(&mut Command)) -> std::process::Output {
    let mut c = Command::new("bash");
    c.arg("-c").arg(format!("source '{}'; {cuerpo}", instalar_sh()));
    entorno(&mut c);
    c.output().unwrap()
}

fn contenido(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

#[test]
fn exe_en_uso_se_aparta_con_nombre_unico() {
    let dir = dir_unico();
    let win = dir.join("win");
    std::fs::create_dir_all(&win).unwrap();
    std::fs::write(win.join("dak-win.exe"), "exe viejo").unwrap();
    std::fs::write(win.join("dak-win.exe.viejo-1"), "apartado antes y aun en uso").unwrap();
    std::fs::write(dir.join("nuevo.exe"), "exe nuevo").unwrap();
    // Windows: el `rm` de un exe en uso falla, y el `mv` encima del exe en marcha falla la primera vez.
    let cuerpo = format!(
        "rm() {{ for a in \"$@\"; do case \"$a\" in *viejo-1) return 1;; esac; done; command rm \"$@\"; }}; \
         mv() {{ if [ \"$*\" = \"-f {w}/dak-win.exe.nuevo {w}/dak-win.exe\" ] && [ ! -e {d}/ya ]; then touch {d}/ya; return 1; fi; command mv \"$@\"; }}; \
         instalar_exe_win {d}/nuevo.exe {w}",
        w = win.display(),
        d = dir.display()
    );
    let o = con_funciones(&cuerpo, |_| {});
    let salida = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{salida}");
    assert_eq!(contenido(&win.join("dak-win.exe")), "exe nuevo", "{salida}");
    assert_eq!(contenido(&win.join("dak-win.exe.viejo-2")), "exe viejo", "el exe en uso debe apartarse con un nombre nuevo: {salida}");
    assert_eq!(contenido(&win.join("dak-win.exe.viejo-1")), "apartado antes y aun en uso", "el que sigue en uso no se toca");
    assert!(salida.contains("viejo-2") && salida.contains("sigue en uso"), "{salida}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn los_exes_viejos_que_ya_no_estan_en_uso_se_borran() {
    let dir = dir_unico();
    let win = dir.join("win");
    std::fs::create_dir_all(&win).unwrap();
    for f in ["dak-win.exe", "dak-win.exe.viejo", "dak-win.exe.viejo-1", "dak-win.exe.viejo-7"] {
        std::fs::write(win.join(f), f).unwrap();
    }
    std::fs::write(dir.join("nuevo.exe"), "exe nuevo").unwrap();
    let o = con_funciones(&format!("instalar_exe_win {d}/nuevo.exe {d}/win", d = dir.display()), |_| {});
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(contenido(&win.join("dak-win.exe")), "exe nuevo");
    for f in ["dak-win.exe.viejo", "dak-win.exe.viejo-1", "dak-win.exe.viejo-7"] {
        assert!(!win.join(f).exists(), "{f} debía borrarse");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

impl Demonio {
    /// `HOME` con una configuración que apunta al puerto de este demonio (`dakd relevar` sin flags la lee).
    fn config_de_usuario(&self) {
        std::fs::create_dir_all(self.dir.join(".config/dak")).unwrap();
        std::fs::write(self.dir.join(".config/dak/config.toml"), format!("puerto = {}\n[espacios]\nlistar = [\"true\"]\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n", self.puerto)).unwrap();
    }
}

#[test]
fn instalar_relevo_actualiza_sin_cerrar_sesiones() {
    let d = Demonio::arrancar();
    d.config_de_usuario();
    let mut v = Ventana::conectar(&d);
    let (id, pid) = abrir_cat(&mut v);
    v.escribir(id, "antes\n");
    assert!(v.datos(id, "antes", Duration::from_secs(10)).contains("antes"));
    let (pid_demonio, inodo) = (d.pid(), d.inodo_exe());
    // El «origen» de la instalación: dak, dakd y dak-statusline (aquí, tres copias del dakd de la compilación).
    let origen = d.dir.join("origen");
    std::fs::create_dir_all(&origen).unwrap();
    for b in ["dak", "dakd", "dak-statusline"] {
        std::fs::copy(env!("CARGO_BIN_EXE_dakd"), origen.join(b)).unwrap();
        // Una compilación distinta de la que corre (un byte al final no impide ejecutarlo).
        std::fs::OpenOptions::new().append(true).open(origen.join(b)).unwrap().write_all(b"\0").unwrap();
    }
    let mut c = instalador(&d.dir, &origen, &(d.dir.join("bin")));
    d.entorno(&mut c);
    let o = c.output().unwrap();
    let salida = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{salida}");
    assert!(salida.contains("demonio actualizado sin cerrar sesiones"), "{salida}");
    // Se comprobó que el demonio corre la compilación recién instalada, no solo que contestó.
    let id_nuevo = String::from_utf8(Command::new(d.dir.join("bin/dakd")).arg("--compilacion").output().unwrap().stdout).unwrap();
    assert!(salida.contains(&format!("compilación {}", id_nuevo.trim())), "{salida}");
    assert_eq!(http_json(d.puerto, "/compilacion")["compilacion"].as_str(), Some(id_nuevo.trim()));
    // Mismo proceso, binario nuevo, sesión intacta.
    assert_eq!(salud(d.puerto).unwrap()["pid"], pid_demonio);
    assert_eq!(salud(d.puerto).unwrap()["relevos"], 1);
    assert_ne!(d.inodo_exe(), inodo);
    assert!(existe_proceso(pid));
    let mut v2 = Ventana::conectar(&d);
    v2.escribir(id, "despues\n");
    assert!(v2.datos(id, "despues", Duration::from_secs(10)).contains("despues"));
}

/// Un «demonio antiguo»: contesta `/salud` sin la señal de relevo y anota todo lo que le piden.
fn demonio_antiguo() -> (u16, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let puerto = l.local_addr().unwrap().port();
    let pedidos: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let p = pedidos.clone();
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let mut c = c;
            let mut b = [0u8; 1024];
            let n = std::io::Read::read(&mut c, &mut b).unwrap_or(0);
            p.lock().unwrap().push(String::from_utf8_lossy(&b[..n]).lines().next().unwrap_or("").to_string());
            let cuerpo = r#"{"version":"0.0.1","pid":4242,"ventana":false}"#;
            let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{cuerpo}", cuerpo.len());
        }
    });
    (puerto, pedidos)
}

#[test]
fn instalar_con_demonio_antiguo_no_lo_toca_y_avisa() {
    let (puerto, pedidos) = demonio_antiguo();
    let dir = dir_unico();
    std::fs::create_dir_all(dir.join(".config/dak")).unwrap();
    std::fs::write(dir.join(".config/dak/config.toml"), format!("puerto = {puerto}\n")).unwrap();
    let origen = dir.join("origen");
    std::fs::create_dir_all(&origen).unwrap();
    for b in ["dak", "dakd", "dak-statusline"] {
        std::fs::copy(env!("CARGO_BIN_EXE_dakd"), origen.join(b)).unwrap();
    }
    let o = instalador(&dir, &origen, &dir.join("bin")).env("DAK_PUERTO_PRUEBA", puerto.to_string()).output().unwrap();
    let salida = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    // Sale con un código propio (3) solo por ese paso, y habiendo instalado todo lo demás.
    assert_eq!(o.status.code(), Some(3), "{salida}");
    assert!(salida.contains("hay que reiniciar el demonio una vez (cierra las sesiones)"), "{salida}");
    for b in ["dak", "dakd", "dak-statusline"] {
        assert!(dir.join("bin").join(b).is_file(), "{b} no se instaló");
    }
    assert!(dir.join(".local/share/dak/dak.bash").is_file(), "la integración de shell no se instaló");
    // No se le pidió nada más que su salud: no se le mató ni se le dio órdenes.
    assert!(pedidos.lock().unwrap().iter().all(|p| p.starts_with("GET /salud")), "{:?}", pedidos.lock().unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn instalar_sin_demonio_no_falla() {
    let dir = dir_unico();
    std::fs::create_dir_all(dir.join(".config/dak")).unwrap();
    std::fs::write(dir.join(".config/dak/config.toml"), format!("puerto = {}\n", puerto_libre())).unwrap();
    let o = con_funciones(&format!("relevar_demonio '{}'", env!("CARGO_BIN_EXE_dakd")), |c| {
        c.env("HOME", &dir).env("XDG_RUNTIME_DIR", dir.join("run")).env("DAK_ESTADO_DIR", dir.join("estado"));
    });
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(String::from_utf8_lossy(&o.stdout).contains("no hay demonio en marcha"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Hijos directos de `padre` (de todos sus hilos).
fn hijos_de(padre: i32) -> Vec<i32> {
    let mut v = Vec::new();
    for t in std::fs::read_dir(format!("/proc/{padre}/task")).into_iter().flatten().flatten() {
        let texto = std::fs::read_to_string(t.path().join("children")).unwrap_or_default();
        v.extend(texto.split_whitespace().filter_map(|p| p.parse::<i32>().ok()));
    }
    v
}

/// Hijos zombi (estado Z) del proceso `padre`.
fn zombis_de(padre: i32) -> Vec<i32> {
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|e| {
            let pid: i32 = e.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            let mut campos = stat.rsplit_once(") ")?.1.split(' ');
            let (estado, pp) = (campos.next()?, campos.next()?.parse::<i32>().ok()?);
            (pp == padre && estado == "Z").then_some(pid)
        })
        .collect()
}

#[test]
fn sin_zombis_de_sondeos_tras_relevo() {
    // Un sondeo (hijo que no es un panel) que sigue en marcha durante el relevo termina cuando su `wait` ya no
    // existe: sin segador, quedaría como zombi bajo el demonio para siempre.
    let d = Demonio::arrancar_con_config("[sondeo]\nagentes_s = 1\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"sh\", \"-c\", \"sleep 3\"]\n[espacios]\nlistar = [\"true\"]\n");
    std::thread::sleep(Duration::from_millis(700)); // el primer sondeo (sleep 3) está en marcha
    // Premisa: el sondeo es hijo del demonio (si no, la prueba no probaría nada).
    let en_marcha = hijos_de(d.pid() as i32);
    assert!(!en_marcha.is_empty(), "el sondeo en marcha debía ser hijo del demonio");
    relevo_ok(&d);
    // Los sondeos de antes del relevo terminan (el zombi aparece a los ~2,3 s) y el segador los recoge: ya no existen.
    let t = Instant::now();
    while en_marcha.iter().any(|p| std::fs::metadata(format!("/proc/{p}")).is_ok()) && t.elapsed() < Duration::from_secs(8) {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(en_marcha.iter().all(|p| std::fs::metadata(format!("/proc/{p}")).is_err()), "el sondeo {en_marcha:?} quedó sin recoger");
    assert_eq!(zombis_de(d.pid() as i32), Vec::<i32>::new(), "quedan zombis bajo el demonio tras el relevo");
}


// ---------------------------------------------------------------------------------------------------------
// Casos límite: escritura en vuelo, vuelta atrás, acuse de la ventana, descriptores y señales
// ---------------------------------------------------------------------------------------------------------

/// Líneas numeradas «000000\n» (7 bytes cada una).
fn lineas_numeradas(desde: u32, hasta: u32) -> String {
    (desde..hasta).map(|i| format!("{i:06}\n")).collect()
}

fn numeros_de_lineas(texto: &str) -> Vec<u32> {
    texto.split(['\r', '\n']).filter(|l| !l.is_empty()).filter_map(|l| l.trim().parse().ok()).collect()
}

#[test]
fn relevo_no_pierde_la_escritura_en_vuelo() {
    let d = Demonio::arrancar();
    let mut v = Ventana::conectar(&d);
    // El hijo no lee durante 3 s: el PTY (4 KB) se llena y el escritor queda a media escritura de un trozo.
    let id = v.abrir(&["sh", "-c", "stty raw -echo; sleep 3; exec cat"]);
    std::thread::sleep(Duration::from_millis(500));
    v.escribir(id, &lineas_numeradas(0, 3000));
    std::thread::sleep(Duration::from_millis(700));
    relevo_ok(&d);
    let v2 = Ventana::conectar(&d);
    let texto = v2.datos(id, "002999\n", Duration::from_secs(25));
    let n = numeros_de_lineas(&texto);
    assert_eq!(n.len(), 3000, "llegaron {} de 3000 líneas (primera {:?}, última {:?})", n.len(), n.first(), n.last());
    assert!(n.iter().copied().eq(0..3000), "faltan, sobran o están desordenadas");
}

/// Estado del demonio para los mensajes de fallo: cola del registro y estado de sus hilos.
fn diagnostico(d: &Demonio) -> String {
    let log = std::fs::read_to_string(d.dir.join("estado/dakd.log")).unwrap_or_default();
    let cola: Vec<&str> = log.lines().filter(|l| !l.contains("EOF while parsing")).rev().take(12).collect();
    let t = Instant::now();
    let salud_larga = crate::salud_con_plazo(d.puerto);
    let mut hilos = Vec::new();
    for e in std::fs::read_dir(format!("/proc/{}/task", d.pid())).into_iter().flatten().flatten() {
        let w = std::fs::read_to_string(e.path().join("wchan")).unwrap_or_default();
        let n = std::fs::read_to_string(e.path().join("comm")).unwrap_or_default();
        hilos.push(format!("{}:{}", n.trim(), w.trim()));
    }
    format!("log: {cola:#?}\nsalud (plazo largo, {:?}): {salud_larga:?}\nhilos: {hilos:?}\nexe: {:?}", t.elapsed(), std::fs::read_link(format!("/proc/{}/exe", d.pid())))
}

/// El «binario nuevo» falla al arrancar por el gancho `var` (solo compilaciones de depuración): el demonio debe volver al
/// anterior, con los 3 hijos vivos y respondiendo.
fn comprobar_vuelta_atras(var: &str) {
    let d = Demonio::arrancar();
    let mut v = Ventana::conectar(&d);
    let paneles: Vec<(u32, i32)> = (0..3).map(|_| abrir_cat(&mut v)).collect();
    for (id, _) in &paneles {
        v.escribir(*id, "antes\n");
        assert!(v.datos(*id, "antes", Duration::from_secs(10)).contains("antes"));
    }
    drop(v);
    std::thread::sleep(Duration::from_millis(1200));
    let (pid_demonio, inodo) = (d.pid(), d.inodo_exe());
    d.instalar_contenido(format!("#!/bin/sh\nexport {var}=1\nexec \"$DAK_REAL\" \"$@\"\n").as_bytes(), 0o755);
    let o = d.relevar();
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(!o.status.success(), "{var}: el relevo debía fallar: {err}");
    assert!(err.contains("devuelto al anterior"), "{var}: {err}");
    // El demonio anterior sigue (mismo proceso, mismo binario) y los 3 hijos siguen vivos y respondiendo.
    let s = salud(d.puerto).unwrap_or_else(|| panic!("{var}: el demonio no contesta tras la vuelta atrás"));
    assert_eq!((s["pid"].as_u64(), s["relevos"].as_u64()), (Some(pid_demonio as u64), Some(0)), "{var}: {s}");
    assert!(s["devuelto"]["motivo"].is_string(), "{s}");
    assert_eq!(d.inodo_exe(), inodo, "{var}: debía volver a ejecutarse el binario anterior");
    for (_, pid) in &paneles {
        assert!(existe_proceso(*pid), "{var}: el hijo {pid} murió");
        assert_eq!(ppid(*pid), Some(pid_demonio as i32));
    }
    let mut v = Ventana::conectar(&d);
    for (id, _) in &paneles {
        assert!(v.lista.iter().any(|p| p.panel == *id && p.vivo), "{:?}", v.lista);
        v.escribir(*id, "despues\n");
        assert!(v.datos(*id, "despues", Duration::from_secs(10)).contains("despues"), "{var}: el panel {id} no responde");
    }
    let log = std::fs::read_to_string(d.dir.join("estado/dakd.log")).unwrap();
    assert!(log.contains("devuelto al anterior"), "{log}");
    // Y un relevo bueno posterior funciona.
    d.reemplazar_binario(Path::new(env!("CARGO_BIN_EXE_dakd")));
    relevo_ok(&d);
    assert_eq!(salud(d.puerto).unwrap()["relevos"], 1);
}

#[test]
fn relevo_con_panico_al_heredar_vuelve_al_anterior() {
    comprobar_vuelta_atras("DAKD_PRUEBA_PANICO_AL_HEREDAR");
}

#[test]
fn relevo_con_panico_tras_decodificar_el_volcado_vuelve_al_anterior() {
    // Antes, decodificar el volcado corría en el hilo principal, fuera de la zona protegida.
    comprobar_vuelta_atras("DAKD_PRUEBA_PANICO_TRAS_DECODIFICAR");
}

#[test]
fn relevo_con_abort_al_heredar_paneles_vuelve_al_anterior() {
    // `abort()` mata el proceso entero: solo lo salva el manejador de señales armado durante el arranque.
    comprobar_vuelta_atras("DAKD_PRUEBA_ABORT_AL_HEREDAR");
}

#[test]
fn relevo_con_desbordamiento_de_pila_al_heredar_vuelve_al_anterior() {
    comprobar_vuelta_atras("DAKD_PRUEBA_DESBORDE_AL_HEREDAR");
}

#[test]
fn cinco_vueltas_atras_no_dejan_zombis_de_los_sondeos_del_intento_fallido() {
    // Cada intento fallido lanza sondeos (aquí, `sleep 1.2` cada segundo) y se reemplaza por el demonio anterior mientras
    // siguen en marcha: sus hijos pasan a ser del anterior, que debe recogerlos aunque no sean de paneles ni sondeos suyos.
    let cfg = "[sondeo]\nagentes_s = 1\n[espacios]\nlistar = [\"true\"]\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"sh\", \"-c\", \"sleep 1.2\"]\n";
    let d = Demonio::arrancar_con_config(&cfg);
    let mut v = Ventana::conectar(&d);
    let (_, pid_panel) = abrir_cat(&mut v);
    drop(v);
    for vuelta in 0..5 {
        d.instalar_contenido(b"#!/bin/sh\nexport DAKD_PRUEBA_PANICO_TRAS_SONDEOS=1\nexec \"$DAK_REAL\" \"$@\"\n", 0o755);
        let o = d.relevar();
        assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("devuelto al anterior"), "vuelta {vuelta}: {}\n{}", String::from_utf8_lossy(&o.stderr), diagnostico(&d));
        std::thread::sleep(Duration::from_millis(200));
    }
    // Margen para que terminen los sondeos huérfanos y el demonio los recoja.
    let t = Instant::now();
    while !zombis_de(d.pid() as i32).is_empty() && t.elapsed() < Duration::from_secs(8) {
        std::thread::sleep(Duration::from_millis(100));
    }
    // Un zombi de un sondeo propio dura lo que tarde su hilo en hacer `try_wait` (cada 10 ms, más con la máquina cargada):
    // solo cuenta el que sigue siéndolo tras un rato.
    let antes = zombis_de(d.pid() as i32);
    std::thread::sleep(Duration::from_millis(1500));
    let zombis: Vec<i32> = zombis_de(d.pid() as i32).into_iter().filter(|p| antes.contains(p)).collect();
    assert!(zombis.is_empty(), "quedan zombis bajo el demonio tras las vueltas atrás: {zombis:?}");
    assert!(existe_proceso(pid_panel));
}

// --- Ventana de prueba con el puente real y el emisor por secuencia de la ventana real ---

use std::sync::{Arc, Mutex};

struct EstadoPuente {
    stdin: Option<std::process::ChildStdin>,
    emisor: dak_trama::secuencia::Emisor,
    /// Lo que no es `Datos` (abrir paneles...) y se envió sin conexión.
    otras: Vec<Trama>,
    /// Salida de cada panel desde la última (re)conexión (como la ventana real, que limpia al reenganchar).
    salida: std::collections::HashMap<u32, Vec<u8>>,
    abierto: Option<u32>,
    relevos_vistos: u32,
    reconexiones: u32,
    entradas_vistas: u32,
    /// Conexiones de las que ya llegó la primera trama (con o sin saludo del demonio).
    conexiones_listas: u32,
    /// Lo último que dijo el demonio en el panel 0 (errores, rechazos) y cuántas tramas llevó esta conexión.
    panel0: Option<String>,
    tramas: u64,
}

/// Una ventana que habla con el demonio por `dakd puente` (como la real por `wsl.exe`) y usa el MISMO `Emisor` que la
/// ventana real: entrega por secuencia con reenvío. `lenta`: duerme 2 ms por cada 4 KB que lee (salida fuerte, ventana
/// que no da abasto). `acusar`: obedece el aviso de relevo (pausa y acuse); sin él, el relevo ni se entera.
struct VentanaPuente {
    pid: u32,
    dir: PathBuf,
    e: Arc<Mutex<EstadoPuente>>,
    parar: Arc<std::sync::atomic::AtomicBool>,
}

fn escribir_todas(g: &mut EstadoPuente, tramas: Vec<Trama>) {
    for t in tramas {
        if let Some(w) = g.stdin.as_mut() {
            if escribir(w, &t).is_err() {
                g.stdin = None;
                g.emisor.desconectar();
            }
        }
    }
}

impl VentanaPuente {
    fn lanzar_puente(d: &Demonio) -> Child {
        let mut c = Command::new(env!("CARGO_BIN_EXE_dakd"));
        d.entorno(&mut c);
        c.arg("puente").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap()
    }
    fn conectar(d: &Demonio) -> VentanaPuente {
        VentanaPuente::conectar_con(d, false, true)
    }
    fn conectar_con(d: &Demonio, lenta: bool, acusar: bool) -> VentanaPuente {
        let v = VentanaPuente::arrancar(d, lenta, acusar);
        let fin = Instant::now() + Duration::from_secs(10);
        while v.e.lock().unwrap().entradas_vistas == 0 {
            assert!(Instant::now() < fin, "el puente no conectó o el demonio no saludó");
            std::thread::sleep(Duration::from_millis(10));
        }
        v
    }
    /// Lanza la ventana (hilos y puente) sin esperar nada.
    fn arrancar(d: &Demonio, lenta: bool, acusar: bool) -> VentanaPuente {
        VentanaPuente::arrancar_con_hola(d, lenta, acusar, 0)
    }
    /// Como `arrancar`; con `hola_tarde_ms` > 0 el saludo de las conexiones pares (0, 2, 4...) sale tan tarde que el demonio
    /// (que espera 300 ms en las pruebas) ya la trató como ventana antigua: esas conexiones van en modo «antiguo».
    fn arrancar_con_hola(d: &Demonio, lenta: bool, acusar: bool, hola_tarde_ms: u64) -> VentanaPuente {
        let e = Arc::new(Mutex::new(EstadoPuente { stdin: None, emisor: Default::default(), otras: Vec::new(), salida: Default::default(), abierto: None, relevos_vistos: 0, reconexiones: 0, entradas_vistas: 0, conexiones_listas: 0, panel0: None, tramas: 0 }));
        let parar: Arc<std::sync::atomic::AtomicBool> = Default::default();
        let (e2, p2) = (e.clone(), parar.clone());
        // Un `Demonio` prestado: su `Drop` borraría el directorio del verdadero.
        let d2 = std::mem::ManuallyDrop::new(Demonio { hijo: Command::new("true").spawn().unwrap(), puerto: d.puerto, dir: d.dir.clone(), env_extra: Vec::new() });
        // Reloj del emisor (saludo vencido, pausa sin resolver).
        let (e3, p3) = (e.clone(), parar.clone());
        std::thread::spawn(move || {
            while !p3.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(20));
                let mut g = e3.lock().unwrap();
                let r = g.emisor.tick(Instant::now());
                escribir_todas(&mut g, r);
            }
        });
        std::thread::spawn(move || {
            let mut primera = true;
            let mut n_conexion = 0u32;
            while !p2.load(std::sync::atomic::Ordering::SeqCst) {
                let mut hijo = VentanaPuente::lanzar_puente(&d2);
                let mut salida = hijo.stdout.take().unwrap();
                let stdin = hijo.stdin.take().unwrap();
                // Como la ventana real: al enlazar el puente sale el saludo (sin esperar nada del demonio) y la entrada no se
                // envía hasta la PRIMERA trama del demonio.
                let hola = {
                    let mut g = e2.lock().unwrap();
                    g.salida.clear(); // la ventana limpia sus paneles antes del redibujado
                    g.stdin = Some(stdin_de(&stdin));
                    if !primera {
                        g.reconexiones += 1;
                    }
                    primera = false;
                    let hola = g.emisor.conectar(Instant::now());
                    let otras = std::mem::take(&mut g.otras);
                    (hola, otras)
                };
                if hola_tarde_ms > 0 && n_conexion % 2 == 0 {
                    std::thread::sleep(Duration::from_millis(hola_tarde_ms));
                }
                n_conexion += 1;
                {
                    let mut g = e2.lock().unwrap();
                    escribir_todas(&mut g, hola.0);
                    escribir_todas(&mut g, hola.1);
                }
                let mut primera_trama = true;
                loop {
                    match leer(&mut salida) {
                        Ok(Some(t)) => {
                            let mut g = e2.lock().unwrap();
                            let n_carga = t.carga.len() as u32;
                            g.tramas += 1;
                            if t.tipo == Tipo::Datos && t.panel == 0 {
                                g.panel0 = Some(String::from_utf8_lossy(&t.carga).into_owned());
                            }
                            let primera_ya = primera_trama;
                            if primera_trama {
                                primera_trama = false;
                                let info = (t.tipo == Tipo::Entrada).then(|| serde_json::from_slice::<dak_trama::InfoEntrada>(&t.carga).unwrap());
                                if info.is_some() {
                                    g.entradas_vistas += 1; // el saludo de esta conexión (las demás son confirmaciones)
                                }
                                g.conexiones_listas += 1;
                                let r = g.emisor.primera_trama(info.as_ref());
                                escribir_todas(&mut g, r);
                            }
                            match t.tipo {
                                Tipo::Datos if t.panel != 0 => g.salida.entry(t.panel).or_default().extend(t.carga.clone()),
                                Tipo::Abrir if t.panel != 0 => g.abierto = Some(t.panel),
                                Tipo::Entrada if !primera_ya => {
                                    let info: dak_trama::InfoEntrada = serde_json::from_slice(&t.carga).unwrap();
                                    let r = g.emisor.saludo(&info, Instant::now());
                                    escribir_todas(&mut g, r);
                                }
                                Tipo::Relevo if acusar && t.carga.is_empty() => {
                                    g.relevos_vistos += 1;
                                    let r = g.emisor.pausar(Instant::now());
                                    escribir_todas(&mut g, r);
                                }
                                Tipo::Relevo if acusar => {
                                    let r = g.emisor.reanudar(Instant::now());
                                    escribir_todas(&mut g, r);
                                }
                                _ => {}
                            }
                            // El crédito que concede la ventana real.
                            if t.tipo == Tipo::Datos && t.panel != 0 {
                                let w = Trama { tipo: Tipo::Credito, panel: t.panel, carga: n_carga.to_le_bytes().to_vec() };
                                escribir_todas(&mut g, vec![w]);
                            }
                            drop(g);
                            if lenta {
                                // 2 ms por cada 4 KB leídos (proporcional a los bytes: una trama diminuta no cuesta 2 ms enteros).
                                std::thread::sleep(Duration::from_micros(n_carga as u64 * 2000 / 4096));
                            }
                        }
                        _ => break,
                    }
                }
                let mut g = e2.lock().unwrap();
                g.stdin = None;
                g.emisor.desconectar();
                drop(g);
                let _ = hijo.kill();
                let _ = hijo.wait();
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        VentanaPuente { pid: d.pid(), dir: d.dir.clone(), e, parar }
    }
    /// Envía una trama como la ventana: lo tecleado, por el emisor; lo demás, directo (o guardado sin conexión).
    fn enviar(&self, t: Trama) {
        let mut g = self.e.lock().unwrap();
        if t.tipo == Tipo::Datos {
            let r = g.emisor.teclear(t.panel, &t.carga, Instant::now());
            escribir_todas(&mut g, r);
        } else if g.stdin.is_some() {
            escribir_todas(&mut g, vec![t]);
        } else {
            g.otras.push(t);
        }
    }
    fn abrir(&self, argv: &[&str]) -> u32 {
        self.e.lock().unwrap().abierto = None;
        let p = PedidoAbrir { tam: Tamano { cols: 80, filas: 24 }, cwd: None, argv: Some(argv.iter().map(|s| s.to_string()).collect()), titulo: Some("t".into()), proyecto: None, solicitud: None, retomar: None };
        self.enviar(Trama { tipo: Tipo::Abrir, panel: 0, carga: serde_json::to_vec(&p).unwrap() });
        let fin = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(id) = self.e.lock().unwrap().abierto {
                return id;
            }
            if Instant::now() >= fin {
                let g = self.e.lock().unwrap();
                let log = std::fs::read_to_string(self.dir.join("estado/dakd.log")).unwrap_or_default();
                let cola: Vec<&str> = log.lines().rev().take(4).collect();
                let mut hilos = Vec::new();
                for e in std::fs::read_dir(format!("/proc/{}/task", self.pid)).into_iter().flatten().flatten() {
                    let n = std::fs::read_to_string(e.path().join("comm")).unwrap_or_default();
                    let w = std::fs::read_to_string(e.path().join("wchan")).unwrap_or_default();
                    let st = std::fs::read_to_string(e.path().join("stat")).unwrap_or_default();
                    hilos.push(format!("{}:{}:{}", n.trim(), w.trim(), st.split(' ').nth(2).unwrap_or("?")));
                }
                eprintln!("HILOS {hilos:?}");
                panic!("sin eco de Abrir (stdin {}, reconexiones {}, relevos {}, tramas {}, panel0 {:?}); log: {cola:#?}", g.stdin.is_some(), g.reconexiones, g.relevos_vistos, g.tramas, g.panel0);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    /// Espera a que la ventana haya vuelto a enganchar (y recibido el saludo) tras `n` relevos.
    fn esperar_saludos(&self, n: u32) {
        let fin = Instant::now() + Duration::from_secs(15);
        while self.e.lock().unwrap().entradas_vistas < n {
            assert!(Instant::now() < fin, "la ventana no volvió a enganchar tras el relevo");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for VentanaPuente {
    fn drop(&mut self) {
        self.parar.store(true, std::sync::atomic::Ordering::SeqCst);
        let mut g = self.e.lock().unwrap();
        g.stdin = None;
    }
}

/// El `ChildStdin` vive en el hilo lector; aquí se comparte un duplicado del descriptor para escribir desde las pruebas.
fn stdin_de(s: &std::process::ChildStdin) -> std::process::ChildStdin {
    use std::os::fd::AsFd;
    let fd = s.as_fd().try_clone_to_owned().unwrap();
    std::process::ChildStdin::from(fd)
}

/// Teclas numeradas («000000\n»...) a un panel `cat > archivo` mientras se releva a mitad del tecleo; devuelve las líneas
/// que acabaron en el archivo.
fn pasada_de_teclas(d: &Demonio, v: &VentanaPuente, n: u32, archivo: &Path, antes_del_relevo: Duration) -> Vec<u32> {
    let id = v.abrir(&["sh", "-c", &format!("stty raw -echo; exec cat > {}", archivo.display())]);
    std::thread::sleep(Duration::from_millis(200));
    let relevo = {
        let (dir, puerto) = (d.dir.clone(), d.puerto);
        std::thread::spawn(move || {
            std::thread::sleep(antes_del_relevo);
            let d2 = std::mem::ManuallyDrop::new(Demonio { hijo: Command::new("true").spawn().unwrap(), puerto, dir, env_extra: Vec::new() });
            let t = Instant::now();
            let o = d2.relevar();
            eprintln!("RELEVAR {:?} {}", t.elapsed(), String::from_utf8_lossy(&o.stderr).replace("\n", " "));
            o
        })
    };
    for i in 0..n {
        v.enviar(Trama { tipo: Tipo::Datos, panel: id, carga: format!("{i:06}\n").into_bytes() });
        std::thread::sleep(Duration::from_millis(1));
    }
    let o = relevo.join().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let fin = Instant::now() + Duration::from_secs(15);
    let ultimo = format!("{:06}\n", n - 1);
    loop {
        let t = std::fs::read_to_string(archivo).unwrap_or_default();
        if t.contains(&ultimo) || Instant::now() >= fin {
            // Margen para ver duplicados que llegaran después.
            std::thread::sleep(Duration::from_millis(150));
            return numeros_de_lineas(&std::fs::read_to_string(archivo).unwrap_or_default());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn teclas_en_vuelo_durante_el_relevo_no_se_pierden_con_el_puente_real() {
    let d = Demonio::arrancar();
    let v = VentanaPuente::conectar(&d);
    for pasada in 0..20 {
        v.esperar_saludos(pasada + 1);
        let archivo = d.dir.join(format!("teclas-{pasada}"));
        let n = pasada_de_teclas(&d, &v, 400, &archivo, Duration::from_millis(150));
        assert!(n.iter().copied().eq(0..400), "pasada {pasada}: pérdidas, duplicados o desorden; {} líneas", n.len());
    }
    assert!(v.e.lock().unwrap().relevos_vistos >= 20);
}

#[test]
fn con_la_ventana_lenta_y_salida_fuerte_las_teclas_no_se_pierden_aunque_el_aviso_no_llegue() {
    // La reproducción de la revisión: tres paneles con `yes` saturan la ventana (que duerme 2 ms cada 4 KB), el aviso de
    // relevo no sale a tiempo ni se acusa, y se teclea un panel `cat > archivo`. La entrega ya no depende del aviso.
    let d = Demonio::arrancar();
    let v = VentanaPuente::conectar_con(&d, true, false);
    for _ in 0..3 {
        v.abrir(&["yes"]);
    }
    for pasada in 0..20 {
        v.esperar_saludos(pasada + 1);
        let archivo = d.dir.join(format!("lenta-{pasada}"));
        let n = pasada_de_teclas(&d, &v, 300, &archivo, Duration::from_millis(100 + 13 * pasada as u64));
        assert!(n.iter().copied().eq(0..300), "pasada {pasada}: pérdidas, duplicados o desorden; {} líneas ({:?}...{:?})", n.len(), n.first(), n.last());
    }
    v.esperar_saludos(21);
    assert!(v.e.lock().unwrap().reconexiones >= 20, "debía reconectar tras cada relevo");
}

/// Los descriptores abiertos de un proceso con su `O_CLOEXEC`.
fn fds_con_cloexec(pid: u32) -> std::collections::BTreeMap<i32, bool> {
    let mut m = std::collections::BTreeMap::new();
    for e in std::fs::read_dir(format!("/proc/{pid}/fd")).unwrap().flatten() {
        let Some(fd) = e.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else { continue };
        let Ok(info) = std::fs::read_to_string(format!("/proc/{pid}/fdinfo/{fd}")) else { continue };
        let flags = info.lines().find_map(|l| l.strip_prefix("flags:")).and_then(|v| i64::from_str_radix(v.trim(), 8).ok()).unwrap_or(0);
        m.insert(fd, flags & 0o2000000 != 0);
    }
    m
}

fn sig_ign(pid: u32) -> u64 {
    let s = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    s.lines().find_map(|l| l.strip_prefix("SigIgn:")).and_then(|v| u64::from_str_radix(v.trim(), 16).ok()).unwrap()
}

#[test]
fn si_el_execve_falla_todo_queda_como_estaba() {
    // Gancho de prueba: el `execve` real recibe un descriptor que no existe y falla DESPUÉS de haber hecho todo el
    // resto (volcar, comprobar, quitar CLOEXEC...).
    let d = Demonio::arrancar_con("[espacios]\nlistar = [\"true\"]\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n", &[("DAKD_PRUEBA_EXEC_FALLA", "1")]);
    let mut v = Ventana::conectar(&d);
    let (id, pid) = abrir_cat(&mut v);
    let (antes_fds, antes_ign, pid_d) = (fds_con_cloexec(d.pid()), sig_ign(d.pid()), d.pid());
    assert!(antes_ign & 0x1000 != 0, "el demonio debía ignorar SIGPIPE de partida ({antes_ign:x})");
    assert!(antes_fds.values().any(|c| *c), "hay descriptores con CLOEXEC");
    let o = d.relevar();
    assert!(!o.status.success(), "el exec debía fallar");
    assert!(String::from_utf8_lossy(&o.stderr).contains("relevo"), "{}", String::from_utf8_lossy(&o.stderr));
    // La ventana que recibió el aviso de relevo recibe también su cancelación (si no, se quedaría esperando un corte).
    assert!(v.hasta(Duration::from_secs(3), |t| t.tipo == Tipo::Relevo && t.carga == dak_trama::RELEVO_CANCELADO).is_some(), "la ventana no recibió «Relevo cancelado»");
    // SIGPIPE sigue ignorada y cada descriptor que había vuelve a tener su CLOEXEC.
    assert_eq!(sig_ign(pid_d as u32) & 0x1000, 0x1000, "SIGPIPE quedó en su valor por defecto tras el exec fallido");
    let despues = fds_con_cloexec(pid_d as u32);
    for (fd, c) in &antes_fds {
        if let Some(ahora) = despues.get(fd) {
            assert_eq!(ahora, c, "el descriptor {fd} cambió su CLOEXEC ({c} -> {ahora})");
        }
    }
    // Sigue sirviendo: HTTP, ventana (ya conectada y una nueva) y el panel.
    assert_eq!(salud(d.puerto).unwrap()["pid"], pid_d);
    v.escribir(id, "sigue\n");
    assert!(v.datos(id, "sigue", Duration::from_secs(10)).contains("sigue"));
    drop(v);
    std::thread::sleep(Duration::from_millis(1200));
    let mut v2 = Ventana::conectar(&d);
    v2.escribir(id, "otra\n");
    assert!(v2.datos(id, "otra", Duration::from_secs(10)).contains("otra"));
    assert!(existe_proceso(pid));
    // Y la ventana que vio el aviso de relevo recibió también su cancelación.
}

fn sin_descriptores_heredados(texto: &str) -> bool {
    !["ptmx", "socket:", "memfd:", "anon_inode"].iter().any(|m| texto.contains(m))
}

#[test]
fn tras_un_relevo_los_hijos_nuevos_no_heredan_maestros_sockets_ni_el_memfd() {
    let dir_fuera = dir_unico();
    let archivo = dir_fuera.join("fds-sondeo");
    let cfg = format!(
        "[sondeo]\nagentes_s = 1\n[espacios]\nlistar = [\"true\"]\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"sh\", \"-c\", \"echo ==== >> {0}; ls -l /proc/self/fd >> {0}; true\"]\n",
        archivo.display()
    );
    let d = Demonio::arrancar_con_config(&cfg);
    let mut v = Ventana::conectar(&d);
    let _ = abrir_cat(&mut v); // un maestro de PTY abierto que no debe llegar a ningún hijo
    drop(v);
    std::thread::sleep(Duration::from_millis(1500));
    relevo_ok(&d);
    let hito = std::fs::metadata(&archivo).map(|m| m.len()).unwrap_or(0);
    // Un sondeo lanzado DESPUÉS del relevo.
    let t = Instant::now();
    while std::fs::metadata(&archivo).map(|m| m.len()).unwrap_or(0) < hito + 40 {
        assert!(t.elapsed() < Duration::from_secs(10), "el sondeo no volvió a correr");
        std::thread::sleep(Duration::from_millis(50));
    }
    let texto = std::fs::read_to_string(&archivo).unwrap();
    let nuevo = &texto[(hito as usize).min(texto.len())..];
    assert!(sin_descriptores_heredados(nuevo), "el hijo del sondeo heredó descriptores del demonio:\n{nuevo}");
    // Un panel nuevo (otro camino de lanzamiento).
    let mut v = Ventana::conectar(&d);
    let id = v.abrir(&["sh", "-c", "ls -l /proc/self/fd; sleep 1"]);
    let panel = v.datos(id, "total", Duration::from_secs(10));
    std::thread::sleep(Duration::from_millis(500));
    let panel = panel + &String::from_utf8_lossy(&v.datos_por(id, Duration::from_millis(500)));
    assert!(panel.contains("total"), "{panel}");
    assert!(sin_descriptores_heredados(&panel), "el hijo del panel heredó descriptores del demonio:\n{panel}");
    let _ = std::fs::remove_dir_all(&dir_fuera);
}

#[test]
fn modos_de_terminal_del_panel_se_reenvian_al_reenganchar_y_tras_un_relevo() {
    let d = Demonio::arrancar();
    let mut v = Ventana::conectar(&d);
    // El programa activa pegado entre corchetes y teclado de aplicación y después llena el anillo (256 KB), de modo
    // que las secuencias originales ya no están en el historial: solo las conoce el rastreador.
    let id = v.abrir(&["sh", "-c", "printf '\\033[?2004h\\033[?1h\\033='; head -c 400000 /dev/zero | tr '\\0' x; echo FIN; exec cat"]);
    // Sin ventana no hay contrapresión: el programa termina de escribir y su salida queda en el anillo.
    drop(v);
    std::thread::sleep(Duration::from_millis(2500));
    let esperado = b"\x1b[?1h\x1b[?2004h\x1b=";
    let v2 = Ventana::conectar(&d);
    let datos = v2.datos_por(id, Duration::from_millis(800));
    assert!(datos.ends_with(esperado), "tras el anillo debían ir los modos; terminó en {:?}", String::from_utf8_lossy(&datos[datos.len().saturating_sub(40)..]));
    drop(v2);
    std::thread::sleep(Duration::from_millis(1200));
    relevo_ok(&d);
    let vent3 = Ventana::conectar(&d);
    let datos = vent3.datos_por(id, Duration::from_millis(800));
    assert!(datos.ends_with(esperado), "tras un relevo debían seguir los modos; terminó en {:?}", String::from_utf8_lossy(&datos[datos.len().saturating_sub(40)..]));
}


fn http_json(puerto: u16, ruta: &str) -> serde_json::Value {
    serde_json::from_slice(&http_get(puerto, ruta).unwrap_or_else(|| panic!("sin respuesta de {ruta}"))).unwrap()
}

#[test]
fn instalar_dice_que_sigue_la_version_anterior_si_el_demonio_corre_desde_otra_ruta() {
    let d = Demonio::arrancar();
    d.config_de_usuario();
    let mut v = Ventana::conectar(&d);
    let (id, pid) = abrir_cat(&mut v);
    let (pid_demonio, antes) = (d.pid(), http_json(d.puerto, "/compilacion")["compilacion"].as_str().unwrap().to_string());
    // Se instala en OTRA carpeta (otra compilación) que la de la que corre el demonio: el relevo se hace, pero el
    // demonio se reemplaza por su propia ruta y sigue siendo la compilación vieja. Nada de éxito sin comprobar.
    let origen = d.dir.join("origen");
    let destino = d.dir.join("otra-ruta");
    std::fs::create_dir_all(&origen).unwrap();
    for b in ["dak", "dakd", "dak-statusline"] {
        std::fs::copy(env!("CARGO_BIN_EXE_dakd"), origen.join(b)).unwrap();
        std::fs::OpenOptions::new().append(true).open(origen.join(b)).unwrap().write_all(b"\0").unwrap();
    }
    let mut c = instalador(&d.dir, &origen, &(&destino));
    d.entorno(&mut c);
    let o = c.output().unwrap();
    let salida = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success(), "no debía dar éxito: {salida}");
    assert!(salida.contains("sigue la versión anterior porque el demonio corre desde"), "{salida}");
    assert!(salida.contains(&d.dir.join("bin/dakd").display().to_string()), "debe decir desde qué ruta corre: {salida}");
    assert!(!salida.contains("demonio actualizado sin cerrar sesiones"), "{salida}");
    // Las sesiones siguen y el demonio es el mismo, con la compilación de siempre.
    assert_eq!(salud(d.puerto).unwrap()["pid"], pid_demonio);
    assert_eq!(http_json(d.puerto, "/compilacion")["compilacion"].as_str(), Some(antes.as_str()));
    assert!(existe_proceso(pid));
    drop(v);
    let mut v = Ventana::conectar(&d);
    v.escribir(id, "sigue\n");
    assert!(v.datos(id, "sigue", Duration::from_secs(10)).contains("sigue"));
}

// ---------------------------------------------------------------------------------------------------------
// `dakd relevar` y `instalar.sh` distinguen «no hay demonio», «no responde» y «el puerto es de otro»
// ---------------------------------------------------------------------------------------------------------

/// Detiene un proceso (SIGSTOP) y lo reanuda siempre al soltar la guardia.
struct Detenido(i32);
impl Detenido {
    fn nuevo(pid: i32) -> Detenido {
        unsafe { libc::kill(pid, libc::SIGSTOP) };
        Detenido(pid)
    }
}
impl Drop for Detenido {
    fn drop(&mut self) {
        unsafe { libc::kill(self.0, libc::SIGCONT) };
    }
}

/// Un programa que no es dakd y tiene el puerto: contesta `respuesta` (o no contesta nada si es `None`).
fn programa_ajeno(respuesta: Option<&'static str>) -> (u16, std::net::TcpListener) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let puerto = l.local_addr().unwrap().port();
    let l2 = l.try_clone().unwrap();
    std::thread::spawn(move || {
        let mut abiertas = Vec::new();
        for c in l2.incoming().flatten() {
            let mut c = c;
            if let Some(r) = respuesta {
                let _ = c.write_all(r.as_bytes());
            } else {
                abiertas.push(c); // acepta y calla
            }
        }
    });
    (puerto, l)
}

fn relevar_en(puerto: u16, dir_estado: &Path, entorno: &Demonio) -> std::process::Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_dakd"));
    entorno.entorno(&mut c);
    // Sin demonio propio: ni su carpeta de estado ni su socket (XDG_RUNTIME_DIR) son los del demonio de prueba.
    c.env("XDG_RUNTIME_DIR", dir_estado.join("run")).env("DAK_ESTADO_DIR", dir_estado);
    c.arg("relevar").args(["--puerto", &puerto.to_string(), "--estado-dir"]).arg(dir_estado).output().unwrap()
}

#[test]
fn relevar_con_el_demonio_detenido_dice_que_no_responde_sin_matarlo() {
    let d = Demonio::arrancar();
    let _g = Detenido::nuevo(d.pid() as i32);
    let o = d.relevar();
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert_eq!(o.status.code(), Some(13), "{err}");
    assert!(err.contains("no responde"), "{err}");
    assert!(existe_proceso(d.pid() as i32), "no se debe matar al demonio");
}

#[test]
fn relevar_con_el_puerto_de_otro_programa_lo_dice() {
    let d = Demonio::arrancar();
    let vacio = d.dir.join("sin-demonio");
    std::fs::create_dir_all(&vacio).unwrap();
    for respuesta in [Some("HTTP/1.0 200 OK\r\n\r\nhola"), None] {
        let (puerto, _l) = programa_ajeno(respuesta);
        let o = relevar_en(puerto, &vacio, &d);
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert_eq!(o.status.code(), Some(14), "{err}");
        assert!(err.contains("otro programa"), "{err}");
    }
}

#[test]
fn relevar_sin_demonio_sigue_dando_10() {
    let d = Demonio::arrancar();
    let vacio = d.dir.join("sin-demonio");
    std::fs::create_dir_all(&vacio).unwrap();
    let libre = puerto_libre();
    let o = relevar_en(libre, &vacio, &d);
    assert_eq!(o.status.code(), Some(10), "{}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn instalar_con_el_demonio_detenido_o_el_puerto_ajeno_no_dice_que_no_hay_demonio() {
    let d = Demonio::arrancar();
    d.config_de_usuario();
    let origen = d.dir.join("origen");
    std::fs::create_dir_all(&origen).unwrap();
    for b in ["dak", "dakd", "dak-statusline"] {
        std::fs::copy(env!("CARGO_BIN_EXE_dakd"), origen.join(b)).unwrap();
    }
    let correr = |d: &Demonio| {
        let mut c = instalador(&d.dir, &origen, &(d.dir.join("bin")));
        d.entorno(&mut c);
        let o = c.output().unwrap();
        (o.status.code(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
    };
    // Detenido: no responde, y el instalador sale con su propio código sin matarlo.
    {
        let _g = Detenido::nuevo(d.pid() as i32);
        let (codigo, salida) = correr(&d);
        assert_eq!(codigo, Some(6), "{salida}");
        assert!(salida.contains("no responde") && !salida.contains("no hay demonio en marcha"), "{salida}");
    }
    assert!(existe_proceso(d.pid() as i32));
    // El puerto lo tiene otro programa (config de usuario apuntando a él, y sin demonio en este estado).
    let (puerto, _l) = programa_ajeno(Some("HTTP/1.0 200 OK\r\n\r\nhola"));
    std::fs::write(d.dir.join(".config/dak/config.toml"), format!("puerto = {puerto}\n")).unwrap();
    let vacio = d.dir.join("estado-vacio");
    std::fs::create_dir_all(&vacio).unwrap();
    let mut c = instalador(&d.dir, &origen, &(d.dir.join("bin")));
    d.entorno(&mut c);
    c.env("DAK_ESTADO_DIR", &vacio).env("XDG_RUNTIME_DIR", vacio.join("run"))
        .env("DAK_PUERTO_PRUEBA", puerto.to_string());
    let o = c.output().unwrap();
    let salida = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(7), "{salida}");
    assert!(salida.contains("otro programa") && !salida.contains("no hay demonio en marcha"), "{salida}");
}

// ---------------------------------------------------------------------------------------------------------
// Entrega por secuencia: época, DatosSec con reenvíos, el aviso solo es una optimización
// ---------------------------------------------------------------------------------------------------------

/// El saludo `Entrada` del demonio a una ventana nueva (`Ventana::conectar_nueva`): llegó lo primero, antes de la `Lista`.
fn saludar(v: &mut Ventana) -> dak_trama::InfoEntrada {
    assert_eq!(v.antes_de_lista.first(), Some(&Tipo::Entrada), "el saludo debía ser lo primero: {:?}", v.antes_de_lista);
    v.saludo.clone().expect("el demonio no saludó con Entrada")
}

fn sec(v: &mut Ventana, panel: u32, desplazamiento: u64, bytes: &[u8]) {
    let t = dak_trama::secuencia::datos_sec(panel, desplazamiento, bytes);
    v.enviar(Tipo::DatosSec, t.panel, &t.carga);
}

#[test]
fn la_entrada_por_secuencia_descarta_lo_repetido_y_el_demonio_cuenta_lo_aceptado() {
    let d = Demonio::arrancar();
    let mut v = Ventana::conectar(&d);
    let id = v.abrir(&["sh", "-c", "stty raw -echo; exec cat"]);
    std::thread::sleep(Duration::from_millis(400));
    drop(v);
    std::thread::sleep(Duration::from_millis(300));
    let mut v = Ventana::conectar_nueva(&d);
    let info = saludar(&mut v);
    assert_ne!(info.epoca, 0);
    assert_eq!(info.paneles, vec![(id, 0)]);
    sec(&mut v, id, 0, b"abc");
    sec(&mut v, id, 0, b"abcdef"); // reenvío: «abc» ya está aceptado
    sec(&mut v, id, 3, b"def"); // todo repetido
    sec(&mut v, id, 6, b"gh");
    let texto = v.datos(id, "gh", Duration::from_secs(10));
    std::thread::sleep(Duration::from_millis(300));
    let resto = String::from_utf8_lossy(&v.datos_por(id, Duration::from_millis(300))).into_owned();
    assert_eq!(texto + &resto, "abcdefgh", "cada byte debía llegar una vez");
    // Un hueco SIN la señal de salto no se acepta (se pide reenviar)...
    sec(&mut v, id, 20, b"y");
    let t = v.hasta(Duration::from_secs(5), |t| t.tipo == Tipo::Entrada && serde_json::from_slice::<dak_trama::InfoEntrada>(&t.carga).is_ok_and(|i| i.reenviar.contains(&id))).expect("el hueco debía pedir reenvío");
    assert_eq!(serde_json::from_slice::<dak_trama::InfoEntrada>(&t.carga).unwrap().paneles, vec![(id, 8)]);
    // ... y CON la señal (la ventana ya no tiene lo anterior): se acepta y se sigue contando desde ahí.
    let t = dak_trama::secuencia::datos_sec_con_salto(id, 20, b"z");
    v.enviar(Tipo::DatosSec, t.panel, &t.carga);
    assert!(v.datos(id, "z", Duration::from_secs(10)).contains('z'));
    drop(v);
    std::thread::sleep(Duration::from_millis(300));
    let mut v2 = Ventana::conectar_nueva(&d);
    assert_eq!(saludar(&mut v2).paneles, vec![(id, 21)]);
}

#[test]
fn la_epoca_se_conserva_en_un_relevo_y_cambia_en_otro_demonio() {
    let d = Demonio::arrancar();
    let mut v = Ventana::conectar(&d);
    let id = v.abrir(&["sh", "-c", "stty raw -echo; exec cat"]);
    std::thread::sleep(Duration::from_millis(400));
    drop(v);
    std::thread::sleep(Duration::from_millis(300));
    let mut v = Ventana::conectar_nueva(&d);
    let antes = saludar(&mut v);
    sec(&mut v, id, 0, b"hola");
    assert!(v.datos(id, "hola", Duration::from_secs(10)).contains("hola"));
    drop(v);
    std::thread::sleep(Duration::from_millis(300));
    relevo_ok(&d);
    let mut v2 = Ventana::conectar_nueva(&d);
    let despues = saludar(&mut v2);
    assert_eq!(despues.epoca, antes.epoca, "la época es la misma tras un relevo");
    assert_eq!(despues.paneles, vec![(id, 4)], "lo aceptado viaja en el volcado");
    // Otro demonio recién arrancado: otra época.
    let otro = Demonio::arrancar();
    let mut vent3 = Ventana::conectar_nueva(&otro);
    assert_ne!(saludar(&mut vent3).epoca, antes.epoca);
}

#[test]
fn una_ventana_que_no_saluda_nunca_recibe_entrada() {
    // Una ventana antigua no entiende `Entrada`: solo se envía a quien saludó con `Control::Secuencia`.
    let d = Demonio::arrancar();
    let mut v = Ventana::conectar(&d);
    let _ = v.abrir(&["sh", "-c", "exec cat"]);
    assert!(v.hasta(Duration::from_millis(1200), |t| t.tipo == Tipo::Entrada).is_none());
}

#[test]
fn si_la_ventana_se_desconecta_mientras_se_espera_su_acuse_no_se_espera_mas() {
    let d = Demonio::arrancar();
    // Una ventana antigua que no acusa y se va a los 200 ms: el relevo no debe esperar el segundo entero. Conexión cruda (sin
    // hilos lectores con duplicados del socket): al soltarla, el demonio ve el cierre de inmediato.
    let mut v = UnixStream::connect(d.socket()).unwrap();
    loop {
        if leer(&mut v).unwrap().expect("conexión cerrada").tipo == Tipo::Lista {
            break;
        }
    }
    let relevo = {
        let (dir, puerto) = (d.dir.clone(), d.puerto);
        std::thread::spawn(move || {
            let d2 = std::mem::ManuallyDrop::new(Demonio { hijo: Command::new("true").spawn().unwrap(), puerto, dir, env_extra: Vec::new() });
            let t = Instant::now();
            let o = d2.relevar();
            (o, t.elapsed())
        })
    };
    std::thread::sleep(Duration::from_millis(200));
    drop(v);
    let (o, tarda) = relevo.join().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    // Lo que tardó el demonio hasta tener el volcado listo (incluye la espera del acuse), de su propio registro: no depende
    // de la carga de la máquina ni de lo que tarde el cliente.
    let log = std::fs::read_to_string(d.dir.join("estado/dakd.log")).unwrap();
    let ms: u64 = log.lines().find_map(|l| l.split("volcado listo en ").nth(1)?.split(' ').next()?.parse().ok()).unwrap_or_else(|| panic!("sin «volcado listo» en el registro: {log}"));
    assert!(ms < 700, "el relevo esperó {ms} ms el acuse de una ventana que ya no estaba ({tarda:?} en total)");
}

#[test]
fn tras_un_relevo_cancelado_la_conexion_aguanta_una_pausa_larga_de_lectura() {
    // `avisar_relevo` ponía un tiempo límite de escritura de 1 s en el socket compartido y no lo quitaba: una ventana que
    // dejara de leer 3 s (salida fuerte) perdía la conexión.
    let d = Demonio::arrancar_con("[espacios]\nlistar = [\"true\"]\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n", &[("DAKD_PRUEBA_EXEC_FALLA", "1")]);
    let mut s = UnixStream::connect(d.socket()).unwrap();
    // Tres paneles con `yes`: 768 KB de crédito, más de lo que cabe en el búfer del socket (si no, la escritura no bloquea).
    for _ in 0..3 {
        let p = PedidoAbrir { tam: Tamano { cols: 80, filas: 24 }, cwd: None, argv: Some(vec!["yes".into()]), titulo: None, proyecto: None, solicitud: None, retomar: None };
        escribir(&mut s, &Trama { tipo: Tipo::Abrir, panel: 0, carga: serde_json::to_vec(&p).unwrap() }).unwrap();
        loop {
            let t = leer(&mut s).unwrap().expect("conexión cerrada");
            if t.tipo == Tipo::Abrir {
                break;
            }
        }
    }
    // El relevo falla (gancho) y se cancela; después, 3 s sin leer con `yes` llenando el socket.
    let o = d.relevar();
    assert!(!o.status.success());
    std::thread::sleep(Duration::from_secs(3));
    // La conexión sigue viva: leyendo como una ventana normal (con crédito) llega mucho más de lo que cabía en los búferes
    // (con la conexión cortada solo se leería lo que ya estaba en el socket).
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut escritor = s.try_clone().unwrap();
    let (mut bytes, mut cancelado) = (0usize, false);
    while bytes < 1_500_000 {
        let Ok(Some(t)) = leer(&mut s) else { break };
        cancelado |= t.tipo == Tipo::Relevo && t.carga == dak_trama::RELEVO_CANCELADO;
        if t.tipo == Tipo::Datos && t.panel != 0 {
            bytes += t.carga.len();
            let _ = escribir(&mut escritor, &Trama { tipo: Tipo::Credito, panel: t.panel, carga: (t.carga.len() as u32).to_le_bytes().to_vec() });
        }
    }
    assert!(bytes >= 1_500_000, "la conexión se cortó durante la pausa de lectura (solo llegaron {bytes} bytes)");
    let _ = cancelado;
}

#[test]
fn relevar_toma_el_cerrojo_de_lanzadores_durante_el_tramo_con_descriptores_sin_cloexec() {
    // Con el gancho, el tramo crítico (descriptores sin CLOEXEC, antes del `execve`) dura 2,5 s y luego falla. Un sondeo que
    // se lance durante ese tramo heredaría los maestros, los sockets y el volcado si `relevar` no tomara el cerrojo.
    let dir_fuera = dir_unico();
    let archivo = dir_fuera.join("fds-sondeo");
    let cfg = format!(
        "[sondeo]\nagentes_s = 1\n[espacios]\nlistar = [\"true\"]\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"sh\", \"-c\", \"echo ==== >> {0}; ls -l /proc/self/fd >> {0}; true\"]\n",
        archivo.display()
    );
    let d = Demonio::arrancar_con(&cfg, &[("DAKD_PRUEBA_EXEC_FALLA", "1"), ("DAKD_PRUEBA_PAUSA_RELEVO", "2500")]);
    let mut v = Ventana::conectar(&d);
    let _ = abrir_cat(&mut v);
    drop(v);
    std::thread::sleep(Duration::from_millis(1500));
    let o = d.relevar();
    assert!(!o.status.success());
    std::thread::sleep(Duration::from_millis(1500));
    let texto = std::fs::read_to_string(&archivo).unwrap_or_default();
    assert!(texto.matches("====").count() >= 3, "los sondeos debían seguir corriendo:\n{texto}");
    assert!(sin_descriptores_heredados(&texto), "un hijo lanzado durante el relevo heredó descriptores del demonio:\n{texto}");
    let _ = std::fs::remove_dir_all(&dir_fuera);
}

#[test]
fn el_segador_del_relevo_no_recoge_hijos_que_no_son_suyos() {
    // Un segador con `waitpid(-1)` robaría el hijo de cualquier otro (p. ej. el de un sondeo nuevo, que daría ECHILD).
    let listado = Command::new("sleep").arg("30").spawn().unwrap();
    let ajeno = Command::new("sh").arg("-c").arg("exit 0").spawn().unwrap();
    let log = Arc::new(dakd::registro::Registro::new(&dir_unico(), 100_000));
    dakd::relevo::arrancar_segador(vec![dakd::volcado::Sondeo { pid: listado.id() as i32, plazo_ms: Some(30_000) }], log);
    std::thread::sleep(Duration::from_millis(800));
    let mut ajeno = ajeno;
    assert!(ajeno.try_wait().unwrap().is_some_and(|s| s.success()), "el segador se llevó al hijo ajeno (waitpid(-1))");
    let mut listado = listado;
    let _ = listado.kill();
    let _ = listado.wait();
}

// ---------------------------------------------------------------------------------------------------------
// Más casos: negociación en la primera trama, máscara de señales, arranque sin efectos, vigilante, protocolo
// ---------------------------------------------------------------------------------------------------------

/// Instala como «binario nuevo» un guion que exporta `vars` (ganchos de prueba) y ejecuta el dakd real.
fn instalar_con_ganchos(d: &Demonio, vars: &[(&str, &str)]) {
    let exports: String = vars.iter().map(|(k, v)| format!("export {k}={v}\n")).collect();
    d.instalar_contenido(format!("#!/bin/sh\n{exports}exec \"$DAK_REAL\" \"$@\"\n").as_bytes(), 0o755);
}

fn campo_hex(pid: u32, campo: &str) -> u64 {
    let s = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    s.lines().find_map(|l| l.strip_prefix(campo)).and_then(|v| u64::from_str_radix(v.trim(), 16).ok()).unwrap()
}

impl VentanaPuente {
    /// Como `conectar_con`, pero sin esperar al saludo del demonio (para teclear mientras tarda).
    fn conectar_sin_esperar(d: &Demonio) -> VentanaPuente {
        let v = VentanaPuente::arrancar(d, false, true);
        let fin = Instant::now() + Duration::from_secs(10);
        while v.e.lock().unwrap().stdin.is_none() {
            assert!(Instant::now() < fin, "el puente no conectó");
            std::thread::sleep(Duration::from_millis(10));
        }
        v
    }
}

#[test]
fn con_el_saludo_retrasado_2_s_la_primera_conexion_no_pierde_nada() {
    // La reproducción de la revisión: 10 paneles `yes`, tecleo cada 100 ms y el saludo del demonio a ~2 s. Antes la ventana
    // daba por antiguo al demonio al cabo de 1 s y numeraba desde una foto vieja: 13 a 18 líneas perdidas sin aviso.
    let d = Demonio::arrancar_con("[espacios]\nlistar = [\"true\"]\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n", &[("DAKD_PRUEBA_RETRASO_SALUDO_MS", "2000")]);
    let archivo = d.dir.join("saludo-tardio");
    let mut previa = Ventana::conectar(&d); // una ventana antigua (sin saludo) abre los paneles
    for _ in 0..10 {
        previa.abrir(&["yes"]);
    }
    let id = previa.abrir(&["sh", "-c", &format!("stty raw -echo; exec cat > {}", archivo.display())]);
    drop(previa);
    std::thread::sleep(Duration::from_millis(500));
    let v = VentanaPuente::conectar_sin_esperar(&d);
    const N: u32 = 40; // 4 s de tecleo: cubre el saludo a los 2 s
    for i in 0..N {
        v.enviar(Trama { tipo: Tipo::Datos, panel: id, carga: format!("{i:06}\n").into_bytes() });
        std::thread::sleep(Duration::from_millis(100));
    }
    v.esperar_saludos(1);
    let fin = Instant::now() + Duration::from_secs(15);
    let ultimo = format!("{:06}\n", N - 1);
    while !std::fs::read_to_string(&archivo).unwrap_or_default().contains(&ultimo) {
        assert!(Instant::now() < fin, "no llegó la última línea");
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(300));
    let n = numeros_de_lineas(&std::fs::read_to_string(&archivo).unwrap());
    assert!(n.iter().copied().eq(0..N), "pérdidas, duplicados o desorden con el saludo tardío: {} líneas ({:?}...)", n.len(), n.iter().take(5).collect::<Vec<_>>());
    assert_eq!(v.e.lock().unwrap().entradas_vistas, 1, "la primera trama del demonio debía ser el saludo");
}

#[test]
fn el_ataque_directo_datos_sin_secuencia_seguido_de_datos_sec_no_desfasa_la_cuenta() {
    let d = Demonio::arrancar();
    let mut previa = Ventana::conectar(&d);
    let id = previa.abrir(&["sh", "-c", "stty raw -echo; exec cat"]);
    std::thread::sleep(Duration::from_millis(400));
    drop(previa);
    std::thread::sleep(Duration::from_millis(300));
    let mut v = Ventana::conectar_nueva(&d);
    assert_eq!(saludar(&mut v).paneles, vec![(id, 0)]);
    // Error de protocolo: una conexión con secuencia manda `Datos` sin numerar. Se registra y se ignora (no se cuenta).
    v.enviar(Tipo::Datos, id, b"ZZ");
    sec(&mut v, id, 0, b"x");
    let texto = v.datos(id, "x", Duration::from_secs(10));
    std::thread::sleep(Duration::from_millis(300));
    let resto = String::from_utf8_lossy(&v.datos_por(id, Duration::from_millis(300))).into_owned();
    assert_eq!(texto + &resto, "x", "lo numerado debía llegar entero y lo no numerado, no");
    drop(v);
    std::thread::sleep(Duration::from_millis(300));
    let mut v2 = Ventana::conectar_nueva(&d);
    assert_eq!(saludar(&mut v2).paneles, vec![(id, 1)], "los `Datos` sin secuencia no se suman a lo aceptado");
    let log = std::fs::read_to_string(d.dir.join("estado/dakd.log")).unwrap();
    assert!(log.contains("error de protocolo"), "{log}");
}

#[test]
fn un_desplazamiento_absurdo_cierra_esa_conexion_sin_envenenar_nada() {
    let d = Demonio::arrancar();
    let mut previa = Ventana::conectar(&d);
    let id = previa.abrir(&["sh", "-c", "stty raw -echo; exec cat"]);
    std::thread::sleep(Duration::from_millis(400));
    drop(previa);
    std::thread::sleep(Duration::from_millis(300));
    let mut v = Ventana::conectar_nueva(&d);
    saludar(&mut v);
    sec(&mut v, id, 1 << 62, b"malo"); // salta muchísimo más de lo razonable
    // Esa conexión se cierra...
    let fin = Instant::now() + Duration::from_secs(5);
    loop {
        match v.rx.recv_timeout(Duration::from_millis(100)) {
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            _ => assert!(Instant::now() < fin, "la conexión con el desplazamiento absurdo debía cerrarse"),
        }
    }
    drop(v);
    // ... y el demonio y el panel siguen bien: otra ventana teclea y el eco llega, con la cuenta intacta.
    std::thread::sleep(Duration::from_millis(300));
    let mut v2 = Ventana::conectar_nueva(&d);
    assert_eq!(saludar(&mut v2).paneles, vec![(id, 0)]);
    sec(&mut v2, id, 0, b"bien");
    assert!(v2.datos(id, "bien", Duration::from_secs(10)).contains("bien"));
    assert!(salud(d.puerto).is_some());
}

#[test]
fn lo_que_no_cabe_en_la_cola_del_panel_no_cuenta_como_aceptado_y_se_reenvia() {
    let d = Demonio::arrancar();
    let archivo = d.dir.join("cola-llena");
    let mut previa = Ventana::conectar(&d);
    // El hijo no lee durante 2 s: la cola de entrada (1 MiB) se llena.
    let id = previa.abrir(&["sh", "-c", &format!("stty raw -echo; sleep 2; exec cat > {}", archivo.display())]);
    std::thread::sleep(Duration::from_millis(500));
    drop(previa);
    std::thread::sleep(Duration::from_millis(300));
    let mut v = Ventana::conectar_nueva(&d);
    saludar(&mut v);
    const N: usize = 250_000; // 1,75 MB de líneas de 7 bytes
    let todo: Vec<u8> = (0..N).flat_map(|i| format!("{i:06}\n").into_bytes()).collect();
    for (k, trozo) in todo.chunks(60_000).enumerate() {
        sec(&mut v, id, (k * 60_000) as u64, trozo);
    }
    // El demonio acepta hasta 1 MiB (más lo que el PTY admita) y pide reenviar el resto: `reenviar` en `Entrada`.
    let mut aceptado = 0u64;
    let fin = Instant::now() + Duration::from_secs(60);
    let mut pidio = false;
    while aceptado < todo.len() as u64 {
        assert!(Instant::now() < fin, "no se aceptó todo (aceptado {aceptado} de {})", todo.len());
        let Some(t) = v.hasta(Duration::from_secs(5), |t| t.tipo == Tipo::Entrada) else { panic!("sin Entrada (aceptado {aceptado})") };
        let info: dak_trama::InfoEntrada = serde_json::from_slice(&t.carga).unwrap();
        let c = info.paneles.iter().find(|(p, _)| *p == id).map_or(0, |(_, c)| *c);
        assert!(c >= aceptado, "lo aceptado retrocedió");
        aceptado = c;
        if info.reenviar.contains(&id) {
            pidio = true;
            // Reenvía desde lo aceptado, como el `Emisor`.
            for (k, trozo) in todo[aceptado as usize..].chunks(60_000).enumerate() {
                sec(&mut v, id, aceptado + (k * 60_000) as u64, trozo);
            }
        }
    }
    assert!(pidio, "el demonio debía pedir reenviar lo que no le cupo");
    // Cada byte exactamente una vez, en orden.
    let t = Instant::now();
    while std::fs::metadata(&archivo).map(|m| m.len()).unwrap_or(0) < todo.len() as u64 && t.elapsed() < Duration::from_secs(30) {
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(std::fs::read(&archivo).unwrap(), todo, "faltan, sobran o están desordenados bytes");
}

#[test]
fn tras_una_vuelta_atras_por_senal_la_senal_no_queda_bloqueada_y_el_siguiente_abort_tambien_vuelve() {
    let d = Demonio::arrancar();
    let mut v = Ventana::conectar(&d);
    let id = v.abrir(&["sh", "-c", "echo PID=$$; exec cat"]);
    let s = v.datos(id, "\n", Duration::from_secs(10));
    let pid_panel: i32 = s.split("PID=").nth(1).and_then(|r| r.split(['\r', '\n']).next()).and_then(|n| n.trim().parse().ok()).expect("pid del hijo");
    drop(v);
    std::thread::sleep(Duration::from_millis(1200));
    let pid_demonio = d.pid();
    for vuelta in 0..2 {
        instalar_con_ganchos(&d, &[("DAKD_PRUEBA_ABORT_AL_HEREDAR", "1")]);
        let o = d.relevar();
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(!o.status.success() && err.contains("devuelto al anterior"), "vuelta {vuelta}: {err}");
        assert_eq!(campo_hex(pid_demonio, "SigBlk:"), 0, "vuelta {vuelta}: el demonio devuelto nació con señales bloqueadas");
        assert!(existe_proceso(pid_panel), "vuelta {vuelta}: murió el hijo del panel");
        assert_eq!(salud(d.puerto).unwrap()["pid"].as_u64(), Some(pid_demonio as u64));
    }
    // Los hijos de los paneles nuevos nacen con la máscara vacía.
    let mut v = Ventana::conectar(&d);
    let id2 = v.abrir(&["sh", "-c", "grep SigBlk /proc/self/status; sleep 1"]);
    let texto = v.datos(id2, "SigBlk", Duration::from_secs(10)) + &String::from_utf8_lossy(&v.datos_por(id2, Duration::from_millis(400)));
    assert!(texto.contains("SigBlk:\t0000000000000000"), "{texto:?}");
}

#[test]
fn un_arranque_que_va_a_fallar_no_acepta_ventanas_ni_confirma_entrada_y_no_se_pierde_nada() {
    // El demonio nuevo tarda 1,5 s en «dar el arranque por bueno» y luego falla: durante ese tiempo no debe aceptar ventanas,
    // ni mandar `Entrada` (la ventana recortaría su búfer con bytes que aún no escribió) ni tocar los PTY heredados.
    let d = Demonio::arrancar();
    let v = VentanaPuente::conectar(&d);
    let archivo = d.dir.join("arranque-fallido");
    let id = v.abrir(&["sh", "-c", &format!("stty raw -echo; exec cat > {}", archivo.display())]);
    std::thread::sleep(Duration::from_millis(300));
    instalar_con_ganchos(&d, &[("DAKD_PRUEBA_PAUSA_ARRANQUE", "1500"), ("DAKD_PRUEBA_PANICO_TRAS_SONDEOS", "1")]);
    let relevo = {
        let (dir, puerto) = (d.dir.clone(), d.puerto);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            let d2 = std::mem::ManuallyDrop::new(Demonio { hijo: Command::new("true").spawn().unwrap(), puerto, dir, env_extra: Vec::new() });
            d2.relevar()
        })
    };
    const N: u32 = 120;
    for i in 0..N {
        v.enviar(Trama { tipo: Tipo::Datos, panel: id, carga: format!("{i:06}\n").into_bytes() });
        std::thread::sleep(Duration::from_millis(20));
    }
    let o = relevo.join().unwrap();
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("devuelto al anterior"), "{}", String::from_utf8_lossy(&o.stderr));
    let fin = Instant::now() + Duration::from_secs(15);
    let ultimo = format!("{:06}\n", N - 1);
    while !std::fs::read_to_string(&archivo).unwrap_or_default().contains(&ultimo) {
        assert!(Instant::now() < fin, "no llegó la última línea");
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(300));
    let n = numeros_de_lineas(&std::fs::read_to_string(&archivo).unwrap());
    assert!(n.iter().copied().eq(0..N), "tras la vuelta atrás: pérdidas, duplicados o desorden; {} líneas", n.len());
}

#[test]
fn durante_el_arranque_del_nuevo_nadie_es_atendido() {
    // Una conexión durante el arranque queda en la cola del socket: no recibe NADA hasta que se da por bueno.
    let d = Demonio::arrancar();
    let mut previa = Ventana::conectar(&d);
    let _ = previa.abrir(&["sh", "-c", "exec cat"]);
    drop(previa);
    std::thread::sleep(Duration::from_millis(500));
    instalar_con_ganchos(&d, &[("DAKD_PRUEBA_PAUSA_ARRANQUE", "2000")]);
    let relevo = {
        let (dir, puerto) = (d.dir.clone(), d.puerto);
        std::thread::spawn(move || {
            let d2 = std::mem::ManuallyDrop::new(Demonio { hijo: Command::new("true").spawn().unwrap(), puerto, dir, env_extra: Vec::new() });
            d2.relevar()
        })
    };
    // Se espera a que el demonio viejo haya llegado al `execve` (su registro lo dice justo antes): con la máquina cargada el
    // cliente puede tardar en pedir el relevo y un tiempo fijo caería con el viejo aún atendiendo.
    let fin = Instant::now() + Duration::from_secs(20);
    while !std::fs::read_to_string(d.dir.join("estado/dakd.log")).unwrap_or_default().contains("ejecutando") {
        assert!(Instant::now() < fin, "el relevo no llegó al execve");
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(300));
    // En plena pausa del arranque: ni HTTP ni ventana contestan.
    let mut s = UnixStream::connect(d.socket()).unwrap();
    escribir(&mut s, &Trama { tipo: Tipo::Control, panel: 0, carga: serde_json::to_vec(&dak_trama::Control::Secuencia).unwrap() }).unwrap();
    s.set_read_timeout(Some(Duration::from_millis(600))).unwrap();
    assert!(leer(&mut s).is_err(), "el demonio aún no dado por bueno aceptó una ventana");
    let mut h = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], d.puerto)), Duration::from_millis(500)).unwrap();
    h.set_read_timeout(Some(Duration::from_millis(600))).unwrap();
    h.write_all(format!("GET /salud HTTP/1.0\r\nHost: 127.0.0.1:{}\r\n\r\n", d.puerto).as_bytes()).unwrap();
    let mut buf = [0u8; 64];
    assert!(std::io::Read::read(&mut h, &mut buf).is_err(), "el demonio aún no dado por bueno atendió HTTP");
    let o = relevo.join().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    // Ya dado por bueno, la conexión que esperaba recibe su saludo.
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    assert_eq!(leer(&mut s).unwrap().expect("conexión cerrada").tipo, Tipo::Entrada);
}

#[test]
fn si_el_nuevo_se_cuelga_el_vigilante_vuelve_al_anterior() {
    let d = Demonio::arrancar();
    let mut v = Ventana::conectar(&d);
    let (id, pid) = abrir_cat(&mut v);
    drop(v);
    std::thread::sleep(Duration::from_millis(1200));
    let (pid_demonio, inodo) = (d.pid(), d.inodo_exe());
    // El binario nuevo pasa `--comprobar-relevo` y luego se cuelga al heredar los paneles; el vigilante, a los 2 s, vuelve.
    instalar_con_ganchos(&d, &[("DAKD_PRUEBA_CUELGA_AL_HEREDAR", "1"), ("DAKD_PRUEBA_ARRANQUE_S", "2")]);
    let t = Instant::now();
    let o = d.relevar();
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(!o.status.success() && err.contains("devuelto al anterior") && err.contains("no arrancó a tiempo"), "{err}");
    assert!(t.elapsed() < Duration::from_secs(12), "tardó {:?}", t.elapsed());
    assert_eq!(salud(d.puerto).unwrap()["pid"].as_u64(), Some(pid_demonio as u64));
    assert_eq!(d.inodo_exe(), inodo);
    assert!(existe_proceso(pid));
    assert_eq!(campo_hex(pid_demonio, "SigBlk:"), 0);
    let mut v = Ventana::conectar(&d);
    v.escribir(id, "vivo\n");
    assert!(v.datos(id, "vivo", Duration::from_secs(10)).contains("vivo"));
}

#[test]
fn tras_un_relevo_bueno_el_vigilante_y_la_red_de_senales_quedan_desarmados() {
    let d = Demonio::arrancar();
    let mut v = Ventana::conectar(&d);
    let _ = abrir_cat(&mut v);
    drop(v);
    std::thread::sleep(Duration::from_millis(800));
    // Con un vigilante de 2 s: si no se desarmara al dar el arranque por bueno, a los 2 s el demonio se «devolvería».
    instalar_con_ganchos(&d, &[("DAKD_PRUEBA_ARRANQUE_S", "2")]);
    relevo_ok(&d);
    std::thread::sleep(Duration::from_secs(4));
    let s = salud(d.puerto).expect("el demonio no contesta");
    assert_eq!(s["relevos"], 1, "{s}");
    assert!(s["devuelto"].is_null(), "el vigilante siguió armado y devolvió al anterior: {s}");
    // SIGALRM (señal 14, bit 13) ya no tiene manejador propio.
    assert_eq!(campo_hex(d.pid(), "SigCgt:") & (1 << 13), 0, "SIGALRM sigue con manejador tras darse el arranque por bueno");
}

#[test]
fn un_demonio_antiguo_detenido_se_distingue_del_puerto_ajeno() {
    // Sin socket de control (versión anterior) pero con el de la ventana, que acepta y calla.
    let d = Demonio::arrancar();
    let dir = d.dir.join("viejo");
    std::fs::create_dir_all(dir.join("run/dak")).unwrap();
    let _escucha = std::os::unix::net::UnixListener::bind(dir.join("run/dak/dakd.sock")).unwrap();
    let (puerto, _l) = programa_ajeno(None);
    let o = relevar_en(puerto, &dir, &d);
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert_eq!(o.status.code(), Some(13), "{err}");
    assert!(err.contains("versión anterior") && err.contains("no responde"), "{err}");
    assert!(!err.contains("otro programa"), "{err}");
}

#[test]
fn instalar_sh_de_prueba_falla_en_vez_de_escribir_si_una_variable_apunta_fuera_de_la_carpeta_de_prueba() {
    let dir = dir_unico();
    let sin_tocar = |extra: &[(&str, &str)]| {
        let mut c = Command::new("bash");
        // DAK_BIN falta: antes habría usado `$HOME/.local/bin`, el HOME real si el entorno lo dejaba.
        c.arg(instalar_sh()).env_clear().env("PATH", std::env::var("PATH").unwrap()).env("DAK_PRUEBA", "1").env("DAK_SOLO_SHELL", "1").env("DAK_SIN_WIN", "1");
        for (k, v) in extra {
            c.env(k, v);
        }
        c.output().unwrap()
    };
    let o = sin_tocar(&[("HOME", "/home/alguien-real"), ("XDG_RUNTIME_DIR", dir.to_str().unwrap()), ("DAK_BIN", dir.to_str().unwrap())]);
    assert_eq!(o.status.code(), Some(2), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(String::from_utf8_lossy(&o.stderr).contains("HOME="), "{}", String::from_utf8_lossy(&o.stderr));
    let o = sin_tocar(&[("HOME", dir.to_str().unwrap()), ("XDG_RUNTIME_DIR", dir.to_str().unwrap())]);
    assert_eq!(o.status.code(), Some(2), "falta DAK_BIN: {}", String::from_utf8_lossy(&o.stderr));
    assert!(!dir.join(".zshrc").exists() && !dir.join(".local").exists(), "no debía escribir nada");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------------------------------------
// Más casos: modo degradado seguido de secuencia, guardia de instalar.sh, rescate, errores de protocolo, saludo partido
// ---------------------------------------------------------------------------------------------------------

#[test]
fn una_conexion_en_modo_antiguo_con_pausa_seguida_de_otra_con_secuencia_no_pierde_entrada() {
    // La reproducción de la revisión: el saludo de la ventana llega al demonio pasado su plazo (600 ms > 300 ms de las pruebas):
    // esa conexión va en modo antiguo; el relevo pausa a la ventana (obediente), se teclea durante la pausa, y la conexión
    // siguiente negocia secuencia. Antes se perdían las últimas líneas sin aviso (14, 5 y 48 en 3 de 4 pasadas).
    let d = Demonio::arrancar();
    let v = VentanaPuente::arrancar_con_hola(&d, true, true, 600);
    let fin = Instant::now() + Duration::from_secs(10);
    while v.e.lock().unwrap().conexiones_listas == 0 {
        assert!(Instant::now() < fin, "la ventana no conectó");
        std::thread::sleep(Duration::from_millis(10));
    }
    for pasada in 0..6u32 {
        let archivo = d.dir.join(format!("degradada-{pasada}"));
        let id = v.abrir(&["sh", "-c", &format!("stty raw -echo; exec cat > {}", archivo.display())]);
        std::thread::sleep(Duration::from_millis(250));
        let relevo = {
            let (dir, puerto) = (d.dir.clone(), d.puerto);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(120));
                let d2 = std::mem::ManuallyDrop::new(Demonio { hijo: Command::new("true").spawn().unwrap(), puerto, dir, env_extra: Vec::new() });
                d2.relevar()
            })
        };
        const N: u32 = 300;
        for i in 0..N {
            v.enviar(Trama { tipo: Tipo::Datos, panel: id, carga: format!("{i:06}\n").into_bytes() });
            std::thread::sleep(Duration::from_millis(1));
        }
        let o = relevo.join().unwrap();
        assert!(o.status.success(), "pasada {pasada}: {}", String::from_utf8_lossy(&o.stderr));
        let ultimo = format!("{:06}\n", N - 1);
        let fin = Instant::now() + Duration::from_secs(15);
        while !std::fs::read_to_string(&archivo).unwrap_or_default().contains(&ultimo) && Instant::now() < fin {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(200));
        let n = numeros_de_lineas(&std::fs::read_to_string(&archivo).unwrap_or_default());
        assert!(n.iter().copied().eq(0..N), "pasada {pasada}: pérdidas, duplicados o desorden; {} líneas; faltan {:?}; repetidas {:?}", n.len(), (0..N).filter(|x| !n.contains(x)).collect::<Vec<_>>(), n.iter().filter(|x| n.iter().filter(|y| y == x).count() > 1).collect::<std::collections::BTreeSet<_>>());
        // La ventana vuelve a estar estable antes de la pasada siguiente.
        let fin = Instant::now() + Duration::from_secs(15);
        while v.e.lock().unwrap().conexiones_listas < pasada + 2 {
            assert!(Instant::now() < fin, "la ventana no volvió a enganchar");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn la_espera_del_saludo_por_defecto_es_de_2_s() {
    // Sin el ajuste de las pruebas (300 ms), el demonio espera 2 s el saludo de la ventana antes de tratarla como antigua.
    let d = Demonio::arrancar_con("[espacios]\nlistar = [\"true\"]\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n", &[("DAKD_PRUEBA_ESPERA_HOLA_MS", "")]);
    let mut s = UnixStream::connect(d.socket()).unwrap();
    std::thread::sleep(Duration::from_millis(1200)); // más de lo que esperaban las pruebas, menos que el plazo real
    escribir(&mut s, &Trama { tipo: Tipo::Control, panel: 0, carga: serde_json::to_vec(&dak_trama::Control::Secuencia).unwrap() }).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    assert_eq!(leer(&mut s).unwrap().expect("conexión cerrada").tipo, Tipo::Entrada, "el saludo a 1,2 s aún debía negociar la secuencia");
}

#[test]
fn un_saludo_partido_alrededor_del_plazo_no_desincroniza_la_conexion() {
    let d = Demonio::arrancar();
    let mut s = UnixStream::connect(d.socket()).unwrap();
    let hola = {
        let mut b = Vec::new();
        escribir(&mut b, &Trama { tipo: Tipo::Control, panel: 0, carga: serde_json::to_vec(&dak_trama::Control::Secuencia).unwrap() }).unwrap();
        b
    };
    // Primero medio saludo, y el resto después de que pase el plazo (300 ms): el demonio termina de leer esa trama antes de decidir.
    s.write_all(&hola[..4]).unwrap();
    std::thread::sleep(Duration::from_millis(450));
    s.write_all(&hola[4..]).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    assert_eq!(leer(&mut s).unwrap().expect("conexión cerrada").tipo, Tipo::Entrada, "la secuencia debía negociarse con el saludo partido");
}

#[test]
fn el_registro_dice_el_motivo_que_cierra_la_conexion_aunque_no_sea_el_primer_error() {
    let d = Demonio::arrancar();
    let mut previa = Ventana::conectar(&d);
    let id = previa.abrir(&["sh", "-c", "exec cat"]);
    drop(previa);
    std::thread::sleep(Duration::from_millis(300));
    let mut v = Ventana::conectar_nueva(&d);
    saludar(&mut v);
    v.enviar(Tipo::Datos, id, b"x"); // primer error (se ignora y se registra)
    sec(&mut v, id, 1 << 62, b"malo"); // segundo: el que cierra la conexión
    std::thread::sleep(Duration::from_millis(500));
    let log = std::fs::read_to_string(d.dir.join("estado/dakd.log")).unwrap();
    assert!(log.contains("Datos sin secuencia"), "{log}");
    assert!(log.contains("desplazamiento absurdo"), "el motivo del cierre no quedó en el registro: {log}");
}

#[test]
fn instalar_sh_de_prueba_no_se_deja_enganar_por_punto_punto_ni_por_enlaces() {
    let dir = dir_unico();
    let señuelo = std::path::PathBuf::from(format!("/dev/shm/dak-senuelo-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&señuelo);
    let enlace = dir.join("enlace");
    std::os::unix::fs::symlink(&señuelo, &enlace).unwrap();
    let con = |home: &Path, bin: &Path| {
        let mut c = instalador(&dir, &dir, bin);
        c.env("HOME", home).env("DAK_SOLO_SHELL", "1");
        c.output().unwrap()
    };
    // `/tmp/../dev/shm/...`: empieza por /tmp pero resuelve fuera.
    let con_puntos = std::path::PathBuf::from(format!("/tmp/../dev/shm/dak-senuelo-{}", std::process::id()));
    for (nombre, home) in [("..", con_puntos), ("enlace", enlace.join("casa"))] {
        let o = con(&home, &dir.join("bin"));
        assert_eq!(o.status.code(), Some(2), "{nombre}: {}", String::from_utf8_lossy(&o.stderr));
        assert!(std::fs::read_dir(&señuelo).unwrap().next().is_none(), "{nombre}: escribió en el señuelo fuera de /tmp");
    }
    // Lo mismo con DAK_BIN y con DAK_WIN_DESTINO.
    let o = con(&dir, &enlace.join("bin"));
    assert_eq!(o.status.code(), Some(2), "DAK_BIN por enlace: {}", String::from_utf8_lossy(&o.stderr));
    let mut c = instalador(&dir, &dir, &dir.join("bin"));
    c.env("DAK_SOLO_SHELL", "1").env_remove("DAK_SIN_WIN").env("DAK_WIN_DESTINO", enlace.join("win"));
    assert_eq!(c.output().unwrap().status.code(), Some(2), "DAK_WIN_DESTINO por enlace");
    // Y un entorno de prueba correcto sí funciona (la guardia no estorba).
    let o = con(&dir, &dir.join("bin"));
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let _ = std::fs::remove_dir_all(&señuelo);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn en_modo_rescate_los_hilos_de_aceptacion_del_intento_fallido_no_atienden() {
    // El primer intento falla (una vez) y no hay vuelta atrás posible: se cae a modo rescate EN EL MISMO proceso. Los hilos de
    // aceptación del intento fallido (que esperaban el arranque) no deben despertar y aceptar contra su Hub, con los paneles
    // retenidos: cada ventana debe poder teclear y recibir eco.
    let d = Demonio::arrancar();
    let mut v = Ventana::conectar(&d);
    let (id, _) = abrir_cat(&mut v);
    drop(v);
    std::thread::sleep(Duration::from_millis(800));
    instalar_con_ganchos(&d, &[("DAKD_PRUEBA_PANICO_TRAS_SONDEOS", "1"), ("DAKD_PRUEBA_SIN_VUELTA_ATRAS", "1")]);
    let o = d.relevar();
    assert!(o.status.success(), "el rescate debía arrancar: {}", String::from_utf8_lossy(&o.stderr));
    let log = std::fs::read_to_string(d.dir.join("estado/dakd.log")).unwrap();
    assert!(log.contains("modo rescate"), "{log}");
    for k in 0..16 {
        let mut v = Ventana::conectar(&d);
        assert!(v.lista.iter().any(|p| p.panel == id && p.vivo), "{k}: {:?}", v.lista);
        let hito = format!("eco-{k}");
        v.escribir(id, &format!("{hito}\n"));
        assert!(v.datos(id, &hito, Duration::from_secs(10)).contains(&hito), "la conexión {k} la atendió el intento fallido (sin eco)");
    }
}

// ---------------------------------------------------------------------------------------------------------
// Espacio en disco y relevo
// ---------------------------------------------------------------------------------------------------------

fn espacio_de(v: &Ventana, plazo: Duration, f: impl Fn(&dak_trama::RespuestaEspacio) -> bool) -> Option<dak_trama::RespuestaEspacio> {
    let t = v.hasta(plazo, |t| t.tipo == Tipo::Espacio && serde_json::from_slice::<dak_trama::RespuestaEspacio>(&t.carga).is_ok_and(|r| f(&r)))?;
    serde_json::from_slice(&t.carga).ok()
}

fn pedido_espacio(solicitud: u32) -> Vec<u8> {
    serde_json::to_vec(&dak_trama::PedidoEspacio { solicitud, solo_disco: false }).unwrap()
}

/// Un demonio de prueba con un `npm` falso que solo duerme (un limpiador corriendo) y una caché de npm medida.
fn demonio_con_npm_lento(env_extra: &[(&str, &str)]) -> (Demonio, PathBuf) {
    let aux = dir_unico();
    std::fs::create_dir_all(aux.join("bin")).unwrap();
    let npm = aux.join("bin/npm");
    std::fs::write(&npm, "#!/bin/sh\nsleep 4\nexit 0\n").unwrap();
    std::fs::set_permissions(&npm, std::fs::Permissions::from_mode(0o755)).unwrap();
    let bin = aux.join("bin").display().to_string();
    let mut env: Vec<(&str, &str)> = vec![("DAKD_PRUEBA_BINARIOS", &bin)];
    env.extend_from_slice(env_extra);
    let d = Demonio::arrancar_con("[espacios]\nlistar = [\"true\"]\n[agentes]\nlistar = [\"true\"]\n[espacio]\nmedir = false\n", &env);
    std::fs::create_dir_all(d.dir.join(".npm/_cacache")).unwrap();
    std::fs::write(d.dir.join(".npm/_cacache/a"), vec![1u8; 1 << 20]).unwrap();
    d.reemplazar_binario(Path::new(env!("CARGO_BIN_EXE_dakd")));
    (d, aux)
}

fn empezar_limpieza(d: &Demonio) -> Ventana {
    let mut v = Ventana::conectar(d);
    v.enviar(Tipo::MedirEspacio, 0, &pedido_espacio(1));
    let r = espacio_de(&v, Duration::from_secs(20), |r| !r.midiendo && r.grupos.iter().any(|g| g.id == "limpiable" && g.items.iter().any(|i| i.id == "npm"))).expect("sin medición con npm");
    assert!(r.medido_ts.is_some());
    v.enviar(Tipo::Limpiar, 0, &serde_json::to_vec(&dak_trama::PedidoLimpiar { solicitud: 2, ids: vec!["npm".into()] }).unwrap());
    assert!(v.hasta(Duration::from_secs(10), |t| t.tipo == Tipo::Limpieza && serde_json::from_slice::<dak_trama::AvanceLimpieza>(&t.carga).is_ok_and(|a| a.estado == dak_trama::EstadoLimpieza::Limpiando)).is_some());
    v
}

fn comprobar_rechazo_y_luego_relevo(d: &Demonio, v: &Ventana, aux: &Path) {
    let (pid, inodo) = (d.pid(), d.inodo_exe());
    // Con el limpiador corriendo, el relevo se rechaza con un mensaje claro y nada cambia.
    let o = d.relevar();
    let texto = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(!o.status.success() && texto.contains("limpieza") && texto.contains("reintenta"), "{texto}");
    assert_eq!(d.inodo_exe(), inodo, "no se hizo el execve");
    assert_eq!(salud(d.puerto).unwrap()["pid"], pid);
    assert!(!hijos_de(pid as i32).is_empty(), "el limpiador sigue siendo hijo del demonio (nadie lo soltó)");
    // Al terminar la limpieza se recoge, no queda zombi y el relevo ya procede.
    let fin = v.hasta(Duration::from_secs(20), |t| t.tipo == Tipo::Limpieza && serde_json::from_slice::<dak_trama::AvanceLimpieza>(&t.carga).is_ok_and(|a| a.estado == dak_trama::EstadoLimpieza::Fin));
    assert!(fin.is_some(), "la limpieza no terminó");
    assert!(zombis_de(pid as i32).is_empty(), "{:?}", zombis_de(pid as i32));
    relevo_ok(d);
    assert_ne!(d.inodo_exe(), inodo, "ahora sí ejecuta el binario nuevo");
    let _ = std::fs::remove_dir_all(aux);
}

#[test]
fn relevo_se_rechaza_con_una_limpieza_en_curso_y_no_deja_huerfanos() {
    let (d, aux) = demonio_con_npm_lento(&[]);
    let v = empezar_limpieza(&d);
    comprobar_rechazo_y_luego_relevo(&d, &v, &aux);
}

#[test]
fn la_segunda_comprobacion_bajo_el_cerrojo_tambien_rechaza_el_relevo() {
    // Con el gancho se salta la primera comprobación (la temprana): el rechazo lo da la segunda, con los lanzadores detenidos,
    // y entonces ya se había avisado a la ventana, que recibe la cancelación.
    let (d, aux) = demonio_con_npm_lento(&[("DAKD_PRUEBA_SIN_COMPROBACION_TEMPRANA_LIMPIEZA", "1")]);
    let v = empezar_limpieza(&d);
    let inodo = d.inodo_exe();
    let o = d.relevar();
    let texto = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(!o.status.success() && texto.contains("limpieza") && texto.contains("reintenta"), "{texto}");
    assert_eq!(d.inodo_exe(), inodo, "no se hizo el execve");
    assert!(v.hasta(Duration::from_secs(5), |t| t.tipo == Tipo::Relevo).is_some(), "la ventana sí fue avisada (y luego cancelada)");
    let _ = std::fs::remove_dir_all(&aux);
}

#[test]
fn relevo_con_una_medicion_en_curso_la_abandona_y_se_puede_repetir() {
    let d = Demonio::arrancar_con(
        "[espacios]\nlistar = [\"true\"]\n[agentes]\nlistar = [\"true\"]\n[espacio]\nmedir = false\n",
        &[("DAKD_PRUEBA_PAUSA_MEDICION", "2500")],
    );
    d.reemplazar_binario(Path::new(env!("CARGO_BIN_EXE_dakd")));
    let mut v = Ventana::conectar(&d);
    v.enviar(Tipo::MedirEspacio, 0, &pedido_espacio(1));
    let r = espacio_de(&v, Duration::from_secs(10), |_| true).expect("sin respuesta");
    assert!(r.midiendo, "la medición debía estar en curso");
    let inodo = d.inodo_exe();
    // Un relevo con una medición en curso procede: la medición no tiene hijos y se abandona.
    relevo_ok(&d);
    assert_ne!(d.inodo_exe(), inodo);
    let v2 = Ventana::conectar(&d);
    let mut v2 = v2;
    v2.enviar(Tipo::PedirEspacio, 0, &pedido_espacio(2));
    let r = espacio_de(&v2, Duration::from_secs(10), |r| r.solicitud == 2).expect("sin respuesta tras el relevo");
    assert!(!r.midiendo && r.medido_ts.is_none() && r.grupos.is_empty(), "la medición abandonada no deja rastro: {r:?}");
    assert!(!d.dir.join("estado/espacio.json").exists());
    // Se repite en el demonio nuevo y termina.
    v2.enviar(Tipo::MedirEspacio, 0, &pedido_espacio(3));
    let r = espacio_de(&v2, Duration::from_secs(30), |r| !r.midiendo && !r.grupos.is_empty()).expect("la medición repetida no terminó");
    assert!(r.medido_ts.is_some());
    assert!(d.dir.join("estado/espacio.json").exists());
}

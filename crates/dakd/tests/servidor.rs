use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use dak_proto::{EstadoFuente, Estado, Fuente};

fn fixture(n: &str) -> String {
    format!("{}/tests/fixtures/{n}", env!("CARGO_MANIFEST_DIR"))
}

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

struct Demonio {
    hijo: Child,
    puerto: u16,
    dir: PathBuf,
}
impl Drop for Demonio {
    fn drop(&mut self) {
        let _ = self.hijo.kill();
        let _ = self.hijo.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn dir_temp(etiqueta: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    loop {
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let d = std::env::temp_dir().join(format!("dakd-test-{etiqueta}-{}-{n}", std::process::id()));
        if std::fs::create_dir(&d).is_ok() {
            return d;
        }
    }
}

fn lanzar_en(puerto: u16, dir: &Path, toml: &str) -> Child {
    lanzar_con_salida(puerto, dir, toml, Stdio::null())
}

/// `salida` es el destino de stdout: null salvo en la prueba que lee lo que imprime un dakd que sale al instante.
fn lanzar_con_salida(puerto: u16, dir: &Path, toml: &str, salida: Stdio) -> Child {
    let cfg = dir.join("config.toml");
    std::fs::write(&cfg, toml).unwrap();
    Command::new(env!("CARGO_BIN_EXE_dakd"))
        .args(["--config", cfg.to_str().unwrap(), "--puerto", &puerto.to_string()])
        .args(["--estado-dir", dir.join("estado").to_str().unwrap()])
        .env("HOME", dir)
        .env("XDG_RUNTIME_DIR", dir.join("run"))
        .stdout(salida)
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

fn esperar_salud(puerto: u16) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(30) {
        if http(puerto, "GET", "/salud", &[]).0 == 200 {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("dakd no arrancó en 30 s");
}

fn demonio(etiqueta: &str, espacios: &str, espacios_s: u64) -> Demonio {
    let dir = dir_temp(etiqueta);
    let puerto = puerto_libre();
    let toml = format!(
        "[espacios]\nlistar = {espacios}\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"cat\", \"{}\"]\n[sondeo]\nespacios_s = {espacios_s}\nagentes_s = 1\n",
        fixture("agentes-5.json")
    );
    let hijo = lanzar_en(puerto, &dir, &toml);
    let d = Demonio { hijo, puerto, dir };
    esperar_salud(puerto);
    d
}

fn cat9() -> String {
    format!("[\"cat\", \"{}\"]", fixture("espacios-9.json"))
}

/// Cliente HTTP mínimo. Devuelve (código, cuerpo). Tolera que el servidor corte antes de leer todo.
fn http(puerto: u16, metodo: &str, ruta: &str, cuerpo: &[u8]) -> (u16, Vec<u8>) {
    let host = format!("Host: 127.0.0.1:{puerto}");
    http_con(puerto, metodo, ruta, cuerpo, &[&host])
}

/// Igual, con las cabeceras exactas que se indiquen (sin `Host` si no se pasa).
fn http_con(puerto: u16, metodo: &str, ruta: &str, cuerpo: &[u8], cabeceras: &[&str]) -> (u16, Vec<u8>) {
    let addr = SocketAddr::from(([127, 0, 0, 1], puerto));
    let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_secs(2)) else { return (0, vec![]) };
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let extra: String = cabeceras.iter().map(|c| format!("{c}\r\n")).collect();
    let cab = format!(
        "{metodo} {ruta} HTTP/1.1\r\n{extra}Connection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        cuerpo.len()
    );
    let _ = s.write_all(cab.as_bytes());
    let _ = s.write_all(cuerpo);
    let mut r = Vec::new();
    let _ = s.read_to_end(&mut r);
    let texto = String::from_utf8_lossy(&r).to_string();
    let codigo = texto.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let cuerpo = texto.split("\r\n\r\n").nth(1).unwrap_or("").as_bytes().to_vec();
    (codigo, cuerpo)
}

fn estado(puerto: u16) -> Estado {
    let (c, b) = http(puerto, "GET", "/estado", &[]);
    assert_eq!(c, 200);
    serde_json::from_slice(&b).unwrap()
}

fn esperar<F: Fn() -> bool>(max: Duration, f: F) -> bool {
    let t = Instant::now();
    while t.elapsed() < max {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn hook_responde_rapido() {
    let d = demonio("hook", &cat9(), 30);
    let relleno = "x".repeat(1024 * 1024 - 20);
    let cuerpo = format!("{{\"r\":\"{relleno}\"}}");
    assert!(cuerpo.len() <= 1024 * 1024);
    let t = Instant::now();
    let (c, b) = http(d.puerto, "POST", "/hook", cuerpo.as_bytes());
    let dt = t.elapsed();
    assert_eq!(c, 200);
    assert!(b.is_empty());
    // Responde al terminar de leer el cuerpo, antes de interpretarlo. Con la suite en paralelo la lectura de 1 MiB
    // por loopback llegó a tardar 50-95 ms: el umbral de 250 ms sigue distinguiendo «antes de interpretar».
    assert!(dt < Duration::from_millis(250), "tardó {dt:?}");
}

#[test]
fn cuerpo_enorme_413() {
    let d = demonio("enorme", &cat9(), 30);
    let (c, _) = http(d.puerto, "POST", "/hook", &vec![b' '; 2 * 1024 * 1024]);
    assert_eq!(c, 413);
}

#[test]
fn rutas_otlp_responden_200() {
    let d = demonio("otlp", &cat9(), 30);
    for r in ["/v1/metrics", "/v1/logs", "/v1/traces"] {
        assert_eq!(http(d.puerto, "POST", r, b"{}").0, 200, "{r}");
    }
    assert_eq!(http(d.puerto, "GET", "/nada", &[]).0, 404);
}

#[test]
fn salud_da_version_y_pid() {
    let d = demonio("salud", &cat9(), 30);
    let (c, b) = http(d.puerto, "GET", "/salud", &[]);
    assert_eq!(c, 200);
    let v: serde_json::Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(v["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(v["pid"], d.hijo.id());
}

#[test]
fn statusline_llega_a_estado() {
    let d = demonio("status", &cat9(), 30);
    let cuerpo = br#"{"session_id":"ses-0","cwd":"/home/u/esp-0","cost":{"total_cost_usd":1.25}}"#;
    assert_eq!(http(d.puerto, "POST", "/statusline", cuerpo).0, 200);
    let p = d.puerto;
    let ok = esperar(Duration::from_millis(500), || {
        let e = estado(p);
        e.espacios.iter().flat_map(|x| &x.sesiones).chain(&e.sin_espacio).any(|s| s.session_id == "ses-0" && s.costo_usd == Some(1.25))
    });
    assert!(ok, "el costo no llegó a /estado");
}

#[test]
fn cabecera_pane_llega_a_estado() {
    let d = demonio("pane", &cat9(), 30);
    let host = format!("Host: 127.0.0.1:{}", d.puerto);
    let cuerpo = br#"{"session_id":"ses-p","cwd":"/home/u/esp-0"}"#;
    assert_eq!(http_con(d.puerto, "POST", "/statusline", cuerpo, &[&host, "X-Dak-Pane: 7"]).0, 200);
    let p = d.puerto;
    let panel_de = |id: &str| {
        let e = estado(p);
        e.espacios.iter().flat_map(|x| &x.sesiones).chain(&e.sin_espacio).find(|s| s.session_id == id).map(|s| s.panel)
    };
    assert!(esperar(Duration::from_millis(500), || panel_de("ses-p") == Some(Some(7))), "el panel no llegó a /estado");
    // Cabecera inválida: no se asigna panel.
    let cuerpo = br#"{"session_id":"ses-q"}"#;
    assert_eq!(http_con(d.puerto, "POST", "/statusline", cuerpo, &[&host, "X-Dak-Pane: abc"]).0, 200);
    assert!(esperar(Duration::from_millis(500), || panel_de("ses-q") == Some(None)));
    // El panel 0 está reservado al demonio: tampoco se asigna.
    let cuerpo = br#"{"session_id":"ses-r"}"#;
    assert_eq!(http_con(d.puerto, "POST", "/statusline", cuerpo, &[&host, "X-Dak-Pane: 0"]).0, 200);
    assert!(esperar(Duration::from_millis(500), || panel_de("ses-r") == Some(None)));
}

#[test]
fn statusline_invalida_senala_fuente() {
    let d = demonio("invalida", &cat9(), 30);
    assert_eq!(http(d.puerto, "POST", "/statusline", b"no es json").0, 200);
    let p = d.puerto;
    assert!(esperar(Duration::from_millis(500), || estado(p)
        .fuentes
        .iter()
        .any(|f| f.fuente == Fuente::StatusLine && f.estado != EstadoFuente::Ok && f.detalle.is_some())));
}

#[test]
fn proveedor_roto_conserva_ultimo() {
    let dir = dir_temp("hito");
    let hito = dir.join("ya");
    let script = format!(
        "[\"sh\", \"-c\", \"if [ -e {m} ]; then exit 1; else touch {m}; cat {f}; fi\"]",
        m = hito.display(),
        f = fixture("espacios-9.json")
    );
    let d = demonio("roto", &script, 1);
    let p = d.puerto;
    assert!(esperar(Duration::from_secs(2), || estado(p).espacios.len() == 9), "no cargó los 9 espacios");
    let roto = esperar(Duration::from_secs(5), || {
        estado(p).fuentes.iter().any(|f| f.fuente == Fuente::Espacios && f.estado == EstadoFuente::Error)
    });
    assert!(roto, "Espacios no quedó en Error");
    assert_eq!(estado(p).espacios.len(), 9, "se perdieron los espacios");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn segundo_dakd_sale_0() {
    let d = demonio("doble", &cat9(), 30);
    let dir2 = dir_temp("doble2");
    let mut h = lanzar_con_salida(d.puerto, &dir2, "", Stdio::piped());
    let st = h.wait().unwrap();
    let mut out = String::new();
    h.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    assert_eq!(st.code(), Some(0));
    assert!(out.contains("dakd ya está corriendo"), "salida: {out}");
    let _ = std::fs::remove_dir_all(dir2);
}

#[test]
fn puerto_ocupado_por_otro_sale_1() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let puerto = l.local_addr().unwrap().port();
    let dir = dir_temp("otro");
    let mut h = lanzar_en(puerto, &dir, "");
    let st = h.wait().unwrap();
    assert_eq!(st.code(), Some(1));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn solo_loopback() {
    let l = dakd::servidor::ligar(0).unwrap();
    let ip = l.local_addr().unwrap();
    assert!(ip.ip().is_loopback());
    assert_eq!(ip.ip().to_string(), "127.0.0.1");
}

#[test]
fn registro_rota_con_tope() {
    let dir = dir_temp("log");
    let r = dakd::registro::Registro::new(&dir, 200);
    for i in 0..20 {
        r.escribir(&format!("linea {i} con algo de relleno"));
    }
    assert!(std::fs::metadata(dir.join("dakd.log")).unwrap().len() <= 200);
    assert!(dir.join("dakd.log.1").exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn proveedor_roto_es_error_no_formato() {
    // Falla siempre, desde el primer sondeo (cada 1 s): tras 4 fallos sigue en Error.
    let d = demonio("siempre-roto", "[\"false\"]", 1);
    std::thread::sleep(Duration::from_millis(3500));
    let e = estado(d.puerto);
    let f = e.fuentes.iter().find(|f| f.fuente == Fuente::Espacios).unwrap();
    assert_eq!(f.estado, EstadoFuente::Error);
}

#[test]
fn cliente_callado_no_bloquea() {
    let d = demonio("callado", &cat9(), 30);
    let addr = SocketAddr::from(([127, 0, 0, 1], d.puerto));
    let mut abiertas = vec![];
    for _ in 0..8 {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(b"POST /hook HTTP/1.1\r\nContent-Length: 100\r\n\r\n").unwrap();
        abiertas.push(s);
    }
    let t = Instant::now();
    let (c, _) = http(d.puerto, "GET", "/salud", &[]);
    assert_eq!(c, 200);
    assert!(t.elapsed() < Duration::from_secs(3), "tardó {:?}", t.elapsed());
    drop(abiertas);
}

fn post_chunked_crudo(puerto: u16, ruta: &str, trozos: &[&[u8]]) -> u16 {
    let addr = SocketAddr::from(([127, 0, 0, 1], puerto));
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let _ = s.write_all(format!("POST {ruta} HTTP/1.1\r\nConnection: close\r\nTransfer-Encoding: chunked\r\n\r\n").as_bytes());
    for t in trozos {
        let _ = s.write_all(format!("{:x}\r\n", t.len()).as_bytes());
        let _ = s.write_all(t);
        let _ = s.write_all(b"\r\n");
        std::thread::sleep(Duration::from_millis(30));
    }
    let _ = s.write_all(b"0\r\n\r\n");
    let mut r = String::new();
    let _ = s.read_to_string(&mut r);
    r.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0)
}

#[test]
fn post_chunked() {
    // El cuerpo completo llega al intérprete: una status line enviada en dos trozos
    // (POST /v1/metrics no deja rastro, así que se comprueba por /statusline).
    let d = demonio("chunked", &cat9(), 30);
    assert_eq!(post_chunked_crudo(d.puerto, "/v1/metrics", &[b"{\"a\":", b"1}"]), 200);
    let c = post_chunked_crudo(
        d.puerto,
        "/statusline",
        &[br#"{"session_id":"ses-0","cwd":"/home/u/esp-0","#, br#""cost":{"total_cost_usd":2.5}}"#],
    );
    assert_eq!(c, 200);
    let p = d.puerto;
    assert!(esperar(Duration::from_millis(500), || {
        let e = estado(p);
        e.espacios.iter().flat_map(|x| &x.sesiones).chain(&e.sin_espacio).any(|s| s.session_id == "ses-0" && s.costo_usd == Some(2.5))
    }));
}

#[test]
fn chunked_enorme_413() {
    let d = demonio("chunked-413", &cat9(), 30);
    let grande = vec![b' '; 600 * 1024];
    assert_eq!(post_chunked_crudo(d.puerto, "/hook", &[&grande, &grande, &grande]), 413);
    // Un solo trozo que ya anuncia más que el tope.
    assert_eq!(post_chunked_crudo(d.puerto, "/hook", &[&vec![b' '; 2 * 1024 * 1024]]), 413);
}

#[test]
fn goteo_tras_413_no_retiene() {
    let d = demonio("goteo", &cat9(), 30);
    let addr = SocketAddr::from(([127, 0, 0, 1], d.puerto));
    let mut s = TcpStream::connect(addr).unwrap();
    s.write_all(b"POST /hook HTTP/1.1\r\nContent-Length: 2097152\r\n\r\n").unwrap();
    let t = Instant::now();
    // Mientras el servidor siga drenando, las escrituras funcionan; al cerrar, fallan.
    let mut cerrada = false;
    while t.elapsed() < Duration::from_secs(5) {
        if s.write_all(b"x").is_err() {
            cerrada = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(cerrada && t.elapsed() < Duration::from_secs(2), "cerró tras {:?} (cerrada={cerrada})", t.elapsed());
}

fn demonio_captura(etiqueta: &str, captura: bool) -> Demonio {
    let dir = dir_temp(etiqueta);
    let puerto = puerto_libre();
    let toml = format!("captura = {captura}\n[espacios]\nlistar = []\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"true\"]\n");
    let hijo = lanzar_en(puerto, &dir, &toml);
    let d = Demonio { hijo, puerto, dir };
    esperar_salud(puerto);
    d
}

#[test]
fn captura_guarda_por_ruta() {
    use std::os::unix::fs::PermissionsExt;
    let d = demonio_captura("capt-on", true);
    assert_eq!(http(d.puerto, "POST", "/hook", br#"{"a": 1}"#).0, 200);
    assert_eq!(http(d.puerto, "POST", "/v1/metrics", b"\xff\x00no-json").0, 200);
    let caps = d.dir.join("estado/capturas");
    let hooks = caps.join("hooks.jsonl");
    let metrics = caps.join("otlp-metrics.jsonl");
    assert!(esperar(Duration::from_secs(3), || hooks.exists() && metrics.exists()
        && std::fs::read_to_string(&metrics).map(|t| t.ends_with('\n')).unwrap_or(false)));
    let h = std::fs::read_to_string(&hooks).unwrap();
    assert_eq!(h.lines().count(), 1);
    assert_eq!(h.trim(), r#"{"a":1}"#);
    let m = std::fs::read_to_string(&metrics).unwrap();
    assert_eq!(m.lines().count(), 1);
    let v: serde_json::Value = serde_json::from_str(m.trim()).unwrap();
    assert!(v["crudo_omitido"].is_number() && v.get("crudo").is_none(), "{v}");
    let modo = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(modo(&caps), 0o700);
    assert_eq!(modo(&hooks), 0o600);
    assert_eq!(modo(&metrics), 0o600);
}

/// Todo archivo bajo `raiz` (sin seguir enlaces) cuyo contenido incluya alguno de `pistas`.
fn archivos_con(raiz: &Path, pistas: &[&str]) -> Vec<PathBuf> {
    let mut halladas = vec![];
    let mut pendientes = vec![raiz.to_path_buf()];
    while let Some(d) = pendientes.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                pendientes.push(p);
            } else if t.is_file() {
                let b = std::fs::read(&p).unwrap_or_default();
                let texto = String::from_utf8_lossy(&b);
                if pistas.iter().any(|m| texto.contains(m)) {
                    halladas.push(p);
                }
            }
        }
    }
    halladas
}

/// Privacidad: el texto del pedido vive solo en la memoria de dakd (y sale únicamente por el socket Unix
/// al suscribirse al flujo de una sesión). Con la captura activada no llega al archivo de captura, ni al
/// registro, ni a ningún otro archivo, ni a `GET /estado`.
#[test]
fn prompt_no_va_a_captura() {
    let d = demonio_captura("capt-prompt", true);
    let hook = |v: serde_json::Value| assert_eq!(http(d.puerto, "POST", "/hook", v.to_string().as_bytes()).0, 200);
    let sid = "sesion-privacidad";
    hook(serde_json::json!({"session_id": sid, "hook_event_name": "SessionStart", "cwd": "/ruta/inventada"}));
    hook(serde_json::json!({"session_id": sid, "hook_event_name": "UserPromptSubmit", "prompt": "PISTA-PEDIDO arregla algo inventado"}));
    let visible = || {
        let (_, b) = http(d.puerto, "GET", "/estado", &[]);
        String::from_utf8_lossy(&b).to_string()
    };
    // El pedido llegó al almacén (hay un evento en la línea) pero el HTTP nunca lleva textos.
    assert!(esperar(Duration::from_secs(5), || visible().contains(r#""tipo":"pedido""#)), "{}", visible());
    assert!(!visible().contains("PISTA-PEDIDO"), "GET /estado no debe llevar el texto del pedido");
    // La captura sí escribió algo (la forma del cuerpo), pero ningún archivo del demonio lleva el texto.
    assert!(esperar(Duration::from_secs(3), || std::fs::read_to_string(d.dir.join("estado/capturas/hooks.jsonl")).map(|t| t.lines().count() >= 2).unwrap_or(false)));
    assert_eq!(archivos_con(&d.dir, &["PISTA-PEDIDO"]), Vec::<PathBuf>::new());
}

/// Privacidad: los resúmenes de herramientas, la descripción de los subagentes y su resultado viven solo en la memoria de dakd.
/// Con la captura activada no llegan al archivo de captura, ni al registro, ni a ningún otro archivo, ni a `GET /estado`.
#[test]
fn http_estado_sin_textos() {
    let d = demonio_captura("capt-resumenes", true);
    let hook = |v: serde_json::Value| assert_eq!(http(d.puerto, "POST", "/hook", v.to_string().as_bytes()).0, 200);
    let sid = "sesion-privacidad";
    hook(serde_json::json!({"session_id": sid, "hook_event_name": "SessionStart", "cwd": "/ruta/inventada"}));
    hook(serde_json::json!({"session_id": sid, "hook_event_name": "UserPromptSubmit", "prompt": "PISTA-PEDIDO arregla algo inventado"}));
    hook(serde_json::json!({"session_id": sid, "hook_event_name": "PreToolUse", "tool_name": "Agent",
        "tool_input": {"description": "PISTA-DESCRIPCION", "subagent_type": "ayudante", "model": "opus", "prompt": "PISTA-PROMPT-AGENTE"}}));
    hook(serde_json::json!({"session_id": sid, "hook_event_name": "SubagentStart", "agent_id": "ag1", "agent_type": "ayudante"}));
    hook(serde_json::json!({"session_id": sid, "agent_id": "ag1", "agent_type": "ayudante", "hook_event_name": "PreToolUse",
        "tool_name": "Bash", "tool_input": {"command": "cargo PISTA-COMANDO", "description": "PISTA-RESUMEN-BASH"}}));
    hook(serde_json::json!({"session_id": sid, "agent_id": "ag1", "agent_type": "ayudante", "hook_event_name": "PreToolUse",
        "tool_name": "Edit", "tool_input": {"file_path": "/ruta/inventada/PISTA-ARCHIVO.rs", "old_string": "PISTA-VIEJO"}}));
    hook(serde_json::json!({"session_id": sid, "hook_event_name": "SubagentStop", "agent_id": "ag1", "agent_type": "ayudante",
        "last_assistant_message": "PISTA-RESULTADO primera linea\nsegunda"}));
    // Los datos llegaron al almacén: están en el Estado (memoria)...
    let visible = || {
        let (_, b) = http(d.puerto, "GET", "/estado", &[]);
        String::from_utf8_lossy(&b).to_string()
    };
    assert!(esperar(Duration::from_secs(5), || visible().contains(r#""fin_ms""#)), "{}", visible());
    let v = visible();
    for m in ["PISTA-PEDIDO", "PISTA-DESCRIPCION", "PISTA-RESUMEN-BASH", "PISTA-ARCHIVO.rs", "PISTA-RESULTADO", "PISTA-PROMPT-AGENTE", "PISTA-COMANDO", "PISTA-VIEJO"] {
        assert!(!v.contains(m), "{m} no debe salir por HTTP: {v}");
    }
    // ...y la captura sí escribió algo (forma), pero ningún archivo del demonio contiene los textos.
    assert!(d.dir.join("estado/capturas/hooks.jsonl").exists());
    let pistas = ["PISTA-PEDIDO", "PISTA-DESCRIPCION", "PISTA-RESUMEN-BASH", "PISTA-ARCHIVO", "PISTA-RESULTADO", "PISTA-COMANDO", "PISTA-VIEJO", "PISTA-PROMPT-AGENTE"];
    assert_eq!(archivos_con(&d.dir, &pistas), Vec::<PathBuf>::new());
}

#[test]
fn captura_apagada_no_escribe() {
    let d = demonio_captura("capt-off", false);
    assert_eq!(http(d.puerto, "POST", "/hook", br#"{"a":1}"#).0, 200);
    assert_eq!(http(d.puerto, "POST", "/v1/logs", b"{}").0, 200);
    // Se espera a que el aplicador procese el hook.
    assert!(esperar(Duration::from_secs(3), || {
        estado(d.puerto).fuentes.iter().any(|f| f.fuente == Fuente::Hooks && !matches!(f.estado, EstadoFuente::SinDatos))
    }));
    assert!(!d.dir.join("estado/capturas").exists());
}

#[test]
fn host_ajeno_403() {
    let d = demonio_captura("host-ajeno", false);
    for h in ["Host: evil.example", "Host: evil.example:47100", "Host: 127.0.0.1.evil.com", "Host: 192.168.1.5:80"] {
        assert_eq!(http_con(d.puerto, "GET", "/estado", &[], &[h]).0, 403, "{h}");
        assert_eq!(http_con(d.puerto, "POST", "/hook", b"{}", &[h]).0, 403, "{h}");
    }
    // Puerto que no es el del demonio.
    let otro = format!("Host: 127.0.0.1:{}", d.puerto.wrapping_add(1));
    assert_eq!(http_con(d.puerto, "GET", "/estado", &[], &[&otro]).0, 403);
}

#[test]
fn origin_403() {
    let d = demonio_captura("origin", false);
    let host = format!("Host: 127.0.0.1:{}", d.puerto);
    assert_eq!(http_con(d.puerto, "GET", "/salud", &[], &[&host, "Origin: https://x"]).0, 403);
    assert_eq!(http_con(d.puerto, "POST", "/hook", b"{}", &[&host, "Origin: null"]).0, 403);
    assert_eq!(http_con(d.puerto, "GET", "/estado", &[], &[&host, "origin: http://127.0.0.1"]).0, 403);
}

#[test]
fn host_local_ok() {
    let d = demonio_captura("host-local", false);
    let p = d.puerto;
    for h in [format!("127.0.0.1:{p}"), format!("localhost:{p}"), format!("[::1]:{p}"), format!("LocalHost:{p}")] {
        let c = format!("Host: {h}");
        assert_eq!(http_con(p, "GET", "/salud", &[], &[&c]).0, 200, "{h}");
    }
}

#[test]
fn sin_host_ok() {
    let d = demonio_captura("sin-host", false);
    assert_eq!(http_con(d.puerto, "GET", "/salud", &[], &[]).0, 200);
    assert_eq!(http_con(d.puerto, "POST", "/hook", b"{}", &[]).0, 200);
}

#[test]
fn rechazo_queda_en_log() {
    let d = demonio_captura("rechazo-log", false);
    let host = format!("Host: 127.0.0.1:{}", d.puerto);
    let largo = format!("Origin: https://{}", "x".repeat(200));
    assert_eq!(http_con(d.puerto, "POST", "/hook", b"{}", &[&host, &largo]).0, 403);
    // Dentro del mismo segundo: no se anota (máximo 1 línea por segundo).
    assert_eq!(http_con(d.puerto, "GET", "/estado", &[], &["Host: evil.example"]).0, 403);
    let log = d.dir.join("estado/dakd.log");
    let leer = || std::fs::read_to_string(&log).unwrap_or_default();
    let rech = |t: &str| t.lines().filter(|l| l.contains("rechazo 403 ruta=")).map(String::from).collect::<Vec<_>>();
    assert!(esperar(Duration::from_secs(5), || !rech(&leer()).is_empty()));
    let t = leer();
    let l = rech(&t);
    assert_eq!(l.len(), 1, "{t}");
    assert!(l[0].contains("403") && l[0].contains("/hook") && l[0].contains("origin"), "{}", l[0]);
    assert!(l[0].contains(&format!("https://{}", "x".repeat(10))));
    assert!(!l[0].contains(&"x".repeat(80)), "valor sin recortar: {}", l[0]);
    // Pasado el segundo, un rechazo por host se anota con su motivo.
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(http_con(d.puerto, "GET", "/estado", &[], &["Host: evil.example"]).0, 403);
    assert!(esperar(Duration::from_secs(3), || leer().contains("evil.example")));
    let t = leer();
    let h = t.lines().find(|l| l.contains("evil.example")).unwrap();
    assert!(h.contains("host") && h.contains("/estado"), "{h}");
}

#[test]
fn hook_con_formato_nuevo_apaga_solo_actividad() {
    let d = demonio("hook-formato", &cat9(), 30);
    let p = d.puerto;
    for _ in 0..3 {
        assert_eq!(http(p, "POST", "/hook", br#"{"forma":"nueva"}"#).0, 200);
    }
    let cuerpo = br#"{"session_id":"ses-0","cwd":"/home/u/esp-0","cost":{"total_cost_usd":2.5}}"#;
    assert_eq!(http(p, "POST", "/statusline", cuerpo).0, 200);
    let ok = esperar(Duration::from_millis(1000), || {
        let e = estado(p);
        let hooks = e.fuentes.iter().any(|f| f.fuente == Fuente::Hooks && f.estado == EstadoFuente::FormatoCambio);
        let costo = e
            .espacios
            .iter()
            .flat_map(|x| &x.sesiones)
            .chain(&e.sin_espacio)
            .any(|s| s.session_id == "ses-0" && s.costo_usd == Some(2.5));
        let status_ok = e.fuentes.iter().any(|f| f.fuente == Fuente::StatusLine && f.estado == EstadoFuente::Ok);
        hooks && costo && status_ok
    });
    assert!(ok, "Hooks debía quedar en FormatoCambio y la status line seguir dando costo");
}

#[test]
fn pedidos_formato_cambio() {
    let dir = dir_temp("pedidos-formato");
    let puerto = puerto_libre();
    let toml = format!(
        "[espacios]\nlistar = [\"cat\", \"{}\"]\n[pedidos]\nlistar = [\"echo\", \"no es json\"]\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"cat\", \"{}\"]\n[sondeo]\nespacios_s = 1\nagentes_s = 1\n",
        fixture("espacios-9.json"),
        fixture("agentes-5.json")
    );
    let hijo = lanzar_en(puerto, &dir, &toml);
    let d = Demonio { hijo, puerto, dir };
    esperar_salud(puerto);
    let ok = esperar(Duration::from_secs(10), || {
        let e = estado(d.puerto);
        let de = |f: Fuente| e.fuentes.iter().find(|x| x.fuente == f).map(|x| x.estado);
        de(Fuente::Pedidos) == Some(EstadoFuente::FormatoCambio) && de(Fuente::Espacios) == Some(EstadoFuente::Ok)
    });
    assert!(ok, "Pedidos debía quedar en FormatoCambio y Espacios en Ok");
}

#[test]
fn pedidos_llegan_a_la_proyecto_destino() {
    let toml_extra = format!("[pedidos]\nlistar = [\"cat\", \"{}\"]\n", fixture("pedidos.json"));
    let dir = dir_temp("pedidos-ok");
    let puerto = puerto_libre();
    let toml = format!(
        "[espacios]\nlistar = [\"cat\", \"{}\"]\n{toml_extra}[espacio]\nmedir = false\n[agentes]\nlistar = [\"cat\", \"{}\"]\n[sondeo]\nespacios_s = 1\nagentes_s = 1\n",
        fixture("espacios-9.json"),
        fixture("agentes-5.json")
    );
    let hijo = lanzar_en(puerto, &dir, &toml);
    let d = Demonio { hijo, puerto, dir };
    esperar_salud(puerto);
    let ok = esperar(Duration::from_secs(10), || {
        estado(d.puerto).espacios.iter().any(|x| x.slug == "esp-0" && x.pedidos.len() == 2)
    });
    assert!(ok, "esp-0 no recibió sus 2 pedidos");
}

#[test]
fn pedido_sin_destino_se_anota_una_vez() {
    let dir = dir_temp("pedido-sin-destino");
    let puerto = puerto_libre();
    let toml = format!(
        "[espacios]\nlistar = [\"cat\", \"{}\"]\n[pedidos]\nlistar = [\"cat\", \"{}\"]\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"cat\", \"{}\"]\n[sondeo]\nespacios_s = 1\nagentes_s = 1\n",
        fixture("espacios-9.json"),
        fixture("pedidos-sin-destino.json"),
        fixture("agentes-5.json")
    );
    let hijo = lanzar_en(puerto, &dir, &toml);
    let d = Demonio { hijo, puerto, dir };
    esperar_salud(puerto);
    let log = d.dir.join("estado/dakd.log");
    let leer = || std::fs::read_to_string(&log).unwrap_or_default();
    assert!(esperar(Duration::from_secs(10), || leer().contains("pedido sin destino")), "no se anotó");
    std::thread::sleep(Duration::from_millis(3500)); // varios sondeos más
    let t = leer();
    let n = t.lines().filter(|l| l.contains("pedido sin destino") && l.contains("T-90")).count();
    assert_eq!(n, 1, "{t}");
}

fn toml_equipos(extra: &str) -> String {
    format!(
        "[espacios]\nlistar = [\"cat\", \"{}\"]\n[pedidos]\nlistar = []\n[espacio]\nmedir = false\n[agentes]\nlistar = [\"cat\", \"{}\"]\n[sondeo]\nespacios_s = 1\nagentes_s = 1\n{extra}",
        fixture("espacios-9.json"),
        fixture("agentes-5.json")
    )
}

#[test]
fn equipos_llegan_a_la_sesion_lider() {
    let dir = dir_temp("equipos-ok");
    let eq = dir.join(".claude/teams/mi-equipo");
    std::fs::create_dir_all(&eq).unwrap();
    std::fs::write(eq.join("config.json"), r#"{"leadSessionId":"ses-0","members":[{"name":"lider","agentType":"team-lead"},{"name":"ayudante"}]}"#).unwrap();
    std::fs::create_dir_all(dir.join(".claude/tasks/mi-equipo")).unwrap();
    std::fs::write(dir.join(".claude/tasks/mi-equipo/1.json"), r#"{"status":"pending","description":"nada"}"#).unwrap();
    std::fs::write(dir.join(".claude/tasks/mi-equipo/2.json"), r#"{"status":"completed"}"#).unwrap();
    let puerto = puerto_libre();
    let hijo = lanzar_en(puerto, &dir, &toml_equipos("equipos_s = 1\n"));
    let d = Demonio { hijo, puerto, dir };
    esperar_salud(puerto);
    let ok = esperar(Duration::from_secs(10), || {
        let e = estado(d.puerto);
        e.espacios.iter().flat_map(|x| x.sesiones.iter()).chain(e.sin_espacio.iter()).any(|s| {
            s.session_id == "ses-0" && s.equipo.as_ref().is_some_and(|q| q.miembros == ["lider", "ayudante"] && (q.tareas_abiertas, q.tareas_hechas) == (1, 1))
        })
    });
    assert!(ok, "ses-0 no recibió su equipo");
}

#[test]
fn sin_carpetas_de_equipos_la_fuente_sigue_sin_datos() {
    let dir = dir_temp("equipos-sin");
    let puerto = puerto_libre();
    let hijo = lanzar_en(puerto, &dir, &toml_equipos("equipos_s = 1\n"));
    let d = Demonio { hijo, puerto, dir };
    esperar_salud(puerto);
    // Espera a que el sondeo de agentes ya haya corrido y deja pasar varias vueltas de equipos.
    assert!(esperar(Duration::from_secs(10), || estado(d.puerto).fuentes.iter().any(|f| f.fuente == Fuente::Agentes && f.estado == EstadoFuente::Ok)));
    std::thread::sleep(Duration::from_millis(2500));
    let e = estado(d.puerto);
    let f = e.fuentes.iter().find(|f| f.fuente == Fuente::Equipos).unwrap();
    assert_eq!((f.estado, f.detalle.as_deref()), (EstadoFuente::SinDatos, None));
}

#[test]
fn equipos_formato_cambio_no_toca_las_demas() {
    let dir = dir_temp("equipos-raro");
    let eq = dir.join(".claude/teams/roto");
    std::fs::create_dir_all(&eq).unwrap();
    std::fs::write(eq.join("config.json"), "esto no es json").unwrap();
    let puerto = puerto_libre();
    let hijo = lanzar_en(puerto, &dir, &toml_equipos("equipos_s = 1\n"));
    let d = Demonio { hijo, puerto, dir };
    esperar_salud(puerto);
    let ok = esperar(Duration::from_secs(15), || {
        let e = estado(d.puerto);
        let de = |f: Fuente| e.fuentes.iter().find(|x| x.fuente == f).map(|x| x.estado);
        de(Fuente::Equipos) == Some(EstadoFuente::FormatoCambio) && de(Fuente::Espacios) == Some(EstadoFuente::Ok) && de(Fuente::Agentes) == Some(EstadoFuente::Ok)
    });
    assert!(ok, "Equipos debía quedar en FormatoCambio sin tocar Espacios ni Agentes");
}

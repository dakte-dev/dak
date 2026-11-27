use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use dakd::almacen::Umbrales;
use dakd::fuentes::statusline::interpretar;

#[path = "../src/linea.rs"]
mod linea;

fn fixture(n: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../dakd/tests/fixtures").join(n)).unwrap()
}

fn texto(json: &[u8]) -> String {
    linea::formatear(&interpretar(json).unwrap(), &Umbrales::default())
}

fn json_pct(p: u32) -> Vec<u8> {
    format!(r#"{{"session_id":"s","cost":{{"total_cost_usd":4.1}},"context_window":{{"used_percentage":{p}}},"rate_limits":{{"five_hour":{{"used_percentage":38,"resets_at":1}}}}}}"#).into_bytes()
}

#[test]
fn linea_completa() {
    assert_eq!(texto(&json_pct(52)), "contexto 52% · ≈$4,10 · 5h 38%");
    assert_eq!(texto(&fixture("statusline-limites.json")), "contexto 46% · ≈$1,50 · 5h 24%");
}

#[test]
fn linea_sin_datos() {
    assert_eq!(texto(&fixture("statusline-inicio.json")), "≈$0,00");
}

#[test]
fn alerta_en_linea() {
    let t = texto(&json_pct(61));
    assert!(t.ends_with(" · ⚠ conversación larga: abre una nueva"), "{t}");
    assert!(!texto(&json_pct(59)).contains('⚠'));
}

fn json_tokens(pct: Option<&str>, tokens: u64) -> Vec<u8> {
    let pct = pct.map(|p| format!(r#""used_percentage":{p},"#)).unwrap_or_default();
    format!(r#"{{"session_id":"s","context_window":{{{pct}"current_usage":{{"input_tokens":{tokens}}}}}}}"#).into_bytes()
}

const AVISO: &str = "⚠";

#[test]
fn umbral_pct_exacto() {
    assert!(texto(&json_pct_dec("60.0")).contains(AVISO), "60,0 % activa");
    assert!(!texto(&json_pct_dec("59.9")).contains(AVISO), "59,9 % no activa");
}

fn json_pct_dec(p: &str) -> Vec<u8> {
    format!(r#"{{"session_id":"s","context_window":{{"used_percentage":{p}}}}}"#).into_bytes()
}

#[test]
fn umbral_tokens_exacto() {
    assert!(texto(&json_tokens(None, 150_000)).contains(AVISO), "150000 activa");
    assert!(!texto(&json_tokens(None, 149_999)).contains(AVISO), "149999 no activa");
}

#[test]
fn alerta_solo_por_tokens() {
    // Porcentaje bajo, pero tokens por encima del umbral.
    let t = texto(&json_tokens(Some("10"), 200_000));
    assert!(t.contains("contexto 10%"), "{t}");
    assert!(t.ends_with(" · ⚠ conversación larga: abre una nueva"), "{t}");
}

struct Entorno {
    dir: PathBuf,
}
impl Entorno {
    fn nuevo(nombre: &str, puerto: u16) -> Self {
        let dir = std::env::temp_dir().join(format!("dak-sl-{nombre}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".config/dak")).unwrap();
        std::fs::write(dir.join(".config/dak/config.toml"), format!("puerto = {puerto}\n")).unwrap();
        Entorno { dir }
    }
    fn ejecutar(&self, dakd: Option<&Path>, entrada: &[u8]) -> (String, Option<i32>, Duration) {
        self.ejecutar_con_pane(dakd, entrada, None)
    }
    fn ejecutar_con_pane(&self, dakd: Option<&Path>, entrada: &[u8], pane: Option<&str>) -> (String, Option<i32>, Duration) {
        let mut c = Command::new(env!("CARGO_BIN_EXE_dak-statusline"));
        match pane {
            Some(p) => c.env("DAK_PANE_ID", p),
            None => c.env_remove("DAK_PANE_ID"),
        };
        c.env("HOME", &self.dir).env("DAK_ESTADO_DIR", self.dir.join("estado"));
        if let Some(d) = dakd {
            c.env("DAK_DAKD", d);
        } else {
            c.env("DAK_DAKD", "/bin/true");
        }
        let t = Instant::now();
        let mut h = c.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        h.stdin.take().unwrap().write_all(entrada).unwrap();
        let o = h.wait_with_output().unwrap();
        (String::from_utf8(o.stdout).unwrap(), o.status.code(), t.elapsed())
    }
}
impl Drop for Entorno {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn puerto_libre() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

#[test]
fn sin_demonio_imprime_igual() {
    let e = Entorno::nuevo("sin", puerto_libre());
    let (out, code, t) = e.ejecutar(None, &json_pct(52));
    assert_eq!(out, "contexto 52% · ≈$4,10 · 5h 38%\n");
    assert_eq!(code, Some(0));
    assert!(t < Duration::from_millis(500), "{t:?}");
}

#[test]
fn reenvia_al_demonio() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let e = Entorno::nuevo("fwd", l.local_addr().unwrap().port());
    let h = std::thread::spawn(move || {
        use std::io::Read;
        let (mut s, _) = l.accept().unwrap();
        let mut b = vec![0u8; 4096];
        let n = s.read(&mut b).unwrap();
        let _ = s.write_all(b"HTTP/1.0 204 No Content\r\n\r\n");
        String::from_utf8_lossy(&b[..n]).into_owned()
    });
    let (out, code, _) = e.ejecutar(None, &json_pct(10));
    assert_eq!(code, Some(0));
    assert!(out.starts_with("contexto 10%"));
    let req = h.join().unwrap();
    assert!(req.starts_with("POST /statusline HTTP/1."), "{req}");
    assert!(req.contains("\"session_id\""));
}

/// Servidor falso: devuelve la petición que recibió el reenvío con ese `DAK_PANE_ID`.
fn peticion_con_pane(nombre: &str, pane: Option<&str>) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let e = Entorno::nuevo(nombre, l.local_addr().unwrap().port());
    let h = std::thread::spawn(move || {
        use std::io::Read;
        let (mut s, _) = l.accept().unwrap();
        let mut b = vec![0u8; 4096];
        let n = s.read(&mut b).unwrap();
        let _ = s.write_all(b"HTTP/1.0 204 No Content\r\n\r\n");
        String::from_utf8_lossy(&b[..n]).into_owned()
    });
    e.ejecutar_con_pane(None, &json_pct(10), pane);
    h.join().unwrap()
}

#[test]
fn statusline_envia_pane() {
    let req = peticion_con_pane("pane7", Some("7"));
    assert!(req.contains("\r\nX-Dak-Pane: 7\r\n"), "{req}");
}

#[test]
fn statusline_no_envia_pane_invalido() {
    for (n, v) in [("pane-sin", None), ("pane-abc", Some("abc")), ("pane-neg", Some("-1")), ("pane-vacio", Some("")), ("pane-cero", Some("0"))] {
        let req = peticion_con_pane(n, v);
        assert!(!req.to_ascii_lowercase().contains("x-dak-pane"), "{v:?}: {req}");
    }
}

#[test]
fn arranca_dakd_una_vez() {
    let e = Entorno::nuevo("arr", puerto_libre());
    let hito = e.dir.join("lanzado.txt");
    let script = e.dir.join("falso-dakd.sh");
    std::fs::write(&script, format!("#!/bin/sh\necho x >> {}\n", hito.display())).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    for _ in 0..2 {
        let (_, code, _) = e.ejecutar(Some(&script), &json_pct(10));
        assert_eq!(code, Some(0));
    }
    std::thread::sleep(Duration::from_millis(500));
    let n = std::fs::read_to_string(&hito).unwrap().lines().count();
    assert_eq!(n, 1);
    assert!(e.dir.join("estado/arranque").exists());
}

//! Memoria por sesión sobre un `/proc` falso en un directorio temporal.

use dakd::almacen::SesionViva;
use dakd::memoria::{medir_arbol, medir_vivas};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct Falso(PathBuf);

impl Falso {
    fn nuevo() -> Falso {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let d = std::env::temp_dir().join(format!("dakd-mem-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Falso(d)
    }
    /// Un proceso: `comm`, `ppid`, RSS en kB y línea de comandos (argumentos separados por NUL).
    fn proc(&self, pid: u32, ppid: u32, comm: &str, rss_kb: u64, args: &[&str]) {
        let d = self.0.join(pid.to_string());
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("stat"), format!("{pid} ({comm}) S {ppid} 1 1 0 -1 0 0 0\n")).unwrap();
        fs::write(d.join("status"), format!("Name:\t{comm}\nVmRSS:\t{rss_kb} kB\nThreads:\t1\n")).unwrap();
        let mut c = Vec::new();
        for a in args {
            c.extend_from_slice(a.as_bytes());
            c.push(0);
        }
        fs::write(d.join("cmdline"), c).unwrap();
    }
    fn ruta(&self) -> &Path {
        &self.0
    }
}

impl Drop for Falso {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn pronto() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

fn viva(id: &str, pid: Option<u32>) -> SesionViva {
    SesionViva { session_id: id.into(), cwd: "/x".into(), nombre: None, ocupada: false, pid }
}

#[test]
fn arbol_suma_rss() {
    let f = Falso::nuevo();
    f.proc(100, 1, "claude", 200 * 1024, &["claude"]);
    f.proc(101, 100, "node", 100 * 1024, &["node", "x.js"]);
    f.proc(102, 101, "node", 50 * 1024, &["node", "y.js"]); // nieto: cuenta con su hijo
    f.proc(103, 100, "bash", 10 * 1024, &["bash"]);
    f.proc(200, 1, "otro", 999 * 1024, &["otro"]); // ajeno al árbol
    let m = medir_arbol(f.ruta(), 100, pronto()).unwrap();
    assert!((m.total_mb - 360.0).abs() < 0.01, "{m:?}");
    let por_nombre = |n: &str| m.procesos.iter().find(|p| p.nombre == n).map(|p| p.mb);
    assert_eq!(por_nombre("node"), Some(150.0));
    assert_eq!(por_nombre("bash"), Some(10.0));
    assert_eq!(por_nombre("claude"), Some(200.0));
    assert!(m.procesos.windows(2).all(|w| w[0].mb >= w[1].mb), "de mayor a menor");
}

#[test]
fn mcp_detectado() {
    let f = Falso::nuevo();
    f.proc(100, 1, "claude", 1024, &["claude"]);
    f.proc(101, 100, "npm exec @upstash", 60 * 1024, &["npm", "exec", "@upstash/context7-mcp@1.0.3"]);
    f.proc(102, 100, "node", 40 * 1024, &["node", "/opt/srv/mcp-server/index.js"]);
    f.proc(103, 100, "uvx", 30 * 1024, &["uvx", "mcp-server-fetch"]);
    f.proc(104, 100, "node", 20 * 1024, &["node", "build.js"]);
    let m = medir_arbol(f.ruta(), 100, pronto()).unwrap();
    let p = |mb: f32| m.procesos.iter().find(|p| p.mb == mb).unwrap();
    assert_eq!((p(60.0).nombre.as_str(), p(60.0).es_mcp), ("context7 (mcp)", true));
    assert_eq!((p(40.0).nombre.as_str(), p(40.0).es_mcp), ("node (mcp)", true));
    assert_eq!((p(30.0).nombre.as_str(), p(30.0).es_mcp), ("fetch (mcp)", true));
    assert_eq!((p(20.0).nombre.as_str(), p(20.0).es_mcp), ("node", false));
}

#[test]
fn nombre_sin_argumentos() {
    let f = Falso::nuevo();
    f.proc(100, 1, "claude", 1024, &["claude"]);
    f.proc(101, 100, "npx", 10 * 1024, &["npx", "-y", "@upstash/context7-mcp", "--api-key=sk-ant-SECRETO1"]);
    f.proc(102, 100, "node", 11 * 1024, &["node", "srv-mcp", "token=SECRETO2", "password", "SECRETO3"]);
    f.proc(103, 100, "curl", 12 * 1024, &["curl", "https://user:SECRETO4@host/mcp?key=SECRETO5"]);
    f.proc(104, 100, "python3", 13 * 1024, &["python3", "-m", "mcp_secret_server", "--secret=SECRETO6"]);
    f.proc(105, 100, "tool", 14 * 1024, &["tool", "--password=SECRETO7", "mcp-token-abc"]);
    f.proc(106, 100, "sh", 15 * 1024, &["sh", "-c", "run --token=SECRETO8 mcp"]);
    let m = medir_arbol(f.ruta(), 100, pronto()).unwrap();
    let json = serde_json::to_string(&m).unwrap().to_lowercase();
    for malo in ["secreto", "sk-ant", "token", "key", "secret", "password", "user", "api", "=", "://"] {
        assert!(!json.contains(malo), "salió `{malo}`: {json}");
    }
    let n = |mb: f32| m.procesos.iter().find(|p| p.mb == mb).unwrap().nombre.clone();
    assert_eq!(n(10.0), "context7 (mcp)");
    assert_eq!(n(11.0), "srv (mcp)");
    assert_eq!(n(12.0), "curl (mcp)");
    assert_eq!(n(13.0), "python3 (mcp)");
}

#[test]
fn sin_pid_sin_memoria() {
    let f = Falso::nuevo();
    f.proc(100, 1, "claude", 1024, &["claude"]);
    let r = medir_vivas(f.ruta(), &[viva("a", None), viva("b", Some(100)), viva("c", Some(4242))], pronto());
    assert_eq!(r.get("a"), Some(&None), "sin pid no hay memoria");
    assert!(r["b"].is_some());
    assert_eq!(r.get("c"), Some(&None), "pid que ya no existe");
}

#[test]
fn proceso_que_desaparece_no_es_error() {
    let f = Falso::nuevo();
    f.proc(100, 1, "claude", 100 * 1024, &["claude"]);
    f.proc(101, 100, "node", 0, &["node"]);
    fs::remove_file(f.ruta().join("101").join("status")).unwrap(); // se fue tras listarse
    f.proc(102, 100, "bash", 5 * 1024, &["bash"]);
    fs::create_dir(f.ruta().join("103")).unwrap(); // sin stat
    fs::write(f.ruta().join("self"), "x").unwrap();
    let m = medir_arbol(f.ruta(), 100, pronto()).unwrap();
    assert!((m.total_mb - 105.0).abs() < 0.01, "{m:?}");
}

#[test]
fn pss_en_vez_de_rss_y_rss_de_respaldo() {
    let f = Falso::nuevo();
    f.proc(100, 1, "claude", 300 * 1024, &["claude"]);
    f.proc(101, 100, "node", 200 * 1024, &["node"]);
    f.proc(102, 100, "bash", 10 * 1024, &["bash"]);
    // Pss mucho menor que RSS (paginas compartidas); `bash` no tiene smaps_rollup.
    fs::write(f.ruta().join("100/smaps_rollup"), "00400000-7fff Rss: 307200 kB\nPss:              100000 kB\nPss_Anon: 5 kB\n").unwrap();
    fs::write(f.ruta().join("101/smaps_rollup"), "Rss: 204800 kB\nPss:\t50000 kB\n").unwrap();
    let m = medir_arbol(f.ruta(), 100, pronto()).unwrap();
    let kb = |n: &str| m.procesos.iter().find(|p| p.nombre == n).unwrap().mb * 1024.0;
    assert!((kb("claude") - 100000.0).abs() < 1.0 && (kb("node") - 50000.0).abs() < 1.0, "{m:?}");
    assert!((kb("bash") - 10240.0).abs() < 1.0, "respaldo VmRSS: {m:?}");
}

#[test]
fn tope_de_tiempo() {
    let f = Falso::nuevo();
    f.proc(100, 1, "claude", 1024, &["claude"]);
    let pasado = Instant::now() - Duration::from_secs(1);
    assert!(medir_arbol(f.ruta(), 100, pasado).is_none());
    // Cortada por tiempo: la sesion no aparece en el mapa (quien llama conserva su valor).
    assert!(medir_vivas(f.ruta(), &[viva("a", Some(100))], pasado).is_empty());
}

#[test]
fn muchos_hijos_se_agrupan() {
    let f = Falso::nuevo();
    f.proc(100, 1, "claude", 1024, &["claude"]);
    for i in 0..12u32 {
        f.proc(101 + i, 100, "bash", 1024, &["bash"]);
    }
    let m = medir_arbol(f.ruta(), 100, pronto()).unwrap();
    assert_eq!(m.procesos.len(), 9);
    assert_eq!(m.procesos.last().unwrap().nombre, "otros (5)");
    assert!((m.total_mb - 13.0).abs() < 0.01);
}

#[test]
fn el_pid_viene_de_claude_agents() {
    let json = br#"[{"pid": 123, "kind": "interactive", "sessionId": "s1", "status": "idle"},
                    {"kind": "interactive", "sessionId": "s2", "status": "idle"}]"#;
    let v = dakd::fuentes::agentes::interpretar(json).unwrap();
    assert_eq!((v[0].pid, v[1].pid), (Some(123), None));
}

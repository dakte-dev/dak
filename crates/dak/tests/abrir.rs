mod comun;
use dak::abrir;
use dakd::config::Config;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Command;

#[test]
fn argv_sustituye_slug() {
    assert!(abrir::argv(&Config::default(), "granito").is_empty(), "por defecto no hay orden externa");
    let mut c = Config::default();
    c.espacios_abrir = Some(["lanzador", "abrir", "{slug}"].map(String::from).to_vec());
    assert_eq!(abrir::argv(&c, "granito"), ["lanzador", "abrir", "granito"]);
}

#[test]
fn un_proyecto_de_la_configuracion_se_abre_en_su_carpeta_con_su_orden() {
    let mut c = Config::default();
    c.proyectos = vec![dakd::proyectos::Proyecto { nombre: "Faro".into(), slug: "faro".into(), carpeta: "/home/u/faro".into(), abrir: vec!["claude".into(), "--model".into(), "opus".into()], retomar: vec![] }];
    assert_eq!(abrir::argv(&c, "faro"), ["claude", "--model", "opus"]);
    assert_eq!(abrir::carpeta(&c, "faro").as_deref(), Some("/home/u/faro"));
    assert_eq!(abrir::carpeta(&c, "otro"), None);
    // con proyectos en la configuración, `espacios.abrir` no se usa
    assert!(abrir::argv(&c, "otro").is_empty());
}

#[test]
fn wt_argv() {
    let cmd: Vec<String> = ["lanzador", "abrir", "granito"].map(String::from).to_vec();
    let a = abrir::wt_argv("Granito", Some("Ubuntu"), "/bin/zsh", &cmd, "~");
    assert_eq!(
        a,
        ["wt.exe", "-w", "0", "new-tab", "--title", "Granito", "wsl.exe", "-d", "Ubuntu", "--cd", "~", "--", "/bin/zsh", "-ic", "lanzador abrir granito"]
    );
    // la carpeta de un proyecto de la configuración
    assert_eq!(abrir::wt_argv("Granito", None, "bash", &cmd, "/home/u/tienda")[7..9], ["--cd", "/home/u/tienda"]);
    // sin distro no hay -d
    let a = abrir::wt_argv("Granito", None, "bash", &cmd, "~");
    assert!(!a.contains(&"-d".to_string()));
    // el comando se entrecomilla si hace falta
    let cmd: Vec<String> = ["lanzador", "abrir", "a b;c"].map(String::from).to_vec();
    assert_eq!(abrir::wt_argv("x", None, "bash", &cmd, "~").last().unwrap(), "lanzador abrir 'a b;c'");
}

#[test]
fn shell_por_defecto() {
    assert_eq!(abrir::shell(Some("/bin/zsh".into())), "/bin/zsh");
    assert_eq!(abrir::shell(Some("".into())), "bash");
    assert_eq!(abrir::shell(None), "bash");
}

// ---- binario: servidor falso de dakd ----

/// dakd falso: `ventana` decide el campo de /salud; los `POST /control` se anotan en `recibidos`.
fn servidor_falso_con(ventana: impl Fn() -> bool + Send + 'static, recibidos: std::sync::mpsc::Sender<String>) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let p = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            let mut b = [0u8; 4096];
            let n = s.read(&mut b).unwrap_or(0);
            let r = String::from_utf8_lossy(&b[..n]).into_owned();
            let cuerpo = if r.starts_with("GET /estado") {
                serde_json::to_string(&comun::completo()).unwrap()
            } else if r.starts_with("POST /control") {
                let _ = recibidos.send(r.split("\r\n\r\n").nth(1).unwrap_or("").to_string());
                String::new()
            } else {
                format!(r#"{{"version":"0","pid":1,"ventana":{}}}"#, ventana())
            };
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{cuerpo}", cuerpo.len());
        }
    });
    p
}

fn servidor_falso() -> u16 {
    servidor_falso_con(|| true, std::sync::mpsc::channel().0)
}

struct Casa(PathBuf);
impl Casa {
    fn nueva(n: &str, puerto: u16, abrir: &str) -> Casa {
        let d = std::env::temp_dir().join(format!("dak-t9-{n}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join(".config/dak")).unwrap();
        std::fs::write(d.join(".config/dak/config.toml"), format!("puerto = {puerto}\n[espacios]\nabrir = {abrir}\n")).unwrap();
        Casa(d)
    }
    fn dak(&self, args: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_dak"))
            .args(args)
            .env("HOME", &self.0)
            .env("DAK_ESTADO_DIR", self.0.join("estado"))
            .env("DAK_DAKD", "/bin/true")
            .output()
            .unwrap()
    }
}
impl Drop for Casa {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn proyecto_inexistente() {
    let puerto = servidor_falso();
    let casa = Casa::nueva("no", puerto, r#"["/bin/sh","-c","touch \"$HOME/lanzado\"","x","{slug}"]"#);
    let o = casa.dak(&["nada"]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("granito") && err.contains("obra"), "{err}");
    assert!(!casa.0.join("lanzado").exists());
}

#[test]
fn proyecto_existente_envia_enfocar_a_la_ventana() {
    let (tx, rx) = std::sync::mpsc::channel();
    let puerto = servidor_falso_con(|| true, tx);
    let casa = Casa::nueva("si", puerto, r#"["/bin/sh","-c","touch \"$HOME/lanzado\"","x","{slug}"]"#);
    let o = casa.dak(&["granito"]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    let c: dak_trama::Control = serde_json::from_str(&rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap()).unwrap();
    assert_eq!(c, dak_trama::Control::Enfocar { slug: "granito".into() });
    // `abrir <proyecto>` es lo mismo, y dak ya no ejecuta espacios.abrir en su terminal.
    assert_eq!(casa.dak(&["abrir", "obra"]).status.code(), Some(0));
    let c: dak_trama::Control = serde_json::from_str(&rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap()).unwrap();
    assert_eq!(c, dak_trama::Control::Enfocar { slug: "obra".into() });
    assert!(!casa.0.join("lanzado").exists());
}

#[test]
fn sin_argumentos_trae_la_ventana_si_ya_hay_una() {
    let (tx, rx) = std::sync::mpsc::channel();
    let puerto = servidor_falso_con(|| true, tx);
    let casa = Casa::nueva("traer", puerto, r#"["x"]"#);
    assert_eq!(casa.dak(&[]).status.code(), Some(0));
    let c: dak_trama::Control = serde_json::from_str(&rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap()).unwrap();
    assert_eq!(c, dak_trama::Control::Traer);
}

#[test]
fn sin_ventana_la_lanza_antes_de_enfocar() {
    let (tx, rx) = std::sync::mpsc::channel();
    let proyecto = std::env::temp_dir().join(format!("dak-t9-lanzada-{}", std::process::id()));
    let _ = std::fs::remove_file(&proyecto);
    let m = proyecto.clone();
    let puerto = servidor_falso_con(move || m.exists(), tx);
    let casa = Casa::nueva("lanza", puerto, r#"["x"]"#);
    // La "ventana" es un script que deja un rastro: tras lanzarlo, /salud dice ventana:true.
    let exe = casa.0.join("falsa-win.sh");
    std::fs::write(&exe, format!("#!/bin/sh\ntouch '{}'\n", proyecto.display())).unwrap();
    std::fs::set_permissions(&exe, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::write(
        casa.0.join(".config/dak/config.toml"),
        format!("puerto = {puerto}\n[ventana]\nexe = \"{}\"\n", exe.display()),
    )
    .unwrap();
    let o = casa.dak(&["granito"]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(proyecto.exists(), "no lanzó la ventana");
    let c: dak_trama::Control = serde_json::from_str(&rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap()).unwrap();
    assert_eq!(c, dak_trama::Control::Enfocar { slug: "granito".into() });
    let _ = std::fs::remove_file(&proyecto);
}

#[test]
fn status_imprime_resumen() {
    let puerto = servidor_falso();
    let casa = Casa::nueva("st", puerto, r#"["x"]"#);
    let o = casa.dak(&["status"]);
    assert_eq!(o.status.code(), Some(0));
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(out.lines().count(), 5, "{out}");
}

#[test]
fn status_sin_demonio_falla_sin_colgarse() {
    let p = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let casa = Casa::nueva("sd", p, r#"["x"]"#);
    let t = std::time::Instant::now();
    let o = casa.dak(&["status"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(t.elapsed() < std::time::Duration::from_secs(5));
}

#[test]
fn proyecto_anadir_escribe_en_la_configuracion_sin_demonio() {
    let casa = Casa::nueva("anadir", 1, r#"["x"]"#);
    let carpeta = casa.0.join("mi-tienda");
    std::fs::create_dir(&carpeta).unwrap();
    let o = casa.dak(&["proyecto", "a\u{f1}adir", carpeta.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(String::from_utf8_lossy(&o.stdout).contains("mi-tienda"));
    let t = std::fs::read_to_string(casa.0.join(".config/dak/config.toml")).unwrap();
    assert!(t.starts_with("puerto = 1\n[espacios]"), "lo anterior queda intacto: {t}");
    assert!(t.contains("[[proyecto]]") && t.contains("nombre = \"mi-tienda\""), "{t}");
    // Repetirlo no duplica.
    let o = casa.dak(&["proyecto", "anadir", carpeta.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&o.stdout).contains("ya estaba"), "{}", String::from_utf8_lossy(&o.stdout));
    assert_eq!(std::fs::read_to_string(casa.0.join(".config/dak/config.toml")).unwrap().matches("[[proyecto]]").count(), 1);
}

#[test]
fn proyecto_anadir_sin_carpeta_usa_la_actual_y_falla_si_no_existe() {
    let casa = Casa::nueva("anadir-cwd", 1, r#"["x"]"#);
    let o = casa.dak(&["proyecto", "anadir", "/no/existe/nada"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("no existe"));
    let carpeta = casa.0.join("actual");
    std::fs::create_dir(&carpeta).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_dak")).args(["proyecto", "anadir"]).current_dir(&carpeta).env("HOME", &casa.0).output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(std::fs::read_to_string(casa.0.join(".config/dak/config.toml")).unwrap().contains("nombre = \"actual\""));
}

#[test]
fn instalar_y_desinstalar_con_un_home_de_prueba() {
    let casa = Casa::nueva("inst-des", 47100, r#"["x"]"#);
    let o = casa.dak(&["instalar"]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    let salida = String::from_utf8_lossy(&o.stdout).into_owned();
    let ruta = casa.0.join(".config/dak/claude-settings.json");
    assert!(ruta.exists());
    for esperado in [ruta.to_str().unwrap(), "dak desinstalar", "--settings"] {
        assert!(salida.contains(esperado), "falta {esperado:?} en:\n{salida}");
    }
    let o = casa.dak(&["desinstalar"]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(!ruta.exists(), "se quitó");
    assert!(String::from_utf8_lossy(&o.stdout).contains("quitado"), "{}", String::from_utf8_lossy(&o.stdout));
    // Repetirlo no falla y lo dice.
    let o = casa.dak(&["desinstalar"]);
    assert_eq!(o.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&o.stdout).contains("no había"), "{}", String::from_utf8_lossy(&o.stdout));
}

#[test]
fn desinstalar_no_borra_un_archivo_que_no_es_de_dak() {
    let casa = Casa::nueva("des-ajeno", 47100, r#"["x"]"#);
    let ruta = casa.0.join(".config/dak/claude-settings.json");
    std::fs::write(&ruta, r#"{"hooks":{}}"#).unwrap();
    let o = casa.dak(&["desinstalar"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(ruta.exists());
    assert!(String::from_utf8_lossy(&o.stderr).contains("no lo escribió Dak"));
}

#[test]
fn instalar_avisa_de_un_endpoint_otel_propio_y_sin_telemetria_lo_evita() {
    let casa = Casa::nueva("otel", 47100, r#"["x"]"#);
    let con = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_dak")).args(args).env("HOME", &casa.0).env("OTEL_EXPORTER_OTLP_ENDPOINT", "http://colector.example:4318").output().unwrap()
    };
    let o = con(&["instalar"]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    let salida = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(salida.contains("OTEL_EXPORTER_OTLP_ENDPOINT") && salida.contains("--sin-telemetria") && salida.contains("colector.example"), "{salida}");
    let ruta = casa.0.join(".config/dak/claude-settings.json");
    assert!(std::fs::read_to_string(&ruta).unwrap().contains("OTEL_EXPORTER_OTLP_ENDPOINT"));
    // `--sin-telemetria`: el archivo no lleva OTEL y lo dice.
    let o = con(&["instalar", "--sin-telemetria"]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(!std::fs::read_to_string(&ruta).unwrap().contains("OTEL_"));
    assert!(String::from_utf8_lossy(&o.stdout).contains("sin telemetr"), "{}", String::from_utf8_lossy(&o.stdout));
}

#[test]
fn instalar_sin_nada_propio_no_avisa_de_otel() {
    let casa = Casa::nueva("otel-nada", 47100, r#"["x"]"#);
    let o = Command::new(env!("CARGO_BIN_EXE_dak")).arg("instalar").env("HOME", &casa.0).env_remove("OTEL_EXPORTER_OTLP_ENDPOINT").output().unwrap();
    assert!(!String::from_utf8_lossy(&o.stdout).contains("ya tienes"), "{}", String::from_utf8_lossy(&o.stdout));
}

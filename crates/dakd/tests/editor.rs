//! Abrir una ruta en el editor: mismas reglas que la vista previa, sin shell, argv sustituido.

use dak_trama::PedidoEditor;
use dakd::editor::{editor_argv, lanzar, preparar};
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::time::Duration;

/// Directorio temporal que se borra al soltarlo (también si la prueba falla).
struct Dir(PathBuf);

impl std::ops::Deref for Dir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn home() -> Dir {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    loop {
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let d = std::env::temp_dir().join(format!("dakd-edit-{}-{n}", std::process::id()));
        if std::fs::create_dir(&d).is_ok() {
            return Dir(std::fs::canonicalize(d).unwrap());
        }
    }
}

fn crear(home: &Path, rel: &str, bytes: &[u8]) -> PathBuf {
    let p = home.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, bytes).unwrap();
    p
}

fn v(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

fn pedido(ruta: &str, linea: Option<u32>) -> PedidoEditor {
    PedidoEditor { ruta: ruta.to_string(), cwd: None, linea }
}

#[test]
fn editor_argv_sustituye_sin_trocear() {
    let plantilla = v(&["code", "-g", "{ruta}:{linea}"]);
    assert_eq!(editor_argv(&plantilla, "/tmp/a.rs", 40), v(&["code", "-g", "/tmp/a.rs:40"]));
    // Espacios, `;`, `$()` y comillas viajan tal cual en un solo argumento: no hay shell que los lea.
    let rara = "/tmp/a b;$(x) 'q'.rs";
    assert_eq!(editor_argv(&plantilla, rara, 1), vec!["code".to_string(), "-g".to_string(), format!("{rara}:1")]);
    // Los marcadores valen en cualquier argumento, también varias veces; el programa no se sustituye.
    assert_eq!(editor_argv(&v(&["{ruta}", "{linea}{linea}", "--x={ruta}"]), "/r", 3), v(&["{ruta}", "33", "--x=/r"]));
}

#[test]
fn editor_argv_una_sola_pasada() {
    // Una ruta que contiene un marcador no se reinterpreta.
    let plantilla = v(&["code", "-g", "{ruta}:{linea}"]);
    assert_eq!(editor_argv(&plantilla, "/tmp/a{linea}.txt", 5), v(&["code", "-g", "/tmp/a{linea}.txt:5"]));
    assert_eq!(editor_argv(&plantilla, "/tmp/{ruta}{ruta}", 5), v(&["code", "-g", "/tmp/{ruta}{ruta}:5"]));
}

#[test]
fn editor_solo_lo_que_se_puede_previsualizar() {
    let h = home();
    crear(&h, ".ssh/id", b"secreto");
    crear(&h, "p/.env", b"T=1");
    crear(&h, "p/ok.rs", b"fn main() {}\n");
    std::fs::create_dir_all(h.join("dir")).unwrap();
    let plantilla = v(&["code", "-g", "{ruta}:{linea}"]);
    for malo in [h.join(".ssh/id"), h.join("p/.env"), PathBuf::from("/etc/passwd"), h.join("dir"), h.join("no-existe.rs")] {
        let r = preparar(&pedido(malo.to_str().unwrap(), Some(3)), &plantilla, &h);
        assert!(r.is_err(), "debía rechazar {malo:?}");
    }
    let ok = h.join("p/ok.rs");
    let argv = preparar(&pedido(ok.to_str().unwrap(), Some(3)), &plantilla, &h).unwrap();
    assert_eq!(argv, vec!["code".to_string(), "-g".to_string(), format!("{}:3", ok.display())]);
    // Sin línea, la 1; relativa al cwd del panel.
    let p = PedidoEditor { ruta: "ok.rs".into(), cwd: Some(h.join("p").to_string_lossy().into_owned()), linea: None };
    assert_eq!(preparar(&p, &plantilla, &h).unwrap()[2], format!("{}:1", ok.display()));
    // Editor desactivado (plantilla vacía).
    assert!(preparar(&pedido(ok.to_str().unwrap(), None), &[], &h).is_err());
}

#[test]
fn editor_se_ejecuta_sin_shell_y_desacoplado() {
    let h = home();
    let raro = crear(&h, "a b;$(x).rs", b"contenido\n");
    let (tx, rx) = channel();
    let dst = h.join("copia");
    let plantilla = v(&["cp", "{ruta}", &format!("{}-{{linea}}", dst.display())]);
    let argv = preparar(&pedido(raro.to_str().unwrap(), Some(9)), &plantilla, &h).unwrap();
    lanzar(&argv, move |m| {
        let _ = tx.send(m);
    })
    .unwrap();
    for _ in 0..200 {
        if h.join("copia-9").exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(std::fs::read(h.join("copia-9")).unwrap(), b"contenido\n");
    // Salió bien: sin aviso.
    assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
}

#[test]
fn editor_que_falla_avisa() {
    let (tx, rx) = channel();
    // No existe el programa.
    let e = lanzar(&v(&["/no/existe/editor-dak"]), |_| {}).unwrap_err();
    assert!(e.contains("editor-dak"), "{e}");
    // Existe pero sale con error: el aviso lleva su stderr.
    lanzar(&v(&["sh", "-c", "echo no hay servidor remoto >&2; exit 3"]), move |m| {
        let _ = tx.send(m);
    })
    .unwrap();
    let m = rx.recv_timeout(Duration::from_secs(5)).expect("aviso");
    assert!(m.contains("no hay servidor remoto"), "{m}");
    assert!(lanzar(&[], |_| {}).is_err());
}

#[test]
fn editor_con_nieto_no_agota_cupo() {
    // El editor sale al instante pero deja un hijo que hereda stderr (como puede hacer `code`):
    // el cupo no puede quedar retenido hasta que ese nieto cierre el tubo.
    let argv = v(&["sh", "-c", "sleep 3 & echo x >&2"]);
    for i in 0..12 {
        lanzar(&argv, |_| {}).unwrap_or_else(|e| panic!("apertura {i}: {e}"));
        std::thread::sleep(Duration::from_millis(60));
    }
}

#[test]
fn ruta_que_empieza_por_guion_no_es_una_opcion() {
    let h = home();
    let plantilla = v(&["code", "-g", "{ruta}:{linea}"]);
    let raro = crear(&h, "p/-n.rs", b"x\n");
    // Relativa al cwd: llega al editor como ruta absoluta, nunca como `-n.rs`.
    let p = PedidoEditor { ruta: "-n.rs".into(), cwd: Some(h.join("p").to_string_lossy().into_owned()), linea: Some(2) };
    let argv = preparar(&p, &plantilla, &h).unwrap();
    assert_eq!(argv[2], format!("{}:2", raro.display()));
    assert!(argv[1..].iter().all(|a| a == "-g" || a.starts_with('/')), "{argv:?}");
    // Sin cwd no hay forma de resolverla, y no se pasa tal cual.
    assert!(preparar(&pedido("--help", None), &plantilla, &h).is_err());
    assert!(preparar(&pedido("-n.rs", None), &plantilla, &h).is_err());
}

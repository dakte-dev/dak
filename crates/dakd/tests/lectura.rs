//! Lectura segura de archivos pedida por la ventana: qué rutas se leen y con qué topes.

use dak_trama::{desempaquetar_leer, PedidoLeer, RespuestaLeer};
use dakd::lectura::{leer_inicio_bajo, atender_con, permitido, Cupo, resolver_ruta, responder, MAX_FRAGMENTO, MAX_IMAGEN};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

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

/// Directorio temporal único (bajo /tmp, que es una raíz permitida) que hace de HOME.
fn home() -> Dir {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    loop {
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let d = std::env::temp_dir().join(format!("dakd-lect-{}-{n}", std::process::id()));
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

fn pedir(ruta: &str, cwd: Option<&str>, home: &Path) -> (RespuestaLeer, Vec<u8>) {
    let p = PedidoLeer { solicitud: 7, ruta: ruta.to_string(), cwd: cwd.map(String::from), desde: None, lineas: None };
    separar(responder(&p, home))
}

fn separar(carga: Vec<u8>) -> (RespuestaLeer, Vec<u8>) {
    let (json, bytes) = desempaquetar_leer(&carga).expect("carga bien formada");
    (serde_json::from_slice(json).unwrap(), bytes.to_vec())
}

#[test]
fn lectura_rechaza_sensibles() {
    let h = home();
    crear(&h, ".ssh/x", b"secreto");
    crear(&h, ".env", b"TOKEN=1");
    crear(&h, ".env.local", b"TOKEN=2");
    crear(&h, ".claude/settings.json", b"{}");
    crear(&h, ".config/algo.png", b"x");
    crear(&h, ".cache/foto.png", b"x");
    crear(&h, "proyecto/.env", b"TOKEN=3");
    crear(&h, "proyecto/clave.pem", b"x");
    crear(&h, "proyecto/clave.KEY", b"x");
    crear(&h, "proyecto/.mcp.json", b"{}");
    crear(&h, "proyecto/settings.local.json", b"{}");
    crear(&h, "proyecto/.ENV", b"x");
    crear(&h, "proyecto/ok.png", b"x");
    symlink("/etc/shadow", h.join("enlace")).unwrap();
    symlink("/etc/hostname", h.join("enlace-hostname")).unwrap();
    // Un enlace dentro del HOME hacia un lugar prohibido también dentro del HOME.
    symlink(h.join(".ssh/x"), h.join("proyecto/atajo.png")).unwrap();

    for malo in [
        ".ssh/x",
        ".env",
        ".env.local",
        ".claude/settings.json",
        ".config/algo.png",
        ".cache/foto.png",
        "proyecto/.env",
        "proyecto/clave.pem",
        "proyecto/clave.KEY",
        "proyecto/.mcp.json",
        "proyecto/settings.local.json",
        "proyecto/.ENV",
        "enlace",
        "enlace-hostname",
        "proyecto/atajo.png",
        ".ssh/no-existe", // tampoco revela si existe
    ] {
        assert!(permitido(&h.join(malo), &h).is_err(), "debía rechazar {malo}");
    }
    // Fuera de las raíces: /etc, y el `../../etc/passwd` relativo al cwd.
    assert!(permitido(Path::new("/etc/passwd"), &h).is_err());
    assert!(permitido(Path::new("/proc/self/environ"), &h).is_err());
    let r = resolver_ruta("../../etc/passwd", Some(h.join("proyecto").to_str().unwrap()), &h).unwrap();
    assert!(permitido(&r, &h).is_err(), "{r:?}");
    let (resp, bytes) = pedir("../../../../../../etc/passwd", Some(h.join("proyecto").to_str().unwrap()), &h);
    assert!(!resp.ok && bytes.is_empty());
    let (resp, _) = pedir("~/.ssh/x", None, &h);
    assert!(!resp.ok);
    let (resp, bytes) = pedir(h.join(".env").to_str().unwrap(), None, &h);
    assert!(!resp.ok && bytes.is_empty() && resp.texto.is_none(), "no debe filtrar contenido");

    // Lo normal sí se lee.
    assert!(permitido(&h.join("proyecto/ok.png"), &h).is_ok());
    let (resp, bytes) = pedir("proyecto/ok.png", Some(h.to_str().unwrap()), &h);
    assert!(resp.ok, "{resp:?}");
    assert_eq!(resp.tipo.as_deref(), Some("imagen"));
    assert_eq!(bytes, b"x");
}

#[test]
fn raices_permitidas() {
    let h = home();
    // /mnt/<letra> sí; /mnt/otra y /mnt solo no; /home de otro usuario no.
    for (ruta, esperado) in [("/mnt/c/Users/x/a.png", true), ("/mnt/z/a.png", true), ("/mnt/cc/a.png", false), ("/mnt/a.png", false), ("/home/otro/a.png", false), ("/usr/share/a.png", false)] {
        assert_eq!(dakd::lectura::raiz_permitida(Path::new(ruta), &h), esperado, "{ruta}");
    }
    // Los nombres sensibles también valen bajo /mnt/c.
    assert!(permitido(Path::new("/mnt/c/Users/x/.ssh/id_rsa"), &h).is_err());
}

#[test]
fn lectura_tope_tamano() {
    let h = home();
    let justo = vec![1u8; MAX_IMAGEN];
    crear(&h, "justo.png", &justo);
    crear(&h, "pasado.png", &vec![1u8; MAX_IMAGEN + 1]);
    let (r, bytes) = pedir("justo.png", Some(h.to_str().unwrap()), &h);
    assert!(r.ok, "{r:?}");
    assert_eq!(bytes.len(), MAX_IMAGEN);
    let (r, bytes) = pedir("pasado.png", Some(h.to_str().unwrap()), &h);
    assert!(!r.ok && bytes.is_empty());
    assert!(r.error.unwrap().contains("grande"));

    // Texto: se devuelve un fragmento de a lo sumo 256 KB, aunque el archivo sea mayor.
    let linea = "x".repeat(99) + "\n";
    crear(&h, "grande.rs", linea.repeat(5000).as_bytes()); // 500 KB, 5000 líneas
    let p = PedidoLeer { solicitud: 1, ruta: "grande.rs".into(), cwd: Some(h.to_str().unwrap().into()), desde: None, lineas: Some(100_000) };
    let (r, _) = separar(responder(&p, &h));
    assert!(r.ok, "{r:?}");
    assert_eq!(r.tipo.as_deref(), Some("texto"));
    assert!(r.texto.as_ref().unwrap().len() <= MAX_FRAGMENTO);
    assert_eq!(r.total_lineas, Some(5000));
    // Un fragmento pedido: líneas 10 a 12.
    crear(&h, "chico.rs", b"a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\nm\n");
    let p = PedidoLeer { solicitud: 2, ruta: "chico.rs".into(), cwd: Some(h.to_str().unwrap().into()), desde: Some(10), lineas: Some(3) };
    let (r, _) = separar(responder(&p, &h));
    assert_eq!(r.texto.as_deref(), Some("j\nk\nl\n"));
    assert_eq!(r.total_lineas, Some(13));
    // Un directorio no es un archivo.
    std::fs::create_dir(h.join("carpeta")).unwrap();
    let (r, _) = pedir("carpeta", Some(h.to_str().unwrap()), &h);
    assert!(!r.ok);
}

#[test]
fn ruta_relativa_al_cwd() {
    let h = PathBuf::from("/home/u");
    assert_eq!(resolver_ruta("/tmp/a.png", None, &h).unwrap(), PathBuf::from("/tmp/a.png"));
    assert_eq!(resolver_ruta("a/b.png", Some("/tmp/x"), &h).unwrap(), PathBuf::from("/tmp/x/a/b.png"));
    assert_eq!(resolver_ruta("./b.png", Some("/tmp/x"), &h).unwrap(), PathBuf::from("/tmp/x/b.png"));
    assert_eq!(resolver_ruta("../b.png", Some("/tmp/x"), &h).unwrap(), PathBuf::from("/tmp/b.png"));
    assert_eq!(resolver_ruta("~/f.png", None, &h).unwrap(), PathBuf::from("/home/u/f.png"));
    assert_eq!(resolver_ruta("f.png", Some("~/obra"), &h).unwrap(), PathBuf::from("/home/u/obra/f.png"));
    assert_eq!(resolver_ruta("f.png", Some("~"), &h).unwrap(), PathBuf::from("/home/u/f.png"));
    assert!(resolver_ruta("f.png", None, &h).is_err(), "relativa sin cwd");
    assert!(resolver_ruta("f.png", Some("relativo"), &h).is_err(), "cwd relativo");
    assert!(resolver_ruta("", None, &h).is_err());
    assert!(resolver_ruta("a\0b", Some("/tmp"), &h).is_err());
}

#[test]
fn como_mucho_dos_lecturas_a_la_vez() {
    let c = Cupo::new(2);
    let a = c.tomar().expect("primera");
    let b = c.tomar().expect("segunda");
    assert!(c.tomar().is_none(), "la tercera debe esperar");
    drop(a);
    let _c3 = c.tomar().expect("al liberar una cabe otra");
    assert!(c.tomar().is_none());
    drop(b);
}

fn pedido(ruta: &Path) -> PedidoLeer {
    PedidoLeer { solicitud: 3, ruta: ruta.to_str().unwrap().to_string(), cwd: None, desde: None, lineas: None }
}

#[test]
fn enlace_cambiado_tras_comprobar_se_rechaza() {
    let h = home();
    crear(&h, ".ssh/secreto.png", b"CLAVE-FALSA");
    let ok = crear(&h, "ok.png", b"x");
    // Entre la comprobación y la apertura, el archivo pasa a ser un enlace al secreto.
    let (carga, error) = atender_con(&pedido(&ok), &h, &|real| {
        std::fs::remove_file(real).unwrap();
        symlink(h.join(".ssh/secreto.png"), real).unwrap();
    });
    let (r, bytes) = separar(carga);
    assert!(!r.ok && error.is_some() && bytes.is_empty(), "{r:?}");
    assert!(!String::from_utf8_lossy(&bytes).contains("CLAVE"));

    // Lo mismo con un directorio intermedio cambiado por un enlace a un directorio prohibido.
    crear(&h, "d/f.png", b"x");
    crear(&h, ".ssh/f.png", b"CLAVE-FALSA");
    let (carga, error) = atender_con(&pedido(&h.join("d/f.png")), &h, &|_| {
        std::fs::rename(h.join("d"), h.join("d-viejo")).unwrap();
        symlink(h.join(".ssh"), h.join("d")).unwrap();
    });
    let (r, bytes) = separar(carga);
    assert!(!r.ok && error.is_some() && bytes.is_empty(), "{r:?}");

    // Sin cambios, el mismo camino sí lee.
    let bueno = crear(&h, "bueno.png", b"hola");
    let (r, bytes) = separar(atender_con(&pedido(&bueno), &h, &|_| {}).0);
    assert!(r.ok && bytes == b"hola", "{r:?}");
}

#[test]
fn solo_archivos_regulares() {
    let h = home();
    let fifo = h.join("tuberia.png");
    let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let (r, bytes) = separar(responder(&pedido(&fifo), &h));
    assert!(!r.ok && bytes.is_empty(), "un FIFO no se lee");
}

#[test]
fn cualquier_componente_oculto_se_rechaza() {
    let h = home();
    for rel in [".netrc", ".x.png", "a/.oculto", "a/.b/c.png", ".git/config"] {
        crear(&h, rel, b"x");
        assert!(permitido(&h.join(rel), &h).is_err(), "{rel}");
    }
    // También bajo /tmp, que es raíz por sí misma.
    let t = std::env::temp_dir().join(format!("dakd-oculto-{}", std::process::id()));
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join(".x"), b"x").unwrap();
    assert!(permitido(&t.join(".x"), &h).is_err());
    std::fs::write(t.join("normal.png"), b"x").unwrap();
    assert!(permitido(&t.join("normal.png"), &h).is_ok());
    std::fs::remove_dir_all(&t).unwrap();
}

fn pedir_texto(h: &Path, rel: &str, desde: u32, lineas: u32) -> (RespuestaLeer, Vec<u8>) {
    let p = PedidoLeer { solicitud: 7, ruta: h.join(rel).to_string_lossy().into_owned(), cwd: None, desde: Some(desde), lineas: Some(lineas) };
    separar(responder(&p, h))
}

#[test]
fn binario_no_se_muestra() {
    let h = home();
    // Bytes nulos en el fragmento pedido.
    crear(&h, "a.bin", b"fn main() {\n\x00\x01\x02\n}\n");
    let (r, _) = pedir_texto(&h, "a.bin", 1, 25);
    assert!(r.ok, "{r:?}");
    assert_eq!(r.tipo.as_deref(), Some("binario"));
    assert_eq!(r.texto, None);
    // UTF-8 inválido (latin-1) en el fragmento.
    crear(&h, "b.rs", b"// caf\xe9\nfn main() {}\n");
    let (r, _) = pedir_texto(&h, "b.rs", 1, 25);
    assert_eq!(r.tipo.as_deref(), Some("binario"));
    // Lo que no está en el fragmento pedido no cuenta: las líneas 3 y 4 son texto sano.
    crear(&h, "c.rs", b"\x00\n\xff\nbien\nmuy bien\n");
    let (r, _) = pedir_texto(&h, "c.rs", 3, 2);
    assert_eq!((r.tipo.as_deref(), r.texto.as_deref()), (Some("texto"), Some("bien\nmuy bien\n")));
    assert_eq!(r.total_lineas, Some(4));
    // Texto normal con acentos y sin salto final.
    crear(&h, "d.rs", "// ñandú\nfn x() {}".as_bytes());
    let (r, _) = pedir_texto(&h, "d.rs", 1, 25);
    assert_eq!((r.tipo.as_deref(), r.texto.as_deref()), (Some("texto"), Some("// ñandú\nfn x() {}")));
}

#[test]
fn alias_83_se_rechaza() {
    let h = home();
    // Bajo /mnt/<letra>, `DBUS-K~1` es `.dbus-keyrings` y `EXTRAC~1` es `.extract`: el alias corto
    // no debe saltarse la regla de ocultos. El motivo es el de siempre (no es una sonda).
    for malo in ["/mnt/c/Users/x/DBUS-K~1/clave.png", "/mnt/c/EXTRAC~1/a.txt", "/mnt/d/proyecto/SECRET~2.txt", "/mnt/C/DBUS-K~1/x"] {
        let e = permitido(Path::new(malo), &h).unwrap_err();
        assert_eq!(e, "ruta no permitida", "{malo}");
    }
    // Fuera de /mnt/<letra> el `~` es un nombre normal; y `~` sin cifra también lo es.
    let c = crear(&h, "a~1.txt", b"x");
    assert!(permitido(&c, &h).is_ok());
    let c = crear(&h, "proyecto/copia~.txt", b"x");
    assert!(permitido(&c, &h).is_ok());
    // El editor aplica las mismas reglas.
    let e = dakd::lectura::comprobar_archivo("/mnt/c/EXTRAC~1/a.txt", None, &h).unwrap_err();
    assert_eq!(e, "ruta no permitida");
}

#[test]
fn nombres_sensibles_ampliados() {
    let h = home();
    let malos = [
        "credentials", "Credentials.json", "aws/credentials.bak", "a.p12", "a.PFX", "base.kdbx", "id_rsa", "id_rsa.pub", "ID_ED25519", "id_ed25519_x", "id_ecdsa", "vpn.ovpn",
        "hosts.yml", ".git-credentials", "token", "token.txt", "tokens.json", "mi_secret.txt", "SECRETS.yaml", "app.keystore", "a.KEYSTORE",
    ];
    for m in malos {
        crear(&h, m, b"x");
        assert!(permitido(&h.join(m), &h).is_err(), "debía rechazar {m}");
    }
    for bueno in ["hosts.txt", "mi_token_no.txt", "notas.txt", "rsa_id", "readme.md"] {
        crear(&h, bueno, b"x");
        assert!(permitido(&h.join(bueno), &h).is_ok(), "no debía rechazar {bueno}");
    }
}

// ---- leer_inicio_bajo: lectura de conversaciones bajo una raíz (p. ej. un directorio oculto) ----

#[test]
fn leer_inicio_bajo_lee_solo_el_tope_dentro_de_la_raiz() {
    let h = home();
    let f = crear(&h, "raiz/-ws/a.jsonl", &vec![b'a'; 5000]);
    assert_eq!(leer_inicio_bajo(&h.join("raiz"), &f, 100).unwrap().len(), 100);
    assert_eq!(leer_inicio_bajo(&h.join("raiz"), &f, 10_000).unwrap().len(), 5000);
}

#[test]
fn leer_inicio_bajo_no_sigue_un_enlace_en_el_ultimo_componente() {
    let h = home();
    let fuera = crear(&h, "fuera/secreto.jsonl", b"contenido ajeno");
    std::fs::create_dir_all(h.join("raiz/-ws")).unwrap();
    symlink(&fuera, h.join("raiz/-ws/a.jsonl")).unwrap();
    assert!(leer_inicio_bajo(&h.join("raiz"), &h.join("raiz/-ws/a.jsonl"), 100).is_err());
}

#[test]
fn leer_inicio_bajo_no_sale_por_un_directorio_enlazado() {
    let h = home();
    crear(&h, "fuera/-ws/a.jsonl", b"contenido ajeno");
    std::fs::create_dir_all(h.join("raiz")).unwrap();
    symlink(h.join("fuera"), h.join("raiz/enlace")).unwrap();
    let r = leer_inicio_bajo(&h.join("raiz"), &h.join("raiz/enlace/-ws/a.jsonl"), 100);
    assert!(r.is_err(), "el directorio intermedio apunta fuera de la raíz: {r:?}");
}

#[test]
fn leer_inicio_bajo_rechaza_archivos_fuera_de_la_raiz() {
    let h = home();
    let fuera = crear(&h, "fuera/a.jsonl", b"x");
    std::fs::create_dir_all(h.join("raiz")).unwrap();
    assert!(leer_inicio_bajo(&h.join("raiz"), &fuera, 100).is_err());
    // Ni con `..`.
    crear(&h, "raiz/-ws/b.jsonl", b"x");
    assert!(leer_inicio_bajo(&h.join("raiz"), &h.join("raiz/-ws/../../fuera/a.jsonl"), 100).is_err());
}

#[test]
fn leer_inicio_bajo_no_se_cuelga_con_un_fifo() {
    let h = home();
    std::fs::create_dir_all(h.join("raiz/-ws")).unwrap();
    let fifo = h.join("raiz/-ws/f.jsonl");
    let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let (tx, rx) = std::sync::mpsc::channel();
    let raiz = h.join("raiz");
    std::thread::spawn(move || {
        let _ = tx.send(leer_inicio_bajo(&raiz, &fifo, 100));
    });
    let r = rx.recv_timeout(std::time::Duration::from_secs(5)).expect("se colgó con un FIFO");
    assert!(r.is_err(), "un FIFO no es un archivo regular");
}

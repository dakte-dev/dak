use dak_proto::Estado;
use dak_trama::{PedidoAbrir, Tamano};
use dakd::abrir::{entrecomillar, linea_abrir, resolver_proyecto_externo};

fn estado() -> Estado {
    serde_json::from_str(
        r#"{"version":1,"espacios":[
            {"slug":"granito","nombre":"Granito","workspace":"/home/u/ws/granito"},
            {"slug":"sin-ws","nombre":"Sin ws"}]}"#,
    )
    .unwrap()
}

fn pedido(proyecto: Option<&str>) -> PedidoAbrir {
    PedidoAbrir { tam: Tamano { cols: 100, filas: 30 }, cwd: Some("~".into()), argv: None, titulo: Some("Granito".into()), proyecto: proyecto.map(String::from), solicitud: None, retomar: None }
}

fn abrir(v: &[&str]) -> Option<Vec<String>> {
    Some(v.iter().map(|s| s.to_string()).collect())
}

#[test]
fn proyecto_cerrada_se_abre_con_cwd() {
    let a = abrir(&["lanzador", "abrir", "{slug}"]);
    let r = resolver_proyecto_externo(pedido(Some("granito")), &estado(), a.as_deref(), "bash").unwrap();
    assert_eq!(r.cwd.as_deref(), Some("/home/u/ws/granito"));
    assert_eq!(r.titulo.as_deref(), Some("Granito"));
    assert_eq!(r.tam, Tamano { cols: 100, filas: 30 });
    // Sin workspace conocido se abre en el directorio personal.
    let r = resolver_proyecto_externo(pedido(Some("sin-ws")), &estado(), a.as_deref(), "bash").unwrap();
    assert_eq!(r.cwd.as_deref(), Some("~"));
}

#[test]
fn argv_con_shell_de_usuario() {
    let a = abrir(&["lanzador", "abrir", "{slug}"]);
    let r = resolver_proyecto_externo(pedido(Some("granito")), &estado(), a.as_deref(), "/usr/bin/zsh").unwrap();
    assert_eq!(r.argv, Some(vec!["/usr/bin/zsh".into(), "-lic".into(), "lanzador abrir granito".into()]));
    // Un argumento con espacios se entrecomilla para que el shell lo vea entero.
    let a = abrir(&["echo", "abriria {slug}"]);
    let r = resolver_proyecto_externo(pedido(Some("granito")), &estado(), a.as_deref(), "bash").unwrap();
    assert_eq!(r.argv.unwrap()[2], "echo 'abriria granito'");
}

#[test]
fn sin_proyecto_el_pedido_no_cambia() {
    let p = pedido(None);
    assert_eq!(resolver_proyecto_externo(p.clone(), &estado(), None, "bash").unwrap(), p);
}

#[test]
fn proyecto_desconocida_o_abrir_desactivado_es_error() {
    let a = abrir(&["lanzador", "abrir", "{slug}"]);
    let e = resolver_proyecto_externo(pedido(Some("nada")), &estado(), a.as_deref(), "bash").unwrap_err();
    assert!(e.contains("nada"), "{e}");
    let e = resolver_proyecto_externo(pedido(Some("granito")), &estado(), None, "bash").unwrap_err();
    assert!(e.contains("espacios.abrir"), "{e}");
}

#[test]
fn entrecomillar_basico() {
    assert_eq!(entrecomillar("ab-c/d.e"), "ab-c/d.e");
    assert_eq!(entrecomillar("a b"), "'a b'");
    assert_eq!(entrecomillar("it's"), r"'it'\''s'");
    assert_eq!(entrecomillar(""), "''");
}

#[test]
fn entrecomillar_protege_igual_y_tilde() {
    // zsh expande `=cmd` y `~`: nunca sin comillas al inicio.
    assert_eq!(entrecomillar("=ls"), "'=ls'");
    assert_eq!(entrecomillar("~"), "'~'");
    assert_eq!(entrecomillar("~/x"), "'~/x'");
    assert_eq!(entrecomillar("a=b"), "'a=b'");
    // Caracteres que el shell interpreta.
    assert_eq!(entrecomillar("a*b"), "'a*b'");
    assert_eq!(entrecomillar("%1"), "'%1'");
    assert_eq!(entrecomillar("a,b"), "'a,b'");
    // Lista blanca estricta: seguros sin comillas.
    assert_eq!(entrecomillar("abrir"), "abrir");
    assert_eq!(entrecomillar("/usr/bin/x-1.2_3"), "/usr/bin/x-1.2_3");
    assert_eq!(entrecomillar("a:b@c"), "a:b@c");
}

// ---- Retomar: `<orden de abrir> <slug> --dry-run` + `--resume <uuid>` ----

const UUID: &str = "0b9f3c0e-1111-4222-8333-444455556666";
const LINEA: &str = "cd \"/home/u/ws/granito\" && MI_VARIABLE=granito claude --name Granito --model opus";

/// Un lanzador falso en un directorio nuevo: ejecuta `cuerpo` (script de sh) y anota sus argumentos.
fn lanzador_falso(cuerpo: &str) -> (std::path::PathBuf, Vec<String>) {
    use std::os::unix::fs::PermissionsExt;
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!("dakd-lanzador-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("lanzador");
    std::fs::write(&f, format!("#!/bin/sh\necho \"$@\" >> \"{}/args\"\n{cuerpo}\n", d.display())).unwrap();
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
    let plantilla = vec![f.display().to_string(), "abrir".to_string(), "{slug}".to_string()];
    (d, plantilla)
}

fn con_retomar(id: &str) -> PedidoAbrir {
    PedidoAbrir { retomar: Some(id.into()), ..pedido(Some("granito")) }
}

#[test]
fn retomar_rechaza_no_uuid() {
    let (d, a) = lanzador_falso(&format!("echo '{LINEA}'"));
    for malo in ["", "x", "0b9f3c0e-1111-4222-8333-44445555666", "0b9f3c0e-1111-4222-8333-4444555566667", "0b9f3c0e11114222833344445555666g", "0b9f3c0e-1111-4222-8333-44445555666; rm -rf ~", "../../etc/passwd", "0b9f3c0e-1111-4222-8333-44445555666\n"] {
        let e = resolver_proyecto_externo(con_retomar(malo), &estado(), Some(&a), "bash").unwrap_err();
        assert!(e.contains("uuid"), "{malo:?}: {e}");
    }
    assert!(!d.join("args").exists(), "con un id inválido ni siquiera se ejecuta el dry-run");
}

#[test]
fn retomar_anade_resume() {
    let (d, a) = lanzador_falso(&format!("echo '{LINEA}'"));
    let r = resolver_proyecto_externo(con_retomar(UUID), &estado(), Some(&a), "/usr/bin/zsh").unwrap();
    assert_eq!(r.cwd.as_deref(), Some("/home/u/ws/granito"));
    assert_eq!(r.argv, Some(vec!["/usr/bin/zsh".into(), "-lic".into(), format!("{LINEA} --resume {UUID}")]));
    // Se llamó al lanzador de verdad con --dry-run y el slug.
    assert_eq!(std::fs::read_to_string(d.join("args")).unwrap().trim(), "abrir granito --dry-run");
    // Sin retomar el comando es el de siempre y no se ejecuta nada.
    let (d2, a2) = lanzador_falso("exit 9");
    let r = resolver_proyecto_externo(pedido(Some("granito")), &estado(), Some(&a2), "bash").unwrap();
    assert!(r.argv.unwrap()[2].starts_with(&d2.display().to_string()));
    assert!(!d2.join("args").exists());
}

#[test]
fn retomar_dry_run_raro_desactiva() {
    for (que, cuerpo) in [
        ("sale con error", "exit 1".to_string()),
        ("no imprime nada", "true".to_string()),
        ("varias líneas", format!("echo '{LINEA}'; echo otra")),
        ("sin claude", "echo 'cd /x && ls -la'".to_string()),
        ("ya retoma", format!("echo '{LINEA} --continue'")),
        ("ya reanuda", format!("echo '{LINEA} --resume 00000000-0000-4000-8000-000000000000'")),
        ("salida enorme", "head -c 200000 /dev/zero | tr '\\0' a".to_string()),
    ] {
        let (_, a) = lanzador_falso(&cuerpo);
        let e = resolver_proyecto_externo(con_retomar(UUID), &estado(), Some(&a), "bash").unwrap_err();
        assert!(e.contains("retomar"), "{que}: {e}");
        // Y abrir sin retomar sigue funcionando con ese mismo lanzador.
        assert!(resolver_proyecto_externo(pedido(Some("granito")), &estado(), Some(&a), "bash").is_ok(), "{que}");
    }
    // Con la plantilla desactivada tampoco hay retomar.
    assert!(resolver_proyecto_externo(con_retomar(UUID), &estado(), None, "bash").is_err());
}

#[test]
fn linea_abrir_comprueba_la_forma() {
    let (_, a) = lanzador_falso(&format!("echo '{LINEA}'"));
    assert_eq!(linea_abrir(&a, "granito").unwrap(), LINEA);
    let (_, a) = lanzador_falso("echo 'sin la palabra'");
    assert!(linea_abrir(&a, "granito").is_err());
}

#[test]
fn retomar_rechaza_una_linea_que_encadena_otro_comando_tras_claude() {
    for malo in [
        "claude --name x | tee /tmp/y",
        "claude --name x; rm -rf ~",
        "claude --name x && echo otro",
        "claude --name x > /tmp/y",
        "claude --name x < /tmp/y",
        "claude --name x `id`",
        "claude --name $(id)",
        "claude --name x & echo otro",
    ] {
        let linea = format!("cd \"/w\" && MI_VARIABLE=granito {malo}");
        let (_, a) = lanzador_falso(&format!("echo '{linea}'"));
        let e = resolver_proyecto_externo(con_retomar(UUID), &estado(), Some(&a), "bash").unwrap_err();
        assert!(e.contains("retomar no disponible:"), "{malo}: {e}");
    }
    // Lo anterior a ` claude ` sí puede encadenar (`cd ... &&`), y una variable con $ en los argumentos de claude... no.
    let (_, a) = lanzador_falso("echo 'cd \"/w\" && MI_VARIABLE=granito claude --name Granito --model opus'");
    assert!(resolver_proyecto_externo(con_retomar(UUID), &estado(), Some(&a), "bash").is_ok());
}

#[test]
fn un_fallo_pasajero_del_dry_run_no_es_un_cambio_de_formato() {
    // Sale con error: pasajero.
    let (_, a) = lanzador_falso("exit 1");
    let e = resolver_proyecto_externo(con_retomar(UUID), &estado(), Some(&a), "bash").unwrap_err();
    assert!(e.starts_with("retomar no disponible ahora"), "{e}");
    // Dos líneas: cambió la forma.
    let (_, a) = lanzador_falso("echo a; echo b");
    let e = resolver_proyecto_externo(con_retomar(UUID), &estado(), Some(&a), "bash").unwrap_err();
    assert!(e.starts_with("retomar no disponible:") && !e.contains("ahora"), "{e}");
}

#[test]
fn retomar_rechaza_una_conversacion_que_ya_esta_viva() {
    let (d, a) = lanzador_falso(&format!("echo '{LINEA}'"));
    let mut e = estado();
    e.espacios[0].sesiones.push(serde_json::from_str(&format!(r#"{{"session_id":"{UUID}"}}"#)).unwrap());
    let err = resolver_proyecto_externo(con_retomar(UUID), &e, Some(&a), "bash").unwrap_err();
    assert!(err.contains("ya est\u{e1} abierta"), "{err}");
    assert!(!d.join("args").exists(), "ni se ejecuta el dry-run");
    // También si la sesión está fuera de cualquier proyecto.
    let mut e = estado();
    e.sin_espacio.push(serde_json::from_str(&format!(r#"{{"session_id":"{UUID}"}}"#)).unwrap());
    assert!(resolver_proyecto_externo(con_retomar(UUID), &e, Some(&a), "bash").is_err());
    // Otra conversación distinta sí se puede retomar.
    let mut e = estado();
    e.espacios[0].sesiones.push(serde_json::from_str(r#"{"session_id":"otra"}"#).unwrap());
    assert!(resolver_proyecto_externo(con_retomar(UUID), &e, Some(&a), "bash").is_ok());
}

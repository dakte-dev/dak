use dakd::comando::{correr, correr_con_tope};
use dakd::fuentes::{agentes, espacios};
use dak_proto::NivelAviso;
use std::time::{Duration, Instant};

fn s(v: &[&str]) -> Vec<String> { v.iter().map(|x| x.to_string()).collect() }

#[test]
fn agentes_fixture() {
    let v = agentes::interpretar(include_bytes!("fixtures/agentes.json")).unwrap();
    assert_eq!(v.len(), 2);
    assert_eq!(v[0].session_id, "sesion-a1");
    assert_eq!(v[0].cwd, "/home/u/proyecto-a");
    assert_eq!(v[0].nombre.as_deref(), Some("principal"));
    assert!(v[0].ocupada);
    assert!(!v[1].ocupada);
    assert_eq!(v[1].nombre, None);
}

#[test]
fn agentes_no_lista_es_error() {
    assert!(agentes::interpretar(b"{}").is_err());
}

#[test]
fn espacios_fixture() {
    let v = espacios::interpretar(include_bytes!("fixtures/espacios-resumen.json")).unwrap();
    assert_eq!(v.len(), 2);
    assert_eq!(v[0].slug, "proyecto-a");
    assert_eq!(v[0].esperando, 2);
    assert_eq!(v[0].dias_espera_max, Some(9));
    assert_eq!(v[0].ultimo_cierre.as_deref(), Some("2026-11-20"));
    assert_eq!(v[0].avisos.len(), 2);
    assert_eq!(v[0].avisos[0].nivel, NivelAviso::Urgente);
    assert_eq!(v[1].esperando, 0);
    assert_eq!(v[1].dias_espera_max, None);
    assert_eq!(v[1].workspace, None);
    assert!(v[1].avisos.is_empty());
}

#[test]
fn espacios_version_2_es_error() {
    assert!(espacios::interpretar(br#"{"version":2,"proyectos":[]}"#).is_err());
}

#[test]
fn comando_lento_se_corta() {
    let t = Instant::now();
    assert!(correr(&s(&["sleep", "10"]), Duration::from_millis(200)).is_err());
    assert!(t.elapsed() < Duration::from_secs(1));
}

#[test]
fn comando_falla() {
    assert!(correr(&s(&["false"]), Duration::from_secs(2)).is_err());
    assert!(correr(&s(&["no-existe-xyz"]), Duration::from_secs(2)).is_err());
    assert!(correr(&[], Duration::from_secs(2)).is_err());
}

#[test]
fn comando_ok_devuelve_salida() {
    assert_eq!(correr(&s(&["echo", "hola"]), Duration::from_secs(2)).unwrap(), b"hola\n");
}

fn quedan_con(texto: &str) -> bool {
    std::fs::read_dir("/proc").unwrap().flatten().any(|e| {
        let Ok(c) = std::fs::read(e.path().join("cmdline")) else { return false };
        let c = String::from_utf8_lossy(&c).replace('\0', " ");
        c.starts_with("sleep ") && c.contains(texto)
    })
}

#[test]
fn nieto_no_cuelga() {
    let t = Instant::now();
    let r = correr(&s(&["sh", "-c", "sleep 29.417 & sleep 29.417"]), Duration::from_millis(200));
    assert!(r.is_err());
    assert!(t.elapsed() < Duration::from_secs(1), "tardó {:?}", t.elapsed());
    std::thread::sleep(Duration::from_millis(100));
    assert!(!quedan_con("29.417"), "quedó un nieto huérfano");
}

#[test]
fn salida_enorme_se_corta() {
    let t = Instant::now();
    let e = correr_con_tope(&s(&["yes"]), Duration::from_secs(5), 64 * 1024).unwrap_err();
    assert!(e.contains("salida"), "{e}");
    assert!(t.elapsed() < Duration::from_secs(2), "tardó {:?}", t.elapsed());
}

#[test]
fn salida_dentro_del_tope_pasa() {
    let v = correr_con_tope(&s(&["echo", "hola"]), Duration::from_secs(2), 64 * 1024).unwrap();
    assert_eq!(v, b"hola\n");
}

#[test]
fn el_diagnostico_incluye_las_ultimas_lineas_de_stderr_saneadas_y_acotadas() {
    use dakd::comando::{correr_con_diagnostico, resumen_stderr, TOPE_STDERR};
    use std::time::Duration;
    let sh = |c: &str| vec!["sh".to_string(), "-c".to_string(), c.to_string()];
    let e = correr_con_diagnostico(&sh("echo uno >&2; echo 'fallo: sin permiso en /x' >&2; exit 3"), Duration::from_secs(5)).unwrap_err();
    assert!(e.contains("terminó con") && e.ends_with("uno | fallo: sin permiso en /x"), "{e}");
    // Sin diagnóstico (correr normal) no se añade nada.
    let e = dakd::comando::correr(&sh("echo secreto >&2; exit 3"), Duration::from_secs(5)).unwrap_err();
    assert!(!e.contains("secreto"), "{e}");
    // Un éxito no devuelve error aunque escriba en stderr.
    assert!(correr_con_diagnostico(&sh("echo aviso >&2"), Duration::from_secs(5)).is_ok());
    // Controles y escapes fuera; el largo, acotado y con el final (la causa) conservado.
    let r = resumen_stderr(b"\x1b[31mrojo\x1b[0m\x07\r\n\n   mucho   espacio  \n");
    assert!(!r.contains('\x1b') && !r.contains('\x07') && !r.contains('\r'), "{r:?}");
    let largo = format!("{}CAUSA-FINAL", "x".repeat(1000));
    let r = resumen_stderr(largo.as_bytes());
    assert!(r.chars().count() <= TOPE_STDERR && r.ends_with("CAUSA-FINAL") && r.starts_with('\u{2026}'), "{r}");
    assert_eq!(resumen_stderr(b""), "");
    // Un hijo muy hablador en stderr no se bloquea.
    let e = correr_con_diagnostico(&sh("head -c 2000000 /dev/zero | tr '\\0' 'e' >&2; exit 1"), Duration::from_secs(10)).unwrap_err();
    assert!(e.chars().count() < 400, "{}", e.len());
}

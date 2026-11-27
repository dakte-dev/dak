mod comun;
use dak::vista;
use dak_proto::Estado;
use ratatui::{backend::TestBackend, Terminal};

fn pintar(e: &Estado, sel: usize) -> Vec<String> {
    let mut t = Terminal::new(TestBackend::new(100, 30)).unwrap();
    t.draw(|f| vista::dibujar(f, e, sel)).unwrap();
    let b = t.backend().buffer();
    (0..30).map(|y| (0..100).map(|x| b[(x, y)].symbol()).collect::<String>().trim_end().to_string()).collect()
}

fn fila<'a>(l: &'a [String], slug: &str) -> &'a str {
    l.iter().find(|s| s.contains(slug)).unwrap_or_else(|| panic!("sin fila {slug}"))
}

#[test]
fn simbolos_por_estado() {
    let l = pintar(&comun::completo(), 0);
    assert!(fila(&l, "granito").trim_start().starts_with('●'), "{}", fila(&l, "granito"));
    assert!(fila(&l, "obra").trim_start().starts_with('◐'));
    assert!(fila(&l, "casa").trim_start().starts_with('○'));
    assert!(fila(&l, "vacio").trim_start().starts_with('·'));
    assert!(fila(&l, "granito").contains("espera 2 · 3 d"));
}

#[test]
fn espera_de_sesion_cuenta_como_necesita_al_usuario() {
    let e = comun::estado(r#"{"version":1,"espacios":[{"slug":"zeta","sesiones":[{"actividad":"esperando_respuesta"}]}]}"#);
    let l = pintar(&e, 0);
    assert!(l[1].starts_with("● zeta"), "{l:#?}");
}

#[test]
fn sin_proyecto_visible() {
    let l = pintar(&comun::completo(), 0);
    assert!(l.iter().any(|s| s.contains("Sin proyecto")));
    // seleccionado: el detalle muestra su sesión
    let l = pintar(&comun::completo(), 4);
    assert!(l.iter().any(|s| s.contains("suelta")), "{l:#?}");
}

#[test]
fn alerta_visible() {
    let l = pintar(&comun::completo(), 0);
    assert!(l.iter().any(|s| s.contains("conversación larga")));
    assert!(l.iter().any(|s| s.contains("contexto 62% · ≈$4,10 · 5h 38% · 7d 12%")));
    assert!(l.iter().any(|s| s.contains("tdd")));
    assert!(l.iter().any(|s| s.contains("revisar contrato")));
    assert!(l.iter().any(|s| s.contains("cierre de sprint")));
}

#[test]
fn fuente_rota_visible() {
    let l = pintar(&comun::completo(), 0);
    assert!(l.iter().any(|s| s.contains("sin datos de costo: formato cambió")), "{l:#?}");
    let e = comun::estado(r#"{"version":1,"fuentes":[{"fuente":"agentes","estado":"error"}]}"#);
    assert!(pintar(&e, 0).iter().any(|s| s.contains("sin datos de agentes: error")));
}

#[test]
fn sin_datos_no_se_muestra() {
    let e = comun::estado(
        r#"{"version":1,"fuentes":[{"fuente":"status_line","estado":"sin_datos"},{"fuente":"hooks","estado":"sin_datos"}]}"#,
    );
    assert_eq!(vista::linea_avisos(&e), "");
    assert!(!pintar(&e, 0).iter().any(|s| s.contains("sin datos de") || s.contains("sin señal")));
}

#[test]
fn version_distinta_avisa() {
    let e = comun::estado(r#"{"version":2}"#);
    assert!(pintar(&e, 0).iter().any(|s| s.contains("versión")));
    let e = comun::estado("{}");
    assert!(pintar(&e, 0).iter().any(|s| s.contains("versión")));
    assert!(!pintar(&comun::completo(), 0).iter().any(|s| s.contains("versión")));
}

#[test]
fn estado_vacio_no_rompe() {
    let e = comun::estado(r#"{"version":1}"#);
    for sel in [0, 7] {
        let l = pintar(&e, sel);
        assert!(l.iter().any(|s| s.contains("sin espacios")));
    }
}

#[test]
fn seleccion_fuera_de_rango_se_ajusta() {
    let l = pintar(&comun::completo(), 99);
    assert!(l.iter().any(|s| s.contains("suelta")));
}

#[test]
fn mensaje_reemplaza_la_ayuda() {
    let mut t = Terminal::new(TestBackend::new(100, 30)).unwrap();
    t.draw(|f| vista::dibujar_con(f, &comun::completo(), 0, Some("¿Abrir granito? (s/n)"))).unwrap();
    let b = t.backend().buffer();
    let ultima: String = (0..100).map(|x| b[(x, 29)].symbol()).collect();
    assert!(ultima.contains("¿Abrir granito? (s/n)"));
}

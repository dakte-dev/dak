use dak::cli::{interpretar, Orden, AYUDA};

fn a(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn sin_argumentos_abre_la_ventana() {
    assert_eq!(interpretar(&a(&[])), Orden::Ventana);
}

#[test]
fn status_vivo_es_el_panel_de_texto() {
    assert_eq!(interpretar(&a(&["status", "--vivo"])), Orden::Vivo);
    assert_eq!(interpretar(&a(&["status", "otra"])), Orden::Uso);
}

#[test]
fn status_e_instalar_son_reservados() {
    assert_eq!(interpretar(&a(&["status"])), Orden::Status);
    assert_eq!(interpretar(&a(&["instalar"])), Orden::Instalar { sin_telemetria: false });
    assert_eq!(interpretar(&a(&["instalar", "--sin-telemetria"])), Orden::Instalar { sin_telemetria: true });
    assert_eq!(interpretar(&a(&["instalar", "otra"])), Orden::Uso);
}

#[test]
fn proyecto_directa() {
    assert_eq!(interpretar(&a(&["granito"])), Orden::Abrir("granito".into()));
}

#[test]
fn abrir_funciona_siempre_incluso_con_nombres_reservados() {
    assert_eq!(interpretar(&a(&["abrir", "granito"])), Orden::Abrir("granito".into()));
    assert_eq!(interpretar(&a(&["abrir", "status"])), Orden::Abrir("status".into()));
    assert_eq!(interpretar(&a(&["abrir", "instalar"])), Orden::Abrir("instalar".into()));
    assert_eq!(interpretar(&a(&["abrir", "abrir"])), Orden::Abrir("abrir".into()));
}

#[test]
fn uso_incorrecto() {
    assert_eq!(interpretar(&a(&["abrir"])), Orden::Uso);
    assert_eq!(interpretar(&a(&["a", "b"])), Orden::Uso);
    assert_eq!(interpretar(&a(&["abrir", "a", "b"])), Orden::Uso);
}

#[test]
fn ayuda_documenta_abrir_y_nombres_reservados() {
    assert_eq!(interpretar(&a(&["--help"])), Orden::Ayuda);
    assert_eq!(interpretar(&a(&["-h"])), Orden::Ayuda);
    assert!(AYUDA.contains("dak abrir <proyecto>"));
    assert!(AYUDA.contains("dak proyecto a\u{f1}adir"));
    assert!(AYUDA.contains("status") && AYUDA.contains("instalar") && AYUDA.contains("reservad"));
}

#[test]
fn proyecto_anadir_con_o_sin_carpeta() {
    assert_eq!(interpretar(&a(&["proyecto", "a\u{f1}adir"])), Orden::ProyectoAnadir(None));
    assert_eq!(interpretar(&a(&["proyecto", "anadir"])), Orden::ProyectoAnadir(None));
    assert_eq!(interpretar(&a(&["proyecto", "a\u{f1}adir", "/x/y"])), Orden::ProyectoAnadir(Some("/x/y".into())));
}

#[test]
fn proyecto_es_reservado_y_su_uso_incorrecto_da_ayuda() {
    assert_eq!(interpretar(&a(&["proyecto"])), Orden::Uso);
    assert_eq!(interpretar(&a(&["proyecto", "borrar"])), Orden::Uso);
    assert_eq!(interpretar(&a(&["proyecto", "a\u{f1}adir", "a", "b"])), Orden::Uso);
    assert_eq!(interpretar(&a(&["abrir", "proyecto"])), Orden::Abrir("proyecto".into()));
}

#[test]
fn desinstalar_es_una_orden_reservada() {
    assert_eq!(interpretar(&a(&["desinstalar"])), Orden::Desinstalar);
    assert_eq!(interpretar(&a(&["desinstalar", "x"])), Orden::Uso);
    assert_eq!(interpretar(&a(&["abrir", "desinstalar"])), Orden::Abrir("desinstalar".into()));
    assert!(AYUDA.contains("dak desinstalar"));
}

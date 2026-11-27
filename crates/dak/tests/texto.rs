mod comun;
use dak::texto;

#[test]
fn resumen_una_linea_por_espacio() {
    let e = comun::completo();
    let r = texto::resumen(&e);
    let l: Vec<&str> = r.lines().collect();
    assert_eq!(l.len(), 5, "{r}"); // 4 espacios + Sin proyecto
    assert!(l[0].starts_with("● granito"));
    assert!(l[0].contains("espera 2 · 3 d"));
    assert!(l[1].starts_with("◐ obra"));
    assert!(l[2].starts_with("○ casa"));
    assert!(l[3].starts_with("· vacio"));
    assert!(l[4].contains("Sin proyecto"));
}

#[test]
fn resumen_vacio() {
    assert_eq!(texto::resumen(&comun::estado(r#"{"version":1}"#)).lines().count(), 1);
}

//! Equipos de agentes nativos: árbol falso de `~/.claude` en un directorio temporal.
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use dak_proto::{EstadoFuente, Fuente};
use dakd::almacen::{Almacen, Resultado, SesionViva, Umbrales};
use dakd::fuentes::equipos;

static N: AtomicU32 = AtomicU32::new(0);

/// Árbol temporal que se borra al terminar (también si la prueba falla).
struct Arbol(PathBuf);

impl Arbol {
    fn nuevo() -> Arbol {
        let d = std::env::temp_dir().join(format!("dakd-equipos-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Arbol(d)
    }
    fn escribir(&self, rel: &str, texto: &str) {
        let p = self.0.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, texto).unwrap();
    }
    fn ruta(&self) -> &Path {
        &self.0
    }
}

impl Drop for Arbol {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const CONFIG: &str = r#"{"name":"session-abcd1234","description":"SECRETO-DESC-EQUIPO","leadSessionId":"abcd1234-0000-0000-0000-000000000000",
 "members":[{"agentId":"lead@session-abcd1234","name":"team-lead","agentType":"team-lead","cwd":"/work/x","prompt":"SECRETO-PROMPT"},
 {"agentId":"r@session-abcd1234","name":"investigador","agentType":"Explore"}]}"#;

fn tarea(estado: &str) -> String {
    format!(r#"{{"id":"1","subject":"SECRETO-ASUNTO","description":"SECRETO-DESC-TAREA","status":"{estado}","blocks":[],"blockedBy":[]}}"#)
}

fn equipo_tipico(a: &Arbol) {
    a.escribir("teams/session-abcd1234/config.json", CONFIG);
    a.escribir("teams/session-abcd1234/inboxes/investigador.json", r#"[{"text":"SECRETO-MENSAJE"}]"#);
    for (i, e) in ["pending", "in_progress", "pending", "completed", "completed", "completed", "completed", "completed"].iter().enumerate() {
        a.escribir(&format!("tasks/session-abcd1234/{}.json", i + 1), &tarea(e));
    }
    a.escribir("tasks/session-abcd1234/.lock", "");
    a.escribir("tasks/session-abcd1234/.highwatermark", "8");
}

fn viva(id: &str, cwd: &str) -> SesionViva {
    SesionViva { session_id: id.into(), cwd: cwd.into(), nombre: None, ocupada: true, pid: None }
}

#[test]
fn equipo_con_miembros_y_tareas() {
    let a = Arbol::nuevo();
    equipo_tipico(&a);
    let leidos = equipos::leer(a.ruta()).unwrap().expect("las carpetas existen");
    assert_eq!(leidos.len(), 1);
    assert_eq!(leidos[0].nombre, "session-abcd1234");
    assert_eq!(leidos[0].miembros, ["team-lead", "investigador"]);
    assert_eq!((leidos[0].abiertas, leidos[0].hechas), (3, 5));

    let mut al = Almacen::new(Umbrales::default());
    al.fijar_vivas(vec![viva("abcd1234-0000-0000-0000-000000000000", "/work/x"), viva("ffff0000-1", "/otro")], 0);
    al.fijar_equipos(leidos);
    al.registrar_fuente(Fuente::Equipos, Resultado::Ok);
    let e = al.estado(0);
    let s = e.sin_espacio.iter().find(|s| s.session_id.starts_with("abcd1234")).unwrap();
    let eq = s.equipo.as_ref().expect("la sesión líder tiene equipo");
    assert_eq!(eq.nombre, "session-abcd1234");
    assert_eq!(eq.miembros, ["team-lead", "investigador"]);
    assert_eq!((eq.tareas_abiertas, eq.tareas_hechas), (3, 5));
    assert!(e.sin_espacio.iter().find(|s| s.session_id.starts_with("ffff")).unwrap().equipo.is_none());
    let f = e.fuentes.iter().find(|f| f.fuente == Fuente::Equipos).unwrap();
    assert_eq!(f.estado, EstadoFuente::Ok);
}

#[test]
fn equipo_sin_sesion_lider_va_por_cwd() {
    let a = Arbol::nuevo();
    a.escribir("teams/mi-equipo/config.json", r#"{"cwd":"/work/y","members":[{"name":"a"}]}"#);
    let mut al = Almacen::new(Umbrales::default());
    al.fijar_vivas(vec![viva("11111111-x", "/work/y"), viva("22222222-x", "/otro")], 0);
    al.fijar_equipos(equipos::leer(a.ruta()).unwrap().unwrap());
    let e = al.estado(0);
    let con: Vec<&str> = e.sin_espacio.iter().filter(|s| s.equipo.is_some()).map(|s| s.session_id.as_str()).collect();
    assert_eq!(con, ["11111111-x"]);
}

#[test]
fn sin_equipos_sin_ruido() {
    let a = Arbol::nuevo();
    assert_eq!(equipos::leer(a.ruta()).unwrap(), None);
    // Las carpetas existen pero vacías: sin equipos.
    fs::create_dir_all(a.ruta().join("teams")).unwrap();
    assert_eq!(equipos::leer(a.ruta()).unwrap(), Some(vec![]));

    let mut al = Almacen::new(Umbrales::default());
    al.fijar_vivas(vec![viva("abcd1234-1", "/w")], 0);
    al.fijar_equipos_ausentes();
    let e = al.estado(0);
    assert!(e.sin_espacio[0].equipo.is_none());
    let f = e.fuentes.iter().find(|f| f.fuente == Fuente::Equipos).unwrap();
    assert_eq!((f.estado, f.detalle.as_deref()), (EstadoFuente::SinDatos, None));
}

#[test]
fn formato_raro_apaga_solo_equipos() {
    for raro in ["esto no es json", r#"{"members":"nadie"}"#, "[1,2]", r#"{"members":[{"name":7}]}"#] {
        let a = Arbol::nuevo();
        a.escribir("teams/session-abcd1234/config.json", raro);
        assert!(equipos::leer(a.ruta()).is_err(), "{raro}");
    }
    let mut al = Almacen::new(Umbrales::default());
    al.registrar_fuente(Fuente::Espacios, Resultado::Ok);
    for _ in 0..3 {
        al.registrar_fuente(Fuente::Equipos, Resultado::FalloFormato("equipos: raro".into()));
    }
    let e = al.estado(0);
    let est = |x: Fuente| e.fuentes.iter().find(|f| f.fuente == x).unwrap().estado;
    assert_eq!(est(Fuente::Equipos), EstadoFuente::FormatoCambio);
    assert_eq!(est(Fuente::Espacios), EstadoFuente::Ok);
    assert_eq!(est(Fuente::Pedidos), EstadoFuente::SinDatos);
    assert_eq!(est(Fuente::Agentes), EstadoFuente::SinDatos);
}

#[test]
fn no_guarda_descripciones() {
    let a = Arbol::nuevo();
    equipo_tipico(&a);
    let leidos = equipos::leer(a.ruta()).unwrap().unwrap();
    let mut al = Almacen::new(Umbrales::default());
    al.fijar_vivas(vec![viva("abcd1234-0000", "/work/x")], 0);
    al.fijar_equipos(leidos.clone());
    let texto = format!("{}{:?}", serde_json::to_string(&al.estado(0)).unwrap(), leidos);
    assert!(texto.contains("investigador"));
    assert!(!texto.contains("SECRETO"), "{texto}");
}

#[test]
fn topes_y_saneado() {
    let a = Arbol::nuevo();
    let largo = "x".repeat(200);
    let miembros: Vec<String> = (0..40).map(|i| format!(r#"{{"name":"m{i}\u0007{largo}"}}"#)).collect();
    a.escribir("teams/t1/config.json", &format!(r#"{{"members":[{}]}}"#, miembros.join(",")));
    // Una tarea mayor de 64 KB no se lee.
    a.escribir("tasks/t1/1.json", &format!(r#"{{"status":"pending","description":"{}"}}"#, "y".repeat(70_000)));
    a.escribir("tasks/t1/2.json", &tarea("pending"));
    let l = equipos::leer(a.ruta()).unwrap().unwrap();
    assert!(l[0].miembros.len() <= 20);
    assert!(l[0].miembros.iter().all(|m| m.chars().count() <= 32 && !m.contains('\u{7}')));
    assert_eq!(l[0].abiertas, 1);
    // Más de 200 tareas en un equipo: se leen 200 y el conteo queda marcado como parcial.
    let b = Arbol::nuevo();
    b.escribir("teams/t2/config.json", r#"{"members":[]}"#);
    for i in 0..250 {
        b.escribir(&format!("tasks/t2/{i}.json"), &tarea("completed"));
    }
    let l = equipos::leer(b.ruta()).unwrap().unwrap();
    assert_eq!((l[0].hechas, l[0].parcial), (200, true));
    assert!(!equipos::leer(a.ruta()).unwrap().unwrap()[0].parcial);
}

#[test]
fn el_tope_de_tareas_es_por_equipo() {
    // Un equipo enorme no deja sin leer a los demás.
    let a = Arbol::nuevo();
    for t in ["t1", "t2", "t3"] {
        a.escribir(&format!("teams/{t}/config.json"), r#"{"members":[]}"#);
    }
    for i in 0..150 {
        a.escribir(&format!("tasks/t1/{i}.json"), &tarea("completed"));
        a.escribir(&format!("tasks/t2/{i}.json"), &tarea("pending"));
        a.escribir(&format!("tasks/t3/{i}.json"), &tarea("pending"));
    }
    let l = equipos::leer(a.ruta()).unwrap().unwrap();
    assert_eq!(l.len(), 3);
    for e in &l {
        assert_eq!(e.abiertas + e.hechas, 150, "{}", e.nombre);
        assert!(!e.parcial);
    }
}

#[test]
fn hasta_veinte_equipos() {
    let a = Arbol::nuevo();
    for i in 0..25 {
        a.escribir(&format!("teams/e{i:02}/config.json"), r#"{"members":[]}"#);
    }
    assert_eq!(equipos::leer(a.ruta()).unwrap().unwrap().len(), 20);
}

#[test]
fn tarea_ilegible_se_salta_y_config_ilegible_es_fallo() {
    let a = Arbol::nuevo();
    a.escribir("teams/t1/config.json", r#"{"members":[]}"#);
    a.escribir("tasks/t1/1.json", "esto no es json");
    a.escribir("tasks/t1/2.json", r#"{"status":7}"#);
    a.escribir("tasks/t1/3.json", &tarea("pending"));
    let l = equipos::leer(a.ruta()).unwrap().unwrap();
    assert_eq!((l[0].abiertas, l[0].hechas, l[0].parcial), (1, 0, false));
    // Solo un config.json ilegible es fallo de formato.
    a.escribir("teams/t2/config.json", "roto");
    assert!(equipos::leer(a.ruta()).is_err());
}

#[cfg(unix)]
#[test]
fn enlaces_y_no_regulares_no_se_siguen() {
    let a = Arbol::nuevo();
    a.escribir("fuera/config.json", CONFIG);
    fs::create_dir_all(a.ruta().join("teams")).unwrap();
    // Carpeta de equipo que es un enlace, y config.json que es un enlace.
    std::os::unix::fs::symlink(a.ruta().join("fuera"), a.ruta().join("teams/enlace")).unwrap();
    fs::create_dir_all(a.ruta().join("teams/real")).unwrap();
    std::os::unix::fs::symlink(a.ruta().join("fuera/config.json"), a.ruta().join("teams/real/config.json")).unwrap();
    assert_eq!(equipos::leer(a.ruta()).unwrap().unwrap().len(), 0);
}

#[test]
fn solo_lee_teams_y_tasks() {
    let a = Arbol::nuevo();
    equipo_tipico(&a);
    // Un archivo inválido en otra carpeta de la raíz ni se mira.
    a.escribir("settings.json", "no json");
    a.escribir("projects/x/config.json", "no json");
    assert!(equipos::leer(a.ruta()).is_ok());
}

#[cfg(unix)]
#[test]
fn teams_o_tasks_enlace_no_se_siguen() {
    // `teams` es un enlace a un árbol con un equipo válido; `tasks` es una carpeta real.
    let a = Arbol::nuevo();
    a.escribir("fuera/uno/config.json", CONFIG);
    fs::create_dir_all(a.ruta().join("tasks")).unwrap();
    std::os::unix::fs::symlink(a.ruta().join("fuera"), a.ruta().join("teams")).unwrap();
    assert_eq!(equipos::leer(a.ruta()).unwrap().unwrap().len(), 0);

    // `tasks` es un enlace: sus tareas no cuentan.
    let b = Arbol::nuevo();
    b.escribir("teams/uno/config.json", CONFIG);
    b.escribir("fuera/uno/1.json", &tarea("completed"));
    std::os::unix::fs::symlink(b.ruta().join("fuera"), b.ruta().join("tasks")).unwrap();
    let l = equipos::leer(b.ruta()).unwrap().unwrap();
    assert_eq!((l.len(), l[0].hechas), (1, 0));
}

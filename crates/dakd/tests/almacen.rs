use dak_proto::MotivoAlerta;
use dak_proto::{Actividad, EstadoFuente, Fuente, Sesion};
use dakd::almacen::{Almacen, Resultado, EspacioFuente, SesionViva, Umbrales};
use dakd::fuentes::Cambio;

fn esp(slug: &str, ws: Option<&str>, repos: &[&str]) -> EspacioFuente {
    EspacioFuente {
        slug: slug.into(),
        nombre: slug.into(),
        workspace: ws.map(|s| s.to_string()),
        repos: repos.iter().map(|s| s.to_string()).collect(),
        esperando: 0,
        dias_espera_max: None,
        ultimo_cierre: None,
        avisos: vec![],
    }
}

fn viva(id: &str, cwd: &str, ocupada: bool) -> SesionViva {
    SesionViva { session_id: id.into(), cwd: cwd.into(), nombre: None, ocupada, pid: None }
}

fn uso(id: &str, cwd: &str, pct: Option<f32>, tokens: Option<u64>, costo: Option<f64>) -> Cambio {
    Cambio::Uso {
        session_id: id.into(),
        cwd: Some(cwd.into()),
        modelo: None,
        contexto_pct: pct,
        contexto_tokens: tokens,
        costo_usd: costo,
        limite_5h: None,
        limite_7d: None,
        panel: None,
    }
}

fn act(id: &str, a: Actividad) -> Cambio {
    Cambio::Actividad { session_id: id.into(), cwd: None, actividad: a }
}

fn nuevo() -> Almacen {
    Almacen::new(Umbrales::default())
}

fn todas(a: &Almacen, t: i64) -> Vec<Sesion> {
    let e = a.estado(t);
    let mut v: Vec<Sesion> = e.espacios.into_iter().flat_map(|e| e.sesiones).collect();
    v.extend(e.sin_espacio);
    v
}

#[test]
fn umbrales_por_defecto() {
    let u = Umbrales::default();
    assert_eq!(u.contexto_pct, 60.0);
    assert_eq!(u.contexto_tokens, 150_000);
}

#[test]
fn une_por_componentes() {
    let mut a = nuevo();
    a.fijar_espacios(vec![esp("granito", Some("/home/u/granito"), &[]), esp("app", Some("/home/u/granito-app"), &[])]);
    a.aplicar(uso("s1", "/home/u/granito-app/src", None, None, None), 0);
    let e = a.estado(0);
    let app = e.espacios.iter().find(|x| x.slug == "app").unwrap();
    let granito = e.espacios.iter().find(|x| x.slug == "granito").unwrap();
    assert_eq!(app.sesiones.len(), 1);
    assert!(granito.sesiones.is_empty());
}

#[test]
fn une_por_repos_y_exacto() {
    let mut a = nuevo();
    a.fijar_espacios(vec![esp("x", None, &["/r/uno"])]);
    a.aplicar(uso("s1", "/r/uno", None, None, None), 0);
    assert_eq!(a.estado(0).espacios[0].sesiones.len(), 1);
}

#[test]
fn ruta_mas_larga_gana() {
    let mut a = nuevo();
    a.fijar_espacios(vec![esp("grande", Some("/home/u"), &[]), esp("chico", None, &["/home/u/granito"])]);
    a.aplicar(uso("s1", "/home/u/granito/src", None, None, None), 0);
    let e = a.estado(0);
    assert_eq!(e.espacios.iter().find(|x| x.slug == "chico").unwrap().sesiones.len(), 1);
    assert!(e.espacios.iter().find(|x| x.slug == "grande").unwrap().sesiones.is_empty());
}

#[test]
fn sin_espacio_no_se_descarta() {
    let mut a = nuevo();
    a.fijar_espacios(vec![esp("granito", Some("/home/u/granito"), &[])]);
    a.aplicar(uso("s1", "/tmp", None, None, None), 0);
    let e = a.estado(0);
    assert_eq!(e.sin_espacio.len(), 1);
    assert_eq!(e.sin_espacio[0].session_id, "s1");
}

#[test]
fn cerrada_sin_session_end() {
    let mut a = nuevo();
    a.fijar_vivas(vec![viva("s1", "/tmp", true)], 0);
    assert_eq!(todas(&a, 0).len(), 1);
    a.fijar_vivas(vec![viva("s1", "/tmp", true)], 1000);
    assert_eq!(todas(&a, 1000).len(), 1);
    a.fijar_vivas(vec![], 2000);
    assert_eq!(todas(&a, 2000).len(), 0);
}

#[test]
fn solo_hooks_caduca_a_los_10_min() {
    let mut a = nuevo();
    a.aplicar(act("h1", Actividad::Trabajando), 0);
    assert_eq!(todas(&a, 599_999).len(), 1);
    assert_eq!(todas(&a, 600_000).len(), 0);
    // fijar_vivas también la purga
    a.fijar_vivas(vec![], 600_000);
    assert_eq!(todas(&a, 600_000).len(), 0);
}

#[test]
fn hooks_con_cambios_renueva_caducidad() {
    let mut a = nuevo();
    a.aplicar(act("h1", Actividad::Trabajando), 0);
    a.aplicar(act("h1", Actividad::Trabajando), 500_000);
    assert_eq!(todas(&a, 1_000_000).len(), 1);
}

#[test]
fn actividad_cae_a_quieta() {
    let mut a = nuevo();
    a.aplicar(act("s1", Actividad::Trabajando), 0);
    a.fijar_vivas(vec![viva("s1", "/tmp", false)], 61_000);
    assert_eq!(todas(&a, 61_000)[0].actividad, Actividad::Quieta);
    // con 60 s exactos sigue mandando el hook
    assert_eq!(todas(&a, 60_000)[0].actividad, Actividad::Trabajando);
}

#[test]
fn actividad_hook_manda_si_ocupada() {
    let mut a = nuevo();
    a.aplicar(act("s1", Actividad::EsperandoRespuesta), 0);
    a.fijar_vivas(vec![viva("s1", "/tmp", true)], 120_000);
    assert_eq!(todas(&a, 120_000)[0].actividad, Actividad::EsperandoRespuesta);
}

#[test]
fn actividad_sin_hook_sale_de_ocupada() {
    let mut a = nuevo();
    a.fijar_vivas(vec![viva("s1", "/tmp", true), viva("s2", "/tmp", false)], 0);
    let v = todas(&a, 0);
    assert_eq!(v.iter().find(|s| s.session_id == "s1").unwrap().actividad, Actividad::Trabajando);
    assert_eq!(v.iter().find(|s| s.session_id == "s2").unwrap().actividad, Actividad::Quieta);
}

#[test]
fn alerta_por_pct() {
    let mut a = nuevo();
    a.aplicar(uso("a", "/tmp", Some(60.0), None, None), 0);
    a.aplicar(uso("b", "/tmp", Some(59.9), None, None), 0);
    let v = todas(&a, 0);
    assert!(v.iter().find(|s| s.session_id == "a").unwrap().alerta_cara);
    assert!(!v.iter().find(|s| s.session_id == "b").unwrap().alerta_cara);
}

#[test]
fn alerta_por_tokens() {
    let mut a = nuevo();
    a.aplicar(uso("a", "/tmp", None, Some(150_000), None), 0);
    a.aplicar(uso("b", "/tmp", None, Some(149_999), None), 0);
    let v = todas(&a, 0);
    assert!(v.iter().find(|s| s.session_id == "a").unwrap().alerta_cara);
    assert!(!v.iter().find(|s| s.session_id == "b").unwrap().alerta_cara);
}

#[test]
fn dos_sesiones_mismo_espacio() {
    let mut a = nuevo();
    a.fijar_espacios(vec![esp("granito", Some("/home/u/granito"), &[])]);
    a.aplicar(uso("a", "/home/u/granito", Some(70.0), None, Some(1.5)), 0);
    a.aplicar(uso("b", "/home/u/granito/x", Some(10.0), None, Some(2.5)), 0);
    let e = a.estado(0);
    let s = &e.espacios[0].sesiones;
    assert_eq!(s.len(), 2);
    let sa = s.iter().find(|x| x.session_id == "a").unwrap();
    let sb = s.iter().find(|x| x.session_id == "b").unwrap();
    assert_eq!(sa.costo_usd, Some(1.5));
    assert_eq!(sb.costo_usd, Some(2.5));
    assert!(sa.alerta_cara);
    assert!(!sb.alerta_cara);
}

#[test]
fn tokens_no_suman_al_costo() {
    let mut a = nuevo();
    a.aplicar(uso("a", "/tmp", None, None, Some(1.0)), 0);
    a.aplicar(Cambio::Tokens { session_id: "a".into(), agente: Some("x".into()), costo_usd: 5.0, delta: false }, 0);
    assert_eq!(todas(&a, 0)[0].costo_usd, Some(1.0));
}

#[test]
fn subagentes_no_negativos() {
    let mut a = nuevo();
    let sub = |inicio| Cambio::Subagente { session_id: "a".into(), inicio, agente_id: None, tipo: None, ts_ms: 0, resultado: None };
    a.aplicar(sub(false), 0);
    assert_eq!(todas(&a, 0)[0].subagentes_activos, 0);
    a.aplicar(sub(true), 0);
    a.aplicar(sub(true), 0);
    a.aplicar(sub(false), 0);
    assert_eq!(todas(&a, 0)[0].subagentes_activos, 1);
    a.aplicar(sub(false), 0);
    a.aplicar(sub(false), 0);
    a.aplicar(sub(true), 0);
    assert_eq!(todas(&a, 0)[0].subagentes_activos, 1);
}

#[test]
fn skills_unicas_con_tope() {
    let mut a = nuevo();
    let sk = |n: &str| Cambio::Skill { session_id: "a".into(), nombre: n.into() };
    a.aplicar(sk("b"), 0);
    a.aplicar(sk("a"), 0);
    a.aplicar(sk("b"), 0);
    assert_eq!(todas(&a, 0)[0].skills, vec!["b", "a"]);
    for i in 0..30 {
        a.aplicar(sk(&format!("k{i}")), 0);
    }
    let s = &todas(&a, 0)[0].skills;
    assert_eq!(s.len(), 20);
    assert_eq!(s[0], "b");
}

#[test]
fn fin_elimina() {
    let mut a = nuevo();
    a.aplicar(act("a", Actividad::Trabajando), 0);
    a.aplicar(Cambio::Fin { session_id: "a".into() }, 1);
    assert!(todas(&a, 1).is_empty());
}

#[test]
fn formato_cambio_tras_3_errores() {
    let mut a = nuevo();
    let est = |a: &Almacen| {
        a.estado(0).fuentes.into_iter().find(|f| f.fuente == Fuente::Hooks).unwrap().estado
    };
    a.registrar_fuente(Fuente::Hooks, Resultado::FalloFormato("x".into()));
    assert_eq!(est(&a), EstadoFuente::Error);
    a.registrar_fuente(Fuente::Hooks, Resultado::FalloFormato("x".into()));
    assert_eq!(est(&a), EstadoFuente::Error);
    a.registrar_fuente(Fuente::Hooks, Resultado::FalloFormato("x".into()));
    assert_eq!(est(&a), EstadoFuente::FormatoCambio);
    a.registrar_fuente(Fuente::Hooks, Resultado::Ok);
    assert_eq!(est(&a), EstadoFuente::Ok);
    a.registrar_fuente(Fuente::Hooks, Resultado::FalloFormato("x".into()));
    assert_eq!(est(&a), EstadoFuente::Error);
}

#[test]
fn fuentes_son_ocho_y_sin_datos() {
    let mut a = nuevo();
    let e = a.estado(0);
    assert_eq!(e.fuentes.len(), 8);
    assert!(e.fuentes.iter().all(|f| f.estado == EstadoFuente::SinDatos));
    assert!(!e.fuentes.iter().any(|f| f.fuente == Fuente::Otra));
    a.aplicar(uso("a", "/tmp", None, None, None), 0);
    a.fijar_vivas(vec![], 0);
    let e = a.estado(0);
    let g = |x| e.fuentes.iter().find(|f| f.fuente == x).unwrap().estado;
    assert_eq!(g(Fuente::StatusLine), EstadoFuente::Ok);
    assert_eq!(g(Fuente::Agentes), EstadoFuente::Ok);
    assert_eq!(g(Fuente::Hooks), EstadoFuente::SinDatos);
}

#[test]
fn workspace_vacio_no_absorbe() {
    let mut a = nuevo();
    a.fijar_espacios(vec![
        esp("vacio", Some(""), &[""]),
        esp("raiz", Some("/"), &["/"]),
        esp("rel", Some("rel/x"), &["rel/x"]),
    ]);
    a.aplicar(uso("s1", "/rel/x/y", None, None, None), 0);
    a.aplicar(uso("s2", "/tmp", None, None, None), 0);
    let e = a.estado(0);
    assert!(e.espacios.iter().all(|x| x.sesiones.is_empty()));
    assert_eq!(e.sin_espacio.len(), 2);
}

#[test]
fn fallo_de_comando_es_error_y_no_cuenta_para_formato() {
    let mut a = nuevo();
    let estado_de = |a: &Almacen| a.estado(0).fuentes.into_iter().find(|f| f.fuente == Fuente::Espacios).unwrap().estado;
    for _ in 0..5 {
        a.registrar_fuente(Fuente::Espacios, Resultado::FalloComando("no existe".into()));
        assert_eq!(estado_de(&a), EstadoFuente::Error);
    }
    // Dos fallos de formato y luego uno de comando: el contador de formato no se reinicia.
    a.registrar_fuente(Fuente::Espacios, Resultado::FalloFormato("x".into()));
    a.registrar_fuente(Fuente::Espacios, Resultado::FalloFormato("x".into()));
    a.registrar_fuente(Fuente::Espacios, Resultado::FalloComando("lento".into()));
    assert_eq!(estado_de(&a), EstadoFuente::Error);
    a.registrar_fuente(Fuente::Espacios, Resultado::FalloFormato("x".into()));
    assert_eq!(estado_de(&a), EstadoFuente::FormatoCambio);
}

#[test]
fn tope_de_sesiones() {
    let mut a = nuevo();
    let vivas: Vec<String> = (0..5).map(|i| format!("viva{i}")).collect();
    a.fijar_vivas(vivas.iter().map(|id| viva(id, "/x", true)).collect(), 0);
    // 3000 sesiones falsas conocidas solo por hooks, cada una un ms después de la anterior.
    for i in 0..3000 {
        a.aplicar(act(&format!("falsa{i}"), Actividad::Trabajando), 1 + i as i64);
    }
    let v = todas(&a, 3001);
    assert!(v.len() <= 64, "{} sesiones", v.len());
    for id in &vivas {
        assert!(v.iter().any(|s| &s.session_id == id), "se perdió {id}");
    }
    // Entre las falsas sobreviven las más recientes.
    assert!(v.iter().any(|s| s.session_id == "falsa2999"));
    assert!(!v.iter().any(|s| s.session_id == "falsa0"));
}

#[test]
fn tope_descarta_la_mas_antigua_sin_agentes() {
    let mut a = nuevo();
    a.fijar_vivas(vec![viva("viva", "/x", true)], 0); // la más antigua de todas, pero está en agents
    for i in 0..63 {
        a.aplicar(act(&format!("h{i}"), Actividad::Trabajando), 100 + i as i64);
    }
    assert_eq!(todas(&a, 200).len(), 64);
    a.aplicar(act("nueva", Actividad::Trabajando), 300);
    let ids: Vec<String> = todas(&a, 300).into_iter().map(|s| s.session_id).collect();
    assert_eq!(ids.len(), 64);
    assert!(ids.contains(&"viva".to_string()));
    assert!(ids.contains(&"nueva".to_string()));
    assert!(!ids.contains(&"h0".to_string()), "h0 era la más antigua sin agents");
    assert!(ids.contains(&"h1".to_string()));
}

#[test]
fn tope_no_descarta_vivas() {
    let mut a = nuevo();
    let vivas: Vec<SesionViva> = (0..70).map(|i| viva(&format!("v{i}"), "/x", true)).collect();
    a.fijar_vivas(vivas, 0);
    assert_eq!(todas(&a, 0).len(), 70, "las de claude agents nunca se descartan por el tope");
    a.aplicar(act("hook", Actividad::Trabajando), 1);
    assert_eq!(todas(&a, 1).len(), 70);
}

#[test]
fn uso_con_panel() {
    let mut a = nuevo();
    let con = |panel| match uso("a", "/x", None, None, None) {
        Cambio::Uso { session_id, cwd, .. } => Cambio::Uso {
            session_id, cwd, modelo: None, contexto_pct: None, contexto_tokens: None, costo_usd: None,
            limite_5h: None, limite_7d: None, panel,
        },
        _ => unreachable!(),
    };
    let panel = |a: &Almacen| a.estado(1).sin_espacio.iter().find(|s| s.session_id == "a").unwrap().panel;
    a.aplicar(con(Some(3)), 0);
    assert_eq!(panel(&a), Some(3));
    // Un Uso sin panel no borra el último conocido.
    a.aplicar(con(None), 1);
    assert_eq!(panel(&a), Some(3));
    // El último que informó gana.
    a.aplicar(con(Some(5)), 2);
    assert_eq!(panel(&a), Some(5));
}

#[test]
fn memoria_se_conserva_si_la_medicion_falla_y_se_quita_si_no_hay_proceso() {
    use dak_proto::{MemoriaSesion, ProcesoMem};
    let mut a = Almacen::new(Umbrales::default());
    a.fijar_vivas(vec![viva("a", "/x", true), viva("b", "/x", true)], 1000);
    let m = MemoriaSesion { total_mb: 412.0, procesos: vec![ProcesoMem { nombre: "claude".into(), mb: 412.0, es_mcp: false }] };
    a.fijar_memoria([("a".to_string(), Some(m.clone()))].into(), 1500);
    let mem = |a: &Almacen, id: &str| a.estado(9000).sin_espacio.iter().find(|s| s.session_id == id).unwrap().memoria.clone();
    assert_eq!(mem(&a, "a"), Some(m.clone()));
    assert_eq!(mem(&a, "b"), None);
    // Medicion cortada por tiempo: el mapa viene vacio y el ultimo valor bueno sigue.
    a.fijar_memoria(Default::default(), 11_000);
    assert_eq!(mem(&a, "a"), Some(m.clone()));
    // Medida sin proceso: se quita.
    a.fijar_memoria([("a".to_string(), None)].into(), 21_000);
    assert_eq!(mem(&a, "a"), None);
    // Y si la sesion desaparece, desaparece con su memoria.
    a.fijar_memoria([("b".to_string(), Some(m.clone()))].into(), 22_000);
    a.fijar_vivas(vec![viva("a", "/x", true)], 23_000);
    assert!(a.estado(24_000).sin_espacio.iter().all(|s| s.session_id != "b"));
}

#[test]
fn conversaciones_van_en_su_espacio_y_se_reemplazan() {
    use dak_proto::Conversaciones;
    use std::collections::HashMap;
    let mut a = nuevo();
    a.fijar_espacios(vec![esp("granito", Some("/home/u/granito"), &[]), esp("otra", Some("/home/u/otra"), &[])]);
    assert_eq!(a.estado(0).espacios[0].conversaciones, None);
    let c = Conversaciones { archivos: 4, mb: 320.0, mas_antigua: Some("2026-09-03".into()) };
    a.fijar_conversaciones(HashMap::from([("granito".to_string(), Some(c.clone()))]));
    let e = a.estado(0);
    assert_eq!(e.espacios[0].conversaciones, Some(c));
    assert_eq!(e.espacios[1].conversaciones, None, "sin carpeta, sin dato");
    // Una medida nueva sustituye a la anterior (la carpeta pudo desaparecer).
    a.fijar_conversaciones(HashMap::new());
    assert_eq!(a.estado(0).espacios[0].conversaciones, None);
}

#[test]
fn espacios_fuente_devuelve_los_ultimos() {
    let mut a = nuevo();
    assert!(a.espacios_fuente().is_empty());
    a.fijar_espacios(vec![esp("granito", Some("/home/u/granito"), &["/r"])]);
    assert_eq!(a.espacios_fuente(), vec![esp("granito", Some("/home/u/granito"), &["/r"])]);
}

#[test]
fn conversaciones_ilegibles_conservan_el_ultimo_valor_bueno() {
    use dak_proto::Conversaciones;
    use std::collections::HashMap;
    let mut a = nuevo();
    a.fijar_espacios(vec![esp("granito", Some("/home/u/granito"), &[])]);
    let c = Conversaciones { archivos: 4, mb: 320.0, mas_antigua: None };
    a.fijar_conversaciones(HashMap::from([("granito".to_string(), Some(c.clone()))]));
    a.fijar_conversaciones(HashMap::from([("granito".to_string(), None)]));
    assert_eq!(a.estado(0).espacios[0].conversaciones, Some(c));
}

#[test]
fn formato_cambiado_de_retomar_es_inmediato_y_se_recupera() {
    let mut a = nuevo();
    let est = |a: &Almacen| a.estado(0).fuentes.iter().find(|f| f.fuente == Fuente::Retomar).unwrap().estado;
    assert_eq!(est(&a), EstadoFuente::SinDatos);
    a.registrar_fuente(Fuente::Retomar, Resultado::FormatoCambiado("x".into()));
    assert_eq!(est(&a), EstadoFuente::FormatoCambio, "sin esperar tres fallos seguidos");
    a.registrar_fuente(Fuente::Retomar, Resultado::Ok);
    assert_eq!(est(&a), EstadoFuente::Ok);
}

#[test]
fn alerta_dice_por_que_salta() {
    let mut a = nuevo();
    // Pocos por ciento pero muchos tokens (ventana de 1M): salta por tokens.
    a.aplicar(uso("tok", "/tmp", Some(16.0), Some(160_000), None), 0);
    a.aplicar(uso("pct", "/tmp", Some(62.0), Some(10_000), None), 0);
    a.aplicar(uso("ambas", "/tmp", Some(70.0), Some(200_000), None), 0);
    a.aplicar(uso("nada", "/tmp", Some(10.0), Some(10_000), None), 0);
    let v = todas(&a, 0);
    let m = |id: &str| v.iter().find(|s| s.session_id == id).unwrap().alerta_motivo;
    assert_eq!(m("tok"), Some(MotivoAlerta::Tokens));
    assert_eq!(m("pct"), Some(MotivoAlerta::Pct));
    assert_eq!(m("ambas"), Some(MotivoAlerta::Pct), "con las dos, el porcentaje que ya se ve en la barra");
    assert_eq!(m("nada"), None);
    // Los umbrales no cambian: el motivo existe exactamente cuando hay alerta.
    assert!(v.iter().all(|s| s.alerta_cara == s.alerta_motivo.is_some()));
}

use dak_proto::*;

fn sesion(id: &str, act: Actividad) -> Sesion {
    Sesion {
        session_id: id.into(),
        cwd: "/home/x".into(),
        nombre: Some("n".into()),
        actividad: act,
        modelo: Some("m".into()),
        contexto_pct: Some(12.5),
        contexto_tokens: Some(1000),
        costo_usd: Some(0.25),
        limite_5h: Some(Limite { usado_pct: 10.0, reinicia: 1 }),
        limite_7d: None,
        skills: vec!["a".into()],
        subagentes_activos: 2,
        alerta_cara: true,
        alerta_motivo: Some(MotivoAlerta::Tokens),
        ultima_actividad: 5,
        panel: Some(4),
        linea: vec![],
        memoria: Some(MemoriaSesion { total_mb: 412.5, procesos: vec![ProcesoMem { nombre: "context7 (mcp)".into(), mb: 80.0, es_mcp: true }] }),
        equipo: Some(EquipoNativo { nombre: "session-abcd1234".into(), miembros: vec!["lider".into()], tareas_abiertas: 3, tareas_hechas: 5, parcial: false }),
    }
}

#[test]
fn ida_y_vuelta() {
    let e = Estado {
        version: VERSION_ESTADO,
        generado: 42,
        espacios: vec![Espacio {
            slug: "s".into(),
            nombre: "S".into(),
            workspace: Some("w".into()),
            esperando: 1,
            dias_espera_max: Some(3),
            ultimo_cierre: Some("2026-01-01".into()),
            avisos: vec![Aviso { texto: "t".into(), nivel: NivelAviso::Urgente, fecha: None }],
            sesiones: vec![
                sesion("1", Actividad::Trabajando),
                sesion("2", Actividad::Quieta),
            ],
            conversaciones: Some(Conversaciones { archivos: 3, mb: 12.5, mas_antigua: Some("2026-09-03".into()) }),
            pedidos: vec![],
            pedidos_total: 0,
        }],
        sin_espacio: vec![
            sesion("3", Actividad::EsperandoRespuesta),
            sesion("4", Actividad::Desconocida),
        ],
        fuentes: vec![SaludFuente {
            fuente: Fuente::StatusLine,
            estado: EstadoFuente::FormatoCambio,
            detalle: None,
        }],
        paneles: vec![PanelEstado { panel: 4, agente: TipoAgente::Codex, proyecto: Some("s".into()), cwd: "/x".into(), titulo: None }],
        interfaz: Interfaz { nombre_grupo: "Obras".into(), origen: OrigenProyectos::Config, esperas: true, revision: false, ajustes_instalados: true },
    };
    let j = serde_json::to_string(&e).unwrap();
    let v: Estado = serde_json::from_str(&j).unwrap();
    assert_eq!(e, v);
}

#[test]
fn tolerante_a_campos_nuevos() {
    let j = r#"{"version":1,"generado":0,"futuro":1,
      "espacios":[{"slug":"s","nombre":"S","esperando":0,"futuro":1,
        "sesiones":[{"session_id":"a","cwd":"/","actividad":"quieta","subagentes_activos":0,
          "alerta_cara":false,"ultima_actividad":0,"futuro":1}]}]}"#;
    let e: Estado = serde_json::from_str(j).unwrap();
    assert_eq!(e.espacios[0].sesiones.len(), 1);
}

#[test]
fn campos_ausentes() {
    let e: Estado = serde_json::from_str(r#"{"version":1,"generado":0}"#).unwrap();
    assert!(e.espacios.is_empty() && e.sin_espacio.is_empty() && e.fuentes.is_empty());
}

#[test]
fn nivel_aviso_texto() {
    assert_eq!(serde_json::to_string(&NivelAviso::Atencion).unwrap(), "\"atencion\"");
}

#[test]
fn escalares_ausentes() {
    let e: Espacio = serde_json::from_str(r#"{"slug":"s"}"#).unwrap();
    assert_eq!(e.slug, "s");
    assert_eq!(e.esperando, 0);
    let s: Sesion = serde_json::from_str(r#"{"session_id":"a"}"#).unwrap();
    assert_eq!(s.session_id, "a");
    assert_eq!(s.actividad, Actividad::Desconocida);
    let _: Estado = serde_json::from_str(r#"{}"#).unwrap();
}

#[test]
fn enum_desconocido() {
    let s: Sesion = serde_json::from_str(r#"{"session_id":"a","actividad":"volando"}"#).unwrap();
    assert_eq!(s.actividad, Actividad::Desconocida);
    let a: Aviso = serde_json::from_str(r#"{"texto":"t","nivel":"rojo"}"#).unwrap();
    assert_eq!(a.nivel, NivelAviso::Info);
    let f: SaludFuente = serde_json::from_str(r#"{"fuente":"nueva","estado":"raro"}"#).unwrap();
    assert_eq!(f.fuente, Fuente::Otra);
    assert_eq!(f.estado, EstadoFuente::Error);
}

#[test]
fn sesion_sin_panel_es_none() {
    let s: Sesion = serde_json::from_str(r#"{"session_id":"x"}"#).unwrap();
    assert_eq!(s.panel, None);
}

#[test]
fn linea_ausente_o_con_tipo_futuro_no_rompe() {
    let j = r#"{"session_id":"a","linea":[{"ts_ms":1,"tipo":"inventado"},{"tipo":"subagente","agente_id":"x"}]}"#;
    let s: Sesion = serde_json::from_str(j).unwrap();
    assert_eq!(s.linea[0].tipo, dak_proto::TipoEvento::Otro);
    assert_eq!(s.linea[1].tipo, dak_proto::TipoEvento::Subagente);
    let s: Sesion = serde_json::from_str(r#"{"session_id":"a"}"#).unwrap();
    assert!(s.linea.is_empty());
}

#[test]
fn memoria_ausente_es_none() {
    let s: Sesion = serde_json::from_str("{}").unwrap();
    assert_eq!(s.memoria, None);
}

#[test]
fn espacio_sin_conversaciones_se_lee() {
    let e: Espacio = serde_json::from_str(r#"{"slug":"x"}"#).unwrap();
    assert_eq!(e.conversaciones, None);
}

#[test]
fn estado_sin_equipo_ni_fuente_equipos_se_lee() {
    let s: Sesion = serde_json::from_str("{}").unwrap();
    assert_eq!(s.equipo, None);
    let f: SaludFuente = serde_json::from_str(r#"{"fuente":"equipos","estado":"sin_datos"}"#).unwrap();
    assert_eq!(f.fuente, Fuente::Equipos);
}

#[test]
fn paneles_son_opcionales_y_un_agente_desconocido_es_consola() {
    let v: Estado = serde_json::from_str(r#"{"version":1}"#).unwrap();
    assert!(v.paneles.is_empty(), "un demonio viejo no manda paneles");
    let v: Estado = serde_json::from_str(r#"{"paneles":[{"panel":2,"agente":"aider"},{"panel":3,"agente":"claude"}]}"#).unwrap();
    assert_eq!(v.paneles[0].agente, TipoAgente::Consola);
    assert_eq!(v.paneles[1].agente, TipoAgente::Claude);
}

#[test]
fn la_interfaz_es_opcional_y_un_origen_desconocido_es_ninguno() {
    let v: Estado = serde_json::from_str(r#"{"version":1}"#).unwrap();
    assert_eq!(v.interfaz, Interfaz::default());
    assert_eq!(v.interfaz.origen, OrigenProyectos::Ninguno);
    assert!(!v.interfaz.esperas && !v.interfaz.revision && !v.interfaz.ajustes_instalados);
    let v: Estado = serde_json::from_str(r#"{"interfaz":{"nombre_grupo":"Obras","origen":"config","esperas":true}}"#).unwrap();
    assert_eq!((v.interfaz.nombre_grupo.as_str(), v.interfaz.origen, v.interfaz.esperas), ("Obras", OrigenProyectos::Config, true));
    let v: Estado = serde_json::from_str(r#"{"interfaz":{"origen":"nube"}}"#).unwrap();
    assert_eq!(v.interfaz.origen, OrigenProyectos::Ninguno);
}

#[test]
fn el_campo_antiguo_marca_de_un_panel_se_lee_como_proyecto() {
    let v: Estado = serde_json::from_str(r#"{"paneles":[{"panel":2,"agente":"claude","marca":"granito"}]}"#).unwrap();
    assert_eq!(v.paneles[0].proyecto.as_deref(), Some("granito"));
}

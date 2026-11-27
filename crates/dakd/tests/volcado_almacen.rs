//! El almacén se vuelca (a JSON) y se restaura sin perder nada: lo que ve la ventana es idéntico.

use dak_proto::{Fuente, Limite, MemoriaSesion};
use dakd::almacen::{Almacen, EquipoFuente, EspacioFuente, PedidoFuente, Resultado, SesionViva, Umbrales};
use dakd::fuentes::Cambio;
use std::collections::HashMap;

const T: i64 = 1_700_000_000_000;

fn cargado() -> Almacen {
    let mut a = Almacen::new(Umbrales::default());
    a.fijar_espacios(vec![EspacioFuente {
        slug: "sendero".into(),
        nombre: "Sendero".into(),
        workspace: Some("/home/ana/sendero".into()),
        repos: vec!["/home/ana/sendero-web".into()],
        esperando: 2,
        dias_espera_max: Some(3),
        ultimo_cierre: Some("2026-11-20".into()),
        avisos: vec![],
    }]);
    a.fijar_pedidos(vec![PedidoFuente { id: "T-1".into(), titulo: "Revisar".into(), destino: "sendero".into(), de: "otra".into(), dias: Some(2), estado: "abierto".into() }]);
    a.fijar_equipos(vec![EquipoFuente { nombre: "session-aaaaaaaa".into(), miembros: vec!["a".into()], abiertas: 1, hechas: 2, parcial: false, sesion_lider: Some("aaaaaaaa-1".into()), cwd: None }]);
    a.fijar_vivas(vec![SesionViva { session_id: "aaaaaaaa-1".into(), cwd: "/home/ana/sendero".into(), nombre: Some("principal".into()), ocupada: true, pid: Some(4242) }], T);
    a.aplicar(
        Cambio::Uso {
            session_id: "aaaaaaaa-1".into(),
            cwd: Some("/home/ana/sendero".into()),
            modelo: Some("opus".into()),
            contexto_pct: Some(71.5),
            contexto_tokens: Some(180_000),
            costo_usd: Some(3.25),
            limite_5h: Some(Limite { usado_pct: 40.0, reinicia: T / 1000 + 3600 }),
            limite_7d: None,
            panel: Some(3),
        },
        T,
    );
    a.aplicar(Cambio::Pedido { session_id: "aaaaaaaa-1".into(), ts_ms: T + 10, texto: Some("TEXTO-DE-PEDIDO inventado".into()) }, T + 10);
    a.aplicar(Cambio::Herramienta { session_id: "aaaaaaaa-1".into(), agente_id: None, nombre: "Bash".into(), resumen: Some("cargo test".into()) }, T + 20);
    a.aplicar(Cambio::Skill { session_id: "aaaaaaaa-1".into(), nombre: "brainstorming".into() }, T + 30);
    a.aplicar(Cambio::LlamadaAgente { session_id: "aaaaaaaa-1".into(), tipo: Some("ayudante".into()), descripcion: Some("Revisa el diff".into()), modelo: Some("sonnet".into()), segundo_plano: true, tool_use_id: Some("tu1".into()) }, T + 40);
    // Una llamada que sigue esperando a su subagente: tiene que sobrevivir al relevo.
    a.aplicar(Cambio::LlamadaAgente { session_id: "aaaaaaaa-1".into(), tipo: Some("pendiente".into()), descripcion: Some("Aun no arranca".into()), modelo: None, segundo_plano: false, tool_use_id: Some("tu2".into()) }, T + 41);
    a.aplicar(Cambio::Subagente { session_id: "aaaaaaaa-1".into(), inicio: true, agente_id: Some("ag1".into()), tipo: Some("ayudante".into()), ts_ms: T + 50, resultado: None }, T + 50);
    a.aplicar(Cambio::Herramienta { session_id: "aaaaaaaa-1".into(), agente_id: Some("ag1".into()), nombre: "Read".into(), resumen: Some("lib.rs".into()) }, T + 60);
    a.aplicar(Cambio::Tokens { session_id: "aaaaaaaa-1".into(), agente: Some("ayudante".into()), costo_usd: 0.5, delta: false }, T + 70);
    a.aplicar(Cambio::Uso { session_id: "solo-hooks".into(), cwd: Some("/tmp/x".into()), modelo: None, contexto_pct: None, contexto_tokens: None, costo_usd: Some(0.1), limite_5h: None, limite_7d: None, panel: None }, T + 80);
    let mut m = HashMap::new();
    m.insert("aaaaaaaa-1".to_string(), Some(MemoriaSesion { total_mb: 123.0, procesos: vec![] }));
    a.fijar_memoria(m, T + 90);
    a.registrar_fuente(Fuente::Pedidos, Resultado::FalloFormato("columna nueva".into()));
    a.registrar_fuente(Fuente::Espacios, Resultado::FalloComando("no existe".into()));
    a
}

#[test]
fn relevo_conserva_almacen() {
    let original = cargado();
    let json = serde_json::to_vec(&original.volcar()).unwrap();
    let mut nuevo = Almacen::new(Umbrales::default());
    nuevo.restaurar(serde_json::from_slice(&json).expect("el volcado se lee"));
    for t in [T + 100, T + 5_000] {
        assert_eq!(serde_json::to_value(original.estado(t)).unwrap(), serde_json::to_value(nuevo.estado(t)).unwrap(), "Estado distinto en t={t}");
    }
    for id in ["aaaaaaaa-1", "solo-hooks"] {
        assert_eq!(serde_json::to_value(original.flujo(id, T + 100)).unwrap(), serde_json::to_value(nuevo.flujo(id, T + 100)).unwrap(), "flujo de {id}");
    }
    assert_eq!(original.bytes_detalle(), nuevo.bytes_detalle());
    // Se conservan los textos (que nunca tocan disco) y el estado interno que no sale en el Estado.
    let f = serde_json::to_string(&nuevo.flujo("aaaaaaaa-1", T + 100)).unwrap();
    assert!(f.contains("TEXTO-DE-PEDIDO") && f.contains("Revisa el diff") && f.contains("lib.rs"), "{f}");
    // La llamada pendiente se emparejó con el subagente que arranca después del relevo, igual que antes.
    let mut a = nuevo;
    a.aplicar(Cambio::Subagente { session_id: "aaaaaaaa-1".into(), inicio: true, agente_id: Some("ag2".into()), tipo: Some("pendiente".into()), ts_ms: T + 120, resultado: None }, T + 120);
    let f = serde_json::to_string(&a.flujo("aaaaaaaa-1", T + 130)).unwrap();
    assert!(f.contains("Aun no arranca"), "la llamada pendiente se perdió: {f}");
}

#[test]
fn volcado_de_almacen_vacio_y_json_ajeno() {
    let vacio = Almacen::new(Umbrales::default());
    let mut otro = Almacen::new(Umbrales::default());
    otro.restaurar(serde_json::from_slice(&serde_json::to_vec(&vacio.volcar()).unwrap()).unwrap());
    assert!(otro.estado(T).sin_espacio.is_empty());
    // Campos de más (de una versión futura) no rompen la lectura; los que faltan toman su valor por omisión.
    let v: Result<dakd::almacen::AlmacenVolcado, _> = serde_json::from_str(r#"{"campo_futuro": 1}"#);
    assert!(v.is_ok());
}

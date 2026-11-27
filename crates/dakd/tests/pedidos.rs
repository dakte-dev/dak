use dak_proto::{Estado, EstadoFuente, Fuente};
use dakd::almacen::{Almacen, EspacioFuente, Resultado, Umbrales};
use dakd::fuentes::pedidos;

const LS: &[u8] = include_bytes!("fixtures/pedidos.json");

fn esp(slug: &str, nombre: &str) -> EspacioFuente {
    EspacioFuente {
        slug: slug.into(),
        nombre: nombre.into(),
        workspace: None,
        repos: vec![],
        esperando: 0,
        dias_espera_max: None,
        ultimo_cierre: None,
        avisos: vec![],
    }
}

fn almacen(pedidos_json: &[u8], slugs: &[(&str, &str)]) -> Estado {
    let mut a = Almacen::new(Umbrales::default());
    a.fijar_espacios(slugs.iter().map(|(s, n)| esp(s, n)).collect());
    a.fijar_pedidos(pedidos::interpretar(pedidos_json).unwrap());
    a.estado(0)
}

fn de<'a>(e: &'a Estado, slug: &str) -> &'a dak_proto::Espacio {
    e.espacios.iter().find(|x| x.slug == slug).unwrap()
}

const PROYECTOS: [(&str, &str); 4] = [("esp-0", "Proyecto Cero"), ("esp-1", "Proyecto Uno"), ("esp-2", "Proyecto Dos"), ("esp-3", "Proyecto Tres")];

#[test]
fn pedidos_por_destino() {
    let e = almacen(LS, &PROYECTOS);
    let p0 = &de(&e, "esp-0").pedidos;
    // Más reciente primero: T-2 (1 día) antes que T-1 (3 días).
    assert_eq!(p0.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["T-2", "T-1"]);
    assert_eq!(p0[0].de, "esp-2");
    assert_eq!(p0[0].de_nombre.as_deref(), Some("Proyecto Dos"));
    assert_eq!(p0[0].dias, Some(1));
    assert_eq!(p0[0].estado, "esperando");
    assert_eq!(p0[1].titulo, "Preparar el contrato");
    let p3 = &de(&e, "esp-3").pedidos;
    assert_eq!(p3.len(), 1);
    assert_eq!((p3[0].id.as_str(), p3[0].de.as_str(), p3[0].dias), ("T-6", "esp-0", None));
    assert!(de(&e, "esp-1").pedidos.is_empty());
}

#[test]
fn pedido_sin_destino() {
    // `de == proyecto` (T-7) no es un pedido; un destino que no es proyecto conocido tampoco rompe nada.
    let lista = pedidos::interpretar(LS).unwrap();
    assert!(lista.iter().all(|p| p.id != "T-7"));
    let e = almacen(LS, &[("esp-0", "Proyecto Cero")]);
    assert_eq!(e.espacios.len(), 1);
    assert_eq!(de(&e, "esp-0").pedidos.len(), 2);
    let desconocido = br#"{"version":1,"tarjetas":[{"id":"T-9","proyecto":"nadie","titulo":"x","estado":"pendiente","pedido_por":"esp-0"}]}"#;
    let e = almacen(desconocido, &PROYECTOS);
    assert!(e.espacios.iter().all(|x| x.pedidos.is_empty()));
}

#[test]
fn cerradas_no_cuentan() {
    let lista = pedidos::interpretar(LS).unwrap();
    assert!(lista.iter().all(|p| p.id != "T-3" && p.id != "T-4"), "hecho/descartada contaron");
    assert!(lista.iter().all(|p| p.id != "T-5"), "sin pedido_por contó");
}

#[test]
fn titulo_saneado_y_acotado() {
    let largo = format!("a\u{1b}[31m{}\n\u{7}z", "b".repeat(500));
    let json = serde_json::json!({"version":1,"tarjetas":[{"id": largo, "proyecto":"esp-0","titulo": largo, "estado":"pendiente","pedido_por": largo}]});
    let lista = pedidos::interpretar(json.to_string().as_bytes()).unwrap();
    let p = &lista[0];
    for t in [&p.titulo, &p.id, &p.destino, &p.de] {
        assert!(!t.chars().any(|c| c.is_control()), "{t:?}");
    }
    assert_eq!(p.titulo.chars().count(), 96);
    assert!(p.id.chars().count() <= 128 && p.de.chars().count() <= 96);
}

#[test]
fn formato_ilegible_es_error_de_formato() {
    assert!(pedidos::interpretar(b"no es json").is_err());
    assert!(pedidos::interpretar(br#"{"version":2,"tarjetas":[]}"#).is_err());
}

#[test]
fn pedidos_acotados_en_total() {
    let tarjetas: Vec<_> = (0..500)
        .map(|i| serde_json::json!({"id": format!("TK-{i}"), "proyecto":"esp-0","titulo":"x","estado":"pendiente","pedido_por":"esp-1","dias_sin_cambio": i}))
        .collect();
    let json = serde_json::json!({"version":1,"tarjetas":tarjetas});
    let e = almacen(json.to_string().as_bytes(), &PROYECTOS);
    let esp = de(&e, "esp-0");
    assert_eq!(esp.pedidos.len(), 20, "el tope por proyecto destino es 20");
    assert_eq!(esp.pedidos[0].id, "TK-0");
    // El total se cuenta antes de recortar.
    assert_eq!(esp.pedidos_total, 500);
}

#[test]
fn una_proyecto_que_pide_mucho_no_deja_fuera_a_otras() {
    // 500 pedidos recientes a esp-0 y 3 viejos a esp-1: los de esp-1 no se pierden ni se descuentan.
    let mut tarjetas: Vec<_> = (0..500)
        .map(|i| serde_json::json!({"id": format!("TK-{i}"), "proyecto":"esp-0","titulo":"x","estado":"pendiente","pedido_por":"esp-2","dias_sin_cambio": 1}))
        .collect();
    for i in 0..3 {
        tarjetas.push(serde_json::json!({"id": format!("U-{i}"), "proyecto":"esp-1","titulo":"y","estado":"pendiente","pedido_por":"esp-2","dias_sin_cambio": 90}));
    }
    let json = serde_json::json!({"version":1,"tarjetas":tarjetas});
    let e = almacen(json.to_string().as_bytes(), &PROYECTOS);
    assert_eq!((de(&e, "esp-1").pedidos.len(), de(&e, "esp-1").pedidos_total), (3, 3));
    let suma: u32 = e.espacios.iter().map(|x| x.pedidos_total).sum();
    assert_eq!(suma, 503);
}

#[test]
fn salud_de_pedidos() {
    let mut a = Almacen::new(Umbrales::default());
    let estado = |a: &Almacen| a.estado(0).fuentes.iter().find(|f| f.fuente == Fuente::Pedidos).unwrap().estado;
    assert_eq!(estado(&a), EstadoFuente::SinDatos);
    a.registrar_fuente(Fuente::Pedidos, Resultado::Ok);
    assert_eq!(estado(&a), EstadoFuente::Ok);
    for _ in 0..3 {
        a.registrar_fuente(Fuente::Pedidos, Resultado::FalloFormato("x".into()));
    }
    assert_eq!(estado(&a), EstadoFuente::FormatoCambio);
}

#[test]
fn tarjeta_rara_se_salta() {
    let json = serde_json::json!({"version":1,"tarjetas":[
        {"id":"T-1","proyecto":"esp-0","titulo":null,"estado":"pendiente","pedido_por":"esp-1"},
        {"id":"T-2","proyecto":"esp-0","titulo":"x","estado":"pendiente","pedido_por":"esp-1","dias_sin_cambio":-3},
        {"id":"T-3","proyecto":"esp-0","titulo":"bien","estado":"pendiente","pedido_por":"esp-1","dias_sin_cambio":2},
        "basura", 7
    ]});
    let lista = pedidos::interpretar(json.to_string().as_bytes()).unwrap();
    assert_eq!(lista.len(), 1);
    assert_eq!(lista[0].id, "T-3");
    // Sin `tarjetas` o con versión desconocida: sí es fallo de formato.
    assert!(pedidos::interpretar(br#"{"version":1}"#).is_err());
    assert!(pedidos::interpretar(br#"{"version":9,"tarjetas":[]}"#).is_err());
}

#[test]
fn tope_de_cordura_tras_ordenar_por_recencia() {
    // Las más recientes (pocos días) vienen al final de la lista de la orden externa. El tope de cordura
    // (5000) deja fuera a las más viejas, no a las nuevas.
    let tarjetas: Vec<_> = (0..5300)
        .map(|i| serde_json::json!({"id": format!("TK-{i}"), "proyecto":"esp-0","titulo":"x","estado":"pendiente","pedido_por":"esp-1","dias_sin_cambio": 5300 - i}))
        .collect();
    let json = serde_json::json!({"version":1,"tarjetas":tarjetas});
    let lista = pedidos::interpretar(json.to_string().as_bytes()).unwrap();
    assert_eq!(lista.len(), 5000);
    assert!(lista.iter().any(|p| p.id == "TK-5299"), "la más reciente se perdió por el tope");
}

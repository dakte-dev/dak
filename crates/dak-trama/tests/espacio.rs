use dak_trama::*;
use std::io::Cursor;

fn ida_vuelta(t: &Trama) -> Trama {
    let mut b = Vec::new();
    escribir(&mut b, t).unwrap();
    leer(&mut Cursor::new(b)).unwrap().unwrap()
}

#[test]
fn los_tipos_de_espacio_tienen_numeros_120_a_128() {
    assert_eq!(Tipo::PedirEspacio as u8, 120);
    assert_eq!(Tipo::Espacio as u8, 121);
    assert_eq!(Tipo::MedirEspacio as u8, 122);
    assert_eq!(Tipo::PedirPesos as u8, 123);
    assert_eq!(Tipo::Pesos as u8, 124);
    assert_eq!(Tipo::Limpiar as u8, 125);
    assert_eq!(Tipo::Limpieza as u8, 126);
    assert_eq!(Tipo::PedirRevision as u8, 127);
    assert_eq!(Tipo::Revision as u8, 128);
    for n in 120..=128u8 {
        let t = Tipo::de_u8(n).expect("tipo conocido");
        assert_eq!(t as u8, n);
        let enviada = Trama { tipo: t, panel: 0, carga: b"{}".to_vec() };
        assert_eq!(ida_vuelta(&enviada), enviada);
    }
    assert_eq!(Tipo::de_u8(119), None);
    assert_eq!(Tipo::de_u8(129), None, "el 129 queda reservado");
}

#[test]
fn espacio_json_tolerante_y_ida_y_vuelta() {
    let p: PedidoEspacio = serde_json::from_str(r#"{"solicitud":4,"extra":true}"#).unwrap();
    assert_eq!((p.solicitud, p.solo_disco), (4, false));
    let r = RespuestaEspacio {
        solicitud: 4,
        disco: Some(Disco { wsl_usado: 119 << 30, wsl_total: 1007 << 30, c_libre: Some(32 << 30), c_total: Some(465 << 30) }),
        medido_ts: Some(1_700_000_000),
        midiendo: false,
        parcial: true,
        grupos: vec![GrupoEspacio {
            id: "limpiable".into(),
            nombre: "Se puede limpiar".into(),
            bytes: 10,
            nota: None,
            items: vec![ItemEspacio { id: "npm".into(), nombre: "npm".into(), bytes: 10, slug: None, comando: Some("npm cache clean --force".into()), nota: None }],
        }],
        error: None,
    };
    let v: RespuestaEspacio = serde_json::from_slice(&serde_json::to_vec(&r).unwrap()).unwrap();
    assert_eq!(v, r);
    let vacia: RespuestaEspacio = serde_json::from_str(r#"{"solicitud":1}"#).unwrap();
    assert!(vacia.disco.is_none() && vacia.grupos.is_empty() && !vacia.midiendo);
}

#[test]
fn pesos_limpieza_y_revision_json_tolerantes() {
    let p: PedidoPesos = serde_json::from_str(r#"{"solicitud":2,"slug":"aurora","x":1}"#).unwrap();
    assert_eq!((p.solicitud, p.slug.as_str()), (2, "aurora"));
    let r = RespuestaPesos { solicitud: 2, slug: "aurora".into(), total: 9, parcial: false, items: vec![PesoItem { ruta: "target".into(), bytes: 9, carpeta: true }], error: None };
    assert_eq!(serde_json::from_slice::<RespuestaPesos>(&serde_json::to_vec(&r).unwrap()).unwrap(), r);

    let p: PedidoLimpiar = serde_json::from_str(r#"{"solicitud":3,"ids":["npm","cargo:/x"]}"#).unwrap();
    assert_eq!(p.ids, ["npm", "cargo:/x"]);
    let a = AvanceLimpieza { solicitud: 3, id: "npm".into(), nombre: "npm".into(), estado: EstadoLimpieza::Hecho, liberado: 5, detalle: None };
    let json = serde_json::to_string(&a).unwrap();
    assert!(json.contains("\"hecho\""), "{json}");
    assert_eq!(serde_json::from_str::<AvanceLimpieza>(&json).unwrap(), a);
    for (e, t) in [(EstadoLimpieza::Limpiando, "limpiando"), (EstadoLimpieza::Fallo, "fallo"), (EstadoLimpieza::Omitido, "omitido"), (EstadoLimpieza::Fin, "fin")] {
        assert_eq!(serde_json::to_string(&e).unwrap(), format!("\"{t}\""));
    }

    let p: PedidoRevision = serde_json::from_str(r#"{"solicitud":4,"slug":"aurora"}"#).unwrap();
    assert_eq!(p.slug, "aurora");
    let r = RespuestaRevision { solicitud: 4, slug: "aurora".into(), tarjeta: Some("TK-0042".into()), aviso: None, error: None };
    assert_eq!(serde_json::from_slice::<RespuestaRevision>(&serde_json::to_vec(&r).unwrap()).unwrap(), r);
}

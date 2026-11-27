use dak_trama::*;
use std::io::Cursor;

fn ida_vuelta(t: &Trama) -> Trama {
    let mut b = Vec::new();
    escribir(&mut b, t).unwrap();
    leer(&mut Cursor::new(b)).unwrap().unwrap()
}

#[test]
fn ida_y_vuelta_cada_tipo() {
    use Tipo::*;
    for (i, tipo) in [Datos, Tamano, Abrir, Salida, Estado, Cerrar, Lista, Credito, Control, Leer, Editor, Conversaciones].into_iter().enumerate() {
        assert_eq!(tipo as u8, i as u8);
        let t = Trama { tipo, panel: 1000 + i as u32, carga: vec![i as u8, 0, 255] };
        assert_eq!(ida_vuelta(&t), t);
    }
}

#[test]
fn los_tipos_visuales_tienen_numeros_altos_y_fijos() {
    // Van al final del enum con numeros altos para no chocar con los de otras ramas.
    assert_eq!(Tipo::PedirEsperas as u8, 100);
    assert_eq!(Tipo::Esperas as u8, 101);
    assert_eq!(Tipo::PedirRutaWin as u8, 102);
    assert_eq!(Tipo::RutaWin as u8, 103);
    for n in 100..=103u8 {
        let t = Tipo::de_u8(n).expect("tipo conocido");
        assert_eq!(t as u8, n);
        let enviada = Trama { tipo: t, panel: 0, carga: b"{}".to_vec() };
        assert_eq!(ida_vuelta(&enviada), enviada);
    }
    assert_eq!(Tipo::de_u8(104), None);
    assert_eq!(Tipo::de_u8(14), None, "no se ocupan los numeros intermedios");
}

#[test]
fn esperas_y_ruta_windows_json_tolerantes() {
    let p: PedidoEsperas = serde_json::from_str(r#"{"solicitud":5,"slug":"aurora","extra":1}"#).unwrap();
    assert_eq!((p.solicitud, p.slug.as_str()), (5, "aurora"));
    let r = RespuestaEsperas { solicitud: 5, slug: "aurora".into(), error: None, total: 2, items: vec![EsperaItem { id: "T-1".into(), titulo: "Algo".into(), dias: Some(6) }] };
    let v: RespuestaEsperas = serde_json::from_slice(&serde_json::to_vec(&r).unwrap()).unwrap();
    assert_eq!(v, r);
    let vacia: RespuestaEsperas = serde_json::from_str(r#"{"solicitud":1}"#).unwrap();
    assert!(vacia.items.is_empty() && vacia.error.is_none());

    // La ruta se pide por proyecto o por panel (nunca por texto).
    let p: PedidoRutaWin = serde_json::from_str(r#"{"solicitud":2,"slug":"aurora"}"#).unwrap();
    assert_eq!((p.slug.as_deref(), p.panel), (Some("aurora"), None));
    let p: PedidoRutaWin = serde_json::from_str(r#"{"solicitud":3,"panel":4}"#).unwrap();
    assert_eq!((p.slug, p.panel), (None, Some(4)));
    let r = RespuestaRutaWin { solicitud: 3, ruta: Some("C:\\x".into()), error: None };
    let v: RespuestaRutaWin = serde_json::from_slice(&serde_json::to_vec(&r).unwrap()).unwrap();
    assert_eq!(v, r);
}

#[test]
fn formato_en_el_cable() {
    let mut b = Vec::new();
    escribir(&mut b, &Trama { tipo: Tipo::Abrir, panel: 7, carga: vec![9, 8] }).unwrap();
    assert_eq!(b, vec![2, 7, 0, 0, 0, 2, 0, 0, 0, 9, 8]);
}

#[test]
fn eof_limpio_es_none() {
    assert!(leer(&mut Cursor::new(Vec::new())).unwrap().is_none());
}

#[test]
fn eof_a_mitad_es_error() {
    let e = leer(&mut Cursor::new(vec![0u8, 1, 2])).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::UnexpectedEof);
}

#[test]
fn carga_mayor_al_tope_es_error() {
    let mut cab = vec![0u8, 0, 0, 0, 0];
    cab.extend_from_slice(&((MAX_CARGA + 1) as u32).to_le_bytes());
    let e = leer(&mut Cursor::new(cab)).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::InvalidData);
    let t = Trama { tipo: Tipo::Datos, panel: 0, carga: vec![1; MAX_CARGA + 1] };
    assert_eq!(escribir(&mut Vec::new(), &t).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
    let ok = Trama { tipo: Tipo::Datos, panel: 0, carga: vec![1; MAX_CARGA] };
    assert_eq!(ida_vuelta(&ok).carga.len(), MAX_CARGA);
}

#[test]
fn tipo_desconocido_es_error() {
    let mut b = vec![200u8];
    b.extend_from_slice(&[0; 8]);
    let e = leer(&mut Cursor::new(b)).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::InvalidData);
}

#[test]
fn tamano_4_bytes_le() {
    let t = Tamano { cols: 0x0102, filas: 0x0304 };
    assert_eq!(t.a_bytes(), [2, 1, 4, 3]);
    assert_eq!(Tamano::de_bytes(&[2, 1, 4, 3]), Some(t));
    assert_eq!(Tamano::de_bytes(&[1, 2, 3]), None);
    assert_eq!(Tamano::de_bytes(&[1, 2, 3, 4, 5]), None);
}

#[test]
fn pedido_abrir_json_tolerante() {
    let p: PedidoAbrir = serde_json::from_str(r#"{"tam":{"cols":80,"filas":24},"futuro":true}"#).unwrap();
    assert_eq!(p, PedidoAbrir { tam: Tamano { cols: 80, filas: 24 }, cwd: None, argv: None, titulo: None, proyecto: None, solicitud: None, retomar: None });
    let p: PedidoAbrir = serde_json::from_str(
        r#"{"tam":{"cols":1,"filas":2},"cwd":"/x","argv":["a","b"],"titulo":"t","otro":[1]}"#,
    )
    .unwrap();
    assert_eq!(p.cwd.as_deref(), Some("/x"));
    assert_eq!(p.argv, Some(vec!["a".into(), "b".into()]));
    assert_eq!(p.proyecto, None);
}

#[test]
fn pedido_abrir_con_proyecto() {
    let p: PedidoAbrir = serde_json::from_str(r#"{"tam":{"cols":80,"filas":24},"proyecto":"granito","titulo":"Granito"}"#).unwrap();
    assert_eq!(p.proyecto.as_deref(), Some("granito"));
    let b = serde_json::to_vec(&p).unwrap();
    assert_eq!(serde_json::from_slice::<PedidoAbrir>(&b).unwrap(), p);
}

#[test]
fn cargas_json_ida_y_vuelta() {
    let l = vec![PanelVivo { panel: 3, titulo: None, cwd: "/a".into(), vivo: true }];
    let b = serde_json::to_vec(&l).unwrap();
    assert_eq!(serde_json::from_slice::<Vec<PanelVivo>>(&b).unwrap(), l);
    for c in [Control::Enfocar { slug: "dak".into() }, Control::Traer, Control::Reenganchar] {
        let b = serde_json::to_vec(&c).unwrap();
        assert_eq!(serde_json::from_slice::<Control>(&b).unwrap(), c);
    }
}

#[test]
fn panel_vivo_incompleto() {
    let l: Vec<PanelVivo> = serde_json::from_str(r#"[{"panel":5},{"panel":6,"cwd":"/x","vivo":false}]"#).unwrap();
    assert_eq!(l[0], PanelVivo { panel: 5, titulo: None, cwd: String::new(), vivo: true });
    assert_eq!(l[1].cwd, "/x");
    assert!(!l[1].vivo);
}

#[test]
fn pedido_sin_tam() {
    let p: PedidoAbrir = serde_json::from_str("{}").unwrap();
    assert_eq!(p.tam, Tamano { cols: 80, filas: 24 });
}

#[test]
fn codigo_salida_i32_le() {
    assert_eq!(codigo_salida(&codigo_a_bytes(-2)), Some(-2));
    assert_eq!(codigo_a_bytes(1), [1, 0, 0, 0]);
    assert_eq!(codigo_salida(&[1, 2]), None);
}

#[test]
fn leer_admite_cargas_de_imagen_y_el_resto_sigue_con_el_tope_de_1_mib() {
    // Una imagen de 8 MB cabe en una sola trama `Leer`.
    let grande = Trama { tipo: Tipo::Leer, panel: 0, carga: vec![7u8; 8 * 1024 * 1024 + 100] };
    assert_eq!(ida_vuelta(&grande).carga.len(), grande.carga.len());
    // Pero tiene su propio tope.
    let demasiado = Trama { tipo: Tipo::Leer, panel: 0, carga: vec![0u8; MAX_CARGA_LEER + 1] };
    assert!(escribir(&mut Vec::new(), &demasiado).is_err());
    let mut cab = vec![Tipo::Leer as u8, 0, 0, 0, 0];
    cab.extend_from_slice(&((MAX_CARGA_LEER + 1) as u32).to_le_bytes());
    assert_eq!(leer(&mut Cursor::new(cab)).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
    // Los demás tipos no suben el tope.
    let datos = Trama { tipo: Tipo::Datos, panel: 1, carga: vec![0u8; MAX_CARGA + 1] };
    assert!(escribir(&mut Vec::new(), &datos).is_err());
}

#[test]
fn leer_cabecera_json_mas_bytes() {
    let r = RespuestaLeer { solicitud: 5, ok: true, error: None, tipo: Some("imagen".into()), texto: None, total_lineas: None };
    let carga = empaquetar_leer(&r, &[1, 2, 3, 4]);
    let (json, bytes) = desempaquetar_leer(&carga).expect("carga bien formada");
    assert_eq!(serde_json::from_slice::<RespuestaLeer>(json).unwrap(), r);
    assert_eq!(bytes, &[1, 2, 3, 4]);
    // Carga truncada o con un largo de cabecera imposible: None, nunca pánico.
    assert!(desempaquetar_leer(&[1, 2]).is_none());
    assert!(desempaquetar_leer(&[255, 255, 0, 0, 1]).is_none());
}

#[test]
fn pedido_leer_json_tolerante() {
    let p: PedidoLeer = serde_json::from_str(r#"{"solicitud":3,"ruta":"a.png","futuro":1}"#).unwrap();
    assert_eq!(p, PedidoLeer { solicitud: 3, ruta: "a.png".into(), cwd: None, desde: None, lineas: None });
    let e = RespuestaLeer::error(9, "no permitido");
    assert!(!e.ok);
    assert_eq!(e.solicitud, 9);
    assert_eq!(e.error.as_deref(), Some("no permitido"));
}

#[test]
fn pedido_editor_json_tolerante() {
    let p: PedidoEditor = serde_json::from_str(r#"{"ruta":"src/a.rs","linea":40,"futuro":1}"#).unwrap();
    assert_eq!(p, PedidoEditor { ruta: "src/a.rs".into(), cwd: None, linea: Some(40) });
    let p: PedidoEditor = serde_json::from_str(r#"{"ruta":"/tmp/a.rs"}"#).unwrap();
    assert_eq!(p.linea, None);
}

#[test]
fn conversaciones_pedido_y_respuesta_tolerantes() {
    let p: PedidoConversaciones = serde_json::from_str(r#"{"solicitud":3,"slug":"granito","extra":1}"#).unwrap();
    assert_eq!((p.solicitud, p.slug.as_str()), (3, "granito"));
    let r = RespuestaConversaciones {
        solicitud: 3,
        slug: "granito".into(),
        retomar: true,
        error: None,
        conversaciones: vec![ConversacionResumen { id: "x".into(), fecha_mod: 1_795_000_000, kb: 12, titulo: "hola".into() }],
    };
    let v: RespuestaConversaciones = serde_json::from_slice(&serde_json::to_vec(&r).unwrap()).unwrap();
    assert_eq!(v, r);
    let vacia: RespuestaConversaciones = serde_json::from_str(r#"{"solicitud":1}"#).unwrap();
    assert!(!vacia.retomar && vacia.conversaciones.is_empty(), "sin datos, Retomar queda desactivado");
    let ab: PedidoAbrir = serde_json::from_str(r#"{"proyecto":"granito","retomar":"0b9f3c0e-1111-4222-8333-444455556666"}"#).unwrap();
    assert_eq!(ab.retomar.as_deref(), Some("0b9f3c0e-1111-4222-8333-444455556666"));
}

#[test]
fn relevo_tiene_su_numero_alto_y_viaja() {
    // Número propio (210), lejos de los consecutivos (0..13) y de la banda 100+ de otra rama.
    assert_eq!(Tipo::Relevo as u8, 210);
    assert_eq!(Tipo::de_u8(210), Some(Tipo::Relevo));
    assert_eq!(Tipo::Relevo.tope(), MAX_CARGA);
    let t = Trama { tipo: Tipo::Relevo, panel: 0, carga: Vec::new() };
    assert_eq!(ida_vuelta(&t), t);
    let cancelado = Trama { tipo: Tipo::Relevo, panel: 0, carga: RELEVO_CANCELADO.to_vec() };
    assert_eq!(ida_vuelta(&cancelado), cancelado);
    // Un número sin asignar sigue siendo error.
    let mut b = vec![214u8];
    b.extend_from_slice(&[0; 8]);
    assert!(leer(&mut Cursor::new(b)).is_err());
}

#[test]
fn relevo_listo_es_el_acuse_de_la_ventana() {
    // ventana -> dakd: «dejé de enviar; todo lo anterior ya va por el socket». Número propio, junto a `Relevo`.
    assert_eq!(Tipo::RelevoListo as u8, 211);
    assert_eq!(Tipo::de_u8(211), Some(Tipo::RelevoListo));
    assert_eq!(Tipo::RelevoListo.tope(), MAX_CARGA);
    let t = Trama { tipo: Tipo::RelevoListo, panel: 0, carga: Vec::new() };
    assert_eq!(ida_vuelta(&t), t);
}

#[test]
fn entrada_y_datos_sec_tienen_su_numero_y_viajan() {
    assert_eq!((Tipo::Entrada as u8, Tipo::DatosSec as u8), (212, 213));
    assert_eq!(Tipo::de_u8(212), Some(Tipo::Entrada));
    assert_eq!(Tipo::de_u8(213), Some(Tipo::DatosSec));
    let t = Trama { tipo: Tipo::Entrada, panel: 0, carga: br#"{"epoca":1,"paneles":[[1,5]]}"#.to_vec() };
    assert_eq!(ida_vuelta(&t), t);
    let i: dak_trama::InfoEntrada = serde_json::from_slice(&t.carga).unwrap();
    assert_eq!((i.epoca, i.paneles), (1, vec![(1, 5)]));
}

/// Un dakd o una ventana ya instalados escriben ese campo con su nombre anterior: se sigue leyendo.
#[test]
fn el_campo_antiguo_marca_se_lee_como_proyecto() {
    let p: PedidoAbrir = serde_json::from_str(r#"{"tam":{"cols":80,"filas":24},"marca":"granito"}"#).unwrap();
    assert_eq!(p.proyecto.as_deref(), Some("granito"));
    let nuevo = serde_json::to_string(&p).unwrap();
    assert!(nuevo.contains("\"proyecto\":\"granito\"") && !nuevo.contains("\"marca\""), "se escribe con el nombre nuevo: {nuevo}");
}

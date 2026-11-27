//! Formato del volcado del relevo: una parte mínima congelada (descriptores y pids, que nunca cambia de
//! forma) y un resto versionado. Lo que el resto no entienda nunca impide conservar los paneles.

use dakd::volcado::{codificar, decodificar, Blob, Escucha, Minimo, PanelMinimo, PanelResto, Resto, MAGIA, VERSION_FORMATO};

fn ejemplo() -> (Minimo, Resto, Vec<u8>) {
    let minimo = Minimo {
        version: VERSION_FORMATO,
        relevos: 2,
        siguiente_panel: 7,
        escucha: vec![Escucha { tipo: 1, fd: 5 }, Escucha { tipo: 2, fd: 6 }],
        paneles: vec![PanelMinimo { id: 3, pid: 4321, fd: 9 }, PanelMinimo { id: 5, pid: 4400, fd: 11 }],
    };
    let blobs = b"anillo-de-3entrada-de-3anillo-de-5".to_vec();
    let panel = |id: u32, pid: i32, off: u64, largo: u64| PanelResto {
        id,
        vivo: true,
        pid,
        cwd: "/home/ana/proyecto".into(),
        titulo: Some("Sendero".into()),
        proyecto: Some("sendero".into()),
        total: 1_000_000,
        anillo: Blob { off, len: largo },
        entrada: Blob { off: 0, len: 0 },
        codigo: None,
        muerte: 0,
        entrada_consumida: 1234,
        modos: dakd::modos::Modos { activos: [2004u16].into_iter().collect(), teclado_aplicacion: true },
    };
    let mut p3 = panel(3, 4321, 0, 10);
    p3.entrada = Blob { off: 10, len: 10 };
    let resto = Resto { epoca: 99, paneles: vec![p3, panel(5, 4400, 20, 14)], sondeos: vec![dakd::volcado::Sondeo { pid: 77, plazo_ms: Some(1500) }, dakd::volcado::Sondeo { pid: 78, plazo_ms: None }], almacen: Default::default() };
    (minimo, resto, blobs)
}

#[test]
fn ida_y_vuelta() {
    let (minimo, resto, blobs) = ejemplo();
    let bytes = codificar(&minimo, &resto, &blobs);
    let v = decodificar(&bytes).expect("se decodifica");
    assert_eq!(v.minimo, minimo);
    assert!(v.rescate.is_none(), "{:?}", v.rescate);
    let r = v.resto.as_ref().expect("el resto se entiende");
    assert_eq!(r.paneles.len(), 2);
    assert_eq!(r.paneles[0].cwd, "/home/ana/proyecto");
    assert_eq!(v.blobs, blobs);
    assert_eq!(v.blob(&r.paneles[0].anillo), Some(&blobs[0..10]));
    assert_eq!(v.blob(&r.paneles[0].entrada), Some(&blobs[10..20]));
    assert_eq!(v.blob(&r.paneles[1].anillo), Some(&blobs[20..34]));
}

#[test]
fn la_parte_minima_esta_congelada() {
    // Estos bytes no pueden cambiar nunca: es lo que un binario nuevo lee de uno viejo (y al revés) para
    // no soltar los paneles. Si esta prueba se rompe, el formato mínimo cambió: no lo hagas.
    let minimo = Minimo {
        version: 1,
        relevos: 0x0A,
        siguiente_panel: 0x0B,
        escucha: vec![Escucha { tipo: 2, fd: 6 }],
        paneles: vec![PanelMinimo { id: 3, pid: 4321, fd: 9 }],
    };
    let bytes = codificar(&minimo, &Resto { epoca: 0, paneles: vec![], sondeos: vec![], almacen: Default::default() }, b"");
    let esperado_inicio: Vec<u8> = [
        &MAGIA[..],
        &[1, 0, 0, 0],   // version
        &[10, 0, 0, 0],  // relevos
        &[11, 0, 0, 0],  // siguiente panel
        &[1, 0, 0, 0],   // n escucha
        &[2, 0, 0, 0],   // tipo
        &[6, 0, 0, 0],   // fd
        &[1, 0, 0, 0],   // n paneles
        &[3, 0, 0, 0],   // id
        &[0xE1, 0x10, 0, 0], // pid 4321
        &[9, 0, 0, 0],   // fd
    ]
    .concat();
    assert_eq!(&bytes[..esperado_inicio.len()], &esperado_inicio[..]);
    assert_eq!(MAGIA, b"DAKRELVO");
}

#[test]
fn version_desconocida_cae_en_rescate_con_el_minimo() {
    let (minimo, resto, blobs) = ejemplo();
    let mut bytes = codificar(&minimo, &resto, &blobs);
    bytes[8..12].copy_from_slice(&99u32.to_le_bytes()); // un formato del futuro
    let v = decodificar(&bytes).expect("el mínimo se entiende siempre");
    assert_eq!(v.minimo.paneles, minimo.paneles);
    assert_eq!(v.minimo.escucha, minimo.escucha);
    assert_eq!(v.minimo.siguiente_panel, 7);
    assert!(v.resto.is_none());
    assert!(v.rescate.as_deref().is_some_and(|m| m.contains("99")), "{:?}", v.rescate);
}

#[test]
fn resto_ilegible_cae_en_rescate() {
    let (minimo, resto, blobs) = ejemplo();
    let mut bytes = codificar(&minimo, &resto, &blobs);
    // Se estropea el primer byte del JSON del resto: tras la parte mínima (80 bytes con dos escuchas y dos paneles)
    // y los 4 bytes de su largo.
    bytes[80] = b'#';
    let v = decodificar(&bytes).expect("el mínimo se entiende");
    assert_eq!(v.minimo.paneles.len(), 2);
    assert!(v.resto.is_none() && v.rescate.is_some());
}

#[test]
fn blobs_fuera_de_rango_caen_en_rescate() {
    let (minimo, mut resto, blobs) = ejemplo();
    resto.paneles[1].anillo = Blob { off: 30, len: 1_000_000 };
    let v = decodificar(&codificar(&minimo, &resto, &blobs)).unwrap();
    assert!(v.resto.is_none() && v.rescate.is_some());
}

#[test]
fn formato_raro_se_rechaza() {
    let (minimo, resto, blobs) = ejemplo();
    let bueno = codificar(&minimo, &resto, &blobs);
    assert!(decodificar(&[]).is_err());
    assert!(decodificar(b"hola").is_err());
    assert!(decodificar(&[0u8; 200]).is_err());
    // Magia distinta.
    let mut mal = bueno.clone();
    mal[0] = b'X';
    assert!(decodificar(&mal).is_err());
    // Truncado en la parte mínima.
    assert!(decodificar(&bueno[..30]).is_err());
    // Cuentas absurdas (para no reservar memoria sin fin).
    let mut mal = bueno.clone();
    mal[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(decodificar(&mal).is_err());
    // Un descriptor o pid negativo en un panel vivo no es un volcado válido.
    let mut m2 = minimo.clone();
    m2.paneles[0].fd = -3;
    assert!(decodificar(&codificar(&m2, &resto, &blobs)).is_err());
    // Un resto cuyo largo declarado excede lo que hay.
    let mut mal = bueno.clone();
    mal.truncate(mal.len() - blobs.len() - 20);
    assert!(decodificar(&mal).is_err());
}

#[test]
fn un_volcado_de_un_demonio_anterior_con_el_campo_marca_se_lee() {
    let j = r#"{"id":3,"vivo":true,"pid":1,"cwd":"/x","titulo":null,"marca":"granito","total":0,"anillo":{"off":0,"len":0},"entrada":{"off":0,"len":0},"codigo":null,"muerte":0}"#;
    let p: Result<dakd::volcado::PanelResto, _> = serde_json::from_str(j);
    assert_eq!(p.map(|p| p.proyecto).ok(), Some(Some("granito".to_string())));
}

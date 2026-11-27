use dak_trama::*;
use std::io::Cursor;

#[test]
fn los_tipos_de_proyecto_tienen_los_numeros_130_y_131() {
    assert_eq!(Tipo::PedirProyecto as u8, 130);
    assert_eq!(Tipo::Proyecto as u8, 131);
    for n in [130u8, 131] {
        let t = Tipo::de_u8(n).expect("tipo conocido");
        let enviada = Trama { tipo: t, panel: 0, carga: b"{}".to_vec() };
        let mut b = Vec::new();
        escribir(&mut b, &enviada).unwrap();
        assert_eq!(leer(&mut Cursor::new(b)).unwrap().unwrap(), enviada);
    }
    assert_eq!(Tipo::de_u8(132), None);
}

#[test]
fn el_pedido_y_la_respuesta_viajan_en_json_tolerante() {
    let p: PedidoProyecto = serde_json::from_str(r#"{"solicitud":3,"accion":"guardar","session_id":"abc"}"#).unwrap();
    assert_eq!((p.solicitud, p.accion, p.session_id.as_deref()), (3, AccionProyecto::Guardar, Some("abc")));
    let p: PedidoProyecto = serde_json::from_str(r#"{"solicitud":4,"accion":"abrir_configuracion","futuro":1}"#).unwrap();
    assert_eq!(p.accion, AccionProyecto::AbrirConfiguracion);
    let r = RespuestaProyecto { solicitud: 3, accion: AccionProyecto::Guardar, mensaje: Some("hecho".into()), error: None };
    assert_eq!(serde_json::from_slice::<RespuestaProyecto>(&serde_json::to_vec(&r).unwrap()).unwrap(), r);
}

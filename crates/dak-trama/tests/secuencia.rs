//! Entrega de lo tecleado por secuencia con reenvío (como una retransmisión): el emisor de la ventana numera lo que
//! envía a cada panel y guarda lo último; al reconectar, el saludo del demonio dice hasta dónde llegó.

use dak_trama::secuencia::{datos_sec, leer_datos_sec, leer_datos_sec_ex, Emisor, TOPE_BUFER_PANEL, TOPE_BUFER_TOTAL};
use dak_trama::{Control, InfoEntrada, Tipo, Trama};
use std::time::{Duration, Instant};

fn info(epoca: u64, paneles: &[(u32, u64)]) -> InfoEntrada {
    InfoEntrada { epoca, paneles: paneles.to_vec(), reenviar: vec![] }
}

/// (panel, desplazamiento, bytes) de las tramas `DatosSec`.
fn secs(v: &[Trama]) -> Vec<(u32, u64, Vec<u8>)> {
    v.iter().filter(|t| t.tipo == Tipo::DatosSec).map(|t| { let (o, b) = leer_datos_sec(&t.carga).unwrap(); (t.panel, o, b.to_vec()) }).collect()
}

fn conectado(t0: Instant) -> Emisor {
    let mut e = Emisor::default();
    let hola = e.conectar(t0);
    assert_eq!(hola.len(), 1);
    assert_eq!(hola[0].tipo, Tipo::Control);
    assert_eq!(serde_json::from_slice::<Control>(&hola[0].carga).unwrap(), Control::Secuencia);
    e.saludo(&info(7, &[(1, 0), (2, 0)]), t0);
    e
}

#[test]
fn la_carga_de_datos_sec_viaja_con_su_desplazamiento() {
    let t = datos_sec(3, 1 << 40, b"ls\n");
    assert_eq!((t.tipo, t.panel), (Tipo::DatosSec, 3));
    assert_eq!(leer_datos_sec(&t.carga), Some((1u64 << 40, &b"ls\n"[..])));
    assert_eq!(leer_datos_sec(&[1, 2, 3]), None);
}

#[test]
fn lo_tecleado_se_numera_por_panel() {
    let t0 = Instant::now();
    let mut e = conectado(t0);
    assert_eq!(secs(&e.teclear(1, b"abc", t0)), vec![(1, 0, b"abc".to_vec())]);
    assert_eq!(secs(&e.teclear(2, b"x", t0)), vec![(2, 0, b"x".to_vec())]);
    assert_eq!(secs(&e.teclear(1, b"de", t0)), vec![(1, 3, b"de".to_vec())]);
}

#[test]
fn al_reconectar_se_reenvia_exactamente_lo_posterior_a_lo_consumido() {
    let t0 = Instant::now();
    let mut e = conectado(t0);
    e.teclear(1, b"abcdef", t0);
    e.desconectar();
    // Lo tecleado durante el corte se guarda.
    assert!(e.teclear(1, b"ghi", t0).is_empty());
    e.conectar(t0);
    // El demonio aceptó 4 bytes del panel 1 (abcd): se reenvía «efghi» desde el desplazamiento 4.
    let r = e.saludo(&info(7, &[(1, 4), (2, 0)]), t0);
    assert_eq!(secs(&r), vec![(1, 4, b"efghi".to_vec())]);
    // Si lo aceptó todo, no se reenvía nada.
    e.desconectar();
    e.conectar(t0);
    assert!(secs(&e.saludo(&info(7, &[(1, 9), (2, 0)]), t0)).is_empty());
}

#[test]
fn una_confirmacion_recorta_el_bufer_y_no_reenvia() {
    let t0 = Instant::now();
    let mut e = conectado(t0);
    e.teclear(1, &vec![b'a'; 1000], t0);
    assert_eq!(e.bytes_guardados(), 1000);
    assert!(e.saludo(&info(7, &[(1, 600), (2, 0)]), t0).is_empty());
    assert_eq!(e.bytes_guardados(), 400);
}

#[test]
fn una_epoca_distinta_no_reenvia_nada_y_vacia_las_colas() {
    let t0 = Instant::now();
    let mut e = conectado(t0);
    e.teclear(1, b"secreto", t0);
    e.desconectar();
    e.teclear(1, b"mas", t0);
    e.conectar(t0);
    // Demonio recién arrancado (otra época): los ids de panel pueden ser otros; no se reenvía nada.
    let r = e.saludo(&info(99, &[(1, 0)]), t0);
    assert!(secs(&r).is_empty(), "{r:?}");
    assert_eq!(e.bytes_guardados(), 0);
    assert!(e.epoca_cambio_y_descarto());
    // Y lo que se teclee ahora cuenta desde cero en la época nueva.
    assert_eq!(secs(&e.teclear(1, b"nuevo", t0)), vec![(1, 0, b"nuevo".to_vec())]);
}

#[test]
fn si_el_bufer_se_desborda_se_avisa_de_lo_perdido() {
    let t0 = Instant::now();
    let mut e = conectado(t0);
    e.desconectar();
    let pegado = vec![b'p'; TOPE_BUFER_PANEL + 5000];
    e.teclear(1, &pegado, t0);
    assert!(e.perdida_tomar(), "lo tecleado sin enviar que no cabe se pierde y debe avisarse");
    assert!(!e.perdida_tomar(), "se avisa una vez");
    assert_eq!(e.bytes_guardados(), TOPE_BUFER_PANEL);
    // Lo enviado y no confirmado que ya no está en el búfer también se avisa al reconectar.
    let mut e = conectado(t0);
    e.teclear(1, &vec![b'a'; TOPE_BUFER_PANEL], t0);
    e.teclear(1, &vec![b'b'; 100], t0); // empuja fuera los primeros 100 (ya enviados, sin confirmar)
    assert!(!e.perdida_tomar());
    e.desconectar();
    e.conectar(t0);
    let r = e.saludo(&info(7, &[(1, 0)]), t0);
    assert!(e.perdida_tomar());
    assert_eq!(secs(&r)[0].1, 100, "se reenvía desde lo más antiguo que se conserva");
}

#[test]
fn el_tope_global_se_respeta() {
    let t0 = Instant::now();
    let mut e = conectado(t0);
    let ids: Vec<u32> = (1..=40).collect();
    e.desconectar();
    for id in &ids {
        e.teclear(*id, &vec![b'z'; TOPE_BUFER_PANEL], t0);
    }
    assert!(e.bytes_guardados() <= TOPE_BUFER_TOTAL, "{}", e.bytes_guardados());
}

#[test]
fn pausar_acusa_guarda_y_reanudar_entrega() {
    let t0 = Instant::now();
    let mut e = conectado(t0);
    e.teclear(1, b"antes", t0);
    let acuse = e.pausar(t0);
    assert_eq!(acuse.len(), 1);
    assert_eq!(acuse[0].tipo, Tipo::RelevoListo);
    assert!(e.teclear(1, b"durante", t0).is_empty());
    let r = e.reanudar(t0);
    assert_eq!(secs(&r), vec![(1, 5, b"durante".to_vec())]);
}

#[test]
fn una_pausa_sin_cancelacion_se_levanta_sola_a_los_3_segundos() {
    let t0 = Instant::now();
    let mut e = conectado(t0);
    e.pausar(t0);
    e.teclear(1, b"a", t0);
    assert!(e.tick(t0 + Duration::from_millis(2900)).is_empty());
    let r = e.tick(t0 + Duration::from_millis(3100));
    assert_eq!(secs(&r), vec![(1, 0, b"a".to_vec())]);
    assert!(!e.pausado());
}


#[test]
fn la_primera_trama_sin_saludo_es_un_demonio_antiguo_durante_toda_la_conexion() {
    let t0 = Instant::now();
    let mut e = Emisor::default();
    e.conectar(t0);
    // Hasta la primera trama del demonio no se escribe NADA de entrada (se guarda).
    assert!(e.teclear(1, b"hola", t0).is_empty());
    assert!(e.tick(t0 + Duration::from_secs(30)).is_empty(), "no hay temporizador que decida nada");
    // La primera trama no es un saludo (una `Lista` de un demonio antiguo): `Datos` sin secuencia, lo guardado el primero.
    let r = e.primera_trama(None);
    assert_eq!(r.iter().map(|t| (t.tipo, t.panel, t.carga.clone())).collect::<Vec<_>>(), vec![(Tipo::Datos, 1, b"hola".to_vec())]);
    let r = e.teclear(1, b"x", t0);
    assert_eq!((r[0].tipo, r[0].carga.clone()), (Tipo::Datos, b"x".to_vec()));
    // Un saludo que llegara después NO cambia el modo a mitad de conexión.
    assert!(e.saludo(&info(5, &[(1, 99)]), t0).is_empty());
    let r = e.teclear(1, b"y", t0);
    assert_eq!((r[0].tipo, r[0].carga.clone()), (Tipo::Datos, b"y".to_vec()));
}

#[test]
fn la_negociacion_se_hace_en_cada_conexion_y_nunca_por_tiempo() {
    // Con el saludo retrasado mucho (ventana lenta, arranque en frío de WSL) no se cae a «demonio antiguo» ni se manda nada.
    let t0 = Instant::now();
    let mut e = conectado(t0);
    e.teclear(1, b"abc", t0);
    e.desconectar();
    e.conectar(t0);
    assert!(e.tick(t0 + Duration::from_secs(600)).is_empty());
    assert!(e.teclear(1, b"d", t0 + Duration::from_secs(600)).is_empty(), "sin saludo no se envía entrada");
    // El saludo llega tarde con una foto: el demonio aceptó «ab»: se reenvía «cd» y nada más.
    let r = e.primera_trama(Some(&info(7, &[(1, 2), (2, 0)])));
    assert_eq!(secs(&r), vec![(1, 2, b"cd".to_vec())]);
    // Y la entrada que llegó antes de saludar (el ataque directo: la foto es anterior) no se numera desde la foto vieja.
    assert!(secs(&e.teclear(1, b"e", t0)).iter().all(|(_, o, _)| *o == 4));
}

#[test]
fn un_saludo_con_foto_anterior_a_lo_tecleado_no_hace_perder_nada() {
    // Se teclea durante el saludo pendiente; la foto dice 3 aceptados de 3 enviados antes: lo nuevo va desde el 3.
    let t0 = Instant::now();
    let mut e = conectado(t0);
    e.teclear(1, b"abc", t0);
    e.desconectar();
    e.conectar(t0);
    e.teclear(1, b"def", t0);
    let r = e.primera_trama(Some(&info(7, &[(1, 3), (2, 0)])));
    assert_eq!(secs(&r), vec![(1, 3, b"def".to_vec())]);
}

#[test]
fn el_demonio_puede_pedir_reenviar_un_panel_desde_lo_aceptado() {
    let t0 = Instant::now();
    let mut e = conectado(t0);
    e.teclear(1, b"abcdef", t0);
    // Una confirmación normal no reenvía aunque vaya por detrás (lo que falta puede estar en vuelo).
    assert!(e.saludo(&info(7, &[(1, 2), (2, 0)]), t0).is_empty());
    // Con `reenviar` (el demonio descartó lo que no le cupo), sí: desde lo aceptado.
    let mut i = info(7, &[(1, 2), (2, 0)]);
    i.reenviar = vec![1];
    assert_eq!(secs(&e.saludo(&i, t0)), vec![(1, 2, b"cdef".to_vec())]);
}

#[test]
fn tras_una_perdida_el_primer_envio_lleva_la_senal_de_salto() {
    // Lo que ya no está en el búfer no se puede reenviar: el demonio no puede aceptar el hueco sin que se lo digan.
    let t0 = Instant::now();
    let mut e = conectado(t0);
    e.teclear(1, &vec![b'a'; TOPE_BUFER_PANEL], t0);
    e.teclear(1, &vec![b'b'; 100], t0); // empuja fuera 100 bytes ya enviados y sin confirmar
    e.desconectar();
    e.conectar(t0);
    let r = e.primera_trama(Some(&info(7, &[(1, 0)])));
    let (off, salto, _) = leer_datos_sec_ex(&r[0].carga).unwrap();
    assert_eq!((off, salto), (100, true), "se reenvía desde lo más antiguo que queda, con la señal de salto");
    // Sin pérdida, ninguna señal.
    let mut e = conectado(t0);
    e.teclear(1, b"abc", t0);
    e.desconectar();
    e.conectar(t0);
    let r = e.primera_trama(Some(&info(7, &[(1, 0)])));
    assert_eq!(leer_datos_sec_ex(&r[0].carga).map(|(o, s, _)| (o, s)), Some((0, false)));
}

#[test]
fn la_senal_de_salto_no_cambia_el_desplazamiento_que_lee_leer_datos_sec() {
    let t = dak_trama::secuencia::datos_sec_con_salto(2, 40, b"x");
    assert_eq!(leer_datos_sec(&t.carga), Some((40, &b"x"[..])));
    assert_eq!(leer_datos_sec_ex(&t.carga), Some((40, true, &b"x"[..])));
    assert_eq!(leer_datos_sec_ex(&datos_sec(2, 40, b"x").carga), Some((40, false, &b"x"[..])));
}

#[test]
fn la_entrada_de_una_conexion_antigua_en_pausa_pasa_a_la_secuencia_de_la_siguiente() {
    // Secuencia de la revisión: conexión en modo antiguo (el saludo de la ventana llegó tarde al demonio), aviso de relevo
    // (pausa), teclas durante la pausa, y la conexión siguiente negocia secuencia: no puede quedar nada sin enviar.
    let t0 = Instant::now();
    let mut e = Emisor::default();
    e.conectar(t0);
    assert!(e.primera_trama(Some(&info(7, &[(1, 0)]))).is_empty());
    e.desconectar();
    e.conectar(t0);
    e.primera_trama(None); // antigua
    e.pausar(t0);
    assert!(e.teclear(1, b"durante la pausa", t0).is_empty());
    e.desconectar(); // el relevo corta la conexión: lo guardado en modo antiguo sigue sin enviar
    e.conectar(t0);
    let r = e.primera_trama(Some(&info(7, &[(1, 5)])));
    // Se numera a continuación de lo consumido que anuncia el demonio de esa época.
    assert_eq!(secs(&r), vec![(1, 5, b"durante la pausa".to_vec())]);
    assert!(!e.epoca_cambio_y_descarto());
    assert!(e.teclear(1, b"!", t0).iter().all(|t| leer_datos_sec(&t.carga).map(|(o, _)| o) == Some(21)));
}

#[test]
fn la_entrada_de_una_conexion_antigua_se_descarta_con_aviso_si_la_epoca_cambio() {
    let t0 = Instant::now();
    let mut e = conectado(t0); // época 7
    e.desconectar();
    e.conectar(t0);
    e.primera_trama(None);
    e.pausar(t0);
    e.teclear(1, b"huerfana", t0);
    e.desconectar();
    e.conectar(t0);
    let r = e.primera_trama(Some(&info(8, &[(1, 0)]))); // otro demonio
    assert!(secs(&r).is_empty());
    assert!(e.epoca_cambio_y_descarto(), "debía avisar de lo descartado");
}

#[test]
fn la_entrada_de_una_conexion_antigua_para_un_panel_que_ya_no_existe_se_avisa() {
    let t0 = Instant::now();
    let mut e = conectado(t0);
    e.desconectar();
    e.conectar(t0);
    e.primera_trama(None);
    e.pausar(t0);
    e.teclear(9, b"a un panel cerrado", t0);
    e.desconectar();
    e.conectar(t0);
    assert!(secs(&e.primera_trama(Some(&info(7, &[(1, 0)])))).is_empty());
    assert!(e.perdida_tomar(), "entrada para un panel que ya no existe: se avisa, no se pierde en silencio");
}

#[test]
fn lo_tecleado_tras_una_conexion_antigua_conserva_el_orden_al_pasar_a_secuencia() {
    // A con pausa (teclas «1»), corte, teclas «2» sin conexión, y la conexión siguiente negocia secuencia: llega «12», no «21»,
    // y numerado a partir de lo que el demonio anuncia (el demonio ya contó los `Datos` sueltos de la conexión antigua).
    let t0 = Instant::now();
    let mut e = conectado(t0);
    e.desconectar();
    e.conectar(t0);
    assert!(e.primera_trama(None).is_empty()); // antigua
    assert_eq!(e.teclear(1, b"0", t0)[0].tipo, Tipo::Datos); // suelto, sin numerar
    e.pausar(t0);
    e.teclear(1, b"1", t0);
    e.desconectar();
    e.teclear(1, b"2", t0); // sin conexión: no se numera con la cuenta de antes (ya no cuadra)
    e.conectar(t0);
    e.teclear(1, b"3", t0); // esperando la primera trama
    let r = e.primera_trama(Some(&info(7, &[(1, 40)])));
    assert_eq!(secs(&r), vec![(1, 40, b"123".to_vec())]);
}

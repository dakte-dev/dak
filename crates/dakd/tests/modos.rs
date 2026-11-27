//! Rastreador de modos de terminal: qué modos privados (`CSI ? n h/l`) y teclado numérico (`ESC =`/`ESC >`) tiene
//! activados el programa de un panel, para devolvérselos a una ventana que se reengancha (que antes hace `ESC c`).

use dakd::modos::{Modos, Rastreador};

fn con(entradas: &[&[u8]]) -> Rastreador {
    let mut r = Rastreador::default();
    for e in entradas {
        r.alimentar(e);
    }
    r
}

fn activos(r: &Rastreador) -> Vec<u16> {
    r.modos().activos.iter().copied().collect()
}

#[test]
fn pegado_entre_corchetes_se_activa_y_se_apaga() {
    let mut r = con(&[b"hola \x1b[?2004h mundo"]);
    assert_eq!(activos(&r), vec![2004]);
    r.alimentar(b"\x1b[?2004l");
    assert!(activos(&r).is_empty());
}

#[test]
fn una_secuencia_partida_en_cualquier_punto_entre_lecturas_se_reconoce() {
    let seq = b"\x1b[?1000;1006h";
    for corte in 1..seq.len() {
        let r = con(&[&seq[..corte], &seq[corte..]]);
        assert_eq!(activos(&r), vec![1000, 1006], "partida en {corte}");
    }
    // Byte a byte.
    let trozos: Vec<&[u8]> = seq.chunks(1).collect();
    assert_eq!(activos(&con(&trozos)), vec![1000, 1006]);
}

#[test]
fn varias_secuencias_en_una_lectura_con_texto_alrededor() {
    let r = con(&[b"a\x1b[?1h\x1b=b\x1b[31mrojo\x1b[0m\x1b[?1004h\x1b[?2004hz"]);
    assert_eq!(activos(&r), vec![1, 1004, 2004]);
    assert!(r.modos().teclado_aplicacion);
}

#[test]
fn parametros_multiples_activan_y_apagan_cada_uno() {
    let mut r = con(&[b"\x1b[?1000;1002;1003;1006h"]);
    assert_eq!(activos(&r), vec![1000, 1002, 1003, 1006]);
    r.alimentar(b"\x1b[?1003;1002l");
    assert_eq!(activos(&r), vec![1000, 1006]);
}

#[test]
fn teclado_numerico_de_aplicacion_con_esc_igual_y_esc_mayor() {
    let mut r = con(&[b"\x1b="]);
    assert!(r.modos().teclado_aplicacion);
    r.alimentar(b"\x1b>");
    assert!(!r.modos().teclado_aplicacion);
    // Partida entre lecturas.
    let r = con(&[b"\x1b", b"="]);
    assert!(r.modos().teclado_aplicacion);
}

#[test]
fn ignora_los_modos_ajenos_y_las_secuencias_no_privadas() {
    // 25 (cursor) y 9999 no están en la lista; `CSI 4 h` no es privada; `CSI ? 1 m` no es h/l.
    let r = con(&[b"\x1b[?25l\x1b[?9999h\x1b[4h\x1b[?1m\x1b[?2004;25h"]);
    assert_eq!(activos(&r), vec![2004]);
}

#[test]
fn ris_lo_reinicia_todo() {
    let r = con(&[b"\x1b[?2004h\x1b=\x1b[?1000h", b"\x1bc"]);
    assert!(activos(&r).is_empty());
    assert!(!r.modos().teclado_aplicacion);
}

#[test]
fn basura_y_desbordes_no_rompen_el_rastreo() {
    let mut r = Rastreador::default();
    let mut largo = b"\x1b[?".to_vec();
    largo.extend(std::iter::repeat(b'1').take(10_000));
    largo.push(b'h');
    r.alimentar(&largo);
    assert!(activos(&r).is_empty());
    // Un ESC en mitad de una secuencia la aborta y empieza otra.
    r.alimentar(b"\x1b[?20\x1b[?2004h");
    assert_eq!(activos(&r), vec![2004]);
    // Bytes de control y no UTF-8 no molestan.
    r.alimentar(&[0xff, 0x00, 0x1b, 0x9b, b'?', 1, b'h', 0xc3]);
    assert_eq!(activos(&r), vec![2004]);
}

#[test]
fn las_secuencias_para_restaurar_van_en_orden_fijo_y_solo_lo_activo() {
    let r = con(&[b"\x1b[?2004h\x1b[?1006h\x1b=\x1b[?1h\x1b[?1000h\x1b[?1000l"]);
    assert_eq!(r.secuencias(), b"\x1b[?1h\x1b[?1006h\x1b[?2004h\x1b=".to_vec());
    assert!(Rastreador::default().secuencias().is_empty());
}

#[test]
fn el_estado_viaja_serializado_y_se_repone() {
    let r = con(&[b"\x1b[?2004h\x1b[?1004h\x1b="]);
    let json = serde_json::to_string(r.modos()).unwrap();
    let m: Modos = serde_json::from_str(&json).unwrap();
    let r2 = Rastreador::con(m);
    assert_eq!(r2.secuencias(), r.secuencias());
    // Un volcado sin el campo (versión anterior) se lee como «nada activado».
    let vacio: Modos = serde_json::from_str("{}").unwrap();
    assert!(Rastreador::con(vacio).secuencias().is_empty());
}

#[test]
fn una_secuencia_con_muchos_parametros_se_acepta_hasta_128_caracteres() {
    // Los modos de la lista más otros ajenos (1015): 36 caracteres de parámetros.
    let r = con(&[b"\x1b[?1000;1002;1003;1004;1006;1015;2004h"]);
    assert_eq!(activos(&r), vec![1000, 1002, 1003, 1004, 1006, 2004]);
    // Hasta 128 caracteres sí; más, basura: se descarta entera.
    let mut justo = b"\x1b[?".to_vec();
    justo.extend(std::iter::repeat(b"2004;".iter()).take(24).flatten()); // 120 caracteres
    justo.extend_from_slice(b"2004h");
    assert_eq!(activos(&con(&[&justo])), vec![2004]);
    let mut largo = b"\x1b[?".to_vec();
    largo.extend(std::iter::repeat(b'1').take(129));
    largo.extend_from_slice(b";2004h");
    assert!(activos(&con(&[&largo])).is_empty());
}

#[test]
fn un_byte_de_control_dentro_de_un_csi_se_ejecuta_y_el_csi_continua() {
    // Como `vte`: los C0 dentro de una secuencia no la rompen.
    assert_eq!(activos(&con(&[b"\x1b[?20\r04h"])), vec![2004]);
    assert_eq!(activos(&con(&[b"\x1b[?\n2004\x07h"])), vec![2004]);
    // Partido entre lecturas, con el control en medio.
    assert_eq!(activos(&con(&[b"\x1b[?20", b"\r", b"04h"])), vec![2004]);
    // CAN y SUB sí cancelan la secuencia.
    assert!(activos(&con(&[b"\x1b[?20\x18", b"04h"])).is_empty());
    assert!(activos(&con(&[b"\x1b[?20\x1a04h"])).is_empty());
}

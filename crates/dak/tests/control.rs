use dak::control::enviar;
use dak_trama::Control;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::Duration;

/// Servidor falso: responde `codigo` a una petición y devuelve (cabeceras, cuerpo) recibidos.
fn servidor_falso(codigo: u16) -> (u16, std::thread::JoinHandle<(String, String)>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let puerto = l.local_addr().unwrap().port();
    let h = std::thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut buf = Vec::new();
        let mut tmp = [0u8; 1024];
        let (cab, cuerpo) = loop {
            let n = s.read(&mut tmp).unwrap();
            buf.extend_from_slice(&tmp[..n]);
            let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
            let cab = String::from_utf8_lossy(&buf[..i]).into_owned();
            let largo: usize = cab.lines().find_map(|l| l.strip_prefix("Content-Length: ")).unwrap().trim().parse().unwrap();
            if buf.len() >= i + 4 + largo {
                break (cab, String::from_utf8_lossy(&buf[i + 4..i + 4 + largo]).into_owned());
            }
        };
        s.write_all(format!("HTTP/1.1 {codigo} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
        (cab, cuerpo)
    });
    (puerto, h)
}

#[test]
fn dak_proyecto_envia_control() {
    let (puerto, h) = servidor_falso(200);
    enviar(puerto, &Control::Enfocar { slug: "granito".into() }).unwrap();
    let (cab, cuerpo) = h.join().unwrap();
    assert!(cab.starts_with("POST /control HTTP/"), "{cab}");
    assert!(cab.contains(&format!("Host: 127.0.0.1:{puerto}")), "{cab}");
    assert!(!cab.to_ascii_lowercase().contains("origin"), "{cab}");
    assert_eq!(serde_json::from_str::<Control>(&cuerpo).unwrap(), Control::Enfocar { slug: "granito".into() });
}

#[test]
fn sin_ventana_el_envio_falla_con_409() {
    let (puerto, h) = servidor_falso(409);
    let e = enviar(puerto, &Control::Traer).unwrap_err();
    h.join().unwrap();
    assert!(e.contains("409"), "{e}");
}

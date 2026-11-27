//! Visor de imágenes: decodificación y reescalado (parte pura, sin GPUI) y las vistas de la ventana.
//!
//! La imagen llega de `dakd` (como mucho 8 MB), se decodifica en un hilo aparte, se reescala al
//! tamaño con el que se va a ver y se entrega en BGRA (el orden que espera GPUI). Al cerrar la vista
//! se suelta todo, incluida la textura.

use image::{DynamicImage, ImageDecoder, ImageReader, Limits};
use std::io::Cursor;

/// Tope de píxeles de la imagen original: por encima no se decodifica.
pub const MAX_PIXELES: u64 = 16_000_000;
/// Memoria máxima que el decodificador puede pedir para una imagen (16 MP en 8 bits con alfa son 64 MB).
const MAX_MEMORIA: u64 = 96 * 1024 * 1024;
pub const MSG_GRANDE: &str = "imagen demasiado grande";
pub const MSG_NO_SE_PUEDE: &str = "no se puede mostrar";

/// Ejecuta `f` y convierte un pánico en «no se puede mostrar»: un archivo hostil que haga
/// reventar al decodificador no tumba la ventana.
pub fn proteger<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| Err(MSG_NO_SE_PUEDE.to_string()))
}

/// Una sola decodificación a la vez en toda la ventana: una pedida mientras otra corre espera su
/// turno (y su resultado, si ya no hace falta, se descarta al llegar).
pub fn en_serie<T>(f: impl FnOnce() -> T) -> T {
    static TURNO: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turno = TURNO.lock().unwrap_or_else(|e| e.into_inner());
    f()
}

/// Imagen lista para pintar: BGRA de `ancho` x `alto`, ya reescalada.
#[derive(Debug)]
pub struct Decodificada {
    pub ancho: u32,
    pub alto: u32,
    pub bgra: Vec<u8>,
    /// Tamaño de la imagen original, para el pie de la vista.
    pub original: (u32, u32),
}

/// Tamaño que ocupa una imagen de `ancho` x `alto` al encajarla en `max_ancho` x `max_alto`
/// sin deformarla ni ampliarla.
pub fn ajustar(ancho: u32, alto: u32, max_ancho: u32, max_alto: u32) -> (u32, u32) {
    if ancho == 0 || alto == 0 || (ancho <= max_ancho && alto <= max_alto) {
        return (ancho, alto);
    }
    let factor = (max_ancho as f64 / ancho as f64).min(max_alto as f64 / alto as f64);
    (((ancho as f64 * factor).round() as u32).max(1), ((alto as f64 * factor).round() as u32).max(1))
}

/// Decodifica (png, jpeg, gif, webp; la primera imagen si es animada) y reescala a caber en
/// `max_ancho` x `max_alto`. El error es el texto para el usuario: nunca entra en pánico con
/// datos corruptos ni con una imagen enorme (se rechaza por sus dimensiones antes de decodificar).
pub fn decodificar(bytes: &[u8], max_ancho: u32, max_alto: u32) -> Result<Decodificada, String> {
    let no_se_puede = |_: &dyn std::fmt::Debug| MSG_NO_SE_PUEDE.to_string();
    let mut lector = ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| no_se_puede(&e))?;
    let mut limites = Limits::default();
    limites.max_alloc = Some(MAX_MEMORIA);
    lector.limits(limites);
    let mut decoder = lector.into_decoder().map_err(|e| no_se_puede(&e))?;
    // Las dimensiones están en la cabecera: se miran antes de pedir memoria para los píxeles.
    let (ancho, alto) = decoder.dimensions();
    if u64::from(ancho) * u64::from(alto) > MAX_PIXELES {
        return Err(MSG_GRANDE.to_string());
    }
    let orientacion = decoder.orientation().map_err(|e| no_se_puede(&e))?;
    let img = DynamicImage::from_decoder(decoder).map_err(|e| no_se_puede(&e))?;
    // Se reescala primero (la imagen entera solo existe una vez, y la reducida es pequeña) y la
    // orientación EXIF se aplica después, sobre la reducida. Las que giran 90 grados intercambian
    // ancho y alto.
    use image::metadata::Orientation as O;
    let gira = matches!(orientacion, O::Rotate90 | O::Rotate270 | O::Rotate90FlipH | O::Rotate270FlipH);
    let (vista_ancho, vista_alto) = if gira { (img.height(), img.width()) } else { (img.width(), img.height()) };
    let (nuevo_ancho, nuevo_alto) = ajustar(vista_ancho, vista_alto, max_ancho, max_alto);
    let (fuente_ancho, fuente_alto) = if gira { (nuevo_alto, nuevo_ancho) } else { (nuevo_ancho, nuevo_alto) };
    let mut img = if (fuente_ancho, fuente_alto) != (img.width(), img.height()) {
        img.thumbnail_exact(fuente_ancho, fuente_alto)
    } else {
        img
    };
    img.apply_orientation(orientacion);
    let mut bgra = img.into_rgba8().into_raw();
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    Ok(Decodificada { ancho: nuevo_ancho, alto: nuevo_alto, bgra, original: (vista_ancho, vista_alto) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, ImageEncoder, Rgb, Rgba};

    fn png(ancho: u32, alto: u32, pixel: [u8; 4]) -> Vec<u8> {
        let img = ImageBuffer::from_pixel(ancho, alto, Rgba(pixel));
        let mut v = Vec::new();
        image::codecs::png::PngEncoder::new(&mut v).write_image(img.as_raw(), ancho, alto, image::ExtendedColorType::Rgba8).unwrap();
        v
    }

    /// PNG que solo declara sus dimensiones (IHDR, un IDAT vacío e IEND): basta para leer el tamaño.
    fn png_que_declara(ancho: u32, alto: u32) -> Vec<u8> {
        fn crc(datos: &[u8]) -> u32 {
            let mut c = 0xffff_ffffu32;
            for &b in datos {
                c ^= b as u32;
                for _ in 0..8 {
                    c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
                }
            }
            !c
        }
        fn trozo(v: &mut Vec<u8>, tipo: &[u8; 4], datos: &[u8]) {
            v.extend_from_slice(&(datos.len() as u32).to_be_bytes());
            let mut t = tipo.to_vec();
            t.extend_from_slice(datos);
            v.extend_from_slice(&t);
            v.extend_from_slice(&crc(&t).to_be_bytes());
        }
        let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&ancho.to_be_bytes());
        ihdr.extend_from_slice(&alto.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        trozo(&mut v, b"IHDR", &ihdr);
        trozo(&mut v, b"IDAT", &[]);
        trozo(&mut v, b"IEND", &[]);
        v
    }

    #[test]
    fn imagen_corrupta_no_rompe() {
        let buena = png(8, 8, [1, 2, 3, 255]);
        let casos: Vec<(&str, Vec<u8>)> = vec![
            ("vacía", Vec::new()),
            ("basura", b"esto no es una imagen, ni de lejos".to_vec()),
            ("PNG truncado", buena[..buena.len() / 2].to_vec()),
            ("solo la firma", buena[..8].to_vec()),
            ("PNG con el cuerpo roto", {
                let mut v = buena.clone();
                let n = v.len();
                for b in &mut v[n - 20..n - 12] {
                    *b ^= 0xff;
                }
                v
            }),
            ("JPEG falso", b"\xff\xd8\xff\xe0\x00\x10JFIF\x00garbage".to_vec()),
            ("GIF falso", b"GIF89a\x01\x00\x01\x00".to_vec()),
        ];
        for (nombre, datos) in casos {
            let e = decodificar(&datos, 480, 360).expect_err(nombre);
            assert_eq!(e, MSG_NO_SE_PUEDE, "{nombre}");
        }
    }

    #[test]
    fn imagen_demasiado_grande_se_rechaza_sin_decodificar() {
        // 10 000 x 10 000 = 100 MP, por encima de 16 MP; el archivo solo trae la cabecera.
        assert_eq!(decodificar(&png_que_declara(10_000, 10_000), 480, 360).unwrap_err(), MSG_GRANDE);
        // Justo en el tope no se rechaza por tamaño (esa imagen concreta está truncada: no se puede mostrar).
        assert_eq!(decodificar(&png_que_declara(4_000, 4_000), 480, 360).unwrap_err(), MSG_NO_SE_PUEDE);
        assert_eq!(decodificar(&png_que_declara(4_001, 4_000), 480, 360).unwrap_err(), MSG_GRANDE);
        assert_eq!(MAX_PIXELES, 16_000_000);
    }

    #[test]
    fn un_panico_del_decodificador_es_no_se_puede_mostrar() {
        let r: Result<u8, String> = proteger(|| panic!("el decodificador revienta"));
        assert_eq!(r.unwrap_err(), MSG_NO_SE_PUEDE);
        assert_eq!(proteger(|| Ok::<_, String>(5)).unwrap(), 5);
    }

    #[test]
    fn decodifica_de_una_en_una() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (dentro, maximo) = (std::sync::Arc::new(AtomicUsize::new(0)), std::sync::Arc::new(AtomicUsize::new(0)));
        let hilos: Vec<_> = (0..4)
            .map(|_| {
                let (d, m) = (dentro.clone(), maximo.clone());
                std::thread::spawn(move || {
                    en_serie(|| {
                        let n = d.fetch_add(1, Ordering::SeqCst) + 1;
                        m.fetch_max(n, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(30));
                        d.fetch_sub(1, Ordering::SeqCst);
                    })
                })
            })
            .collect();
        for h in hilos {
            h.join().unwrap();
        }
        assert_eq!(maximo.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn reescala_para_caber_sin_deformar() {
        let d = decodificar(&png(1200, 800, [10, 20, 30, 255]), 480, 360).unwrap();
        assert_eq!((d.ancho, d.alto), (480, 320));
        assert_eq!(d.original, (1200, 800));
        assert_eq!(d.bgra.len(), 480 * 320 * 4);
        // Alta y estrecha: manda el alto.
        let d = decodificar(&png(300, 900, [10, 20, 30, 255]), 480, 360).unwrap();
        assert_eq!((d.ancho, d.alto), (120, 360));
        assert_eq!(ajustar(1200, 800, 480, 360), (480, 320));
    }

    #[test]
    fn no_amplia_las_pequenas() {
        let d = decodificar(&png(100, 50, [0, 0, 0, 255]), 480, 360).unwrap();
        assert_eq!((d.ancho, d.alto), (100, 50));
        assert_eq!(ajustar(100, 50, 480, 360), (100, 50));
        assert_eq!(ajustar(0, 0, 480, 360), (0, 0));
    }

    #[test]
    fn entrega_bgra() {
        // Rojo opaco (R=255, G=0, B=0) sale como B=0, G=0, R=255, A=255.
        let d = decodificar(&png(2, 2, [255, 0, 0, 255]), 480, 360).unwrap();
        assert_eq!(&d.bgra[..4], &[0, 0, 255, 255]);
        let d = decodificar(&png(2, 2, [10, 20, 30, 255]), 480, 360).unwrap();
        assert_eq!(&d.bgra[..4], &[30, 20, 10, 255]);
    }

    #[test]
    fn abre_los_cuatro_formatos() {
        let img = ImageBuffer::from_pixel(64, 48, Rgb([200u8, 100, 50]));
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode_image(&img).unwrap();
        let mut gif = Vec::new();
        {
            let mut e = image::codecs::gif::GifEncoder::new(&mut gif);
            e.encode_frame(image::Frame::new(ImageBuffer::from_pixel(64, 48, Rgba([200u8, 100, 50, 255])))).unwrap();
        }
        let mut webp = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut webp).write_image(img.as_raw(), 64, 48, image::ExtendedColorType::Rgb8).unwrap();
        for (nombre, datos) in [("png", png(64, 48, [200, 100, 50, 255])), ("jpeg", jpeg), ("gif", gif), ("webp", webp)] {
            let d = decodificar(&datos, 480, 360).unwrap_or_else(|e| panic!("{nombre}: {e}"));
            assert_eq!((d.ancho, d.alto), (64, 48), "{nombre}");
        }
    }
}

/// Vistas de la ventana (solo Windows, donde está GPUI): la emergente junto a la ruta y la grande
/// sobre el panel.
#[cfg(windows)]
pub mod vista {
    use crate::codigo::Codigo;
    use crate::enlaces::{self, Evaluada};
    use crate::markdown::{Linea, Tipo as TipoLinea};
    use crate::previa::peso_texto;
    use crate::tema;
    use gpui::{div, img, prelude::*, px, rgb, rgba, AnyElement, HighlightStyle, ImageSource, MouseDownEvent, ObjectFit, RenderImage, SharedString, StyledImage, StyledText, Window};
    use std::sync::Arc;

    /// Tamaño máximo de la vista emergente, en píxeles lógicos.
    pub const EMERGENTE_ANCHO: f32 = 480.0;
    pub const EMERGENTE_ALTO: f32 = 360.0;
    /// Alto del pie con el nombre y el tamaño, y relleno de la vista emergente.
    const PIE: f32 = 18.0;
    const RELLENO: f32 = 6.0;

    /// Dónde se ancla la vista emergente: columna del ratón y filas (en píxeles del panel) de la ruta.
    #[derive(Debug, Clone, Copy)]
    pub struct Ancla {
        pub x: f32,
        pub arriba: f32,
        pub abajo: f32,
    }

    #[derive(Debug, Clone, Copy)]
    pub enum Modo {
        Emergente(Ancla),
        Grande,
    }

    pub enum Contenido {
        Cargando,
        /// Imagen ya decodificada: `ancho` x `alto` en píxeles lógicos; `peso`: bytes del archivo.
        Imagen { img: Arc<RenderImage>, ancho: f32, alto: f32, original: (u32, u32), peso: u64 },
        /// Las primeras líneas de un `.md` con su formato mínimo.
        Markdown(Vec<Linea>),
        /// Vista previa de un enlace: dominio y dirección (nada se descarga).
        Enlace(Evaluada),
        /// Fragmento de código ya coloreado.
        Codigo(Codigo),
        /// «no se puede mostrar», «imagen demasiado grande», «archivo binario»...
        Aviso(String),
    }

    /// Lo que el panel muestra del visor. Al soltarlo se libera la imagen (la textura aparte, con
    /// `Panel::cerrar_visor`).
    pub struct Visor {
        pub ruta: String,
        pub solicitud: u32,
        pub modo: Modo,
        pub contenido: Contenido,
        /// Factor de escala de la ventana al pedirla: se decodifica a píxeles físicos.
        pub escala: f32,
        /// Tamaño máximo lógico al que se decodifica.
        pub max: (f32, f32),
        /// Vista de código (no de imagen): línea señalada y primera línea pedida.
        pub codigo: Option<Pedido>,
        /// Vista de un `.md` (se pide como texto y se enseña con formato).
        pub md: bool,
    }

    /// Lo que se pidió para una vista de código.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Pedido {
        pub linea: Option<u32>,
        pub desde: u32,
        /// Líneas que se piden.
        pub lineas: u32,
    }

    fn nombre(ruta: &str) -> String {
        ruta.rsplit('/').next().unwrap_or(ruta).to_string()
    }

    /// Tamaño de la letra del código y alto de cada línea, en píxeles lógicos; ancho aproximado de
    /// un carácter de JetBrains Mono (0,6 em).
    const CODIGO_TAM: f32 = 12.0;
    const CODIGO_LINEA: f32 = 18.0;
    const CODIGO_CARACTER: f32 = 7.3;
    const CODIGO_ANCHO_MIN: f32 = 260.0;
    pub const CODIGO_ANCHO_MAX: f32 = 720.0;

    /// Vista de código: números de línea, texto coloreado y la línea señalada con el acento suave.
    /// Devuelve el cuerpo, su ancho y su alto.
    fn cuerpo_codigo(c: &Codigo) -> (AnyElement, f32, f32) {
        let digitos = (c.desde + c.lineas.len() as u32).to_string().len().max(2);
        let gutter = digitos as f32 * CODIGO_CARACTER + 12.0;
        let ancho = (gutter + c.columnas as f32 * CODIGO_CARACTER + 12.0).clamp(CODIGO_ANCHO_MIN, CODIGO_ANCHO_MAX);
        let alto = c.lineas.len() as f32 * CODIGO_LINEA;
        let filas = c.lineas.iter().enumerate().map(|(i, trozos)| {
            let marcada = c.resaltada == Some(i);
            let mut texto = String::new();
            let mut estilos = Vec::new();
            for t in trozos {
                let ini = texto.len();
                texto.push_str(&t.texto);
                estilos.push((ini..texto.len(), HighlightStyle { color: Some(rgb(t.color).into()), ..Default::default() }));
            }
            div()
                .flex()
                .flex_none()
                .h(px(CODIGO_LINEA))
                .items_center()
                .border_l_2()
                .border_color(if marcada { rgb(tema::p().acento) } else { rgba(0) })
                .when(marcada, |d| d.bg(rgba(tema::p().acento_suave())))
                .child(div().w(px(gutter)).flex_none().pr(px(8.)).text_right().text_color(if marcada { rgb(tema::p().acento) } else { rgb(tema::p().texto_3) }).child(SharedString::from((c.desde + i as u32).to_string())))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(StyledText::new(SharedString::from(texto)).with_highlights(estilos)))
        });
        let cuerpo = div()
            .w(px(ancho))
            .h(px(alto))
            .overflow_hidden()
            .flex()
            .flex_col()
            .font_family(tema::FUENTE_TERM)
            .text_size(px(CODIGO_TAM))
            .text_color(rgb(tema::p().texto_term))
            .children(filas);
        (cuerpo.into_any_element(), ancho, alto)
    }

    fn pie(v: &Visor, original: Option<(u32, u32)>, peso: Option<u64>) -> String {
        match (original, peso) {
            (Some((a, h)), Some(p)) => format!("{} · {}\u{d7}{} · {}", nombre(&v.ruta), a, h, peso_texto(p)),
            (Some((a, h)), None) => format!("{} · {}\u{d7}{}", nombre(&v.ruta), a, h),
            _ => nombre(&v.ruta),
        }
    }

    const MD_ANCHO: f32 = 420.0;
    const MD_LINEA: f32 = 18.0;

    /// Las primeras líneas de un `.md`: títulos más grandes y en negrita, listas con su viñeta, citas con
    /// filete, código en mono, y negrita, cursiva y código en línea con su estilo.
    fn cuerpo_markdown(lineas: &[Linea]) -> (AnyElement, f32, f32) {
        use gpui::{FontStyle, FontWeight};
        let filas = lineas.iter().map(|l| {
            let (tam, alto) = match l.tipo {
                TipoLinea::Titulo(1) => (15.0, 24.0),
                TipoLinea::Titulo(2) => (14.0, 22.0),
                TipoLinea::Titulo(_) => (13.0, MD_LINEA),
                TipoLinea::Vacia => (6.0, 8.0),
                _ => (12.0, MD_LINEA),
            };
            let mut texto = String::new();
            let mut estilos = Vec::new();
            for t in &l.tramos {
                let ini = texto.len();
                texto.push_str(&t.texto);
                let mut e = HighlightStyle::default();
                if t.estilo.negrita || matches!(l.tipo, TipoLinea::Titulo(_)) {
                    e.font_weight = Some(FontWeight::BOLD);
                }
                if t.estilo.cursiva {
                    e.font_style = Some(FontStyle::Italic);
                }
                if t.estilo.codigo {
                    e.color = Some(rgb(tema::p().acento).into());
                    e.background_color = Some(rgb(tema::p().superficie_2).into());
                }
                estilos.push((ini..texto.len(), e));
            }
            let base = div()
                .flex_none()
                .h(px(alto))
                .flex()
                .items_center()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(px(tam))
                .text_color(rgb(match l.tipo {
                    TipoLinea::Titulo(_) => tema::p().texto_ui,
                    TipoLinea::Cita => tema::p().texto_2,
                    _ => tema::p().texto_ui,
                }));
            let base = match l.tipo {
                TipoLinea::Cita => base.border_l_2().border_color(rgb(tema::p().borde_fuerte)).pl(px(8.)),
                TipoLinea::Codigo => base.font_family(tema::FUENTE_TERM).text_size(px(11.5)).pl(px(8.)).bg(rgb(tema::p().superficie_2)),
                TipoLinea::Lista => base.pl(px(4.)),
                _ => base,
            };
            base.child(StyledText::new(SharedString::from(texto)).with_highlights(estilos)).into_any_element()
        });
        let alto: f32 = lineas
            .iter()
            .map(|l| match l.tipo {
                TipoLinea::Titulo(1) => 24.0,
                TipoLinea::Titulo(2) => 22.0,
                TipoLinea::Vacia => 8.0,
                _ => MD_LINEA,
            })
            .sum();
        (div().w(px(MD_ANCHO)).h(px(alto.max(MD_LINEA))).overflow_hidden().flex().flex_col().children(filas).into_any_element(), MD_ANCHO, alto.max(MD_LINEA))
    }

    /// Tarjeta de un enlace. Enseña EXACTAMENTE la cadena normalizada que abriría Ctrl+clic (la que da
    /// `enlaces::evaluar`, la misma que usa el navegador); si no se abre, dice por qué. No descarga nada.
    fn cuerpo_enlace(u: &Evaluada, crudo: &str) -> (AnyElement, f32, f32) {
        let es_local = matches!(u, Evaluada::Abrible { local: true, .. });
        let (dominio, texto, aviso, abrible) = match u {
            Evaluada::Abrible { url, dominio, .. } => (dominio.clone(), url.clone(), None, true),
            Evaluada::NoEstandar => ("enlace no est\u{e1}ndar".to_string(), crate::saneado::sanear(crudo, Some('\u{b7}')), Some("enlace no est\u{e1}ndar: no se abre"), false),
            Evaluada::NoLatino { dominio } => (crate::saneado::sanear(dominio, Some('\u{b7}')), crate::saneado::sanear(crudo, Some('\u{b7}')), Some("dominio con letras no latinas: no se abre"), false),
        };
        let lineas = enlaces::envolver(&texto, 44, 3);
        let alto_dir = lineas.len().max(1) as f32 * 17.0 + 12.0;
        let alto = 22.0 + alto_dir + 8.0 + 22.0;
        let color_dir = if abrible { tema::p().trabajando_t } else { tema::p().texto_2 };
        let tecla = |t: &'static str| {
            div().px(px(6.)).py(px(1.)).rounded(px(5.)).bg(rgb(tema::p().superficie_2)).border_1().border_color(rgb(tema::p().borde_fuerte)).font_family(tema::FUENTE_TERM).text_size(px(10.5)).child(t)
        };
        let pie = match aviso {
            Some(a) => div().h(px(22.)).flex().items_center().gap(px(6.)).text_size(px(11.)).text_color(rgb(tema::p().necesita_t)).child(crate::ficha::icono(crate::iconos::Icono::Aviso, 13., tema::p().necesita_t)).child(a),
            None => div().h(px(22.)).flex().items_center().gap(px(6.)).text_size(px(11.)).text_color(rgb(tema::p().texto_3)).child(tecla("Ctrl")).child("+clic para abrir").children(es_local.then(|| div().ml(px(8.)).text_color(rgb(tema::p().necesita_t)).child("\u{b7} direcci\u{f3}n local"))),
        };
        let cuerpo = div()
            .w(px(340.))
            .h(px(alto))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(crate::ficha::icono(crate::iconos::Icono::Enlace, 16., tema::p().texto_2))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().font_weight(gpui::FontWeight::SEMIBOLD).text_size(px(13.)).text_color(rgb(tema::p().texto_ui)).child(SharedString::from(dominio)))
                    .child(div().flex_none().font_family(tema::FUENTE_TERM).text_size(px(10.5)).text_color(rgb(tema::p().texto_3)).child(if texto.to_ascii_lowercase().starts_with("https") { "https" } else { "http" })),
            )
            .child(
                div()
                    .h(px(alto_dir))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(7.))
                    .bg(rgb(tema::p().fondo_term))
                    .font_family(tema::FUENTE_TERM)
                    .text_size(px(11.5))
                    .line_height(px(17.))
                    .text_color(rgb(color_dir))
                    .flex()
                    .flex_col()
                    .children(lineas.into_iter().map(|l| div().child(SharedString::from(l)))),
            )
            .child(pie);
        (cuerpo.into_any_element(), 340., alto)
    }

    fn imagen(img_: &Arc<RenderImage>, ancho: f32, alto: f32) -> impl IntoElement {
        img(ImageSource::Render(img_.clone())).w(px(ancho)).h(px(alto)).object_fit(ObjectFit::Contain)
    }

    /// Vista emergente: superficie, borde fuerte y radio de 8 px, con la imagen y su pie.
    fn emergente(v: &Visor, a: Ancla, panel: (f32, f32)) -> Option<AnyElement> {
        let (cuerpo, ancho, alto, texto_pie): (AnyElement, f32, f32, String) = match &v.contenido {
            Contenido::Cargando => return None,
            Contenido::Imagen { img, ancho, alto, original, peso } => (imagen(img, *ancho, *alto).into_any_element(), *ancho, *alto, pie(v, Some(*original), Some(*peso))),
            Contenido::Markdown(l) => {
                let (c, an, al) = cuerpo_markdown(l);
                (c, an, al, nombre(&v.ruta))
            }
            Contenido::Enlace(u) => {
                let (c, an, al) = cuerpo_enlace(u, &v.ruta);
                (c, an, al, String::new())
            }
            Contenido::Codigo(c) => {
                let (cuerpo, ancho, alto) = cuerpo_codigo(c);
                let fin = c.desde + c.lineas.len().saturating_sub(1) as u32;
                let pie = match v.codigo.and_then(|p| p.linea) {
                    Some(n) => format!("{}:{n} · líneas {}\u{2013}{fin} de {}", nombre(&v.ruta), c.desde, c.total),
                    None => format!("{} · líneas {}\u{2013}{fin} de {}", nombre(&v.ruta), c.desde, c.total),
                };
                (cuerpo, ancho, alto, pie)
            }
            Contenido::Aviso(m) => {
                let t = div().h(px(40.)).px(px(8.)).flex().items_center().text_color(rgb(tema::p().texto_2)).child(SharedString::from(m.clone()));
                (t.into_any_element(), 220., 40., nombre(&v.ruta))
            }
        };
        let sin_pie = matches!(v.contenido, Contenido::Enlace(_));
        let (total_ancho, total_alto) = (ancho.max(160.) + 2. * RELLENO + 2., alto + if sin_pie { 0. } else { PIE } + 2. * RELLENO + 2.);
        let x = (a.x - 20.).min(panel.0 - total_ancho - 4.).max(4.);
        let y = if a.abajo + 6. + total_alto <= panel.1 { a.abajo + 6. } else { (a.arriba - 6. - total_alto).max(4.) };
        Some(
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(total_ancho))
                .flex()
                .flex_col()
                .gap(px(4.))
                .p(px(RELLENO))
                .rounded(px(8.))
                .bg(rgb(tema::p().superficie))
                .border_1()
                .border_color(rgb(tema::p().borde_fuerte))
                .font_family(tema::FUENTE_UI)
                .text_size(px(11.))
                .child(div().flex().justify_center().child(cuerpo))
                .children((!sin_pie).then(|| div().h(px(PIE - 4.)).overflow_hidden().whitespace_nowrap().text_color(rgb(tema::p().texto_3)).child(SharedString::from(texto_pie))))
                .into_any_element(),
        )
    }

    /// Vista grande: cubre el panel; clic o Esc la cierran.
    fn grande(v: &Visor, cerrar: impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static) -> AnyElement {
        let (cuerpo, texto_pie): (AnyElement, String) = match &v.contenido {
            Contenido::Cargando => (div().text_color(rgb(tema::p().texto_3)).child("cargando\u{2026}").into_any_element(), nombre(&v.ruta)),
            Contenido::Imagen { img, ancho, alto, original, peso } => (imagen(img, *ancho, *alto).into_any_element(), pie(v, Some(*original), Some(*peso))),
            Contenido::Aviso(m) => (div().text_color(rgb(tema::p().texto_2)).child(SharedString::from(m.clone())).into_any_element(), nombre(&v.ruta)),
            // El código nunca se abre en la vista grande (Ctrl+clic lo manda al editor); un `.md` o un
            // enlace tampoco: solo existen como vista previa.
            Contenido::Codigo(_) | Contenido::Markdown(_) | Contenido::Enlace(_) => (div().into_any_element(), nombre(&v.ruta)),
        };
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .flex()
            .flex_col()
            .bg(rgba(tema::con_alfa(tema::p().fondo_term, 0xf5)))
            .font_family(tema::FUENTE_UI)
            .text_size(px(12.))
            .on_mouse_down(gpui::MouseButton::Left, cerrar)
            .child(
                div()
                    .h(px(tema::CABECERA_PANEL))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(14.))
                    .border_b_1()
                    .border_color(rgb(tema::p().borde))
                    .text_color(rgb(tema::p().texto_2))
                    .child(SharedString::from(texto_pie))
                    .child(div().font_family(tema::FUENTE_TERM).text_size(px(11.)).text_color(rgb(tema::p().texto_3)).child("Esc")),
            )
            .child(div().flex_1().min_h_0().flex().items_center().justify_center().child(cuerpo))
            .into_any_element()
    }

    /// Elemento del visor para el panel, o `None` si no hay nada que dibujar. `panel`: tamaño del
    /// panel en píxeles lógicos.
    pub fn dibujar(v: &Visor, panel: (f32, f32), cerrar: impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static) -> Option<AnyElement> {
        match v.modo {
            Modo::Emergente(a) => emergente(v, a, panel),
            Modo::Grande => Some(grande(v, cerrar)),
        }
    }
}

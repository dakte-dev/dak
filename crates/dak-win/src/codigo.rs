//! Vista previa de código: qué líneas se piden, a qué sintaxis corresponde cada extensión y el
//! coloreado (parte pura, sin GPUI; la vista emergente está en `visor::vista`).
//!
//! `syntect` (sintaxis y tema incluidos, regex en Rust puro) se carga la primera vez que se colorea
//! algo y se queda cargado: arrancar la ventana no paga su memoria.

use crate::saneado::sanear;
use crate::tema;
use dak_trama::RespuestaLeer;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use syntect::easy::HighlightLines;
use syntect::highlighting::{Color, Theme, ThemeSet};
use syntect::parsing::SyntaxSet;

/// Líneas que se enseñan a cada lado de la señalada.
pub const RADIO: u32 = 12;
/// Columnas máximas que se colorean de una línea (una línea de 50 000 caracteres no se procesa).
const MAX_COLUMNAS: usize = 240;
/// Espacios por tabulador (la vista no tiene tabuladores).
const TAB: usize = 4;
pub const MSG_BINARIO: &str = "archivo binario";

/// Líneas (1 = primera, ambos extremos incluidos) que se enseñan alrededor de `linea`: `radio` a
/// cada lado, recortadas al principio (1) y al final del archivo (`total`; `u32::MAX` si aún no se
/// sabe). Con `linea` fuera del archivo devuelve una ventana vacía (`hasta < desde`).
pub fn ventana_de_lineas(linea: u32, total: u32, radio: u32) -> (u32, u32) {
    let linea = linea.max(1);
    let desde = linea.saturating_sub(radio).max(1);
    let hasta = linea.saturating_add(radio).min(total);
    if linea > total {
        return (desde.min(total.saturating_add(1)), total);
    }
    (desde, hasta)
}

/// Extensión (en el sentido de syntect) con la que se colorea un archivo según la suya, o `None`
/// si no es una extensión de código conocida. Las que el paquete de sintaxis incluido no trae se
/// colorean con la más parecida (TypeScript como JavaScript, TOML como propiedades de Java).
pub fn extension_a_sintaxis(ruta: &str) -> Option<&'static str> {
    let nombre = ruta.rsplit('/').next().unwrap_or(ruta);
    let ext = nombre.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())?;
    Some(match ext.as_str() {
        "rs" => "rs",
        "py" | "pyw" => "py",
        "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" | "mts" | "cts" => "js",
        "json" | "jsonc" => "json",
        "toml" | "ini" | "cfg" | "conf" | "properties" => "properties",
        "yaml" | "yml" => "yaml",
        "md" | "markdown" => "md",
        "sh" | "bash" | "zsh" => "sh",
        "html" | "htm" => "html",
        "css" => "css",
        "xml" | "svg" | "xaml" => "xml",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" => "cpp",
        "java" => "java",
        "go" => "go",
        "rb" => "rb",
        "php" => "php",
        "lua" => "lua",
        "sql" => "sql",
        "cs" => "cs",
        "kt" | "kts" => "java",
        // Sin sintaxis en el paquete incluido: se enseñan, sin color.
        "txt" | "log" | "ps1" | "psm1" | "swift" => "txt",
        _ => return None,
    })
}

/// ¿Es la ruta de un archivo de código? Con `:línea` cualquier ruta que no sea una imagen lo es
/// (alguien la escribió así porque es un sitio del código); sin línea, solo las extensiones conocidas.
pub fn es_codigo(ruta: &str, linea: Option<u32>) -> bool {
    if crate::rutas_vivas::es_imagen(ruta) {
        return false;
    }
    linea.is_some() || extension_a_sintaxis(ruta).is_some()
}

/// Un trozo de línea con su color (`0xRRGGBB`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trozo {
    pub color: u32,
    pub texto: String,
}

/// Fragmento ya coloreado, listo para pintar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Codigo {
    /// Número de la primera línea del fragmento.
    pub desde: u32,
    pub lineas: Vec<Vec<Trozo>>,
    /// Índice (dentro de `lineas`) de la línea señalada.
    pub resaltada: Option<usize>,
    /// Líneas que tiene el archivo.
    pub total: u32,
    /// Columnas de la línea más larga (para el ancho de la vista).
    pub columnas: usize,
}

impl Codigo {
    /// El mismo fragmento recoloreado con otra paleta (al cambiar de tema con el visor abierto).
    /// Reconstruye el texto de las líneas ya saneadas (tabuladores expandidos, controles fuera) y
    /// lo vuelve a resaltar; `ruta` decide la sintaxis.
    pub fn recolorear(&self, paleta: &tema::Paleta, ruta: &str) -> Codigo {
        let texto: String = self.lineas.iter().map(|l| l.iter().map(|t| t.texto.as_str()).collect::<String>() + "\n").collect();
        let linea = self.resaltada.map(|i| self.desde + i as u32);
        let mut nuevo = resaltar_con(paleta, &texto, ruta, self.desde, linea, self.total);
        nuevo.columnas = self.columnas;
        nuevo
    }
}

struct Resaltador {
    sintaxis: SyntaxSet,
    /// Tema de syntect para paletas oscuras y para claras; el texto y el fondo se ajustan a la
    /// paleta activa en cada llamada, solo los colores de la sintaxis vienen del tema.
    oscuro: Theme,
    claro: Theme,
}

/// Tiempo sin uso tras el cual la ventana suelta el resaltador (sintaxis y tema: unos 12 MB).
pub const INACTIVIDAD: Duration = Duration::from_secs(60);

static RESALTADOR: Mutex<Option<(Arc<Resaltador>, Instant)>> = Mutex::new(None);

fn almacen() -> std::sync::MutexGuard<'static, Option<(Arc<Resaltador>, Instant)>> {
    RESALTADOR.lock().unwrap_or_else(|e| e.into_inner())
}

/// Se carga la primera vez que hace falta y se renueva su último uso en cada llamada. Los temas
/// de syntect (`base16-ocean.dark` para paletas oscuras, `InspiredGitHub` para claras) se adaptan a
/// la paleta: el texto y el fondo son los de Dak y solo los colores de la sintaxis vienen del tema.
fn resaltador() -> Arc<Resaltador> {
    let mut g = almacen();
    if let Some((r, ultimo)) = g.as_mut() {
        *ultimo = Instant::now();
        return r.clone();
    }
    let sintaxis = SyntaxSet::load_defaults_newlines();
    let mut temas = ThemeSet::load_defaults();
    let oscuro = temas.themes.remove("base16-ocean.dark").or_else(|| temas.themes.remove("base16-eighties.dark")).unwrap_or_default();
    let claro = temas.themes.remove("InspiredGitHub").or_else(|| temas.themes.into_values().next()).unwrap_or_default();
    let r = Arc::new(Resaltador { sintaxis, oscuro, claro });
    *g = Some((r.clone(), Instant::now()));
    r
}

/// Suelta el resaltador si lleva `INACTIVIDAD` sin usarse. Devuelve `true` si lo soltó (la memoria
/// se libera de verdad cuando nadie más lo tiene; el siguiente uso lo vuelve a cargar).
pub fn liberar_si_inactivo() -> bool {
    liberar_si_inactivo_con(Instant::now(), INACTIVIDAD)
}

type Almacen = Mutex<Option<(Arc<Resaltador>, Instant)>>;

fn liberar_si_inactivo_con(ahora: Instant, limite: Duration) -> bool {
    liberar_en(&RESALTADOR, ahora, limite)
}

fn liberar_en(almacen: &Almacen, ahora: Instant, limite: Duration) -> bool {
    let mut g = almacen.lock().unwrap_or_else(|e| e.into_inner());
    match g.as_ref() {
        Some((_, ultimo)) if ahora.saturating_duration_since(*ultimo) >= limite => {
            *g = None;
            true
        }
        _ => false,
    }
}

#[cfg(test)]
fn almacen_ultimo() -> Option<Instant> {
    almacen().as_ref().map(|(_, u)| *u)
}

fn color(c: u32) -> Color {
    Color { r: (c >> 16) as u8, g: (c >> 8) as u8, b: c as u8, a: 255 }
}

/// Los caracteres de control (ESC de una secuencia ANSI, BEL, NUL, DEL, C1...) y los de formato
/// invisible (bidi, ancho cero) no llegan a la vista: se enseñan como `·`. Va después de expandir
/// los tabuladores.
fn sin_controles(l: &str) -> String {
    sanear(l, Some('\u{b7}'))
}

fn expandir_tabs(l: &str) -> String {
    if !l.contains('\t') {
        return l.to_string();
    }
    let mut s = String::with_capacity(l.len() + 8);
    let mut col = 0;
    for c in l.chars() {
        if c == '\t' {
            let n = TAB - col % TAB;
            s.extend(std::iter::repeat_n(' ', n));
            col += n;
        } else {
            s.push(c);
            col += 1;
        }
    }
    s
}

/// Colorea `texto` (las líneas desde `desde` de `ruta`; `total` = líneas del archivo) y resalta la
/// línea `linea`. Sin sintaxis conocida el texto sale plano.
pub fn resaltar(texto: &str, ruta: &str, desde: u32, linea: Option<u32>, total: u32) -> Codigo {
    resaltar_con(tema::p(), texto, ruta, desde, linea, total)
}

/// `resaltar` con una paleta concreta (la activa, salvo en las pruebas).
pub fn resaltar_con(paleta: &tema::Paleta, texto: &str, ruta: &str, desde: u32, linea: Option<u32>, total: u32) -> Codigo {
    let r = resaltador();
    let mut tema_syntect = if paleta.claro { r.claro.clone() } else { r.oscuro.clone() };
    tema_syntect.settings.foreground = Some(color(paleta.texto_term));
    tema_syntect.settings.background = Some(color(paleta.superficie));
    let sintaxis = extension_a_sintaxis(ruta).and_then(|e| r.sintaxis.find_syntax_by_extension(e)).unwrap_or_else(|| r.sintaxis.find_syntax_plain_text());
    let mut h = HighlightLines::new(sintaxis, &tema_syntect);
    let mut lineas = Vec::new();
    let mut columnas = 0;
    for l in texto.split_inclusive('\n') {
        let sin_fin = l.trim_end_matches(['\n', '\r']);
        let mut l = sin_controles(&expandir_tabs(sin_fin));
        if l.chars().count() > MAX_COLUMNAS {
            l = l.chars().take(MAX_COLUMNAS).collect();
        }
        columnas = columnas.max(l.chars().count());
        let con_fin = format!("{l}\n");
        let trozos = match h.highlight_line(&con_fin, &r.sintaxis) {
            Ok(v) => v
                .into_iter()
                .filter_map(|(est, t)| {
                    let t = t.trim_end_matches('\n');
                    (!t.is_empty()).then(|| Trozo { color: (u32::from(est.foreground.r) << 16) | (u32::from(est.foreground.g) << 8) | u32::from(est.foreground.b), texto: t.to_string() })
                })
                .collect(),
            Err(_) => vec![Trozo { color: paleta.texto_term, texto: l }],
        };
        lineas.push(trozos);
    }
    let resaltada = linea.and_then(|n| n.checked_sub(desde)).map(|i| i as usize).filter(|i| *i < lineas.len());
    Codigo { desde, lineas, resaltada, total, columnas }
}

/// Respuesta de `dakd` a un pedido de texto -> fragmento coloreado, o el aviso que ve el usuario.
/// `desde` es la primera línea pedida; `linea`, la señalada.
pub fn de_respuesta(r: &RespuestaLeer, ruta: &str, desde: u32, linea: Option<u32>) -> Result<Codigo, String> {
    if !r.ok {
        return Err(r.error.clone().unwrap_or_else(|| "no se puede mostrar".to_string()));
    }
    match (r.tipo.as_deref(), r.texto.as_deref()) {
        (Some("binario"), _) => Err(MSG_BINARIO.to_string()),
        (Some("texto"), Some(t)) => {
            let total = r.total_lineas.unwrap_or(0);
            if t.is_empty() {
                return Err(match linea {
                    Some(n) if total > 0 && n > total => format!("la línea {n} no existe (el archivo tiene {total})"),
                    _ => "archivo vacío".to_string(),
                });
            }
            Ok(resaltar(t, ruta, desde, linea, total))
        }
        _ => Err("no se puede mostrar".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ventana_de_lineas_en_los_bordes() {
        // Medio del archivo: ±12.
        assert_eq!(ventana_de_lineas(40, 200, RADIO), (28, 52));
        // Principio: no baja de la 1.
        assert_eq!(ventana_de_lineas(1, 200, RADIO), (1, 13));
        assert_eq!(ventana_de_lineas(5, 200, RADIO), (1, 17));
        assert_eq!(ventana_de_lineas(13, 200, RADIO), (1, 25));
        assert_eq!(ventana_de_lineas(14, 200, RADIO), (2, 26));
        // Final: no pasa de la última.
        assert_eq!(ventana_de_lineas(200, 200, RADIO), (188, 200));
        assert_eq!(ventana_de_lineas(195, 200, RADIO), (183, 200));
        // Archivo más corto que la ventana.
        assert_eq!(ventana_de_lineas(2, 3, RADIO), (1, 3));
        // Línea 0 es la 1; sin saber el total la ventana llega hasta línea + radio.
        assert_eq!(ventana_de_lineas(0, 200, RADIO), (1, 13));
        assert_eq!(ventana_de_lineas(40, u32::MAX, RADIO), (28, 52));
        assert_eq!(ventana_de_lineas(u32::MAX, u32::MAX, RADIO).1, u32::MAX);
        // Línea fuera del archivo: ventana vacía.
        let (d, h) = ventana_de_lineas(500, 200, RADIO);
        assert!(h < d, "{d}..{h}");
        // Archivo vacío.
        let (d, h) = ventana_de_lineas(1, 0, RADIO);
        assert!(h < d);
    }

    #[test]
    fn extension_a_sintaxis_por_extension() {
        assert_eq!(extension_a_sintaxis("crates/dakd/src/lectura.rs"), Some("rs"));
        assert_eq!(extension_a_sintaxis("/a/b/MAIN.PY"), Some("py"));
        assert_eq!(extension_a_sintaxis("app.tsx"), Some("js"));
        assert_eq!(extension_a_sintaxis("Cargo.toml"), Some("properties"));
        assert_eq!(extension_a_sintaxis("ci.yml"), Some("yaml"));
        assert_eq!(extension_a_sintaxis("a.b/c"), None);
        assert_eq!(extension_a_sintaxis("Makefile"), None);
        assert_eq!(extension_a_sintaxis("foto.png"), None);
        // Todas las que damos las conoce de verdad el paquete de syntect incluido.
        let r = resaltador();
        for ext in ["rs", "py", "js", "json", "properties", "yaml", "md", "sh", "html", "css", "xml", "c", "cpp", "java", "go", "rb", "php", "lua", "sql", "cs", "txt"] {
            assert!(r.sintaxis.find_syntax_by_extension(ext).is_some(), "syntect no conoce {ext}");
        }
    }

    fn respuesta(tipo: &str, texto: Option<&str>, total: u32) -> RespuestaLeer {
        RespuestaLeer { solicitud: 1, ok: true, error: None, tipo: Some(tipo.into()), texto: texto.map(String::from), total_lineas: Some(total) }
    }

    #[test]
    fn binario_no_se_muestra() {
        // dakd da por binario lo que tiene bytes nulos o no es UTF-8; la vista dice «archivo binario».
        assert_eq!(de_respuesta(&respuesta("binario", None, 0), "a.bin", 1, Some(3)).unwrap_err(), "archivo binario");
        // Un error de dakd llega tal cual; un texto normal se colorea.
        assert_eq!(de_respuesta(&RespuestaLeer::error(1, "ruta no permitida"), "a.rs", 1, None).unwrap_err(), "ruta no permitida");
        let c = de_respuesta(&respuesta("texto", Some("fn a() {}\n"), 1), "a.rs", 1, Some(1)).unwrap();
        assert_eq!((c.lineas.len(), c.resaltada), (1, Some(0)));
        // Línea más allá del final, archivo vacío y respuestas que no son texto.
        assert!(de_respuesta(&respuesta("texto", Some(""), 5), "a.rs", 40, Some(50)).unwrap_err().contains("el archivo tiene 5"));
        assert_eq!(de_respuesta(&respuesta("texto", Some(""), 0), "a.rs", 1, None).unwrap_err(), "archivo vacío");
        assert!(de_respuesta(&respuesta("imagen", None, 0), "a.rs", 1, None).is_err());
    }

    #[test]
    fn que_es_codigo() {
        assert!(es_codigo("src/main.rs", None));
        assert!(es_codigo("src/main.rs", Some(4)));
        // Con línea, cualquier ruta (un Makefile:12); sin línea, solo extensiones de código.
        assert!(es_codigo("Makefile", Some(12)));
        assert!(!es_codigo("Makefile", None));
        assert!(!es_codigo("notas", None));
        // Una imagen es del visor de imágenes.
        assert!(!es_codigo("a.png", None));
        assert!(!es_codigo("a.png", Some(3)));
    }

    #[test]
    fn el_resaltado_sigue_a_la_paleta() {
        let fuente = "fn main() {\n    let x = 1;\n}\n";
        let oscuro = resaltar_con(&tema::por_id("dak").paleta, fuente, "a.rs", 1, None, 3);
        let claro = resaltar_con(&tema::por_id("dak-claro").paleta, fuente, "a.rs", 1, None, 3);
        // El texto sin clasificar usa el de la terminal de cada paleta.
        assert_eq!(oscuro.lineas[2][0].color, tema::por_id("dak").paleta.texto_term);
        assert_eq!(claro.lineas[2][0].color, tema::por_id("dak-claro").paleta.texto_term);
        // La palabra clave sale con un tema de syntect distinto según sea claro u oscuro.
        let kw = |c: &Codigo| c.lineas[0].iter().find(|t| t.texto.contains("fn")).map(|t| t.color).unwrap();
        assert_ne!(kw(&oscuro), kw(&claro));
        // Y sobre fondo claro el color de la sintaxis no es casi blanco.
        let c = kw(&claro);
        assert!(((c >> 16) & 0xff) + ((c >> 8) & 0xff) + (c & 0xff) < 600, "{c:06x} ilegible sobre claro");
    }

    #[test]
    fn recolorear_cambia_los_colores_y_conserva_el_resto() {
        let fuente = "fn main() {\n    let x = \"hola\"; // nota\n}\n";
        let (dak, claro) = (&tema::por_id("dak").paleta, &tema::por_id("dak-claro").paleta);
        let oscuro = resaltar_con(dak, fuente, "a.rs", 10, Some(11), 30);
        let nuevo = oscuro.recolorear(claro, "a.rs");
        // Es exactamente lo que habría salido de resaltar con la paleta nueva.
        assert_eq!(nuevo, resaltar_con(claro, fuente, "a.rs", 10, Some(11), 30));
        assert_ne!(nuevo, oscuro, "los colores cambian");
        let texto = |c: &Codigo| c.lineas.iter().map(|l| l.iter().map(|t| t.texto.as_str()).collect::<String>()).collect::<Vec<_>>();
        assert_eq!(texto(&nuevo), texto(&oscuro));
        assert_eq!((nuevo.desde, nuevo.total, nuevo.resaltada, nuevo.columnas), (oscuro.desde, oscuro.total, oscuro.resaltada, oscuro.columnas));
        // Y vuelve al original sin pérdida.
        assert_eq!(nuevo.recolorear(dak, "a.rs"), oscuro);
    }

    #[test]
    fn colorea_y_resalta_la_linea() {
        let c = resaltar_con(&tema::por_id("dak").paleta, "fn main() {\n\tlet x = \"hola\"; // nota\n}\n", "a.rs", 10, Some(11), 30);
        assert_eq!((c.desde, c.total, c.resaltada), (10, 30, Some(1)));
        assert_eq!(c.lineas.len(), 3);
        // El texto se conserva (sin el salto de línea) y el tabulador se expande.
        let plano: Vec<String> = c.lineas.iter().map(|l| l.iter().map(|t| t.texto.as_str()).collect()).collect();
        assert_eq!(plano, vec!["fn main() {", "    let x = \"hola\"; // nota", "}"]);
        // La palabra clave, la cadena y el comentario no llevan el color del texto corriente.
        let color_de = |l: usize, t: &str| c.lineas[l].iter().find(|x| x.texto.contains(t)).map(|x| x.color).unwrap();
        let (kw, cad, com) = (color_de(0, "fn"), color_de(1, "hola"), color_de(1, "nota"));
        assert_ne!(kw, tema::por_id("dak").paleta.texto_term);
        assert_ne!(cad, tema::por_id("dak").paleta.texto_term);
        assert_ne!(com, tema::por_id("dak").paleta.texto_term);
        assert!(kw != cad && cad != com);
        // El texto sin clasificar usa el de la interfaz.
        assert_eq!(color_de(2, "}"), tema::por_id("dak").paleta.texto_term);
        // La línea señalada fuera del fragmento no resalta nada.
        assert_eq!(resaltar("a\n", "a.rs", 1, Some(9), 1).resaltada, None);
        assert_eq!(resaltar("a\n", "a.rs", 1, None, 1).resaltada, None);
    }

    #[test]
    fn el_formato_invisible_de_una_linea_no_llega_a_la_vista() {
        // Bidi (trojan source), LRM/RLM/ALM y ancho cero se sustituyen por `·`; U+2028 pasa a espacio.
        let c = resaltar("if (x) {\u{202E} } \u{2066}a\u{200B}b\u{200E}\u{061C}c\u{2028}d\n", "a.txt", 1, None, 1);
        let plano: String = c.lineas[0].iter().map(|t| t.texto.as_str()).collect();
        assert_eq!(plano, "if (x) {\u{b7} } \u{b7}a\u{b7}b\u{b7}\u{b7}c d");
    }

    #[test]
    fn los_controles_de_una_linea_no_llegan_a_la_vista() {
        // ESC (secuencias ANSI en un log), BEL, NUL suelto, DEL y los controles C1 se cambian por `·`.
        let c = resaltar("a\x1b[31mrojo\x07\x7f\u{85}b\r\nfin\n", "a.txt", 1, None, 2);
        let plano: Vec<String> = c.lineas.iter().map(|l| l.iter().map(|t| t.texto.as_str()).collect()).collect();
        assert_eq!(plano, vec!["a\u{b7}[31mrojo\u{b7}\u{b7}\u{b7}b", "fin"]);
        assert!(c.lineas.iter().flatten().all(|t| !t.texto.chars().any(char::is_control)));
    }

    #[test]
    fn el_resaltador_se_libera_tras_estar_sin_uso() {
        // Almacén propio: las demás pruebas usan el global a la vez.
        let t0 = Instant::now();
        let r = Arc::new(Resaltador { sintaxis: SyntaxSet::new(), oscuro: Theme::default(), claro: Theme::default() });
        let debil = Arc::downgrade(&r);
        let almacen: Almacen = Mutex::new(Some((r.clone(), t0)));
        let min = Duration::from_secs(60);
        // Con uso reciente no se suelta.
        assert!(!liberar_en(&almacen, t0 + Duration::from_secs(59), min));
        // Pasado el minuto se suelta; quien aún lo usa (`r`) lo retiene, y al soltarlo se libera de verdad.
        assert!(liberar_en(&almacen, t0 + Duration::from_secs(60), min));
        assert!(debil.upgrade().is_some());
        drop(r);
        assert!(debil.upgrade().is_none());
        // Sin nada cargado no hay nada que soltar.
        assert!(!liberar_en(&almacen, t0 + Duration::from_secs(500), min));
        // El siguiente uso real vuelve a cargarlo y renueva su instante.
        let antes = Instant::now();
        let _ = resaltar("fn a() {}\n", "a.rs", 1, None, 1);
        assert!(almacen_ultimo().is_some_and(|u| u >= antes));
    }

    #[test]
    fn sin_sintaxis_conocida_sale_plano_y_las_lineas_enormes_se_recortan() {
        let c = resaltar_con(&tema::por_id("dak").paleta, "hola mundo\n", "Makefile", 1, None, 1);
        assert_eq!(c.lineas, vec![vec![Trozo { color: tema::por_id("dak").paleta.texto_term, texto: "hola mundo".into() }]]);
        let larga = "x".repeat(50_000);
        let c = resaltar(&format!("{larga}\n"), "a.rs", 1, None, 1);
        assert_eq!(c.columnas, MAX_COLUMNAS);
        assert_eq!(c.lineas[0].iter().map(|t| t.texto.chars().count()).sum::<usize>(), MAX_COLUMNAS);
    }
}

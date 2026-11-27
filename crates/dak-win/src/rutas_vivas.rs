//! Rutas de archivo dentro del texto de una fila de la rejilla (Ctrl + ratón). Parte pura: recibe
//! el texto de la fila con un carácter por celda y la columna bajo el ratón.
//!
//! Reconoce rutas absolutas (`/tmp/a.png`), con `~` (`~/obra/a.png`), relativas (`./a.png`,
//! `src/a.png`, `a.png`) y con `:línea` o `:línea:columna` (`src/main.rs:42:7`). Las relativas se
//! resuelven con el directorio del panel (OSC 7), que es cosa de `dakd`.

/// Ruta hallada bajo el ratón.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RutaViva {
    /// Ruta tal como está escrita, sin el `:línea`.
    pub ruta: String,
    pub linea: Option<u32>,
    /// Columnas que ocupa todo el token (con el `:línea`), `fin` exclusivo.
    pub inicio: usize,
    pub fin: usize,
}

const IMAGENES: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];

/// ¿La ruta es de una imagen que el visor sabe abrir?
pub fn es_imagen(ruta: &str) -> bool {
    ruta.rsplit_once('.').is_some_and(|(_, e)| IMAGENES.contains(&e.to_ascii_lowercase().as_str()))
}

/// Carácter que puede formar parte de una ruta: no es espacio ni uno de los que la rodean en el
/// texto corriente (comillas, paréntesis, `=` de `--opcion=ruta`...).
fn de_ruta(c: char) -> bool {
    !c.is_whitespace() && !"\"'`<>()[]{}|;,*=!?$&\\^".contains(c)
}

/// ¿Parece una ruta? Con `/` (y algo más), o un nombre con extensión (`lib.rs`).
fn parece_ruta(r: &str) -> bool {
    if r.contains("://") || !r.chars().any(char::is_alphanumeric) {
        return false;
    }
    if r.contains('/') {
        return true;
    }
    match r.rsplit_once('.') {
        Some((nombre, ext)) => {
            !nombre.is_empty() && (1..=8).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()) && ext.chars().any(|c| c.is_ascii_alphabetic())
        }
        None => false,
    }
}

/// Ruta bajo la columna `col` de una fila (`texto` tiene un carácter por celda). Quita el punto
/// y los dos puntos finales de una frase y separa `:línea[:columna]`.
pub fn ruta_en(texto: &str, col: usize) -> Option<RutaViva> {
    let cs: Vec<char> = texto.chars().collect();
    if !de_ruta(*cs.get(col)?) {
        return None;
    }
    let mut inicio = col;
    while inicio > 0 && de_ruta(cs[inicio - 1]) {
        inicio -= 1;
    }
    let mut fin = col + 1;
    while fin < cs.len() && de_ruta(cs[fin]) {
        fin += 1;
    }
    while fin > inicio && matches!(cs[fin - 1], '.' | ':') {
        fin -= 1;
    }
    if col >= fin {
        return None;
    }
    let token: String = cs[inicio..fin].iter().collect();
    // Hasta dos `:número` al final; el primero es la línea.
    let mut ruta = token.as_str();
    let mut numeros: Vec<u32> = Vec::new();
    for _ in 0..2 {
        match ruta.rsplit_once(':') {
            Some((resto, n)) if !n.is_empty() && n.len() <= 9 && n.bytes().all(|b| b.is_ascii_digit()) => {
                numeros.push(n.parse().ok()?);
                ruta = resto;
            }
            _ => break,
        }
    }
    parece_ruta(ruta).then(|| RutaViva { ruta: ruta.to_string(), linea: numeros.last().copied(), inicio, fin })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn en(texto: &str, subcadena: &str) -> Option<RutaViva> {
        // Columna: la primera letra de `subcadena` dentro de `texto` (un carácter por celda).
        let byte = texto.find(subcadena).expect("la subcadena está en el texto");
        ruta_en(texto, texto[..byte].chars().count())
    }

    #[test]
    fn ruta_con_linea() {
        let t = "  error: src/main.rs:42:7: boom";
        let r = en(t, "main").unwrap();
        assert_eq!(r.ruta, "src/main.rs");
        assert_eq!(r.linea, Some(42));
        // El subrayado cubre la ruta y su `:línea:columna`.
        assert_eq!((r.inicio, r.fin), (9, 25));
        assert_eq!(&t[r.inicio..r.fin], "src/main.rs:42:7");
        // Solo línea.
        let r = en("ver lib.rs:9", "lib").unwrap();
        assert_eq!((r.ruta.as_str(), r.linea), ("lib.rs", Some(9)));
        // Dos puntos finales de una frase no son una línea.
        let r = en("mira src/a.rs: falla", "src").unwrap();
        assert_eq!((r.ruta.as_str(), r.linea), ("src/a.rs", None));
    }

    #[test]
    fn rutas_absolutas_relativas_y_con_tilde() {
        assert_eq!(en("ls /tmp/prueba.png", "prueba").unwrap().ruta, "/tmp/prueba.png");
        assert_eq!(en("ls ~/obra/a b.png", "obra").unwrap().ruta, "~/obra/a");
        assert_eq!(en("./img/foto.JPG listo", "foto").unwrap().ruta, "./img/foto.JPG");
        assert_eq!(en("../x/y.webp", "y.webp").unwrap().ruta, "../x/y.webp");
        assert_eq!(en("solo.gif", "solo").unwrap().ruta, "solo.gif");
        assert_eq!(en("dir/sub/archivo", "sub").unwrap().ruta, "dir/sub/archivo");
        assert_eq!(en("/mnt/c/Users/x/captura.png", "captura").unwrap().ruta, "/mnt/c/Users/x/captura.png");
    }

    #[test]
    fn delimitadores_y_puntuacion_final() {
        assert_eq!(en("(ver /tmp/a.png).", "/tmp").unwrap().ruta, "/tmp/a.png");
        assert_eq!(en("\"/tmp/a.png\", otra", "/tmp").unwrap().ruta, "/tmp/a.png");
        assert_eq!(en("[/tmp/a.png]", "/tmp").unwrap().ruta, "/tmp/a.png");
        assert_eq!(en("ver /tmp/a.png.", "/tmp").unwrap().ruta, "/tmp/a.png");
        assert_eq!(en("--img=/tmp/a.png", "/tmp").unwrap().ruta, "/tmp/a.png");
        let r = en("ver /tmp/a.png.", "/tmp").unwrap();
        assert_eq!((r.inicio, r.fin), (4, 14));
    }

    #[test]
    fn lo_que_no_es_ruta() {
        assert_eq!(en("hola mundo", "mundo"), None);
        assert_eq!(en("https://x.com/a.png", "x.com"), None);
        assert_eq!(en("version 1.2 lista", "1.2"), None);
        assert_eq!(en("fin.", "fin"), None);
        assert_eq!(en("a / b", "/"), None);
        // Sobre un espacio, o fuera de la fila, no hay ruta.
        assert_eq!(ruta_en("ls /tmp/a.png", 2), None);
        assert_eq!(ruta_en("ls /tmp/a.png", 99), None);
        assert_eq!(ruta_en("", 0), None);
    }

    #[test]
    fn la_columna_cuenta_caracteres_no_bytes() {
        // «ñandú» ocupa 5 celdas aunque tenga más bytes: la ruta empieza en la columna 6.
        let t = "ñandú /tmp/á.png";
        let r = ruta_en(t, 8).unwrap();
        assert_eq!((r.ruta.as_str(), r.inicio, r.fin), ("/tmp/á.png", 6, 16));
    }

    #[test]
    fn solo_imagenes() {
        for ok in ["a.png", "/x/y.JPG", "z.jpeg", "q.gif", "r.WebP"] {
            assert!(es_imagen(ok), "{ok}");
        }
        for no in ["a.png.txt", "a.pngx", "png", "a.svg", "a.bmp", "/x/.png/y", ""] {
            assert!(!es_imagen(no), "{no}");
        }
    }
}

//! Enlaces `http(s)://` dentro del texto de una fila de la rejilla (vista previa y Ctrl+clic): parte
//! pura, como `rutas_vivas`. Recibe el texto de la fila con un carácter por celda y la columna bajo el
//! ratón. Nada se descarga: la vista previa solo enseña el dominio y la dirección, sin credenciales.

/// Largo máximo (en caracteres) de un enlace que se acepta.
pub const MAX_URL: usize = 2048;

/// Enlace hallado bajo el ratón.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enlace {
    /// La dirección tal como está escrita (ya sin la puntuación de la frase).
    pub url: String,
    /// Columnas que ocupa, `fin` exclusivo.
    pub inicio: usize,
    pub fin: usize,
}

/// Resultado de evaluar una URL: la única puerta para mostrarla y para abrirla.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Evaluada {
    /// Se puede abrir: `url` es la cadena normalizada que se abriría (y la que se muestra) y `dominio`,
    /// el servidor de esa misma cadena; `local`: apunta a esta máquina o a una red privada (la tarjeta lo avisa).
    Abrible { url: String, dominio: String, local: bool },
    /// Forma no estándar o ambigua (`\`, `@`, `%` en el servidor, controles, espacios...): no se abre.
    NoEstandar,
    /// Servidor con letras no latinas: no se abre (se enseña el dominio con un aviso).
    NoLatino { dominio: String },
}

/// Lo que se abre y se enseña de una URL válida.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlAbrir {
    pub url: String,
    pub dominio: String,
    pub local: bool,
}

/// Caracteres de formato (categoría Cf de Unicode): bidireccionales, ancho cero, guion blando, etiquetas...
fn es_formato(c: char) -> bool {
    matches!(c as u32,
        0xAD | 0x600..=0x605 | 0x61C | 0x6DD | 0x70F | 0x890..=0x891 | 0x8E2 | 0x180E | 0x200B..=0x200F | 0x202A..=0x202E
        | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD | 0x13430..=0x1343F
        | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F
        // Blancos invisibles que no son Cf: rellenos de Hangul, braille en blanco, unión de grafemas, selectores
        // mongoles, selectores de variación y los especiales de U+FFF0.
        | 0x3164 | 0x115F | 0x1160 | 0xFFA0 | 0x2800 | 0x34F | 0x180B..=0x180F | 0xFE00..=0xFE0F | 0xFFF0..=0xFFFF)
}

/// Octetos de una IPv4 canónica (cuatro decimales 0–255 sin ceros a la izquierda).
fn ipv4_canonica(h: &str) -> Option<[u8; 4]> {
    let partes: Vec<&str> = h.split('.').collect();
    if partes.len() != 4 {
        return None;
    }
    let mut o = [0u8; 4];
    for (i, p) in partes.iter().enumerate() {
        if p.is_empty() || p.len() > 3 || !p.bytes().all(|b| b.is_ascii_digit()) || (p.len() > 1 && p.starts_with('0')) {
            return None;
        }
        o[i] = p.parse().ok()?;
    }
    Some(o)
}

/// ¿La última etiqueta es solo dígitos o hexadecimal con `0x`? (IPv4 disfrazada: `2130706433`, `0x7f.1`...)
fn etiqueta_numerica(h: &str) -> bool {
    let ult = h.rsplit('.').next().unwrap_or(h);
    let hex = ult.strip_prefix("0x").is_some_and(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_hexdigit()));
    (!ult.is_empty() && ult.bytes().all(|b| b.is_ascii_digit())) || hex
}

/// ¿Apunta a esta máquina o a una red privada? (localhost, 127/8, ::1, 10/8, 172.16/12, 192.168/16, 169.254/16)
fn es_local(h: &str) -> bool {
    if h == "localhost" || h.ends_with(".localhost") || h == "[::1]" {
        return true;
    }
    match ipv4_canonica(h) {
        Some([127, ..]) | Some([10, ..]) | Some([192, 168, ..]) | Some([169, 254, ..]) => true,
        Some([172, b, ..]) => (16..=31).contains(&b),
        _ => false,
    }
}

/// Codifica en porcentaje todo lo que no sea ASCII (lo ya codificado queda igual).
fn codificar(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii() {
            o.push(c);
        } else {
            let mut b = [0u8; 4];
            for x in c.encode_utf8(&mut b).bytes() {
                o.push_str(&format!("%{x:02X}"));
            }
        }
    }
    o
}

fn servidor_ascii_valido(h: &str) -> bool {
    !h.is_empty()
        && h.chars().any(|c| c.is_ascii_alphanumeric())
        && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        && !h.starts_with(['-', '.'])
        && !h.ends_with('-')
        && !h.contains("..")
}

/// Evalúa una URL con la regla estricta: solo `http`/`https`; la autoridad termina en `/`, `?`, `#` o `\`;
/// se rechaza cualquier `\`, un `@` en la autoridad, un `%` en el servidor, controles, caracteres de formato,
/// espacios o un servidor que no sea ASCII `[a-z0-9.-]` (con puerto numérico opcional) o un literal IPv6
/// entre corchetes. Los servidores con letras no latinas se avisan aparte. Un solo camino de código:
/// quien muestra la tarjeta y quien abre el navegador usan este resultado.
pub fn evaluar(url: &str) -> Evaluada {
    if url.chars().count() > MAX_URL || url.contains('\\') || url.chars().any(|c| c.is_whitespace() || c.is_control() || es_formato(c)) {
        return Evaluada::NoEstandar;
    }
    let Some((esquema, resto)) = url.split_once("://") else { return Evaluada::NoEstandar };
    let esquema = esquema.to_ascii_lowercase();
    if esquema != "http" && esquema != "https" {
        return Evaluada::NoEstandar;
    }
    let fin_autoridad = resto.find(['/', '?', '#', '\\']).unwrap_or(resto.len());
    let (autoridad, camino) = resto.split_at(fin_autoridad);
    if autoridad.contains('@') {
        return Evaluada::NoEstandar;
    }
    let (host, puerto) = if let Some(r) = autoridad.strip_prefix('[') {
        let Some(cierre) = r.find(']') else { return Evaluada::NoEstandar };
        let dentro = &r[..cierre];
        if dentro.is_empty() || !dentro.chars().all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.') {
            return Evaluada::NoEstandar;
        }
        let despues = &r[cierre + 1..];
        let puerto = match despues.strip_prefix(':') {
            Some(p) => Some(p),
            None if despues.is_empty() => None,
            None => return Evaluada::NoEstandar,
        };
        (format!("[{}]", dentro.to_ascii_lowercase()), puerto)
    } else {
        let (h, p) = match autoridad.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (autoridad, None),
        };
        if h.contains('%') {
            return Evaluada::NoEstandar;
        }
        if !h.is_ascii() {
            // Solo se avisa si el resto del servidor es razonable: letras, cifras, puntos y guiones.
            if !h.is_empty() && h.chars().all(|c| c.is_alphanumeric() || c == '.' || c == '-') {
                return Evaluada::NoLatino { dominio: h.to_string() };
            }
            return Evaluada::NoEstandar;
        }
        let h = h.to_ascii_lowercase();
        if !servidor_ascii_valido(&h) {
            return Evaluada::NoEstandar;
        }
        // IPv4 disfrazada (un solo número, hex, octal, menos de cuatro partes): solo vale la canónica.
        if etiqueta_numerica(&h) && ipv4_canonica(&h).is_none() {
            return Evaluada::NoEstandar;
        }
        (h, p)
    };
    let puerto_txt = match puerto {
        Some(p) if p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()) => return Evaluada::NoEstandar,
        Some(p) => format!(":{p}"),
        None => String::new(),
    };
    // Lo no ASCII del camino, la consulta y el fragmento se abre (y se enseña) ya codificado.
    let local = es_local(&host);
    Evaluada::Abrible { url: format!("{esquema}://{host}{puerto_txt}{}", codificar(camino)), dominio: host, local }
}

/// La URL a abrir y el dominio a mostrar, solo si la regla estricta la admite.
pub fn validar_url(url: &str) -> Option<UrlAbrir> {
    match evaluar(url) {
        Evaluada::Abrible { url, dominio, local } => Some(UrlAbrir { url, dominio, local }),
        _ => None,
    }
}

fn de_enlace(c: char) -> bool {
    !c.is_whitespace() && !c.is_control() && !"\"<>`".contains(c)
}

fn con_esquema(cs: &[char], i: usize) -> bool {
    let s: String = cs[i..].iter().take(8).collect::<String>().to_ascii_lowercase();
    s.starts_with("http://") || s.starts_with("https://")
}

/// Enlace bajo la columna `col` de una fila (`texto` tiene un carácter por celda). Quita la puntuación
/// final de una frase (`.,;:!?'"`) y los cierres `)`, `]`, `}` que no abren dentro del enlace.
pub fn enlace_en(texto: &str, col: usize) -> Option<Enlace> {
    let cs: Vec<char> = texto.chars().collect();
    if !de_enlace(*cs.get(col)?) {
        return None;
    }
    let mut ini = col;
    while ini > 0 && de_enlace(cs[ini - 1]) {
        ini -= 1;
    }
    let mut fin = col + 1;
    while fin < cs.len() && de_enlace(cs[fin]) {
        fin += 1;
    }
    // El enlace empieza donde está el esquema (lo de antes, un `(` o un `[`, no es suyo).
    let inicio = (ini..=col).find(|&i| con_esquema(&cs, i))?;
    loop {
        let url = &cs[inicio..fin];
        let cuenta = |c: char| url.iter().filter(|&&x| x == c).count();
        let ultimo = *url.last()?;
        let sobra = match ultimo {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' | '_' | '`' | '>' | '\u{bb}' | '\u{201d}' | '\u{2019}' | '\u{2026}' | '\u{3002}' | '\u{ff0c}' | '\u{ff09}' | '\u{3011}' => true,
            ')' => cuenta(')') > cuenta('('),
            ']' => cuenta(']') > cuenta('['),
            '}' => cuenta('}') > cuenta('{'),
            _ => false,
        };
        if !sobra || fin <= inicio {
            break;
        }
        fin -= 1;
    }
    if col >= fin || fin - inicio > MAX_URL {
        return None;
    }
    let url: String = cs[inicio..fin].iter().collect();
    // Lo que no cumple la regla estricta también es un enlace (la tarjeta dice por qué no se abre); solo
    // hace falta que haya algo detrás de `://`.
    if url.split_once("://").is_none_or(|(_, r)| r.is_empty()) {
        return None;
    }
    Some(Enlace { url, inicio, fin })
}

/// Parte `s` en líneas de `ancho` caracteres como mucho; si no cabe en `max_lineas`, la última acaba en
/// puntos suspensivos.
pub fn envolver(s: &str, ancho: usize, max_lineas: usize) -> Vec<String> {
    let cs: Vec<char> = s.chars().collect();
    if cs.is_empty() || ancho == 0 || max_lineas == 0 {
        return Vec::new();
    }
    let mut lineas: Vec<String> = cs.chunks(ancho).take(max_lineas).map(|c| c.iter().collect()).collect();
    if cs.len() > ancho * max_lineas {
        if let Some(u) = lineas.last_mut() {
            let mut t: Vec<char> = u.chars().take(ancho.saturating_sub(1)).collect();
            t.push('\u{2026}');
            *u = t.into_iter().collect();
        }
    }
    lineas
}

#[cfg(test)]
mod tests {
    use super::*;

    fn en(texto: &str, sub: &str) -> Option<Enlace> {
        let byte = texto.find(sub).expect("la subcadena esta en el texto");
        enlace_en(texto, texto[..byte].chars().count())
    }

    #[test]
    fn encuentra_un_enlace_y_quita_la_puntuacion_final() {
        let t = "ver https://example.com/a?b=1&c=2, y mas";
        let e = en(t, "example").unwrap();
        assert_eq!(e.url, "https://example.com/a?b=1&c=2");
        assert_eq!((e.inicio, e.fin), (4, 33));
        for (texto, esperado) in [
            ("mira http://a.com/x.", "http://a.com/x"),
            ("mira http://a.com/x;", "http://a.com/x"),
            ("\"http://a.com/x\"", "http://a.com/x"),
            ("<http://a.com/x>", "http://a.com/x"),
            ("http://a.com/x!?", "http://a.com/x"),
            ("`http://a.com/x`", "http://a.com/x"),
        ] {
            assert_eq!(en(texto, "a.com").unwrap().url, esperado, "{texto}");
        }
    }

    #[test]
    fn el_parentesis_de_cierre_solo_cuenta_si_abre_dentro_del_enlace() {
        assert_eq!(en("(ver https://es.wikipedia.org/wiki/Rust_(lenguaje))", "wikipedia").unwrap().url, "https://es.wikipedia.org/wiki/Rust_(lenguaje)");
        assert_eq!(en("(ver https://a.com/x)", "a.com").unwrap().url, "https://a.com/x");
        assert_eq!(en("https://a.com/x).", "a.com").unwrap().url, "https://a.com/x");
        assert_eq!(en("https://a.com/f(a,b)", "a.com").unwrap().url, "https://a.com/f(a,b)", "una coma dentro no corta");
    }

    #[test]
    fn admite_direcciones_ipv6_y_puertos() {
        assert_eq!(en("http://[::1]:8080/ruta", "::1").unwrap().url, "http://[::1]:8080/ruta");
        assert_eq!(en("abre http://[2001:db8::1]/ ya", "2001").unwrap().url, "http://[2001:db8::1]/");
        assert_eq!(en("http://localhost:3000/", "localhost").unwrap().url, "http://localhost:3000/");
        // Un corchete que no es del host no es parte del enlace.
        assert_eq!(en("[https://a.com/x]", "a.com").unwrap().url, "https://a.com/x");
    }

    #[test]
    fn solo_http_y_https_con_servidor() {
        for no in ["ftp://a.com/x", "javascript:alert(1)", "file:///etc/passwd", "http://", "https:// ", "mailto:a@b.c", "www.example.com", "example.com/x"] {
            assert_eq!(en(no, no.split(['/', ':']).next().unwrap()), None, "{no}");
        }
        assert_eq!(en("HTTPS://EXAMPLE.COM/A", "EXAMPLE").unwrap().url, "HTTPS://EXAMPLE.COM/A", "el esquema no distingue mayusculas");
        // Un espacio termina el enlace.
        assert_eq!(en("http://a b", "a b").unwrap().url, "http://a");
    }

    #[test]
    fn sobre_un_espacio_o_fuera_de_la_fila_no_hay_enlace() {
        assert_eq!(enlace_en("ver https://a.com/x", 1), None);
        assert_eq!(enlace_en("ver https://a.com/x", 99), None);
        assert_eq!(enlace_en("", 0), None);
        // Sobre la puntuacion final que se recorta tampoco.
        assert_eq!(enlace_en("https://a.com/x.", 15), None);
    }

    #[test]
    fn la_columna_cuenta_caracteres_no_bytes() {
        let t = "ñandú https://a.com/á";
        let e = enlace_en(t, 10).unwrap();
        assert_eq!((e.url.as_str(), e.inicio, e.fin), ("https://a.com/á", 6, 21));
    }

    #[test]
    fn un_enlace_enorme_no_se_acepta() {
        let largo = format!("https://a.com/{}", "x".repeat(2100));
        assert_eq!(en(&largo, "a.com"), None);
        let justo = format!("https://a.com/{}", "x".repeat(2048 - "https://a.com/".len()));
        assert!(en(&justo, "a.com").is_some());
    }



    #[test]
    fn la_direccion_se_parte_en_hasta_tres_lineas() {
        let l = envolver("https://staging.aurora.example/pedidos/4821?vista=resumen&t=2f9c", 30, 3);
        assert_eq!(l.len(), 3);
        assert!(l.iter().all(|x| x.chars().count() <= 30), "{l:?}");
        assert_eq!(l.concat(), "https://staging.aurora.example/pedidos/4821?vista=resumen&t=2f9c");
        let corta = envolver("https://a.com", 30, 3);
        assert_eq!(corta, vec!["https://a.com".to_string()]);
        // Si no cabe en tres lineas, la tercera acaba en puntos suspensivos.
        let larga = envolver(&format!("https://a.com/{}", "x".repeat(300)), 30, 3);
        assert_eq!(larga.len(), 3);
        assert!(larga[2].ends_with('\u{2026}') && larga[2].chars().count() <= 30, "{larga:?}");
        assert!(envolver("", 30, 3).is_empty());
    }

    fn abrible(u: &str) -> Option<(String, String)> {
        match evaluar(u) {
            Evaluada::Abrible { url, dominio, .. } => Some((url, dominio)),
            _ => None,
        }
    }

    #[test]
    fn la_regla_estricta_rechaza_lo_que_el_navegador_y_la_tarjeta_leerian_distinto() {
        for malo in [
            "https://evil.com\\@google.com/",
            "https://a.com/,/root,C:\\x",
            "https://a.com/a\\b",
            "http://a@b",
            "https://usuario:clave@host.example/",
            "https://%65vil.com/",
            "https://a.com\u{202e}.evil/",
            "https://a.com/\u{200b}x",
            "https://a.com/\u{feff}",
            "https://a.com/\u{ad}",
            "https://a.com/ x",
            "https://a.com/\u{7}",
            "https://a.com/\n",
        ] {
            assert_eq!(evaluar(malo), Evaluada::NoEstandar, "{malo:?}");
            assert!(abrible(malo).is_none() && validar_url(malo).is_none(), "{malo:?}");
        }
    }

    #[test]
    fn dominios_no_ascii_se_avisan_y_no_se_abren() {
        for idn in ["https://exämple.com/", "https://пример.рф/x", "http://日本.jp"] {
            assert!(matches!(evaluar(idn), Evaluada::NoLatino { .. }), "{idn}");
            assert!(validar_url(idn).is_none());
        }
        if let Evaluada::NoLatino { dominio } = evaluar("https://exämple.com/") {
            assert_eq!(dominio, "exämple.com");
        }
    }

    #[test]
    fn solo_servidor_ascii_con_puerto_numerico_o_ipv6() {
        for ok in ["https://example.com/", "http://a-b.c9.example:8080/x?y=1#z", "http://[::1]:8080/", "http://[2001:db8::1]/", "http://localhost"] {
            assert!(abrible(ok).is_some(), "{ok}");
        }
        for mal in ["https://a_b.com/", "https://a.com:80a/", "https://a.com:/", "https://a.com:123456/", "https://-.com/", "http://[::1/", "http://[zz]/", "https://./", "https://a b.com/", "https://:80/"] {
            assert!(abrible(mal).is_none(), "{mal}");
        }
    }

    #[test]
    fn lo_que_se_muestra_es_exactamente_lo_que_se_abre_y_va_normalizado() {
        let (url, dominio) = abrible("HTTPS://EXAMPLE.Com:443/Ruta?Q=1#F").unwrap();
        assert_eq!(url, "https://example.com:443/Ruta?Q=1#F", "esquema y servidor en minusculas; el resto, tal cual");
        assert_eq!(dominio, "example.com");
        let (url, dominio) = abrible("http://[::1]:8080/x").unwrap();
        assert_eq!((url.as_str(), dominio.as_str()), ("http://[::1]:8080/x", "[::1]"));
        // El dominio sale de la misma autoridad que el navegador usaria: la barra, `?` o `#` la terminan.
        assert_eq!(abrible("https://a.com?x=@b.com").unwrap().1, "a.com");
        assert_eq!(abrible("https://a.com#@b.com").unwrap().1, "a.com");
        // Lo normalizado vuelve a evaluarse igual (idempotente).
        assert_eq!(abrible(&url), Some((url.clone(), dominio)));
    }

    #[test]
    fn enlace_en_encuentra_tambien_los_no_estandar_para_poder_decirlo() {
        let e = en("ver https://evil.com\\@google.com/ ya", "evil").unwrap();
        assert_eq!(e.url, "https://evil.com\\@google.com/");
        assert_eq!(evaluar(&e.url), Evaluada::NoEstandar);
        assert!(en("http://", "http").is_none(), "sin servidor no hay enlace");
    }

    #[test]
    fn ipv4_disfrazada_se_rechaza_y_solo_vale_la_canonica() {
        for malo in ["http://2130706433/", "http://0x7f.1/", "http://0177.0.0.1/", "http://0x7f000001/", "http://127.1/", "http://1.2.3/", "http://1.2.3.4.5/", "http://256.1.1.1/", "http://01.2.3.4/", "http://1.2.3.04/", "http://example.0x10/", "http://a.123/", "http://10.0.0.0x1/"] {
            assert_eq!(evaluar(malo), Evaluada::NoEstandar, "{malo}");
        }
        for ok in ["http://127.0.0.1/", "http://8.8.8.8:80/x", "http://0.0.0.0/", "http://255.255.255.255/", "http://a1.example/", "http://1password.com/", "http://123abc.com/"] {
            assert!(abrible(ok).is_some(), "{ok}");
        }
    }

    #[test]
    fn los_destinos_locales_llevan_la_nota_de_direccion_local() {
        let local = |u: &str| match evaluar(u) {
            Evaluada::Abrible { local, .. } => local,
            otro => panic!("{u}: {otro:?}"),
        };
        for l in ["http://localhost/", "http://LOCALHOST:3000/x", "http://api.localhost/", "http://127.0.0.1/", "http://127.200.3.4/", "http://[::1]:8080/", "http://10.1.2.3/", "http://172.16.0.1/", "http://172.31.255.255/", "http://192.168.1.1/", "http://169.254.169.254/"] {
            assert!(local(l), "{l}");
        }
        for fuera in ["http://example.com/", "http://172.15.0.1/", "http://172.32.0.1/", "http://192.169.0.1/", "http://8.8.8.8/", "http://11.0.0.1/", "http://localhost.example.com/", "http://[2001:db8::1]/"] {
            assert!(!local(fuera), "{fuera}");
        }
    }

    #[test]
    fn los_blancos_invisibles_que_no_son_cf_se_rechazan_en_cualquier_parte() {
        for c in ['\u{3164}', '\u{115f}', '\u{1160}', '\u{ffa0}', '\u{2800}', '\u{34f}', '\u{180b}', '\u{180c}', '\u{180d}', '\u{180e}', '\u{180f}', '\u{fe00}', '\u{fe0f}', '\u{fff0}', '\u{fff9}', '\u{ffff}'] {
            for u in [format!("https://a.com/{c}x"), format!("https://a.com/x?q={c}"), format!("https://a.com/x#{c}"), format!("https://a{c}.com/")] {
                assert_eq!(evaluar(&u), Evaluada::NoEstandar, "U+{:04X} en {u:?}", c as u32);
            }
        }
    }

    #[test]
    fn los_bidi_en_el_camino_la_consulta_y_el_fragmento_se_rechazan() {
        for c in ['\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}', '\u{200e}', '\u{200f}'] {
            for u in [format!("https://a.com/{c}x"), format!("https://a.com/x/{c}"), format!("https://a.com/?q={c}1"), format!("https://a.com/#{c}")] {
                assert_eq!(evaluar(&u), Evaluada::NoEstandar, "U+{:04X} en {u:?}", c as u32);
            }
        }
    }

    #[test]
    fn lo_no_ascii_del_camino_se_muestra_y_se_abre_ya_codificado() {
        let (url, _) = abrible("https://a.com/\u{f1}and\u{fa}?q=\u{e9}#\u{fc}").unwrap();
        assert_eq!(url, "https://a.com/%C3%B1and%C3%BA?q=%C3%A9#%C3%BC");
        let (url, _) = abrible("https://a.com/\u{65e5}\u{672c}").unwrap();
        assert_eq!(url, "https://a.com/%E6%97%A5%E6%9C%AC");
        // Un emoji (4 bytes) tambien; y lo ya codificado no se vuelve a codificar.
        assert_eq!(abrible("https://a.com/\u{1f600}").unwrap().0, "https://a.com/%F0%9F%98%80");
        assert_eq!(abrible("https://a.com/%C3%B1").unwrap().0, "https://a.com/%C3%B1");
        // Idempotente: la forma codificada vuelve a evaluarse igual.
        let (u, d) = abrible("https://a.com/\u{f1}").unwrap();
        assert_eq!(abrible(&u), Some((u.clone(), d)));
        assert!(u.is_ascii());
    }

    #[test]
    fn el_final_no_incluye_la_puntuacion_ni_el_formato_de_cierre() {
        for (texto, esperado) in [
            ("**https://a.com/x**", "https://a.com/x"),
            ("__https://a.com/x__", "https://a.com/x"),
            ("`https://a.com/x`", "https://a.com/x"),
            ("\u{ab}https://a.com/x\u{bb}", "https://a.com/x"),
            ("\u{201c}https://a.com/x\u{201d}", "https://a.com/x"),
            ("\u{2018}https://a.com/x\u{2019}", "https://a.com/x"),
            ("ver https://a.com/x\u{2026}", "https://a.com/x"),
            ("https://a.com/x\u{3002}", "https://a.com/x"),
            ("https://a.com/x\u{ff0c}y", "https://a.com/x\u{ff0c}y"),
            ("\u{ff08}https://a.com/x\u{ff09}", "https://a.com/x"),
            ("\u{3010}https://a.com/x\u{3011}", "https://a.com/x"),
            ("<https://a.com/x>", "https://a.com/x"),
            ("**https://a.com/x**.", "https://a.com/x"),
        ] {
            assert_eq!(en(texto, "a.com").map(|e| e.url).as_deref(), Some(esperado), "{texto}");
        }
        // La coma fullwidth FINAL se recorta.
        assert_eq!(en("https://a.com/x\u{ff0c}", "a.com").unwrap().url, "https://a.com/x");
    }
}

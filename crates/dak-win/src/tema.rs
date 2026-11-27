//! Temas de color de la ventana. Cada tema es una `Paleta` (los tokens del diseño, direccion A,
//! mas los 16 colores ANSI y los de la terminal). El tema activo es
//! global: `p()` lo devuelve sin pasar nada por los argumentos, y
//! cambiarlo (`fijar`) afecta al siguiente pintado de toda la ventana. Las medidas (tamaños,
//! fuentes) no cambian con el tema y siguen siendo constantes.
//!
//! Fuera de este archivo no debe haber ningún literal de color (lo vigila la prueba
//! `ningun_color_literal_fuera_de_tema`).
#![allow(dead_code)]

use std::sync::atomic::{AtomicUsize, Ordering};

/// Colores de un tema como `0xRRGGBB`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paleta {
    /// Tema de fondo claro (elige también el tema de resaltado de código).
    pub claro: bool,
    pub fondo_barras: u32,
    pub fondo_ventana: u32,
    pub fondo_term: u32,
    pub superficie: u32,
    pub superficie_2: u32,
    pub borde: u32,
    pub borde_fuerte: u32,
    pub texto_term: u32,
    pub texto_ui: u32,
    pub texto_2: u32,
    pub texto_3: u32,
    pub acento: u32,
    /// Color del cursor de la terminal.
    pub cursor: u32,
    pub necesita: u32,
    pub trabajando: u32,
    pub quieta: u32,
    pub urgente: u32,
    pub correcto: u32,
    /// Variantes de los cuatro colores de estado para TEXTO (AA 4,5:1 sobre las superficies): en los
    /// temas oscuros valen lo mismo que el base; en los claros se oscurecen. Los rellenos (puntos,
    /// hilos, barras) siguen con el color base.
    pub necesita_t: u32,
    pub trabajando_t: u32,
    pub urgente_t: u32,
    pub correcto_t: u32,
    /// Texto sobre un fondo `necesita` (p. ej. el botón «Levantar»).
    pub texto_sobre_necesita: u32,
    /// Etiquetas de modelo (Opus, Sonnet, Haiku y el resto, p. ej. Fable): texto pequeño con tono propio.
    pub modelo_opus: u32,
    pub modelo_sonnet: u32,
    pub modelo_haiku: u32,
    pub modelo_otro: u32,
    /// Color del logotipo oficial de Claude (el relleno de `recursos/claude.svg`): el mismo en
    /// todos los temas, porque es un logotipo ajeno y no un color de tema.
    #[cfg(feature = "icono-claude")]
    pub logo_claude: u32,
    /// 16 colores ANSI: 8 normales y 8 brillantes.
    pub ansi: [u32; 16],
}

/// `0xRRGGBB` con alfa (`0xRRGGBBAA`), el formato de `gpui::rgba`.
pub const fn con_alfa(rgb: u32, alfa: u8) -> u32 {
    (rgb << 8) | alfa as u32
}

impl Paleta {
    /// `--acento-suave` del diseño (14 %), para los realces de la interfaz.
    pub const fn acento_suave(&self) -> u32 {
        con_alfa(self.acento, 0x24)
    }
    /// Selección con el ratón: el acento, un poco más firme para que se lea sobre el fondo del terminal.
    pub const fn acento_seleccion(&self) -> u32 {
        con_alfa(self.acento, 0x55)
    }
    /// Coincidencia actual de la búsqueda (las demás usan `acento_suave`).
    pub const fn acento_coincidencia(&self) -> u32 {
        con_alfa(self.acento, 0x73)
    }
    /// Borde de un bloque cuyo comando salió mal (urgente al 35 %).
    pub const fn bloque_borde_mal(&self) -> u32 {
        con_alfa(self.urgente, 0x59)
    }
}

/// Un tema del catálogo.
#[derive(Debug, Clone, Copy)]
pub struct Tema {
    pub id: &'static str,
    pub nombre: &'static str,
    pub paleta: Paleta,
}

/// Dak noche: los valores del diseño, exactos.
const DAK: Paleta = Paleta {
    claro: false,
    fondo_barras: 0x0a0b0e,
    fondo_ventana: 0x0e1013,
    fondo_term: 0x0c0d10,
    superficie: 0x15181e,
    superficie_2: 0x1c2028,
    borde: 0x22262e,
    borde_fuerte: 0x303642,
    texto_term: 0xe9ebf0,
    texto_ui: 0xe7e9ee,
    texto_2: 0x98a0af,
    texto_3: 0x8791a1,
    acento: 0xa58bff,
    cursor: 0xa58bff,
    necesita: 0xf5b84a,
    trabajando: 0x5ab0ff,
    quieta: 0x7b8392,
    urgente: 0xff6b6b,
    correcto: 0x5fd39a,
    necesita_t: 0xf5b84a,
    trabajando_t: 0x5ab0ff,
    urgente_t: 0xff6b6b,
    correcto_t: 0x5fd39a,
    texto_sobre_necesita: 0x1a1204,
    modelo_opus: 0xc7b5ff,
    modelo_sonnet: 0x7fd6e6,
    modelo_haiku: 0x8fe0b4,
    modelo_otro: 0xe6a6d0,
    #[cfg(feature = "icono-claude")]
    logo_claude: 0xd97757,
    // El diseño no define ANSI: se derivan de sus tokens (rojo = urgente, verde = correcto,
    // amarillo = necesita, azul = trabajando, magenta = acento).
    ansi: [
        0x1c2028, 0xff6b6b, 0x5fd39a, 0xf5b84a, 0x5ab0ff, 0xa58bff, 0x56d4dd, 0xc9ced8, // normales
        0x667080, 0xff8f8f, 0x86e3b5, 0xf8cb7d, 0x85c4ff, 0xbfaaff, 0x86e2e9, 0xffffff, // brillantes
    ],
};

/// Dak claro: diseño propio de Dak. Mismo acento violeta, oscurecido para contraste sobre claro.
const DAK_CLARO: Paleta = Paleta {
    claro: true,
    fondo_barras: 0xeceef2,
    fondo_ventana: 0xf6f7f9,
    fondo_term: 0xffffff,
    superficie: 0xeef0f4,
    superficie_2: 0xe4e7ec,
    borde: 0xd5d9e0,
    borde_fuerte: 0xb9c0cc,
    texto_term: 0x1d2129,
    texto_ui: 0x1d2129,
    texto_2: 0x4a5160,
    texto_3: 0x5a6475,
    acento: 0x6d4fe0,
    cursor: 0x6d4fe0,
    necesita: 0xa85f00,
    trabajando: 0x1a6fd1,
    quieta: 0x7b8392,
    urgente: 0xd1303a,
    correcto: 0x1b8a57,
    necesita_t: 0x8f5000,
    trabajando_t: 0x1560bd,
    urgente_t: 0xb8232d,
    correcto_t: 0x12704a,
    texto_sobre_necesita: 0xffffff,
    modelo_opus: 0x5b3fc4,
    modelo_sonnet: 0x0b7285,
    modelo_haiku: 0x1a7f4b,
    modelo_otro: 0xa03a7f,
    #[cfg(feature = "icono-claude")]
    logo_claude: 0xd97757,
    ansi: [
        0x1d2129, 0xc4262e, 0x1a7f4b, 0x9a6700, 0x1f5fbf, 0x7a4ad8, 0x0b7285, 0x5c6370, // normales
        0x4a5160, 0xd6333b, 0x2a9d62, 0xb07d00, 0x2f7bd9, 0x9a6bf0, 0x1491a8, 0x8a92a3, // brillantes
    ],
};

/// Nord. Procedencia: https://www.nordtheme.com (Arctic Ice Studio / Sven Greb), licencia MIT.
/// ANSI, fondo y texto son los oficiales (nord0 a nord15); las superficies intermedias, el texto
/// atenuado y los fondos de barras se derivan de ellos.
const NORD: Paleta = Paleta {
    claro: false,
    fondo_barras: 0x272c36,
    fondo_ventana: 0x2b303b,
    fondo_term: 0x2e3440,   // nord0
    superficie: 0x3b4252,   // nord1
    superficie_2: 0x434c5e, // nord2
    borde: 0x434c5e,
    borde_fuerte: 0x4c566a, // nord3
    texto_term: 0xd8dee9,   // nord4
    texto_ui: 0xe5e9f0,     // nord5
    texto_2: 0xb5bdcb,
    texto_3: 0xb7bdcb,
    acento: 0x88c0d0, // nord8
    cursor: 0xd8dee9,
    necesita: 0xebcb8b,   // nord13
    trabajando: 0x81a1c1, // nord9
    quieta: 0x616e88,
    urgente: 0xc7767d,  // nord11 aclarado (contraste sobre superficies)
    correcto: 0xa3be8c, // nord14
    necesita_t: 0xebcb8b,
    trabajando_t: 0xa9bfd5,
    urgente_t: 0xdfb1b5,
    correcto_t: 0xacc498,
    texto_sobre_necesita: 0x2e3440,
    modelo_opus: 0xb48ead,
    modelo_sonnet: 0x88c0d0,
    modelo_haiku: 0xa3be8c,
    modelo_otro: 0xd08770,
    #[cfg(feature = "icono-claude")]
    logo_claude: 0xd97757,
    ansi: [
        0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0, // normales
        0x4c566a, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x8fbcbb, 0xeceff4, // brillantes
    ],
};

/// Gruvbox oscuro. Procedencia: https://github.com/morhetz/gruvbox (Pavel Pertsev), licencia MIT.
/// Colores oficiales de la variante dark (bg0_h, bg0, bg1... fg, gray, brillantes y neutros);
/// los tokens de Dak se asignan por significado.
const GRUVBOX: Paleta = Paleta {
    claro: false,
    fondo_barras: 0x1d2021, // bg0_h
    fondo_ventana: 0x1d2021,
    fondo_term: 0x282828,   // bg0
    superficie: 0x32302f,   // bg0_s
    superficie_2: 0x3c3836, // bg1
    borde: 0x504945,        // bg2
    borde_fuerte: 0x665c54, // bg3
    texto_term: 0xebdbb2,   // fg1
    texto_ui: 0xebdbb2,
    texto_2: 0xaea08d, // fg4 aclarado (contraste sobre bg1)
    texto_3: 0xaca195, // gray
    acento: 0xd3869b,  // bright purple
    cursor: 0xebdbb2,
    necesita: 0xfabd2f,   // bright yellow
    trabajando: 0x83a598, // bright blue
    quieta: 0x7c6f64,     // bg4
    urgente: 0xfb4934,    // bright red
    correcto: 0xb8bb26,   // bright green
    necesita_t: 0xfabd2f,
    trabajando_t: 0x89aa9d,
    urgente_t: 0xfc7c6d,
    correcto_t: 0xb8bb26,
    texto_sobre_necesita: 0x282828,
    modelo_opus: 0xd3869b,
    modelo_sonnet: 0x8ec07c,
    modelo_haiku: 0xb8bb26,
    modelo_otro: 0xfe8019,
    #[cfg(feature = "icono-claude")]
    logo_claude: 0xd97757,
    ansi: [
        0x282828, 0xd13831, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984, // normales
        0x928374, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2, // brillantes
    ],
};

/// Catppuccin Mocha. Procedencia: https://github.com/catppuccin/catppuccin (Catppuccin Org),
/// licencia MIT. Colores oficiales de Mocha (crust, mantle, base, surface0-2, overlay, text...); las
/// superficies intermedias se derivan. ANSI según el esquema de terminal oficial.
const CATPPUCCIN: Paleta = Paleta {
    claro: false,
    fondo_barras: 0x11111b, // crust
    fondo_ventana: 0x181825, // mantle
    fondo_term: 0x1e1e2e,   // base
    superficie: 0x2a2b3c,
    superficie_2: 0x313244, // surface0
    borde: 0x45475a,        // surface1
    borde_fuerte: 0x585b70, // surface2
    texto_term: 0xcdd6f4,   // text
    texto_ui: 0xcdd6f4,
    texto_2: 0xa6adc8, // subtext0
    texto_3: 0x979baf, // overlay1
    acento: 0xcba6f7,  // mauve
    cursor: 0xf5e0dc,  // rosewater
    necesita: 0xf9e2af,   // yellow
    trabajando: 0x89b4fa, // blue
    quieta: 0x6c7086,     // overlay0
    urgente: 0xf38ba8,    // red
    correcto: 0xa6e3a1,   // green
    necesita_t: 0xf9e2af,
    trabajando_t: 0x89b4fa,
    urgente_t: 0xf38ba8,
    correcto_t: 0xa6e3a1,
    texto_sobre_necesita: 0x11111b,
    modelo_opus: 0xcba6f7,
    modelo_sonnet: 0x74c7ec,
    modelo_haiku: 0xa6e3a1,
    modelo_otro: 0xfab387,
    #[cfg(feature = "icono-claude")]
    logo_claude: 0xd97757,
    ansi: [
        0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xbac2de, // normales
        0x585b70, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xa6adc8, // brillantes
    ],
};

/// Solarized claro. Procedencia: https://ethanschoonover.com/solarized (Ethan Schoonover),
/// licencia MIT. Fondos (base3, base2) y matices base son los oficiales. Decisiones de Dak para
/// llegar a los contrastes que verifica la prueba (4,5:1 texto, 3:1 estados y ANSI): el texto, los
/// estados y varios ANSI son los oficiales algo oscurecidos; `necesita` es un amarillo más oscuro
/// con texto claro encima; ANSI 7 y 15 (blanco) se oscurecen para que se lean sobre el fondo claro.
const SOLARIZED_CLARO: Paleta = Paleta {
    claro: true,
    fondo_barras: 0xeee8d5, // base2
    fondo_ventana: 0xf5eedb,
    fondo_term: 0xfdf6e3, // base3
    superficie: 0xf5eedb,
    superficie_2: 0xeee8d5, // base2
    borde: 0xdcd5be,
    borde_fuerte: 0xc5bea8,
    texto_term: 0x44595f, // base01 oscurecido
    texto_ui: 0x44595f,
    texto_2: 0x586b72, // base00 oscurecido
    texto_3: 0x5d696a, // base0 oscurecido
    acento: 0x6c71c4,  // violet
    cursor: 0x586e75,
    necesita: 0x8f6a00,   // yellow oscurecido (texto claro encima)
    trabajando: 0x268ad0, // blue
    quieta: 0x93a1a1,     // base1
    urgente: 0xdc322f,    // red
    correcto: 0x7a8d00,   // green oscurecido
    necesita_t: 0x846200,
    trabajando_t: 0x1e6ca2,
    urgente_t: 0xc42c2a,
    correcto_t: 0x5f6e00,
    texto_sobre_necesita: 0xfdf6e3, // base3
    modelo_opus: 0x5f64b8,
    modelo_sonnet: 0x1d7d8c,
    modelo_haiku: 0x667600,
    modelo_otro: 0xb5446e,
    #[cfg(feature = "icono-claude")]
    logo_claude: 0xd97757,
    ansi: [
        0x073642, 0xdc322f, 0x849700, 0xb38800, 0x268bd2, 0xd33682, 0x299e95, 0x657b83, // normales
        0x002b36, 0xcb4b16, 0x586e75, 0x657b83, 0x809193, 0x6c71c4, 0x849191, 0x586e75, // brillantes
    ],
};

static TEMAS: [Tema; 6] = [
    Tema { id: "dak", nombre: "Dak noche", paleta: DAK },
    Tema { id: "dak-claro", nombre: "Dak claro", paleta: DAK_CLARO },
    Tema { id: "nord", nombre: "Nord", paleta: NORD },
    Tema { id: "gruvbox", nombre: "Gruvbox oscuro", paleta: GRUVBOX },
    Tema { id: "catppuccin", nombre: "Catppuccin Mocha", paleta: CATPPUCCIN },
    Tema { id: "solarized-claro", nombre: "Solarized claro", paleta: SOLARIZED_CLARO },
];

/// Catálogo de temas incluidos, en el orden en que se enseñan.
pub fn temas() -> &'static [Tema] {
    &TEMAS
}

/// Posición del tema `id` en el catálogo; un id desconocido cae en `dak` (la 0).
pub fn indice_de(id: &str) -> usize {
    TEMAS.iter().position(|t| t.id == id).unwrap_or(0)
}

/// El tema `id`; un id desconocido da `dak`.
pub fn por_id(id: &str) -> &'static Tema {
    &TEMAS[indice_de(id)]
}

/// Índice del tema activo. Un entero atómico: se lee en cada pintado sin bloqueos ni asignaciones.
static ACTIVO: AtomicUsize = AtomicUsize::new(0);

/// Posición del tema activo en el catálogo.
pub fn indice_activo() -> usize {
    ACTIVO.load(Ordering::Relaxed).min(TEMAS.len() - 1)
}

/// El tema activo.
pub fn activo() -> &'static Tema {
    &TEMAS[ACTIVO.load(Ordering::Relaxed).min(TEMAS.len() - 1)]
}

/// La paleta del tema activo: lo que leen todos los módulos de pintado.
pub fn p() -> &'static Paleta {
    &activo().paleta
}

/// Activa el tema `id` (desconocido = `dak`).
pub fn fijar(id: &str) {
    fijar_indice(indice_de(id));
}

/// Activa el tema de la posición `i` del catálogo (fuera de rango = el último).
pub fn fijar_indice(i: usize) {
    ACTIVO.store(i.min(TEMAS.len() - 1), Ordering::Relaxed);
}

/// Terminal: JetBrains Mono 13 px, interlínea 20 px (celda de 7,8 x 20 px).
pub const FUENTE_TERM: &str = "JetBrains Mono";
pub const TAM_FUENTE: f32 = 13.0;
pub const INTERLINEA: f32 = 20.0;
/// Relleno de la terminal: 16 px arriba y abajo, 18 px a los lados (`padding:16px 18px`).
/// Altura de la cabecera de cada panel y opacidad del panel sin foco (diseño).
pub const CABECERA_PANEL: f32 = 30.0;
pub const OPACIDAD_SIN_FOCO: f32 = 0.78;
/// Barra de pestañas (40 px), pestaña (32 px, minimo 170 px), boton de pestaña nueva (30 px).
pub const BARRA_PESTANAS: f32 = 42.0;
pub const PESTANA_ALTO: f32 = 34.0;
pub const PESTANA_MIN_ANCHO: f32 = 158.0;
pub const BOTON_NUEVA: f32 = 30.0;
/// Barra lateral de proyectos (264 px), franja de sesión (52 px) y barra de estado (26 px).
pub const LATERAL_ANCHO: f32 = 272.0;
/// Panel de flujo de la sesión (derecha, plegable).
pub const FLUJO_ANCHO: f32 = 320.0;
pub const FRANJA_ALTO: f32 = 56.0;
pub const BARRA_ESTADO: f32 = 26.0;
/// Fuente de la interfaz: Geist, incluida en el binario.
pub const FUENTE_UI: &str = "Geist";
/// Sombra de las tarjetas flotantes (negro al 60 %, igual en todos los temas), como RGBA.
pub const SOMBRA: u32 = 0x00000099;
pub const RELLENO_V: f32 = 16.0;
pub const RELLENO_H: f32 = 18.0;
/// Bloques por comando (diseño: `.bloque`, `.bc`, `.mal`): borde de 1 px, radio de 8 px, 12 px de
/// relleno en la cabecera, de los que 8 caen en el relleno de la terminal (el marco sobresale de la
/// rejilla). El borde rojo de un bloque fallido es `Paleta::bloque_borde_mal`.
pub const BLOQUE_RADIO: f32 = 8.0;
pub const BLOQUE_SALIENTE: f32 = 8.0;
pub const BLOQUE_RELLENO: f32 = 12.0;
pub const BLOQUE_TAM_META: f32 = 11.5;
/// Ventana de 1600 x 1000.
pub const VENTANA_ANCHO: f32 = 1600.0;
pub const VENTANA_ALTO: f32 = 1000.0;

#[cfg(test)]
mod tests {
    use super::*;

    /// Tokens del diseño (`--nombre`) del tema noche, con su valor exacto.
    const NOCHE: &[(&str, u32)] = &[
        ("pag", 0x050607),
        ("bar", 0x0a0b0e),
        ("win", 0x0e1013),
        ("term", 0x0c0d10),
        ("sup", 0x15181e),
        ("sup2", 0x1c2028),
        ("b", 0x22262e),
        ("bf", 0x303642),
        ("t", 0xe7e9ee),
        ("t2", 0x98a0af),
        ("t3", 0x8791a1),
        ("ac", 0xa58bff),
        ("nec", 0xf5b84a),
        ("trab", 0x5ab0ff),
        ("qui", 0x7b8392),
        ("urg", 0xff6b6b),
        ("ok", 0x5fd39a),
        ("sobre-nec", 0x1a1204),
        ("nec-t", 0xf5b84a),
        ("trab-t", 0x5ab0ff),
        ("urg-t", 0xff6b6b),
        ("ok-t", 0x5fd39a),
        ("m-opus", 0xc7b5ff),
        ("m-son", 0x7fd6e6),
        ("m-hai", 0x8fe0b4),
        ("m-otro", 0xe6a6d0),
        ("tt", 0xe9ebf0),
    ];

    /// Tokens del diseño (`--nombre`) del tema claro, con su valor exacto.
    const CLARO: &[(&str, u32)] = &[
        ("pag", 0xdfe2e8),
        ("bar", 0xeceef2),
        ("win", 0xf6f7f9),
        ("term", 0xffffff),
        ("sup", 0xeef0f4),
        ("sup2", 0xe4e7ec),
        ("b", 0xd5d9e0),
        ("bf", 0xb9c0cc),
        ("t", 0x1d2129),
        ("t2", 0x4a5160),
        ("t3", 0x5a6475),
        ("ac", 0x6d4fe0),
        ("nec", 0xa85f00),
        ("trab", 0x1a6fd1),
        ("qui", 0x7b8392),
        ("urg", 0xd1303a),
        ("ok", 0x1b8a57),
        ("sobre-nec", 0xffffff),
        ("nec-t", 0x8f5000),
        ("trab-t", 0x1560bd),
        ("urg-t", 0xb8232d),
        ("ok-t", 0x12704a),
        ("m-opus", 0x5b3fc4),
        ("m-son", 0x0b7285),
        ("m-hai", 0x1a7f4b),
        ("m-otro", 0xa03a7f),
        ("tt", 0x1d2129),
    ];

    /// Valor (`0xRRGGBB`) de un token del tema claro.
    fn css_en(claro: bool, nombre: &str) -> u32 {
        let t = if claro { CLARO } else { NOCHE };
        t.iter().find(|(k, _)| *k == nombre).unwrap_or_else(|| panic!("el diseño no define --{nombre}")).1
    }

    /// Valor de un token del tema noche.
    fn css(nombre: &str) -> u32 {
        css_en(false, nombre)
    }

    #[test]
    fn dak_claro_es_el_diseno() {
        let d = &por_id("dak-claro").paleta;
        let tabla: [(&str, u32); 8] = [
            ("t3", d.texto_3),
            ("nec", d.necesita),
            ("trab", d.trabajando),
            ("urg", d.urgente),
            ("nec-t", d.necesita_t),
            ("trab-t", d.trabajando_t),
            ("urg-t", d.urgente_t),
            ("ok-t", d.correcto_t),
        ];
        for (nombre, valor) in tabla {
            assert_eq!(valor, css_en(true, nombre), "claro --{nombre}");
        }
    }

    #[cfg(feature = "icono-claude")]
    #[test]
    fn el_color_del_logotipo_de_claude_es_el_del_svg_oficial() {
        // El simbolo oficial (recursos/claude.svg) lleva su color propio en el relleno; la interfaz lo
        // pinta con ese mismo tono en todos los temas (es un logotipo ajeno, no un color de tema).
        let svg = include_str!("../recursos/claude.svg").to_ascii_lowercase();
        let i = svg.find("fill=\"#").expect("el svg oficial lleva relleno") + 7;
        let logo = u32::from_str_radix(&svg[i..i + 6], 16).unwrap();
        for t in temas() {
            assert_eq!(t.paleta.logo_claude, logo, "{}", t.id);
        }
    }

    #[test]
    fn el_texto_de_estado_pasa_aa_en_todos_los_temas() {
        let mut fallos = Vec::new();
        for t in temas() {
            let p = &t.paleta;
            let fondos = [("fondo_ventana", p.fondo_ventana), ("fondo_barras", p.fondo_barras), ("superficie", p.superficie), ("superficie_2", p.superficie_2), ("fondo_term", p.fondo_term)];
            let textos = [("texto_3", p.texto_3), ("necesita_t", p.necesita_t), ("trabajando_t", p.trabajando_t), ("urgente_t", p.urgente_t), ("correcto_t", p.correcto_t)];
            for (nf, f) in fondos {
                for (nt, c) in textos {
                    let r = contraste(c, f);
                    if r < 4.5 {
                        fallos.push(format!("{}: {nt} sobre {nf} {r:.2}:1 < 4.5:1", t.id));
                    }
                }
            }
        }
        assert!(fallos.is_empty(), "contraste insuficiente:\n{}", fallos.join("\n"));
    }

    #[test]
    fn en_dak_noche_el_texto_de_estado_es_el_color_base() {
        let p = &por_id("dak").paleta;
        assert_eq!((p.necesita_t, p.trabajando_t, p.urgente_t, p.correcto_t), (p.necesita, p.trabajando, p.urgente, p.correcto));
    }

    #[test]
    fn dak_es_el_diseno() {
        let d = &por_id("dak").paleta;
        let tabla: [(&str, u32); 21] = [
            ("bar", d.fondo_barras),
            ("win", d.fondo_ventana),
            ("term", d.fondo_term),
            ("sup", d.superficie),
            ("sup2", d.superficie_2),
            ("b", d.borde),
            ("bf", d.borde_fuerte),
            ("tt", d.texto_term),
            ("t", d.texto_ui),
            ("t2", d.texto_2),
            ("t3", d.texto_3),
            ("ac", d.acento),
            ("nec", d.necesita),
            ("trab", d.trabajando),
            ("qui", d.quieta),
            ("urg", d.urgente),
            ("ok", d.correcto),
            ("nec-t", d.necesita_t),
            ("trab-t", d.trabajando_t),
            ("urg-t", d.urgente_t),
            ("ok-t", d.correcto_t),
        ];
        for (nombre, valor) in tabla {
            assert_eq!(valor, css(nombre), "--{nombre}");
        }
        // Los cinco que fija la tarea, con su hex literal.
        assert_eq!(d.fondo_term, 0x0c0d10);
        assert_eq!(d.acento, 0xa58bff);
        assert_eq!(d.necesita, 0xf5b84a);
        assert_eq!(d.trabajando, 0x5ab0ff);
        assert_eq!(d.urgente, 0xff6b6b);
        // Derivados que antes eran constantes sueltas.
        assert_eq!(d.acento_suave(), 0xa58bff24);
        assert_eq!(d.acento_seleccion(), 0xa58bff55);
        assert_eq!(d.acento_coincidencia(), 0xa58bff73);
        assert_eq!(d.bloque_borde_mal(), 0xff6b6b59);
        assert_eq!(d.texto_sobre_necesita, 0x1a1204);
    }

    #[test]
    fn el_catalogo_tiene_los_seis_temas_en_orden() {
        let ids: Vec<&str> = temas().iter().map(|t| t.id).collect();
        assert_eq!(ids, ["dak", "dak-claro", "nord", "gruvbox", "catppuccin", "solarized-claro"]);
        let nombres: Vec<&str> = temas().iter().map(|t| t.nombre).collect();
        assert_eq!(nombres, ["Dak noche", "Dak claro", "Nord", "Gruvbox oscuro", "Catppuccin Mocha", "Solarized claro"]);
        assert_eq!(temas().iter().filter(|t| t.paleta.claro).count(), 2);
    }

    #[test]
    fn ids_unicos() {
        let mut ids: Vec<&str> = temas().iter().map(|t| t.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), temas().len());
    }

    #[test]
    fn id_desconocido_cae_en_dak() {
        assert_eq!(por_id("no-existe").id, "dak");
        assert_eq!(por_id("").id, "dak");
        assert_eq!(por_id("nord").id, "nord");
        assert_eq!(indice_de("gruvbox"), 3);
        assert_eq!(indice_de("zzz"), 0);
    }

    /// Luminancia relativa WCAG de un `0xRRGGBB`.
    fn luminancia(c: u32) -> f64 {
        let canal = |v: u32| {
            let s = f64::from(v & 0xff) / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * canal(c >> 16) + 0.7152 * canal(c >> 8) + 0.0722 * canal(c)
    }

    fn contraste(a: u32, b: u32) -> f64 {
        let (la, lb) = (luminancia(a), luminancia(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    /// Combinaciones de color que la ventana usa de verdad, con su mínimo de contraste WCAG:
    /// 4,5:1 para texto de lectura, 3,0:1 para texto secundario, estados y ANSI.
    fn combinaciones(p: &Paleta) -> Vec<(String, u32, u32, f64)> {
        let mut v: Vec<(String, u32, u32, f64)> = Vec::new();
        v.push(("texto_term sobre fondo_term".into(), p.texto_term, p.fondo_term, 4.5));
        v.push(("texto_sobre_necesita sobre necesita".into(), p.texto_sobre_necesita, p.necesita, 4.5));
        let fondos_ui = [("fondo_ventana", p.fondo_ventana), ("fondo_barras", p.fondo_barras), ("superficie", p.superficie), ("superficie_2", p.superficie_2)];
        for (nf, f) in fondos_ui {
            v.push((format!("texto_ui sobre {nf}"), p.texto_ui, f, 4.5));
            v.push((format!("texto_2 sobre {nf}"), p.texto_2, f, 4.5));
        }
        let fondos_3 = [("fondo_ventana", p.fondo_ventana), ("fondo_barras", p.fondo_barras), ("superficie", p.superficie), ("fondo_term", p.fondo_term)];
        let como_texto = [
            ("texto_3", p.texto_3),
            ("necesita", p.necesita),
            ("trabajando", p.trabajando),
            ("urgente", p.urgente),
            ("correcto", p.correcto),
            ("acento", p.acento),
            ("modelo_opus", p.modelo_opus),
            ("modelo_sonnet", p.modelo_sonnet),
            ("modelo_haiku", p.modelo_haiku),
            ("modelo_otro", p.modelo_otro),
        ];
        for (nf, f) in fondos_3 {
            for (nt, t) in como_texto {
                v.push((format!("{nt} sobre {nf}"), t, f, 3.0));
            }
        }
        // ANSI 0 y 8 (negro y gris) pueden ser casi del color del fondo; los demás se leen.
        for i in (1..8).chain(9..16) {
            v.push((format!("ansi {i} sobre fondo_term"), p.ansi[i], p.fondo_term, 3.0));
        }
        v
    }

    #[test]
    fn contraste_texto_fondo() {
        let mut fallos = Vec::new();
        for t in temas() {
            for (que, texto, fondo, minimo) in combinaciones(&t.paleta) {
                let c = contraste(texto, fondo);
                if c < minimo {
                    fallos.push(format!("{}: {que} {c:.2}:1 < {minimo}:1", t.id));
                }
            }
        }
        assert!(fallos.is_empty(), "contraste insuficiente:\n{}", fallos.join("\n"));
    }

    #[test]
    fn estados_distinguibles() {
        for t in temas() {
            let p = &t.paleta;
            let e = [p.necesita, p.trabajando, p.urgente, p.correcto];
            for i in 0..e.len() {
                for j in i + 1..e.len() {
                    assert_ne!(e[i], e[j], "{}: estados {i} y {j} iguales", t.id);
                }
            }
        }
    }

    #[test]
    fn las_etiquetas_de_modelo_se_distinguen_en_cada_tema() {
        for t in temas() {
            let p = &t.paleta;
            let m = [p.modelo_opus, p.modelo_sonnet, p.modelo_haiku, p.modelo_otro];
            for i in 0..m.len() {
                for j in i + 1..m.len() {
                    assert_ne!(m[i], m[j], "{}: modelos {i} y {j} iguales", t.id);
                }
            }
        }
    }

    #[test]
    fn claro_coincide_con_la_luminancia_del_fondo() {
        for t in temas() {
            assert_eq!(t.paleta.claro, luminancia(t.paleta.fondo_term) > 0.5, "{}", t.id);
        }
    }

    #[test]
    fn con_alfa_empaqueta_rgba() {
        assert_eq!(con_alfa(0xa58bff, 0x24), 0xa58bff24);
        assert_eq!(con_alfa(0x000000, 0xff), 0xff);
    }

    /// Líneas de código de un módulo sin los elementos `#[cfg(test)]` (con cualquier sangría): se
    /// salta solo el ítem siguiente, contando llaves (o hasta el `;` si no tiene cuerpo). Hay código
    /// de Windows después del bloque de pruebas, así que no vale cortar en el primer `#[cfg(test)]`.
    fn sin_pruebas(texto: &str) -> Vec<(usize, &str)> {
        let mut salida = Vec::new();
        let mut saltando = false;
        let (mut profundidad, mut visto_llave) = (0i32, false);
        for (n, l) in texto.lines().enumerate() {
            if !saltando {
                if l.trim() == "#[cfg(test)]" {
                    saltando = true;
                    (profundidad, visto_llave) = (0, false);
                } else {
                    salida.push((n + 1, l));
                }
                continue;
            }
            let codigo = l.split("//").next().unwrap_or("");
            for c in codigo.chars() {
                match c {
                    '{' => {
                        profundidad += 1;
                        visto_llave = true;
                    }
                    '}' => profundidad -= 1,
                    _ => {}
                }
            }
            if (visto_llave && profundidad <= 0) || (!visto_llave && codigo.trim_end().ends_with(';')) {
                saltando = false;
            }
        }
        salida
    }

    /// Hay un hex de 6 o más cifras (admite `0x`/`0X` y guiones bajos: `0x1a_12_04`).
    fn hex_de_color(codigo: &str) -> bool {
        let b = codigo.as_bytes();
        (0..b.len().saturating_sub(1)).any(|i| {
            let anterior_ok = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
            anterior_ok
                && b[i] == b'0'
                && (b[i + 1] == b'x' || b[i + 1] == b'X')
                && b[i + 2..].iter().take_while(|c| c.is_ascii_hexdigit() || **c == b'_').filter(|c| **c != b'_').count() >= 6
        })
    }

    /// Líneas de `texto` (sin sus pruebas) que escriben un color a mano.
    fn colores_literales(texto: &str) -> Vec<(usize, String)> {
        const PROHIBIDOS: [&str; 17] = [
            "rgb(0x", "rgb(0X", "rgba(0x", "rgba(0X", "hsla(", "Rgba {", "Hsla {", "Rgba{", "Hsla{", "white()", "black()", "red()", "green()", "blue()", "yellow()",
            "transparent_black()", "transparent_white()",
        ];
        sin_pruebas(texto)
            .into_iter()
            .filter(|(_, l)| {
                let codigo = l.split("//").next().unwrap_or("").replace("-> Hsla {", "").replace("-> Rgba {", "");
                let codigo = codigo.as_str();
                // `creation_flags(0x0800_0000)` es una bandera de Windows, no un color.
                if codigo.contains("creation_flags(") {
                    return false;
                }
                PROHIBIDOS.iter().any(|p| codigo.contains(p)) || hex_de_color(codigo)
            })
            .map(|(n, l)| (n, l.trim().to_string()))
            .collect()
    }

    /// El tema activo es global: la prueba que lo cambia lo restaura a `dak` antes de salir (las
    /// demás pruebas de color usan `por_id` o `resaltar_con` y no dependen de él).
    #[test]
    fn fijar_y_activo() {
        fijar("nord");
        assert_eq!(activo().id, "nord");
        assert_eq!(indice_activo(), 2);
        assert_eq!(p(), &por_id("nord").paleta);
        fijar("no-existe");
        assert_eq!(activo().id, "dak", "un id desconocido cae en dak");
        fijar_indice(temas().len() + 50);
        assert_eq!(indice_activo(), temas().len() - 1, "un índice fuera de rango se queda en el último");
        assert_eq!(activo().id, "solarized-claro");
        fijar_indice(usize::MAX);
        assert_eq!(activo().id, "solarized-claro");
        fijar_indice(1);
        assert_eq!(p().acento, por_id("dak-claro").paleta.acento);
        fijar_indice(0);
        assert_eq!(activo().id, "dak");
    }

    #[test]
    fn el_detector_de_literales_funciona() {
        assert!(colores_literales("let a = rgb(tema::p().acento);").is_empty());
        for malo in [
            "x.bg(rgb(0x1a1204))",
            "x.bg(rgb(0X1A1204))",
            "x.bg(rgba(0x5ab0ff4d))",
            "let c = 0x1a_12_04;",
            "let c = 0X1a1204;",
            "let c = Rgba { r: 0., g: 0., b: 0., a: 1. };",
            "let c = Hsla { h: 0., s: 0., l: 0., a: 1. };",
            "let c = gpui::white();",
            "let c = black();",
            "fn hsla(h: f32)",
        ] {
            assert_eq!(colores_literales(malo).len(), 1, "no detecta: {malo}");
        }
        // Un hex corto (una máscara) y un comentario no cuentan.
        assert!(colores_literales("let m = 0xff; // rgb(0x1a1204)").is_empty());
        assert!(colores_literales("fn a(c: Rgb) -> Hsla {").is_empty(), "un tipo de retorno no es un literal");
        // Los elementos de prueba se saltan, con o sin sangría, y el código siguiente se revisa.
        let texto = "fn a() {}\n    #[cfg(test)]\n    mod pruebas {\n        fn t() { rgb(0x111111); }\n    }\nfn b() { rgb(0x222222) }\n#[cfg(test)]\nuse x::y;\nfn c() { rgb(0x333333) }\n";
        let v = colores_literales(texto);
        assert_eq!(v.iter().map(|(n, _)| *n).collect::<Vec<_>>(), vec![6, 9], "{v:?}");
    }

    fn fuentes(dir: &std::path::Path, salida: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let ruta = e.unwrap().path();
            if ruta.is_dir() {
                fuentes(&ruta, salida);
            } else if ruta.extension().is_some_and(|x| x == "rs") {
                salida.push(ruta);
            }
        }
    }

    #[test]
    fn ningun_color_literal_fuera_de_tema() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut todas = Vec::new();
        fuentes(&dir, &mut todas);
        let mut malos = Vec::new();
        let mut revisados = 0;
        for ruta in todas {
            let nombre = ruta.strip_prefix(&dir).unwrap().to_string_lossy().to_string();
            if nombre == "tema.rs" {
                continue;
            }
            revisados += 1;
            let texto = std::fs::read_to_string(&ruta).unwrap();
            for (n, l) in colores_literales(&texto) {
                malos.push(format!("{nombre}:{n}: {l}"));
            }
        }
        assert!(revisados >= 20, "la prueba no está leyendo los módulos ({revisados})");
        assert!(malos.is_empty(), "colores literales fuera de tema.rs:\n{}", malos.join("\n"));
    }
}

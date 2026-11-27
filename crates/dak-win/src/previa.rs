//! Lógica pura de la vista previa al pasar el ratón: cuándo aparece, qué se enseña de cada
//! ruta, el caché de miniaturas y el peso legible. Nada de GPUI.
//!
//! La tarjeta aparece cuando el ratón se queda quieto 400 ms sobre una ruta o un enlace; no aparece con
//! una selección en curso, con un menú abierto, con el programa de la terminal usando el ratón ni
//! mientras se escribe (300 ms desde la última tecla). No roba foco ni teclas.

use std::collections::VecDeque;

/// Tiempo que el ratón debe estar quieto sobre una ruta o un enlace.
pub const RETRASO_REPOSO_MS: u64 = 400;
/// Tiempo sin teclear antes de que pueda aparecer.
pub const ESPERA_TECLA_MS: u64 = 300;
/// Miniaturas que se guardan decodificadas.
pub const MINIATURAS_EN_CACHE: usize = 8;
/// Una miniatura guardada más tiempo que esto se vuelve a pedir (el archivo pudo cambiar).
pub const VIDA_MINIATURA_MS: u64 = 20_000;

/// Lo que impide enseñar la tarjeta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Condiciones {
    /// Hay una selección con el ratón en curso.
    pub seleccionando: bool,
    /// Hay un menú, una lista o una confirmación abiertos.
    pub bloqueada: bool,
    /// El programa de la terminal pidió el ratón (`MOUSE_MODE`).
    pub raton_del_programa: bool,
    /// Milisegundos desde la última tecla pulsada (`None` si no se ha pulsado ninguna).
    pub ms_desde_tecla: Option<u64>,
}

pub fn puede_mostrar(c: &Condiciones) -> bool {
    !c.seleccionando && !c.bloqueada && !c.raton_del_programa && c.ms_desde_tecla.is_none_or(|ms| ms >= ESPERA_TECLA_MS)
}

/// Qué se enseña de una ruta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clase {
    /// Miniatura con sus dimensiones y su peso.
    Imagen,
    /// Las primeras líneas con formato mínimo.
    Markdown,
    /// Las primeras líneas con el resaltado de siempre.
    Codigo,
}

/// ¿Es un `.md`?
pub fn es_markdown(ruta: &str) -> bool {
    ruta.rsplit_once('.').is_some_and(|(n, e)| !n.is_empty() && matches!(e.to_ascii_lowercase().as_str(), "md" | "markdown"))
}

/// Qué se enseña de la ruta, o `None` si no hay nada que ver (extensión desconocida y sin `:línea`).
pub fn clase_de(ruta: &str, linea: Option<u32>) -> Option<Clase> {
    if crate::rutas_vivas::es_imagen(ruta) {
        Some(Clase::Imagen)
    } else if es_markdown(ruta) {
        Some(Clase::Markdown)
    } else if crate::codigo::es_codigo(ruta, linea) {
        Some(Clase::Codigo)
    } else {
        None
    }
}

/// ¿Se enseña sin Ctrl? Solo imágenes y `.md` (y los enlaces, `clase == None` con `es_enlace`): el código y
/// los demás textos, solo con Ctrl. `ctrl` aquí es «hay Ctrl pulsado» y vale para quien no es de esa lista.
pub fn sin_ctrl(clase: Option<Clase>, es_enlace: bool) -> bool {
    es_enlace || matches!(clase, Some(Clase::Imagen | Clase::Markdown))
}

/// Palabras que delatan un archivo de secretos (se comparan sin mayúsculas ni acentos): un `.md` así no
/// se enseña solo al pasar el ratón.
const PALABRAS_SENSIBLES: [&str; 15] = [
    "clave", "claves", "contrasen", "password", "passwd", "credencial", "credential", "secret", "secreto", "token", "api_key", "apikey", "api-key", "private", "privad",
];

/// ¿El nombre del archivo (no las carpetas) parece de secretos?
pub fn nombre_sensible(ruta: &str) -> bool {
    let nombre = crate::vista_modelo::plegar(ruta.rsplit(['/', '\\']).next().unwrap_or(ruta));
    PALABRAS_SENSIBLES.iter().any(|p| nombre.contains(p))
}

/// ¿Debe aparecer la vista previa de esta ruta o enlace? Enlaces, imágenes y `.md` siempre (tras el
/// reposo; un `.md` con nombre de secretos, solo con Ctrl); el resto de textos y código, solo con Ctrl.
pub fn previsualiza(ruta: &str, linea: Option<u32>, ctrl: bool, es_enlace: bool) -> bool {
    if es_enlace {
        return true;
    }
    match clase_de(ruta, linea) {
        None => false,
        Some(Clase::Markdown) => ctrl || !nombre_sensible(ruta),
        Some(c) => ctrl || sin_ctrl(Some(c), false),
    }
}

/// Se pulsó (o soltó) Ctrl con el ratón ya quieto sobre la misma ruta: ¿hay que programar ahora la vista
/// previa? Solo si Ctrl acaba de pulsarse y esa ruta solo se ve con Ctrl (código y otros textos).
pub fn programar_al_cambiar_ctrl(ruta: &str, linea: Option<u32>, es_enlace: bool, ctrl_antes: bool, ctrl_ahora: bool) -> bool {
    ctrl_ahora && !ctrl_antes && previsualiza(ruta, linea, true, es_enlace) && !previsualiza(ruta, linea, false, es_enlace)
}

/// Al disparar el temporizador: ¿sigue valiendo abrirla con el estado de Ctrl de AHORA? (si se soltó Ctrl
/// antes de los 150 ms, el código ya no se abre)
pub fn abrir_al_disparar(ruta: &str, linea: Option<u32>, es_enlace: bool, ctrl_ahora: bool) -> bool {
    previsualiza(ruta, linea, ctrl_ahora, es_enlace)
}

/// Caché de valores por clave con tope: al llenarse sale el menos usado; lo que pasa de `vida_ms`
/// caduca. El tiempo (ms) lo da quien llama, para poder probarlo.
#[derive(Debug)]
pub struct Lru<V> {
    tope: usize,
    /// Del más antiguo (primero) al más reciente.
    items: VecDeque<(String, V, u64)>,
}

impl<V> Lru<V> {
    pub fn new(tope: usize) -> Self {
        Lru { tope: tope.max(1), items: VecDeque::new() }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// El valor de `clave` si existe y no caducó; lo hace el más reciente. Lo caducado no se devuelve
    /// (se retira con `purgar`).
    pub fn obtener(&mut self, clave: &str, ahora_ms: u64, vida_ms: u64) -> Option<&V> {
        let i = self.items.iter().position(|(k, ..)| k == clave)?;
        if ahora_ms.saturating_sub(self.items[i].2) > vida_ms {
            return None;
        }
        let it = self.items.remove(i)?;
        self.items.push_back(it);
        self.items.back().map(|(_, v, _)| v)
    }

    /// Guarda (o reemplaza) el valor de `clave` como el más reciente; si pasa del tope, sale el más
    /// antiguo. Devuelve lo que salió (reemplazado o expulsado) para que quien llama lo libere.
    pub fn insertar(&mut self, clave: String, valor: V, ahora_ms: u64) -> Vec<V> {
        let mut fuera = Vec::new();
        if let Some(i) = self.items.iter().position(|(k, ..)| *k == clave) {
            fuera.extend(self.items.remove(i).map(|(_, v, _)| v));
        }
        self.items.push_back((clave, valor, ahora_ms));
        while self.items.len() > self.tope {
            fuera.extend(self.items.pop_front().map(|(_, v, _)| v));
        }
        fuera
    }

    /// Retira lo que pasó de `vida_ms` y lo devuelve.
    pub fn purgar(&mut self, ahora_ms: u64, vida_ms: u64) -> Vec<V> {
        let mut fuera = Vec::new();
        let mut i = 0;
        while i < self.items.len() {
            if ahora_ms.saturating_sub(self.items[i].2) > vida_ms {
                fuera.extend(self.items.remove(i).map(|(_, v, _)| v));
            } else {
                i += 1;
            }
        }
        fuera
    }

    /// ¿Hay algún valor que cumpla `f`? (p. ej. «esta textura está en el caché»).
    pub fn contiene(&self, f: impl Fn(&V) -> bool) -> bool {
        self.items.iter().any(|(_, v, _)| f(v))
    }

    /// Suelta todo y devuelve los valores (para liberar lo que tengan, p. ej. texturas).
    #[cfg(test)]
    pub fn vaciar(&mut self) -> Vec<V> {
        self.items.drain(..).map(|(_, v, _)| v).collect()
    }
}

/// Clave del caché de miniaturas: la ruta, el directorio con el que se resuelve y el tamaño al que se decodificó.
pub fn clave_miniatura(ruta: &str, cwd: Option<&str>, max: (u32, u32)) -> String {
    format!("{}\n{}\n{}x{}", ruta, cwd.unwrap_or(""), max.0, max.1)
}

/// `900 B`, `184 KB`, `5,3 MB`.
pub fn peso_texto(bytes: u64) -> String {
    match bytes {
        0..=1023 => format!("{bytes} B"),
        1024..=1_048_575 => format!("{} KB", bytes / 1024),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0).replace('.', ","),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_raton_debe_quedarse_quieto_400_ms() {
        assert_eq!(RETRASO_REPOSO_MS, 400);
        // El temporizador del panel (`programar_previa`) espera ese tiempo antes de mirar si el raton sigue sobre la misma ruta.
    }

    #[test]
    fn no_aparece_seleccionando_con_un_menu_abierto_ni_mientras_se_escribe() {
        let libre = Condiciones { seleccionando: false, bloqueada: false, raton_del_programa: false, ms_desde_tecla: None };
        assert!(puede_mostrar(&libre));
        assert!(!puede_mostrar(&Condiciones { seleccionando: true, ..libre }), "seleccion en curso");
        assert!(!puede_mostrar(&Condiciones { bloqueada: true, ..libre }), "menu u otro modal abierto");
        assert!(!puede_mostrar(&Condiciones { raton_del_programa: true, ..libre }), "el programa pidio el raton");
        // Se escribe: hasta 300 ms desde la ultima tecla no.
        assert_eq!(ESPERA_TECLA_MS, 300);
        assert!(!puede_mostrar(&Condiciones { ms_desde_tecla: Some(0), ..libre }));
        assert!(!puede_mostrar(&Condiciones { ms_desde_tecla: Some(299), ..libre }));
        assert!(puede_mostrar(&Condiciones { ms_desde_tecla: Some(300), ..libre }));
        assert!(puede_mostrar(&Condiciones { ms_desde_tecla: Some(60_000), ..libre }));
    }

    #[test]
    fn que_se_ensena_de_cada_ruta() {
        assert_eq!(clase_de("/tmp/a.PNG", None), Some(Clase::Imagen));
        assert_eq!(clase_de("a.webp", None), Some(Clase::Imagen));
        assert_eq!(clase_de("docs/LEEME.md", None), Some(Clase::Markdown));
        assert_eq!(clase_de("a.MARKDOWN", None), Some(Clase::Markdown));
        assert_eq!(clase_de("src/main.rs", None), Some(Clase::Codigo));
        assert_eq!(clase_de("src/main.rs", Some(42)), Some(Clase::Codigo));
        assert_eq!(clase_de("Makefile.desconocido", Some(3)), Some(Clase::Codigo), "con :linea cualquier ruta es un sitio del codigo");
        assert_eq!(clase_de("datos.xyz", None), None, "extension desconocida y sin linea: nada");
        assert_eq!(clase_de("/tmp/carpeta", None), None);
        // Un `.md` con `:linea` sigue siendo markdown (se ven las primeras lineas).
        assert_eq!(clase_de("a.md", Some(7)), Some(Clase::Markdown));
        assert!(clase_de("x.PNG", Some(2)) == Some(Clase::Imagen));
    }

    #[test]
    fn sin_ctrl_solo_imagenes_markdown_y_enlaces() {
        // Lo que pidió el usuario: imagenes, .md y enlaces al dejar el raton quieto. El codigo y otros textos,
        // solo con Ctrl (asi pasar el raton no carga el resaltador ni ensena archivos sin intencion).
        assert!(sin_ctrl(Some(Clase::Imagen), false));
        assert!(sin_ctrl(Some(Clase::Markdown), false));
        assert!(!sin_ctrl(Some(Clase::Codigo), false));
        assert!(sin_ctrl(None, true), "un enlace");
        assert!(!sin_ctrl(None, false), "nada que ver");
        // La decision completa por ruta.
        assert!(previsualiza("a.png", None, false, false));
        assert!(previsualiza("LEEME.md", Some(3), false, false));
        assert!(!previsualiza("src/main.rs", None, false, false));
        assert!(!previsualiza("src/main.rs", Some(4), false, false), "tampoco con :linea");
        assert!(previsualiza("src/main.rs", Some(4), true, false), "con Ctrl si");
        assert!(previsualiza("src/main.rs", None, true, false));
        assert!(previsualiza("https://a.com/x", None, false, true), "los enlaces, siempre");
        assert!(!previsualiza("datos.xyz", None, true, false));
    }

    #[test]
    fn pulsar_ctrl_con_el_raton_quieto_programa_la_vista_de_codigo() {
        // Ya estaba sobre la ruta y se pulsa Ctrl: ahora si debe aparecer (a los 150 ms).
        assert!(programar_al_cambiar_ctrl("src/main.rs", None, false, false, true));
        assert!(programar_al_cambiar_ctrl("src/main.rs", Some(3), false, false, true));
        // Lo que ya aparece sin Ctrl (imagen, .md, enlace) no se reprograma al pulsarlo.
        assert!(!programar_al_cambiar_ctrl("a.png", None, false, false, true));
        assert!(!programar_al_cambiar_ctrl("https://a.com/", None, true, false, true));
        // Soltar Ctrl, o mantenerlo, o una ruta sin vista: nada.
        assert!(!programar_al_cambiar_ctrl("src/main.rs", None, false, true, false));
        assert!(!programar_al_cambiar_ctrl("src/main.rs", None, false, true, true));
        assert!(!programar_al_cambiar_ctrl("datos.xyz", None, false, false, true));
    }

    #[test]
    fn al_disparar_el_temporizador_se_vuelve_a_mirar_ctrl() {
        // Se pulso Ctrl sobre codigo y se solto antes de los 150 ms: no se abre.
        assert!(!abrir_al_disparar("src/main.rs", None, false, false));
        assert!(abrir_al_disparar("src/main.rs", None, false, true));
        // Imagenes, .md y enlaces se abren con o sin Ctrl.
        for ctrl in [false, true] {
            assert!(abrir_al_disparar("a.png", None, false, ctrl));
            assert!(abrir_al_disparar("LEEME.md", None, false, ctrl));
            assert!(abrir_al_disparar("https://a.com/", None, true, ctrl));
        }
    }

    #[test]
    fn un_md_con_nombre_de_secretos_no_se_ensena_solo() {
        for n in [
            "docs/CLAVES.md", "clave.md", "mis-contrase\u{f1}as.md", "CONTRASENA.md", "password.md", "passwd.md", "credenciales.md", "Credential.md",
            "secret.md", "Secreto.md", "token.md", "api_key.md", "apikey.md", "api-key.md", "private.md", "privado.md", "PRIVADA.markdown", "notas/tokens-ci.md",
        ] {
            assert!(!previsualiza(n, None, false, false), "{n}: sin Ctrl no se ensena");
            assert!(previsualiza(n, None, true, false), "{n}: con Ctrl rige la regla de lectura.rs");
        }
        assert!(previsualiza("docs/contrato-uso.md", None, false, false));
        assert!(previsualiza("LEEME.md", None, false, false));
        // Solo cuenta el nombre del archivo, no las carpetas.
        assert!(previsualiza("privado/LEEME.md", None, false, false));
        // Una imagen con ese nombre no es un .md: la regla es solo de markdown.
        assert!(previsualiza("token.png", None, false, false));
    }

    #[test]
    fn el_lru_guarda_ocho_y_expulsa_la_menos_usada() {
        let mut c: Lru<u32> = Lru::new(8);
        for i in 0..8 {
            c.insertar(format!("k{i}"), i, 0);
        }
        assert_eq!(c.len(), 8);
        // Usar k0 la hace la mas reciente: al llegar una novena sale k1.
        assert_eq!(c.obtener("k0", 1, 60_000), Some(&0));
        let fuera = c.insertar("k8".into(), 8, 2);
        assert_eq!(fuera, vec![1], "devuelve lo expulsado para liberarlo");
        assert_eq!(c.len(), 8);
        assert_eq!(c.obtener("k1", 3, 60_000), None);
        assert_eq!(c.obtener("k0", 3, 60_000), Some(&0));
        assert_eq!(c.obtener("k8", 3, 60_000), Some(&8));
        // Reinsertar una clave la reemplaza sin crecer.
        assert_eq!(c.insertar("k8".into(), 80, 4), vec![8], "lo reemplazado tambien sale");
        assert_eq!((c.len(), c.obtener("k8", 5, 60_000)), (8, Some(&80)));
    }

    #[test]
    fn lo_caducado_no_se_devuelve() {
        let mut c: Lru<&str> = Lru::new(8);
        c.insertar("a".into(), "x", 1000);
        assert_eq!(c.obtener("a", 1000 + 19_999, 20_000), Some(&"x"));
        assert_eq!(c.obtener("a", 1000 + 20_001, 20_000), None, "caduca: el archivo pudo cambiar");
        // Lo caducado se retira con `purgar`, que lo devuelve para liberarlo (una textura, p. ej.).
        assert_eq!(c.purgar(1000 + 20_001, 20_000), vec!["x"]);
        assert_eq!(c.len(), 0);
        assert!(c.purgar(1000 + 20_001, 20_000).is_empty());
    }

    #[test]
    fn contiene_mira_los_valores() {
        let mut c: Lru<u32> = Lru::new(8);
        c.insertar("a".into(), 7, 0);
        assert!(c.contiene(|v| *v == 7));
        assert!(!c.contiene(|v| *v == 8));
    }

    #[test]
    fn vaciar_suelta_todo() {
        let mut c: Lru<u32> = Lru::new(8);
        c.insertar("a".into(), 1, 0);
        let sueltos = c.vaciar();
        assert_eq!(sueltos, vec![1]);
        assert_eq!(c.len(), 0);
    }

    #[test]
    fn la_clave_distingue_ruta_directorio_y_tamano() {
        let a = clave_miniatura("a.png", Some("/x"), (480, 360));
        assert_ne!(a, clave_miniatura("a.png", Some("/y"), (480, 360)));
        assert_ne!(a, clave_miniatura("a.png", Some("/x"), (640, 360)));
        assert_ne!(a, clave_miniatura("b.png", Some("/x"), (480, 360)));
        assert_eq!(a, clave_miniatura("a.png", Some("/x"), (480, 360)));
    }

    #[test]
    fn el_peso_se_escribe_legible() {
        assert_eq!(peso_texto(0), "0 B");
        assert_eq!(peso_texto(900), "900 B");
        assert_eq!(peso_texto(2048), "2 KB");
        assert_eq!(peso_texto(188_416), "184 KB");
        assert_eq!(peso_texto(5 * 1024 * 1024 + 300 * 1024), "5,3 MB");
    }
}

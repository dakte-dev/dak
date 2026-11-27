//! Lista «Retomar…» (conversaciones recientes de un proyecto): máquina de estados pura, sin GPUI, como
//! `selector_temas`. La ventana le pasa teclas y clics y ejecuta el `Efecto` que devuelve: pedir la
//! lista a `dakd`, cerrar o elegir una conversación (que pasa después por la confirmación de abrir).
//! Abierta, se queda con todas las teclas: ninguna llega al shell.

use dak_trama::{ConversacionResumen, RespuestaConversaciones};
use std::collections::HashMap;

/// Sesiones vivas por id de conversación: `Some(panel)` si viven en una pestaña de esta ventana,
/// `None` si viven fuera de Dak.
pub type Vivas = HashMap<String, Option<u32>>;

/// Filas que se enseñan como mucho (dakd ya recorta a 15).
const MAX_FILAS: usize = 15;

/// Lo que la ventana debe hacer tras una tecla o un clic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Efecto {
    Nada,
    /// Pedir a `dakd` las conversaciones de `slug` (`Tipo::Conversaciones`).
    Pedir { solicitud: u32, slug: String },
    /// Cerrar la lista sin elegir nada.
    Cerrar,
    /// La conversación ya está abierta en el panel `panel` de esta ventana: se enfoca su pestaña
    /// (la lista se cierra) en vez de lanzar otro `claude --resume` sobre el mismo archivo.
    Enfocar { panel: u32 },
    /// Se eligió una conversación: la lista se cierra y la ventana pide la confirmación de abrir.
    Elegir { slug: String, nombre: String, id: String, titulo: String },
}

#[derive(Debug)]
struct Abierta {
    slug: String,
    nombre: String,
    solicitud: u32,
    /// `None` hasta que llega la respuesta.
    datos: Option<Datos>,
    indice: usize,
}

#[derive(Debug)]
struct Datos {
    retomar: bool,
    conversaciones: Vec<ConversacionResumen>,
}

#[derive(Debug, Default)]
pub struct ListaRetomar {
    abierta: Option<Abierta>,
    siguiente: u32,
}

/// Una fila lista para pintar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilaVista {
    pub cuando: String,
    pub titulo: String,
    pub tam: String,
    /// `abierta` / `abierta fuera de Dak` si la conversación ya tiene una sesión viva.
    pub nota: Option<String>,
    /// No se puede elegir (vive fuera de Dak).
    pub desactivada: bool,
}

/// Lo que se pinta: tarjeta con el nombre del proyecto, las filas y un aviso si no hay nada que elegir.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vista {
    pub nombre: String,
    pub cargando: bool,
    pub filas: Vec<FilaVista>,
    pub indice: usize,
    pub aviso: Option<String>,
}

/// `ahora` (menos de un minuto), `hace 5 min`, `hace 3 h`, `ayer`, `hace 4 d`.
pub fn fecha_relativa(fecha_s: i64, ahora_s: i64) -> String {
    let d = (ahora_s - fecha_s).max(0);
    match d {
        0..=59 => "ahora".to_string(),
        60..=3599 => format!("hace {} min", d / 60),
        3600..=86_399 => format!("hace {} h", d / 3600),
        86_400..=172_799 => "ayer".to_string(),
        _ => format!("hace {} d", d / 86_400),
    }
}

/// `5 KB`, `2,0 MB`.
pub fn tam_texto(kb: u32) -> String {
    match kb {
        0 => "< 1 KB".to_string(),
        1..=1023 => format!("{kb} KB"),
        _ => format!("{:.1} MB", kb as f32 / 1024.0).replace('.', ","),
    }
}

/// Título para pintar: saneado y, si queda vacío, «(sin título)».
fn titulo_visible(t: &str) -> String {
    let limpio = crate::saneado::sanear(t, None);
    let limpio = limpio.trim();
    if limpio.is_empty() {
        "(sin t\u{ed}tulo)".to_string()
    } else {
        limpio.to_string()
    }
}

impl ListaRetomar {
    pub fn abierta(&self) -> bool {
        self.abierta.is_some()
    }

    /// ¿La ventana se queda con todas las teclas? Sí mientras esté abierta.
    pub fn consume_teclas(&self) -> bool {
        self.abierta()
    }

    /// Abre la lista de `slug` y pide sus conversaciones. Si ya había una abierta, la sustituye.
    pub fn abrir(&mut self, slug: &str, nombre: &str) -> Efecto {
        self.siguiente += 1;
        let solicitud = self.siguiente;
        self.abierta = Some(Abierta { slug: slug.to_string(), nombre: nombre.to_string(), solicitud, datos: None, indice: 0 });
        Efecto::Pedir { solicitud, slug: slug.to_string() }
    }

    /// Cierra sin elegir (p. ej. cae la conexión).
    pub fn cerrar(&mut self) {
        self.abierta = None;
    }

    /// Respuesta de `dakd`. `true` si era la de la lista abierta (hay que repintar).
    pub fn recibir(&mut self, r: &RespuestaConversaciones) -> bool {
        let Some(a) = self.abierta.as_mut().filter(|a| a.solicitud == r.solicitud) else { return false };
        let mut v = r.conversaciones.clone();
        v.truncate(MAX_FILAS);
        a.datos = Some(Datos { retomar: r.retomar, conversaciones: v });
        a.indice = 0;
        true
    }

    /// Sesión viva de la conversación `id` (sin distinguir mayúsculas).
    fn viva(vivas: &Vivas, id: &str) -> Option<Option<u32>> {
        vivas.get(id).or_else(|| vivas.iter().find(|(k, _)| k.eq_ignore_ascii_case(id)).map(|(_, v)| v)).copied()
    }

    fn elegida(a: &Abierta, i: usize, vivas: &Vivas) -> Option<Efecto> {
        let d = a.datos.as_ref()?;
        let c = d.conversaciones.get(i)?;
        match Self::viva(vivas, &c.id) {
            Some(Some(panel)) => return Some(Efecto::Enfocar { panel }),
            Some(None) => return None,
            None => {}
        }
        if !d.retomar {
            return None;
        }
        Some(Efecto::Elegir { slug: a.slug.clone(), nombre: a.nombre.clone(), id: c.id.clone(), titulo: titulo_visible(&c.titulo) })
    }

    /// Tecla con la lista abierta (`key` como la entrega GPUI; `repetida`: autorrepetición). Las
    /// flechas dan la vuelta por los extremos; un Enter mantenido no elige.
    #[cfg(test)]
    pub fn tecla(&mut self, key: &str, repetida: bool) -> Efecto {
        self.tecla_con(key, repetida, &Vivas::new())
    }

    /// Como `tecla`, sabiendo qué conversaciones tienen ya una sesión viva.
    pub fn tecla_con(&mut self, key: &str, repetida: bool, vivas: &Vivas) -> Efecto {
        let Some(a) = self.abierta.as_mut() else { return Efecto::Nada };
        let n = a.datos.as_ref().map_or(0, |d| d.conversaciones.len());
        match key {
            "escape" => {
                self.abierta = None;
                Efecto::Cerrar
            }
            "down" | "up" if n > 0 => {
                a.indice = if key == "down" { (a.indice + 1) % n } else { (a.indice + n - 1) % n };
                Efecto::Nada
            }
            "enter" if !repetida => match Self::elegida(a, a.indice, vivas) {
                Some(e) => {
                    self.abierta = None;
                    e
                }
                None => Efecto::Nada,
            },
            _ => Efecto::Nada,
        }
    }

    /// Clic en la fila `i`: elegirla.
    #[cfg(test)]
    pub fn elegir(&mut self, i: usize) -> Efecto {
        self.elegir_con(i, &Vivas::new())
    }

    pub fn elegir_con(&mut self, i: usize, vivas: &Vivas) -> Efecto {
        let Some(a) = self.abierta.as_ref() else { return Efecto::Nada };
        match Self::elegida(a, i, vivas) {
            Some(e) => {
                self.abierta = None;
                e
            }
            None => Efecto::Nada,
        }
    }

    #[cfg(test)]
    pub fn vista(&self, ahora_s: i64) -> Option<Vista> {
        self.vista_con(ahora_s, &Vivas::new())
    }

    pub fn vista_con(&self, ahora_s: i64, vivas: &Vivas) -> Option<Vista> {
        let a = self.abierta.as_ref()?;
        let Some(d) = &a.datos else {
            return Some(Vista { nombre: a.nombre.clone(), cargando: true, filas: vec![], indice: 0, aviso: None });
        };
        let filas = d
            .conversaciones
            .iter()
            .map(|c| {
                let viva = Self::viva(vivas, &c.id);
                FilaVista {
                    cuando: fecha_relativa(c.fecha_mod, ahora_s),
                    titulo: titulo_visible(&c.titulo),
                    tam: tam_texto(c.kb),
                    nota: viva.map(|p| if p.is_some() { "abierta".to_string() } else { "abierta fuera de Dak".to_string() }),
                    desactivada: viva == Some(None),
                }
            })
            .collect::<Vec<_>>();
        let aviso = if !d.retomar {
            Some("Retomar no est\u{e1} disponible aqu\u{ed}".to_string())
        } else if filas.is_empty() {
            Some("sin conversaciones de los \u{fa}ltimos 14 d\u{ed}as".to_string())
        } else {
            None
        };
        Some(Vista { nombre: a.nombre.clone(), cargando: false, filas, indice: a.indice, aviso })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use dak_trama::{ConversacionResumen, RespuestaConversaciones};

    const AHORA: i64 = 1_795_608_000;

    fn conv(id: &str, titulo: &str, hace_s: i64, kb: u32) -> ConversacionResumen {
        ConversacionResumen { id: id.into(), fecha_mod: AHORA - hace_s, kb, titulo: titulo.into() }
    }

    fn resp(solicitud: u32, retomar: bool, v: Vec<ConversacionResumen>) -> RespuestaConversaciones {
        RespuestaConversaciones { solicitud, slug: "granito".into(), retomar, error: None, conversaciones: v }
    }

    fn abierta() -> (ListaRetomar, u32) {
        let mut l = ListaRetomar::default();
        let Efecto::Pedir { solicitud, slug } = l.abrir("granito", "Granito") else { panic!("abrir debe pedir la lista") };
        assert_eq!(slug, "granito");
        assert!(l.recibir(&resp(solicitud, true, vec![conv("a", "Primera", 60, 5), conv("b", "Segunda", 7200, 2048), conv("c", "Tercera", 3 * 86_400, 100)])));
        (l, solicitud)
    }

    #[test]
    fn abrir_pide_la_lista_y_se_queda_con_las_teclas() {
        let mut l = ListaRetomar::default();
        assert!(!l.abierta() && !l.consume_teclas());
        let Efecto::Pedir { solicitud, .. } = l.abrir("granito", "Granito") else { panic!() };
        assert!(l.abierta() && l.consume_teclas());
        assert!(l.vista(AHORA).unwrap().cargando, "hasta que llega la respuesta, «cargando»");
        // Mientras carga solo Esc hace algo.
        assert_eq!(l.tecla("enter", false), Efecto::Nada);
        assert_eq!(l.tecla("down", false), Efecto::Nada);
        assert!(l.abierta());
        // Una respuesta de otra solicitud no cuenta.
        assert!(!l.recibir(&resp(solicitud + 1, true, vec![])));
        assert!(l.vista(AHORA).unwrap().cargando);
        assert_eq!(l.tecla("escape", false), Efecto::Cerrar);
        assert!(!l.abierta());
        // Cerrada, una respuesta tardía se ignora.
        assert!(!l.recibir(&resp(solicitud, true, vec![])));
    }

    #[test]
    fn flechas_mueven_y_dan_la_vuelta() {
        let (mut l, _) = abierta();
        assert_eq!(l.vista(AHORA).unwrap().indice, 0);
        assert_eq!(l.tecla("down", false), Efecto::Nada);
        assert_eq!(l.tecla("down", true), Efecto::Nada, "la autorrepetición de las flechas cuenta");
        assert_eq!(l.vista(AHORA).unwrap().indice, 2);
        l.tecla("down", false);
        assert_eq!(l.vista(AHORA).unwrap().indice, 0);
        l.tecla("up", false);
        assert_eq!(l.vista(AHORA).unwrap().indice, 2);
    }

    #[test]
    fn enter_elige_con_su_titulo_y_esc_cierra() {
        let (mut l, _) = abierta();
        l.tecla("down", false);
        assert_eq!(l.tecla("enter", false), Efecto::Elegir { slug: "granito".into(), nombre: "Granito".into(), id: "b".into(), titulo: "Segunda".into() });
        assert!(!l.abierta(), "al elegir la lista se cierra y pasa la confirmación");
        let (mut l, _) = abierta();
        assert_eq!(l.tecla("escape", false), Efecto::Cerrar);
        assert!(!l.abierta());
    }

    #[test]
    fn enter_repetido_no_elige() {
        let (mut l, _) = abierta();
        assert_eq!(l.tecla("enter", true), Efecto::Nada);
        assert!(l.abierta());
    }

    #[test]
    fn teclas_no_llegan_al_shell() {
        let (mut l, _) = abierta();
        for k in ["a", "tab", "space", "backspace", "left", "1"] {
            assert_eq!(l.tecla(k, false), Efecto::Nada, "{k}");
            assert!(l.consume_teclas());
        }
    }

    #[test]
    fn clic_elige() {
        let (mut l, _) = abierta();
        assert_eq!(l.elegir(2), Efecto::Elegir { slug: "granito".into(), nombre: "Granito".into(), id: "c".into(), titulo: "Tercera".into() });
        let (mut l, _) = abierta();
        assert_eq!(l.elegir(7), Efecto::Nada, "fila inexistente");
        assert!(l.abierta());
    }

    #[test]
    fn sin_retomar_o_sin_conversaciones_enter_no_hace_nada() {
        let mut l = ListaRetomar::default();
        let Efecto::Pedir { solicitud, .. } = l.abrir("granito", "Granito") else { panic!() };
        l.recibir(&resp(solicitud, false, vec![conv("a", "x", 1, 1)]));
        assert_eq!(l.tecla("enter", false), Efecto::Nada);
        assert!(l.vista(AHORA).unwrap().aviso.unwrap().contains("no est\u{e1} disponible"));
        assert!(l.abierta());
        let mut l = ListaRetomar::default();
        let Efecto::Pedir { solicitud, .. } = l.abrir("granito", "Granito") else { panic!() };
        l.recibir(&resp(solicitud, true, vec![]));
        assert_eq!(l.tecla("enter", false), Efecto::Nada);
        assert!(l.vista(AHORA).unwrap().aviso.unwrap().contains("sin conversaciones"));
    }

    #[test]
    fn la_vista_trae_fecha_relativa_titulo_y_tamano() {
        let (l, _) = abierta();
        let v = l.vista(AHORA).unwrap();
        assert_eq!(v.nombre, "Granito");
        let f: Vec<_> = v.filas.iter().map(|f| (f.cuando.as_str(), f.titulo.as_str(), f.tam.as_str())).collect();
        assert_eq!(f, [("hace 1 min", "Primera", "5 KB"), ("hace 2 h", "Segunda", "2,0 MB"), ("hace 3 d", "Tercera", "100 KB")]);
    }

    #[test]
    fn fechas_relativas() {
        let r = |s: i64| fecha_relativa(AHORA - s, AHORA);
        assert_eq!(r(5), "ahora");
        assert_eq!(r(59), "ahora");
        assert_eq!(r(60), "hace 1 min");
        assert_eq!(r(59 * 60), "hace 59 min");
        assert_eq!(r(3600), "hace 1 h");
        assert_eq!(r(23 * 3600), "hace 23 h");
        assert_eq!(r(86_400), "ayer");
        assert_eq!(r(86_400 * 2 - 1), "ayer");
        assert_eq!(r(5 * 86_400), "hace 5 d");
        assert_eq!(r(-30), "ahora", "un reloj adelantado no da fechas negativas");
    }

    #[test]
    fn tamanos() {
        assert_eq!(tam_texto(0), "< 1 KB");
        assert_eq!(tam_texto(1), "1 KB");
        assert_eq!(tam_texto(1023), "1023 KB");
        assert_eq!(tam_texto(1024), "1,0 MB");
        assert_eq!(tam_texto(15_000), "14,6 MB");
    }

    #[test]
    fn titulo_vacio_o_peligroso_se_sanea_al_pintar() {
        let mut l = ListaRetomar::default();
        let Efecto::Pedir { solicitud, .. } = l.abrir("granito", "Granito") else { panic!() };
        l.recibir(&resp(solicitud, true, vec![conv("a", "", 1, 1), conv("b", "ho\u{202e}la\u{1b}", 1, 1)]));
        let v = l.vista(AHORA).unwrap();
        assert_eq!(v.filas[0].titulo, "(sin t\u{ed}tulo)");
        assert_eq!(v.filas[1].titulo, "hola");
        // Y lo que se elige lleva el mismo título limpio.
        assert!(matches!(l.elegir(1), Efecto::Elegir { titulo, .. } if titulo == "hola"));
    }

    #[test]
    fn solo_se_ven_15_filas_y_se_ignora_el_resto() {
        let mut l = ListaRetomar::default();
        let Efecto::Pedir { solicitud, .. } = l.abrir("granito", "Granito") else { panic!() };
        let muchas: Vec<_> = (0..40).map(|i| conv(&i.to_string(), "t", i + 1, 1)).collect();
        l.recibir(&resp(solicitud, true, muchas));
        assert_eq!(l.vista(AHORA).unwrap().filas.len(), 15);
    }

    fn vivas(v: &[(&str, Option<u32>)]) -> HashMap<String, Option<u32>> {
        v.iter().map(|(i, p)| (i.to_string(), *p)).collect()
    }

    #[test]
    fn una_conversacion_viva_en_dak_se_enfoca_en_vez_de_retomarse() {
        let (mut l, _) = abierta();
        let v = vivas(&[("B", Some(7))]); // el id viene en otra capitalización: sigue siendo la misma
        let vista = l.vista_con(AHORA, &v).unwrap();
        assert_eq!(vista.filas.iter().map(|f| f.nota.as_deref()).collect::<Vec<_>>(), [None, Some("abierta"), None]);
        l.tecla_con("down", false, &v);
        assert_eq!(l.tecla_con("enter", false, &v), Efecto::Enfocar { panel: 7 });
        assert!(!l.abierta(), "al enfocar la lista se cierra");
    }

    #[test]
    fn una_conversacion_viva_fuera_de_dak_no_se_puede_elegir() {
        let (mut l, _) = abierta();
        let v = vivas(&[("a", None)]);
        let vista = l.vista_con(AHORA, &v).unwrap();
        assert_eq!(vista.filas[0].nota.as_deref(), Some("abierta fuera de Dak"));
        assert!(vista.filas[0].desactivada && !vista.filas[1].desactivada);
        assert_eq!(l.tecla_con("enter", false, &v), Efecto::Nada);
        assert_eq!(l.elegir_con(0, &v), Efecto::Nada, "tampoco con el ratón");
        assert!(l.abierta());
        // Las demás siguen eligiéndose.
        assert!(matches!(l.elegir_con(1, &v), Efecto::Elegir { .. }));
    }

    #[test]
    fn enfocar_con_clic_y_sin_vivas_todo_sigue_igual() {
        let (mut l, _) = abierta();
        assert_eq!(l.elegir_con(2, &vivas(&[("c", Some(3))])), Efecto::Enfocar { panel: 3 });
        let (l, _) = abierta();
        assert!(l.vista_con(AHORA, &vivas(&[])).unwrap().filas.iter().all(|f| f.nota.is_none() && !f.desactivada));
    }

    #[test]
    fn la_caida_de_la_conexion_la_cierra() {
        let (mut l, _) = abierta();
        l.cerrar();
        assert!(!l.abierta() && !l.consume_teclas());
    }
}

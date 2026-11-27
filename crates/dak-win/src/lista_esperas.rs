//! Lista «Ver lo que te espera» (las tarjetas de un proyecto en `esperando`): máquina de estados
//! pura, como `retomar`. Solo lectura: Enter copia el id al portapapeles, Esc cierra. Abierta, se queda
//! con todas las teclas. Los datos los pide a `dakd` (`PedirEsperas`) al abrirse.

use dak_trama::{EsperaItem, RespuestaEsperas};

/// Filas que se enseñan como mucho (dakd ya recorta a 30).
const MAX_FILAS: usize = 30;
/// Segundos que se espera la respuesta de dakd antes de decir «no disponible ahora».
pub const ESPERA_RESPUESTA_S: u64 = 5;
/// Largo máximo de un id que se copia al portapapeles.
const MAX_ID: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Efecto {
    Nada,
    /// Pedir a `dakd` las esperas de `slug` (`Tipo::PedirEsperas`).
    Pedir { solicitud: u32, slug: String },
    Cerrar,
    /// Copiar este id al portapapeles (ya validado: solo letras, cifras y `._:-`).
    Copiar { id: String },
}

#[derive(Debug)]
struct Datos {
    items: Vec<EsperaItem>,
    total: u32,
    error: Option<String>,
}

#[derive(Debug)]
struct Abierta {
    nombre: String,
    solicitud: u32,
    datos: Option<Datos>,
    indice: usize,
    /// La respuesta no llegó a tiempo.
    sin_tiempo: bool,
}

#[derive(Debug, Default)]
pub struct ListaEsperas {
    abierta: Option<Abierta>,
    siguiente: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilaVista {
    pub id: String,
    pub titulo: String,
    /// `6 d`, `hoy` o vacío si no se sabe.
    pub dias: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vista {
    pub nombre: String,
    pub cargando: bool,
    pub filas: Vec<FilaVista>,
    pub indice: usize,
    pub aviso: Option<String>,
    /// Cuántas más hay que no caben en la lista.
    pub mas: u32,
}

/// Un id que se puede copiar sin riesgo: sin espacios, saltos ni nada que un shell interprete al pegar.
fn id_copiable(id: &str) -> bool {
    !id.is_empty() && id.chars().count() <= MAX_ID && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-'))
}

fn dias_texto(d: Option<u32>) -> String {
    match d {
        None => String::new(),
        Some(0) => "hoy".to_string(),
        Some(n) => format!("{n} d"),
    }
}

impl ListaEsperas {
    pub fn abierta(&self) -> bool {
        self.abierta.is_some()
    }

    /// ¿La ventana se queda con todas las teclas? Sí mientras esté abierta.
    pub fn consume_teclas(&self) -> bool {
        self.abierta()
    }

    /// Abre la lista de `slug` y pide sus esperas. Si ya había una abierta, la sustituye.
    pub fn abrir(&mut self, slug: &str, nombre: &str) -> Efecto {
        self.siguiente += 1;
        let solicitud = self.siguiente;
        self.abierta = Some(Abierta { nombre: nombre.to_string(), solicitud, datos: None, indice: 0, sin_tiempo: false });
        Efecto::Pedir { solicitud, slug: slug.to_string() }
    }

    pub fn cerrar(&mut self) {
        self.abierta = None;
    }

    /// Respuesta de `dakd`. `true` si era la de la lista abierta (hay que repintar).
    pub fn recibir(&mut self, r: &RespuestaEsperas) -> bool {
        let Some(a) = self.abierta.as_mut().filter(|a| a.solicitud == r.solicitud) else { return false };
        let mut items = r.items.clone();
        items.truncate(MAX_FILAS);
        a.datos = Some(Datos { items, total: r.total, error: r.error.clone() });
        a.sin_tiempo = false;
        a.indice = 0;
        a.sin_tiempo = false;
        true
    }

    /// Pasaron `ESPERA_RESPUESTA_S` sin respuesta a la solicitud `solicitud`: se deja de «cargar» y se dice que no
    /// está disponible. `true` si cambió algo (la lista abierta era esa y seguía esperando).
    pub fn caducar(&mut self, solicitud: u32) -> bool {
        let Some(a) = self.abierta.as_mut().filter(|a| a.solicitud == solicitud && a.datos.is_none()) else { return false };
        a.datos = Some(Datos { items: vec![], total: 0, error: Some(String::new()) });
        a.sin_tiempo = true;
        true
    }

    fn id_de(a: &Abierta, i: usize) -> Option<String> {
        let id = &a.datos.as_ref()?.items.get(i)?.id;
        id_copiable(id).then(|| id.clone())
    }

    /// Tecla con la lista abierta. Las flechas dan la vuelta; Enter copia el id (un Enter mantenido, no).
    pub fn tecla(&mut self, key: &str, repetida: bool) -> Efecto {
        let Some(a) = self.abierta.as_mut() else { return Efecto::Nada };
        let n = a.datos.as_ref().map_or(0, |d| d.items.len());
        match key {
            "escape" => {
                self.abierta = None;
                Efecto::Cerrar
            }
            "down" | "up" if n > 0 => {
                a.indice = if key == "down" { (a.indice + 1) % n } else { (a.indice + n - 1) % n };
                Efecto::Nada
            }
            "enter" if !repetida => Self::id_de(a, a.indice).map_or(Efecto::Nada, |id| Efecto::Copiar { id }),
            _ => Efecto::Nada,
        }
    }

    /// Clic en la fila `i`: copia su id.
    pub fn elegir(&mut self, i: usize) -> Efecto {
        let Some(a) = self.abierta.as_mut() else { return Efecto::Nada };
        match Self::id_de(a, i) {
            Some(id) => {
                a.indice = i;
                Efecto::Copiar { id }
            }
            None => Efecto::Nada,
        }
    }

    pub fn vista(&self) -> Option<Vista> {
        let a = self.abierta.as_ref()?;
        let Some(d) = &a.datos else {
            return Some(Vista { nombre: a.nombre.clone(), cargando: true, filas: vec![], indice: 0, aviso: None, mas: 0 });
        };
        let filas: Vec<FilaVista> = d
            .items
            .iter()
            .map(|i| {
                let t = crate::saneado::sanear(&i.titulo, None);
                let t = t.trim();
                FilaVista {
                    id: crate::saneado::sanear(&i.id, None),
                    titulo: if t.is_empty() { "(sin t\u{ed}tulo)".to_string() } else { t.to_string() },
                    dias: dias_texto(i.dias),
                }
            })
            .collect();
        let aviso = match (&d.error, filas.is_empty()) {
            (Some(_), _) if a.sin_tiempo => Some("No disponible ahora: dakd no contest\u{f3} a tiempo".to_string()),
            (Some(e), _) => Some(format!("No se pudo leer lo que te espera: {}", crate::saneado::sanear(e, None))),
            (None, true) => Some("Ahora no te espera nada aqu\u{ed}".to_string()),
            (None, false) => None,
        };
        let mas = d.total.saturating_sub(filas.len() as u32);
        Some(Vista { nombre: a.nombre.clone(), cargando: false, filas, indice: a.indice, aviso, mas })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dak_trama::{EsperaItem, RespuestaEsperas};

    fn item(id: &str, titulo: &str, dias: Option<u32>) -> EsperaItem {
        EsperaItem { id: id.into(), titulo: titulo.into(), dias }
    }

    fn respuesta(solicitud: u32, items: Vec<EsperaItem>) -> RespuestaEsperas {
        RespuestaEsperas { solicitud, slug: "aurora".into(), error: None, total: items.len() as u32, items }
    }

    fn abierta_con(items: Vec<EsperaItem>) -> ListaEsperas {
        let mut l = ListaEsperas::default();
        let Efecto::Pedir { solicitud, .. } = l.abrir("aurora", "Aurora") else { panic!("deberia pedir") };
        assert!(l.recibir(&respuesta(solicitud, items)));
        l
    }

    #[test]
    fn abrir_pide_las_esperas_y_se_queda_con_las_teclas() {
        let mut l = ListaEsperas::default();
        assert!(!l.abierta() && !l.consume_teclas());
        assert_eq!(l.abrir("aurora", "Aurora"), Efecto::Pedir { solicitud: 1, slug: "aurora".into() });
        assert!(l.abierta() && l.consume_teclas());
        let v = l.vista().unwrap();
        assert!(v.cargando && v.filas.is_empty() && v.nombre == "Aurora");
        // Otra apertura pide con otra solicitud.
        assert_eq!(l.abrir("brisa", "Brisa"), Efecto::Pedir { solicitud: 2, slug: "brisa".into() });
    }

    #[test]
    fn una_respuesta_de_otra_solicitud_se_ignora() {
        let mut l = ListaEsperas::default();
        let Efecto::Pedir { solicitud, .. } = l.abrir("aurora", "Aurora") else { panic!() };
        assert!(!l.recibir(&respuesta(solicitud + 7, vec![item("T-1", "x", None)])));
        assert!(l.vista().unwrap().cargando);
        let mut cerrada = ListaEsperas::default();
        assert!(!cerrada.recibir(&respuesta(1, vec![])));
    }

    #[test]
    fn las_filas_llevan_id_titulo_saneado_y_dias() {
        let l = abierta_con(vec![item("T-1", "Revisar\u{1b}[31m el contrato\u{202e}", Some(6)), item("T-2", "Hoy mismo", Some(0)), item("T-3", "Sin dias", None), item("T-4", "  ", Some(1))]);
        let v = l.vista().unwrap();
        assert!(!v.cargando);
        let f: Vec<(&str, &str, &str)> = v.filas.iter().map(|f| (f.id.as_str(), f.titulo.as_str(), f.dias.as_str())).collect();
        assert_eq!(f, [("T-1", "Revisar[31m el contrato", "6 d"), ("T-2", "Hoy mismo", "hoy"), ("T-3", "Sin dias", ""), ("T-4", "(sin t\u{ed}tulo)", "1 d")]);
        assert_eq!(v.indice, 0);
    }

    #[test]
    fn las_flechas_dan_la_vuelta_y_enter_copia_el_id_sin_cerrar() {
        let mut l = abierta_con(vec![item("T-1", "a", None), item("T-2", "b", None), item("T-3", "c", None)]);
        assert_eq!(l.tecla("down", false), Efecto::Nada);
        assert_eq!(l.vista().unwrap().indice, 1);
        l.tecla("up", false);
        l.tecla("up", false);
        assert_eq!(l.vista().unwrap().indice, 2, "da la vuelta por arriba");
        l.tecla("down", false);
        assert_eq!(l.vista().unwrap().indice, 0, "y por abajo");
        l.tecla("down", false);
        assert_eq!(l.tecla("enter", false), Efecto::Copiar { id: "T-2".into() });
        assert!(l.abierta(), "copiar no cierra: se pueden copiar varios");
        assert_eq!(l.tecla("enter", true), Efecto::Nada, "un Enter mantenido no copia");
    }

    #[test]
    fn el_clic_en_una_fila_copia_su_id() {
        let mut l = abierta_con(vec![item("T-1", "a", None), item("T-2", "b", None)]);
        assert_eq!(l.elegir(1), Efecto::Copiar { id: "T-2".into() });
        assert_eq!(l.elegir(9), Efecto::Nada);
    }

    #[test]
    fn un_id_raro_no_llega_al_portapapeles() {
        // Un salto de linea en el portapapeles podria ejecutarse al pegar en un shell.
        for malo in ["T-1\nrm -rf ~", "T 1", "T-1;ls", "", "$(x)", "T\u{7}1"] {
            let mut l = abierta_con(vec![item(malo, "x", None)]);
            assert_eq!(l.tecla("enter", false), Efecto::Nada, "{malo:?}");
        }
        let mut l = abierta_con(vec![item("TK-0102.a_b:c", "x", None)]);
        assert_eq!(l.tecla("enter", false), Efecto::Copiar { id: "TK-0102.a_b:c".into() });
        let largo = "a".repeat(200);
        let mut l = abierta_con(vec![item(&largo, "x", None)]);
        assert_eq!(l.tecla("enter", false), Efecto::Nada);
    }

    #[test]
    fn esc_cierra_y_cerrada_no_consume() {
        let mut l = abierta_con(vec![item("T-1", "a", None)]);
        assert_eq!(l.tecla("escape", false), Efecto::Cerrar);
        assert!(!l.abierta() && !l.consume_teclas());
        assert_eq!(l.tecla("enter", false), Efecto::Nada);
        l.cerrar();
    }

    #[test]
    fn sin_nada_o_con_error_avisa() {
        let l = abierta_con(vec![]);
        assert_eq!(l.vista().unwrap().aviso.as_deref(), Some("Ahora no te espera nada aqu\u{ed}"));
        let mut l = ListaEsperas::default();
        let Efecto::Pedir { solicitud, .. } = l.abrir("aurora", "Aurora") else { panic!() };
        l.recibir(&RespuestaEsperas { solicitud, slug: "aurora".into(), error: Some("gestor: tiempo agotado".into()), total: 0, items: vec![] });
        let a = l.vista().unwrap().aviso.unwrap();
        assert!(a.contains("No se pudo leer") && a.contains("tiempo agotado"), "{a}");
        assert_eq!(l.tecla("enter", false), Efecto::Nada, "nada que copiar");
    }

    #[test]
    fn sin_respuesta_a_tiempo_dice_no_disponible_ahora_en_vez_de_cargar_para_siempre() {
        assert_eq!(ESPERA_RESPUESTA_S, 5);
        let mut l = ListaEsperas::default();
        let Efecto::Pedir { solicitud, .. } = l.abrir("aurora", "Aurora") else { panic!() };
        assert!(l.vista().unwrap().cargando);
        assert!(!l.caducar(solicitud + 1), "el temporizador de otra solicitud no cuenta");
        assert!(l.vista().unwrap().cargando);
        assert!(l.caducar(solicitud));
        let v = l.vista().unwrap();
        assert!(!v.cargando);
        assert_eq!(v.aviso.as_deref(), Some("No disponible ahora: dakd no contest\u{f3} a tiempo"));
        assert_eq!(l.tecla("enter", false), Efecto::Nada);
        // Si la respuesta llega tarde, se acepta.
        assert!(l.recibir(&respuesta(solicitud, vec![item("T-1", "x", None)])));
        assert_eq!(l.vista().unwrap().filas.len(), 1);
        // Con los datos ya recibidos o cerrada, caducar no hace nada.
        assert!(!l.caducar(solicitud));
        l.cerrar();
        assert!(!l.caducar(solicitud));
    }

    #[test]
    fn si_hay_mas_de_las_que_caben_lo_dice() {
        let mut l = ListaEsperas::default();
        let Efecto::Pedir { solicitud, .. } = l.abrir("aurora", "Aurora") else { panic!() };
        let items: Vec<EsperaItem> = (0..30).map(|i| item(&format!("T-{i}"), "x", None)).collect();
        l.recibir(&RespuestaEsperas { solicitud, slug: "aurora".into(), error: None, total: 41, items });
        let v = l.vista().unwrap();
        assert_eq!((v.filas.len(), v.mas), (30, 11));
    }
}

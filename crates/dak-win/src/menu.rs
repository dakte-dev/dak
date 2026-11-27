//! Menú contextual (clic derecho o Menú / Mayús+F10): máquina de estados pura, sin GPUI. La ventana le
//! pasa teclas, clics y el ratón, y ejecuta el `Efecto` que devuelve. Abierto, se queda con todas las
//! teclas (ninguna llega al shell). Las entradas que no aplican se muestran desactivadas, no se ocultan.
//!
//! Medidas del menú: contenedor de 262 px, entradas de 30 px, radio 12 y una sola sombra.

use crate::iconos::Icono;

/// Ancho del menú.
pub const ANCHO: f32 = 262.0;
pub const ALTO_ITEM: f32 = 30.0;
pub const ALTO_SEP: f32 = 9.0;
/// Alto de la cabecera (nombre y detalle).
pub const CABECERA: f32 = 34.0;
/// Relleno arriba y abajo de la lista.
pub const RELLENO: f32 = 6.0;
/// Margen mínimo con el borde de la ventana.
const MARGEN: f32 = 4.0;

/// Qué se eligió en el menú.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accion {
    // Proyecto
    IrAPestana,
    NuevaConversacion,
    Retomar,
    VerEsperas,
    AbrirCarpeta,
    CopiarRuta,
    Fijar,
    Soltar,
    CerrarSesion,
    // Pestaña
    Renombrar,
    DividirDerecha,
    DividirAbajo,
    CerrarPestana,
    // Otras sesiones
    Ir,
    GuardarProyecto,
    CerrarOtra,
}

/// Sobre qué se abrió el menú.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Objetivo {
    /// Un proyecto (por su slug).
    Proyecto { slug: String },
    /// Una pestaña, por un panel local suyo (una identidad: las posiciones cambian con cada `Estado`).
    Pestana { panel: u32 },
    /// Una «otra sesión», por el id de su panel en dakd (misma razón).
    /// `session_id`: la sesión de dakd que la representa (puede no tener panel en esta ventana).
    Otra { panel: u32, session_id: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entrada {
    pub accion: Accion,
    pub texto: String,
    /// Atajo que existe de verdad en la ventana (no se enseñan atajos que no hay).
    pub atajo: Option<&'static str>,
    pub icono: Icono,
    /// Se pinta en rojo (cerrar).
    pub peligro: bool,
    pub activa: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Entrada(Entrada),
    Separador,
}

fn e(accion: Accion, texto: &str, icono: Icono, atajo: Option<&'static str>, activa: bool) -> Item {
    Item::Entrada(Entrada { accion, texto: texto.to_string(), atajo, icono, peligro: false, activa })
}

fn peligro(accion: Accion, texto: &str, icono: Icono, activa: bool) -> Item {
    Item::Entrada(Entrada { accion, texto: texto.to_string(), atajo: None, icono, peligro: true, activa })
}

/// Lo que el menú de un proyecto necesita saber de ella.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextoProyecto {
    pub nombre: String,
    /// `Sonnet · te necesita`: el detalle de la cabecera.
    pub detalle: String,
    /// Posición (desde 0) de su pestaña en esta ventana, si vive aquí.
    pub pestana: Option<usize>,
    /// Tarjetas que le esperan al usuario.
    pub esperas: u32,
    pub fijada: bool,
    /// Se conoce su carpeta (workspace).
    pub carpeta: bool,
    /// Tiene sesión viva en una pestaña de esta ventana.
    pub vive_en_dak: bool,
    /// La fuente de proyectos da lo que espera cada uno (orden externa): sin ella no hay «Ver lo que te espera».
    pub esperas_disponibles: bool,
}

/// Atajo de la pestaña `i` (`Ctrl 1`…`Ctrl 9`); no hay más allá de la novena.
fn atajo_pestana(i: usize) -> Option<&'static str> {
    ["Ctrl 1", "Ctrl 2", "Ctrl 3", "Ctrl 4", "Ctrl 5", "Ctrl 6", "Ctrl 7", "Ctrl 8", "Ctrl 9"].get(i).copied()
}

/// Entradas del menú de un proyecto: ir a su pestaña, conversación nueva, retomar, lo que espera, carpeta,
/// copiar ruta, fijar y cerrar sesión (solo si vive en Dak).
pub fn items_proyecto(c: &ContextoProyecto) -> Vec<Item> {
    let esperas = if c.esperas > 0 { format!("Ver lo que te espera ({})", c.esperas) } else { "Ver lo que te espera".to_string() };
    let mut v = vec![
        e(Accion::IrAPestana, "Ir a su pesta\u{f1}a", Icono::Ir, c.pestana.and_then(atajo_pestana), c.pestana.is_some()),
        e(Accion::NuevaConversacion, "Abrir conversaci\u{f3}n nueva", Icono::Chat, None, true),
        e(Accion::Retomar, "Retomar\u{2026}", Icono::Retomar, None, true),
    ];
    if c.esperas_disponibles {
        v.push(e(Accion::VerEsperas, &esperas, Icono::Ojo, None, c.esperas > 0));
    }
    v.extend([
        Item::Separador,
        e(Accion::AbrirCarpeta, "Abrir carpeta en el Explorador", Icono::Carpeta, None, c.carpeta),
        e(Accion::CopiarRuta, "Copiar ruta", Icono::Copiar, None, c.carpeta),
        Item::Separador,
        if c.fijada { e(Accion::Soltar, "Quitar de arriba", Icono::Pin, None, true) } else { e(Accion::Fijar, "Fijar arriba", Icono::Pin, None, true) },
        Item::Separador,
        peligro(Accion::CerrarSesion, "Cerrar sesi\u{f3}n", Icono::Cerrar, c.vive_en_dak),
    ]);
    v
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextoPestana {
    pub nombre: String,
    /// Posición (desde 0).
    pub indice: usize,
}

/// Entradas del menú de una pestaña. «Mover a ventana nueva» no está: no hay varias ventanas.
pub fn items_pestana(_c: &ContextoPestana) -> Vec<Item> {
    vec![
        e(Accion::Renombrar, "Renombrar", Icono::Lapiz, None, true),
        e(Accion::DividirDerecha, "Dividir a la derecha", Icono::DividirDerecha, Some("Ctrl Shift D"), true),
        e(Accion::DividirAbajo, "Dividir abajo", Icono::DividirAbajo, Some("Ctrl Shift E"), true),
        Item::Separador,
        peligro(Accion::CerrarPestana, "Cerrar", Icono::Cerrar, true),
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextoOtra {
    pub nombre: String,
    /// Corre en un panel de esta ventana (sin él no se puede ir, renombrar ni cerrar desde aquí).
    pub tiene_panel: bool,
    /// La lista de proyectos es la de `config.toml` (no la de una orden externa): se puede guardar la sesión como proyecto.
    pub puede_guardar: bool,
    /// Se conoce la sesión de dakd (de ella sale la carpeta que se guarda).
    pub tiene_sesion: bool,
}

/// Entradas del menú de una sesión de «Otras sesiones».
pub fn items_otra(c: &ContextoOtra) -> Vec<Item> {
    let mut v = vec![e(Accion::Ir, "Ir", Icono::Ir, None, c.tiene_panel), e(Accion::Renombrar, "Renombrar", Icono::Lapiz, None, c.tiene_panel), Item::Separador];
    if c.puede_guardar {
        v.push(e(Accion::GuardarProyecto, "Guardar como proyecto", Icono::Mas, None, c.tiene_sesion));
        v.push(Item::Separador);
    }
    v.push(peligro(Accion::CerrarOtra, "Cerrar", Icono::Cerrar, c.tiene_panel));
    v
}

/// Cabecera del menú de un proyecto: nombre y detalle.
pub fn cabecera_proyecto(nombre: &str, detalle: &str) -> (String, String) {
    (nombre.to_string(), detalle.to_string())
}

/// Cabecera del menú de una pestaña: `Pestaña · Nombre` y su atajo.
pub fn cabecera_pestana(nombre: &str, indice: usize) -> (String, String) {
    (format!("Pesta\u{f1}a \u{b7} {nombre}"), atajo_pestana(indice).unwrap_or_default().to_string())
}

/// Lo que la ventana debe hacer tras una tecla o un clic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Efecto {
    Nada,
    /// Cerrar sin elegir.
    Cerrar,
    /// Se eligió una entrada: el menú ya se cerró.
    Ejecutar(Objetivo, Accion),
}

#[derive(Debug)]
struct Abierto {
    objetivo: Objetivo,
    cabecera: (String, String),
    items: Vec<Item>,
    indice: Option<usize>,
    pos: (f32, f32),
}

#[derive(Debug, Default)]
pub struct Menu {
    abierto: Option<Abierto>,
}

/// Lo que se pinta.
#[derive(Debug, Clone, PartialEq)]
pub struct VistaMenu {
    pub cabecera: (String, String),
    pub items: Vec<Item>,
    pub indice: Option<usize>,
    /// Esquina superior izquierda, ya dentro de la ventana.
    pub pos: (f32, f32),
}

fn activa(i: &Item) -> bool {
    matches!(i, Item::Entrada(e) if e.activa)
}

/// Alto del menú con esas entradas.
pub fn alto(items: &[Item]) -> f32 {
    let ents = items.iter().filter(|i| matches!(i, Item::Entrada(_))).count() as f32;
    let seps = items.iter().filter(|i| matches!(i, Item::Separador)).count() as f32;
    CABECERA + ents * ALTO_ITEM + seps * ALTO_SEP + 2.0 * RELLENO
}

/// Esquina del menú que se abre en `pos` (el clic) sin salirse de una ventana de `ventana` px.
pub fn ubicar(pos: (f32, f32), alto: f32, ventana: (f32, f32)) -> (f32, f32) {
    let x = pos.0.min(ventana.0 - ANCHO - 2.0 * MARGEN).max(MARGEN);
    let y = pos.1.min(ventana.1 - alto - 2.0 * MARGEN).max(MARGEN);
    (x, y)
}

impl Menu {
    pub fn abierto(&self) -> bool {
        self.abierto.is_some()
    }

    /// ¿La ventana se queda con todas las teclas? Sí mientras esté abierto.
    pub fn consume_teclas(&self) -> bool {
        self.abierto()
    }

    /// Entrada seleccionada, si hay menú y alguna entrada activa.
    #[cfg(test)]
    pub fn indice(&self) -> Option<usize> {
        self.abierto.as_ref()?.indice
    }

    /// Abre el menú (sustituye a otro abierto) con la primera entrada activa seleccionada.
    pub fn abrir(&mut self, objetivo: Objetivo, cabecera: (String, String), items: Vec<Item>, pos: (f32, f32)) {
        let indice = items.iter().position(activa);
        self.abierto = Some(Abierto { objetivo, cabecera, items, indice, pos });
    }

    pub fn cerrar(&mut self) {
        self.abierto = None;
    }

    pub fn vista(&self) -> Option<VistaMenu> {
        let a = self.abierto.as_ref()?;
        Some(VistaMenu { cabecera: a.cabecera.clone(), items: a.items.clone(), indice: a.indice, pos: a.pos })
    }

    /// El ratón pasa por la entrada `i`: se selecciona si es activa.
    pub fn pasar(&mut self, i: usize) {
        if let Some(a) = self.abierto.as_mut().filter(|a| a.items.get(i).is_some_and(activa)) {
            a.indice = Some(i);
        }
    }

    fn ejecutar(&mut self, i: usize) -> Efecto {
        let Some(a) = self.abierto.as_ref() else { return Efecto::Nada };
        match a.items.get(i) {
            Some(Item::Entrada(e)) if e.activa => {
                let (objetivo, accion) = (a.objetivo.clone(), e.accion);
                self.abierto = None;
                Efecto::Ejecutar(objetivo, accion)
            }
            _ => Efecto::Nada,
        }
    }

    /// Clic en la entrada `i`: solo las activas se eligen (un clic en un separador o en una entrada
    /// desactivada no cierra el menú).
    pub fn elegir(&mut self, i: usize) -> Efecto {
        self.ejecutar(i)
    }

    /// Tecla con el menú abierto (`key` como la entrega GPUI; `repetida`: autorrepetición). Las flechas
    /// saltan separadores y entradas desactivadas y dan la vuelta; un Enter mantenido no ejecuta.
    pub fn tecla(&mut self, key: &str, repetida: bool) -> Efecto {
        let Some(a) = self.abierto.as_mut() else { return Efecto::Nada };
        let activas: Vec<usize> = (0..a.items.len()).filter(|&i| activa(&a.items[i])).collect();
        match key {
            "escape" => {
                self.abierto = None;
                Efecto::Cerrar
            }
            "down" | "up" if !activas.is_empty() => {
                let pos = a.indice.and_then(|i| activas.iter().position(|&x| x == i));
                let n = activas.len();
                let nueva = match (key, pos) {
                    ("down", Some(p)) => (p + 1) % n,
                    ("down", None) => 0,
                    (_, Some(p)) => (p + n - 1) % n,
                    (_, None) => n - 1,
                };
                a.indice = Some(activas[nueva]);
                Efecto::Nada
            }
            "home" if !activas.is_empty() => {
                a.indice = Some(activas[0]);
                Efecto::Nada
            }
            "end" if !activas.is_empty() => {
                a.indice = activas.last().copied();
                Efecto::Nada
            }
            "enter" if !repetida => match a.indice {
                Some(i) => self.ejecutar(i),
                None => Efecto::Nada,
            },
            _ => Efecto::Nada,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proyecto() -> ContextoProyecto {
        ContextoProyecto { nombre: "Brisa".into(), detalle: "Sonnet \u{b7} te necesita".into(), pestana: Some(1), esperas: 1, fijada: false, carpeta: true, vive_en_dak: true, esperas_disponibles: true }
    }

    fn textos(v: &[Item]) -> Vec<String> {
        v.iter().map(|i| match i {
            Item::Entrada(e) => e.texto.clone(),
            Item::Separador => "---".to_string(),
        }).collect()
    }

    fn entrada(v: &[Item], a: Accion) -> &Entrada {
        v.iter().find_map(|i| match i {
            Item::Entrada(e) if e.accion == a => Some(e),
            _ => None,
        }).unwrap_or_else(|| panic!("falta {a:?}"))
    }

    #[test]
    fn el_menu_de_una_proyecto_viva_en_dak_lleva_todo_lo_del_plan() {
        let v = items_proyecto(&proyecto());
        assert_eq!(
            textos(&v),
            ["Ir a su pesta\u{f1}a", "Abrir conversaci\u{f3}n nueva", "Retomar\u{2026}", "Ver lo que te espera (1)", "---", "Abrir carpeta en el Explorador", "Copiar ruta", "---", "Fijar arriba", "---", "Cerrar sesi\u{f3}n"]
        );
        assert!(v.iter().all(|i| matches!(i, Item::Separador) || entrada_activa(i)), "todo activo si el proyecto vive en Dak y tiene carpeta");
        assert_eq!(entrada(&v, Accion::IrAPestana).atajo, Some("Ctrl 2"), "el atajo real de su pesta\u{f1}a");
        assert!(entrada(&v, Accion::CerrarSesion).peligro);
        assert!(!entrada(&v, Accion::Retomar).peligro);
    }

    fn entrada_activa(i: &Item) -> bool {
        matches!(i, Item::Entrada(e) if e.activa)
    }

    #[test]
    fn las_entradas_que_no_aplican_se_desactivan_no_se_ocultan() {
        let c = ContextoProyecto { pestana: None, esperas: 0, carpeta: false, vive_en_dak: false, ..proyecto() };
        let v = items_proyecto(&c);
        assert_eq!(v.len(), items_proyecto(&proyecto()).len(), "mismas entradas");
        assert!(!entrada(&v, Accion::IrAPestana).activa);
        assert!(!entrada(&v, Accion::CerrarSesion).activa, "solo se cierra una sesion que vive en Dak");
        assert!(!entrada(&v, Accion::AbrirCarpeta).activa && !entrada(&v, Accion::CopiarRuta).activa);
        assert!(!entrada(&v, Accion::VerEsperas).activa);
        assert_eq!(entrada(&v, Accion::VerEsperas).texto, "Ver lo que te espera", "sin numero si no hay nada");
        // Sin sesion viva sigue pudiendo abrir una conversacion nueva y retomar.
        assert!(entrada(&v, Accion::NuevaConversacion).activa && entrada(&v, Accion::Retomar).activa);
        assert_eq!(entrada(&v, Accion::IrAPestana).atajo, None);
    }

    #[test]
    fn sin_fuente_externa_no_hay_ver_lo_que_te_espera() {
        let v = items_proyecto(&ContextoProyecto { esperas_disponibles: false, ..proyecto() });
        assert!(v.iter().all(|i| !matches!(i, Item::Entrada(e) if e.accion == Accion::VerEsperas)));
        assert!(textos(&v).iter().all(|t| !t.contains("espera")), "{:?}", textos(&v));
        assert_eq!(v.len(), items_proyecto(&proyecto()).len() - 1, "solo falta esa entrada");
    }

    #[test]
    fn fijar_alterna_con_quitar() {
        let v = items_proyecto(&ContextoProyecto { fijada: true, ..proyecto() });
        assert_eq!(entrada(&v, Accion::Soltar).texto, "Quitar de arriba");
        assert!(v.iter().all(|i| !matches!(i, Item::Entrada(e) if e.accion == Accion::Fijar)));
        let v = items_proyecto(&proyecto());
        assert_eq!(entrada(&v, Accion::Fijar).texto, "Fijar arriba");
    }

    #[test]
    fn el_menu_de_una_pestana() {
        let v = items_pestana(&ContextoPestana { nombre: "Brisa".into(), indice: 1 });
        assert_eq!(textos(&v), ["Renombrar", "Dividir a la derecha", "Dividir abajo", "---", "Cerrar"]);
        // F2 sin modificadores es de los programas de la terminal (mc, htop): no se roba. Se renombra con el menu o con doble clic.
        assert_eq!(entrada(&v, Accion::Renombrar).atajo, None);
        assert_eq!(entrada(&v, Accion::DividirDerecha).atajo, Some("Ctrl Shift D"), "es el atajo real de la ventana");
        assert_eq!(entrada(&v, Accion::DividirAbajo).atajo, Some("Ctrl Shift E"));
        assert!(entrada(&v, Accion::CerrarPestana).peligro);
        assert!(v.iter().all(|i| matches!(i, Item::Separador) || entrada_activa(i)));
    }

    #[test]
    fn el_menu_de_otras_sesiones() {
        let v = items_otra(&ContextoOtra { nombre: "pruebas-api".into(), tiene_panel: true, puede_guardar: false, tiene_sesion: true });
        assert_eq!(textos(&v), ["Ir", "Renombrar", "---", "Cerrar"]);
        assert!(v.iter().all(|i| matches!(i, Item::Separador) || entrada_activa(i)));
        assert!(entrada(&v, Accion::CerrarOtra).peligro);
        // Una sesion sin panel en esta ventana no se puede ir, renombrar ni cerrar desde aqui.
        let v = items_otra(&ContextoOtra { nombre: "x".into(), tiene_panel: false, puede_guardar: false, tiene_sesion: false });
        assert!(v.iter().all(|i| matches!(i, Item::Separador) || !entrada_activa(i)));
    }

    #[test]
    fn otras_sesiones_ofrecen_guardar_como_proyecto_si_la_lista_es_de_config() {
        let c = ContextoOtra { nombre: "tienda".into(), tiene_panel: true, puede_guardar: true, tiene_sesion: true };
        let v = items_otra(&c);
        assert_eq!(textos(&v), ["Ir", "Renombrar", "---", "Guardar como proyecto", "---", "Cerrar"]);
        assert!(entrada(&v, Accion::GuardarProyecto).activa);
        assert!(!entrada(&v, Accion::GuardarProyecto).peligro);
        // Una sesion que corre fuera de Dak (sin panel) tambien se puede guardar: basta con conocer su sesion.
        let v = items_otra(&ContextoOtra { tiene_panel: false, ..c.clone() });
        assert!(entrada(&v, Accion::GuardarProyecto).activa && !entrada(&v, Accion::Ir).activa);
        // Sin sesion conocida no hay carpeta que guardar.
        let v = items_otra(&ContextoOtra { tiene_sesion: false, ..c });
        assert!(!entrada(&v, Accion::GuardarProyecto).activa);
    }

    #[test]
    fn la_cabecera_dice_quien_es() {
        assert_eq!(cabecera_proyecto("Brisa", "Sonnet \u{b7} te necesita"), ("Brisa".to_string(), "Sonnet \u{b7} te necesita".to_string()));
        assert_eq!(cabecera_pestana("Brisa", 1), ("Pesta\u{f1}a \u{b7} Brisa".to_string(), "Ctrl 2".to_string()));
        assert_eq!(cabecera_pestana("Z", 9), ("Pesta\u{f1}a \u{b7} Z".to_string(), String::new()), "solo hay atajo hasta la 9");
    }

    fn abierto(items: Vec<Item>) -> Menu {
        let mut m = Menu::default();
        m.abrir(Objetivo::Proyecto { slug: "brisa".into() }, ("Brisa".into(), "x".into()), items, (100.0, 50.0));
        m
    }

    #[test]
    fn abrir_deja_seleccionada_la_primera_activa() {
        let mut v = items_proyecto(&ContextoProyecto { pestana: None, vive_en_dak: false, ..proyecto() });
        // La primera (Ir a su pestana) esta desactivada: empieza en «Abrir conversacion nueva».
        let m = abierto(std::mem::take(&mut v));
        assert!(m.abierto());
        assert_eq!(m.indice(), Some(1));
        assert_eq!(Menu::default().indice(), None);
    }

    #[test]
    fn las_flechas_saltan_separadores_y_desactivadas_y_dan_la_vuelta() {
        let mut m = abierto(items_proyecto(&ContextoProyecto { pestana: None, esperas: 0, carpeta: false, vive_en_dak: false, ..proyecto() }));
        // Activas: 1 nueva, 2 retomar, 8 fijar (3 ver esperas, 5-6 carpeta/copiar y 10 cerrar estan desactivadas).
        let mut vistos = vec![m.indice().unwrap()];
        for _ in 0..3 {
            assert_eq!(m.tecla("down", false), Efecto::Nada);
            vistos.push(m.indice().unwrap());
        }
        assert_eq!(vistos, [1, 2, 8, 1], "salta lo desactivado y los separadores y da la vuelta");
        m.tecla("up", false);
        assert_eq!(m.indice(), Some(8), "arriba desde la primera da la vuelta a la ultima activa");
        m.tecla("home", false);
        assert_eq!(m.indice(), Some(1));
        m.tecla("end", false);
        assert_eq!(m.indice(), Some(8));
    }

    #[test]
    fn enter_ejecuta_la_seleccionada_y_cierra() {
        let mut m = abierto(items_proyecto(&proyecto()));
        m.tecla("down", false);
        let e = m.tecla("enter", false);
        assert_eq!(e, Efecto::Ejecutar(Objetivo::Proyecto { slug: "brisa".into() }, Accion::NuevaConversacion));
        assert!(!m.abierto(), "ejecutar cierra el menu");
        assert_eq!(m.tecla("enter", false), Efecto::Nada, "cerrado no hace nada");
    }

    #[test]
    fn un_enter_mantenido_no_ejecuta() {
        let mut m = abierto(items_proyecto(&proyecto()));
        assert_eq!(m.tecla("enter", true), Efecto::Nada);
        assert!(m.abierto());
    }

    #[test]
    fn escape_cierra_y_otras_teclas_no_hacen_nada() {
        let mut m = abierto(items_proyecto(&proyecto()));
        for k in ["a", "tab", "left", "space", "f2"] {
            assert_eq!(m.tecla(k, false), Efecto::Nada, "{k}");
            assert!(m.abierto(), "{k}");
        }
        assert_eq!(m.tecla("escape", false), Efecto::Cerrar);
        assert!(!m.abierto());
    }

    #[test]
    fn el_clic_solo_elige_entradas_activas() {
        let mut m = abierto(items_proyecto(&ContextoProyecto { carpeta: false, ..proyecto() }));
        // 4 es el separador, 5 «Abrir carpeta» (desactivada), 99 no existe.
        for i in [4, 5, 99] {
            assert_eq!(m.elegir(i), Efecto::Nada, "{i}");
            assert!(m.abierto(), "un clic en {i} no cierra el menu");
        }
        assert_eq!(m.elegir(2), Efecto::Ejecutar(Objetivo::Proyecto { slug: "brisa".into() }, Accion::Retomar));
        assert!(!m.abierto());
    }

    #[test]
    fn pasar_el_raton_selecciona_solo_las_activas() {
        let mut m = abierto(items_proyecto(&ContextoProyecto { carpeta: false, ..proyecto() }));
        m.pasar(2);
        assert_eq!(m.indice(), Some(2));
        m.pasar(4);
        m.pasar(5);
        m.pasar(99);
        assert_eq!(m.indice(), Some(2), "ni separadores ni desactivadas ni fuera de rango");
    }

    #[test]
    fn el_menu_se_queda_con_todas_las_teclas_mientras_esta_abierto() {
        let mut m = Menu::default();
        assert!(!m.consume_teclas());
        m = abierto(items_proyecto(&proyecto()));
        assert!(m.consume_teclas());
        m.cerrar();
        assert!(!m.consume_teclas());
    }

    #[test]
    fn ubicar_mantiene_el_menu_dentro_de_la_ventana() {
        let (w, h) = (1600.0, 1000.0);
        let (mw, mh) = (ANCHO, 300.0);
        assert_eq!(ubicar((100.0, 100.0), mh, (w, h)), (100.0, 100.0));
        let (x, y) = ubicar((1590.0, 990.0), mh, (w, h));
        assert!(x + mw <= w - 4.0 && y + mh <= h - 4.0, "{x},{y}");
        let (x, y) = ubicar((-20.0, -20.0), mh, (w, h));
        assert!(x >= 4.0 && y >= 4.0);
        // Una ventana mas pequeña que el menu no da posiciones negativas.
        let (x, y) = ubicar((50.0, 50.0), mh, (200.0, 200.0));
        assert!(x >= 4.0 && y >= 4.0);
    }

    #[test]
    fn el_alto_cuenta_cabecera_entradas_y_separadores() {
        let v = items_proyecto(&proyecto());
        let n_ent = v.iter().filter(|i| matches!(i, Item::Entrada(_))).count() as f32;
        let n_sep = v.iter().filter(|i| matches!(i, Item::Separador)).count() as f32;
        assert_eq!(alto(&v), CABECERA + n_ent * ALTO_ITEM + n_sep * ALTO_SEP + 2.0 * RELLENO);
        assert_eq!(ANCHO, 262.0);
        assert_eq!(ALTO_ITEM, 30.0);
    }
}

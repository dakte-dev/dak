//! Confirmación de cerrar una sesión, un panel o una pestaña (máquina de estados pura): «¿Cerrar la sesión
//! de X? Se cerrará 1 panel · Enter cerrar · Esc cancelar». Nunca se cierra una sesión sin pasar por aquí.
//! Un Enter mantenido (autorrepetición) no confirma.
//!
//! Lo que se guarda al preguntar es una IDENTIDAD (slug del proyecto, id local de un panel, id de panel de
//! dakd), nunca una posición en una lista: las listas se reordenan con cada `Estado` y, entre pedir y
//! aceptar, otra sesión podría ocupar ese lugar. Al aceptar, la ventana vuelve a buscar la identidad con
//! las funciones de abajo y, si ya no existe, no cierra nada.

use dak_proto::TipoAgente;

/// Qué se pide cerrar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Que {
    /// Los paneles de las sesiones de un proyecto (por su slug); `paneles` son los ids locales que se dijeron en
    /// la pregunta: al aceptar solo se cierran esos (los que sigan existiendo), nunca otros que aparezcan después.
    Sesion { slug: String, nombre: String, paneles: Vec<u32> },
    /// La pestaña que contiene el panel local `panel`.
    Pestana { panel: u32, nombre: String },
    /// El panel local `panel` (Ctrl+Shift+W).
    Panel { panel: u32, nombre: String },
    /// La sesión de «Otras sesiones» que corre en el panel de dakd `panel`; `session_id`, la sesión que se
    /// preguntó (si se conocía): al aceptar debe seguir siendo esa.
    Otra { panel: u32, nombre: String, session_id: Option<String> },
}

#[derive(Debug, Default)]
pub struct ConfirmarCierre {
    pendiente: Option<Que>,
}

/// Nombre sin controles ni caracteres invisibles (puede venir de un título de terminal).
fn visible(nombre: &str) -> String {
    crate::saneado::sanear(nombre, None).trim().to_string()
}

/// La pregunta que se enseña.
pub fn pregunta(q: &Que) -> String {
    match q {
        Que::Sesion { nombre, paneles, .. } => {
            let paneles = paneles.len();
            let n = if paneles == 1 { "1 panel".to_string() } else { format!("{paneles} paneles") };
            format!("\u{bf}Cerrar la sesi\u{f3}n de {}? Se cerrar\u{e1} {n}", visible(nombre))
        }
        Que::Pestana { nombre, .. } => format!("\u{bf}Cerrar la pesta\u{f1}a {}?", visible(nombre)),
        Que::Panel { nombre, .. } => format!("\u{bf}Cerrar el panel {}?", visible(nombre)),
        Que::Otra { nombre, .. } => format!("\u{bf}Cerrar la sesi\u{f3}n {}?", visible(nombre)),
    }
}

/// Paneles que se cierran al aceptar «Cerrar sesión»: los que se dijeron al preguntar y siguen existiendo.
pub fn paneles_a_cerrar(guardados: &[u32], existentes: &[u32]) -> Vec<u32> {
    guardados.iter().copied().filter(|g| existentes.contains(g)).collect()
}

/// ¿Sigue siendo la misma «otra sesión» que se preguntó? Con id guardado, el de ahora debe coincidir; sin él
/// (solo se conocía el panel) vale la identidad del panel.
pub fn otra_vigente(guardado: &Option<String>, actual: &Option<String>) -> bool {
    guardado.as_ref().is_none_or(|g| actual.as_ref() == Some(g))
}

/// Posición actual de la pestaña que contiene el panel local `panel` (`tabs`: los paneles locales de cada
/// pestaña, en el orden de ahora); `None` si ya no existe.
pub fn pestana_vigente(tabs: &[Vec<u32>], panel: u32) -> Option<usize> {
    tabs.iter().position(|t| t.contains(&panel))
}

/// Paneles locales que son de un proyecto: los que informan una sesión suya (`con_sesion`, ids de dakd) o se
/// abrieron pidiendo el proyecto (`con_proyecto`). Una división de la misma pestaña con una consola ajena no es de
/// el proyecto. `locales`: cada panel de la ventana con su id de dakd (si ya lo tiene).
pub fn paneles_de_proyecto(locales: &[(u32, Option<u32>)], con_sesion: &[u32], con_proyecto: &[u32]) -> Vec<u32> {
    locales.iter().filter(|(_, id)| id.is_some_and(|i| con_sesion.contains(&i) || con_proyecto.contains(&i))).map(|(l, _)| *l).collect()
}

/// ¿Cerrar estos paneles dejaría la ventana sin ninguno? (entonces hay que abrir una consola antes)
pub fn quedaria_vacia(todos: &[u32], cerrar: &[u32]) -> bool {
    todos.iter().all(|p| cerrar.contains(p))
}

/// ¿Alguno de estos paneles corre un agente vivo (Claude, Codex, Gemini)? Con una consola simple se cierra
/// directo; con un agente, se pide confirmar.
pub fn requiere_confirmar(agentes: &[Option<TipoAgente>]) -> bool {
    agentes.iter().any(|a| matches!(a, Some(x) if *x != TipoAgente::Consola))
}

impl ConfirmarCierre {
    pub fn activa(&self) -> bool {
        self.pendiente.is_some()
    }

    pub fn pendiente(&self) -> Option<&Que> {
        self.pendiente.as_ref()
    }

    /// Deja la pregunta (sustituye a otra pendiente). No cierra nada.
    pub fn pedir(&mut self, q: Que) {
        self.pendiente = Some(q);
    }

    /// Enter. `repetida`: autorrepetición; se ignora y la pregunta sigue. Si no, consume la confirmación.
    pub fn aceptar(&mut self, repetida: bool) -> Option<Que> {
        if repetida {
            return None;
        }
        self.pendiente.take()
    }

    pub fn cancelar(&mut self) {
        self.pendiente = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sesion() -> Que {
        Que::Sesion { slug: "brisa".into(), nombre: "Brisa".into(), paneles: vec![4] }
    }

    #[test]
    fn cerrar_sesion_cierra_solo_los_paneles_guardados_que_siguen_existiendo() {
        // Al preguntar eran 3 y 4; entre tanto el 4 se cerro y el 9 se abrio de la mismo proyecto.
        assert_eq!(paneles_a_cerrar(&[3, 4], &[1, 3, 9]), vec![3]);
        assert_eq!(paneles_a_cerrar(&[3, 4], &[3, 4]), vec![3, 4]);
        assert!(paneles_a_cerrar(&[3], &[1, 2]).is_empty());
        assert!(paneles_a_cerrar(&[], &[1, 2]).is_empty());
    }

    #[test]
    fn otra_sesion_solo_se_cierra_si_sigue_siendo_la_misma() {
        let id = |s: &str| Some(s.to_string());
        assert!(otra_vigente(&id("s1"), &id("s1")));
        assert!(!otra_vigente(&id("s1"), &id("s2")), "otra sesion ocupa el mismo panel");
        assert!(!otra_vigente(&id("s1"), &None), "la sesion ya no se conoce");
        assert!(otra_vigente(&None, &id("s2")), "sin id guardado solo se conocia el panel");
        assert!(otra_vigente(&None, &None));
    }

    #[test]
    fn pedir_nunca_cierra_solo_deja_la_pregunta() {
        let mut c = ConfirmarCierre::default();
        assert!(!c.activa());
        c.pedir(sesion());
        assert!(c.activa());
        assert_eq!(c.pendiente(), Some(&sesion()));
    }

    #[test]
    fn enter_cierra_una_sola_vez() {
        let mut c = ConfirmarCierre::default();
        c.pedir(sesion());
        assert_eq!(c.aceptar(false), Some(sesion()));
        assert!(!c.activa());
        assert_eq!(c.aceptar(false), None, "ya no queda nada que aceptar");
    }

    #[test]
    fn un_enter_mantenido_no_cierra() {
        let mut c = ConfirmarCierre::default();
        c.pedir(sesion());
        assert_eq!(c.aceptar(true), None);
        assert!(c.activa(), "la autorrepeticion no consume la confirmacion");
    }

    #[test]
    fn esc_cancela_y_no_cierra_nada() {
        let mut c = ConfirmarCierre::default();
        c.pedir(sesion());
        c.cancelar();
        assert!(!c.activa());
        assert_eq!(c.aceptar(false), None);
    }

    #[test]
    fn pedir_otra_cosa_sustituye_a_la_anterior() {
        let mut c = ConfirmarCierre::default();
        c.pedir(sesion());
        c.pedir(Que::Pestana { panel: 7, nombre: "Faro".into() });
        assert_eq!(c.aceptar(false), Some(Que::Pestana { panel: 7, nombre: "Faro".into() }));
    }

    #[test]
    fn la_pregunta_dice_que_se_cierra_y_cuantos_paneles() {
        assert_eq!(pregunta(&sesion()), "\u{bf}Cerrar la sesi\u{f3}n de Brisa? Se cerrar\u{e1} 1 panel");
        assert_eq!(pregunta(&Que::Sesion { slug: "a".into(), nombre: "Aurora".into(), paneles: vec![1, 2, 3] }), "\u{bf}Cerrar la sesi\u{f3}n de Aurora? Se cerrar\u{e1} 3 paneles");
        assert_eq!(pregunta(&Que::Pestana { panel: 1, nombre: "Aurora".into() }), "\u{bf}Cerrar la pesta\u{f1}a Aurora?");
        assert_eq!(pregunta(&Que::Panel { panel: 1, nombre: "Aurora".into() }), "\u{bf}Cerrar el panel Aurora?");
        assert_eq!(pregunta(&Que::Otra { panel: 5, nombre: "pruebas-api".into(), session_id: None }), "\u{bf}Cerrar la sesi\u{f3}n pruebas-api?");
        // Un nombre con controles o caracteres bidireccionales no desfigura la pregunta.
        assert_eq!(
            pregunta(&Que::Sesion { slug: "x".into(), nombre: "A\u{1b}[31mB\u{202e}C".into(), paneles: vec![1] }),
            "\u{bf}Cerrar la sesi\u{f3}n de A[31mBC? Se cerrar\u{e1} 1 panel"
        );
    }

    #[test]
    fn la_pestana_se_busca_por_su_panel_aunque_la_lista_se_reordene() {
        // Al preguntar, el panel 12 estaba en la pestana 1.
        let al_preguntar = vec![vec![3], vec![12, 13], vec![7]];
        assert_eq!(pestana_vigente(&al_preguntar, 12), Some(1));
        // Entre pedir y aceptar se cierra una pestana anterior: el indice 1 ahora seria OTRA pestana.
        let despues = vec![vec![12, 13], vec![7]];
        assert_eq!(pestana_vigente(&despues, 12), Some(0), "se encuentra donde este ahora");
        assert_eq!(despues[1], vec![7], "el indice antiguo apuntaria a otra sesion");
        // Si la pestana ya no existe, no hay nada que cerrar.
        assert_eq!(pestana_vigente(&[vec![3], vec![7]], 12), None);
        assert_eq!(pestana_vigente(&[], 12), None);
    }

    #[test]
    fn solo_los_paneles_de_la_proyecto_no_las_divisiones_ajenas() {
        // Pestana de Brisa: panel 1 (id 10, con sesion del proyecto) y una division 2 (id 11, consola ajena);
        // el panel 3 (id 12) se abrio pidiendo el proyecto y aun no tiene sesion; el 4 aun no tiene id.
        let locales = [(1, Some(10)), (2, Some(11)), (3, Some(12)), (4, None), (5, Some(13))];
        assert_eq!(paneles_de_proyecto(&locales, &[10], &[12]), vec![1, 3]);
        assert!(paneles_de_proyecto(&locales, &[], &[]).is_empty());
        assert!(paneles_de_proyecto(&locales, &[99], &[98]).is_empty(), "ids que ya no estan: nada");
    }

    #[test]
    fn si_era_lo_ultimo_hay_que_abrir_una_consola_antes() {
        assert!(quedaria_vacia(&[1, 2], &[1, 2]));
        assert!(quedaria_vacia(&[1, 2], &[2, 1, 9]));
        assert!(!quedaria_vacia(&[1, 2, 3], &[1, 2]), "queda la consola ajena");
        assert!(!quedaria_vacia(&[1], &[]));
    }

    #[test]
    fn con_un_agente_vivo_se_confirma_con_una_consola_simple_no() {
        assert!(!requiere_confirmar(&[]));
        assert!(!requiere_confirmar(&[None]));
        assert!(!requiere_confirmar(&[None, Some(TipoAgente::Consola)]));
        assert!(requiere_confirmar(&[Some(TipoAgente::Claude)]));
        assert!(requiere_confirmar(&[None, Some(TipoAgente::Codex)]));
        assert!(requiere_confirmar(&[Some(TipoAgente::Consola), Some(TipoAgente::Gemini)]));
    }
}

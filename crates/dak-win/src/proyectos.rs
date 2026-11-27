//! Qué hace la ventana cuando se pide un proyecto (clic en la barra lateral o `dak <proyecto>`):
//! enfocar la pestaña que ya la tiene o abrirla. Lógica pura.

use dak_proto::Estado;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Accion {
    /// Enfocar el panel (id del demonio) de la pestaña que ya es del proyecto.
    Enfocar(u32),
    /// Abrir una pestaña nueva con el proyecto (el demonio arma el cwd y el comando; ver
    /// `PedidoAbrir.proyecto`).
    Abrir { slug: String, nombre: String, retomar: Option<String> },
    /// El slug no es de ningún espacio del último `Estado`.
    Desconocida,
}

/// Decide entre enfocar y abrir. `pestanas`: un elemento por cada panel de la ventana con id del
/// demonio, con el proyecto con la que se abrió su pestaña (si se abrió pidiendo un proyecto).
/// Un panel es del proyecto si su pestaña se abrió con ella o si alguna sesión del espacio informa
/// desde él (`Sesion.panel`).
pub fn accion(estado: &Estado, pestanas: &[(u32, Option<String>)], slug: &str) -> Accion {
    let Some(esp) = estado.espacios.iter().find(|e| e.slug == slug) else { return Accion::Desconocida };
    let es_de_la_proyecto = |(panel, recordada): &&(u32, Option<String>)| {
        recordada.as_deref() == Some(slug) || esp.sesiones.iter().any(|s| s.panel == Some(*panel))
    };
    match pestanas.iter().find(es_de_la_proyecto) {
        Some((panel, _)) => Accion::Enfocar(*panel),
        None => {
            let nombre = if esp.nombre.is_empty() { slug.to_string() } else { esp.nombre.clone() };
            Accion::Abrir { slug: slug.to_string(), nombre, retomar: None }
        }
    }
}

/// Confirmación pendiente de abrir un proyecto cerrado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pendiente {
    pub slug: String,
    pub nombre: String,
    /// Proyectos que piden (la más reciente primero).
    pub de: Vec<String>,
    /// El proyecto tiene una sesión viva fuera de Dak (ninguna pestaña de esta ventana la atiende).
    pub fuera_de_dak: bool,
    /// Conversación que se retoma: (uuid, título). `None` = conversación nueva.
    pub retomar: Option<(String, String)>,
    /// Pedida expresamente una conversación nueva (aunque el proyecto ya tenga pestaña): al aceptar siempre
    /// abre otra y nunca enfoca.
    pub nueva: bool,
}

/// Qué pasó al pedir un proyecto. Pedir nunca abre: lo más que hace es dejar una confirmación.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pedido {
    Enfocar(u32),
    Confirmar,
    Nada,
}

/// Máquina de estados de la confirmación de abrir un proyecto. Pura: la ventana solo le pasa el
/// estado y ejecuta lo que decide.
#[derive(Debug, Default)]
pub struct Confirmacion {
    pendiente: Option<Pendiente>,
}

impl Confirmacion {
    pub fn pendiente(&self) -> Option<&Pendiente> {
        self.pendiente.as_ref()
    }

    pub fn activa(&self) -> bool {
        self.pendiente.is_some()
    }

    /// Pide un proyecto. Si ya tiene pestaña, la enfoca y descarta cualquier confirmación; si está
    /// cerrada, deja la confirmación pendiente (nunca abre).
    pub fn pedir(&mut self, estado: &Estado, paneles: &[(u32, Option<String>)], slug: &str, de: Vec<String>) -> Pedido {
        match accion(estado, paneles, slug) {
            Accion::Enfocar(id) => {
                self.pendiente = None;
                Pedido::Enfocar(id)
            }
            Accion::Abrir { slug, nombre, .. } => {
                // Cerrada para esta ventana; si el espacio tiene sesiones, viven fuera de Dak.
                let fuera_de_dak = estado.espacios.iter().find(|e| e.slug == slug).is_some_and(|e| !e.sesiones.is_empty());
                self.pendiente = Some(Pendiente { slug, nombre, de, fuera_de_dak, retomar: None, nueva: false });
                Pedido::Confirmar
            }
            Accion::Desconocida => Pedido::Nada,
        }
    }

    /// Pide retomar la conversación `id` de un proyecto. Nunca enfoca ni abre: siempre deja la
    /// confirmación (retomar abre una pestaña nueva aunque el proyecto ya tenga una). `fuera_de_dak`
    /// aquí significa «el proyecto ya tiene una sesión viva» y solo añade un aviso a la pregunta.
    pub fn pedir_retomar(&mut self, estado: &Estado, slug: &str, id: &str, titulo: &str) -> Pedido {
        let Some(esp) = estado.espacios.iter().find(|e| e.slug == slug) else { return Pedido::Nada };
        let nombre = if esp.nombre.is_empty() { slug.to_string() } else { esp.nombre.clone() };
        self.pendiente = Some(Pendiente {
            slug: slug.to_string(),
            nombre,
            de: Vec::new(),
            fuera_de_dak: !esp.sesiones.is_empty(),
            retomar: Some((id.to_string(), titulo.to_string())),
            nueva: false,
        });
        Pedido::Confirmar
    }

    /// Pide una conversación nueva en el proyecto (botón «Abrir nueva» de la franja, menú del proyecto).
    /// Como retomar, nunca enfoca ni abre: deja la confirmación aunque el proyecto ya tenga pestaña.
    pub fn pedir_nueva(&mut self, estado: &Estado, slug: &str) -> Pedido {
        let Some(esp) = estado.espacios.iter().find(|e| e.slug == slug) else { return Pedido::Nada };
        let nombre = if esp.nombre.is_empty() { slug.to_string() } else { esp.nombre.clone() };
        self.pendiente = Some(Pendiente { slug: slug.to_string(), nombre, de: Vec::new(), fuera_de_dak: !esp.sesiones.is_empty(), retomar: None, nueva: true });
        Pedido::Confirmar
    }

    /// Enter. `repetida`: la tecla se mantiene pulsada (autorrepetición); se ignora y la
    /// confirmación sigue. Si no, consume la confirmación y decide de nuevo con el estado de ahora.
    pub fn aceptar(&mut self, estado: Option<&Estado>, paneles: &[(u32, Option<String>)], repetida: bool) -> Option<Accion> {
        if repetida {
            return None;
        }
        let p = self.pendiente.take()?;
        let estado = estado?;
        if p.nueva {
            return Some(match estado.espacios.iter().find(|e| e.slug == p.slug) {
                Some(e) => Accion::Abrir { slug: p.slug, nombre: if e.nombre.is_empty() { e.slug.clone() } else { e.nombre.clone() }, retomar: None },
                None => Accion::Desconocida,
            });
        }
        match p.retomar {
            // Retomar siempre abre una pestaña nueva con la conversación elegida (si el proyecto sigue existiendo).
            Some((id, _)) => Some(match estado.espacios.iter().find(|e| e.slug == p.slug) {
                Some(e) => Accion::Abrir { slug: p.slug, nombre: if e.nombre.is_empty() { e.slug.clone() } else { e.nombre.clone() }, retomar: Some(id) },
                None => Accion::Desconocida,
            }),
            None => Some(accion(estado, paneles, &p.slug)),
        }
    }

    pub fn cancelar(&mut self) {
        self.pendiente = None;
    }
}

/// Pregunta de la confirmación de abrir un proyecto; con `de` (proyectos que piden, la más reciente
/// primero), los pedidos que la motivan: una o dos nombradas, y con más, «A y N más».
pub fn pregunta_abrir(nombre: &str, de: &[String], fuera_de_dak: bool) -> String {
    let base = match de {
        [] => format!("\u{bf}Abrir {nombre}?"),
        [a] => format!("\u{bf}Abrir {nombre} para atender el pedido de {a}?"),
        [a, b] => format!("\u{bf}Abrir {nombre} para atender los pedidos de {a} y {b}?"),
        [a, resto @ ..] => format!("\u{bf}Abrir {nombre} para atender los pedidos de {a} y {} m\u{e1}s?", resto.len()),
    };
    if fuera_de_dak {
        format!("{base} (ya hay una sesi\u{f3}n fuera de Dak)")
    } else {
        base
    }
}

/// Pregunta de la confirmación de abrir una conversación nueva en un proyecto.
pub fn pregunta_nueva(nombre: &str, ya_hay_sesion: bool) -> String {
    let base = format!("\u{bf}Abrir una conversaci\u{f3}n nueva en {nombre}?");
    if ya_hay_sesion {
        format!("{base} (ya hay una sesi\u{f3}n viva)")
    } else {
        base
    }
}

/// Pregunta de la confirmación de retomar una conversación.
pub fn pregunta_retomar(nombre: &str, titulo: &str, ya_hay_sesion: bool) -> String {
    let base = format!("\u{bf}Abrir {nombre} retomando \"{titulo}\"?");
    if ya_hay_sesion {
        format!("{base} (ya hay una sesi\u{f3}n viva)")
    } else {
        base
    }
}

/// ¿La ventana se queda con la tecla antes de que llegue al panel? Solo con la tarjeta de
/// confirmación de abrir un proyecto (Enter/Esc). Una tostada de aviso nunca consume teclas:
/// Esc debe llegar siempre al programa (en `claude` interrumpe).
pub fn ventana_consume_teclas(hay_confirmacion: bool, _hay_aviso: bool) -> bool {
    hay_confirmacion
}

#[cfg(test)]
mod tests {
    use super::*;

    fn estado() -> Estado {
        serde_json::from_str(
            r#"{"version":1,"espacios":[
                {"slug":"granito","nombre":"Granito","sesiones":[{"session_id":"a","panel":4,"actividad":"quieta"}]},
                {"slug":"obra","nombre":"Obra"},
                {"slug":"sin-nombre","nombre":""}],
               "sin_espacio":[{"session_id":"z","panel":9}]}"#,
        )
        .unwrap()
    }

    #[test]
    fn proyecto_viva_se_enfoca() {
        let p = [(3, None), (4, None)];
        assert_eq!(accion(&estado(), &p, "granito"), Accion::Enfocar(4));
    }

    #[test]
    fn proyecto_abierta_desde_la_ventana_se_enfoca_aunque_aun_no_tenga_sesion() {
        let p = [(3, None), (5, Some("obra".to_string()))];
        assert_eq!(accion(&estado(), &p, "obra"), Accion::Enfocar(5));
    }

    #[test]
    fn proyecto_cerrada_se_abre() {
        // El panel 3 no es de ningún proyecto y el 9 tiene una sesión sin espacio.
        let p = [(3, None), (9, None)];
        assert_eq!(accion(&estado(), &p, "obra"), Accion::Abrir { slug: "obra".into(), nombre: "Obra".into(), retomar: None });
        assert_eq!(accion(&estado(), &[], "granito"), Accion::Abrir { slug: "granito".into(), nombre: "Granito".into(), retomar: None });
        // Sin nombre se usa el slug.
        assert_eq!(accion(&estado(), &[], "sin-nombre"), Accion::Abrir { slug: "sin-nombre".into(), nombre: "sin-nombre".into(), retomar: None });
    }

    #[test]
    fn pedido_a_proyecto_viva_enfoca() {
        // Granito tiene sesi\u{f3}n en el panel 4: el bot\u{f3}n «Ir» enfoca esa pesta\u{f1}a y no abre nada.
        let p = [(3, None), (4, None)];
        assert_eq!(accion(&estado(), &p, "granito"), Accion::Enfocar(4));
    }

    #[test]
    fn pedido_a_proyecto_cerrada_levanta_con_confirmacion() {
        // «Levantar» pide confirmar (no abre sola) con el texto del pedido; solo Enter abre.
        assert_eq!(accion(&estado(), &[], "obra"), Accion::Abrir { slug: "obra".into(), nombre: "Obra".into(), retomar: None });
        assert_eq!(pregunta_abrir("Helice", &["Granito".into()], false), "\u{bf}Abrir Helice para atender el pedido de Granito?");
        assert_eq!(pregunta_abrir("Helice", &[], false), "\u{bf}Abrir Helice?");
    }

    #[test]
    fn la_confirmacion_nombra_a_todos_los_proyectos_que_piden() {
        let de = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            pregunta_abrir("Cobre", &de(&["Aurora", "Brisa"]), false),
            "\u{bf}Abrir Cobre para atender los pedidos de Aurora y Brisa?"
        );
        assert_eq!(
            pregunta_abrir("Cobre", &de(&["Aurora", "Brisa", "Delta"]), false),
            "\u{bf}Abrir Cobre para atender los pedidos de Aurora y 2 m\u{e1}s?"
        );
    }

    #[test]
    fn confirmacion_reevalua_al_aceptar() {
        // Al pedir la confirmaci\u{f3}n, «obra» estaba cerrada...
        assert_eq!(accion(&estado(), &[], "obra"), Accion::Abrir { slug: "obra".into(), nombre: "Obra".into(), retomar: None });
        // ...y al pulsar Enter ya hay una pesta\u{f1}a suya (o una sesi\u{f3}n): se enfoca, no se abre otra.
        assert_eq!(accion(&estado(), &[(5, Some("obra".to_string()))], "obra"), Accion::Enfocar(5));
        let mut e = estado();
        let s0 = e.espacios[0].sesiones[0].clone();
        e.espacios[1].sesiones.push(s0);
        e.espacios[1].sesiones[0].panel = Some(7);
        assert_eq!(accion(&e, &[(7, None)], "obra"), Accion::Enfocar(7));
    }

    fn nadie() -> Vec<(u32, Option<String>)> {
        vec![]
    }

    #[test]
    fn pedir_nunca_abre() {
        let e = estado();
        let mut c = Confirmacion::default();
        assert_eq!(c.pedir(&e, &nadie(), "obra", vec!["Granito".into()]), Pedido::Confirmar);
        let p = c.pendiente().expect("queda pendiente");
        assert_eq!((p.slug.as_str(), p.nombre.as_str(), p.de.clone()), ("obra", "Obra", vec!["Granito".to_string()]));
        // Solo aceptar produce `Abrir`.
        assert_eq!(c.aceptar(Some(&e), &nadie(), false), Some(Accion::Abrir { slug: "obra".into(), nombre: "Obra".into(), retomar: None }));
        assert!(!c.activa());
    }

    #[test]
    fn pedir_proyecto_de_la_barra_con_pestana_enfoca_y_limpia() {
        let e = estado();
        let mut c = Confirmacion::default();
        assert_eq!(c.pedir(&e, &nadie(), "obra", vec![]), Pedido::Confirmar);
        assert_eq!(c.pedir(&e, &[(4, None)], "granito", vec![]), Pedido::Enfocar(4));
        assert!(!c.activa());
        assert_eq!(c.pedir(&e, &nadie(), "nada", vec![]), Pedido::Nada);
    }

    #[test]
    fn enter_repetido_no_acepta() {
        let e = estado();
        let mut c = Confirmacion::default();
        c.pedir(&e, &nadie(), "obra", vec![]);
        assert_eq!(c.aceptar(Some(&e), &nadie(), true), None);
        assert!(c.activa(), "la repetición no consume la confirmación");
        assert!(matches!(c.aceptar(Some(&e), &nadie(), false), Some(Accion::Abrir { .. })));
    }

    #[test]
    fn aceptar_sin_confirmacion_no_hace_nada() {
        let e = estado();
        let mut c = Confirmacion::default();
        assert_eq!(c.aceptar(Some(&e), &nadie(), false), None);
    }

    #[test]
    fn aceptar_reevalua() {
        let e = estado();
        let mut c = Confirmacion::default();
        c.pedir(&e, &nadie(), "obra", vec![]);
        // Entre medias el proyecto ganó una pestaña: se enfoca, no se abre otra.
        assert_eq!(c.aceptar(Some(&e), &[(5, Some("obra".to_string()))], false), Some(Accion::Enfocar(5)));
        // Sin estado (el demonio se fue) no se abre nada.
        c.pedir(&e, &nadie(), "obra", vec![]);
        assert_eq!(c.aceptar(None, &nadie(), false), None);
        assert!(!c.activa());
    }

    #[test]
    fn cancelar_no_abre() {
        let e = estado();
        let mut c = Confirmacion::default();
        c.pedir(&e, &nadie(), "obra", vec![]);
        c.cancelar();
        assert!(!c.activa());
        assert_eq!(c.aceptar(Some(&e), &nadie(), false), None);
    }

    #[test]
    fn sesion_fuera_de_dak_se_avisa() {
        // «granito» tiene sesión en el panel 4; si la ventana no tiene ese panel, vive fuera de Dak.
        let e = estado();
        let mut c = Confirmacion::default();
        c.pedir(&e, &[(3, None)], "granito", vec![]);
        assert!(c.pendiente().unwrap().fuera_de_dak);
        c.pedir(&e, &nadie(), "obra", vec![]);
        assert!(!c.pendiente().unwrap().fuera_de_dak);
        assert!(pregunta_abrir("Granito", &[], true).contains("ya hay una sesi\u{f3}n fuera de Dak"));
        assert!(!pregunta_abrir("Granito", &[], false).contains("fuera de Dak"));
    }

    const UUID: &str = "0b9f3c0e-1111-4222-8333-444455556666";

    #[test]
    fn retomar_pide_confirmacion_y_nunca_enfoca() {
        // «granito» tiene una pestaña (panel 4): abrir normal enfocaría, pero retomar abre otra con la conversación.
        let e = estado();
        let mut c = Confirmacion::default();
        assert_eq!(c.pedir_retomar(&e, "granito", UUID, "Arreglo del login"), Pedido::Confirmar);
        let p = c.pendiente().unwrap();
        assert_eq!((p.slug.as_str(), p.retomar.as_ref().map(|r| r.1.as_str())), ("granito", Some("Arreglo del login")));
        assert!(p.fuera_de_dak, "ya hay una sesión viva del proyecto");
        assert_eq!(c.aceptar(Some(&e), &[(4, None)], false), Some(Accion::Abrir { slug: "granito".into(), nombre: "Granito".into(), retomar: Some(UUID.into()) }));
        assert!(!c.activa());
        // Proyecto desconocida: nada que confirmar.
        assert_eq!(c.pedir_retomar(&e, "nada", UUID, "x"), Pedido::Nada);
        assert!(!c.activa());
    }

    #[test]
    fn retomar_enter_repetido_o_sin_estado_no_abre() {
        let e = estado();
        let mut c = Confirmacion::default();
        c.pedir_retomar(&e, "obra", UUID, "x");
        assert_eq!(c.aceptar(Some(&e), &nadie(), true), None);
        assert!(c.activa());
        assert_eq!(c.aceptar(None, &nadie(), false), None, "sin estado del demonio no se abre nada");
        assert!(!c.activa());
    }

    #[test]
    fn la_pregunta_de_retomar_nombra_la_conversacion() {
        assert_eq!(pregunta_retomar("Granito", "Arreglo del login", false), "\u{bf}Abrir Granito retomando \"Arreglo del login\"?");
        assert_eq!(pregunta_retomar("Granito", "x", true), "\u{bf}Abrir Granito retomando \"x\"? (ya hay una sesi\u{f3}n viva)");
    }

    #[test]
    fn slug_desconocido() {
        let p = [(4, Some("nada".to_string()))];
        assert_eq!(accion(&estado(), &p, "nada"), Accion::Desconocida);
    }

    #[test]
    fn esc_con_tostada_llega_al_panel() {
        assert!(!ventana_consume_teclas(false, true));
        assert!(!ventana_consume_teclas(false, false));
        assert!(ventana_consume_teclas(true, false), "la confirmación sí usa Esc");
    }

    #[test]
    fn conversacion_nueva_pide_confirmacion_aunque_la_proyecto_tenga_pestana() {
        // Es lo que hace «Abrir nueva» de la franja y del menu: nunca enfoca ni abre sola.
        let e = estado();
        let mut c = Confirmacion::default();
        assert_eq!(c.pedir_nueva(&e, "granito"), Pedido::Confirmar);
        let p = c.pendiente().unwrap();
        assert!(p.nueva && p.retomar.is_none() && p.fuera_de_dak, "{p:?}");
        // Repetir Enter no acepta; el Enter de verdad abre una conversacion nueva (no enfoca la pestaña 4).
        assert_eq!(c.aceptar(Some(&e), &[(4, None)], true), None);
        assert_eq!(c.aceptar(Some(&e), &[(4, None)], false), Some(Accion::Abrir { slug: "granito".into(), nombre: "Granito".into(), retomar: None }));
        assert!(!c.activa());
        // Un proyecto que no existe no deja nada pendiente; esc cancela.
        assert_eq!(c.pedir_nueva(&e, "nada"), Pedido::Nada);
        assert!(!c.activa());
        c.pedir_nueva(&e, "obra");
        c.cancelar();
        assert_eq!(c.aceptar(Some(&e), &nadie(), false), None);
    }

    #[test]
    fn la_pregunta_de_conversacion_nueva_nombra_la_proyecto() {
        assert_eq!(pregunta_nueva("Granito", false), "\u{bf}Abrir una conversaci\u{f3}n nueva en Granito?");
        assert_eq!(pregunta_nueva("Granito", true), "\u{bf}Abrir una conversaci\u{f3}n nueva en Granito? (ya hay una sesi\u{f3}n viva)");
    }

    #[test]
    fn pedir_normal_no_abre_nueva() {
        let e = estado();
        let mut c = Confirmacion::default();
        c.pedir(&e, &nadie(), "obra", vec![]);
        assert!(!c.pendiente().unwrap().nueva);
    }
}

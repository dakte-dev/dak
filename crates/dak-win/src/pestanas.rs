//! Modelo de pestañas y atajos (lógica pura): qué pestañas hay, cuál está activa, qué panel tiene
//! el foco en cada una y qué hace cada atajo de teclado. Los ids son locales de la ventana
//! (no los del demonio): un panel existe aquí desde que se pide, antes de que `dakd` le dé id.

use crate::disposicion::{Dir, Lado, Nodo};

#[derive(Debug, Clone, PartialEq)]
pub struct Pestana {
    pub nodo: Nodo,
    pub foco: u32,
    /// Proyecto (slug) con la que se abrió la pestaña, si se abrió pidiendo una.
    pub proyecto: Option<String>,
    /// Nombre puesto a mano (menú «Renombrar»); `None` = el título del panel. Solo vive en la ventana.
    pub nombre: Option<String>,
}

#[derive(Debug, Default)]
pub struct Pestanas {
    pub lista: Vec<Pestana>,
    pub activa: usize,
    siguiente: u32,
}

/// Qué ha pasado al cerrar un panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cierre {
    /// El panel no existe.
    Nada,
    /// Cerrado; la pestaña sigue con otros paneles.
    Panel,
    /// Cerrado y la pestaña desapareció.
    Pestana,
    /// Era el último panel de la última pestaña.
    Vacio,
}

impl Pestanas {
    pub fn nuevo_id(&mut self) -> u32 {
        self.siguiente += 1;
        self.siguiente
    }

    /// Añade una pestaña con un panel nuevo y la activa. Devuelve el id local del panel.
    pub fn nueva(&mut self) -> u32 {
        let id = self.nuevo_id();
        self.lista.push(Pestana { nodo: Nodo::Panel(id), foco: id, proyecto: None, nombre: None });
        self.activa = self.lista.len() - 1;
        id
    }

    /// Como `nueva`, recordando el proyecto con la que se abre.
    pub fn nueva_proyecto(&mut self, slug: &str) -> u32 {
        let id = self.nueva();
        self.lista[self.activa].proyecto = Some(slug.to_string());
        id
    }

    pub fn actual(&self) -> Option<&Pestana> {
        self.lista.get(self.activa)
    }

    /// Panel con el foco en la pestaña activa.
    pub fn foco(&self) -> Option<u32> {
        self.actual().map(|p| p.foco)
    }

    /// Pestaña donde vive el panel.
    pub fn pestana_de(&self, panel: u32) -> Option<usize> {
        self.lista.iter().position(|p| p.nodo.paneles().contains(&panel))
    }

    /// Divide el panel con foco de la pestaña activa y le da el foco al nuevo.
    pub fn dividir(&mut self, dir: Dir) -> Option<u32> {
        let foco = self.foco()?;
        let nuevo = self.nuevo_id();
        let p = &mut self.lista[self.activa];
        p.nodo.dividir(foco, dir, nuevo);
        p.foco = nuevo;
        Some(nuevo)
    }

    /// Cierra un panel cualquiera. Si tenía el foco, pasa a su hermano más próximo.
    pub fn cerrar(&mut self, panel: u32) -> Cierre {
        let Some(i) = self.pestana_de(panel) else { return Cierre::Nada };
        let antes = self.lista[i].nodo.paneles();
        let pos = antes.iter().position(|p| *p == panel).unwrap_or(0);
        if self.lista[i].nodo.quitar(panel) {
            self.lista.remove(i);
            if self.lista.is_empty() {
                self.activa = 0;
                return Cierre::Vacio;
            }
            // Si se quita la activa, queda la anterior; si se quita una anterior a ella, se corre.
            if i < self.activa || self.activa >= self.lista.len() {
                self.activa = self.activa.saturating_sub(1);
            }
            return Cierre::Pestana;
        }
        let p = &mut self.lista[i];
        if p.foco == panel {
            let despues = p.nodo.paneles();
            p.foco = despues[pos.saturating_sub(1).min(despues.len() - 1)];
        }
        Cierre::Panel
    }

    /// `Ctrl+1…9`: va a la pestaña `n` (empezando en 1) si existe.
    pub fn ir_a(&mut self, n: usize) -> bool {
        if n >= 1 && n <= self.lista.len() {
            self.activa = n - 1;
            true
        } else {
            false
        }
    }

    /// Pestaña siguiente (`delta` = 1) o anterior (`-1`), dando la vuelta.
    pub fn mover(&mut self, delta: i32) {
        let n = self.lista.len() as i32;
        if n > 0 {
            self.activa = (self.activa as i32 + delta).rem_euclid(n) as usize;
        }
    }

    /// `Alt+flechas`: mueve el foco al panel vecino de la pestaña activa.
    pub fn mover_foco(&mut self, hacia: Lado) -> bool {
        let Some(p) = self.lista.get_mut(self.activa) else { return false };
        match p.nodo.vecino(p.foco, hacia) {
            Some(v) => {
                p.foco = v;
                true
            }
            None => false,
        }
    }

    /// Pone o quita (`None`, vacío o solo espacios) el nombre manual de la pestaña `i`; se acota a 40
    /// caracteres y se quitan los controles. `false` si la pestaña no existe.
    pub fn renombrar(&mut self, i: usize, nombre: Option<String>) -> bool {
        let Some(p) = self.lista.get_mut(i) else { return false };
        p.nombre = nombre
            .map(|n| crate::saneado::sanear(&n, None).trim().chars().take(crate::renombrar::MAX_NOMBRE).collect::<String>().trim().to_string())
            .filter(|n| !n.is_empty());
        true
    }

    /// Nombre manual de la pestaña `i`: el puesto en esta sesión o, si es de un proyecto, el que se guardó
    /// para ella en `estado.json`.
    pub fn nombre_manual<'a>(&'a self, i: usize, guardados: &'a std::collections::BTreeMap<String, String>) -> Option<&'a str> {
        let p = self.lista.get(i)?;
        p.nombre.as_deref().or_else(|| p.proyecto.as_ref().and_then(|m| guardados.get(m)).map(String::as_str))
    }

    /// Da el foco a un panel (clic del ratón); también activa su pestaña.
    pub fn enfocar(&mut self, panel: u32) {
        if let Some(i) = self.pestana_de(panel) {
            self.activa = i;
            self.lista[i].foco = panel;
        }
    }
}

/// Actualiza los nombres guardados por proyecto tras renombrar una pestaña. Solo las pestañas de un proyecto
/// tienen clave; las demás viven en memoria. `true` si hay algo que volver a guardar en `estado.json`.
pub fn actualizar_guardados(guardados: &mut std::collections::BTreeMap<String, String>, proyecto: Option<&str>, nombre: Option<&str>) -> bool {
    let Some(m) = proyecto else { return false };
    match nombre {
        Some(n) => guardados.insert(m.to_string(), n.to_string()).as_deref() != Some(n),
        None => guardados.remove(m).is_some(),
    }
}

/// Acción de un atajo de teclado de la ventana.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Atajo {
    PestanaNueva,
    DividirVertical,
    DividirHorizontal,
    CerrarPanel,
    IrA(usize),
    Siguiente,
    Anterior,
    Foco(Lado),
    /// Muestra u oculta la barra lateral de proyectos.
    AlternarLateral,
    /// Muestra u oculta el panel de flujo de la sesión.
    AlternarFlujo,
    /// Abre (o cierra, cancelando) el selector de temas de color.
    Temas,
    /// Abre el campo de búsqueda de la barra lateral (Ctrl+Shift+K; Ctrl+K a secas es del shell).
    Buscar,
    /// Abre el menú contextual de la fila enfocada (tecla Menú o Mayús+F10).
    MenuContextual,
}

/// Atajo que corresponde a una tecla (`key` en minúsculas, como la entrega GPUI) y sus
/// modificadores. Ninguno sin Shift pisa lo que usan `claude` o el shell, salvo `Ctrl+1…9`,
/// `Ctrl+Tab` y `Alt+flechas`, que son los que pide la especificación.
pub fn atajo(key: &str, ctrl: bool, shift: bool, alt: bool) -> Option<Atajo> {
    match (ctrl, shift, alt, key) {
        (true, true, false, "t") => Some(Atajo::PestanaNueva),
        (true, true, false, "d") => Some(Atajo::DividirVertical),
        (true, true, false, "e") => Some(Atajo::DividirHorizontal),
        (true, true, false, "w") => Some(Atajo::CerrarPanel),
        (true, true, false, "b") => Some(Atajo::AlternarLateral),
        (true, true, false, "l") => Some(Atajo::AlternarFlujo),
        (true, true, false, "p") => Some(Atajo::Temas),
        (true, true, false, "k") => Some(Atajo::Buscar),
        (false, false, false, "menu") | (false, true, false, "f10") => Some(Atajo::MenuContextual),
        (true, false, false, "tab") => Some(Atajo::Siguiente),
        (true, true, false, "tab") => Some(Atajo::Anterior),
        (true, false, false, k) if k.len() == 1 && matches!(k.as_bytes()[0], b'1'..=b'9') => {
            Some(Atajo::IrA((k.as_bytes()[0] - b'0') as usize))
        }
        (false, false, true, "left") => Some(Atajo::Foco(Lado::Izquierda)),
        (false, false, true, "right") => Some(Atajo::Foco(Lado::Derecha)),
        (false, false, true, "up") => Some(Atajo::Foco(Lado::Arriba)),
        (false, false, true, "down") => Some(Atajo::Foco(Lado::Abajo)),
        _ => None,
    }
}

/// Guion de prueba (`--demo <nombre>`): atajos que la ventana ejecuta sola, para verificar la
/// disposición sin teclado. `disposicion`: la primera pestaña se divide en vertical y luego en
/// horizontal, se abre una segunda pestaña y se vuelve a la primera. `ocho`: ocho paneles visibles.
pub fn guion_demo(nombre: &str) -> Option<Vec<Atajo>> {
    match nombre {
        "disposicion" => Some(vec![Atajo::DividirVertical, Atajo::DividirHorizontal, Atajo::PestanaNueva, Atajo::IrA(1)]),
        "tres" => Some(vec![Atajo::DividirVertical, Atajo::DividirVertical]),
        "tres-pestanas" => Some(vec![Atajo::PestanaNueva, Atajo::PestanaNueva]),
        "pestanas" => Some((0..6).map(|_| Atajo::PestanaNueva).chain([Atajo::IrA(1)]).collect()),
        "ocho" => Some((0..7).map(|i| if i % 2 == 0 { Atajo::DividirVertical } else { Atajo::DividirHorizontal }).collect()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn con(n: usize) -> Pestanas {
        let mut p = Pestanas::default();
        for _ in 0..n {
            p.nueva();
        }
        p
    }

    #[test]
    fn nueva_pestana_se_activa() {
        let mut p = Pestanas::default();
        assert_eq!(p.foco(), None);
        let a = p.nueva();
        let b = p.nueva();
        assert_ne!(a, b);
        assert_eq!((p.lista.len(), p.activa, p.foco()), (2, 1, Some(b)));
    }

    #[test]
    fn una_pestana_abierta_por_proyecto_la_recuerda() {
        let mut p = Pestanas::default();
        let a = p.nueva();
        let b = p.nueva_proyecto("granito");
        assert_eq!(p.lista[p.pestana_de(a).unwrap()].proyecto, None);
        assert_eq!(p.lista[p.pestana_de(b).unwrap()].proyecto.as_deref(), Some("granito"));
        assert_eq!(p.activa, 1, "la pestaña nueva queda activa");
        // Dividir la pestaña no le quita el proyecto.
        p.dividir(Dir::Vertical);
        assert_eq!(p.lista[1].proyecto.as_deref(), Some("granito"));
    }

    #[test]
    fn ir_a_pestana_y_ciclo() {
        let mut p = con(3);
        assert!(p.ir_a(1));
        assert_eq!(p.activa, 0);
        assert!(!p.ir_a(4), "no existe");
        assert!(!p.ir_a(0));
        assert_eq!(p.activa, 0);
        p.mover(-1);
        assert_eq!(p.activa, 2, "anterior da la vuelta");
        p.mover(1);
        assert_eq!(p.activa, 0, "siguiente da la vuelta");
    }

    #[test]
    fn dividir_da_el_foco_al_nuevo_y_alt_flechas_lo_mueve() {
        let mut p = con(1);
        let a = p.foco().unwrap();
        let b = p.dividir(Dir::Vertical).unwrap();
        assert_eq!(p.foco(), Some(b));
        assert!(p.mover_foco(Lado::Izquierda));
        assert_eq!(p.foco(), Some(a));
        assert!(!p.mover_foco(Lado::Izquierda), "no hay nada más a la izquierda");
        assert!(p.mover_foco(Lado::Derecha));
        assert_eq!(p.foco(), Some(b));
        let c = p.dividir(Dir::Horizontal).unwrap();
        assert!(p.mover_foco(Lado::Arriba));
        assert_eq!(p.foco(), Some(b));
        assert_eq!(p.actual().unwrap().nodo.paneles(), vec![a, b, c]);
    }

    #[test]
    fn cerrar_panel_pasa_el_foco_y_colapsa() {
        let mut p = con(1);
        let a = p.foco().unwrap();
        let b = p.dividir(Dir::Vertical).unwrap();
        assert_eq!(p.cerrar(b), Cierre::Panel);
        assert_eq!(p.foco(), Some(a));
        assert_eq!(p.actual().unwrap().nodo, Nodo::Panel(a));
        assert_eq!(p.cerrar(99), Cierre::Nada);
    }

    #[test]
    fn cerrar_el_ultimo_panel_de_una_pestana_la_quita() {
        let mut p = con(3);
        let ids: Vec<u32> = p.lista.iter().map(|x| x.foco).collect();
        assert!(p.ir_a(2));
        assert_eq!(p.cerrar(ids[1]), Cierre::Pestana);
        assert_eq!((p.lista.len(), p.activa), (2, 1), "queda activa la que ocupa su lugar");
        assert_eq!(p.foco(), Some(ids[2]));
        // Cerrar una anterior a la activa mantiene la activa.
        assert_eq!(p.cerrar(ids[0]), Cierre::Pestana);
        assert_eq!((p.lista.len(), p.activa), (1, 0));
        assert_eq!(p.foco(), Some(ids[2]));
        assert_eq!(p.cerrar(ids[2]), Cierre::Vacio);
    }

    #[test]
    fn enfocar_activa_su_pestana() {
        let mut p = con(2);
        let primero = p.lista[0].foco;
        p.enfocar(primero);
        assert_eq!((p.activa, p.foco()), (0, Some(primero)));
    }

    #[test]
    fn atajos_con_shift_y_los_pedidos() {
        assert_eq!(atajo("t", true, true, false), Some(Atajo::PestanaNueva));
        assert_eq!(atajo("d", true, true, false), Some(Atajo::DividirVertical));
        assert_eq!(atajo("e", true, true, false), Some(Atajo::DividirHorizontal));
        assert_eq!(atajo("w", true, true, false), Some(Atajo::CerrarPanel));
        assert_eq!(atajo("b", true, true, false), Some(Atajo::AlternarLateral));
        assert_eq!(atajo("l", true, true, false), Some(Atajo::AlternarFlujo));
        assert_eq!(atajo("p", true, true, false), Some(Atajo::Temas));
        assert_eq!(atajo("k", true, true, false), Some(Atajo::Buscar));
        assert_eq!(atajo("k", true, false, false), None, "Ctrl+K (borrar hasta el final de la linea) llega al shell");
        assert_eq!(atajo("p", true, false, false), None, "Ctrl+P (historial anterior) llega al shell");
        assert_eq!(atajo("l", true, false, false), None, "Ctrl+L (limpiar pantalla) llega al shell");
        assert_eq!(atajo("b", true, false, false), None, "Ctrl+B (tmux, retroceder) llega al shell");
        assert_eq!(atajo("1", true, false, false), Some(Atajo::IrA(1)));
        assert_eq!(atajo("9", true, false, false), Some(Atajo::IrA(9)));
        assert_eq!(atajo("0", true, false, false), None);
        assert_eq!(atajo("tab", true, false, false), Some(Atajo::Siguiente));
        assert_eq!(atajo("tab", true, true, false), Some(Atajo::Anterior));
        assert_eq!(atajo("left", false, false, true), Some(Atajo::Foco(Lado::Izquierda)));
        assert_eq!(atajo("down", false, false, true), Some(Atajo::Foco(Lado::Abajo)));
    }

    #[test]
    fn los_atajos_sin_shift_no_pisan_al_shell_ni_a_claude() {
        // Ctrl+T/D/E/W sin Shift (transponer, EOF, fin de línea, borrar palabra) llegan al shell.
        for k in ["t", "d", "e", "w", "c", "a", "l", "r", "p"] {
            assert_eq!(atajo(k, true, false, false), None, "{k}");
        }
        // Ctrl+Shift+C/V (copiar/pegar) y las flechas sin Alt tampoco.
        assert_eq!(atajo("v", true, true, false), None);
        assert_eq!(atajo("left", false, false, false), None);
        assert_eq!(atajo("left", true, false, false), None);
    }

    #[test]
    fn guiones_de_demo_producen_la_disposicion_pedida() {
        let mut p = con(1);
        for a in guion_demo("ocho").unwrap() {
            match a {
                Atajo::DividirVertical => p.dividir(Dir::Vertical),
                Atajo::DividirHorizontal => p.dividir(Dir::Horizontal),
                otro => panic!("{otro:?}"),
            };
        }
        assert_eq!(p.actual().unwrap().nodo.paneles().len(), 8);
        let g = guion_demo("disposicion").unwrap();
        assert_eq!(g, vec![Atajo::DividirVertical, Atajo::DividirHorizontal, Atajo::PestanaNueva, Atajo::IrA(1)]);
        assert_eq!(guion_demo("nada"), None);
        // `tres`: tres paneles a la vista; `tres-pestanas`: tres pestañas (se queda en la última).
        assert_eq!(guion_demo("tres").unwrap(), vec![Atajo::DividirVertical, Atajo::DividirVertical]);
        assert_eq!(guion_demo("tres-pestanas").unwrap(), vec![Atajo::PestanaNueva, Atajo::PestanaNueva]);
        // `pestanas`: seis pestañas nuevas y vuelta a la primera (para las capturas de la barra de pestañas).
        let g = guion_demo("pestanas").unwrap();
        assert_eq!((g.len(), g[0], g[6]), (7, Atajo::PestanaNueva, Atajo::IrA(1)));
    }

    #[test]
    fn renombrar_una_pestana_y_volver_al_nombre_automatico() {
        let mut p = con(3);
        assert!(p.renombrar(1, Some("  Tienda  ".into())));
        assert_eq!(p.lista[1].nombre.as_deref(), Some("Tienda"), "sin espacios en los bordes");
        assert!(p.renombrar(1, None));
        assert_eq!(p.lista[1].nombre, None);
        assert!(!p.renombrar(9, Some("x".into())), "una pestana que no existe no se renombra");
        // Un nombre vacio o de solo espacios es volver al automatico; el largo se acota a 40.
        p.renombrar(0, Some("   ".into()));
        assert_eq!(p.lista[0].nombre, None);
        p.renombrar(0, Some("z".repeat(90)));
        assert_eq!(p.lista[0].nombre.as_ref().unwrap().chars().count(), 40);
        // Los controles no se guardan.
        p.renombrar(2, Some("a\u{1b}[31mb".into()));
        assert_eq!(p.lista[2].nombre.as_deref(), Some("a[31mb"));
    }

    #[test]
    fn el_nombre_manual_sale_de_la_memoria_o_de_lo_guardado_por_proyecto() {
        use std::collections::BTreeMap;
        let mut p = Pestanas::default();
        p.nueva_proyecto("aurora");
        p.nueva();
        let mut guardados = BTreeMap::new();
        guardados.insert("aurora".to_string(), "Tienda".to_string());
        assert_eq!(p.nombre_manual(0, &guardados), Some("Tienda"), "una pestana de proyecto recupera el nombre que se le dio");
        assert_eq!(p.nombre_manual(1, &guardados), None);
        // Lo puesto ahora manda sobre lo guardado.
        p.renombrar(0, Some("Otro".into()));
        assert_eq!(p.nombre_manual(0, &guardados), Some("Otro"));
        assert_eq!(p.nombre_manual(5, &guardados), None);
    }

    #[test]
    fn lo_guardado_se_actualiza_solo_para_pestanas_de_proyecto() {
        use std::collections::BTreeMap;
        let mut g = BTreeMap::new();
        assert!(actualizar_guardados(&mut g, Some("aurora"), Some("Tienda")));
        assert_eq!(g.get("aurora").map(String::as_str), Some("Tienda"));
        assert!(actualizar_guardados(&mut g, Some("aurora"), None), "volver al automatico lo borra");
        assert!(g.is_empty());
        assert!(!actualizar_guardados(&mut g, None, Some("x")), "sin proyecto no hay clave: solo vive en memoria");
        assert!(!actualizar_guardados(&mut g, Some("aurora"), None), "no habia nada que borrar");
    }
}

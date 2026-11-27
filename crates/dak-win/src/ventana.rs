//! La ventana: raíz de la interfaz, conexión con `dakd` y arranque de GPUI.

use crate::args::Args;
use crate::conexion::{trama_credito, Conexion, Evento};
use crate::medir::Medidor;
use crate::disposicion::{Dir, Divisor, Rect, DIVISOR};
use crate::panel::{Panel, Pendientes, TamRef};
use crate::pestanas::{guion_demo, Atajo, Cierre, Pestanas};
use crate::sesion::{afecta_a_lo_visible, plan_reenganche, Generacion, Huerfanas, Pantalla, Pendiente, Sesion, Vista, BOTON_REINTENTAR, CADUCIDAD_HUERFANAS};
use crate::proyectos::{pregunta_abrir, pregunta_nueva, pregunta_retomar, Accion, Confirmacion, Pedido};
use crate::retomar::{Efecto as EfectoRetomar, ListaRetomar, Vista as VistaRetomar, Vivas};
use crate::busqueda::{Busqueda, Efecto as EfectoBusqueda};
use crate::cierre::{self, ConfirmarCierre, Que};
use crate::lista_esperas::{self, ListaEsperas};
use crate::panel_espacio::{self, PanelEspacio};
use crate::menu::{self, Accion as AccionMenu, ContextoProyecto, ContextoOtra, ContextoPestana, Efecto as EfectoMenu, Item as ItemMenu, Menu, Objetivo};
use crate::renombrar::{Efecto as EfectoRenombrar, Renombrar};
use crate::selector_temas::{destino_con, texto_barra, Destino, Efecto, Modales, SelectorTema};
use crate::vista_modelo::{estado_barra, franja_de_panel, mas_urgente, secciones, sesion_de_panel, FranjaPanel, Modelo};
use crate::estado_ventana::{ruta_por_defecto, EstadoVentana};
use crate::iconos::Icono;
use crate::lateral::Grupo;
use crate::{externos, ficha, flujo, franja, iconos, lateral, menu_vista, sistema};
use dak_proto::TipoAgente;
use crate::tema;
use dak_trama::{codigo_salida, AvanceLimpieza, Control, EcoAbrir, PanelVivo, PedidoConversaciones, PedidoEsperas, PedidoEspacio, PedidoLimpiar, PedidoPesos, PedidoRevision, RespuestaPesos, RespuestaRevision, RespuestaEspacio, PedidoRutaWin, RespuestaConversaciones, RespuestaEsperas, RespuestaRutaWin, Tipo, AccionProyecto, PedidoProyecto, RespuestaProyecto};
use gpui::{
    div, prelude::*, px, rgb, size, App, Bounds, ClipboardItem, Context, Entity, MouseButton, MouseDownEvent, SharedString, TitlebarOptions, Window,
    WindowBounds, WindowOptions,
};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// JetBrains Mono (terminal y cifras) y Geist (interfaz), ambas SIL OFL 1.1 (ver `fuentes/OFL.txt` y
/// `fuentes/OFL-Geist.txt`), incluidas en el binario.
const FUENTES: [&[u8]; 7] = [
    include_bytes!("../fuentes/JetBrainsMono-Regular.ttf"),
    include_bytes!("../fuentes/JetBrainsMono-Medium.ttf"),
    include_bytes!("../fuentes/JetBrainsMono-Bold.ttf"),
    include_bytes!("../fuentes/JetBrainsMono-Italic.ttf"),
    include_bytes!("../fuentes/Geist-Regular.ttf"),
    include_bytes!("../fuentes/Geist-Medium.ttf"),
    include_bytes!("../fuentes/Geist-SemiBold.ttf"),
];

/// Sin consola (subsistema windows) no hay stderr: los errores van a %TEMP%\dak-win.log.
pub fn registrar(msg: &str) {
    use std::io::Write as _;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(std::env::temp_dir().join("dak-win.log")) {
        let _ = writeln!(f, "{msg}");
    }
}

/// Línea fija del registro cuando el pintado va por software (la lee `dak doctor`).
pub const TEXTO_SOFTWARE: &str = "pintado por software: sin aceleración gráfica";

struct Raiz {
    vista: Vista,
    args: Rc<Args>,
    conexion: Option<Arc<Conexion>>,
    medidor: Option<Rc<RefCell<Medidor>>>,
    /// El panel con foco debe tomarlo (teclado) en el próximo pintado.
    pedir_foco: bool,
    generacion: Generacion,
    /// Modelo de pestañas y divisiones; sus ids son locales y apuntan a `paneles`.
    pestanas: Pestanas,
    paneles: HashMap<u32, Entity<Panel>>,
    pendientes: Pendientes,
    /// Pedidos de lectura de archivos (visor de imágenes) en vuelo, por número de solicitud.
    lecturas: Pendientes,
    /// Último tamaño de rejilla medido en un panel visible: los paneles ocultos lo usan.
    tam_ref: TamRef,
    /// Ritmo de repintado compartido con los paneles (ver `ritmo`).
    ritmo: crate::panel::RitmoComp,
    /// Hay un repintado diferido de la ventana en marcha (ver `repintar_ritmo`).
    repintado_diferido: bool,
    /// `Lista` ya recibida en esta conexión: hasta entonces no hay pestañas.
    lista_recibida: bool,
    /// Divisor que se está arrastrando.
    arrastre: Option<Divisor>,
    /// Último `Estado` de dakd y lo derivado de él (filas, franjas); solo se recalcula si cambia.
    modelo: Modelo,
    /// Memoria privada de la ventana en MB y los textos de la barra de estado que resultan.
    mem_mb: f32,
    barra: Vec<String>,
    /// Barra lateral de proyectos visible (Ctrl+Shift+B).
    lateral: bool,
    /// Panel de flujo visible (Ctrl+Shift+L); se recuerda en `estado.json`.
    flujo: bool,
    /// Qué tarjetas del panel de flujo y qué subagentes están desplegados (solo en memoria).
    plegado_flujo: flujo::Plegado,
    /// Suscripción al detalle del flujo de la sesión del panel enfocado (trama `Flujo` de dakd).
    flujo_sus: flujo::Suscripcion,
    /// Grupo «Cerradas» de la barra lateral desplegado; se recuerda en `estado.json`.
    cerradas_abiertas: bool,
    /// Grupos «Activas» y «Otras sesiones» desplegados (solo en memoria; empiezan abiertos).
    activas_abiertas: bool,
    otras_abiertas: bool,
    /// Campo de búsqueda de la barra lateral (máquina de estados pura de `busqueda`).
    busqueda: Busqueda,
    /// Slugs de los proyectos fijadas arriba; se recuerdan en `estado.json`.
    fijadas: Vec<String>,
    /// Menú contextual (máquina de estados pura de `menu`).
    menu: Menu,
    /// Confirmación de cerrar una sesión o una pestaña (`cierre`).
    cierre: ConfirmarCierre,
    /// Lista «Ver lo que te espera» (`lista_esperas`).
    esperas: ListaEsperas,
    /// Panel «Espacio» (`panel_espacio`) y las cifras del indicador de disco de la barra de estado.
    espacio: PanelEspacio,
    /// Desplazamiento de la lista del panel «Espacio» (la selección con teclado se mantiene a la vista).
    espacio_scroll: gpui::ScrollHandle,
    /// Edición en línea del nombre de una pestaña (`renombrar`).
    renombrar: Renombrar,
    /// Nombres puestos a las pestañas de proyecto, por slug; se recuerdan en `estado.json`.
    nombres_pestana: BTreeMap<String, String>,
    /// «Abrir carpeta en el Explorador» a la espera de la ruta que traduce dakd (número de solicitud).
    ruta_pendiente: Option<u32>,
    ruta_solicitudes: u32,
    /// Solicitudes de «guardar como proyecto» y «abrir configuración» (solo para emparejar en el registro).
    proyecto_solicitudes: u32,
    /// Última posición del ratón (para abrir el menú con el teclado).
    raton: (f32, f32),
    /// Confirmación pendiente de abrir un proyecto cerrado (máquina de estados pura de `proyectos`).
    confirmar: Confirmacion,
    /// La ventana se está mostrando de verdad (no minimizada ni tapada del todo): sin esto no hay
    /// temporizador de animación.
    a_la_vista: bool,
    /// Sesiones que terminaron de trabajar hace menos de 5 s (id -> ms desde `inicio`): se ven en verde.
    terminadas: HashMap<String, u64>,
    /// Hay un temporizador de animación en marcha (solo mientras algo trabaja a la vista).
    animando: bool,
    /// Lista «Retomar…» (máquina de estados pura de `retomar`).
    retomar: ListaRetomar,
    /// Selector de temas de color (Ctrl+Shift+P; máquina de estados pura de `selector_temas`).
    selector: SelectorTema,
    /// Número del último aviso mostrado: el temporizador solo retira el suyo.
    aviso_gen: u64,
    /// Datos y `Salida` de paneles cuyo eco de `Abrir` aún no llegó (defensa: 2 s o 64 KB).
    huerfanas: Huerfanas,
    purga_programada: bool,
}

impl Raiz {
    fn nueva(args: Rc<Args>, cx: &mut Context<Self>) -> Self {
        let medidor = if args.medir {
            match Medidor::nuevo() {
                Ok(m) => Some(Rc::new(RefCell::new(m))),
                Err(e) => {
                    registrar(&format!("no se pudo crear dak-latencia.csv: {e}"));
                    None
                }
            }
        } else {
            None
        };
        // Estado recordado: el panel de flujo y el tema. `--tema <id>` manda sobre el recordado
        // (sin guardarlo).
        let guardado = ruta_por_defecto().map(|r| EstadoVentana::cargar(&r)).unwrap_or_default();
        tema::fijar(args.tema.as_deref().or(guardado.tema.as_deref()).unwrap_or("dak"));
        let mut r = Raiz {
            vista: Vista::nueva(),
            args,
            conexion: None,
            medidor,
            pedir_foco: false,
            generacion: Generacion::default(),
            pestanas: Pestanas::default(),
            paneles: HashMap::new(),
            pendientes: Rc::new(RefCell::new(Default::default())),
            lecturas: Rc::new(RefCell::new(Default::default())),
            tam_ref: Rc::new(Cell::new(None)),
            ritmo: Rc::new(RefCell::new(crate::ritmo::Ritmo::default())),
            repintado_diferido: false,
            lista_recibida: false,
            arrastre: None,
            modelo: Modelo::default(),
            mem_mb: sistema::memoria_privada_mb(),
            barra: Vec::new(),
            lateral: true,
            flujo: guardado.flujo_abierto,
            plegado_flujo: flujo::Plegado::default(),
            flujo_sus: flujo::Suscripcion::default(),
            cerradas_abiertas: guardado.cerradas_abiertas.unwrap_or(false),
            activas_abiertas: true,
            otras_abiertas: true,
            busqueda: Busqueda::default(),
            fijadas: guardado.fijadas.clone().unwrap_or_default(),
            menu: Menu::default(),
            cierre: ConfirmarCierre::default(),
            esperas: ListaEsperas::default(),
            espacio: PanelEspacio::default(),
            espacio_scroll: gpui::ScrollHandle::new(),
            renombrar: Renombrar::default(),
            nombres_pestana: guardado.nombres_pestana.clone().unwrap_or_default(),
            ruta_pendiente: None,
            ruta_solicitudes: 0,
            proyecto_solicitudes: 0,
            raton: (400.0, 200.0),
            confirmar: Confirmacion::default(),
            a_la_vista: true,
            terminadas: HashMap::new(),
            animando: false,
            retomar: ListaRetomar::default(),
            selector: SelectorTema::default(),
            aviso_gen: 0,
            huerfanas: Huerfanas::default(),
            purga_programada: false,
        };
        r.barra = r.textos_barra();
        // Modo del ritmo: se mira si Windows pinta por software al arrancar (cuando ya se creó el renderizador) y cada 30 s.
        cx.spawn(async move |this, cx| {
            let mut espera = Duration::from_secs(1);
            loop {
                cx.background_executor().timer(espera).await;
                espera = Duration::from_secs(30);
                let vivo = this.update(cx, |r: &mut Raiz, _| {
                    let modo = if sistema::pintado_por_software() { crate::ritmo::Modo::Software } else { crate::ritmo::Modo::Acelerado };
                    if r.ritmo.borrow_mut().fijar_modo(modo) {
                        registrar(&format!("{TEXTO_SOFTWARE} (d3d10warp.dll cargado y ningún controlador de GPU)"));
                    }
                });
                if vivo.is_err() {
                    break;
                }
            }
        })
        .detach();
        // Diagnóstico (con `DAK_PERFIL=1`, `DAK_PERFIL_PULSO=<ms>`): repinta cada tanto aunque no cambie nada, para separar el coste
        // de un cuadro del coste de lo que cambia en él.
        if let Some(ms) = crate::perfil::pulso() {
            cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(Duration::from_millis(ms)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            })
            .detach();
        }
        r.conectar(cx);
        // Las cifras de disco del indicador se piden cada 60 s (baratas: solo `statvfs` en dakd).
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            loop {
                let vivo = this.update(cx, |r: &mut Raiz, _| r.pedir_disco());
                if vivo.is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(panel_espacio::CADA_INDICADOR_S)).await;
            }
        })
        .detach();
        // La memoria se relee cada 5 s; solo se repinta si el texto cambia.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let vivo = this.update(cx, |r: &mut Raiz, cx| {
                r.mem_mb = sistema::memoria_privada_mb();
                r.refrescar_barra(cx);
            });
            if vivo.is_err() {
                break;
            }
        })
        .detach();
        r
    }

    /// Lanza el puente. Las pestañas se crean al llegar `Lista`: una por panel vivo del demonio
    /// (reenganche) o una nueva si no hay ninguno. Las divisiones no se guardan por ahora.
    fn conectar(&mut self, cx: &mut Context<Self>) {
        self.conexion = None;
        self.pestanas = Pestanas::default();
        self.paneles.clear();
        self.pendientes.borrow_mut().limpiar();
        self.lecturas.borrow_mut().limpiar();
        self.vista.descartar_aviso();
        self.lista_recibida = false;
        self.flujo_sus.al_conectar();
        self.huerfanas = Huerfanas::default();
        self.arrastre = None;
        self.confirmar.cancelar();
        self.retomar.cerrar();
        self.menu.cerrar();
        self.esperas.cerrar();
        self.espacio.cerrar();
        self.cierre.cancelar();
        self.renombrar.cerrar();
        self.ruta_pendiente = None;
        // Cada conexion tiene su generacion: los eventos de la anterior se descartan.
        let gen = self.generacion.nueva();
        match Conexion::lanzar(self.args.distro.as_deref(), &self.args.dakd) {
            Ok(c) => {
                let c = Arc::new(c);
                let rx = c.eventos();
                self.conexion = Some(c);
                self.vista.reintentar();
                self.pedir_foco = true;
                cx.spawn(async move |this, cx| {
                    while let Ok(ev) = rx.recv().await {
                        if this.update(cx, |r: &mut Raiz, cx| r.despachar(gen, ev, cx)).is_err() {
                            break;
                        }
                    }
                })
                .detach();
            }
            Err(e) => {
                let m = format!("No se pudo lanzar wsl.exe: {e}");
                registrar(&m);
                self.vista.fin(&m);
            }
        }
        cx.notify();
    }

    /// Milisegundos del reloj de animación.
    fn ms(&self) -> u64 {
        iconos::reloj()
    }

    /// Ids (del demonio) de los paneles de la pestaña visible.
    fn paneles_de_la_pestana_visible(&self, cx: &Context<Self>) -> Vec<u32> {
        let Some(p) = self.pestanas.actual() else { return Vec::new() };
        p.nodo.paneles().into_iter().filter_map(|l| self.paneles.get(&l)?.read(cx).id()).collect()
    }

    /// ¿Hace falta repintar a cuadros? Solo si la ventana se ve y hay algo trabajando a la vista: en la
    /// barra lateral (si está) o en la pestaña visible. Lo que trabaja en otra pestaña, o un icono en
    /// verde (se retira con un único repintado a su hora), no arranca el temporizador.
    fn necesita_animar(&self, cx: &Context<Self>) -> bool {
        self.a_la_vista && self.modelo.hay_trabajando_visible(self.lateral, &self.paneles_de_la_pestana_visible(cx))
    }

    /// La ventana pasó a verse o a dejar de verse (minimizada, tapada, pantalla dormida).
    fn al_cambiar_visibilidad(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.a_la_vista = visible;
        if visible {
            self.asegurar_animacion(cx);
            cx.notify();
        }
    }

    /// Un único repintado cuando termina el verde de las sesiones que acaban de terminar.
    fn programar_fin_del_verde(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(iconos::VERDE_MS + 100)).await;
            let _ = this.update(cx, |r: &mut Raiz, cx| {
                let ahora = r.ms();
                iconos::purgar(&mut r.terminadas, ahora);
                r.repintar_ritmo(cx);
            });
        })
        .detach();
    }

    /// Arranca el temporizador de animación si hace falta y no hay uno; él mismo se para cuando ya no.
    fn asegurar_animacion(&mut self, cx: &mut Context<Self>) {
        if self.animando || !self.necesita_animar(cx) {
            return;
        }
        self.animando = true;
        cx.spawn(async move |this, cx| loop {
            // Con el cuadro caro (renderizador por software) la animación baja sola a la mitad de cadencia.
            let cadencia = this.read_with(cx, |r: &Raiz, _| r.ritmo.borrow().cadencia_animacion(Duration::from_millis(iconos::INTERVALO_MS))).unwrap_or(Duration::from_millis(iconos::INTERVALO_MS));
            cx.background_executor().timer(cadencia).await;
            let sigue = this.update(cx, |r: &mut Raiz, cx| {
                let ahora = r.ms();
                iconos::purgar(&mut r.terminadas, ahora);
                let sigue = r.necesita_animar(cx);
                r.animando = sigue;
                // La fase de la animación sale del reloj al pintar: si hubo un cuadro hace poco (la salida de algún panel
                // lo pidió) este tic no pide otro; cada cuadro cuesta ~40 ms de CPU con el renderizador por software.
                let ahora = std::time::Instant::now();
                if r.ritmo.borrow().pedir(ahora) == crate::ritmo::Plan::Ahora {
                    r.ritmo.borrow_mut().cuadro(ahora);
                    cx.notify();
                }
                sigue
            });
            if !matches!(sigue, Ok(true)) {
                break;
            }
        })
        .detach();
    }

    fn textos_barra(&self) -> Vec<String> {
        match self.modelo.estado() {
            Some(e) => estado_barra(e, self.mem_mb),
            None => estado_barra(&dak_proto::Estado { version: 0, generado: 0, espacios: vec![], sin_espacio: vec![], fuentes: vec![], paneles: vec![], interfaz: Default::default() }, self.mem_mb),
        }
    }

    /// Recalcula los textos de la barra de estado y repinta solo si cambiaron.
    fn refrescar_barra(&mut self, cx: &mut Context<Self>) {
        let nueva = self.textos_barra();
        if nueva != self.barra {
            self.barra = nueva;
            // Cambia solo (la memoria se relee cada 5 s): sin prisa, con el ritmo.
            self.repintar_ritmo(cx);
        }
    }

    fn despachar(&mut self, gen: u64, ev: Evento, cx: &mut Context<Self>) {
        if !self.generacion.vigente(gen) {
            return;
        }
        match ev {
            Evento::Fin(m) => {
                registrar(&format!("puente terminado: {m}"));
                self.vista.fin(&m);
                cx.notify();
            }
            // Relevo del demonio: la conexión se reengancha sola. Franja discreta, nunca la pantalla de error.
            Evento::Reconectando => {
                registrar("conexión con dakd cortada: se reintenta (relevo del demonio)");
                self.vista.reconectando();
                cx.notify();
            }
            Evento::Reconectada => {
                registrar("reenganchada al demonio");
                self.vista.reconectada();
                self.flujo_sus.al_conectar();
                // El demonio vuelve a enviar el anillo de cada panel: se parte de una terminal limpia.
                let paneles: Vec<_> = self.paneles.values().cloned().collect();
                for p in paneles {
                    p.update(cx, |p, cx| p.alimentar(crate::sesion::REINICIO_TERMINAL, cx));
                }
                cx.notify();
            }
            Evento::EntradaPerdida => {
                registrar("entrada perdida: el búfer de reenvío se desbordó durante un corte");
                self.avisar("Se pudo perder parte de lo escrito durante la actualización", cx);
            }
            Evento::Trama(t) => {
                // Solo se repinta si el evento afecta a lo visible: la salida de pestañas ocultas
                // y un `Estado` idéntico al anterior no cuestan un cuadro.
                let (tipo, panel) = (t.tipo, t.panel);
                let visible = self.panel_visible(panel, cx);
                // El título del panel sale en su pestaña: si esta salida lo cambia hay que repintar la barra.
                let es_de_panel = panel != 0 && matches!(tipo, Tipo::Datos | Tipo::Salida);
                let titulo_de = |this: &Self, cx: &Context<Self>| this.panel_con_id(panel, cx).map(|p| p.read(cx).titulo());
                let titulo_antes = if es_de_panel { titulo_de(self, cx) } else { None };
                let estado_cambio = self.trama(t, cx);
                let titulo_cambio = es_de_panel && titulo_de(self, cx) != titulo_antes;
                if afecta_a_lo_visible(tipo, panel, visible, estado_cambio, titulo_cambio) {
                    // Lo que llega solo (estado, flujo, un título) no tiene prisa: se junta con la salida de los
                    // paneles en un cuadro. Lo demás (lista, apertura, fin de un proceso) responde a una acción.
                    // Las cifras de disco de la barra de estado llegan solas cada 60 s; con el panel «Espacio» abierto la respuesta
                    // es de una acción del usuario y se pinta al instante.
                    let disco_solo = tipo == Tipo::Espacio && !self.espacio.abierto();
                    if matches!(tipo, Tipo::Estado | Tipo::Flujo) || disco_solo || (tipo == Tipo::Datos && panel != 0) {
                        self.repintar_ritmo(cx);
                    } else {
                        cx.notify();
                    }
                }
                if tipo == Tipo::Estado && estado_cambio {
                    self.asegurar_animacion(cx);
                }
            }
        }
    }

    /// Pide un repintado con el ritmo compartido (ver `ritmo`): ya si hace tiempo que no hay cuadro, si no al
    /// instante en que se cumple el mínimo (el mismo que usan los paneles, así todo cae en un solo cuadro).
    fn repintar_ritmo(&mut self, cx: &mut Context<Self>) {
        let plan = self.ritmo.borrow().pedir(std::time::Instant::now());
        match plan {
            crate::ritmo::Plan::Ahora => {
                self.ritmo.borrow_mut().cuadro(std::time::Instant::now());
                cx.notify();
            }
            crate::ritmo::Plan::En(espera) => {
                if self.repintado_diferido {
                    return;
                }
                self.repintado_diferido = true;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(espera).await;
                    let _ = this.update(cx, |r: &mut Raiz, cx| {
                        r.repintado_diferido = false;
                        r.ritmo.borrow_mut().cuadro(std::time::Instant::now());
                        cx.notify();
                    });
                })
                .detach();
            }
        }
    }

    /// `Some(visible)` si el panel con ese id es de esta ventana; visible = está en la pestaña activa.
    fn panel_visible(&self, id: u32, cx: &Context<Self>) -> Option<bool> {
        let (local, _) = self.paneles.iter().find(|(_, p)| p.read(cx).id() == Some(id))?;
        Some(self.pestanas.actual().is_some_and(|p| p.nodo.paneles().contains(local)))
    }

    fn crear_panel(&mut self, local: u32, sesion: Sesion, titulo: Option<String>, cwd: Option<String>, cx: &mut Context<Self>) {
        let Some(c) = self.conexion.clone() else { return };
        let (medidor, pend, lect, tam_ref, ritmo) = (self.medidor.clone(), self.pendientes.clone(), self.lecturas.clone(), self.tam_ref.clone(), self.ritmo.clone());
        let ajustes = crate::panel::Ajustes {
            distro: self.args.distro.clone().unwrap_or_default(),
            copiar_al_seleccionar: self.args.copiar_al_seleccionar,
        };
        let e = cx.new(|cx| Panel::nuevo(c, medidor, sesion, titulo, pend, lect, cwd, tam_ref, ritmo, ajustes, cx));
        self.paneles.insert(local, e);
    }

    fn panel_con_id(&self, id: u32, cx: &Context<Self>) -> Option<Entity<Panel>> {
        self.paneles.values().find(|p| p.read(cx).id() == Some(id)).cloned()
    }

    /// Panel con foco de la pestaña activa.
    fn panel_foco(&self) -> Option<Entity<Panel>> {
        self.pestanas.foco().and_then(|l| self.paneles.get(&l)).cloned()
    }

    fn al_lista(&mut self, vivos: Vec<PanelVivo>, cx: &mut Context<Self>) {
        if self.lista_recibida {
            return;
        }
        self.lista_recibida = true;
        // Reenganche: una pestaña por panel, vivo o muerto (un muerto muestra su búfer y su `Salida`,
        // y al cerrar su pestaña se manda `Cerrar`); se activa la primera.
        let plan = plan_reenganche(&vivos);
        if plan.pestana_nueva {
            self.pestana_nueva(cx);
        }
        let conectada = self.conexion.is_some();
        for v in plan.pestanas.iter().filter(|_| conectada) {
            let local = self.pestanas.nueva();
            self.crear_panel(local, Sesion::adoptar(v.panel), v.titulo.clone(), vivos.iter().find(|x| x.panel == v.panel).map(|x| x.cwd.clone()).filter(|c| !c.is_empty()), cx);
        }
        if !plan.pestanas.is_empty() {
            self.pestanas.ir_a(1);
        }
        self.pedir_foco = true;
    }

    /// Atiende una trama. `true` si era un `Estado` que cambió algo.
    fn trama(&mut self, t: dak_trama::Trama, cx: &mut Context<Self>) -> bool {
        match t.tipo {
            // `Datos` del panel 0 es un mensaje del demonio (rechazo de ventana, fallo al abrir).
            Tipo::Datos if t.panel == 0 => {
                let m = String::from_utf8_lossy(&t.carga).into_owned();
                registrar(&format!("mensaje de dakd: {m}"));
                self.avisar(&m, cx);
            }
            Tipo::Datos => match self.panel_con_id(t.panel, cx) {
                Some(p) => p.update(cx, |p, cx| p.alimentar(&t.carga, cx)),
                // Panel que esta ventana aún no conoce: puede ser que su eco de `Abrir` vaya detrás.
                // Se guarda un rato corto; lo que caduque se descarta devolviendo el crédito.
                None => self.guardar_huerfana(t.panel, Pendiente::Datos(t.carga), cx),
            },
            Tipo::Abrir => self.eco_abrir(t.panel, &t.carga, cx),
            Tipo::Relevo => self.vista.al_relevo(&t.carga),
            Tipo::Leer => self.respuesta_leer(t.carga, cx),
            Tipo::Control => match serde_json::from_slice::<Control>(&t.carga) {
                Ok(Control::Traer) => self.traer(cx),
                Ok(Control::Enfocar { slug }) => {
                    self.traer(cx);
                    self.pedir_proyecto_de_la_barra(&slug, Vec::new(), cx);
                }
                // `Secuencia` es de la ventana al demonio: de él nunca llega.
                Ok(Control::Reenganchar | Control::Secuencia) => {}
                Err(e) => registrar(&format!("Control ilegible: {e}")),
            },
            Tipo::Lista => match serde_json::from_slice::<Vec<PanelVivo>>(&t.carga) {
                Ok(v) => self.al_lista(v, cx),
                Err(e) => registrar(&format!("Lista ilegible: {e}")),
            },
            Tipo::Salida => match self.panel_con_id(t.panel, cx) {
                Some(p) => p.update(cx, |p, cx| p.al_salida(codigo_salida(&t.carga), cx)),
                None => self.guardar_huerfana(t.panel, Pendiente::Salida(codigo_salida(&t.carga)), cx),
            },
            Tipo::Conversaciones => match serde_json::from_slice::<RespuestaConversaciones>(&t.carga) {
                Ok(r) => return self.retomar.recibir(&r),
                Err(e) => registrar(&format!("Conversaciones ilegible: {e}")),
            },
            Tipo::Esperas => match serde_json::from_slice::<RespuestaEsperas>(&t.carga) {
                Ok(r) => return self.esperas.recibir(&r),
                Err(e) => registrar(&format!("Esperas ilegible: {e}")),
            },
            Tipo::Espacio => match serde_json::from_slice::<RespuestaEspacio>(&t.carga) {
                Ok(r) => {
                    self.espacio.recibir_espacio(&r);
                    return true;
                }
                Err(e) => registrar(&format!("Espacio ilegible: {e}")),
            },
            Tipo::Pesos => match serde_json::from_slice::<RespuestaPesos>(&t.carga) {
                Ok(r) => return self.espacio.recibir_pesos(&r),
                Err(e) => registrar(&format!("Pesos ilegible: {e}")),
            },
            Tipo::Limpieza => match serde_json::from_slice::<AvanceLimpieza>(&t.carga) {
                Ok(a) => return self.espacio.recibir_limpieza(&a),
                Err(e) => registrar(&format!("Limpieza ilegible: {e}")),
            },
            Tipo::Revision => match serde_json::from_slice::<RespuestaRevision>(&t.carga) {
                Ok(r) => return self.espacio.recibir_revision(&r),
                Err(e) => registrar(&format!("Revision ilegible: {e}")),
            },
            Tipo::RutaWin => match serde_json::from_slice::<RespuestaRutaWin>(&t.carga) {
                Ok(r) => self.al_ruta_win(r, cx),
                Err(e) => registrar(&format!("RutaWin ilegible: {e}")),
            },
            Tipo::Flujo => match serde_json::from_slice::<dak_proto::FlujoSesion>(&t.carga) {
                Ok(f) => {
                    self.flujo_sus.recibir(f);
                    return true;
                }
                Err(e) => registrar(&format!("Flujo ilegible: {e}")),
            },
            Tipo::Proyecto => match serde_json::from_slice::<RespuestaProyecto>(&t.carga) {
                Ok(r) => {
                    match (r.error, r.mensaje) {
                        (Some(e), _) => {
                            registrar(&format!("Proyecto: {e}"));
                            self.avisar(&crate::saneado::sanear(&e, None), cx);
                        }
                        (None, Some(m)) => self.avisar(&crate::saneado::sanear(&m, None), cx),
                        (None, None) => {}
                    }
                    return true;
                }
                Err(e) => registrar(&format!("Proyecto ilegible: {e}")),
            },
            Tipo::Estado => {
                if self.modelo.recibir(&t.carga) {
                    // El vocabulario y las funciones opcionales salen de la configuración de dakd.
                    let interfaz = self.modelo.interfaz();
                    crate::vocab::fijar(&interfaz.nombre_grupo);
                    self.espacio.fijar_revision(interfaz.revision);
                    self.barra = self.textos_barra();
                    let ahora = self.ms();
                    for id in &self.modelo.recien_terminadas {
                        self.terminadas.insert(id.clone(), ahora);
                    }
                    if !self.modelo.recien_terminadas.is_empty() {
                        self.programar_fin_del_verde(cx);
                    }
                    return true;
                }
            }
            _ => {}
        }
        false
    }

    fn devolver_credito(&self, descartado: Vec<(u32, usize)>) {
        if let Some(c) = &self.conexion {
            for (panel, bytes) in descartado {
                c.enviar(trama_credito(panel, bytes));
            }
        }
    }

    /// Guarda lo de un panel desconocido y programa la purga de lo que caduque (devuelve su crédito).
    fn guardar_huerfana(&mut self, panel: u32, p: Pendiente, cx: &mut Context<Self>) {
        let descartado = self.huerfanas.guardar(Instant::now(), panel, p);
        self.devolver_credito(descartado);
        if self.purga_programada {
            return;
        }
        self.purga_programada = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(CADUCIDAD_HUERFANAS + Duration::from_millis(100)).await;
            let sigue = this.update(cx, |r: &mut Raiz, _| {
                let caducado = r.huerfanas.purgar(Instant::now());
                r.devolver_credito(caducado);
                r.purga_programada = !r.huerfanas.vacia();
                r.purga_programada
            });
            if !matches!(sigue, Ok(true)) {
                break;
            }
        })
        .detach();
    }

    /// Muestra un aviso temporal (tostada) que se retira solo a los 6 s o con un clic (Esc nunca se consume: llega al panel).
    fn avisar(&mut self, texto: &str, cx: &mut Context<Self>) {
        self.vista.mensaje_demonio(texto);
        self.aviso_gen += 1;
        let gen = self.aviso_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            let _ = this.update(cx, |r: &mut Raiz, cx| {
                if r.aviso_gen == gen && r.vista.aviso.is_some() {
                    r.vista.descartar_aviso();
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Respuesta de `dakd` a un pedido de lectura: va al panel que lo hizo (emparejada por `solicitud`).
    fn respuesta_leer(&mut self, carga: Vec<u8>, cx: &mut Context<Self>) {
        let Some((json, resto)) = dak_trama::desempaquetar_leer(&carga) else {
            registrar("Leer ilegible: carga truncada");
            return;
        };
        let desde = carga.len() - resto.len();
        let r = match serde_json::from_slice::<dak_trama::RespuestaLeer>(json) {
            Ok(r) => r,
            Err(e) => {
                registrar(&format!("Leer ilegible: {e}"));
                return;
            }
        };
        let dueno = self.lecturas.borrow_mut().resolver(Some(r.solicitud)).and_then(|w| w.upgrade());
        if let Some(p) = dueno {
            p.update(cx, |p, cx| p.al_leer(r, carga, desde, cx));
        }
    }

    /// Respuesta del demonio a un `Abrir`, emparejada por `solicitud`. Si falló (`panel` 0 con
    /// `error`), se quita la pestaña provisional y se avisa; si el panel ya se cerró, el recién
    /// creado en el demonio se cierra también.
    fn eco_abrir(&mut self, id: u32, carga: &[u8], cx: &mut Context<Self>) {
        let eco: EcoAbrir = serde_json::from_slice(carga).unwrap_or_default();
        let dueno = self.pendientes.borrow_mut().resolver(eco.solicitud).and_then(|w| w.upgrade());
        let local = dueno.as_ref().and_then(|p| self.paneles.iter().find(|(_, e)| e.entity_id() == p.entity_id()).map(|(l, _)| *l));
        if let Some(error) = eco.error {
            if let Some(local) = local {
                self.paneles.remove(&local);
                if self.pestanas.cerrar(local) == Cierre::Vacio {
                    self.pestana_nueva(cx);
                }
                self.pedir_foco = true;
            }
            registrar(&format!("fallo al abrir: {error}"));
            self.avisar(&error, cx);
            return;
        }
        match (dueno, local) {
            (Some(p), Some(_)) => {
                p.update(cx, |p, _| p.al_abrir(id));
                // Lo que llegó antes que el eco se aplica ahora, en orden.
                let (pendientes, caducado) = self.huerfanas.tomar(Instant::now(), id);
                self.devolver_credito(caducado);
                for item in pendientes {
                    p.update(cx, |p, cx| match item {
                        Pendiente::Datos(d) => p.alimentar(&d, cx),
                        Pendiente::Salida(c) => p.al_salida(c, cx),
                    });
                }
            }
            _ => {
                let _ = self.huerfanas.tomar(Instant::now(), id);
                if let Some(c) = &self.conexion {
                    c.enviar(dak_trama::Trama { tipo: Tipo::Cerrar, panel: id, carga: Vec::new() });
                }
            }
        }
    }

    /// Trae la ventana al frente (restaurándola si estaba minimizada).
    fn traer(&self, cx: &mut Context<Self>) {
        let ventanas = cx.windows();
        // Fuera de la actualización actual: la ventana no se puede actualizar mientras se pinta o despacha.
        cx.spawn(async move |_, cx| {
            for v in ventanas {
                let _ = v.update(cx, |_, window, _| window.activate_window());
            }
        })
        .detach();
    }

    /// Paneles de la ventana con id del demonio y el proyecto con la que se abrió su pestaña.
    fn paneles_con_proyecto(&self, cx: &Context<Self>) -> Vec<(u32, Option<String>)> {
        let mut v = Vec::new();
        for p in &self.pestanas.lista {
            for local in p.nodo.paneles() {
                if let Some(id) = self.paneles.get(&local).and_then(|e| e.read(cx).id()) {
                    v.push((id, p.proyecto.clone()));
                }
            }
        }
        v
    }

    /// Proyecto (slug) de un panel del demonio: la de su pestaña si se abrió con una, si no la que dice el
    /// `Estado` (`PanelEstado.proyecto`).
    fn proyecto_de_panel(&self, id: u32, cx: &Context<Self>) -> Option<String> {
        let de_pestana = self.pestanas.lista.iter().find(|p| p.nodo.paneles().iter().any(|l| self.paneles.get(l).is_some_and(|e| e.read(cx).id() == Some(id)))).and_then(|p| p.proyecto.clone());
        de_pestana.or_else(|| self.modelo.estado()?.paneles.iter().find(|x| x.panel == id)?.proyecto.clone())
    }

    /// «Abrir nueva» de la franja y del menú: deja la confirmación de conversación nueva en el proyecto.
    fn pedir_nueva(&mut self, slug: &str, cx: &mut Context<Self>) {
        if !self.lista_recibida || matches!(self.vista.pantalla, Pantalla::Error(_)) {
            return;
        }
        let Some(estado) = self.modelo.estado() else { return };
        self.confirmar.pedir_nueva(estado, slug);
        self.pedir_foco = true;
        cx.notify();
    }

    /// Enfoca la pestaña del panel `id` del demonio.
    fn enfocar_panel_de_proyecto(&mut self, id: u32, cx: &mut Context<Self>) {
        if let Some(local) = self.paneles.iter().find(|(_, p)| p.read(cx).id() == Some(id)).map(|(l, _)| *l) {
            self.pestanas.enfocar(local);
        }
    }

    /// Clic en un proyecto o `Control::Enfocar`: enfoca su pestaña o, si está cerrada, pide confirmar.
    fn pedir_proyecto_de_la_barra(&mut self, slug: &str, de: Vec<String>, cx: &mut Context<Self>) {
        if !self.lista_recibida || matches!(self.vista.pantalla, Pantalla::Error(_)) {
            return;
        }
        let Some(estado) = self.modelo.estado() else { return };
        let paneles = self.paneles_con_proyecto(cx);
        if let Pedido::Enfocar(id) = self.confirmar.pedir(estado, &paneles, slug, de) {
            self.enfocar_panel_de_proyecto(id, cx);
        }
        self.pedir_foco = true;
        cx.notify();
    }

    /// Enter en la confirmación (`repetida`: autorrepetición de una tecla mantenida). La decisión
    /// es de `Confirmacion::aceptar`, que vuelve a mirar el estado de ahora.
    fn aceptar_proyecto(&mut self, repetida: bool, cx: &mut Context<Self>) {
        let paneles = self.paneles_con_proyecto(cx);
        match self.confirmar.aceptar(self.modelo.estado(), &paneles, repetida) {
            Some(Accion::Enfocar(id)) => self.enfocar_panel_de_proyecto(id, cx),
            // Sin conexión no se crea ni la pestaña: nunca queda una pestaña sin panel.
            Some(Accion::Abrir { .. }) if self.conexion.is_none() => {}
            Some(Accion::Abrir { slug, nombre, retomar }) => {
                let local = self.pestanas.nueva_proyecto(&slug);
                let sesion = match &retomar {
                    Some(id) => Sesion::abrir_proyecto_retomando(&slug, &nombre, id),
                    None => Sesion::abrir_proyecto(&slug, &nombre),
                };
                self.crear_panel(local, sesion, Some(nombre), None, cx);
            }
            Some(Accion::Desconocida) | None => {}
        }
        self.pedir_foco = true;
        cx.notify();
    }

    /// Conversaciones con una sesión viva: `Some(panel)` si está en una pestaña de esta ventana, `None`
    /// si vive fuera de Dak. Así la lista de «Retomar…» enfoca en vez de lanzar otro `claude --resume`.
    fn vivas_retomar(&self, cx: &Context<Self>) -> Vivas {
        let Some(e) = self.modelo.estado() else { return Vivas::new() };
        e.espacios
            .iter()
            .flat_map(|x| x.sesiones.iter())
            .chain(e.sin_espacio.iter())
            .map(|s| (s.session_id.clone(), s.panel.filter(|&p| self.panel_con_id(p, cx).is_some())))
            .collect()
    }

    /// «Retomar…» en un proyecto: abre la lista y pide sus conversaciones a `dakd`.
    fn pedir_retomar(&mut self, slug: &str, cx: &mut Context<Self>) {
        if !self.lista_recibida || matches!(self.vista.pantalla, Pantalla::Error(_)) || self.selector.abierto() {
            return;
        }
        let Some(nombre) = self.modelo.filas.iter().find(|f| f.slug == slug).map(|f| f.nombre.clone()) else { return };
        // Una confirmación pendiente se descarta: la lista manda ahora.
        self.confirmar.cancelar();
        let e = self.retomar.abrir(slug, &nombre);
        self.aplicar_efecto_retomar(e, cx);
    }

    /// Ejecuta lo que decidió la lista «Retomar…».
    fn aplicar_efecto_retomar(&mut self, e: EfectoRetomar, cx: &mut Context<Self>) {
        match e {
            EfectoRetomar::Nada => {}
            EfectoRetomar::Pedir { solicitud, slug } => {
                if let Some(c) = &self.conexion {
                    let p = PedidoConversaciones { solicitud, slug };
                    c.enviar(dak_trama::Trama { tipo: Tipo::Conversaciones, panel: 0, carga: serde_json::to_vec(&p).unwrap_or_default() });
                }
            }
            EfectoRetomar::Cerrar => self.pedir_foco = true,
            EfectoRetomar::Enfocar { panel } => {
                self.enfocar_panel_de_proyecto(panel, cx);
                self.pedir_foco = true;
            }
            EfectoRetomar::Elegir { slug, id, titulo, .. } => {
                // Elegir no abre nada: deja la confirmación «¿Abrir X retomando "…"?» (Enter / Esc).
                if let Some(estado) = self.modelo.estado() {
                    self.confirmar.pedir_retomar(estado, &slug, &id, &titulo);
                }
                self.pedir_foco = true;
            }
        }
        cx.notify();
    }

    /// Pliega o despliega «Cerradas» y lo recuerda.
    fn alternar_cerradas(&mut self, cx: &mut Context<Self>) {
        self.cerradas_abiertas = !self.cerradas_abiertas;
        if let Some(r) = ruta_por_defecto() {
            EstadoVentana::al_desplegar_cerradas(self.flujo, self.cerradas_abiertas).guardar(&r);
        }
        cx.notify();
    }

    /// Pliega o despliega un grupo de la barra lateral. Solo «Cerradas» se recuerda.
    fn alternar_grupo(&mut self, g: Grupo, cx: &mut Context<Self>) {
        match g {
            Grupo::Activas => self.activas_abiertas = !self.activas_abiertas,
            Grupo::Otras => self.otras_abiertas = !self.otras_abiertas,
            Grupo::Cerradas => return self.alternar_cerradas(cx),
        }
        self.asegurar_animacion(cx);
        cx.notify();
    }

    /// Abre el campo de búsqueda de la barra lateral (la muestra si estaba oculta).
    fn abrir_busqueda(&mut self, cx: &mut Context<Self>) {
        self.lateral = true;
        self.busqueda.abrir();
        cx.notify();
    }

    /// Panel local (id de la ventana) de un panel del demonio.
    fn local_de_panel(&self, id: u32, cx: &Context<Self>) -> Option<u32> {
        self.paneles.iter().find(|(_, p)| p.read(cx).id() == Some(id)).map(|(l, _)| *l)
    }

    /// Posición de la pestaña del proyecto en esta ventana y si vive aquí (`proyectos::accion` decide).
    fn pestana_de_proyecto(&self, slug: &str, cx: &Context<Self>) -> (Option<usize>, bool) {
        let Some(estado) = self.modelo.estado() else { return (None, false) };
        match crate::proyectos::accion(estado, &self.paneles_con_proyecto(cx), slug) {
            crate::proyectos::Accion::Enfocar(id) => (self.local_de_panel(id, cx).and_then(|l| self.pestanas.pestana_de(l)), true),
            _ => (None, false),
        }
    }

    /// Título de la pestaña `i` como se ve: el nombre puesto a mano o el del panel con foco.
    fn nombre_pestana(&self, i: usize, cx: &Context<Self>) -> String {
        if let Some(n) = self.pestanas.nombre_manual(i, &self.nombres_pestana) {
            return n.to_string();
        }
        self.pestanas.lista.get(i).and_then(|p| self.paneles.get(&p.foco)).map(|e| e.read(cx).titulo()).unwrap_or_else(|| "Terminal".to_string())
    }

    fn abrir_menu(&mut self, objetivo: Objetivo, cabecera: (String, String), items: Vec<ItemMenu>, pos: (f32, f32), window: &Window) {
        let v = window.viewport_size();
        let pos = menu::ubicar(pos, menu::alto(&items), (f32::from(v.width), f32::from(v.height)));
        self.menu.abrir(objetivo, cabecera, items, pos);
    }

    /// Clic derecho (o tecla Menú) sobre un proyecto de la barra lateral.
    fn abrir_menu_proyecto(&mut self, i: usize, pos: (f32, f32), window: &Window, cx: &mut Context<Self>) {
        let Some(f) = self.modelo.filas.get(i) else { return };
        let (slug, nombre) = (f.slug.clone(), f.nombre.clone());
        let modelo = crate::vista_modelo::etiqueta_modelo(f.modelo.as_deref()).map(|m| m.texto);
        let detalle = match modelo {
            Some(m) => format!("{m} \u{b7} {}", f.etiqueta),
            None => f.etiqueta.to_string(),
        };
        let (pestana, vive_en_dak) = self.pestana_de_proyecto(&slug, cx);
        let carpeta = self.modelo.estado().and_then(|e| e.espacios.iter().find(|x| x.slug == slug)).is_some_and(|x| x.workspace.as_deref().is_some_and(|w| !w.trim().is_empty()));
        let esperas_disponibles = self.modelo.interfaz().esperas;
        let c = ContextoProyecto { nombre: nombre.clone(), detalle: detalle.clone(), pestana, esperas: f.espera, fijada: self.fijadas.contains(&slug), carpeta, vive_en_dak, esperas_disponibles };
        self.abrir_menu(Objetivo::Proyecto { slug }, menu::cabecera_proyecto(&nombre, &detalle), menu::items_proyecto(&c), pos, window);
        cx.notify();
    }

    /// Clic derecho sobre una pestaña.
    fn abrir_menu_pestana(&mut self, i: usize, pos: (f32, f32), window: &Window, cx: &mut Context<Self>) {
        if i >= self.pestanas.lista.len() {
            return;
        }
        let nombre = self.nombre_pestana(i, cx);
        let c = ContextoPestana { nombre: nombre.clone(), indice: i };
        let panel = self.pestanas.lista[i].foco;
        self.abrir_menu(Objetivo::Pestana { panel }, menu::cabecera_pestana(&nombre, i), menu::items_pestana(&c), pos, window);
        cx.notify();
    }

    /// Clic derecho sobre una sesión de «Otras sesiones».
    fn abrir_menu_otra(&mut self, k: usize, pos: (f32, f32), window: &Window, cx: &mut Context<Self>) {
        let Some(o) = self.modelo.otras.get(k) else { return };
        let tiene_panel = o.panel.and_then(|id| self.local_de_panel(id, cx)).is_some();
        let (nombre, estado) = (o.nombre.clone(), o.estado);
        let e = crate::vista_modelo::etiqueta_otra(o);
        let palabra = match estado {
            crate::vista_modelo::EstadoProyecto::Necesita => "te necesita",
            crate::vista_modelo::EstadoProyecto::Trabajando => "trabajando",
            _ => "quieta",
        };
        let puede_guardar = self.modelo.interfaz().origen != dak_proto::OrigenProyectos::Externo;
        let c = ContextoOtra { nombre: nombre.clone(), tiene_panel, puede_guardar, tiene_sesion: o.session_id.is_some() };
        let panel = o.panel.unwrap_or(0);
        let session_id = o.session_id.clone();
        self.abrir_menu(Objetivo::Otra { panel, session_id }, menu::cabecera_proyecto(&nombre, &format!("{} \u{b7} {palabra}", e.texto)), menu::items_otra(&c), pos, window);
        cx.notify();
    }

    /// Tecla Menú o Mayús+F10: el menú del proyecto del panel enfocado (o el de su pestaña), donde está el ratón.
    fn abrir_menu_teclado(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.lista_recibida || matches!(self.vista.pantalla, Pantalla::Error(_)) {
            return;
        }
        let pos = self.raton;
        let foco_id = self.panel_foco().and_then(|p| p.read(cx).id());
        let fila = foco_id.and_then(|id| self.modelo.filas.iter().position(|f| f.paneles.contains(&id)));
        match fila {
            Some(i) if self.lateral => self.abrir_menu_proyecto(i, pos, window, cx),
            _ => {
                let a = self.pestanas.activa;
                self.abrir_menu_pestana(a, pos, window, cx)
            }
        }
    }

    /// Ejecuta lo que decidió el menú.
    fn aplicar_efecto_menu(&mut self, e: EfectoMenu, cx: &mut Context<Self>) {
        match e {
            EfectoMenu::Nada => {}
            EfectoMenu::Cerrar => self.pedir_foco = true,
            EfectoMenu::Ejecutar(objetivo, accion) => {
                self.pedir_foco = true;
                self.ejecutar_menu(objetivo, accion, cx);
            }
        }
        cx.notify();
    }

    fn ejecutar_menu(&mut self, objetivo: Objetivo, accion: AccionMenu, cx: &mut Context<Self>) {
        match (objetivo, accion) {
            (Objetivo::Proyecto { slug }, AccionMenu::IrAPestana) => self.pedir_proyecto_de_la_barra(&slug, Vec::new(), cx),
            (Objetivo::Proyecto { slug }, AccionMenu::NuevaConversacion) => self.pedir_nueva(&slug, cx),
            (Objetivo::Proyecto { slug }, AccionMenu::Retomar) => self.pedir_retomar(&slug, cx),
            (Objetivo::Proyecto { slug }, AccionMenu::VerEsperas) => {
                let Some(nombre) = self.modelo.filas.iter().find(|f| f.slug == slug).map(|f| f.nombre.clone()) else { return };
                let e = self.esperas.abrir(&slug, &nombre);
                self.aplicar_efecto_esperas(e, cx);
            }
            (Objetivo::Proyecto { slug }, AccionMenu::AbrirCarpeta) => self.pedir_carpeta(&slug, cx),
            (Objetivo::Proyecto { slug }, AccionMenu::CopiarRuta) => {
                let ruta = self.modelo.estado().and_then(|e| e.espacios.iter().find(|x| x.slug == slug)).and_then(|x| x.workspace.clone());
                match ruta.map(|r| crate::saneado::sanear(&r, None)).filter(|r| !r.trim().is_empty()) {
                    Some(r) => self.copiar(r, "Ruta copiada", cx),
                    None => self.avisar("No se conoce la carpeta de este proyecto", cx),
                }
            }
            (Objetivo::Proyecto { slug }, AccionMenu::Fijar) => self.fijar(&slug, true, cx),
            (Objetivo::Proyecto { slug }, AccionMenu::Soltar) => self.fijar(&slug, false, cx),
            (Objetivo::Proyecto { slug }, AccionMenu::CerrarSesion) => {
                let nombre = self.modelo.filas.iter().find(|f| f.slug == slug).map(|f| f.nombre.clone()).unwrap_or_else(|| slug.clone());
                let paneles = self.paneles_de_la_proyecto(&slug, cx);
                if !paneles.is_empty() {
                    self.cierre.pedir(Que::Sesion { slug, nombre, paneles });
                }
            }
            // Pestañas y otras sesiones se piden por identidad (id de panel): al ejecutar se vuelve a buscar
            // su posición de ahora, y si ya no existen no se hace nada.
            (Objetivo::Pestana { panel }, AccionMenu::Renombrar) => self.empezar_renombrar(panel, cx),
            (Objetivo::Pestana { panel }, AccionMenu::DividirDerecha) => {
                if let Some(i) = self.pestanas.pestana_de(panel) {
                    self.pestanas.ir_a(i + 1);
                    self.atajo(Atajo::DividirVertical, cx);
                }
            }
            (Objetivo::Pestana { panel }, AccionMenu::DividirAbajo) => {
                if let Some(i) = self.pestanas.pestana_de(panel) {
                    self.pestanas.ir_a(i + 1);
                    self.atajo(Atajo::DividirHorizontal, cx);
                }
            }
            (Objetivo::Pestana { panel }, AccionMenu::CerrarPestana) => {
                if let Some(i) = self.pestanas.pestana_de(panel) {
                    let nombre = self.nombre_pestana(i, cx);
                    self.cierre.pedir(Que::Pestana { panel, nombre });
                }
            }
            (Objetivo::Otra { panel, .. }, AccionMenu::Ir) => {
                if self.modelo.otras.iter().any(|o| o.panel == Some(panel)) {
                    self.enfocar_panel_de_proyecto(panel, cx);
                    self.pedir_foco = true;
                }
            }
            (Objetivo::Otra { panel, .. }, AccionMenu::Renombrar) => {
                if let Some(l) = self.local_de_panel(panel, cx) {
                    self.empezar_renombrar(l, cx);
                }
            }
            (Objetivo::Otra { session_id, .. }, AccionMenu::GuardarProyecto) => self.pedir_proyecto(AccionProyecto::Guardar, session_id, cx),
            (Objetivo::Otra { panel, .. }, AccionMenu::CerrarOtra) => {
                if let Some(o) = self.modelo.otras.iter().find(|o| o.panel == Some(panel)) {
                    self.cierre.pedir(Que::Otra { panel, nombre: o.nombre.clone(), session_id: o.session_id.clone() });
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// Pide a dakd guardar una sesión como proyecto o abrir `config.toml`; su respuesta llega como un aviso.
    fn pedir_proyecto(&mut self, accion: AccionProyecto, session_id: Option<String>, cx: &mut Context<Self>) {
        let Some(c) = &self.conexion else { return };
        self.proyecto_solicitudes += 1;
        let p = PedidoProyecto { solicitud: self.proyecto_solicitudes, accion, session_id };
        c.enviar(dak_trama::Trama { tipo: Tipo::PedirProyecto, panel: 0, carga: serde_json::to_vec(&p).unwrap_or_default() });
        cx.notify();
    }

    /// Copia un texto al portapapeles y lo dice con una tostada.
    fn copiar(&mut self, texto: String, aviso: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(texto));
        self.avisar(aviso, cx);
    }

    /// Fija o suelta un proyecto arriba de su grupo y lo recuerda.
    fn fijar(&mut self, slug: &str, fijar: bool, cx: &mut Context<Self>) {
        self.fijadas.retain(|s| s != slug);
        if fijar {
            self.fijadas.insert(0, slug.to_string());
        }
        self.fijadas.truncate(crate::estado_ventana::MAX_FIJADAS);
        if let Some(r) = ruta_por_defecto() {
            EstadoVentana::al_fijar(self.flujo, self.fijadas.clone()).guardar(&r);
        }
        cx.notify();
    }

    /// «Abrir carpeta en el Explorador»: pide a dakd la ruta de Windows de la carpeta del proyecto (él la
    /// toma de su propio estado; la ventana no manda rutas).
    fn pedir_carpeta(&mut self, slug: &str, cx: &mut Context<Self>) {
        let Some(c) = &self.conexion else { return };
        self.ruta_solicitudes += 1;
        let n = self.ruta_solicitudes;
        self.ruta_pendiente = Some(n);
        let p = PedidoRutaWin { solicitud: n, slug: Some(slug.to_string()), panel: None };
        c.enviar(dak_trama::Trama { tipo: Tipo::PedirRutaWin, panel: 0, carga: serde_json::to_vec(&p).unwrap_or_default() });
        cx.notify();
    }

    /// Respuesta de dakd con la ruta de Windows: se abre en el Explorador, sin shell.
    fn al_ruta_win(&mut self, r: RespuestaRutaWin, cx: &mut Context<Self>) {
        if self.ruta_pendiente != Some(r.solicitud) {
            return;
        }
        self.ruta_pendiente = None;
        match r.ruta {
            Some(ruta) => {
                // La comprobación de directorio toca el disco (puede ser una unidad de red lenta): fuera del hilo
                // de la interfaz. Se abre con el verbo `explore` y la ruta como un solo valor.
                cx.spawn(async move |this, cx| {
                    let r = cx.background_executor().spawn(async move { externos::carpeta_para_abrir(&ruta, externos::es_directorio) }).await;
                    let _ = this.update(cx, |v: &mut Raiz, cx| {
                        if let Err(e) = r.and_then(|c| externos::abrir_carpeta(&c)) {
                            registrar(&e);
                            v.avisar(&e, cx);
                        }
                    });
                })
                .detach();
            }
            None => {
                let m = format!("No se pudo abrir la carpeta: {}", r.error.unwrap_or_else(|| "sin motivo".to_string()));
                self.avisar(&m, cx);
            }
        }
    }

    /// Pide a dakd las cifras baratas de disco (solo C: y WSL) para el indicador de la barra de estado.
    fn pedir_disco(&mut self) {
        if let Some(c) = &self.conexion {
            let solicitud = self.espacio.siguiente_solicitud();
            let p = PedidoEspacio { solicitud, solo_disco: true };
            c.enviar(dak_trama::Trama { tipo: Tipo::PedirEspacio, panel: 0, carga: serde_json::to_vec(&p).unwrap_or_default() });
        }
    }

    /// Abre el panel «Espacio» (clic en el indicador de la barra de estado).
    fn abrir_espacio(&mut self, cx: &mut Context<Self>) {
        let e = self.espacio.abrir();
        self.aplicar_efecto_espacio(e, cx);
    }

    /// Ejecuta lo que decidió el panel «Espacio». La ventana solo pide: dakd mide y limpia.
    fn aplicar_efecto_espacio(&mut self, e: panel_espacio::Efecto, cx: &mut Context<Self>) {
        use panel_espacio::Efecto as E;
        let enviar = |this: &Self, tipo: Tipo, carga: Vec<u8>| {
            if let Some(c) = &this.conexion {
                c.enviar(dak_trama::Trama { tipo, panel: 0, carga });
            }
        };
        // Sin respuesta en `ESPERA_LARGA_S`: «no disponible ahora» en vez de «midiendo» para siempre.
        let caducar = |solicitud: u32, cx: &mut Context<Self>| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(panel_espacio::ESPERA_LARGA_S)).await;
                let _ = this.update(cx, |r: &mut Raiz, cx| {
                    if r.espacio.caducar(solicitud) {
                        cx.notify();
                    }
                });
            })
            .detach();
        };
        match e {
            E::Nada => {}
            E::Pedir { solicitud, solo_disco } => enviar(self, Tipo::PedirEspacio, serde_json::to_vec(&PedidoEspacio { solicitud, solo_disco }).unwrap_or_default()),
            E::Medir { solicitud } => enviar(self, Tipo::MedirEspacio, serde_json::to_vec(&PedidoEspacio { solicitud, solo_disco: false }).unwrap_or_default()),
            E::Cerrar => self.pedir_foco = true,
            E::PedirPesos { solicitud, slug } => {
                enviar(self, Tipo::PedirPesos, serde_json::to_vec(&PedidoPesos { solicitud, slug }).unwrap_or_default());
                caducar(solicitud, cx);
            }
            E::Limpiar { solicitud, ids } => enviar(self, Tipo::Limpiar, serde_json::to_vec(&PedidoLimpiar { solicitud, ids }).unwrap_or_default()),
            E::PedirRevision { solicitud, slug } => {
                enviar(self, Tipo::PedirRevision, serde_json::to_vec(&PedidoRevision { solicitud, slug }).unwrap_or_default());
                caducar(solicitud, cx);
            }
            E::AbrirCarpeta { slug } => self.pedir_carpeta(&slug, cx),
        }
        cx.notify();
    }

    /// Ejecuta lo que decidió la lista «Ver lo que te espera».
    fn aplicar_efecto_esperas(&mut self, e: lista_esperas::Efecto, cx: &mut Context<Self>) {
        match e {
            lista_esperas::Efecto::Nada => {}
            lista_esperas::Efecto::Pedir { solicitud, slug } => {
                if let Some(c) = &self.conexion {
                    let p = PedidoEsperas { solicitud, slug };
                    c.enviar(dak_trama::Trama { tipo: Tipo::PedirEsperas, panel: 0, carga: serde_json::to_vec(&p).unwrap_or_default() });
                }
                // Sin respuesta en 5 s: «no disponible ahora» en vez de «cargando» para siempre.
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_secs(lista_esperas::ESPERA_RESPUESTA_S)).await;
                    let _ = this.update(cx, |r: &mut Raiz, cx| {
                        if r.esperas.caducar(solicitud) {
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            lista_esperas::Efecto::Cerrar => self.pedir_foco = true,
            lista_esperas::Efecto::Copiar { id } => {
                let aviso = format!("Copiado {id}");
                self.copiar(id, &aviso, cx);
            }
        }
        cx.notify();
    }

    /// Empieza a editar en línea el nombre de la pestaña que contiene el panel local `panel`.
    fn empezar_renombrar(&mut self, panel: u32, cx: &mut Context<Self>) {
        let Some(i) = self.pestanas.pestana_de(panel) else { return };
        let n = self.nombre_pestana(i, cx);
        self.renombrar.abrir(panel, &n);
        cx.notify();
    }

    /// Ejecuta lo que decidió la edición del nombre.
    fn aplicar_efecto_renombrar(&mut self, e: EfectoRenombrar, cx: &mut Context<Self>) {
        match e {
            EfectoRenombrar::Nada => {}
            EfectoRenombrar::Cancelar => self.pedir_foco = true,
            EfectoRenombrar::Guardar { panel, nombre } => {
                self.pedir_foco = true;
                // La pestaña se busca por su panel: si se cerró mientras se editaba, no se renombra otra.
                let indice = self.pestanas.pestana_de(panel).unwrap_or(usize::MAX);
                if self.pestanas.renombrar(indice, nombre) {
                    let guardado = self.pestanas.lista.get(indice).and_then(|p| p.nombre.clone());
                    let proyecto = self.pestanas.lista.get(indice).and_then(|p| p.proyecto.clone());
                    if crate::pestanas::actualizar_guardados(&mut self.nombres_pestana, proyecto.as_deref(), guardado.as_deref()) {
                        if let Some(r) = ruta_por_defecto() {
                            EstadoVentana::al_renombrar(self.flujo, self.nombres_pestana.clone()).guardar(&r);
                        }
                    }
                }
            }
        }
        cx.notify();
    }

    /// Enter en la confirmación de cerrar (`repetida`: autorrepetición de una tecla mantenida).
    fn aceptar_cierre(&mut self, repetida: bool, cx: &mut Context<Self>) {
        // Se cierra la IDENTIDAD que se preguntó, buscada de nuevo ahora; si ya no existe (otra sesión
        // ocupa su sitio en la lista, o se cerró sola), el aviso se retira sin hacer nada.
        match self.cierre.aceptar(repetida) {
            Some(Que::Sesion { paneles, .. }) => self.cerrar_sesiones_de_proyecto(&paneles, cx),
            Some(Que::Pestana { panel, .. }) => {
                let tabs: Vec<Vec<u32>> = self.pestanas.lista.iter().map(|p| p.nodo.paneles()).collect();
                if let Some(i) = cierre::pestana_vigente(&tabs, panel) {
                    self.cerrar_pestana(i, cx);
                }
            }
            Some(Que::Panel { panel, .. }) => {
                if self.paneles.contains_key(&panel) {
                    self.cerrar_panel(panel, cx);
                }
            }
            Some(Que::Otra { panel, session_id, .. }) => {
                let misma = self.modelo.otras.iter().any(|o| o.panel == Some(panel) && cierre::otra_vigente(&session_id, &o.session_id));
                if let Some(l) = self.local_de_panel(panel, cx).filter(|_| misma) {
                    self.cerrar_panel(l, cx);
                }
            }
            None => {}
        }
        self.pedir_foco = true;
        cx.notify();
    }

    fn cancelar_cierre(&mut self, cx: &mut Context<Self>) {
        self.cierre.cancelar();
        self.pedir_foco = true;
        cx.notify();
    }

    /// Paneles locales que son del proyecto: los que informan una sesión suya o se abrieron pidiendo la
    /// proyecto. Una división de la misma pestaña con una consola ajena no cuenta.
    fn paneles_de_la_proyecto(&self, slug: &str, cx: &Context<Self>) -> Vec<u32> {
        let con_sesion: Vec<u32> = self.modelo.filas.iter().find(|f| f.slug == slug).map(|f| f.paneles.clone()).unwrap_or_default();
        let con_proyecto: Vec<u32> = self.modelo.estado().map(|e| e.paneles.iter().filter(|x| x.proyecto.as_deref() == Some(slug)).map(|x| x.panel).collect()).unwrap_or_default();
        let locales: Vec<(u32, Option<u32>)> = self.paneles.iter().map(|(l, e)| (*l, e.read(cx).id())).collect();
        cierre::paneles_de_proyecto(&locales, &con_sesion, &con_proyecto)
    }

    /// Cierra SOLO los paneles que se preguntaron (`guardados`) y siguen existiendo (SIGHUP al grupo, como
    /// cerrar un panel); no se vuelve a calcular el proyecto. Si eran todos los de la ventana, antes se abre
    /// una consola nueva: cerrar una sesión nunca saca a la ventana (y sin conexión no se cierra nada).
    fn cerrar_sesiones_de_proyecto(&mut self, guardados: &[u32], cx: &mut Context<Self>) {
        let todos: Vec<u32> = self.paneles.keys().copied().collect();
        let locales = cierre::paneles_a_cerrar(guardados, &todos);
        if locales.is_empty() {
            return;
        }
        if cierre::quedaria_vacia(&todos, &locales) && !self.pestana_nueva(cx) {
            return;
        }
        for l in locales {
            self.cerrar_panel(l, cx);
        }
    }

    /// Agente que corre en el panel local `l`, si es de verdad uno (una consola simple no cuenta).
    fn agente_de_panel_local(&self, l: u32, cx: &Context<Self>) -> Option<TipoAgente> {
        let id = self.paneles.get(&l)?.read(cx).id()?;
        self.modelo.info_panel(id).map(|i| i.agente)
    }

    /// La × de una pestaña: con un agente vivo en alguno de sus paneles pide confirmar; con consolas simples
    /// cierra directo.
    fn pedir_cerrar_pestana(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(p) = self.pestanas.lista.get(i) else { return };
        let agentes: Vec<Option<TipoAgente>> = p.nodo.paneles().into_iter().map(|l| self.agente_de_panel_local(l, cx)).collect();
        if cierre::requiere_confirmar(&agentes) {
            let panel = p.foco;
            let nombre = self.nombre_pestana(i, cx);
            self.cierre.pedir(Que::Pestana { panel, nombre });
            cx.notify();
        } else {
            self.cerrar_pestana(i, cx);
        }
    }

    /// Ctrl+Shift+W: igual que la × pero para el panel con foco.
    fn pedir_cerrar_panel(&mut self, l: u32, cx: &mut Context<Self>) {
        if cierre::requiere_confirmar(&[self.agente_de_panel_local(l, cx)]) {
            let nombre = self.pestanas.pestana_de(l).map(|i| self.nombre_pestana(i, cx)).unwrap_or_else(|| "Terminal".to_string());
            self.cierre.pedir(Que::Panel { panel: l, nombre });
            cx.notify();
        } else {
            self.cerrar_panel(l, cx);
        }
    }

    /// Clic en una «otra sesión»: enfoca la pestaña de su panel.
    fn enfocar_otra(&mut self, k: usize, cx: &mut Context<Self>) {
        if let Some(id) = self.modelo.otras.get(k).and_then(|o| o.panel) {
            self.enfocar_panel_de_proyecto(id, cx);
            self.pedir_foco = true;
            cx.notify();
        }
    }

    fn cancelar_proyecto(&mut self, cx: &mut Context<Self>) {
        self.confirmar.cancelar();
        self.pedir_foco = true;
        cx.notify();
    }

    /// Abre una pestaña con su consola. Sin conexión no se crea nada (nunca queda una pestaña sin panel);
    /// devuelve si se creó.
    fn pestana_nueva(&mut self, cx: &mut Context<Self>) -> bool {
        if self.conexion.is_none() {
            return false;
        }
        let local = self.pestanas.nueva();
        self.crear_panel(local, Sesion::abrir_nuevo(), None, Some("~".to_string()), cx);
        true
    }

    fn cerrar_panel(&mut self, local: u32, cx: &mut Context<Self>) {
        if let Some(p) = self.paneles.remove(&local) {
            p.read(cx).cerrar();
        }
        if self.pestanas.cerrar(local) == Cierre::Vacio {
            // Sin paneles no queda nada que mostrar. Antes de salir se espera a que el `Cerrar`
            // encolado llegue al demonio (si no, el panel quedaría huérfano). Cerrar la ventana
            // con la X no pasa por aquí: eso es desconectar, y los paneles siguen vivos.
            if let Some(c) = &self.conexion {
                c.vaciar(Duration::from_millis(500));
            }
            cx.quit();
        }
    }

    fn cerrar_pestana(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(p) = self.pestanas.lista.get(i) else { return };
        for local in p.nodo.paneles() {
            self.cerrar_panel(local, cx);
        }
        self.pedir_foco = true;
        cx.notify();
    }

    /// Ejecuta lo que decidió el selector de temas: previsualizar, guardar o volver al anterior.
    /// Repinta toda la ventana, rejillas incluidas (cada pintado lee el tema activo).
    fn aplicar_efecto_tema(&mut self, e: Efecto, cx: &mut Context<Self>) {
        match e {
            Efecto::Nada => return,
            Efecto::Previsualizar(i) | Efecto::Restaurar(i) => tema::fijar_indice(i),
            Efecto::Guardar(i) => {
                tema::fijar_indice(i);
                if let Some(r) = ruta_por_defecto() {
                    EstadoVentana::al_elegir_tema(self.flujo, tema::activo().id).guardar(&r);
                }
            }
        }
        for p in self.paneles.values() {
            p.update(cx, |p, cx| p.recolorear_visor(cx));
        }
        self.pedir_foco = true;
        cx.notify();
    }

    /// Ejecuta un atajo de la ventana.
    fn atajo(&mut self, a: Atajo, cx: &mut Context<Self>) {
        if a == Atajo::Temas {
            let e = self.selector.alternar(tema::indice_activo());
            self.aplicar_efecto_tema(e, cx);
            cx.notify();
            return;
        }
        if !self.lista_recibida || matches!(self.vista.pantalla, Pantalla::Error(_)) {
            return;
        }
        match a {
            Atajo::PestanaNueva => {
                self.pestana_nueva(cx);
            }
            Atajo::DividirVertical | Atajo::DividirHorizontal => {
                let dir = if a == Atajo::DividirVertical { Dir::Vertical } else { Dir::Horizontal };
                if let Some(local) = self.conexion.is_some().then(|| self.pestanas.dividir(dir)).flatten() {
                    self.crear_panel(local, Sesion::abrir_nuevo(), None, Some("~".to_string()), cx);
                }
            }
            Atajo::CerrarPanel => {
                if let Some(l) = self.pestanas.foco() {
                    self.pedir_cerrar_panel(l, cx);
                }
            }
            Atajo::IrA(n) => {
                self.pestanas.ir_a(n);
            }
            Atajo::Siguiente => self.pestanas.mover(1),
            Atajo::Anterior => self.pestanas.mover(-1),
            Atajo::AlternarLateral => {
                self.lateral = !self.lateral;
                self.asegurar_animacion(cx);
            }
            Atajo::AlternarFlujo => {
                self.flujo = !self.flujo;
                if let Some(r) = ruta_por_defecto() {
                    EstadoVentana::al_plegar_flujo(self.flujo).guardar(&r);
                }
            }
            Atajo::Foco(lado) => {
                self.pestanas.mover_foco(lado);
            }
            Atajo::Buscar => self.abrir_busqueda(cx),
            // Lo abre el manejador de teclas (necesita la ventana para ubicar el menú).
            Atajo::MenuContextual => {}
            Atajo::Temas => {}
        }
        self.pedir_foco = true;
        cx.notify();
    }

    fn reintentar(&mut self, cx: &mut Context<Self>) {
        self.conectar(cx);
    }

    /// Mueve el divisor arrastrado a la posición del ratón (coordenadas de ventana).
    fn arrastrar(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let Some(d) = &self.arrastre else { return };
        let p = match d.dir {
            Dir::Vertical => (x - self.ancho_lateral() - d.area.x - DIVISOR / 2.0) / (d.area.w - DIVISOR).max(1.0),
            Dir::Horizontal => (y - tema::BARRA_PESTANAS - d.area.y - DIVISOR / 2.0) / (d.area.h - DIVISOR).max(1.0),
        };
        let ruta = d.ruta.clone();
        if let Some(pest) = self.pestanas.lista.get_mut(self.pestanas.activa) {
            pest.nodo.fijar_proporcion(&ruta, p);
        }
        cx.notify();
    }

    fn ancho_lateral(&self) -> f32 {
        if self.lateral {
            tema::LATERAL_ANCHO
        } else {
            0.0
        }
    }

    fn ancho_flujo(&self) -> f32 {
        if self.flujo {
            tema::FLUJO_ANCHO
        } else {
            0.0
        }
    }

    /// Icono del agente que corre en el panel `id` (consola si no es ninguno), con el color de su estado.
    fn icono_de_panel(&self, id: u32) -> gpui::AnyElement {
        let (agente, ids) = match self.modelo.info_panel(id) {
            Some(i) => (i.agente, i.session_id.iter().cloned().collect::<Vec<_>>()),
            None => (TipoAgente::Consola, Vec::new()),
        };
        let estado = self.modelo.estado_panel(id).unwrap_or(crate::vista_modelo::EstadoProyecto::Quieta);
        // Sobre la franja (`superficie`): ficha en `superficie_2` y el punto recortado con el color de la franja.
        ficha::ficha(agente, estado, iconos::verde(&ids, &self.terminadas, iconos::reloj()), true, tema::p().superficie, Some(tema::p().superficie_2), 26.)
    }

    fn barra_pestanas(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let activa = self.pestanas.activa;
        let pestanas = self.pestanas.lista.iter().enumerate().map(|(i, p)| {
            let titulo = self.nombre_pestana(i, cx);
            let renombrando = self.renombrar.vista().filter(|(_, k)| p.nodo.paneles().contains(k)).map(|(t, _)| t);
            let es_activa = i == activa;
            let estado = mas_urgente(p.nodo.paneles().into_iter().filter_map(|l| {
                let id = self.paneles.get(&l)?.read(cx).id()?;
                self.modelo.estado_panel(id)
            }));
            // Icono del agente del panel con foco (con el estado más urgente de la pestaña) y su modelo.
            let id_foco = self.paneles.get(&p.foco).and_then(|e| e.read(cx).id());
            let info = id_foco.and_then(|id| self.modelo.info_panel(id));
            let agente = info.map_or(TipoAgente::Consola, |i| i.agente);
            let ids: Vec<String> = info.and_then(|i| i.session_id.clone()).into_iter().collect();
            let anillo = if es_activa { tema::p().fondo_ventana } else { tema::p().fondo_barras };
            let icono_pestana = ficha::ficha(
                agente,
                estado.unwrap_or(crate::vista_modelo::EstadoProyecto::Quieta),
                iconos::verde(&ids, &self.terminadas, iconos::reloj()),
                es_activa,
                anillo,
                Some(tema::p().superficie),
                22.,
            );
            // Pestaña tipo carpeta: la activa se une al panel (1 px más alta, sin borde
            // inferior, con una barra de acento arriba); las demás son planas.
            div()
                .id(("pestana", i))
                .group("pestana")
                .relative()
                .flex()
                .items_center()
                .gap(px(9.))
                .h(px(if es_activa { tema::PESTANA_ALTO + 1. } else { tema::PESTANA_ALTO }))
                .mb(px(if es_activa { -1. } else { 0. }))
                .pl(px(12.))
                .pr(px(10.))
                .min_w(px(tema::PESTANA_MIN_ANCHO))
                .rounded_t(px(9.))
                .border_color(rgb(tema::p().borde))
                .when(es_activa, |d| d.border_t_1().border_l_1().border_r_1().bg(rgb(tema::p().fondo_ventana)))
                .when(!es_activa, |d| d.hover(|s| s.bg(gpui::rgba(tema::con_alfa(tema::p().superficie, 0xcc)))))
                .text_color(rgb(if es_activa { tema::p().texto_ui } else { tema::p().texto_2 }))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_size(px(13.))
                .cursor_pointer()
                .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                    this.pestanas.ir_a(i + 1);
                    this.pedir_foco = true;
                    // Doble clic: renombrar en línea.
                    if e.click_count() == 2 {
                        if let Some(panel) = this.pestanas.lista.get(i).map(|p| p.foco) {
                            this.empezar_renombrar(panel, cx);
                        }
                    }
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, e: &MouseDownEvent, window, cx| this.abrir_menu_pestana(i, (f32::from(e.position.x), f32::from(e.position.y)), window, cx)),
                )
                .children(es_activa.then(|| div().absolute().top_0().left(px(9.)).right(px(9.)).h(px(2.)).rounded_b(px(2.)).bg(rgb(tema::p().acento))))
                .child(icono_pestana)
                .child(match renombrando {
                    Some(t) => menu_vista::campo_renombrar(&t),
                    None => div().flex_1().overflow_hidden().whitespace_nowrap().child(SharedString::from(titulo)).into_any_element(),
                })
                .when(i < 9, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .font_family(tema::FUENTE_TERM)
                            .font_weight(gpui::FontWeight::NORMAL)
                            .text_size(px(11.))
                            .text_color(rgb(tema::p().texto_3))
                            .child(SharedString::from(format!("Ctrl {}", i + 1))),
                    )
                })
                .child(
                    div()
                        .id(("cerrar-pestana", i))
                        .size(px(18.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(5.))
                        // Oculto (no se pinta) en las pestañas que no son la activa, salvo con el ratón encima.
                        .when(!es_activa, |d| d.invisible())
                        .group_hover("pestana", |s| s.visible())
                        .hover(|s| s.bg(rgb(tema::p().superficie_2)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.pedir_cerrar_pestana(i, cx);
                        }))
                        .child(ficha::icono(Icono::Cerrar, 11., tema::p().texto_3)),
                )
        });
        div()
            .h(px(tema::BARRA_PESTANAS))
            .flex_none()
            .flex()
            .items_end()
            .gap(px(3.))
            .pl(px(10.))
            .bg(rgb(tema::p().fondo_barras))
            .border_b_1()
            .border_color(rgb(tema::p().borde))
            .font_family(tema::FUENTE_UI)
            .children(pestanas)
            .child(
                div()
                    .id("pestana-nueva")
                    .w(px(tema::BOTON_NUEVA))
                    .h(px(tema::BOTON_NUEVA))
                    .ml(px(4.))
                    .mb(px(2.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(tema::p().superficie)))
                    .on_click(cx.listener(|this, _, _, cx| this.atajo(Atajo::PestanaNueva, cx)))
                    .child(ficha::icono(Icono::Mas, 16., tema::p().texto_2)),
            )
            .into_any_element()
    }

    /// Paneles de la pestaña visible (solo esos se pintan) y sus divisores arrastrables.
    fn area_paneles(&self, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let vp = window.viewport_size();
        let area = Rect {
            x: 0.0,
            y: 0.0,
            w: (f32::from(vp.width) - self.ancho_lateral() - self.ancho_flujo()).max(0.0),
            h: (f32::from(vp.height) - tema::BARRA_PESTANAS - tema::BARRA_ESTADO).max(0.0),
        };
        let mut cont = div().relative().flex_1().min_h_0().bg(rgb(tema::p().borde)).overflow_hidden();
        if let Some(pest) = self.pestanas.actual() {
            for (local, r) in pest.nodo.rects(area) {
                let Some(e) = self.paneles.get(&local) else { continue };
                // Todo panel con sesión reserva la altura de la franja (la del enfocado completa y
                // la de los demás atenuada): cambiar el foco no redimensiona ningún PTY.
                let franja_panel = e
                    .read(cx)
                    .id()
                    .and_then(|id| self.modelo.franja(id))
                    .filter(|f| franja::hay_datos(f));
                let tipo_franja = franja_de_panel(franja_panel.is_some(), pest.foco == local);
                let alto_franja = tipo_franja.alto();
                cont = cont.child(
                    div()
                        .absolute()
                        .left(px(r.x))
                        .top(px(r.y))
                        .w(px(r.w))
                        .h(px(r.h))
                        .flex()
                        .flex_col()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.pestanas.enfocar(local);
                                cx.notify();
                            }),
                        )
                        // El panel se pinta desde caché: solo se vuelve a diseñar y pintar cuando llega salida,
                        // se redimensiona o lo notifica él mismo (así un tic de animación no repinta la rejilla).
                        .child(div().w_full().h(px((r.h - alto_franja).max(0.0))).flex_none().child(gpui::AnyView::from(e.clone()).cached(gpui::StyleRefinement::default().size_full())))
                        .children(franja_panel.filter(|_| !crate::perfil::ocultar("franjas")).map(|f| {
                            let id = e.read(cx).id();
                            let icono = id.map(|id| self.icono_de_panel(id));
                            // «Abrir nueva»: confirmación de conversación nueva en el proyecto de este panel.
                            let al_nueva: Option<crate::lateral::AlClic> = id.and_then(|id| self.proyecto_de_panel(id, cx)).map(|slug| {
                                Box::new(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| this.pedir_nueva(&slug, cx))) as crate::lateral::AlClic
                            });
                            div()
                                .w_full()
                                .flex_none()
                                .when(tipo_franja == FranjaPanel::Atenuada, |d| d.opacity(tema::OPACIDAD_SIN_FOCO))
                                .child(franja::franja(f, r.w, icono, al_nueva))
                        })),
                );
            }
            // El divisor se ve como el hueco de 1 px entre paneles; la franja transparente de 7 px
            // que lo cubre recoge el ratón para arrastrarlo.
            for d in pest.nodo.divisores(area) {
                let r = d.rect;
                let franja = div().absolute().id(("divisor", d.ruta.len() * 1000 + d.ruta.iter().fold(0, |a, b| a * 2 + *b as usize)));
                let franja = match d.dir {
                    Dir::Vertical => franja.left(px(r.x - 3.)).top(px(r.y)).w(px(r.w + 6.)).h(px(r.h)).cursor_col_resize(),
                    Dir::Horizontal => franja.left(px(r.x)).top(px(r.y - 3.)).w(px(r.w)).h(px(r.h + 6.)).cursor_row_resize(),
                };
                let dd = d.clone();
                cont = cont.child(franja.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.arrastre = Some(dd.clone());
                        cx.stop_propagation();
                    }),
                ));
            }
        }
        cont.into_any_element()
    }

    fn pantalla_error(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let textos = self.vista.textos();
        let detalle = textos.first().cloned().unwrap_or_default();
        div()
            .size_full()
            .bg(rgb(tema::p().fondo_ventana))
            .font_family(tema::FUENTE_UI)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_4()
            .p_8()
            .child(div().text_size(px(16.)).text_color(rgb(tema::p().urgente_t)).child("Sin conexión con dakd"))
            .child(
                div()
                    .max_w(px(900.))
                    .flex()
                    .flex_col()
                    .font_family(tema::FUENTE_TERM)
                    .text_size(px(12.5))
                    .text_color(rgb(tema::p().texto_2))
                    .children(detalle.lines().map(|l| div().child(SharedString::from(l.to_string())))),
            )
            .child(
                div()
                    .id("reintentar")
                    .px_4()
                    .py_2()
                    .rounded_md()
                    .bg(rgb(tema::p().superficie_2))
                    .border_1()
                    .border_color(rgb(tema::p().borde_fuerte))
                    .text_color(rgb(tema::p().texto_ui))
                    .text_size(px(13.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(tema::p().borde)))
                    .on_click(cx.listener(|this, _, _, cx| this.reintentar(cx)))
                    .child(BOTON_REINTENTAR),
            )
            .into_any_element()
    }
}

/// Confirmación de apertura: «<pregunta> conversación nueva · Enter abrir · Esc cancelar».
/// Tarjeta centrada sobre la zona de paneles, con los tokens del diseño.
fn confirmacion(pregunta: &str, nueva: bool, verbo: &'static str, ancho_lateral: f32, ancho_flujo: f32) -> gpui::AnyElement {
    let tecla = |t: &'static str, color: u32| {
        div()
            .px(px(7.))
            .py(px(2.))
            .rounded(px(5.))
            .bg(rgb(tema::p().superficie))
            .border_1()
            .border_color(rgb(tema::p().borde_fuerte))
            .font_family(tema::FUENTE_TERM)
            .text_size(px(11.))
            .text_color(rgb(color))
            .child(t)
    };
    let punto = || div().text_color(rgb(tema::p().texto_3)).child("\u{b7}");
    div()
        .absolute()
        .top(px(tema::BARRA_PESTANAS + 16.))
        .left(px(ancho_lateral))
        .right(px(ancho_flujo))
        .flex()
        .justify_center()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .px(px(18.))
                .py(px(12.))
                .rounded(px(10.))
                .bg(rgb(tema::p().superficie_2))
                .border_1()
                .border_color(rgb(tema::p().borde_fuerte))
                .shadow(vec![gpui::BoxShadow {
                    color: gpui::rgba(tema::SOMBRA).into(),
                    offset: gpui::point(px(0.), px(8.)),
                    blur_radius: px(24.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .font_family(tema::FUENTE_UI)
                .text_size(px(13.))
                .child(
                    div()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(tema::p().texto_ui))
                        .child(SharedString::from(pregunta.to_string())),
                )
                .children(nueva.then(|| div().text_color(rgb(tema::p().texto_2)).child("conversaci\u{f3}n nueva")))
                .children(nueva.then(punto))
                .child(div().flex().items_center().gap(px(6.)).text_color(rgb(tema::p().texto_2)).child(tecla("Enter", if verbo == "cerrar" { tema::p().urgente_t } else { tema::p().acento })).child(verbo))
                .child(punto())
                .child(div().flex().items_center().gap(px(6.)).text_color(rgb(tema::p().texto_2)).child(tecla("Esc", tema::p().texto_2)).child("cancelar")),
        )
        .into_any_element()
}

/// Fila del selector de temas: muestra de colores del tema (`t`, no el activo) y su nombre.
fn fila_tema(i: usize, t: &tema::Tema, seleccionada: bool, al_clic: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static) -> gpui::AnyElement {
    let q = &t.paleta;
    let muestra = [q.fondo_term, q.acento, q.necesita, q.trabajando, q.urgente, q.correcto]
        .into_iter()
        .map(|c| div().size(px(14.)).rounded(px(3.)).border_1().border_color(rgb(tema::p().borde_fuerte)).bg(rgb(c)));
    div()
        .id(("tema", i))
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(10.))
        .py(px(7.))
        .rounded(px(7.))
        .border_1()
        .border_color(if seleccionada { rgb(tema::p().acento) } else { gpui::rgba(0) })
        .when(seleccionada, |d| d.bg(gpui::rgba(tema::p().acento_suave())))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(tema::p().superficie)))
        .on_click(al_clic)
        .child(div().flex().gap(px(4.)).children(muestra))
        .child(div().flex_1().text_color(rgb(tema::p().texto_ui)).child(SharedString::from(t.nombre)))
        .into_any_element()
}

/// Selector de temas: tarjeta centrada (como la confirmación) con la lista de temas y las teclas.
fn selector_vista(filas: Vec<gpui::AnyElement>, ancho_lateral: f32, ancho_flujo: f32) -> gpui::AnyElement {
    let tecla = |t: &'static str| {
        div()
            .px(px(6.))
            .py(px(1.))
            .rounded(px(5.))
            .bg(rgb(tema::p().superficie))
            .border_1()
            .border_color(rgb(tema::p().borde_fuerte))
            .font_family(tema::FUENTE_TERM)
            .text_size(px(11.))
            .child(t)
    };
    div()
        .absolute()
        .top(px(tema::BARRA_PESTANAS + 16.))
        .left(px(ancho_lateral))
        .right(px(ancho_flujo))
        .flex()
        .justify_center()
        .child(
            div()
                .occlude()
                .flex()
                .flex_col()
                .gap(px(4.))
                .w(px(360.))
                .p(px(8.))
                .rounded(px(10.))
                .bg(rgb(tema::p().superficie_2))
                .border_1()
                .border_color(rgb(tema::p().borde_fuerte))
                .shadow(vec![gpui::BoxShadow {
                    color: gpui::rgba(tema::SOMBRA).into(),
                    offset: gpui::point(px(0.), px(8.)),
                    blur_radius: px(24.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .font_family(tema::FUENTE_UI)
                .text_size(px(13.))
                .child(div().px(px(10.)).pb(px(4.)).font_weight(gpui::FontWeight::MEDIUM).text_color(rgb(tema::p().texto_2)).child("Tema de color"))
                .children(filas)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(10.))
                        .pt(px(6.))
                        .text_size(px(11.5))
                        .text_color(rgb(tema::p().texto_3))
                        .child(tecla("\u{2191}\u{2193}"))
                        .child("ver")
                        .child(tecla("Enter"))
                        .child("elegir")
                        .child(tecla("Esc"))
                        .child("cancelar"),
                ),
        )
        .into_any_element()
}

/// Fila de la lista «Retomar…»: fecha relativa, título y tamaño.
fn fila_retomar(i: usize, v: &VistaRetomar, al_clic: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static) -> gpui::AnyElement {
    let f = &v.filas[i];
    div()
        .id(("retomar-fila", i))
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(10.))
        .py(px(6.))
        .rounded(px(7.))
        .border_1()
        .border_color(if i == v.indice { rgb(tema::p().acento) } else { gpui::rgba(0) })
        .when(i == v.indice, |d| d.bg(gpui::rgba(tema::p().acento_suave())))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(tema::p().superficie)))
        .on_click(al_clic)
        .opacity(if f.desactivada { 0.5 } else { 1.0 })
        .child(div().w(px(84.)).flex_none().text_size(px(11.5)).text_color(rgb(tema::p().texto_3)).child(SharedString::from(f.cuando.clone())))
        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(rgb(tema::p().texto_ui)).child(SharedString::from(f.titulo.clone())))
        .children(f.nota.clone().map(|n| div().flex_none().text_size(px(11.)).text_color(rgb(tema::p().necesita_t)).child(SharedString::from(n))))
        .child(div().flex_none().font_family(tema::FUENTE_TERM).text_size(px(11.)).text_color(rgb(tema::p().texto_3)).child(SharedString::from(f.tam.clone())))
        .into_any_element()
}

/// Lista «Retomar…»: tarjeta centrada (como el selector de temas) con las conversaciones recientes.
fn retomar_vista(v: &VistaRetomar, filas: Vec<gpui::AnyElement>, ancho_lateral: f32, ancho_flujo: f32) -> gpui::AnyElement {
    let tecla = |t: &'static str| {
        div()
            .px(px(6.))
            .py(px(1.))
            .rounded(px(5.))
            .bg(rgb(tema::p().superficie))
            .border_1()
            .border_color(rgb(tema::p().borde_fuerte))
            .font_family(tema::FUENTE_TERM)
            .text_size(px(11.))
            .child(t)
    };
    let nota = |t: String| div().px(px(10.)).py(px(6.)).text_size(px(12.5)).text_color(rgb(tema::p().texto_2)).child(SharedString::from(t));
    div()
        .absolute()
        .top(px(tema::BARRA_PESTANAS + 16.))
        .left(px(ancho_lateral))
        .right(px(ancho_flujo))
        .flex()
        .justify_center()
        .child(
            div()
                .occlude()
                .flex()
                .flex_col()
                .gap(px(4.))
                .w(px(560.))
                .p(px(8.))
                .rounded(px(10.))
                .bg(rgb(tema::p().superficie_2))
                .border_1()
                .border_color(rgb(tema::p().borde_fuerte))
                .shadow(vec![gpui::BoxShadow {
                    color: gpui::rgba(tema::SOMBRA).into(),
                    offset: gpui::point(px(0.), px(8.)),
                    blur_radius: px(24.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .font_family(tema::FUENTE_UI)
                .text_size(px(13.))
                .child(
                    div()
                        .px(px(10.))
                        .pb(px(4.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(tema::p().texto_2))
                        .child(SharedString::from(format!("Retomar en {}", v.nombre))),
                )
                .children(v.cargando.then(|| nota("cargando\u{2026}".to_string())))
                .children(filas)
                .children(v.aviso.clone().map(nota))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(10.))
                        .pt(px(6.))
                        .text_size(px(11.5))
                        .text_color(rgb(tema::p().texto_3))
                        .child(tecla("\u{2191}\u{2193}"))
                        .child("elegir")
                        .child(tecla("Enter"))
                        .child("retomar")
                        .child(tecla("Esc"))
                        .child("cerrar"),
                ),
        )
        .into_any_element()
}

/// Aviso temporal en la esquina inferior derecha, sobre la barra de estado.
fn tostada(texto: &str, al_clic: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut App) + 'static) -> gpui::AnyElement {
    div()
        .on_mouse_down(MouseButton::Left, al_clic)
        .occlude()
        .absolute()
        .right(px(16.))
        .bottom(px(tema::BARRA_ESTADO + 14.))
        .max_w(px(460.))
        .flex()
        .items_start()
        .gap(px(10.))
        .px(px(14.))
        .py(px(10.))
        .rounded(px(10.))
        .bg(rgb(tema::p().superficie_2))
        .border_1()
        .border_color(rgb(tema::p().borde_fuerte))
        .shadow(vec![gpui::BoxShadow {
            color: gpui::rgba(tema::SOMBRA).into(),
            offset: gpui::point(px(0.), px(8.)),
            blur_radius: px(24.),
            spread_radius: px(0.),
            inset: false,
        }])
        .font_family(tema::FUENTE_UI)
        .text_size(px(13.))
        .text_color(rgb(tema::p().texto_ui))
        .child(div().size(px(7.)).mt(px(6.)).flex_none().rounded_full().bg(rgb(tema::p().necesita)))
        .child(div().flex_1().min_w_0().child(SharedString::from(texto.to_string())))
        .child(div().flex_none().font_family(tema::FUENTE_TERM).text_size(px(11.)).text_color(rgb(tema::p().texto_3)).child("Esc"))
        .into_any_element()
}

/// Franja discreta mientras el demonio se releva por una versión nueva: arriba y al centro, sin tapar los paneles.
fn franja_actualizando(texto: &str) -> gpui::AnyElement {
    div()
        .absolute()
        .top(px(46.))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .py(px(5.))
                .rounded(px(8.))
                .bg(rgb(tema::p().superficie_2))
                .border_1()
                .border_color(rgb(tema::p().borde_fuerte))
                .font_family(tema::FUENTE_UI)
                .text_size(px(12.))
                .text_color(rgb(tema::p().texto_2))
                .child(div().size(px(6.)).flex_none().rounded_full().bg(rgb(tema::p().acento)))
                .child(SharedString::from(texto.to_string())),
        )
        .into_any_element()
}

impl Render for Raiz {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if matches!(self.vista.pantalla, Pantalla::Error(_)) {
            // Si la conexión cae con el selector abierto, se cierra y vuelve el tema de antes
            // (la pantalla de error no tiene selector con el que cancelar).
            if let Efecto::Restaurar(i) = self.selector.cerrar_restaurando() {
                tema::fijar_indice(i);
            }
            self.retomar.cerrar();
            self.busqueda.limpiar();
            return self.pantalla_error(cx);
        }
        let _m_render = crate::perfil::medir("raiz.render");
        // Cada cuadro pasa por aquí (la raíz es la vista de la ventana): el ritmo abre una ventana corta de medida de
        // la CPU del proceso y un temporizador de un disparo toma la segunda lectura.
        let espera = self.ritmo.borrow_mut().pintado(std::time::Instant::now(), sistema::cpu_del_proceso());
        if let Some(espera) = espera {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(espera).await;
                let _ = this.update(cx, |r: &mut Raiz, _| r.ritmo.borrow_mut().medido(std::time::Instant::now(), sistema::cpu_del_proceso()));
            })
            .detach();
        }
        if crate::perfil::activo() {
            let r = self.ritmo.borrow();
            crate::perfil::anotar_duracion("ritmo.intervalo", r.intervalo());
            if r.modo() == crate::ritmo::Modo::Software {
                crate::perfil::contar("ritmo.modo_software");
            }
            // Tasa de CPU de fondo estimada, en ms de CPU por segundo.
            crate::perfil::anotar_duracion("ritmo.fondo_ms_por_s", Duration::try_from_secs_f64(r.fondo()).unwrap_or_default());
            if let Some(c) = r.coste_ms() {
                crate::perfil::anotar_duracion("ritmo.coste_cpu_cuadro", Duration::from_secs_f64(c / 1000.0));
            }
        }
        if self.pedir_foco {
            if let Some(p) = self.panel_foco() {
                let f = p.read(cx).focus.clone();
                window.focus(&f, cx);
                self.pedir_foco = false;
            }
        }
        // Visibilidad: los paneles de pestañas ocultas procesan su salida pero no repintan, y
        // si nunca se midieron toman el tamaño de la zona visible para no detener al programa.
        let visibles = self.pestanas.actual().map(|p| p.nodo.paneles()).unwrap_or_default();
        // Con un menú, una lista o una confirmación abiertos no hay vista previa al pasar el ratón.
        let previa_bloqueada = self.menu.abierto() || self.esperas.abierta() || self.espacio.abierto() || self.retomar.abierta() || self.selector.abierto() || self.confirmar.activa() || self.cierre.activa() || self.renombrar.activo();
        for (local, e) in &self.paneles {
            let vis = visibles.contains(local);
            e.update(cx, |p, cx| {
                p.bloquear_previa(previa_bloqueada, cx);
                p.fijar_visible(vis, cx);
                if !vis {
                    p.arrancar_oculto(cx);
                }
            });
        }
        let barra = {
            let _m = crate::perfil::medir("raiz.pestanas");
            self.barra_pestanas(cx)
        };
        let cuerpo = {
            let _m = crate::perfil::medir("raiz.area_paneles");
            self.area_paneles(window, cx)
        };
        let foco_id = self.panel_foco().and_then(|p| p.read(cx).id());
        let lateral = self.lateral.then(|| {
            let _m = crate::perfil::medir("raiz.lateral");
            let slugs: Vec<String> = self.modelo.filas.iter().map(|f| f.slug.clone()).collect();
            let des: Vec<Vec<String>> = self.modelo.filas.iter().map(|f| f.de_todos.clone()).collect();
            let secs = secciones(&self.modelo.filas, &self.modelo.otras, &self.modelo.grupos, &self.fijadas, self.busqueda.texto());
            // Nombres de «Otras sesiones»: título del panel y, si se repiten, el número de pestaña.
            let base: Vec<String> = self.modelo.otras.iter().map(|o| o.nombre.clone()).collect();
            let titulos: Vec<Option<String>> = self.modelo.otras.iter().map(|o| o.panel.and_then(|id| self.panel_con_id(id, cx)).map(|p| p.read(cx).titulo())).collect();
            let pests: Vec<Option<usize>> = self.modelo.otras.iter().map(|o| o.panel.and_then(|id| self.local_de_panel(id, cx)).and_then(|l| self.pestanas.pestana_de(l))).collect();
            let nombres_otras = crate::vista_modelo::nombres_de_otras(&base, &titulos, &pests);
            lateral::barra_lateral(
                &lateral::Entrada {
                    modelo: &self.modelo,
                    secciones: &secs,
                    foco: foco_id,
                    fijadas: &self.fijadas,
                    terminadas: &self.terminadas,
                    activas_abiertas: self.activas_abiertas,
                    otras_abiertas: self.otras_abiertas,
                    cerradas_abiertas: self.cerradas_abiertas,
                    busqueda: &self.busqueda,
                    nombres_otras: &nombres_otras,
                    ayuda_vacia: self.modelo.ayuda_vacia(self.busqueda.filtrando()),
                    falta_instalar: self.modelo.falta_instalar(),
                },
                |i| {
                    let slug = slugs[i].clone();
                    let f = cx.listener(move |this, _: &gpui::ClickEvent, _, cx| this.pedir_proyecto_de_la_barra(&slug, Vec::new(), cx));
                    Box::new(f)
                },
                |i| {
                    // «Levantar» / «Ir»: el mismo flujo que el clic en la fila; si está cerrada pide
                    // confirmar (nunca abre sola) y nombra a quien hace el pedido.
                    let (slug, de) = (slugs[i].clone(), des[i].clone());
                    let f = cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.pedir_proyecto_de_la_barra(&slug, de.clone(), cx)
                    });
                    Box::new(f)
                },
                |i| {
                    let slug = slugs[i].clone();
                    let f = cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.pedir_retomar(&slug, cx)
                    });
                    Box::new(f)
                },
                |k| Box::new(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| this.enfocar_otra(k, cx))),
                |g| Box::new(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| this.alternar_grupo(g, cx))),
                Box::new(cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.abrir_busqueda(cx))),
                // «+»: abre la búsqueda con «Cerradas» desplegado, para elegir un proyecto cerrado
                // (el clic en ella pide la confirmación de siempre: nunca abre sola).
                Box::new(cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
                    if !this.cerradas_abiertas {
                        this.alternar_cerradas(cx);
                    }
                    this.abrir_busqueda(cx);
                })),
                |i| Box::new(cx.listener(move |this, e: &MouseDownEvent, window, cx| this.abrir_menu_proyecto(i, (f32::from(e.position.x), f32::from(e.position.y)), window, cx))),
                |k| Box::new(cx.listener(move |this, e: &MouseDownEvent, window, cx| this.abrir_menu_otra(k, (f32::from(e.position.x), f32::from(e.position.y)), window, cx))),
                Box::new(cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.pedir_proyecto(AccionProyecto::AbrirConfiguracion, None, cx))),
            )
        });
        // Línea de tiempo de la sesión que informa desde el panel enfocado (como la franja).
        // El detalle (textos, herramientas, subagentes) no viaja en el `Estado`: se pide a dakd para la sesión del
        // panel enfocado mientras el panel de flujo está abierto.
        let sesion_foco: Option<dak_proto::Sesion> =
            if self.flujo { foco_id.and_then(|id| self.modelo.estado().and_then(|e| sesion_de_panel(e, id))).cloned() } else { None };
        if let Some(c) = &self.conexion {
            if let Some(p) = self.flujo_sus.pedir(self.flujo, sesion_foco.as_ref().map(|s| s.session_id.as_str())) {
                c.enviar(dak_trama::Trama { tipo: Tipo::SuscribirFlujo, panel: 0, carga: serde_json::to_vec(&p).unwrap_or_default() });
            }
        }
        let panel_flujo = self.flujo.then(|| {
            let _m = crate::perfil::medir("raiz.flujo");
            let f = sesion_foco.as_ref().map(|s| flujo::flujo(&self.flujo_sus.aplicar(s)));
            flujo::panel_flujo(f.as_ref(), &self.plegado_flujo, |clave, visible| {
                let clave = clave.to_string();
                Box::new(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                    this.plegado_flujo.alternar(&clave, visible);
                    cx.notify();
                }))
            })
        });
        let tostada = self.vista.aviso.as_deref().map(|t| {
            tostada(t, cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                this.vista.descartar_aviso();
                cx.notify();
            }))
        });
        let aviso = self.confirmar.pendiente().map(|p| match &p.retomar {
            Some((_, titulo)) => confirmacion(&pregunta_retomar(&p.nombre, titulo, p.fuera_de_dak), false, "abrir", self.ancho_lateral(), self.ancho_flujo()),
            None if p.nueva => confirmacion(&pregunta_nueva(&p.nombre, p.fuera_de_dak), false, "abrir", self.ancho_lateral(), self.ancho_flujo()),
            None => confirmacion(&pregunta_abrir(&p.nombre, &p.de, p.fuera_de_dak), true, "abrir", self.ancho_lateral(), self.ancho_flujo()),
        });
        let aviso_cierre = self.cierre.pendiente().map(|q| confirmacion(&cierre::pregunta(q), false, "cerrar", self.ancho_lateral(), self.ancho_flujo()));
        let menu_el = self.menu.vista().map(|v| {
            let items: Vec<gpui::AnyElement> = v
                .items
                .iter()
                .enumerate()
                .map(|(i, it)| match it {
                    ItemMenu::Separador => menu_vista::separador(),
                    ItemMenu::Entrada(e) => menu_vista::item(
                        i,
                        e,
                        v.indice == Some(i),
                        cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                            let ef = this.menu.elegir(i);
                            this.aplicar_efecto_menu(ef, cx);
                        }),
                        cx.listener(move |this, h: &bool, _, cx| {
                            if *h {
                                this.menu.pasar(i);
                                cx.notify();
                            }
                        }),
                    ),
                })
                .collect();
            let cerrar = |this: &mut Raiz, cx: &mut Context<Raiz>| {
                this.menu.cerrar();
                this.pedir_foco = true;
                cx.notify();
            };
            menu_vista::flotante(&v, items, cx.listener(move |this, _: &MouseDownEvent, _, cx| cerrar(this, cx)), cx.listener(move |this, _: &MouseDownEvent, _, cx| cerrar(this, cx)))
        });
        let esperas_el = self.esperas.vista().map(|v| {
            let filas = v
                .filas
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    menu_vista::fila_espera(i, f, i == v.indice, cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                        let ef = this.esperas.elegir(i);
                        this.aplicar_efecto_esperas(ef, cx);
                    }))
                })
                .collect();
            menu_vista::esperas_flotante(&v, filas, self.ancho_lateral(), self.ancho_flujo())
        });
        let ahora_s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let desplazar = self.espacio.tomar_desplazamiento();
        let espacio_el = self.espacio.vista(ahora_s).map(|v| {
            if desplazar {
                self.espacio_scroll.scroll_to_item(v.linea_activa.unwrap_or(0));
            }
            let lineas = v
                .lineas
                .iter()
                .enumerate()
                .map(|(i, l)| {
                    let sel = match l {
                        panel_espacio::Linea::Boton { seleccionable, .. } => Some(*seleccionable),
                        panel_espacio::Linea::Fila { seleccionable, .. } => *seleccionable,
                        _ => None,
                    };
                    let al_clic = sel.map(|k| {
                        let f = cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                            let ef = this.espacio.elegir(k);
                            this.aplicar_efecto_espacio(ef, cx);
                        });
                        Box::new(f) as Box<dyn Fn(&gpui::ClickEvent, &mut gpui::Window, &mut App)>
                    });
                    menu_vista::linea_espacio(i, l, v.indice, al_clic)
                })
                .collect();
            menu_vista::espacio_flotante(&v, lineas, &self.espacio_scroll, self.ancho_lateral(), self.ancho_flujo())
        });
        let vivas = self.vivas_retomar(cx);
        let lista_retomar = self.retomar.vista_con(ahora_s, &vivas).map(|v| {
            let filas = (0..v.filas.len())
                .map(|i| {
                    let al_clic = cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                        let vivas = this.vivas_retomar(cx);
                        let e = this.retomar.elegir_con(i, &vivas);
                        this.aplicar_efecto_retomar(e, cx);
                    });
                    fila_retomar(i, &v, al_clic)
                })
                .collect();
            retomar_vista(&v, filas, self.ancho_lateral(), self.ancho_flujo())
        });
        let selector = self.selector.indice().map(|sel| {
            let filas = tema::temas()
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let al_clic = cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                        let e = this.selector.elegir(i, tema::temas().len());
                        this.aplicar_efecto_tema(e, cx);
                    });
                    fila_tema(i, t, i == sel, al_clic)
                })
                .collect();
            selector_vista(filas, self.ancho_lateral(), self.ancho_flujo())
        });
        let _m_estado = crate::perfil::medir("raiz.barra_estado");
        let estado = franja::barra_estado(
            &self.barra,
            &texto_barra(tema::activo().nombre),
            self.espacio.disco().and_then(|d| panel_espacio::texto_indicador(d).map(|t| (t, panel_espacio::nivel_disco(d.c_libre)))).map(|(t, n)| {
                franja::indicador_disco(&t, n, cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.abrir_espacio(cx)))
            }),
            cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.atajo(Atajo::Temas, cx)),
        );
        drop(_m_estado);
        let raiz_el = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(tema::p().fondo_ventana))
            // Los atajos se atienden antes que el panel con foco, que enviaría la tecla al shell.
            .capture_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                let k = &e.keystroke;
                let m = &k.modifiers;
                // Quién se queda la tecla lo decide `destino_tecla` (pura y probada).
                let modales = Modales {
                    selector: this.selector.consume_teclas(),
                    retomar: this.retomar.consume_teclas(),
                    confirmacion: this.confirmar.activa(),
                    aviso: this.vista.aviso.is_some(),
                    busqueda: this.busqueda.abierta(),
                    menu: this.menu.consume_teclas(),
                    esperas: this.esperas.consume_teclas(),
                    espacio: this.espacio.consume_teclas(),
                    renombrar: this.renombrar.consume_teclas(),
                    cierre: this.cierre.activa(),
                };
                match destino_con(modales, &k.key, m.control, m.shift, m.alt) {
                    Destino::AlternarSelector => {
                        // Ctrl+Shift+P con el selector abierto lo cierra (cancela).
                        window.prevent_default();
                        cx.stop_propagation();
                        this.atajo(Atajo::Temas, cx);
                    }
                    Destino::Selector => {
                        // Ninguna tecla llega al shell: flechas previsualizan, Enter guarda, Esc cancela.
                        window.prevent_default();
                        cx.stop_propagation();
                        let ef = this.selector.tecla(&k.key, e.is_held, tema::temas().len());
                        this.aplicar_efecto_tema(ef, cx);
                    }
                    Destino::Retomar => {
                        // Ninguna tecla llega al shell: flechas mueven, Enter elige, Esc cierra.
                        window.prevent_default();
                        cx.stop_propagation();
                        let vivas = this.vivas_retomar(cx);
                        let ef = this.retomar.tecla_con(&k.key, e.is_held, &vivas);
                        this.aplicar_efecto_retomar(ef, cx);
                    }
                    Destino::Confirmacion => {
                        // Con la confirmación abierta solo cuentan Enter y Esc; nada llega al shell.
                        window.prevent_default();
                        cx.stop_propagation();
                        match k.key.as_str() {
                            "enter" => this.aceptar_proyecto(e.is_held, cx),
                            "escape" => this.cancelar_proyecto(cx),
                            _ => {}
                        }
                    }
                    Destino::Menu => {
                        // El menú se queda con todas las teclas: flechas, Enter y Esc.
                        window.prevent_default();
                        cx.stop_propagation();
                        let ef = this.menu.tecla(&k.key, e.is_held);
                        this.aplicar_efecto_menu(ef, cx);
                    }
                    Destino::Esperas => {
                        window.prevent_default();
                        cx.stop_propagation();
                        let ef = this.esperas.tecla(&k.key, e.is_held);
                        this.aplicar_efecto_esperas(ef, cx);
                    }
                    Destino::Espacio => {
                        // El panel «Espacio» se queda con todas las teclas: flechas, Enter, Espacio y Esc.
                        window.prevent_default();
                        cx.stop_propagation();
                        let ef = this.espacio.tecla(&k.key, e.is_held);
                        this.aplicar_efecto_espacio(ef, cx);
                    }
                    Destino::Renombrar => {
                        window.prevent_default();
                        cx.stop_propagation();
                        let ef = this.renombrar.tecla(&k.key, k.key_char.as_deref(), m.control);
                        this.aplicar_efecto_renombrar(ef, cx);
                    }
                    Destino::Cierre => {
                        // Con la confirmación de cerrar solo cuentan Enter y Esc; nada llega al shell.
                        window.prevent_default();
                        cx.stop_propagation();
                        match k.key.as_str() {
                            "enter" => this.aceptar_cierre(e.is_held, cx),
                            "escape" => this.cancelar_cierre(cx),
                            _ => {}
                        }
                    }
                    Destino::Busqueda => {
                        // El campo se queda con todas las teclas: escribe, Enter deja el filtro, Esc lo limpia.
                        window.prevent_default();
                        cx.stop_propagation();
                        let ef = this.busqueda.tecla(&k.key, k.key_char.as_deref(), m.control);
                        if ef == EfectoBusqueda::Cerrar {
                            this.pedir_foco = true;
                        }
                        if ef != EfectoBusqueda::Nada || this.busqueda.abierta() {
                            cx.notify();
                        }
                    }
                    Destino::Atajo(a) => {
                        // Sin prevent_default, Windows genera ademas un WM_CHAR que llegaria al shell
                        // como texto (Ctrl+1 escribiria un `1`).
                        window.prevent_default();
                        cx.stop_propagation();
                        if a == Atajo::MenuContextual {
                            this.abrir_menu_teclado(window, cx);
                        } else {
                            this.atajo(a, cx);
                        }
                    }
                    Destino::Panel => {}
                }
            }))
            .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, _, cx| {
                this.raton = (f32::from(e.position.x), f32::from(e.position.y));
                if this.arrastre.is_some() {
                    this.arrastrar(f32::from(e.position.x), f32::from(e.position.y), cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.arrastre = None))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.arrastre = None))
            .child(barra)
            .child(div().flex_1().min_h_0().flex().children(lateral.filter(|_| !crate::perfil::ocultar("lateral"))).child(cuerpo).children(panel_flujo.filter(|_| !crate::perfil::ocultar("flujo"))))
            .child(estado)
            .children(aviso)
            .children(lista_retomar)
            .children(selector)
            .children(aviso_cierre)
            .children(esperas_el)
            .children(espacio_el)
            .children(menu_el)
            .children(tostada)
            .children(self.vista.franja().map(franja_actualizando))
            .into_any_element();
        crate::medido::medido(raiz_el).into_any_element()
    }
}

pub fn main() {
    let args = Rc::new(Args::de(std::env::args().skip(1)));
    std::panic::set_hook(Box::new(|i| registrar(&format!("panic: {i}"))));
    crate::perfil::iniciar(registrar);
    gpui_platform::application().with_assets(crate::activos::Activos).run(move |cx: &mut App| {
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        if let Err(e) = cx.text_system().add_fonts(FUENTES.iter().map(|b| Cow::Borrowed(*b)).collect()) {
            registrar(&format!("no se pudieron cargar las fuentes incluidas: {e}"));
        }
        crate::vista_modelo::fijar_tz(sistema::desfase_tz_min());
        let bounds = Bounds::centered(None, size(px(tema::VENTANA_ANCHO), px(tema::VENTANA_ALTO)), cx);
        let opciones = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some("Dak".into()), ..Default::default() }),
            // `--sin-foco` (pruebas): se muestra sin activarse, para no robar las teclas de quien escribe.
            focus: !args.sin_foco,
            ..Default::default()
        };
        let a = args.clone();
        let abierta = cx.open_window(opciones, move |window, cx| {
            let raiz = cx.new(|cx| Raiz::nueva(a, cx));
            // El temporizador de animación solo corre mientras la ventana se ve.
            let debil = raiz.downgrade();
            window
                .observe_window_visibility(move |visibilidad, _, cx| {
                    if let Some(r) = debil.upgrade() {
                        r.update(cx, |r, cx| r.al_cambiar_visibilidad(visibilidad.is_visible(), cx));
                    }
                })
                .detach();
            raiz
        });
        let ventana = match abierta {
            Ok(v) => v,
            Err(e) => {
                registrar(&format!("no se pudo abrir la ventana: {e}"));
                cx.quit();
                return;
            }
        };
        // Si el proceso nació con «arrancar minimizado» (STARTUPINFO heredado de quien lo lanzó, p. ej. un
        // acceso directo o `Start-Process -WindowStyle Minimized`), Windows aplica ese estado al primer
        // mostrado y una ventana minimizada no pinta ni mide los paneles. Una vez creada se restaura y se
        // trae al frente (`activate_window` restaura si está minimizada). Con la ventana ya normal no cambia nada.
        if !args.sin_foco {
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_millis(300)).await;
                let _ = ventana.update(cx, |_, window, _| window.activate_window());
            })
            .detach();
        }
        // Pruebas: esperan a que haya un panel abierto, dejan arrancar el shell y actúan.
        let (enviar, demo) = (args.enviar.clone(), args.demo.as_deref().and_then(guion_demo));
        if enviar.is_some() || demo.is_some() {
            cx.spawn(async move |cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(100)).await;
                    let listo = ventana.update(cx, |r, _, cx| r.panel_foco().is_some_and(|p| p.read(cx).id().is_some()));
                    match listo {
                        Ok(true) => break,
                        Ok(false) => {}
                        Err(_) => return,
                    }
                }
                cx.background_executor().timer(Duration::from_millis(1500)).await;
                for a in demo.into_iter().flatten() {
                    if ventana.update(cx, |r, _, cx| r.atajo(a, cx)).is_err() {
                        return;
                    }
                    cx.background_executor().timer(Duration::from_millis(1500)).await;
                }
                if let Some(texto) = enviar {
                    let bytes = crate::args::desescapar(&texto);
                    let _ = ventana.update(cx, |r, _, cx| {
                        if let Some(p) = r.panel_foco() {
                            p.update(cx, |p, _| p.enviar(bytes));
                        }
                    });
                }
            })
            .detach();
        }
        cx.activate(true);
    });
}

//! Panel de terminal: `alacritty_terminal` + estado de la sesión con `dakd`, teclado, ratón e IME.

use crate::codigo::{self, es_codigo};
use crate::enlaces::{enlace_en, evaluar};
use crate::markdown::lineas_md;
use crate::previa::{self, Clase, Condiciones, Lru};
use crate::bloques::{linea_de, Bloques, Prefiltro, Senal};
use crate::conexion::{trama_credito, Conexion};
use crate::medir::Medidor;
use crate::rejilla::{Geom, Rejilla};
use crate::rutas_vivas::{es_imagen, ruta_en, RutaViva};
use crate::rutas::windows_a_wsl;
use crate::seleccion::{coincidencias, pegado, seleccionado, tipo_por_clics, Limitador};
use crate::sesion::{Orden, Retencion, Sesion, Solicitudes};
use crate::ritmo::Plan;
use crate::tema;
use crate::visor::vista::{self, Ancla, Contenido, Modo, Pedido, Visor};
use crate::visor::{decodificar, en_serie, proteger, Decodificada, MSG_NO_SE_PUEDE};
use crate::teclas::{raton_a_bytes, tecla_a_bytes, Mods};
use alacritty_terminal::event::{Event as EventoTerm, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point as Punto, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::search::Match;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::Processor;
use dak_trama::{PedidoEditor, PedidoLeer, RespuestaLeer, Tamano, Tipo, Trama};
use gpui::{
    div, prelude::*, px, rgb, rgba, size, App, Bounds, ClipboardItem, Context, EntityInputHandler, ExternalPaths, FocusHandle, Focusable, KeyDownEvent, Modifiers,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, RenderImage, ScrollEvent, SharedString, UTF16Selection, WeakEntity,
    Window, ModifiersChangedEvent,
};
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const HISTORIAL: usize = 2000;
/// El `Term` guarda hasta `HISTORIAL + HOLGURA_HISTORIAL` líneas; al pasarse del margen
/// `RECORTE_HISTORIAL` se recorta a `HISTORIAL` a propósito, para saber exactamente cuántas
/// líneas salen (las líneas absolutas de los bloques no pueden derivar en silencio).
const HOLGURA_HISTORIAL: usize = 1024;
const RECORTE_HISTORIAL: usize = 512;
/// El parser recibe los bytes en tramos de este tamaño para vigilar el historial a menudo.
const TRAMO_PARSER: usize = 256;
/// Tiempo que el ratón debe quedarse sobre una ruta de imagen (con Ctrl) antes de pedirla.
const RETRASO_VISTA: Duration = Duration::from_millis(150);
/// Una ruta más larga que esto no se pide.
const MAX_RUTA: usize = 1024;
/// Intervalo mínimo entre recálculos de la búsqueda mientras llega salida.
const INTERVALO_BUSQUEDA: Duration = Duration::from_millis(150);
/// Tiempo que el tamano debe permanecer igual antes de avisar al PTY.
const ESTABLE: Duration = Duration::from_millis(150);
/// Valor de `IdPanel` mientras el panel no tiene id en el demonio.
const SIN_ID: u32 = u32::MAX;

/// Id del panel en el demonio, compartido con el receptor de eventos del terminal.
type IdPanel = Arc<AtomicU32>;

/// Paneles que ya enviaron `Abrir` y esperan el eco con su id, en orden de envío: el demonio
/// responde en el mismo orden, así que el primer eco es del primero de la cola.
pub(crate) type Pendientes = Rc<RefCell<Solicitudes<WeakEntity<Panel>>>>;

/// Título que el programa de dentro fija con OSC 0/2; lo escribe el receptor de eventos.
/// Último tamaño medido en un panel visible, compartido por todos los paneles de la ventana.
pub(crate) type TamRef = Rc<Cell<Option<Tamano>>>;
/// Ritmo de repintado compartido por todos los paneles y la ventana (ver `ritmo`).
pub(crate) type RitmoComp = Rc<RefCell<crate::ritmo::Ritmo>>;

type Titulo = Arc<Mutex<Option<String>>>;

/// Receptor de eventos del terminal: respuestas del programa (p. ej. posicion del cursor) al PTY.
pub(crate) struct Escucha {
    id: IdPanel,
    conexion: Arc<Conexion>,
    titulo: Titulo,
}

impl EventListener for Escucha {
    fn send_event(&self, ev: EventoTerm) {
        match ev {
            EventoTerm::PtyWrite(s) => {
                let id = self.id.load(Ordering::Relaxed);
                if id != SIN_ID {
                    self.conexion.enviar(Trama { tipo: Tipo::Datos, panel: id, carga: s.into_bytes() });
                }
            }
            EventoTerm::Title(t) => {
                if let Ok(mut g) = self.titulo.lock() {
                    *g = Some(t).filter(|t| !t.trim().is_empty());
                }
            }
            EventoTerm::ResetTitle => {
                if let Ok(mut g) = self.titulo.lock() {
                    *g = None;
                }
            }
            _ => {}
        }
    }
}

/// Opciones de la ventana que afectan al panel.
#[derive(Clone, Default)]
pub(crate) struct Ajustes {
    /// Distribución de WSL (vacía = la predeterminada), para convertir rutas soltadas.
    pub distro: String,
    pub copiar_al_seleccionar: bool,
}

/// Ruta o enlace bajo el ratón: fila de la pantalla y la ruta con sus columnas. Se subraya solo con
/// Ctrl pulsado (`subrayar`); sin Ctrl, el ratón quieto sobre ella enseña la vista previa.
pub(crate) struct Hover {
    pub fila: usize,
    pub ruta: RutaViva,
    pub subrayar: bool,
}

/// Una miniatura ya decodificada que se guarda para no volver a pedirla ni decodificarla.
struct Miniatura {
    img: Arc<RenderImage>,
    ancho: f32,
    alto: f32,
    original: (u32, u32),
    peso: u64,
}

/// ¿Es la «ruta» de un enlace (`http(s)://`)?
fn es_url(r: &str) -> bool {
    let m = r.to_ascii_lowercase();
    m.starts_with("http://") || m.starts_with("https://")
}

/// Líneas que se piden para la vista previa de un archivo sin `:línea`.
const LINEAS_PREVIA: u32 = 12;
/// Bytes de un `.md` que se enseñan como mucho.
const BYTES_MD: usize = 4096;

/// Búsqueda en el historial del panel (Ctrl+Shift+F).
#[derive(Default)]
pub(crate) struct Busqueda {
    pub consulta: String,
    pub coincidencias: Vec<Match>,
    /// Índice de la coincidencia actual en `coincidencias`.
    pub actual: usize,
}

struct Tam {
    cols: usize,
    filas: usize,
}

impl Dimensions for Tam {
    fn total_lines(&self) -> usize {
        self.filas
    }
    fn screen_lines(&self) -> usize {
        self.filas
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

pub(crate) struct Panel {
    pub(crate) term: Term<Escucha>,
    parser: Processor,
    pub(crate) cols: u16,
    pub(crate) filas: u16,
    id: IdPanel,
    sesion: Sesion,
    conexion: Arc<Conexion>,
    titulo: Titulo,
    /// Título que dio el demonio al reenganchar, hasta que el programa fije uno propio.
    titulo_inicial: Option<String>,
    pendientes: Pendientes,
    tam_ref: TamRef,
    ritmo: RitmoComp,
    /// Ya hay un repintado diferido en marcha (la salida llegó antes de que se cumpliera el mínimo entre cuadros).
    repintado_diferido: bool,
    /// Falso en pestañas ocultas: se procesa la salida pero no se pide repintar.
    visible: bool,
    pub focus: FocusHandle,
    pub marcado: Option<String>,
    pub geom: Option<Geom>,
    medidor: Option<Rc<RefCell<Medidor>>>,
    boton: Option<u8>,
    ultima_celda: Option<(usize, usize)>,
    acum_rueda: f32,
    /// Tamano visto en el ultimo pintado, a la espera de estabilizarse: (cols, filas, desde).
    pendiente: Option<(u16, u16, Instant)>,
    /// Si el tamano ya se aplico alguna vez (hasta entonces el Term es el 80x24 inicial).
    medido: bool,
    /// Salida recibida antes de medir: se procesa cuando la rejilla ya tiene su tamano.
    retencion: Retencion,
    ajustes: Ajustes,
    /// Hay una selección con el botón izquierdo pulsado.
    seleccionando: bool,
    pub(crate) busqueda: Option<Busqueda>,
    /// Recálculo de la búsqueda al llegar salida: como mucho una vez cada `INTERVALO_BUSQUEDA`.
    limitador: Limitador,
    refresco_pendiente: bool,
    /// Detector de OSC 133 delante del parser (alacritty_terminal no las interpreta).
    prefiltro: Prefiltro,
    pub(crate) bloques: Bloques,
    /// Líneas recortadas del historial hasta ahora: línea absoluta = `base` + historial + fila.
    pub(crate) base: usize,
    /// Tamaño del historial tras el último tramo, para notar un borrado (`ESC [ 3 J`, reset).
    ultimo_historial: usize,
    /// Directorio actual del shell (OSC 7; antes de la primera señal, el que dio `dakd`): sirve
    /// para resolver las rutas relativas que se ven en la rejilla.
    cwd: Option<String>,
    /// Pedidos de `Leer` en vuelo (compartido con la ventana, que empareja la respuesta por solicitud).
    lecturas: Pendientes,
    /// Ruta subrayada (Ctrl + ratón) y última posición del ratón mientras Ctrl está pulsado.
    pub(crate) hover: Option<Hover>,
    ultimo_raton: Option<Point<Pixels>>,
    /// Ctrl estaba pulsado en el último evento de ratón o de modificadores.
    ctrl_pulsado: bool,
    /// Instante de la última tecla pulsada: la vista previa no aparece mientras se escribe.
    ultima_tecla: Option<Instant>,
    /// Hay un menú, una lista o una confirmación abiertos en la ventana: no aparece ninguna vista previa.
    previa_bloqueada: bool,
    /// Miniaturas decodificadas (8 como mucho, 20 s de vida).
    miniaturas: Lru<Miniatura>,
    /// Origen del reloj del caché.
    inicio: Instant,
    /// Cuenta de cambios de `hover`: el temporizador de la vista emergente solo vale si no cambió.
    gen_hover: u64,
    /// Vista emergente o grande de una imagen; al cerrarla se libera la imagen y su textura.
    visor: Option<Visor>,
    escala: f32,
    /// Decodificación en curso: una sola; pedir otra (o cerrar la vista) suelta la anterior, que se cancela
    /// si aún no empezó y, si ya corre, su resultado se descarta.
    decodificacion: Option<gpui::Task<()>>,
}

fn config_historial(n: usize) -> Config {
    Config { scrolling_history: n, ..Config::default() }
}

fn mods(m: &Modifiers) -> Mods {
    Mods { ctrl: m.control, alt: m.alt, shift: m.shift }
}

impl Panel {
    pub fn nuevo(
        conexion: Arc<Conexion>,
        medidor: Option<Rc<RefCell<Medidor>>>,
        sesion: Sesion,
        titulo_inicial: Option<String>,
        pendientes: Pendientes,
        lecturas: Pendientes,
        cwd: Option<String>,
        tam_ref: TamRef,
        ritmo: RitmoComp,
        ajustes: Ajustes,
        cx: &mut Context<Self>,
    ) -> Self {
        let id: IdPanel = Arc::new(AtomicU32::new(sesion.id().unwrap_or(SIN_ID)));
        let titulo: Titulo = Arc::new(Mutex::new(None));
        let cfg = config_historial(HISTORIAL + HOLGURA_HISTORIAL);
        let escucha = Escucha { id: id.clone(), conexion: conexion.clone(), titulo: titulo.clone() };
        let term = Term::new(cfg, &Tam { cols: 80, filas: 24 }, escucha);
        Self {
            term,
            parser: Processor::new(),
            cols: 80,
            filas: 24,
            id,
            sesion,
            conexion,
            titulo,
            titulo_inicial,
            pendientes,
            tam_ref,
            ritmo,
            repintado_diferido: false,
            visible: true,
            focus: cx.focus_handle(),
            marcado: None,
            geom: None,
            medidor,
            boton: None,
            ultima_celda: None,
            acum_rueda: 0.0,
            pendiente: None,
            medido: false,
            retencion: Retencion::default(),
            ajustes,
            seleccionando: false,
            busqueda: None,
            limitador: Limitador::default(),
            refresco_pendiente: false,
            prefiltro: Prefiltro::default(),
            bloques: Bloques::default(),
            base: 0,
            ultimo_historial: 0,
            cwd,
            lecturas,
            hover: None,
            ultimo_raton: None,
            ctrl_pulsado: false,
            ultima_tecla: None,
            previa_bloqueada: false,
            miniaturas: Lru::new(previa::MINIATURAS_EN_CACHE),
            inicio: Instant::now(),
            gen_hover: 0,
            visor: None,
            escala: 1.0,
            decodificacion: None,
        }
    }

    /// Pide al demonio cerrar el panel (si ya tiene id).
    pub fn cerrar(&self) {
        if let Some(id) = self.id() {
            self.conexion.enviar(Trama { tipo: Tipo::Cerrar, panel: id, carga: Vec::new() });
        }
    }

    /// Id del panel en el demonio, si ya se abrio o adopto uno.
    pub fn id(&self) -> Option<u32> {
        self.sesion.id()
    }

    fn orden(&mut self, o: Option<Orden>) {
        if let Some(o) = o {
            self.conexion.enviar(o.a_trama());
        }
    }

    fn fijar_id(&mut self) {
        self.id.store(self.sesion.id().unwrap_or(SIN_ID), Ordering::Relaxed);
    }

    /// Título para la pestaña y la cabecera: el del programa, el del demonio o uno genérico.
    pub fn titulo(&self) -> String {
        let propio = self.titulo.lock().ok().and_then(|g| g.clone());
        propio.or_else(|| self.titulo_inicial.clone().filter(|t| !t.trim().is_empty())).unwrap_or_else(|| "Terminal".to_string())
    }

    /// Eco de `Abrir` con el id asignado.
    pub fn al_abrir(&mut self, id: u32) {
        let o = self.sesion.abrir_eco(id);
        self.fijar_id();
        self.orden(o);
    }

    /// Bytes del programa de dentro. Tras procesarlos se concede el credito equivalente al demonio.
    pub fn alimentar(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        // Antes de medir la rejilla la salida se retiene; el credito se concede al procesarla.
        let listo = self.retencion.pasar(bytes);
        if !listo.is_empty() {
            self.procesar(&listo, listo.len(), cx);
        }
    }

    /// Pasa los bytes enteros al parser, cortados donde acaba cada señal OSC 133 para saber en
    /// qué línea absoluta del grid cae, y en tramos pequeños para vigilar el historial.
    fn avanzar(&mut self, bytes: &[u8]) {
        let cortes = self.prefiltro.cortes(bytes);
        let mut ini = 0;
        for (fin, senal) in cortes {
            self.avanzar_tramos(&bytes[ini..fin]);
            ini = fin;
            self.registrar(senal);
            // Tras un borrado el historial pudo acabar con el mismo tamaño: se vuelve a medir.
            self.ultimo_historial = self.term.grid().history_size();
        }
        self.avanzar_tramos(&bytes[ini..]);
    }

    fn avanzar_tramos(&mut self, bytes: &[u8]) {
        for t in bytes.chunks(TRAMO_PARSER) {
            self.parser.advance(&mut self.term, t);
            self.vigilar_historial();
        }
    }

    /// Mantiene exacta la numeración absoluta: recorta el historial a mano (contando lo que sale)
    /// y descarta los bloques si el programa lo borró.
    fn vigilar_historial(&mut self) {
        if self.term.mode().contains(TermMode::ALT_SCREEN) {
            return;
        }
        let h = self.term.grid().history_size();
        if h > HISTORIAL + RECORTE_HISTORIAL {
            self.term.set_options(config_historial(HISTORIAL));
            self.term.set_options(config_historial(HISTORIAL + HOLGURA_HISTORIAL));
            let nuevo = self.term.grid().history_size();
            self.base += h - nuevo;
            self.bloques.descartar_antes(self.base);
            self.ultimo_historial = nuevo;
        } else {
            if h < self.ultimo_historial {
                self.bloques.vaciar();
            }
            self.ultimo_historial = h;
        }
    }

    /// Línea absoluta del cursor (historial recortado + historial + fila).
    pub(crate) fn linea_cursor(&self) -> usize {
        let g = self.term.grid();
        self.base + g.history_size() + g.cursor.point.line.0.max(0) as usize
    }

    fn registrar(&mut self, senal: Senal) {
        if let Senal::Cwd(c) = senal {
            self.cwd = Some(c);
            return;
        }
        let columna = self.term.grid().cursor.point.column.0;
        let alterna = self.term.mode().contains(TermMode::ALT_SCREEN);
        self.bloques.senal(senal, self.linea_cursor(), columna, alterna, Instant::now());
    }

    fn procesar(&mut self, bytes: &[u8], concedido: usize, cx: &mut Context<Self>) {
        self.avanzar(bytes);
        // La salida mueve las filas: la ruta bajo el ratón puede ser otra.
        self.reevaluar_hover(self.ultimo_raton, self.ctrl_pulsado, None, cx);
        if self.busqueda.is_some() {
            self.limitador.marcar();
            self.refrescar_busqueda(cx);
        }
        if let Some(m) = &self.medidor {
            if let Some(id) = self.id() {
                m.borrow_mut().datos(id);
            }
        }
        if let Some(id) = self.id() {
            self.conexion.enviar(trama_credito(id, concedido));
        }
        if self.visible {
            self.repintar_por_salida(cx);
        }
    }

    /// La salida del programa cambió lo que se ve. Se repinta de inmediato si el usuario acaba de escribir (el eco
    /// no se retrasa) o hace tiempo que no hay cuadro; si no, se difiere al instante en que se cumple el mínimo entre
    /// cuadros, que es el mismo para todos los paneles: la salida de varios a la vez cae en un solo cuadro.
    fn repintar_por_salida(&mut self, cx: &mut Context<Self>) {
        let plan = self.ritmo.borrow().pedir(Instant::now());
        match plan {
            Plan::Ahora => {
                crate::perfil::contar("panel.notify_salida");
                // El cuadro se da por pedido ya: otro panel que llegue antes del pintado espera al siguiente hueco
                // en vez de sumar otro cuadro.
                self.ritmo.borrow_mut().cuadro(Instant::now());
                cx.notify();
            }
            Plan::En(espera) => {
                if self.repintado_diferido {
                    return;
                }
                self.repintado_diferido = true;
                crate::perfil::contar("panel.salida_diferida");
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(espera).await;
                    let _ = this.update(cx, |p, cx| {
                        p.repintado_diferido = false;
                        if p.visible {
                            p.ritmo.borrow_mut().cuadro(Instant::now());
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
    }

    pub fn al_salida(&mut self, codigo: Option<i32>, cx: &mut Context<Self>) {
        let c = codigo.map(|c| c.to_string()).unwrap_or_else(|| "?".into());
        // Texto propio de la ventana: no es salida del demonio, asi que no devuelve credito.
        let listo = self.retencion.pasar(format!("\r\n[proceso terminado, codigo {c}]\r\n").as_bytes());
        if !listo.is_empty() {
            self.procesar(&listo, 0, cx);
        }
    }

    /// Envia bytes al programa de dentro (sin efecto mientras el panel no tiene id).
    pub fn enviar(&mut self, b: Vec<u8>) {
        self.term.selection = None;
        self.term.scroll_display(Scroll::Bottom);
        self.enviar_entrada(b);
    }

    /// ÚNICO punto por el que lo que hace el usuario (teclas, pegado, ratón, rueda hacia el programa) llega al
    /// panel: señala la entrada para que el eco se pinte sin esperar al ritmo (ver `ritmo`). Cualquier envío nuevo
    /// de entrada del usuario debe pasar por aquí o por `enviar`; el resto de `conexion.enviar` (créditos, tamaño,
    /// cierre, respuestas de la terminal a consultas del programa) no son entrada.
    fn enviar_entrada(&self, b: Vec<u8>) {
        self.ritmo.borrow_mut().entrada(Instant::now());
        if let Some(id) = self.id() {
            self.conexion.enviar(Trama { tipo: Tipo::Datos, panel: id, carga: b });
        }
    }

    /// Llamado desde el pintado con el tamano en celdas que cabe. El cambio se aplica (Term y
    /// PTY a la vez) cuando el tamano lleva `ESTABLE` sin cambiar: asi el shell no recibe una
    /// rafaga de SIGWINCH (al abrir la ventana o al arrastrar el borde) y no redibuja su prompt
    /// sobre una rejilla que se reflujo varias veces.
    pub fn ajustar(&mut self, cols: u16, filas: u16, cx: &mut Context<Self>) {
        if self.medido && cols == self.cols && filas == self.filas {
            self.pendiente = None;
            return;
        }
        if matches!(self.pendiente, Some((c, f, _)) if c == cols && f == filas) {
            return;
        }
        self.pendiente = Some((cols, filas, Instant::now()));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ESTABLE).await;
            let _ = this.update(cx, |p, cx| p.aplicar_tam(cx));
        })
        .detach();
    }

    fn aplicar_tam(&mut self, cx: &mut Context<Self>) {
        let Some((cols, filas, desde)) = self.pendiente else { return };
        if desde.elapsed() < ESTABLE {
            return;
        }
        self.pendiente = None;
        self.fijar_tam(cols, filas, cx);
    }

    /// Aplica un tamano de rejilla (Term y PTY a la vez) y libera la salida retenida.
    fn fijar_tam(&mut self, cols: u16, filas: u16, cx: &mut Context<Self>) {
        let cols_antes = self.cols;
        self.cols = cols;
        self.filas = filas;
        self.medido = true;
        self.tam_ref.set(Some(Tamano { cols, filas }));
        self.term.resize(Tam { cols: cols as usize, filas: filas as usize });
        // Cambiar las columnas reflúe el historial: las líneas guardadas ya no valen. Cambiar
        // solo las filas mueve líneas entre historial y pantalla sin cambiar su numeración.
        if cols != cols_antes {
            self.bloques.vaciar();
        }
        self.ultimo_historial = self.term.grid().history_size();
        let o = self.sesion.tam(Tamano { cols, filas });
        self.fijar_id();
        let solicitud = o.as_ref().is_some_and(Orden::espera_eco).then(|| self.pendientes.borrow_mut().nueva(cx.weak_entity()));
        if let Some(o) = o {
            self.conexion.enviar(o.a_trama_con(solicitud));
        }
        let retenido = self.retencion.liberar();
        if !retenido.is_empty() {
            self.procesar(&retenido, retenido.len(), cx);
        }
        if self.visible {
            cx.notify();
        }
    }

    /// Visible o no: el panel de una pestana oculta no repinta; al volver a verse se notifica una vez.
    pub fn fijar_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        let antes = std::mem::replace(&mut self.visible, visible);
        if visible && !antes {
            cx.notify();
        }
    }

    /// Panel oculto que nunca se midio (reenganche): usa el ultimo tamano conocido de la zona
    /// visible para procesar su salida y devolver credito; al mostrarse se redimensiona con el
    /// debounce normal.
    pub fn arrancar_oculto(&mut self, cx: &mut Context<Self>) {
        if self.medido {
            return;
        }
        if let Some(t) = self.tam_ref.get() {
            self.fijar_tam(t.cols, t.filas, cx);
        }
    }

    pub fn registrar_pintado(&self, window: &Window) {
        if let (Some(m), Some(id)) = (&self.medidor, self.id()) {
            crate::medir::medir_pintado(m, id, window);
        }
    }

    fn celda_en(&self, p: Point<Pixels>) -> Option<(usize, usize)> {
        let g = self.geom.as_ref()?;
        let col = ((p.x - g.origen.x) / g.ancho_celda).floor().max(0.0) as usize;
        let fila = ((p.y - g.origen.y) / g.alto_celda).floor().max(0.0) as usize;
        Some((col.min(self.cols as usize - 1), fila.min(self.filas as usize - 1)))
    }

    fn pegar(&mut self, cx: &mut Context<Self>) {
        let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) else { return };
        // Con la búsqueda abierta el pegado va al cuadro (en una sola línea), no al shell.
        if let Some(b) = self.busqueda.as_mut() {
            b.consulta.push_str(&t.replace("\r\n", " ").replace(['\r', '\n'], " "));
            self.buscar(true);
            cx.notify();
            return;
        }
        let corchetes = self.term.mode().contains(TermMode::BRACKETED_PASTE);
        self.enviar(pegado(&t, corchetes));
    }

    /// Copia la selección al portapapeles. `true` si había algo que copiar.
    fn copiar(&self, cx: &mut Context<Self>) -> bool {
        match seleccionado(&self.term) {
            Some(t) => {
                cx.write_to_clipboard(ClipboardItem::new_string(t));
                true
            }
            None => false,
        }
    }

    /// Archivos soltados desde el Explorador: se escriben sus rutas de WSL, separadas por espacio.
    fn al_soltar_archivos(&mut self, p: &ExternalPaths, _w: &mut Window, _cx: &mut Context<Self>) {
        let rutas: Vec<String> = p.paths().iter().map(|r| windows_a_wsl(&r.to_string_lossy(), &self.ajustes.distro)).collect();
        if rutas.is_empty() {
            return;
        }
        let corchetes = self.term.mode().contains(TermMode::BRACKETED_PASTE);
        self.enviar(pegado(&format!("{} ", rutas.join(" ")), corchetes));
    }

    /// Punto de la rejilla (con el lado de la celda) bajo un punto de la ventana.
    fn punto_en(&self, p: Point<Pixels>) -> Option<(Punto, Side)> {
        let g = self.geom.as_ref()?;
        let x = ((p.x - g.origen.x) / g.ancho_celda).max(0.0);
        let col = (x.floor() as usize).min(self.cols as usize - 1);
        let lado = if x.fract() < 0.5 { Side::Left } else { Side::Right };
        let (_, fila) = self.celda_en(p)?;
        let linea = fila as i32 - self.term.grid().display_offset() as i32;
        Some((Punto::new(Line(linea), Column(col)), lado))
    }

    // ---- Bloques ----

    /// Índice del bloque cuya cabecera está bajo el punto, si hay bloques visibles.
    fn cabecera_bajo(&self, p: Point<Pixels>) -> Option<usize> {
        if self.term.mode().contains(TermMode::ALT_SCREEN) {
            return None;
        }
        let (_, fila) = self.celda_en(p)?;
        let g = self.term.grid();
        let linea = linea_de(fila as i64, self.base, g.history_size(), g.display_offset())?;
        self.bloques.cabecera_en(linea)
    }

    /// Selecciona la salida del bloque `i` (líneas enteras). `false` si no tiene salida.
    fn seleccionar_bloque(&mut self, i: usize) -> bool {
        let Some((a, b)) = self.bloques.rango_salida(i, self.linea_cursor()) else { return false };
        let origen = (self.base + self.term.grid().history_size()) as i32;
        let punto = |l: usize, c: usize| Punto::new(Line(l as i32 - origen), Column(c));
        let mut s = Selection::new(SelectionType::Lines, punto(a, 0), Side::Left);
        s.update(punto(b, self.cols as usize - 1), Side::Right);
        self.term.selection = Some(s);
        true
    }

    /// Ctrl+Shift+Arriba/Abajo: lleva el bloque anterior o siguiente a la parte alta de la vista.
    /// Pasado el último, vuelve al final.
    fn ir_a_bloque(&mut self, adelante: bool) {
        let g = self.term.grid();
        let (h, off) = (g.history_size(), g.display_offset());
        let tope = self.base + h - off;
        let destino = if adelante { self.bloques.siguiente(tope) } else { self.bloques.anterior(tope) };
        match destino {
            Some(l) => {
                let nuevo = (self.base + h).saturating_sub(l).min(h);
                self.term.scroll_display(Scroll::Delta(nuevo as i32 - off as i32));
            }
            None if adelante => self.term.scroll_display(Scroll::Bottom),
            None => {}
        }
    }

    // ---- Rutas bajo el ratón y visor de imágenes ----

    /// Texto de una fila de la pantalla con un carácter por celda (el hueco de un carácter ancho,
    /// un espacio), para buscar rutas.
    fn texto_fila(&self, fila: usize) -> String {
        let g = self.term.grid();
        let linea = Line(fila as i32 - g.display_offset() as i32);
        (0..self.cols as usize)
            .map(|c| {
                let celda = &g[Punto::new(linea, Column(c))];
                if celda.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER | Flags::HIDDEN) || celda.c.is_control() {
                    ' '
                } else {
                    celda.c
                }
            })
            .collect()
    }

    /// Ruta bajo un punto de la ventana y la fila donde está.
    fn ruta_bajo(&self, p: Point<Pixels>) -> Option<(usize, RutaViva)> {
        let (col, fila) = self.celda_en(p)?;
        let texto = self.texto_fila(fila);
        // Un enlace (`http(s)://`) va como una «ruta» cuyo texto es la URL.
        if let Some(e) = enlace_en(&texto, col) {
            return Some((fila, RutaViva { ruta: e.url, linea: None, inicio: e.inicio, fin: e.fin }));
        }
        Some((fila, ruta_en(&texto, col)?))
    }

    /// Milisegundos del reloj del caché de miniaturas.
    fn ahora_ms(&self) -> u64 {
        self.inicio.elapsed().as_millis() as u64
    }

    /// La ventana avisa de que hay (o ya no) algo abierto encima: con algo abierto no hay vista previa.
    pub fn bloquear_previa(&mut self, bloqueada: bool, cx: &mut Context<Self>) {
        if self.previa_bloqueada == bloqueada {
            return;
        }
        self.previa_bloqueada = bloqueada;
        if bloqueada {
            self.gen_hover += 1;
            if self.visor.as_ref().is_some_and(|v| matches!(v.modo, Modo::Emergente(_))) {
                self.cerrar_visor(None, cx);
            }
        }
    }

    fn condiciones(&self) -> Condiciones {
        Condiciones {
            seleccionando: self.seleccionando,
            bloqueada: self.previa_bloqueada,
            raton_del_programa: self.term.mode().intersects(TermMode::MOUSE_MODE),
            ms_desde_tecla: self.ultima_tecla.map(|t| t.elapsed().as_millis() as u64),
        }
    }

    /// Tamaño del panel en píxeles lógicos (rejilla más cabecera y relleno), si ya se pintó.
    fn tam_panel(&self) -> Option<(f32, f32)> {
        let g = self.geom.as_ref()?;
        let ancho = f32::from(g.ancho_celda) * self.cols as f32 + 2.0 * tema::RELLENO_H;
        let alto = f32::from(g.alto_celda) * self.filas as f32 + tema::CABECERA_PANEL + 2.0 * tema::RELLENO_V;
        Some((ancho, alto))
    }

    /// Esquina superior izquierda del panel en la ventana.
    fn origen_panel(&self) -> Option<Point<Pixels>> {
        let g = self.geom.as_ref()?;
        Some(Point { x: g.origen.x - px(tema::RELLENO_H), y: g.origen.y - px(tema::CABECERA_PANEL + tema::RELLENO_V) })
    }

    /// Recalcula la ruta o el enlace bajo el ratón. `pos` es la posición del ratón (`None` si salió del
    /// panel o si no hay nada que ver); `ctrl`: Ctrl pulsado, que subraya y abre la vista a los 150 ms. Sin
    /// Ctrl, el ratón quieto `RETRASO_REPOSO_MS` sobre una ruta o un enlace enseña la vista previa. Una
    /// vista emergente de otra ruta se cierra.
    fn reevaluar_hover(&mut self, pos: Option<Point<Pixels>>, ctrl: bool, w: Option<&mut Window>, cx: &mut Context<Self>) {
        let grande = self.visor.as_ref().is_some_and(|v| matches!(v.modo, Modo::Grande));
        let activo = pos.filter(|_| !grande && !self.seleccionando && !self.term.mode().intersects(TermMode::MOUSE_MODE));
        self.ultimo_raton = activo;
        self.ctrl_pulsado = ctrl;
        let candidata = activo.and_then(|p| self.ruta_bajo(p));
        let igual = match (&self.hover, &candidata) {
            (Some(h), Some((f, r))) => h.fila == *f && h.ruta == *r,
            (None, None) => true,
            _ => false,
        };
        if igual {
            // La misma ruta: solo cambia si se subraya (Ctrl pulsado o soltado).
            let mut nueva_previa = false;
            if let Some(h) = self.hover.as_mut().filter(|h| h.subrayar != ctrl) {
                // Ctrl pulsado con el ratón ya quieto: el código y otros textos aparecen ahora (150 ms).
                nueva_previa = previa::programar_al_cambiar_ctrl(&h.ruta.ruta, h.ruta.linea, es_url(&h.ruta.ruta), h.subrayar, ctrl);
                h.subrayar = ctrl;
                cx.notify();
            }
            if nueva_previa && self.visor.is_none() {
                self.programar_previa(self.gen_hover, RETRASO_VISTA, cx);
            }
            return;
        }
        self.hover = candidata.map(|(fila, ruta)| Hover { fila, ruta, subrayar: ctrl });
        self.gen_hover += 1;
        let emergente = self.visor.as_ref().is_some_and(|v| matches!(v.modo, Modo::Emergente(_)));
        let mantiene = emergente && matches!((&self.visor, &self.hover), (Some(v), Some(h)) if v.ruta == h.ruta.ruta && v.codigo.map(|c| c.linea) == Self::pedido_de(&h.ruta).map(|c| c.linea));
        if emergente && !mantiene {
            self.cerrar_visor(w, cx);
        }
        if !mantiene && self.hover.as_ref().is_some_and(|h| previa::previsualiza(&h.ruta.ruta, h.ruta.linea, ctrl, es_url(&h.ruta.ruta))) {
            let retraso = if ctrl { RETRASO_VISTA } else { Duration::from_millis(previa::RETRASO_REPOSO_MS) };
            self.programar_previa(self.gen_hover, retraso, cx);
        }
        cx.notify();
    }

    /// Abre la vista previa pasado `retraso` si el ratón sigue sobre la misma ruta. Si algo lo impide (se
    /// está escribiendo, hay un menú abierto), lo vuelve a intentar mientras el ratón siga ahí.
    fn programar_previa(&mut self, gen: u64, retraso: Duration, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(retraso).await;
            let _ = this.update(cx, |p, cx| {
                if p.gen_hover != gen {
                    return;
                }
                // Con el Ctrl de ahora: si se soltó antes de tiempo, el código no se abre.
                let sigue = p.hover.as_ref().is_some_and(|h| previa::abrir_al_disparar(&h.ruta.ruta, h.ruta.linea, es_url(&h.ruta.ruta), p.ctrl_pulsado));
                if !sigue {
                    return;
                }
                if previa::puede_mostrar(&p.condiciones()) {
                    p.abrir_emergente(cx);
                } else if !p.seleccionando && !p.term.mode().intersects(TermMode::MOUSE_MODE) {
                    p.programar_previa(gen, Duration::from_millis(120), cx);
                }
            });
        })
        .detach();
    }

    fn al_modificadores(&mut self, e: &ModifiersChangedEvent, w: &mut Window, cx: &mut Context<Self>) {
        self.escala = w.scale_factor();
        // Sin ratón en el evento: se toma de la ventana, y solo vale si está sobre este panel.
        let p = w.mouse_position();
        let dentro = match (self.origen_panel(), self.tam_panel()) {
            (Some(o), Some((an, al))) => p.x >= o.x && p.y >= o.y && f32::from(p.x - o.x) < an && f32::from(p.y - o.y) < al,
            _ => false,
        };
        self.reevaluar_hover(dentro.then_some(p), e.modifiers.control, Some(w), cx);
    }

    fn al_salir_el_raton(&mut self, dentro: &bool, w: &mut Window, cx: &mut Context<Self>) {
        if !*dentro {
            self.reevaluar_hover(None, false, Some(w), cx);
        }
    }

    /// Abre la vista emergente de la ruta o el enlace bajo el ratón: un enlace enseña su dominio y su dirección
    /// (nada se descarga); una imagen, su miniatura (del caché si ya se decodificó); un `.md`, sus primeras
    /// líneas con formato; el resto de archivos de texto, sus primeras líneas coloreadas.
    fn abrir_emergente(&mut self, cx: &mut Context<Self>) {
        let (Some(h), Some(p), Some(o), Some(g)) = (&self.hover, self.ultimo_raton, self.origen_panel(), self.geom) else { return };
        let arriba = f32::from(g.origen.y - o.y) + h.fila as f32 * f32::from(g.alto_celda);
        let ancla = Ancla { x: f32::from(p.x - o.x), arriba, abajo: arriba + f32::from(g.alto_celda) };
        let ruta = h.ruta.ruta.clone();
        let linea = h.ruta.linea;
        let ya_hay = self.visor.as_ref().is_some_and(|v| v.ruta == ruta && matches!(v.modo, Modo::Emergente(_)));
        if ya_hay {
            return;
        }
        if es_url(&ruta) {
            let u = evaluar(&ruta);
            self.cerrar_visor(None, cx);
            self.visor = Some(Visor { ruta, solicitud: 0, modo: Modo::Emergente(ancla), contenido: Contenido::Enlace(u), escala: self.escala.max(1.0), max: (vista::EMERGENTE_ANCHO, vista::EMERGENTE_ALTO), codigo: None, md: false });
            cx.notify();
            return;
        }
        let max = (vista::EMERGENTE_ANCHO, vista::EMERGENTE_ALTO);
        match previa::clase_de(&ruta, linea) {
            Some(Clase::Imagen) => {
                // Miniatura ya decodificada: sin pedir nada a dakd ni decodificar otra vez.
                let (ahora, escala) = (self.ahora_ms(), self.escala.max(1.0));
                let clave = previa::clave_miniatura(&ruta, self.cwd.as_deref(), ((max.0 * escala).round() as u32, (max.1 * escala).round() as u32));
                self.purgar_miniaturas(cx);
                if let Some(m) = self.miniaturas.obtener(&clave, ahora, previa::VIDA_MINIATURA_MS) {
                    let contenido = Contenido::Imagen { img: m.img.clone(), ancho: m.ancho, alto: m.alto, original: m.original, peso: m.peso };
                    self.cerrar_visor(None, cx);
                    self.visor = Some(Visor { ruta, solicitud: 0, modo: Modo::Emergente(ancla), contenido, escala, max, codigo: None, md: false });
                    cx.notify();
                    return;
                }
                self.pedir(ruta, Modo::Emergente(ancla), max, None, false, cx);
            }
            Some(Clase::Markdown) => self.pedir(ruta, Modo::Emergente(ancla), max, Some(Pedido { linea: None, desde: 1, lineas: LINEAS_PREVIA }), true, cx),
            Some(Clase::Codigo) => {
                let codigo = Self::pedido_de(&h.ruta);
                self.pedir(ruta, Modo::Emergente(ancla), max, codigo, false, cx);
            }
            None => {}
        }
    }

    /// Suelta (y libera la textura de) las miniaturas que pasaron de su vida.
    fn purgar_miniaturas(&mut self, cx: &mut Context<Self>) {
        let ahora = self.ahora_ms();
        for m in self.miniaturas.purgar(ahora, previa::VIDA_MINIATURA_MS) {
            cx.drop_image(m.img, None);
        }
    }

    /// Lo que se pide a `dakd` para una ruta de código (nada si es una imagen): ±12 líneas alrededor
    /// de la señalada, o las primeras si no hay línea.
    fn pedido_de(r: &RutaViva) -> Option<Pedido> {
        if es_imagen(&r.ruta) || es_url(&r.ruta) || previa::es_markdown(&r.ruta) || !es_codigo(&r.ruta, r.linea) {
            return None;
        }
        let desde = r.linea.map_or(1, |n| codigo::ventana_de_lineas(n, u32::MAX, codigo::RADIO).0);
        // Con `:línea`, ±12 alrededor; sin ella, las primeras 12.
        let lineas = if r.linea.is_some() { 2 * codigo::RADIO + 1 } else { LINEAS_PREVIA };
        Some(Pedido { linea: r.linea, desde, lineas })
    }

    /// Ctrl+clic: la imagen grande sobre el panel.
    fn abrir_grande(&mut self, ruta: String, w: &mut Window, cx: &mut Context<Self>) {
        self.escala = w.scale_factor();
        let (an, al) = self.tam_panel().unwrap_or((800.0, 600.0));
        self.cerrar_visor(Some(w), cx);
        self.hover = None;
        self.gen_hover += 1;
        self.pedir(ruta, Modo::Grande, ((an - 48.0).max(100.0), (al - tema::CABECERA_PANEL - 48.0).max(100.0)), None, false, cx);
    }

    /// Ctrl+clic sobre una ruta de código: `dakd` la abre en el editor (en la línea, si la hay). Un
    /// fallo vuelve como aviso de la ventana.
    fn abrir_en_editor(&mut self, r: RutaViva, w: &mut Window, cx: &mut Context<Self>) {
        self.cerrar_visor(Some(w), cx);
        self.hover = None;
        self.gen_hover += 1;
        if r.ruta.len() > MAX_RUTA {
            return;
        }
        let pedido = PedidoEditor { ruta: r.ruta, cwd: self.cwd.clone(), linea: r.linea };
        self.conexion.enviar(Trama { tipo: Tipo::Editor, panel: 0, carga: serde_json::to_vec(&pedido).unwrap_or_default() });
        cx.notify();
    }

    /// Manda el pedido de lectura a `dakd`; la respuesta llega a `al_leer`. `codigo`: si es una vista
    /// de código, pide solo el fragmento de texto.
    fn pedir(&mut self, ruta: String, modo: Modo, max: (f32, f32), codigo: Option<Pedido>, md: bool, cx: &mut Context<Self>) {
        if ruta.len() > MAX_RUTA {
            return;
        }
        self.cerrar_visor(None, cx);
        let solicitud = self.lecturas.borrow_mut().nueva(cx.weak_entity());
        let (desde, lineas) = match codigo {
            Some(c) => (Some(c.desde), Some(c.lineas)),
            None => (None, None),
        };
        let pedido = PedidoLeer { solicitud, ruta: ruta.clone(), cwd: self.cwd.clone(), desde, lineas };
        // Un `.md` se pide como texto y se enseña con formato; para eso no es una vista de código.
        let codigo = if md { None } else { codigo };
        self.visor = Some(Visor { ruta, solicitud, modo, contenido: Contenido::Cargando, escala: self.escala.max(1.0), max, codigo, md });
        self.conexion.enviar(Trama { tipo: Tipo::Leer, panel: 0, carga: serde_json::to_vec(&pedido).unwrap_or_default() });
        cx.notify();
    }

    /// Respuesta de `dakd`: tras la cabecera (`desde` indica dónde empiezan los bytes) viene la imagen.
    /// Un fallo de `dakd` (ruta no permitida, no existe...) no muestra nada en la vista emergente.
    pub fn al_leer(&mut self, r: RespuestaLeer, carga: Vec<u8>, desde: usize, cx: &mut Context<Self>) {
        let Some(v) = self.visor.as_mut().filter(|v| v.solicitud == r.solicitud) else { return };
        if v.md {
            // Un `.md`: las primeras líneas (como mucho 4 KB) con su formato mínimo.
            match (r.ok, r.tipo.as_deref(), r.texto.as_deref()) {
                (true, Some("texto"), Some(t)) => {
                    let l = lineas_md(t, LINEAS_PREVIA as usize, BYTES_MD);
                    v.contenido = if l.is_empty() { Contenido::Aviso("archivo vac\u{ed}o".to_string()) } else { Contenido::Markdown(l) };
                    cx.notify();
                }
                _ => self.cerrar_visor(None, cx),
            }
            return;
        }
        if let Some(c) = v.codigo {
            // Rechazos de dakd: sin vista. Lo que sí llegó pero no se puede enseñar («archivo binario»,
            // línea fuera del archivo) se dice en la vista.
            if !r.ok {
                self.cerrar_visor(None, cx);
                return;
            }
            let (solicitud, ruta) = (r.solicitud, v.ruta.clone());
            self.decodificacion = Some(cx.spawn(async move |this, cx| {
                let res = cx.background_executor().spawn(async move { en_serie(|| proteger(|| codigo::de_respuesta(&r, &ruta, c.desde, c.linea))) }).await;
                let _ = this.update(cx, |p, cx| p.al_coloreado(solicitud, res, cx));
            }));
            return;
        }
        if !r.ok || r.tipo.as_deref() != Some("imagen") {
            if matches!(v.modo, Modo::Grande) {
                v.contenido = Contenido::Aviso(r.error.unwrap_or_else(|| MSG_NO_SE_PUEDE.to_string()));
                cx.notify();
            } else {
                self.cerrar_visor(None, cx);
            }
            return;
        }
        let solicitud = r.solicitud;
        let peso = (carga.len().saturating_sub(desde)) as u64;
        let (max_ancho, max_alto) = ((v.max.0 * v.escala).round() as u32, (v.max.1 * v.escala).round() as u32);
        // La decodificación y el reescalado van en un hilo aparte; los bytes se sueltan al acabar.
        self.decodificacion = Some(cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { en_serie(|| proteger(|| decodificar(&carga[desde..], max_ancho, max_alto))) })
                .await;
            let _ = this.update(cx, |p, cx| p.al_decodificada(solicitud, r, peso, cx));
        }));
    }

    fn al_coloreado(&mut self, solicitud: u32, r: Result<codigo::Codigo, String>, cx: &mut Context<Self>) {
        // El resaltador (sintaxis y tema) se suelta tras un minuto sin usarse: si otra vista lo renovó
        // mientras tanto, esta comprobación no hace nada y la de esa vista lo soltará.
        cx.spawn(async move |_this, cx| {
            cx.background_executor().timer(codigo::INACTIVIDAD + Duration::from_secs(1)).await;
            codigo::liberar_si_inactivo();
        })
        .detach();
        let Some(v) = self.visor.as_mut().filter(|v| v.solicitud == solicitud) else { return };
        v.contenido = match r {
            Ok(c) => Contenido::Codigo(c),
            Err(e) => Contenido::Aviso(e),
        };
        cx.notify();
    }

    fn al_decodificada(&mut self, solicitud: u32, r: Result<Decodificada, String>, peso: u64, cx: &mut Context<Self>) {
        let Some(v) = self.visor.as_mut().filter(|v| v.solicitud == solicitud) else { return };
        v.contenido = match r {
            Ok(d) => match image::RgbaImage::from_raw(d.ancho, d.alto, d.bgra) {
                Some(buf) => Contenido::Imagen {
                    img: Arc::new(RenderImage::new(vec![image::Frame::new(buf)])),
                    ancho: d.ancho as f32 / v.escala,
                    alto: d.alto as f32 / v.escala,
                    original: d.original,
                    peso,
                },
                None => Contenido::Aviso(MSG_NO_SE_PUEDE.to_string()),
            },
            Err(e) => Contenido::Aviso(e),
        };
        // La miniatura de una vista emergente se guarda (8 como mucho): la próxima vez no se pide ni se decodifica.
        if let (Modo::Emergente(_), Contenido::Imagen { img, ancho, alto, original, peso }) = (&v.modo, &v.contenido) {
            let clave = previa::clave_miniatura(&v.ruta, self.cwd.as_deref(), ((v.max.0 * v.escala).round() as u32, (v.max.1 * v.escala).round() as u32));
            let m = Miniatura { img: img.clone(), ancho: *ancho, alto: *alto, original: *original, peso: *peso };
            let ahora = self.inicio.elapsed().as_millis() as u64;
            for fuera in self.miniaturas.insertar(clave, m, ahora) {
                cx.drop_image(fuera.img, None);
            }
            // Pasada su vida, se suelta aunque nadie vuelva a pasar el ratón por una imagen (si no, la
            // textura se quedaría en memoria hasta la siguiente).
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(previa::VIDA_MINIATURA_MS + 500)).await;
                let _ = this.update(cx, |p, cx| p.purgar_miniaturas(cx));
            })
            .detach();
        }
        cx.notify();
    }

    /// Cierra la vista y libera la imagen y su textura. `w`: la ventana, si el cierre ocurre dentro
    /// de un evento de ella (GPUI la tiene prestada y `cx.drop_image` no la alcanzaría: la textura
    /// se quedaría en el atlas, ~1,5 MB por imagen).
    pub(crate) fn cerrar_visor(&mut self, w: Option<&mut Window>, cx: &mut Context<Self>) {
        self.decodificacion = None;
        if let Some(v) = self.visor.take() {
            // Una miniatura que está en el caché conserva su textura; la demás se libera al cerrar.
            if let Contenido::Imagen { img, .. } = v.contenido {
                let en_cache = matches!(v.modo, Modo::Emergente(_)) && self.miniaturas.contiene(|m| Arc::ptr_eq(&m.img, &img));
                if !en_cache {
                    cx.drop_image(img, w);
                }
            }
            cx.notify();
        }
    }

    /// Cambió el tema (también en vista previa): el código del visor abierto se recolorea con la
    /// paleta activa. Las imágenes y los avisos no dependen del tema.
    pub(crate) fn recolorear_visor(&mut self, cx: &mut Context<Self>) {
        if let Some(Visor { ruta, contenido: Contenido::Codigo(c), .. }) = self.visor.as_mut() {
            *c = c.recolorear(crate::tema::p(), ruta);
        }
        cx.notify();
    }

    // ---- Búsqueda en el historial ----

    fn abrir_busqueda(&mut self, cx: &mut Context<Self>) {
        if self.busqueda.is_none() {
            self.busqueda = Some(Busqueda::default());
        }
        cx.notify();
    }

    fn cerrar_busqueda(&mut self, cx: &mut Context<Self>) {
        self.busqueda = None;
        cx.notify();
    }

    /// Recalcula las coincidencias; con `saltar`, lleva la vista a la más cercana al final.
    fn buscar(&mut self, saltar: bool) {
        let Some(b) = self.busqueda.as_mut() else { return };
        b.coincidencias = coincidencias(&self.term, &b.consulta);
        if saltar {
            b.actual = b.coincidencias.len().saturating_sub(1);
            self.ir_a_actual();
        } else {
            b.actual = b.actual.min(b.coincidencias.len().saturating_sub(1));
        }
    }

    /// Recalcula ya si toca; si no, deja un temporizador para cuando venza el intervalo.
    fn refrescar_busqueda(&mut self, cx: &mut Context<Self>) {
        if self.limitador.tomar(Instant::now(), INTERVALO_BUSQUEDA) {
            self.buscar(false);
        } else if self.limitador.sucia() && !self.refresco_pendiente {
            self.refresco_pendiente = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(INTERVALO_BUSQUEDA).await;
                let _ = this.update(cx, |p, cx| {
                    p.refresco_pendiente = false;
                    if p.busqueda.is_some() && p.limitador.tomar(Instant::now(), INTERVALO_BUSQUEDA) {
                        p.buscar(false);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    fn ir_a_actual(&mut self) {
        let Some(m) = self.busqueda.as_ref().and_then(|b| b.coincidencias.get(b.actual)) else { return };
        let inicio = *m.start();
        self.term.scroll_to_point(inicio);
    }

    /// Enter / Shift+Enter: siguiente (hacia abajo) o anterior (hacia arriba).
    fn mover_busqueda(&mut self, adelante: bool) {
        let Some(b) = self.busqueda.as_mut() else { return };
        let n = b.coincidencias.len();
        if n == 0 {
            return;
        }
        b.actual = if adelante { (b.actual + 1) % n } else { (b.actual + n - 1) % n };
        self.ir_a_actual();
    }

    /// Teclas con la búsqueda abierta. `true` = la búsqueda se las queda.
    fn tecla_busqueda(&mut self, k: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        let m = &k.modifiers;
        if m.control && m.shift {
            return false;
        }
        match k.key.as_str() {
            "escape" => self.cerrar_busqueda(cx),
            "enter" => {
                self.mover_busqueda(!m.shift);
                cx.notify();
            }
            "backspace" => {
                if let Some(b) = self.busqueda.as_mut() {
                    b.consulta.pop();
                }
                self.buscar(true);
                cx.notify();
            }
            // El texto llega por el manejador de entrada (`replace_text_in_range`).
            _ => return false,
        }
        true
    }

    fn tecla(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if let (Some(m), Some(id)) = (&self.medidor, self.id()) {
            m.borrow_mut().tecla(id);
        }
        // Al teclear desaparece la vista previa (la grande se cierra con Esc) y no vuelve hasta 300 ms después.
        self.ultima_tecla = Some(Instant::now());
        if self.visor.as_ref().is_some_and(|v| matches!(v.modo, Modo::Emergente(_))) {
            self.gen_hover += 1;
            self.cerrar_visor(Some(&mut *w), cx);
        }
        // AltGr y teclas muertas (espanol): el caracter llega como texto por el manejador de entrada.
        if e.prefer_character_input || k.modifiers.platform {
            return;
        }
        if self.visor.is_some() && k.key == "escape" {
            self.cerrar_visor(Some(w), cx);
            cx.stop_propagation();
            return;
        }
        if self.busqueda.is_some() && self.tecla_busqueda(k, cx) {
            cx.stop_propagation();
            return;
        }
        if k.modifiers.control && k.modifiers.shift && (k.key == "up" || k.key == "down") && !self.term.mode().contains(TermMode::ALT_SCREEN) {
            self.ir_a_bloque(k.key == "down");
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if k.modifiers.control && k.modifiers.shift && k.key == "f" {
            self.abrir_busqueda(cx);
            cx.stop_propagation();
            return;
        }
        if k.modifiers.control && k.modifiers.shift && k.key == "c" {
            self.copiar(cx);
            cx.stop_propagation();
            return;
        }
        if (k.modifiers.control && k.modifiers.shift && k.key == "v") || (k.modifiers.shift && k.key == "insert") {
            self.pegar(cx);
            cx.stop_propagation();
            return;
        }
        let app_cursor = self.term.mode().contains(TermMode::APP_CURSOR);
        if let Some(b) = tecla_a_bytes(&k.key, k.key_char.as_deref(), mods(&k.modifiers), app_cursor) {
            // Con la búsqueda abierta ninguna tecla de control llega al shell.
            if self.busqueda.is_none() {
                self.enviar(b);
            }
            cx.stop_propagation();
        }
    }

    /// Informa al programa de un evento de raton si lo pidio. `true` = consumido.
    fn informar_raton(&mut self, boton: u8, p: Point<Pixels>, m: &Modifiers, pulsado: bool, mov: bool) -> bool {
        let modo = *self.term.mode();
        if !modo.intersects(TermMode::MOUSE_MODE) {
            return false;
        }
        if mov && !(modo.contains(TermMode::MOUSE_MOTION) || (modo.contains(TermMode::MOUSE_DRAG) && self.boton.is_some())) {
            return false;
        }
        let Some(celda) = self.celda_en(p) else { return false };
        if mov && self.ultima_celda == Some(celda) {
            return true;
        }
        self.ultima_celda = Some(celda);
        let sgr = modo.contains(TermMode::SGR_MOUSE);
        if let Some(b) = raton_a_bytes(boton, celda.0, celda.1, pulsado, mov, sgr, mods(m)) {
            self.enviar_entrada(b);
        }
        true
    }

    fn boton_codigo(b: MouseButton) -> Option<u8> {
        match b {
            MouseButton::Left => Some(0),
            MouseButton::Middle => Some(1),
            MouseButton::Right => Some(2),
            _ => None,
        }
    }

    /// Con el programa pidiendo el ratón, el ratón es suyo salvo con Shift.
    fn selecciona(&self, m: &Modifiers) -> bool {
        m.shift || !self.term.mode().intersects(TermMode::MOUSE_MODE)
    }

    fn al_pulsar(&mut self, e: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        w.focus(&self.focus, cx);
        // Ctrl+clic sobre la ruta de una imagen: se abre grande sobre el panel; sobre una ruta de
        // código, en el editor.
        if e.button == MouseButton::Left && e.modifiers.control && !e.modifiers.shift && self.selecciona(&e.modifiers) {
            if let Some((_, r)) = self.ruta_bajo(e.position) {
                // Un enlace http(s) se abre en el navegador de Windows (validado y sin shell).
                if es_url(&r.ruta) {
                    self.cerrar_visor(Some(w), cx);
                    self.hover = None;
                    self.gen_hover += 1;
                    // Solo se abre lo que la regla estricta admite, y exactamente la cadena normalizada
                    // que enseña la tarjeta (a ShellExecuteW, sin shell).
                    match crate::externos::url_para_navegador(&r.ruta) {
                        Some(u) => cx.open_url(&u),
                        None => crate::ventana::registrar("enlace no est\u{e1}ndar: no se abre"),
                    }
                    cx.notify();
                    return;
                }
                if es_imagen(&r.ruta) {
                    self.abrir_grande(r.ruta, w, cx);
                    return;
                }
                if es_codigo(&r.ruta, r.linea) {
                    self.abrir_en_editor(r, w, cx);
                    return;
                }
            }
        }
        if self.selecciona(&e.modifiers) {
            match e.button {
                MouseButton::Left => {
                    if let Some(i) = self.cabecera_bajo(e.position).filter(|_| !e.modifiers.shift) {
                        if self.seleccionar_bloque(i) {
                            if self.ajustes.copiar_al_seleccionar {
                                self.copiar(cx);
                            }
                            cx.notify();
                            return;
                        }
                    }
                    if let Some((p, lado)) = self.punto_en(e.position) {
                        self.term.selection = Some(Selection::new(tipo_por_clics(e.click_count), p, lado));
                        self.seleccionando = true;
                        cx.notify();
                    }
                }
                MouseButton::Right => self.pegar(cx),
                _ => {}
            }
            return;
        }
        if let Some(b) = Self::boton_codigo(e.button) {
            self.boton = Some(b);
            self.informar_raton(b, e.position, &e.modifiers, true, false);
        }
    }

    fn al_soltar(&mut self, e: &MouseUpEvent, _w: &mut Window, cx: &mut Context<Self>) {
        if e.button == MouseButton::Left && self.seleccionando {
            self.seleccionando = false;
            if self.term.selection.as_ref().is_some_and(|s| s.is_empty()) {
                self.term.selection = None;
            } else if self.ajustes.copiar_al_seleccionar {
                self.copiar(cx);
            }
            cx.notify();
            return;
        }
        if e.button == MouseButton::Right && self.selecciona(&e.modifiers) && self.boton.is_none() {
            return;
        }
        if let Some(b) = Self::boton_codigo(e.button) {
            self.boton = None;
            self.informar_raton(b, e.position, &e.modifiers, false, false);
        }
    }

    fn al_mover(&mut self, e: &MouseMoveEvent, w: &mut Window, cx: &mut Context<Self>) {
        self.escala = w.scale_factor();
        self.reevaluar_hover(Some(e.position), e.modifiers.control, Some(&mut *w), cx);
        if self.seleccionando {
            if let Some((p, lado)) = self.punto_en(e.position) {
                if let Some(s) = self.term.selection.as_mut() {
                    s.update(p, lado);
                }
                cx.notify();
            }
            return;
        }
        let b = self.boton.unwrap_or(3);
        self.informar_raton(b, e.position, &e.modifiers, true, true);
    }

    fn rueda(&mut self, e: &ScrollEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(g) = self.geom.as_ref() else { return };
        let alto = g.alto_celda;
        self.acum_rueda += e.delta.pixel_delta(alto).y / alto;
        let lineas = self.acum_rueda.trunc() as i32;
        if lineas == 0 {
            return;
        }
        self.acum_rueda -= lineas as f32;
        self.reevaluar_hover(self.ultimo_raton, self.ctrl_pulsado, Some(w), cx);
        let modo = *self.term.mode();
        if modo.intersects(TermMode::MOUSE_MODE) {
            let boton = if lineas > 0 { 64 } else { 65 };
            for _ in 0..lineas.abs() {
                self.informar_raton(boton, e.position, &e.modifiers, true, false);
            }
        } else if modo.contains(TermMode::ALT_SCREEN) && modo.contains(TermMode::ALTERNATE_SCROLL) {
            let flecha = if lineas > 0 { "up" } else { "down" };
            let b = tecla_a_bytes(flecha, None, Mods::default(), modo.contains(TermMode::APP_CURSOR)).unwrap_or_default();
            for _ in 0..lineas.abs() {
                self.enviar(b.clone());
            }
        } else {
            self.term.scroll_display(Scroll::Delta(lineas));
            cx.notify();
        }
    }
}

/// Cuadro de búsqueda: barra pequeña arriba a la derecha del panel.
fn barra_busqueda(b: &Busqueda) -> gpui::AnyElement {
    let n = b.coincidencias.len();
    let cuenta = if b.consulta.is_empty() {
        String::new()
    } else if n == 0 {
        "sin coincidencias".to_string()
    } else {
        format!("{}/{}", b.actual + 1, n)
    };
    let texto = if b.consulta.is_empty() {
        div().text_color(rgb(tema::p().texto_3)).child("Buscar en el historial")
    } else {
        div().text_color(rgb(tema::p().texto_ui)).child(SharedString::from(b.consulta.clone()))
    };
    div()
        .absolute()
        .top(px(tema::CABECERA_PANEL + 8.))
        .right(px(14.))
        .min_w(px(260.))
        .h(px(30.))
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(12.))
        .rounded(px(8.))
        .bg(rgb(tema::p().superficie_2))
        .border_1()
        .border_color(rgb(tema::p().borde_fuerte))
        .font_family(tema::FUENTE_UI)
        .text_size(px(12.))
        .child(div().flex_1().flex().items_center().child(texto).child(div().w(px(1.)).h(px(14.)).ml(px(1.)).bg(rgb(tema::p().acento))))
        .child(div().flex_none().text_color(rgb(tema::p().texto_3)).child(SharedString::from(cuenta)))
        .child(div().flex_none().font_family(tema::FUENTE_TERM).text_size(px(11.)).text_color(rgb(tema::p().texto_3)).child("Esc"))
        .into_any_element()
}

impl Focusable for Panel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Panel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _m = crate::perfil::medir("panel.render");
        let enfocado = self.focus.is_focused(w);
        let titulo = self.titulo();
        let cerrar = cx.listener(|p: &mut Panel, _: &MouseDownEvent, w, cx| {
            p.cerrar_visor(Some(w), cx);
            cx.stop_propagation();
        });
        let visor = match (&self.visor, self.tam_panel()) {
            (Some(v), Some(t)) => vista::dibujar(v, t, cerrar),
            _ => None,
        };
        div()
            .id("panel")
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .when(!crate::perfil::ocultar("panel_bg"), |d| d.bg(rgb(tema::p().fondo_term)))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::tecla))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::al_pulsar))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::al_pulsar))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::al_pulsar))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::al_soltar))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::al_soltar))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::al_soltar))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::al_soltar))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(Self::al_soltar))
            .on_mouse_up_out(MouseButton::Right, cx.listener(Self::al_soltar))
            .on_mouse_move(cx.listener(Self::al_mover))
            .on_scroll(cx.listener(Self::rueda))
            .on_modifiers_changed(cx.listener(Self::al_modificadores))
            .on_hover(cx.listener(Self::al_salir_el_raton))
            .on_drop(cx.listener(Self::al_soltar_archivos))
            // Cabecera de 30 px con el titulo y un filete inferior de 1 px.
            .child(
                div()
                    .h(px(tema::CABECERA_PANEL))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px(px(14.))
                    .border_b_1()
                    .border_color(rgb(tema::p().borde))
                    .font_family(tema::FUENTE_UI)
                    .text_size(px(12.))
                    .text_color(rgb(if enfocado { tema::p().texto_2 } else { tema::p().texto_3 }))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(SharedString::from(titulo)),
            )
            // Terminal con el relleno del diseño; sin foco baja al 78 % de opacidad.
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px(px(tema::RELLENO_H))
                    .py(px(tema::RELLENO_V))
                    .overflow_hidden()
                    .when(!enfocado && !crate::perfil::ocultar("opacidad"), |d| d.opacity(tema::OPACIDAD_SIN_FOCO))
                    .children((!crate::perfil::ocultar("rejilla")).then(|| Rejilla { panel: cx.entity() })),
            )
            .children(self.busqueda.as_ref().map(barra_busqueda))
            .children(visor)
            // Realce de 1 px del panel con foco (inset del acento suave).
            .when(enfocado && !crate::perfil::ocultar("realce"), |d| {
                d.child(div().absolute().top_0().left_0().size_full().border_1().border_color(rgba(tema::p().acento_suave())))
            })
    }
}

/// Texto compuesto: teclas muertas, IME y caracteres normales (WM_CHAR) llegan por aqui.
impl EntityInputHandler for Panel {
    fn text_for_range(
        &mut self,
        _r: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        *actual = Some(0..0);
        Some(String::new())
    }

    fn selected_text_range(&mut self, _ignorar: bool, _w: &mut Window, _cx: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }

    fn marked_text_range(&self, _w: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.marcado.as_ref().map(|t| 0..t.encode_utf16().count())
    }

    fn unmark_text(&mut self, _w: &mut Window, cx: &mut Context<Self>) {
        self.marcado = None;
        cx.notify();
    }

    fn replace_text_in_range(&mut self, _r: Option<Range<usize>>, texto: &str, _w: &mut Window, cx: &mut Context<Self>) {
        self.marcado = None;
        if let Some(b) = self.busqueda.as_mut() {
            b.consulta.push_str(texto);
            self.buscar(true);
        } else if !texto.is_empty() {
            self.enviar(texto.as_bytes().to_vec());
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _r: Option<Range<usize>>,
        texto: &str,
        _sel: Option<Range<usize>>,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marcado = if texto.is_empty() { None } else { Some(texto.to_string()) };
        cx.notify();
    }

    fn bounds_for_range(&mut self, _r: Range<usize>, _b: Bounds<Pixels>, _w: &mut Window, _cx: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        // Ventana de candidatos del IME junto al cursor.
        self.geom.as_ref().map(|g| Bounds::new(g.cursor, size(g.ancho_celda, g.alto_celda)))
    }

    fn character_index_for_point(&mut self, _p: Point<Pixels>, _w: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        None
    }
}

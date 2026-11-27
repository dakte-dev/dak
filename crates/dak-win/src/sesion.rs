//! Lógica pura de la sesión con `dakd`: cuándo abrir o adoptar un panel, y qué muestra la vista.

use dak_trama::{PanelVivo, PedidoAbrir, Tamano, Tipo, Trama};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Texto del botón de la pantalla de error.
pub const BOTON_REINTENTAR: &str = "Reintentar";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pantalla {
    Terminal,
    Error(String),
}

/// Lo que dibuja la ventana: la terminal o, si el puente falla o termina, el mensaje y el botón.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vista {
    pub pantalla: Pantalla,
    /// Aviso temporal (mensaje del demonio, como un fallo al abrir un proyecto); no cambia la pantalla.
    pub aviso: Option<String>,
    /// El demonio se está relevando por una versión nueva (o la conexión cayó y se reintenta): se enseña una franja
    /// discreta en vez de la pantalla de error.
    pub actualizando: bool,
}

/// Texto de la franja que se enseña durante el relevo del demonio.
pub const TEXTO_ACTUALIZANDO: &str = "actualizando Dak…";

/// Secuencia que se da a la terminal de cada panel al reconectar tras un relevo, antes de que llegue el redibujado
/// (el anillo entero de cada panel): `ESC c` (RIS) la deja como nueva, sin pantalla ni historial, para que lo que
/// ya tenía no se sume a lo que se vuelve a enviar.
pub const REINICIO_TERMINAL: &[u8] = b"\x1bc";

impl Vista {
    pub fn nueva() -> Self {
        Vista { pantalla: Pantalla::Terminal, aviso: None, actualizando: false }
    }

    /// Trama `Relevo` del demonio: carga vacía = «vuelvo en un momento»; `RELEVO_CANCELADO` = no se pudo, sigue como estaba.
    pub fn al_relevo(&mut self, carga: &[u8]) {
        self.actualizando = carga != dak_trama::RELEVO_CANCELADO;
    }

    /// La conexión se cortó y se reintenta sola.
    pub fn reconectando(&mut self) {
        self.actualizando = true;
        self.pantalla = Pantalla::Terminal;
    }

    /// Llegaron tramas del demonio nuevo.
    pub fn reconectada(&mut self) {
        self.actualizando = false;
    }

    /// La franja que se dibuja, si toca.
    pub fn franja(&self) -> Option<&'static str> {
        self.actualizando.then_some(TEXTO_ACTUALIZANDO)
    }

    /// El puente falló o terminó (`Evento::Fin`): se muestra su mensaje.
    pub fn fin(&mut self, texto: &str) {
        self.actualizando = false;
        self.pantalla = Pantalla::Error(texto.to_string());
    }

    /// Mensaje de texto del demonio (`Datos` del panel 0): un aviso, nunca la pantalla de error.
    pub fn mensaje_demonio(&mut self, texto: &str) {
        self.aviso = Some(texto.to_string());
    }

    pub fn descartar_aviso(&mut self) {
        self.aviso = None;
    }

    pub fn reintentar(&mut self) {
        self.actualizando = false;
        self.pantalla = Pantalla::Terminal;
    }

    /// Textos que se dibujan en la ventana, en orden. Con la terminal visible no hay ninguno.
    pub fn textos(&self) -> Vec<String> {
        match &self.pantalla {
            Pantalla::Terminal => Vec::new(),
            Pantalla::Error(t) => vec![t.clone(), BOTON_REINTENTAR.to_string()],
        }
    }
}

/// Orden que la sesión pide enviar al demonio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Orden {
    Abrir(Tamano),
    /// Abrir un proyecto (slug, título, uuid de la conversación que se retoma): el demonio arma el cwd y el comando.
    AbrirProyecto(Tamano, String, String, Option<String>),
    Tamano(u32, Tamano),
}

impl Orden {
    /// Las órdenes de abrir se contestan con un eco `Abrir` que trae el id asignado.
    pub fn espera_eco(&self) -> bool {
        matches!(self, Orden::Abrir(_) | Orden::AbrirProyecto(..))
    }

    pub fn a_trama(&self) -> Trama {
        self.a_trama_con(None)
    }

    /// Con `solicitud`, el demonio la devuelve en su respuesta (ver `PedidoAbrir.solicitud`).
    pub fn a_trama_con(&self, solicitud: Option<u32>) -> Trama {
        match self {
            Orden::Abrir(tam) => {
                // `~`: el demonio lo expande con su HOME (pestana nueva en el directorio personal).
                let pedido = PedidoAbrir { tam: *tam, cwd: Some("~".to_string()), argv: None, titulo: None, proyecto: None, solicitud, retomar: None };
                // Serializar un struct sin mapas ni claves raras no falla.
                Trama { tipo: Tipo::Abrir, panel: 0, carga: serde_json::to_vec(&pedido).unwrap_or_default() }
            }
            Orden::AbrirProyecto(tam, slug, titulo, retomar) => {
                let pedido = PedidoAbrir { tam: *tam, cwd: None, argv: None, titulo: Some(titulo.clone()), proyecto: Some(slug.clone()), solicitud, retomar: retomar.clone() };
                Trama { tipo: Tipo::Abrir, panel: 0, carga: serde_json::to_vec(&pedido).unwrap_or_default() }
            }
            Orden::Tamano(id, tam) => Trama { tipo: Tipo::Tamano, panel: *id, carga: tam.a_bytes().to_vec() },
        }
    }
}

/// Pedidos de abrir en vuelo, emparejados por número de solicitud (no por orden de llegada).
#[derive(Debug)]
pub struct Solicitudes<T> {
    siguiente: u32,
    pendientes: std::collections::HashMap<u32, T>,
}

impl<T> Default for Solicitudes<T> {
    fn default() -> Self {
        Solicitudes { siguiente: 1, pendientes: Default::default() }
    }
}

impl<T> Solicitudes<T> {
    /// Anota un pedido y devuelve su número.
    pub fn nueva(&mut self, dueno: T) -> u32 {
        let n = self.siguiente;
        self.siguiente += 1;
        self.pendientes.insert(n, dueno);
        n
    }

    /// Quita y devuelve el dueño de la solicitud (éxito o fallo del demonio).
    pub fn resolver(&mut self, solicitud: Option<u32>) -> Option<T> {
        self.pendientes.remove(&solicitud?)
    }

    pub fn limpiar(&mut self) {
        self.pendientes.clear();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fase {
    AbrirCuandoHayTam,
    Abriendo,
    Activo(u32),
}

/// Máquina de estados de un panel de la ventana: abrirse en el demonio o adoptar uno vivo.
#[derive(Debug)]
pub struct Sesion {
    fase: Fase,
    tam: Option<Tamano>,
    enviado: Option<Tamano>,
    /// (slug, título, uuid a retomar) si el panel se abre como un proyecto.
    proyecto: Option<(String, String, Option<String>)>,
}

impl Sesion {
    /// Panel nuevo: pide `Abrir` en cuanto se conozca el tamano de su rejilla.
    pub fn abrir_nuevo() -> Self {
        Sesion { fase: Fase::AbrirCuandoHayTam, tam: None, enviado: None, proyecto: None }
    }

    /// Panel nuevo que abre un proyecto (`PedidoAbrir.proyecto`) en cuanto se conozca el tamaño.
    pub fn abrir_proyecto(slug: &str, titulo: &str) -> Self {
        Sesion { proyecto: Some((slug.to_string(), titulo.to_string(), None)), ..Sesion::abrir_nuevo() }
    }

    /// Como `abrir_proyecto`, retomando la conversación `id` (uuid).
    pub fn abrir_proyecto_retomando(slug: &str, titulo: &str, id: &str) -> Self {
        Sesion { proyecto: Some((slug.to_string(), titulo.to_string(), Some(id.to_string()))), ..Sesion::abrir_nuevo() }
    }

    /// Panel que ya vive en el demonio (reenganche): le manda el tamano para que se redibuje.
    pub fn adoptar(id: u32) -> Self {
        Sesion { fase: Fase::Activo(id), tam: None, enviado: None, proyecto: None }
    }

    pub fn id(&self) -> Option<u32> {
        match self.fase {
            Fase::Activo(id) => Some(id),
            _ => None,
        }
    }

    /// Envía el tamaño al panel `id` si el demonio aún no conoce el actual.
    fn enviar_tam(&mut self, id: u32) -> Option<Orden> {
        let t = self.tam.filter(|t| Some(*t) != self.enviado)?;
        self.enviado = Some(t);
        Some(Orden::Tamano(id, t))
    }

    /// El tamaño en celdas lleva estable el tiempo necesario.
    pub fn tam(&mut self, t: Tamano) -> Option<Orden> {
        self.tam = Some(t);
        match self.fase {
            Fase::Abriendo => None,
            Fase::AbrirCuandoHayTam => {
                self.fase = Fase::Abriendo;
                self.enviado = Some(t);
                Some(match self.proyecto.clone() {
                    Some((slug, titulo, retomar)) => Orden::AbrirProyecto(t, slug, titulo, retomar),
                    None => Orden::Abrir(t),
                })
            }
            Fase::Activo(id) => self.enviar_tam(id),
        }
    }

    /// Eco de `Abrir` con el id asignado. Si el tamaño cambió mientras tanto, se envía ahora.
    pub fn abrir_eco(&mut self, id: u32) -> Option<Orden> {
        if self.fase != Fase::Abriendo {
            return None;
        }
        self.fase = Fase::Activo(id);
        self.enviar_tam(id)
    }
}

/// Salida del programa recibida antes de conocer el tamaño de la rejilla (por ejemplo, el búfer
/// que el demonio reenvía al reenganchar). Procesarla en la rejilla provisional de 80x24 la
/// desordenaría; se retiene hasta que el tamaño se aplique.
#[derive(Debug, Default)]
pub struct Retencion {
    retenido: Vec<u8>,
    liberada: bool,
}

impl Retencion {
    /// Entrega lo que hay que procesar ahora: nada mientras se retiene, los bytes tal cual después.
    pub fn pasar(&mut self, bytes: &[u8]) -> Vec<u8> {
        if self.liberada {
            bytes.to_vec()
        } else {
            self.retenido.extend_from_slice(bytes);
            Vec::new()
        }
    }

    /// Fin de la retención: devuelve lo retenido, en orden.
    pub fn liberar(&mut self) -> Vec<u8> {
        self.liberada = true;
        std::mem::take(&mut self.retenido)
    }
}

/// Una pestaña que se crea al recibir la `Lista` del demonio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PestanaReenganche {
    pub panel: u32,
    pub titulo: Option<String>,
    /// El proceso ya terminó: la pestaña muestra su búfer y su `Salida`; al cerrarla se manda `Cerrar`.
    pub muerto: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanReenganche {
    pub pestanas: Vec<PestanaReenganche>,
    /// Sin ningún panel en el demonio: la ventana abre una pestaña nueva.
    pub pestana_nueva: bool,
}

/// Qué pestañas crear al recibir la `Lista`: una por panel, vivo o muerto, en el orden de la lista.
pub fn plan_reenganche(lista: &[PanelVivo]) -> PlanReenganche {
    let pestanas: Vec<PestanaReenganche> =
        lista.iter().map(|p| PestanaReenganche { panel: p.panel, titulo: p.titulo.clone(), muerto: !p.vivo }).collect();
    PlanReenganche { pestana_nueva: pestanas.is_empty(), pestanas }
}

/// Cuánto se guardan los datos de un panel desconocido esperando su eco de `Abrir`, y cuántos bytes.
pub const CADUCIDAD_HUERFANAS: Duration = Duration::from_secs(2);
pub const TOPE_HUERFANAS: usize = 64 * 1024;

/// Lo que llegó de un panel cuyo eco de `Abrir` aún no se ha visto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pendiente {
    Datos(Vec<u8>),
    Salida(Option<i32>),
}

impl Pendiente {
    fn bytes(&self) -> usize {
        match self {
            Pendiente::Datos(d) => d.len(),
            Pendiente::Salida(_) => 0,
        }
    }
}

/// Defensa contra un eco de `Abrir` que llegue después de los datos del panel: se guardan un rato
/// corto (2 s o 64 KB) y se aplican si llega el eco. Lo que caduca o no cabe se descarta; quien
/// llama devuelve al demonio el crédito de esos bytes (`(panel, bytes)`).
#[derive(Debug, Default)]
pub struct Huerfanas {
    cola: VecDeque<(Instant, u32, Pendiente)>,
    bytes: usize,
}

impl Huerfanas {
    /// Descarta lo vencido y, si se pasa del tope, lo más antiguo.
    fn recortar(&mut self, ahora: Instant) -> Vec<(u32, usize)> {
        let mut descartado = Vec::new();
        while let Some((t, _, _)) = self.cola.front() {
            if ahora.saturating_duration_since(*t) >= CADUCIDAD_HUERFANAS {
                self.quitar_primero(&mut descartado);
            } else {
                break;
            }
        }
        while self.bytes > TOPE_HUERFANAS {
            self.quitar_primero(&mut descartado);
        }
        descartado
    }

    fn quitar_primero(&mut self, descartado: &mut Vec<(u32, usize)>) {
        if let Some((_, panel, p)) = self.cola.pop_front() {
            self.bytes -= p.bytes();
            if p.bytes() > 0 {
                descartado.push((panel, p.bytes()));
            }
        }
    }

    pub fn guardar(&mut self, ahora: Instant, panel: u32, p: Pendiente) -> Vec<(u32, usize)> {
        self.bytes += p.bytes();
        self.cola.push_back((ahora, panel, p));
        self.recortar(ahora)
    }

    /// Descarta lo caducado y lo devuelve para dar el crédito.
    pub fn purgar(&mut self, ahora: Instant) -> Vec<(u32, usize)> {
        self.recortar(ahora)
    }

    /// Llegó el eco de `panel`: lo guardado para él, en orden, más lo que caducó (para devolver crédito).
    pub fn tomar(&mut self, ahora: Instant, panel: u32) -> (Vec<Pendiente>, Vec<(u32, usize)>) {
        let descartado = self.recortar(ahora);
        let mut suyos = Vec::new();
        let mut resto = VecDeque::new();
        for (t, p, item) in self.cola.drain(..) {
            if p == panel {
                self.bytes -= item.bytes();
                suyos.push(item);
            } else {
                resto.push_back((t, p, item));
            }
        }
        self.cola = resto;
        (suyos, descartado)
    }

    pub fn vacia(&self) -> bool {
        self.cola.is_empty()
    }
}

/// Contador de conexiones: tras «Reintentar» los eventos de una conexión anterior (por ejemplo un
/// `Fin` tardío) no deben llegar a la nueva.
#[derive(Debug, Default)]
pub struct Generacion {
    actual: u64,
}

impl Generacion {
    /// Empieza una conexión nueva y devuelve su número.
    pub fn nueva(&mut self) -> u64 {
        self.actual += 1;
        self.actual
    }

    /// `true` si `g` es la conexión actual.
    pub fn vigente(&self, g: u64) -> bool {
        g == self.actual
    }
}

/// ¿Un evento de `dakd` cambia algo que se ve? `panel_visible`: `Some(visible)` si el evento es
/// de un panel de esta ventana, `None` si es de un panel que no se conoce. La salida de las
/// pestañas ocultas no repinta; el `Estado` solo si cambió respecto al anterior. `titulo_cambio`: el evento
/// cambió el título del panel (se ve en su pestaña).
pub fn afecta_a_lo_visible(tipo: Tipo, panel: u32, panel_visible: Option<bool>, estado_cambio: bool, titulo_cambio: bool) -> bool {
    match tipo {
        Tipo::Estado => estado_cambio,
        // Los datos de un panel los repinta el propio panel (con el ritmo de `ritmo`), no la ventana entera.
        Tipo::Datos if panel != 0 => titulo_cambio,
        Tipo::Salida if panel != 0 => titulo_cambio || panel_visible == Some(true),
        Tipo::Cerrar => false,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Tamano = Tamano { cols: 100, filas: 30 };
    const B: Tamano = Tamano { cols: 120, filas: 40 };

    #[test]
    fn error_de_puente_visible() {
        let mut v = Vista::nueva();
        assert!(!v.textos().iter().any(|t| t == BOTON_REINTENTAR));
        v.fin("dakd no arrancó: no abrió el socket");
        let t = v.textos();
        assert!(t.iter().any(|x| x.contains("dakd no arrancó: no abrió el socket")), "{t:?}");
        assert!(t.iter().any(|x| x == BOTON_REINTENTAR), "{t:?}");
        // Reintentar quita el error y el botón.
        v.reintentar();
        assert_eq!(v.pantalla, Pantalla::Terminal);
        assert!(v.textos().is_empty());
    }

    #[test]
    fn un_panel_nuevo_se_abre_con_el_tamano_medido() {
        let mut s = Sesion::abrir_nuevo();
        assert_eq!(s.id(), None);
        assert_eq!(s.tam(A), Some(Orden::Abrir(A)));
        assert_eq!(s.id(), None);
        assert_eq!(s.abrir_eco(7), None);
        assert_eq!(s.id(), Some(7));
        // Un segundo aviso del mismo tamano no vuelve a abrir.
        assert_eq!(s.tam(A), None);
    }

    #[test]
    fn un_panel_adoptado_envia_el_tamano_para_redibujar() {
        let mut s = Sesion::adoptar(5);
        assert_eq!(s.id(), Some(5));
        assert_eq!(s.tam(B), Some(Orden::Tamano(5, B)));
        assert_eq!(s.tam(B), None);
    }

    #[test]
    fn el_tamano_que_cambia_mientras_se_abre_se_envia_tras_el_eco() {
        let mut s = Sesion::abrir_nuevo();
        assert_eq!(s.tam(A), Some(Orden::Abrir(A)));
        assert_eq!(s.tam(B), None, "el panel aun no tiene id");
        assert_eq!(s.abrir_eco(9), Some(Orden::Tamano(9, B)));
        // Y ya activo, un tamano repetido no se reenvia; uno nuevo si.
        assert_eq!(s.tam(B), None);
        assert_eq!(s.tam(A), Some(Orden::Tamano(9, A)));
    }

    #[test]
    fn el_eco_de_abrir_solo_vale_para_quien_esta_abriendo() {
        let mut s = Sesion::adoptar(1);
        assert_eq!(s.abrir_eco(2), None);
        assert_eq!(s.id(), Some(1));
        let mut s = Sesion::abrir_nuevo();
        assert_eq!(s.abrir_eco(2), None, "aun no habia pedido abrir");
        assert_eq!(s.id(), None);
    }

    #[test]
    fn un_panel_de_proyecto_pide_abrir_con_la_proyecto() {
        let mut s = Sesion::abrir_proyecto("granito", "Granito");
        let o = s.tam(A).unwrap();
        assert_eq!(o, Orden::AbrirProyecto(A, "granito".into(), "Granito".into(), None));
        let t = o.a_trama();
        assert_eq!(t.tipo, Tipo::Abrir);
        let p: PedidoAbrir = serde_json::from_slice(&t.carga).unwrap();
        assert_eq!((p.tam, p.proyecto.as_deref(), p.titulo.as_deref()), (A, Some("granito"), Some("Granito")));
        // El demonio resuelve cwd y argv: la ventana no los manda.
        assert_eq!((p.cwd, p.argv), (None, None));
        // Después se comporta como cualquier panel nuevo.
        assert_eq!(s.abrir_eco(7), None);
        assert_eq!(s.id(), Some(7));
    }

    #[test]
    fn un_panel_que_retoma_manda_el_uuid() {
        let id = "0b9f3c0e-1111-4222-8333-444455556666";
        let mut s = Sesion::abrir_proyecto_retomando("granito", "Granito", id);
        let o = s.tam(A).unwrap();
        assert_eq!(o, Orden::AbrirProyecto(A, "granito".into(), "Granito".into(), Some(id.into())));
        let p: PedidoAbrir = serde_json::from_slice(&o.a_trama().carga).unwrap();
        assert_eq!((p.proyecto.as_deref(), p.retomar.as_deref()), (Some("granito"), Some(id)));
        // Abrir un proyecto sin retomar no manda nada de eso.
        let p: PedidoAbrir = serde_json::from_slice(&Sesion::abrir_proyecto("granito", "Granito").tam(A).unwrap().a_trama().carga).unwrap();
        assert_eq!(p.retomar, None);
    }

    #[test]
    fn toda_orden_de_abrir_espera_su_eco() {
        // Si una orden de abrir no se anota como pendiente, el eco no encuentra dueño y el panel
        // recién creado en el demonio se cierra.
        assert!(Orden::Abrir(A).espera_eco());
        assert!(Orden::AbrirProyecto(A, "granito".into(), "Granito".into(), None).espera_eco());
        assert!(!Orden::Tamano(1, A).espera_eco());
    }

    #[test]
    fn mensaje_panel0_es_aviso_no_error() {
        let mut v = Vista::nueva();
        v.mensaje_demonio("dakd: el proyecto 'nada' no existe");
        assert_eq!(v.pantalla, Pantalla::Terminal, "no es pantalla de error");
        assert_eq!(v.aviso.as_deref(), Some("dakd: el proyecto 'nada' no existe"));
        v.descartar_aviso();
        assert_eq!(v.aviso, None);
        // La pantalla de error queda para los fallos del puente.
        v.fin("el puente terminó");
        assert!(matches!(v.pantalla, Pantalla::Error(_)));
    }

    #[test]
    fn abrir_fallido_no_roba_el_siguiente_eco() {
        let mut s: Solicitudes<&str> = Solicitudes::default();
        let a = s.nueva("a");
        let b = s.nueva("b");
        assert_ne!(a, b);
        // La solicitud `a` falla (llega su error); el eco del siguiente es de `b`, no de `a`.
        assert_eq!(s.resolver(Some(a)), Some("a"));
        assert_eq!(s.resolver(Some(b)), Some("b"));
        // Un eco repetido o sin solicitud no encuentra dueño.
        assert_eq!(s.resolver(Some(b)), None);
        assert_eq!(s.resolver(None), None);
    }

    #[test]
    fn la_solicitud_viaja_en_el_pedido_de_abrir() {
        let t = Orden::Abrir(A).a_trama_con(Some(3));
        assert_eq!(serde_json::from_slice::<PedidoAbrir>(&t.carga).unwrap().solicitud, Some(3));
        let t = Orden::AbrirProyecto(A, "granito".into(), "Granito".into(), None).a_trama_con(Some(4));
        assert_eq!(serde_json::from_slice::<PedidoAbrir>(&t.carga).unwrap().solicitud, Some(4));
    }

    #[test]
    fn las_ordenes_se_codifican_como_tramas() {
        let t = Orden::Tamano(4, B).a_trama();
        assert_eq!((t.tipo, t.panel, Tamano::de_bytes(&t.carga)), (Tipo::Tamano, 4, Some(B)));
        let t = Orden::Abrir(A).a_trama();
        assert_eq!(t.tipo, Tipo::Abrir);
        let p: PedidoAbrir = serde_json::from_slice(&t.carga).unwrap();
        assert_eq!(p.tam, A);
    }

    #[test]
    fn la_salida_anterior_al_tamano_se_retiene_y_se_libera_en_orden() {
        let mut r = Retencion::default();
        assert!(r.pasar(b"uno ").is_empty());
        assert!(r.pasar(b"dos").is_empty());
        assert_eq!(r.liberar(), b"uno dos");
        // Ya liberada: pasa directa y no queda nada retenido.
        assert_eq!(r.pasar(b"tres"), b"tres");
        assert!(r.liberar().is_empty());
    }

    #[test]
    fn panel_oculto_devuelve_credito() {
        // Reenganche en una pestana oculta: la salida llega antes de medir y se retiene...
        let mut r = Retencion::default();
        let mut recibido = 0;
        for trozo in [&b"seq 1\r\n"[..], &b"2\r\n3\r\n"[..]] {
            recibido += trozo.len();
            assert!(r.pasar(trozo).is_empty());
        }
        // ...y al tomar el ultimo tamano conocido (`arrancar_oculto`) se libera todo: eso es
        // lo que se procesa y lo que se devuelve como credito, ni un byte menos.
        let liberado = r.liberar();
        assert_eq!(liberado.len(), recibido);
        // Despues el panel oculto sigue procesando (y devolviendo credito) sin retener.
        assert_eq!(r.pasar(b"4\r\n").len(), 3);
        // El tamano que usa es el de la zona visible; lo adopta como primer tamano y se envia al demonio.
        let mut s = Sesion::adoptar(5);
        assert_eq!(s.tam(A), Some(Orden::Tamano(5, A)));
    }

    #[test]
    fn eventos_de_conexion_vieja_se_descartan() {
        let mut g = Generacion::default();
        let vieja = g.nueva();
        assert!(g.vigente(vieja));
        let nueva = g.nueva();
        assert_ne!(vieja, nueva);
        assert!(!g.vigente(vieja), "un Fin tardío de la conexión vieja no debe afectar a la nueva");
        assert!(g.vigente(nueva));
    }

    #[test]
    fn la_salida_de_un_panel_no_repinta_la_ventana_entera() {
        // Los datos de un panel los repinta el propio panel (con su ritmo): la raíz solo repinta si cambió su título
        // (sale en la pestaña), si el proceso terminó estando visible, o con lo que no es de un panel.
        assert!(!afecta_a_lo_visible(Tipo::Datos, 4, Some(true), false, false));
        assert!(afecta_a_lo_visible(Tipo::Datos, 4, Some(true), false, true), "título nuevo en la pestaña");
        assert!(!afecta_a_lo_visible(Tipo::Datos, 4, Some(false), false, false));
        assert!(!afecta_a_lo_visible(Tipo::Datos, 4, None, false, false));
        assert!(afecta_a_lo_visible(Tipo::Salida, 4, Some(true), false, false));
        assert!(!afecta_a_lo_visible(Tipo::Salida, 4, Some(false), false, false));
        // Mensaje del demonio (panel 0), Lista y Abrir: siempre.
        assert!(afecta_a_lo_visible(Tipo::Datos, 0, None, false, false));
        assert!(afecta_a_lo_visible(Tipo::Lista, 0, None, false, false));
        assert!(afecta_a_lo_visible(Tipo::Abrir, 3, None, false, false));
        // Estado: solo si cambió.
        assert!(afecta_a_lo_visible(Tipo::Estado, 0, None, true, false));
        assert!(!afecta_a_lo_visible(Tipo::Estado, 0, None, false, false));
    }

    fn pv(panel: u32, vivo: bool) -> dak_trama::PanelVivo {
        dak_trama::PanelVivo { panel, titulo: Some(format!("t{panel}")), cwd: String::new(), vivo }
    }

    #[test]
    fn muerto_se_muestra_al_reenganchar() {
        // Un muerto tiene su pestaña (con su búfer y su `Salida`); al cerrarla se le manda `Cerrar`.
        let plan = plan_reenganche(&[pv(1, true), pv(2, false), pv(3, true)]);
        assert_eq!(plan.pestanas.iter().map(|p| p.panel).collect::<Vec<_>>(), vec![1, 2, 3]);
        assert_eq!(plan.pestanas.iter().map(|p| p.muerto).collect::<Vec<_>>(), vec![false, true, false]);
        assert_eq!(plan.pestanas[1].titulo.as_deref(), Some("t2"));
        assert!(!plan.pestana_nueva);
        // Solo muertos: se muestran, y no se añade una pestaña nueva a escondidas.
        let plan = plan_reenganche(&[pv(4, false)]);
        assert_eq!(plan.pestanas.len(), 1);
        assert!(!plan.pestana_nueva);
        // Sin paneles: pestaña nueva.
        let plan = plan_reenganche(&[]);
        assert!(plan.pestanas.is_empty() && plan.pestana_nueva);
    }

    #[test]
    fn huerfanas_se_aplican_al_llegar_el_eco() {
        let t0 = Instant::now();
        let mut h = Huerfanas::default();
        assert!(h.guardar(t0, 5, Pendiente::Datos(b"ho".to_vec())).is_empty());
        assert!(h.guardar(t0, 6, Pendiente::Datos(b"otro".to_vec())).is_empty());
        assert!(h.guardar(t0, 5, Pendiente::Datos(b"la".to_vec())).is_empty());
        assert!(h.guardar(t0, 5, Pendiente::Salida(Some(0))).is_empty());
        let (aplicar, descartado) = h.tomar(t0 + Duration::from_millis(500), 5);
        assert!(descartado.is_empty());
        assert_eq!(aplicar, vec![Pendiente::Datos(b"ho".to_vec()), Pendiente::Datos(b"la".to_vec()), Pendiente::Salida(Some(0))]);
        // Lo del panel 6 sigue esperando su eco.
        let (aplicar, _) = h.tomar(t0 + Duration::from_millis(600), 6);
        assert_eq!(aplicar, vec![Pendiente::Datos(b"otro".to_vec())]);
        assert!(h.tomar(t0, 5).0.is_empty());
    }

    #[test]
    fn huerfanas_caducan_a_los_2_s_y_devuelven_credito() {
        let t0 = Instant::now();
        let mut h = Huerfanas::default();
        h.guardar(t0, 5, Pendiente::Datos(vec![0; 100]));
        // A los 2 s ya no se aplica: se descarta y se informa para devolver el crédito.
        let (aplicar, descartado) = h.tomar(t0 + Duration::from_millis(2100), 5);
        assert!(aplicar.is_empty());
        assert_eq!(descartado, vec![(5, 100)]);
        // Un `guardar` posterior también purga lo vencido.
        h.guardar(t0, 7, Pendiente::Datos(vec![0; 10]));
        let d = h.guardar(t0 + Duration::from_secs(3), 8, Pendiente::Datos(vec![0; 1]));
        assert_eq!(d, vec![(7, 10)]);
        assert_eq!(h.purgar(t0 + Duration::from_secs(6)), vec![(8, 1)]);
    }

    #[test]
    fn huerfanas_tienen_tope_de_64_kb() {
        let t0 = Instant::now();
        let mut h = Huerfanas::default();
        assert!(h.guardar(t0, 5, Pendiente::Datos(vec![1; 40 * 1024])).is_empty());
        // Al pasar de 64 KB se descarta lo más antiguo.
        let d = h.guardar(t0, 6, Pendiente::Datos(vec![2; 40 * 1024]));
        assert_eq!(d, vec![(5, 40 * 1024)]);
        assert!(h.tomar(t0, 5).0.is_empty());
        assert_eq!(h.tomar(t0, 6).0.len(), 1);
    }

    // ---- Relevo del demonio: franja «actualizando Dak…» en vez de la pantalla de error ----

    #[test]
    fn el_relevo_enseña_una_franja_y_nunca_la_pantalla_de_error() {
        let mut v = Vista::nueva();
        assert_eq!(v.franja(), None);
        // El demonio avisa (Relevo con carga vacía): franja, y la terminal sigue siendo lo que se ve.
        v.al_relevo(b"");
        assert_eq!(v.franja(), Some("actualizando Dak…"));
        assert_eq!(v.pantalla, Pantalla::Terminal);
        assert!(v.textos().is_empty(), "no hay ni mensaje de error ni botón: {:?}", v.textos());
        // La conexión se corta y se reintenta sola: sigue la franja.
        v.reconectando();
        assert_eq!(v.franja(), Some("actualizando Dak…"));
        assert_eq!(v.pantalla, Pantalla::Terminal);
        // Vuelve el demonio: fuera la franja.
        v.reconectada();
        assert_eq!(v.franja(), None);
    }

    #[test]
    fn si_el_relevo_se_cancela_o_se_agota_el_tiempo_la_franja_se_va() {
        let mut v = Vista::nueva();
        v.al_relevo(b"");
        v.al_relevo(dak_trama::RELEVO_CANCELADO);
        assert_eq!(v.franja(), None);
        // Tras 15 s sin demonio llega `Fin`: ahora sí el error, y sin franja.
        v.al_relevo(b"");
        v.reconectando();
        v.fin("dakd no arrancó");
        assert_eq!(v.franja(), None);
        assert!(v.textos().iter().any(|t| t == BOTON_REINTENTAR));
    }

    #[test]
    fn reiniciar_la_terminal_antes_del_redibujado_no_lo_duplica() {
        use alacritty_terminal::event::VoidListener;
        use alacritty_terminal::grid::Dimensions;
        use alacritty_terminal::index::{Column, Line, Point};
        use alacritty_terminal::term::{Config, Term};
        use alacritty_terminal::vte::ansi::Processor;
        struct Tam;
        impl Dimensions for Tam {
            fn total_lines(&self) -> usize {
                5
            }
            fn screen_lines(&self) -> usize {
                5
            }
            fn columns(&self) -> usize {
                20
            }
        }
        let nueva = || Term::new(Config { scrolling_history: 100, ..Config::default() }, &Tam, VoidListener);
        let pantalla = |t: &Term<VoidListener>| t.bounds_to_string(Point::new(Line(0), Column(0)), Point::new(Line(4), Column(19)));
        // Lo que el demonio guarda en el anillo: más líneas que la pantalla.
        let anillo: String = (1..=12).map(|i| format!("linea {i}\r\n")).collect();
        let (mut una_vez, mut sin_reiniciar, mut reiniciada) = (nueva(), nueva(), nueva());
        let mut p: Processor = Processor::new();
        p.advance(&mut una_vez, anillo.as_bytes());
        // La ventana ya tenía el anillo en pantalla y el demonio nuevo lo vuelve a enviar entero.
        let mut p: Processor = Processor::new();
        p.advance(&mut sin_reiniciar, anillo.as_bytes());
        p.advance(&mut sin_reiniciar, anillo.as_bytes());
        let mut p: Processor = Processor::new();
        p.advance(&mut reiniciada, anillo.as_bytes());
        p.advance(&mut reiniciada, REINICIO_TERMINAL);
        p.advance(&mut reiniciada, anillo.as_bytes());
        assert_ne!(sin_reiniciar.grid().history_size(), una_vez.grid().history_size(), "sin reiniciar el historial se duplicaría");
        assert_eq!(pantalla(&reiniciada), pantalla(&una_vez));
        assert_eq!(reiniciada.grid().history_size(), una_vez.grid().history_size(), "tras reiniciar no queda historial de más");
    }
}

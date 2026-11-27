//! Conexión con `dakd` a través de `wsl.exe -e dakd puente`: un hilo lee tramas, otro escribe.

use std::collections::HashMap;
use std::io::{BufReader, ErrorKind, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

use dak_trama::secuencia::Emisor;
use dak_trama::{escribir, leer, Tipo, Trama, RELEVO_CANCELADO, SALIDA_DEMONIO_CERRO, SALIDA_NO_ARRANCO, SALIDA_OK, SALIDA_RECHAZADA};

/// Argumentos de `wsl.exe` para lanzar el puente. `dakd` sin barra se resuelve en el PATH del
/// login shell (`wsl.exe -e` no lo usa); con barra se ejecuta tal cual.
pub fn argumentos_wsl(distro: Option<&str>, dakd: &str) -> Vec<String> {
    let mut a: Vec<String> = Vec::new();
    if let Some(d) = distro {
        a.extend(["-d".to_string(), d.to_string()]);
    }
    a.push("-e".to_string());
    if dakd.contains('/') {
        a.extend([dakd.to_string(), "puente".to_string()]);
    } else {
        a.extend(["bash", "-lc", "exec $0 puente", dakd].map(String::from));
    }
    a
}

/// wsl.exe escribe sus mensajes en UTF-16LE (a veces con BOM).
pub fn texto_de_wsl(b: &[u8]) -> String {
    let con_bom = b.starts_with(&[0xff, 0xfe]);
    let ceros_impares = b.iter().skip(1).step_by(2).filter(|&&x| x == 0).count();
    if con_bom || (b.len() >= 4 && ceros_impares * 2 >= b.len() / 2) {
        let b = if con_bom { &b[2..] } else { b };
        let u: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&u)
    } else {
        String::from_utf8_lossy(b).into_owned()
    }
}

/// Mensaje para la ventana cuando lo recibido no es una trama: cabecera más lo que llegue después.
pub fn describir_basura(cab: &[u8], resto: &[u8]) -> String {
    let todo = [cab, resto].concat();
    format!(
        "Lo recibido de wsl.exe no es una trama (probablemente un error de wsl.exe). Texto recibido:\n{}",
        texto_de_wsl(&todo).trim()
    )
}

/// Mensaje de fin del puente según su código de salida (`dak_trama::SALIDA_*`) y su stderr.
pub fn describir_fin(codigo: Option<i32>, stderr: &str) -> String {
    let stderr = stderr.trim();
    let base = match codigo {
        Some(SALIDA_OK) => "La conexión con dakd terminó.".to_string(),
        // El puente ya explica la causa en su stderr.
        Some(SALIDA_NO_ARRANCO) if !stderr.is_empty() => return stderr.to_string(),
        Some(SALIDA_NO_ARRANCO) => "dakd no arrancó.".to_string(),
        Some(SALIDA_RECHAZADA) => "Ya hay otra ventana de Dak conectada a dakd; se la ha traído al frente.".to_string(),
        Some(SALIDA_DEMONIO_CERRO) => "dakd cerró la conexión.".to_string(),
        Some(c) => format!("wsl.exe terminó con código {c}."),
        None => "wsl.exe terminó sin código de salida.".to_string(),
    };
    if stderr.is_empty() {
        base
    } else {
        format!("{base}\n{stderr}")
    }
}

/// Trama `Credito` con los bytes ya procesados de un panel.
pub fn trama_credito(panel: u32, bytes: usize) -> Trama {
    Trama { tipo: Tipo::Credito, panel, carga: (bytes.min(u32::MAX as usize) as u32).to_le_bytes().to_vec() }
}

/// Evento que la conexión entrega a la interfaz.
#[derive(Debug)]
pub enum Evento {
    Trama(Trama),
    /// El puente terminó o falló y no hay reintento posible; lleva el mensaje para el usuario.
    Fin(String),
    /// La conexión se cortó (el demonio se está relevando o cayó) y se reintenta sola: la ventana enseña una
    /// franja «actualizando Dak…» en vez de la pantalla de error.
    Reconectando,
    /// Llegó la primera trama del demonio tras reconectar. Va ANTES de esa trama: la ventana limpia sus paneles
    /// para que el redibujado que sigue (el anillo de cada uno) no se sume a lo que ya tienen en pantalla.
    Reconectada,
    /// Lo tecleado o pegado durante un corte no cupo en el búfer de reenvío (64 KB por panel): se pudo perder parte.
    EntradaPerdida,
}

/// Cómo terminó la lectura de tramas.
#[derive(Debug, PartialEq, Eq)]
pub enum Corte {
    /// El flujo se cerró entre tramas.
    Limpio,
    /// Lo recibido no era el protocolo (p. ej. un error de wsl.exe): mensaje ya decodificado.
    Basura(String),
    /// Error de lectura o trama truncada.
    Error(String),
}

/// Lector que recuerda los bytes que entregó desde la última llamada a `olvidar`: si `leer`
/// rechaza una cabecera, esos bytes son el texto que mandó wsl.exe en vez de una trama.
struct Espia<R> {
    r: R,
    vistos: Vec<u8>,
}

/// Bytes que el espía recuerda como mucho: lo que llega en la primera lectura del `BufReader` (64 KB),
/// de sobra para la cabecera de una trama que no lo es y el texto que la acompaña. Sin este tope
/// guardaría una copia de cada trama, y con las imágenes (hasta 8 MB) esa copia se quedaría
/// reservada mientras viva la conexión.
const MAX_VISTOS: usize = 64 * 1024;

impl<R: Read> Read for Espia<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.r.read(buf)?;
        let caben = MAX_VISTOS.saturating_sub(self.vistos.len()).min(n);
        self.vistos.extend_from_slice(&buf[..caben]);
        Ok(n)
    }
}

/// Tiempo máximo para recoger el resto de un texto que no es una trama.
const ESPERA_BASURA: Duration = Duration::from_secs(1);

/// Lee tramas de `r` y las envía por `tx` hasta que el flujo acabe o deje de ser el protocolo.
/// Con `tx` cerrado (la interfaz ya no escucha) devuelve `Limpio`.
#[cfg(test)]
pub fn leer_tramas<R: Read + Send + 'static>(r: R, tx: &async_channel::Sender<Evento>) -> Corte {
    leer_tramas_con(r, tx, |_| {})
}

/// Como `leer_tramas`; `antes` ve cada trama justo antes de entregarla.
pub fn leer_tramas_con<R: Read + Send + 'static>(r: R, tx: &async_channel::Sender<Evento>, mut antes: impl FnMut(&Trama)) -> Corte {
    let mut e = Espia { r: BufReader::with_capacity(64 * 1024, r), vistos: Vec::new() };
    loop {
        e.vistos.clear();
        match leer(&mut e) {
            Ok(Some(t)) => {
                antes(&t);
                if tx.send_blocking(Evento::Trama(t)).is_err() {
                    return Corte::Limpio;
                }
            }
            Ok(None) => return Corte::Limpio,
            Err(err) if err.kind() == ErrorKind::InvalidData => {
                // No es el protocolo: se recoge lo que llegue en un segundo como máximo.
                let cab = std::mem::take(&mut e.vistos);
                let (otx, orx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let mut resto = Vec::new();
                    let _ = e.r.take(4096).read_to_end(&mut resto);
                    let _ = otx.send(resto);
                });
                let resto = orx.recv_timeout(ESPERA_BASURA).unwrap_or_default();
                return Corte::Basura(describir_basura(&cab, &resto));
            }
            Err(err) => return Corte::Error(err.to_string()),
        }
    }
}

/// Lo que recibe el hilo de escritura: una trama, una petición de aviso cuando todo lo anterior ya se
/// escribió, o un cambio de puente (al reconectar tras un relevo).
pub enum Orden {
    Trama(Trama),
    Vaciar(mpsc::Sender<()>),
    /// Hay un puente nuevo: se le vuelca lo guardado durante el corte y desde ahora se le escribe a él.
    Enlazar(Box<dyn Write + Send>),
    /// El puente se cortó: hasta el siguiente `Enlazar`, lo que llegue se guarda.
    Soltar,
    /// El demonio avisó de un relevo (`Relevo`): se acusa con `RelevoListo` (todo lo anterior ya está escrito en el
    /// puente) y desde ahora lo que llegue se guarda en vez de escribirse, porque lo que quede en el socket o en el
    /// puente cuando el demonio se reemplaza se pierde.
    Pausar,
    /// El relevo se canceló: lo guardado se escribe en el mismo puente y se vuelve a escribir directamente.
    Reanudar,
    /// Llegó `Entrada` del demonio (su época y lo que aceptó de cada panel): reenvío de lo que no recibió.
    Entrada(dak_trama::InfoEntrada),
    /// La PRIMERA trama de la conexión nueva: `Some` si es el saludo (`Entrada`) de un demonio con secuencia; `None` si es
    /// otra cosa (un demonio antiguo: `Datos` sin secuencia durante toda esa conexión).
    Primera(Option<dak_trama::InfoEntrada>),
    /// La conexión se suelta: se cierra el puente actual (EOF limpio) y el hilo termina.
    Cerrar,
}

/// Tope de lo tecleado que se guarda por panel durante un corte.
pub const TOPE_COLA_POR_PANEL: usize = 4096;
/// Tope de paneles distintos con algo guardado (una cola no debe crecer sin límite).
pub const MAX_PANELES_EN_COLA: usize = 64;

/// Lo que se envió al demonio mientras no había conexión (el relevo dura unos milisegundos, pero la ventana
/// puede tardar segundos en reconectar): lo tecleado (hasta 4 KB por panel), el último tamaño de cada panel,
/// cerrar paneles y abrirlos. Se vuelca, en orden, al reconectar. Lo demás (crédito de una conexión que ya no
/// existe, lecturas y suscripciones que la ventana repite sola) no se guarda.
#[derive(Default)]
pub struct ColaCorte {
    tramas: Vec<Trama>,
    bytes: HashMap<u32, usize>,
}

impl ColaCorte {
    pub fn guardar(&mut self, t: Trama) {
        match t.tipo {
            Tipo::Datos if t.panel != 0 => {
                if !self.bytes.contains_key(&t.panel) && self.bytes.len() >= MAX_PANELES_EN_COLA {
                    return;
                }
                let usados = self.bytes.entry(t.panel).or_insert(0);
                let caben = TOPE_COLA_POR_PANEL.saturating_sub(*usados).min(t.carga.len());
                if caben > 0 {
                    *usados += caben;
                    self.tramas.push(Trama { tipo: Tipo::Datos, panel: t.panel, carga: t.carga[..caben].to_vec() });
                }
            }
            // Del tamaño solo importa el último de cada panel.
            Tipo::Tamano => {
                self.tramas.retain(|x| !(x.tipo == Tipo::Tamano && x.panel == t.panel));
                self.tramas.push(t);
            }
            Tipo::Cerrar | Tipo::Abrir | Tipo::Editor | Tipo::Control if self.tramas.len() < 4 * MAX_PANELES_EN_COLA => self.tramas.push(t),
            _ => {}
        }
    }

    /// Todo lo guardado, en orden de llegada; la cola queda vacía.
    pub fn drenar(&mut self) -> Vec<Trama> {
        self.bytes.clear();
        std::mem::take(&mut self.tramas)
    }
}

/// Bucle del hilo de escritura. Lo tecleado (`Datos` de un panel) pasa por el `Emisor`: entrega por secuencia con
/// reenvío, sin depender de avisos ni acuses (ver `dak_trama::secuencia`). Lo demás (tamaños, abrir y cerrar paneles...)
/// se escribe en orden en el puente actual y, sin puente o en una pausa, se guarda en una `ColaCorte`.
pub fn escribir_ordenes(primero: Option<Box<dyn Write + Send>>, rx: mpsc::Receiver<Orden>, avisos: async_channel::Sender<Evento>) {
    let mut w = primero;
    let mut cola = ColaCorte::default();
    let mut emisor = Emisor::default();
    // Escribe las tramas; si falla, el puente se da por perdido.
    fn volcar(w: &mut Option<Box<dyn Write + Send>>, emisor: &mut Emisor, tramas: Vec<Trama>) {
        for t in tramas {
            let Some(x) = w.as_mut() else { return };
            if escribir(x, &t).is_err() {
                *w = None;
                emisor.desconectar();
                return;
            }
        }
    }
    if w.is_some() {
        let hola = emisor.conectar(Instant::now());
        volcar(&mut w, &mut emisor, hola);
    }
    loop {
        let o = match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(o) => o,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let v = emisor.tick(Instant::now());
                volcar(&mut w, &mut emisor, v);
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        match o {
            Orden::Trama(t) if t.tipo == Tipo::Datos && t.panel != 0 => {
                let v = emisor.teclear(t.panel, &t.carga, Instant::now());
                volcar(&mut w, &mut emisor, v);
            }
            Orden::Trama(t) => {
                let escrita = match w.as_mut() {
                    Some(x) if !emisor.pausado() => escribir(x, &t).is_ok(),
                    _ => false,
                };
                // Falló la escritura (el puente murió), no hay puente o hay un relevo en curso: se guarda.
                if !escrita {
                    if !emisor.pausado() && w.is_some() {
                        w = None;
                        emisor.desconectar();
                    }
                    cola.guardar(t);
                }
            }
            Orden::Vaciar(ack) => {
                if let Some(x) = w.as_mut() {
                    let _ = x.flush();
                }
                let _ = ack.send(());
            }
            Orden::Pausar => {
                let v = emisor.pausar(Instant::now());
                volcar(&mut w, &mut emisor, v);
            }
            Orden::Reanudar => {
                let v = emisor.reanudar(Instant::now());
                volcar(&mut w, &mut emisor, v);
                if let (Some(x), false) = (w.as_mut(), emisor.pausado()) {
                    let mut pendientes = cola.drenar().into_iter();
                    for t in pendientes.by_ref() {
                        if escribir(x, &t).is_err() {
                            cola.guardar(t);
                            break;
                        }
                    }
                    for t in pendientes {
                        cola.guardar(t);
                    }
                }
            }
            Orden::Entrada(info) => {
                let v = emisor.saludo(&info, Instant::now());
                volcar(&mut w, &mut emisor, v);
            }
            Orden::Primera(info) => {
                let v = emisor.primera_trama(info.as_ref());
                volcar(&mut w, &mut emisor, v);
            }
            Orden::Enlazar(nuevo) => {
                w = Some(nuevo);
                let hola = emisor.conectar(Instant::now());
                volcar(&mut w, &mut emisor, hola);
                let mut pendientes = cola.drenar().into_iter();
                for t in pendientes.by_ref() {
                    let Some(x) = w.as_mut() else { cola.guardar(t); continue };
                    if escribir(x, &t).is_err() {
                        w = None;
                        emisor.desconectar();
                        cola.guardar(t);
                    }
                }
            }
            Orden::Soltar => {
                w = None;
                emisor.desconectar();
            }
            Orden::Cerrar => break,
        }
        // Entrada que no cupo en el búfer, o que se descartó porque el demonio es otro (época distinta, p. ej. tras un modo
        // rescate: mismos ids de panel, paneles nuevos): se avisa, nunca en silencio.
        let (perdida, descartada) = (emisor.perdida_tomar(), emisor.epoca_cambio_y_descarto());
        if perdida || descartada {
            let _ = avisos.try_send(Evento::EntradaPerdida);
        }
    }
}

/// Cuándo y cuánto se reintenta la conexión tras un relevo.
#[derive(Debug, Clone, Copy)]
pub struct Politica {
    /// Pausa entre intentos.
    pub reintento: Duration,
    /// Tiempo máximo desde el corte; pasado, se muestra el error.
    pub limite: Duration,
}

impl Default for Politica {
    fn default() -> Self {
        Politica { reintento: Duration::from_millis(300), limite: Duration::from_secs(15) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Reintentar { en: Duration },
    Rendirse,
}

/// Máquina de estados (pura) de la reconexión. Un «episodio» empieza con un corte que merece reintento y acaba
/// al volver a recibir tramas del demonio o al pasar el límite.
#[derive(Debug, Default)]
pub struct Reconexion {
    desde: Option<Instant>,
}

impl Reconexion {
    pub fn en_curso(&self) -> bool {
        self.desde.is_some()
    }

    /// Llegaron tramas del demonio nuevo: el episodio terminó.
    pub fn reconectada(&mut self) {
        self.desde = None;
    }

    /// Qué hacer cuando el puente terminó. `codigo`: su código de salida; `relevo_avisado`: el demonio había
    /// avisado (`Relevo`) en esa conexión. Se reintenta si el demonio avisó o si la conexión se cayó desde su
    /// lado (`SALIDA_DEMONIO_CERRO`); nunca si hay otra ventana (`RECHAZADA`) o si fue un cierre nuestro (`OK`).
    /// Dentro de un episodio, el primer intento es inmediato y los demás cada `reintento` hasta `limite`.
    pub fn despues_de_cortar(&mut self, p: &Politica, ahora: Instant, codigo: Option<i32>, relevo_avisado: bool) -> Decision {
        if matches!(codigo, Some(SALIDA_RECHAZADA | SALIDA_OK)) {
            self.desde = None;
            return Decision::Rendirse;
        }
        match self.desde {
            Some(desde) => {
                if ahora.saturating_duration_since(desde) >= p.limite {
                    self.desde = None;
                    Decision::Rendirse
                } else {
                    Decision::Reintentar { en: p.reintento }
                }
            }
            None if relevo_avisado || codigo == Some(SALIDA_DEMONIO_CERRO) => {
                self.desde = Some(ahora);
                Decision::Reintentar { en: Duration::ZERO }
            }
            None => Decision::Rendirse,
        }
    }
}

/// Conexión con el puente: tramas hacia `dakd` por un hilo de escritura y eventos desde un hilo de lectura. Si el
/// demonio se releva (o la conexión se cae desde su lado) la propia conexión relanza el puente y se vuelve a
/// enganchar: los paneles de la ventana, que guardan esta conexión, siguen sirviendo. Al soltarla se cierra
/// stdin del puente (EOF limpio) y todo termina.
pub struct Conexion {
    tx: Mutex<mpsc::Sender<Orden>>,
    eventos: async_channel::Receiver<Evento>,
}

impl Drop for Conexion {
    fn drop(&mut self) {
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(Orden::Cerrar);
        }
    }
}

/// Un puente en marcha (su stdin va al hilo de escritura).
struct Puente {
    hijo: Child,
    stdout: std::process::ChildStdout,
    stderr: std::process::ChildStderr,
}

fn arrancar_puente(lanzador: &mut dyn FnMut() -> std::io::Result<Child>) -> std::io::Result<(Puente, std::process::ChildStdin)> {
    let mut hijo = lanzador()?;
    let stdin = hijo.stdin.take().expect("stdin entubado");
    let stdout = hijo.stdout.take().expect("stdout entubado");
    let stderr = hijo.stderr.take().expect("stderr entubado");
    Ok((Puente { hijo, stdout, stderr }, stdin))
}

/// Hilo supervisor: lee las tramas del puente actual y, cuando se corta, decide (`Reconexion`) si reintenta, avisa a
/// la interfaz (`Reconectando`/`Reconectada`) y enlaza el puente nuevo con el hilo de escritura.
fn supervisar(
    mut puente: Puente,
    politica: Politica,
    mut lanzador: impl FnMut() -> std::io::Result<Child>,
    etx: async_channel::Sender<Evento>,
    wtx: mpsc::Sender<Orden>,
) {
    let mut rec = Reconexion::default();
    let mut avisado = false;
    let wtx_relevo = wtx.clone();
    loop {
        let Puente { mut hijo, stdout, stderr } = puente;
        let err_hilo = std::thread::spawn(move || {
            let (mut stderr, mut b) = (stderr, Vec::new());
            let _ = stderr.read_to_end(&mut b);
            texto_de_wsl(&b)
        });
        let (mut relevo_avisado, mut vio_trama, mut primera_vista) = (false, false, false);
        let en_episodio = rec.en_curso();
        let corte = leer_tramas_con(stdout, &etx, |t| {
            if !vio_trama {
                vio_trama = true;
                if en_episodio {
                    // Antes de la primera trama del demonio nuevo: que la ventana limpie sus paneles.
                    let _ = etx.send_blocking(Evento::Reconectada);
                }
            }
            let saludo = (t.tipo == Tipo::Entrada).then(|| serde_json::from_slice::<dak_trama::InfoEntrada>(&t.carga).ok()).flatten();
            if !primera_vista {
                // La negociación se hace en la PRIMERA trama del demonio en cada conexión, nunca por tiempo.
                primera_vista = true;
                let _ = wtx_relevo.send(Orden::Primera(saludo));
            } else if let Some(info) = saludo {
                let _ = wtx_relevo.send(Orden::Entrada(info));
            }
            if t.tipo == Tipo::Relevo {
                relevo_avisado = t.carga != RELEVO_CANCELADO;
                // Acuse: dejar de escribir en este puente y guardar lo que se teclee (o reanudar si se canceló).
                let _ = wtx_relevo.send(if relevo_avisado { Orden::Pausar } else { Orden::Reanudar });
            }
        });
        if vio_trama {
            rec.reconectada();
            avisado = false;
        }
        let (mut mensaje, codigo) = match corte {
            Corte::Basura(m) => {
                let _ = hijo.kill();
                let _ = hijo.wait();
                (m, None)
            }
            Corte::Limpio | Corte::Error(_) => {
                let codigo = hijo.wait().ok().and_then(|s| s.code());
                let err = err_hilo.join().unwrap_or_default();
                (describir_fin(codigo, &err), codigo)
            }
        };
        if etx.is_closed() {
            return; // la interfaz ya no escucha
        }
        let _ = wtx.send(Orden::Soltar);
        let mut decision = rec.despues_de_cortar(&politica, Instant::now(), codigo, relevo_avisado);
        puente = loop {
            match decision {
                Decision::Rendirse => {
                    let _ = etx.send_blocking(Evento::Fin(mensaje));
                    return;
                }
                Decision::Reintentar { en } => {
                    if !avisado {
                        avisado = true;
                        let _ = etx.send_blocking(Evento::Reconectando);
                    }
                    std::thread::sleep(en);
                    if etx.is_closed() {
                        return;
                    }
                    match arrancar_puente(&mut lanzador) {
                        Ok((p, stdin)) => {
                            let _ = wtx.send(Orden::Enlazar(Box::new(stdin)));
                            break p;
                        }
                        Err(e) => {
                            mensaje = format!("No se pudo lanzar wsl.exe: {e}");
                            decision = rec.despues_de_cortar(&politica, Instant::now(), None, false);
                        }
                    }
                }
            }
        };
    }
}

impl Conexion {
    /// Lanza `wsl.exe [-d distro] -e dakd puente` sin ventana de consola.
    pub fn lanzar(distro: Option<&str>, dakd: &str) -> std::io::Result<Conexion> {
        let (distro, dakd) = (distro.map(String::from), dakd.to_string());
        Conexion::con_lanzador(Politica::default(), move || {
            let mut cmd = Command::new("wsl.exe");
            cmd.args(argumentos_wsl(distro.as_deref(), &dakd)).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            }
            cmd.spawn()
        })
    }

    /// Como `lanzar`, con quien arranca el puente (cada vez que hace falta) y la política de reintento a la vista.
    pub fn con_lanzador(politica: Politica, mut lanzador: impl FnMut() -> std::io::Result<Child> + Send + 'static) -> std::io::Result<Conexion> {
        let (primero, stdin) = arrancar_puente(&mut lanzador)?;
        let (etx, erx) = async_channel::bounded(256);
        let (wtx, wrx) = mpsc::channel::<Orden>();
        let escritor: Box<dyn Write + Send> = Box::new(stdin);
        let avisos = etx.clone();
        std::thread::spawn(move || escribir_ordenes(Some(escritor), wrx, avisos));
        let wtx_supervisor = wtx.clone();
        std::thread::spawn(move || supervisar(primero, politica, lanzador, etx, wtx_supervisor));
        Ok(Conexion { tx: Mutex::new(wtx), eventos: erx })
    }

    /// Encola una trama; nunca bloquea la interfaz.
    pub fn enviar(&self, t: Trama) {
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(Orden::Trama(t));
        }
    }

    /// Espera (hasta `tope`) a que el hilo de escritura haya escrito todo lo encolado. Se usa antes
    /// de salir del proceso para que un `Cerrar` recién encolado no se pierda.
    pub fn vaciar(&self, tope: Duration) {
        let (ack_tx, ack_rx) = mpsc::channel();
        let enviado = self.tx.lock().map(|tx| tx.send(Orden::Vaciar(ack_tx)).is_ok()).unwrap_or(false);
        if enviado {
            let _ = ack_rx.recv_timeout(tope);
        }
    }

    pub fn eventos(&self) -> async_channel::Receiver<Evento> {
        self.eventos.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dak_trama::escribir;

    #[test]
    fn el_espia_no_guarda_las_tramas_grandes() {
        // Una respuesta de imagen (hasta 8 MB) pasa por el espía: solo se recuerda el principio,
        // no una copia de la trama que se quedaría reservada mientras viva la conexión.
        let mut bytes = Vec::new();
        escribir(&mut bytes, &dak_trama::Trama { tipo: Tipo::Leer, panel: 0, carga: vec![7u8; 5 * 1024 * 1024] }).unwrap();
        let mut e = Espia { r: BufReader::new(&bytes[..]), vistos: Vec::new() };
        let t = leer(&mut e).unwrap().unwrap();
        assert_eq!(t.carga.len(), 5 * 1024 * 1024);
        assert!(e.vistos.len() <= MAX_VISTOS, "el espía guardó {} bytes", e.vistos.len());
        assert!(e.vistos.capacity() <= 2 * MAX_VISTOS);
    }

    /// Escritor que apunta lo escrito en un búfer compartido, con retraso para simular un pipe lento.
    struct Lento(std::sync::Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Lento {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            std::thread::sleep(Duration::from_millis(30));
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn vaciar_espera_a_que_lo_encolado_este_escrito() {
        let sal = std::sync::Arc::new(Mutex::new(Vec::new()));
        let (tx, rx) = mpsc::channel();
        let w = Lento(sal.clone());
        let h = std::thread::spawn(move || escribir_ordenes(Some(Box::new(w)), rx, async_channel::bounded(4).0));
        for p in 1..=3 {
            tx.send(Orden::Trama(Trama { tipo: Tipo::Cerrar, panel: p, carga: Vec::new() })).unwrap();
        }
        let (ack_tx, ack_rx) = mpsc::channel();
        tx.send(Orden::Vaciar(ack_tx)).unwrap();
        ack_rx.recv_timeout(Duration::from_secs(5)).expect("acuse");
        // En cuanto llega el acuse, las tres tramas ya estan escritas (3 x 9 bytes de cabecera como minimo).
        let n = sal.lock().unwrap().len();
        assert!(n > 0);
        let mut lector = &sal.lock().unwrap()[..];
        assert_eq!(dak_trama::leer(&mut lector).unwrap().unwrap().tipo, Tipo::Control, "primero, el saludo de la ventana");
        for p in 1..=3 {
            assert_eq!(dak_trama::leer(&mut lector).unwrap().unwrap().panel, p);
        }
        drop(tx);
        h.join().unwrap();
    }

    #[test]
    fn argumentos_con_y_sin_ruta_y_con_distro() {
        assert_eq!(argumentos_wsl(None, "/ruta/dakd"), ["-e", "/ruta/dakd", "puente"]);
        assert_eq!(argumentos_wsl(Some("Debian"), "/ruta/dakd"), ["-d", "Debian", "-e", "/ruta/dakd", "puente"]);
        // Sin barra: el login shell resuelve el PATH.
        assert_eq!(argumentos_wsl(None, "dakd"), ["-e", "bash", "-lc", "exec $0 puente", "dakd"]);
    }

    #[test]
    fn texto_de_wsl_decodifica_utf16_y_utf8() {
        let u16b = |t: &str, bom: bool| -> Vec<u8> {
            let mut v = if bom { vec![0xff, 0xfe] } else { vec![] };
            v.extend(t.encode_utf16().flat_map(|c| c.to_le_bytes()));
            v
        };
        assert_eq!(texto_de_wsl(&u16b("No hay distribuci\u{f3}n", false)), "No hay distribuci\u{f3}n");
        assert_eq!(texto_de_wsl(&u16b("Error", true)), "Error");
        assert_eq!(texto_de_wsl("acci\u{f3}n".as_bytes()), "acci\u{f3}n");
        assert_eq!(texto_de_wsl(b""), "");
    }

    #[test]
    fn basura_en_vez_de_trama_se_muestra_decodificada() {
        let u: Vec<u8> = "Error: WSL no responde.".encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        let m = describir_basura(&u[..9], &u[9..]);
        assert!(m.contains("Error: WSL no responde."), "{m}");
        assert!(m.contains("no es una trama"), "{m}");
    }

    #[test]
    fn fin_explica_cada_codigo_de_salida_del_puente() {
        let m = describir_fin(Some(3), "dakd no arrancó: no abrió el socket");
        assert!(m.contains("dakd no arrancó") && m.contains("no abrió el socket"), "{m}");
        assert!(describir_fin(Some(4), "").contains("otra ventana"));
        assert!(describir_fin(Some(5), "").contains("cerró"));
        assert!(describir_fin(Some(0), "").contains("terminó"));
        let m = describir_fin(Some(1), "No hay distribución");
        assert!(m.contains("código 1") && m.contains("No hay distribución"), "{m}");
        assert!(describir_fin(None, "").contains("wsl.exe"));
    }

    fn trama_bytes(tipo: Tipo, panel: u32, carga: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        escribir(&mut v, &Trama { tipo, panel, carga: carga.to_vec() }).unwrap();
        v
    }

    fn eventos(rx: &async_channel::Receiver<Evento>) -> Vec<Trama> {
        let mut v = Vec::new();
        while let Ok(Evento::Trama(t)) = rx.try_recv() {
            v.push(t);
        }
        v
    }

    #[test]
    fn leer_tramas_entrega_las_tramas_y_corta_limpio_en_eof() {
        let mut b = trama_bytes(Tipo::Datos, 1, b"hola");
        b.extend(trama_bytes(Tipo::Salida, 1, &[0, 0, 0, 0]));
        let (tx, rx) = async_channel::unbounded();
        assert_eq!(leer_tramas(std::io::Cursor::new(b), &tx), Corte::Limpio);
        let t = eventos(&rx);
        assert_eq!(t.len(), 2);
        assert_eq!((t[0].tipo, t[0].panel, t[0].carga.as_slice()), (Tipo::Datos, 1, &b"hola"[..]));
        assert_eq!(t[1].tipo, Tipo::Salida);
    }

    #[test]
    fn leer_tramas_decodifica_el_texto_de_wsl_que_no_es_trama() {
        let mut b = trama_bytes(Tipo::Datos, 1, b"antes");
        b.extend("Error: WSL no responde.".encode_utf16().flat_map(|c| c.to_le_bytes()));
        let (tx, rx) = async_channel::unbounded();
        match leer_tramas(std::io::Cursor::new(b), &tx) {
            Corte::Basura(m) => assert!(m.contains("Error: WSL no responde."), "{m}"),
            otro => panic!("se esperaba Basura, llegó {otro:?}"),
        }
        assert_eq!(eventos(&rx).len(), 1, "la trama válida anterior sí se entrega");
    }

    #[test]
    fn leer_tramas_trama_truncada_es_error() {
        let mut b = trama_bytes(Tipo::Datos, 1, b"hola mundo");
        b.truncate(b.len() - 3);
        let (tx, _rx) = async_channel::unbounded();
        assert!(matches!(leer_tramas(std::io::Cursor::new(b), &tx), Corte::Error(_)));
    }

    #[test]
    fn credito_lleva_los_bytes_procesados_en_u32_le() {
        let t = trama_credito(3, 1000);
        assert_eq!((t.tipo, t.panel), (Tipo::Credito, 3));
        assert_eq!(t.carga, 1000u32.to_le_bytes());
        // Nunca desborda el u32.
        assert_eq!(trama_credito(1, usize::MAX).carga, u32::MAX.to_le_bytes());
    }

    // ---- Relevo del demonio: cola de lo tecleado durante el corte, política de reintento y reconexión ----

    fn datos(panel: u32, b: &[u8]) -> Trama {
        Trama { tipo: Tipo::Datos, panel, carga: b.to_vec() }
    }

    #[test]
    fn la_cola_del_corte_guarda_lo_tecleado_con_tope_por_panel() {
        let mut c = ColaCorte::default();
        c.guardar(datos(1, b"ls"));
        c.guardar(datos(2, b"otro"));
        c.guardar(datos(1, &[b'x'; 5000])); // solo cabe lo que falta para 4 KB en el panel 1
        c.guardar(datos(1, b"mas")); // el panel 1 ya está lleno: se descarta
        let v = c.drenar();
        let del = |p: u32| v.iter().filter(|t| t.panel == p).flat_map(|t| t.carga.clone()).collect::<Vec<u8>>();
        assert_eq!(del(1).len(), TOPE_COLA_POR_PANEL);
        assert!(del(1).starts_with(b"lsxx"));
        assert_eq!(del(2), b"otro");
        // Drenar la vacía: lo enviado no se repite.
        assert!(c.drenar().is_empty());
    }

    #[test]
    fn la_cola_del_corte_conserva_el_orden_y_de_cada_tamano_solo_el_ultimo() {
        let mut c = ColaCorte::default();
        let tam = |p: u32, cols: u16| Trama { tipo: Tipo::Tamano, panel: p, carga: dak_trama::Tamano { cols, filas: 24 }.a_bytes().to_vec() };
        c.guardar(datos(1, b"a"));
        c.guardar(tam(1, 80));
        c.guardar(datos(1, b"b"));
        c.guardar(tam(1, 100));
        c.guardar(Trama { tipo: Tipo::Cerrar, panel: 3, carga: vec![] });
        // Lo que no tiene sentido tras reconectar (crédito de una conexión que ya no existe, peticiones que se
        // vuelven a hacer solas) no se guarda.
        c.guardar(Trama { tipo: Tipo::Credito, panel: 1, carga: vec![1, 0, 0, 0] });
        c.guardar(Trama { tipo: Tipo::SuscribirFlujo, panel: 0, carga: b"{}".to_vec() });
        c.guardar(Trama { tipo: Tipo::Leer, panel: 0, carga: b"{}".to_vec() });
        let v = c.drenar();
        let tipos: Vec<(Tipo, u32)> = v.iter().map(|t| (t.tipo, t.panel)).collect();
        assert_eq!(tipos, vec![(Tipo::Datos, 1), (Tipo::Datos, 1), (Tipo::Tamano, 1), (Tipo::Cerrar, 3)]);
        assert_eq!(dak_trama::Tamano::de_bytes(&v[2].carga).unwrap().cols, 100);
    }

    #[test]
    fn la_cola_del_corte_no_crece_sin_limite() {
        let mut c = ColaCorte::default();
        for p in 1..=1000u32 {
            c.guardar(datos(p, b"x"));
        }
        assert!(c.drenar().len() <= MAX_PANELES_EN_COLA);
    }

    const POLITICA: Politica = Politica { reintento: Duration::from_millis(300), limite: Duration::from_secs(15) };

    #[test]
    fn tras_un_relevo_se_reintenta_cada_300_ms_hasta_15_s() {
        let t0 = std::time::Instant::now();
        let mut r = Reconexion::default();
        // El demonio avisó (Relevo) y la conexión se cortó: se reintenta ya, y luego cada 300 ms.
        assert_eq!(r.despues_de_cortar(&POLITICA, t0, Some(SALIDA_DEMONIO_CERRO), true), Decision::Reintentar { en: Duration::ZERO });
        assert!(r.en_curso());
        let un_poco = t0 + Duration::from_millis(500);
        assert_eq!(r.despues_de_cortar(&POLITICA, un_poco, Some(SALIDA_NO_ARRANCO), false), Decision::Reintentar { en: POLITICA.reintento });
        // Pasados 15 s, se da por perdido.
        assert_eq!(r.despues_de_cortar(&POLITICA, t0 + Duration::from_secs(15), Some(SALIDA_NO_ARRANCO), false), Decision::Rendirse);
        // Y un corte nuevo, sin aviso ni causa clara, ya no reintenta solo.
        assert_eq!(r.despues_de_cortar(&POLITICA, t0 + Duration::from_secs(20), Some(SALIDA_NO_ARRANCO), false), Decision::Rendirse);
    }

    #[test]
    fn solo_se_reintenta_si_el_demonio_se_fue_o_avisó() {
        let t0 = std::time::Instant::now();
        let nuevo = || Reconexion::default();
        // Se cayó la conexión sin aviso (el demonio murió o lo reiniciaron): también se reintenta.
        assert!(matches!(nuevo().despues_de_cortar(&POLITICA, t0, Some(SALIDA_DEMONIO_CERRO), false), Decision::Reintentar { .. }));
        // Otra ventana ya conectada, o cierre limpio nuestro, o el puente que no arranca: no.
        assert_eq!(nuevo().despues_de_cortar(&POLITICA, t0, Some(SALIDA_RECHAZADA), false), Decision::Rendirse);
        assert_eq!(nuevo().despues_de_cortar(&POLITICA, t0, Some(SALIDA_OK), false), Decision::Rendirse);
        assert_eq!(nuevo().despues_de_cortar(&POLITICA, t0, Some(SALIDA_NO_ARRANCO), false), Decision::Rendirse);
        assert_eq!(nuevo().despues_de_cortar(&POLITICA, t0, Some(1), false), Decision::Rendirse);
        // Con aviso de relevo reintenta sea cual sea la causa del corte (wsl.exe puede salir con cualquier código).
        assert!(matches!(nuevo().despues_de_cortar(&POLITICA, t0, Some(1), true), Decision::Reintentar { .. }));
        // Y con aviso pero otra ventana ya conectada, no.
        assert_eq!(nuevo().despues_de_cortar(&POLITICA, t0, Some(SALIDA_RECHAZADA), true), Decision::Rendirse);
        // Al recibir tramas del demonio nuevo el episodio termina y el siguiente cuenta desde cero.
        let mut r = nuevo();
        r.despues_de_cortar(&POLITICA, t0, Some(SALIDA_DEMONIO_CERRO), true);
        r.reconectada();
        assert!(!r.en_curso());
    }

    /// Un «puente» de mentira: un guion de sh que escribe tramas ya hechas y vuelca a un archivo lo que recibe.
    fn puente_falso(guion: &str) -> std::io::Result<std::process::Child> {
        Command::new("sh").arg("-c").arg(guion).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()
    }

    fn eventos_hasta(rx: &async_channel::Receiver<Evento>, plazo: Duration, f: impl Fn(&Evento) -> bool) -> Option<Evento> {
        let fin = std::time::Instant::now() + plazo;
        while std::time::Instant::now() < fin {
            match rx.try_recv() {
                Ok(e) if f(&e) => return Some(e),
                Ok(_) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        None
    }

    #[test]
    fn la_conexion_se_reengancha_tras_un_relevo_y_entrega_lo_tecleado() {
        let dir = std::env::temp_dir().join(format!("dakwin-conexion-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let recibido = dir.join("recibido");
        let _ = std::fs::remove_file(&recibido);
        let n = std::sync::atomic::AtomicU32::new(0);
        let r = recibido.display().to_string();
        // Primer puente: manda `Datos` del panel 1, el aviso `Relevo` (tipo 210) y se corta con código 5.
        // Segundo: manda una `Lista` (tipo 6) y se queda leyendo; lo que reciba queda en `recibido`.
        let lanzador = move || {
            if n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                puente_falso("printf '\\000\\001\\000\\000\\000\\002\\000\\000\\000hi'; printf '\\322\\000\\000\\000\\000\\000\\000\\000\\000'; sleep 0.2; exit 5")
            } else {
                // `wsl.exe` tarda en arrancar: mientras tanto no hay a quién escribir y lo tecleado se guarda.
                std::thread::sleep(Duration::from_millis(400));
                puente_falso(&format!("printf '\\006\\000\\000\\000\\000\\002\\000\\000\\000[]'; cat > {r}"))
            }
        };
        let politica = Politica { reintento: Duration::from_millis(20), limite: Duration::from_secs(5) };
        let c = Conexion::con_lanzador(politica, lanzador).expect("lanza");
        let rx = c.eventos();
        let plazo = Duration::from_secs(5);
        assert!(eventos_hasta(&rx, plazo, |e| matches!(e, Evento::Trama(t) if t.tipo == Tipo::Datos)).is_some());
        assert!(eventos_hasta(&rx, plazo, |e| matches!(e, Evento::Trama(t) if t.tipo == Tipo::Relevo)).is_some(), "sin el aviso de relevo");
        // Lo que se teclea durante el corte se guarda y se entrega al reconectar, en orden.
        std::thread::sleep(Duration::from_millis(300));
        c.enviar(datos(1, b"ls"));
        c.enviar(datos(1, b" -la\n"));
        assert!(eventos_hasta(&rx, plazo, |e| matches!(e, Evento::Reconectando)).is_some(), "sin Reconectando");
        // El orden importa: primero se avisa de la reconexión (para limpiar los paneles) y luego llegan sus tramas.
        assert!(eventos_hasta(&rx, plazo, |e| matches!(e, Evento::Reconectada)).is_some(), "sin Reconectada");
        assert!(eventos_hasta(&rx, plazo, |e| matches!(e, Evento::Trama(t) if t.tipo == Tipo::Lista)).is_some(), "sin la Lista del demonio nuevo");
        // Nunca se mostró un error por el corte.
        assert!(eventos_hasta(&rx, Duration::from_millis(300), |e| matches!(e, Evento::Fin(_))).is_none(), "el relevo no debe verse como un error");
        // Lo guardado llegó al puente nuevo, entero y en orden (tramas `Datos` del panel 1).
        let t = std::time::Instant::now();
        let mut bytes = Vec::new();
        while t.elapsed() < Duration::from_secs(5) {
            bytes = std::fs::read(&recibido).unwrap_or_default();
            if bytes.len() >= 2 * 9 + 7 + 9 + 20 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut lector = &bytes[..];
        let mut texto = Vec::new();
        while let Ok(Some(t)) = dak_trama::leer(&mut lector) {
            if t.tipo == Tipo::Control {
                continue; // el saludo de la ventana (entiende la entrega por secuencia)
            }
            assert_eq!((t.tipo, t.panel), (Tipo::Datos, 1));
            texto.extend(t.carga);
        }
        assert_eq!(texto, b"ls -la\n");
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Las tramas que contiene un archivo, como (tipo, panel, carga).
    fn tramas_de(archivo: &std::path::Path) -> Vec<(Tipo, u32, Vec<u8>)> {
        let bytes = std::fs::read(archivo).unwrap_or_default();
        let mut lector = &bytes[..];
        let mut v = Vec::new();
        while let Ok(Some(t)) = dak_trama::leer(&mut lector) {
            v.push((t.tipo, t.panel, t.carga));
        }
        v
    }

    fn esperar_tramas(archivo: &std::path::Path, n: usize) -> Vec<(Tipo, u32, Vec<u8>)> {
        let t = std::time::Instant::now();
        loop {
            let v = tramas_de(archivo);
            if v.len() >= n || t.elapsed() > Duration::from_secs(5) {
                return v;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// `printf` de una trama `Entrada` del demonio (tipo 212, panel 0) con ese JSON.
    fn entrada(json: &str) -> String {
        format!("printf '\\324\\000\\000\\000\\000\\{:03o}\\000\\000\\000%s' '{}'", json.len(), json)
    }

    #[test]
    fn al_aviso_de_relevo_la_ventana_acusa_y_guarda_lo_que_se_teclee_despues() {
        let dir = std::env::temp_dir().join(format!("dakwin-acuse-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (f1, f2) = (dir.join("puente1"), dir.join("puente2"));
        let _ = (std::fs::remove_file(&f1), std::fs::remove_file(&f2));
        let n = std::sync::atomic::AtomicU32::new(0);
        let (a, b) = (f1.display().to_string(), f2.display().to_string());
        // Primer puente: saluda (época 1, panel 1 sin aceptar nada), apunta lo que recibe, avisa del relevo (tipo 210) a los
        // 300 ms y se corta con código 5. Segundo: saluda diciendo que aceptó 5 bytes y apunta lo que recibe.
        let lanzador = move || {
            if n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                puente_falso(&format!("{}; exec 3<&0; cat <&3 > {a} 2>/dev/null & sleep 0.3; printf '\\322\\000\\000\\000\\000\\000\\000\\000\\000'; sleep 0.8; exit 5", entrada(r#"{"epoca":1,"paneles":[[1,0]]}"#)))
            } else {
                puente_falso(&format!("{}; cat > {b}", entrada(r#"{"epoca":1,"paneles":[[1,5]]}"#)))
            }
        };
        let politica = Politica { reintento: Duration::from_millis(20), limite: Duration::from_secs(5) };
        let c = Conexion::con_lanzador(politica, lanzador).expect("lanza");
        let rx = c.eventos();
        std::thread::sleep(Duration::from_millis(100)); // el saludo del demonio ya llegó
        c.enviar(datos(1, b"antes"));
        assert!(eventos_hasta(&rx, Duration::from_secs(5), |e| matches!(e, Evento::Trama(t) if t.tipo == Tipo::Relevo)).is_some(), "sin el aviso de relevo");
        // Lo tecleado tras el aviso no se escribe en el puente que se va a cortar: se guarda para el nuevo.
        c.enviar(datos(1, b"despues"));
        assert!(eventos_hasta(&rx, Duration::from_secs(5), |e| matches!(e, Evento::Reconectada)).is_some(), "sin Reconectada");
        // El puente viejo recibió el saludo de la ventana, lo anterior al aviso (con su posición) y el acuse, y nada más.
        let viejo = esperar_tramas(&f1, 3);
        let tipos: Vec<(Tipo, Vec<u8>)> = viejo.iter().map(|(t, _, c)| (*t, c.clone())).collect();
        assert_eq!(tipos.len(), 3, "{viejo:?}");
        assert_eq!(tipos[0].0, Tipo::Control);
        assert_eq!((tipos[1].0, dak_trama::secuencia::leer_datos_sec(&tipos[1].1)), (Tipo::DatosSec, Some((0, &b"antes"[..]))));
        assert_eq!(tipos[2], (Tipo::RelevoListo, vec![]));
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(tramas_de(&f1).len(), 3, "se escribió en el puente que se iba a cortar: {:?}", tramas_de(&f1));
        // El nuevo dijo haber aceptado 5 bytes («antes»): recibe «despues» a partir del 5.
        let nuevo = esperar_tramas(&f2, 2);
        assert_eq!(nuevo[0].0, Tipo::Control);
        assert_eq!((nuevo[1].0, nuevo[1].1, dak_trama::secuencia::leer_datos_sec(&nuevo[1].2)), (Tipo::DatosSec, 1, Some((5, &b"despues"[..]))));
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lo_que_el_demonio_no_acepto_se_reenvia_y_lo_aceptado_no() {
        let dir = std::env::temp_dir().join(format!("dakwin-reenvio-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f2 = dir.join("puente2");
        let _ = std::fs::remove_file(&f2);
        let n = std::sync::atomic::AtomicU32::new(0);
        let b = f2.display().to_string();
        // Primer puente: saluda y muere (sin aviso) a los 400 ms con código 5. Segundo: dice haber aceptado 3 de los 6 bytes.
        let lanzador = move || {
            if n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                puente_falso(&format!("{}; cat > /dev/null & sleep 0.4; exit 5", entrada(r#"{"epoca":9,"paneles":[[1,0]]}"#)))
            } else {
                puente_falso(&format!("{}; cat > {b}", entrada(r#"{"epoca":9,"paneles":[[1,3]]}"#)))
            }
        };
        let politica = Politica { reintento: Duration::from_millis(20), limite: Duration::from_secs(5) };
        let c = Conexion::con_lanzador(politica, lanzador).expect("lanza");
        std::thread::sleep(Duration::from_millis(100));
        c.enviar(datos(1, b"abcdef"));
        let v = esperar_tramas(&f2, 2);
        assert_eq!(v[0].0, Tipo::Control);
        assert_eq!((v[1].0, dak_trama::secuencia::leer_datos_sec(&v[1].2)), (Tipo::DatosSec, Some((3, &b"def"[..]))), "{v:?}");
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn un_demonio_de_otra_epoca_no_recibe_lo_guardado() {
        let dir = std::env::temp_dir().join(format!("dakwin-epoca-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f2 = dir.join("puente2");
        let _ = std::fs::remove_file(&f2);
        let n = std::sync::atomic::AtomicU32::new(0);
        let b = f2.display().to_string();
        let lanzador = move || {
            if n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                puente_falso(&format!("{}; cat > /dev/null & sleep 0.4; exit 5", entrada(r#"{"epoca":1,"paneles":[[1,0]]}"#)))
            } else {
                // Un demonio recién arrancado (otra época): el panel 1 de ahora no es el de antes.
                puente_falso(&format!("{}; cat > {b}", entrada(r#"{"epoca":2,"paneles":[[1,0]]}"#)))
            }
        };
        let politica = Politica { reintento: Duration::from_millis(20), limite: Duration::from_secs(5) };
        let c = Conexion::con_lanzador(politica, lanzador).expect("lanza");
        std::thread::sleep(Duration::from_millis(100));
        c.enviar(datos(1, b"secreto"));
        std::thread::sleep(Duration::from_millis(1500));
        // Lo descartado se avisa (la tostada), no se pierde en silencio.
        let rx = c.eventos();
        assert!(eventos_hasta(&rx, Duration::from_secs(3), |e| matches!(e, Evento::EntradaPerdida)).is_some(), "se descartó entrada de otra época sin avisar");
        let v = tramas_de(&f2);
        assert!(v.iter().all(|(t, ..)| *t == Tipo::Control), "se reenvió entrada a un demonio de otra época: {v:?}");
        assert!(!v.is_empty(), "debía al menos saludar");
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn si_el_bufer_de_reenvio_se_desborda_la_ventana_lo_dice() {
        let c = Conexion::con_lanzador(Politica::default(), || puente_falso("sleep 4")).expect("lanza");
        let rx = c.eventos();
        // Sin saludo del demonio, lo tecleado se guarda; un pegado enorme no cabe en el búfer del panel (64 KB).
        c.enviar(datos(1, &vec![b'p'; 70_000]));
        assert!(eventos_hasta(&rx, Duration::from_secs(3), |e| matches!(e, Evento::EntradaPerdida)).is_some(), "sin aviso de entrada perdida");
        drop(c);
    }

    #[test]
    fn una_pausa_por_aviso_sin_cancelacion_se_levanta_sola_a_los_3_segundos() {
        let dir = std::env::temp_dir().join(format!("dakwin-pausa-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f1 = dir.join("puente1");
        let _ = std::fs::remove_file(&f1);
        let a = f1.display().to_string();
        // Aviso de relevo que nunca se cancela ni se cumple: el demonio sigue ahí.
        let c = Conexion::con_lanzador(Politica::default(), move || {
            puente_falso(&format!("{}; exec 3<&0; cat <&3 > {a} 2>/dev/null & sleep 0.2; printf '\\322\\000\\000\\000\\000\\000\\000\\000\\000'; sleep 8", entrada(r#"{"epoca":1,"paneles":[[1,0]]}"#)))
        })
        .expect("lanza");
        let rx = c.eventos();
        assert!(eventos_hasta(&rx, Duration::from_secs(5), |e| matches!(e, Evento::Trama(t) if t.tipo == Tipo::Relevo)).is_some());
        c.enviar(datos(1, b"tecla"));
        std::thread::sleep(Duration::from_millis(1500));
        assert!(tramas_de(&f1).iter().all(|(t, ..)| *t != Tipo::DatosSec), "durante la pausa no se escribe");
        // A los 3 s de la pausa se levanta sola y entrega lo guardado.
        let t = std::time::Instant::now();
        let v = loop {
            let v = tramas_de(&f1);
            if v.iter().any(|(t, ..)| *t == Tipo::DatosSec) || t.elapsed() > Duration::from_secs(4) {
                break v;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let sec: Vec<_> = v.iter().filter(|(t, ..)| *t == Tipo::DatosSec).collect();
        assert_eq!(sec.len(), 1, "{v:?}");
        assert_eq!(dak_trama::secuencia::leer_datos_sec(&sec[0].2), Some((0, &b"tecla"[..])));
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn si_el_relevo_se_cancela_lo_guardado_se_entrega_al_mismo_puente() {
        let dir = std::env::temp_dir().join(format!("dakwin-cancela-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("puente");
        let _ = std::fs::remove_file(&f);
        let r = f.display().to_string();
        // Aviso de relevo, y 400 ms después su cancelación.
        let c = Conexion::con_lanzador(Politica::default(), move || {
            puente_falso(&format!("{}; exec 3<&0; cat <&3 > {r} 2>/dev/null & sleep 0.2; printf '\\322\\000\\000\\000\\000\\000\\000\\000\\000'; sleep 0.4; printf '\\322\\000\\000\\000\\000\\011\\000\\000\\000cancelado'; sleep 1.5", entrada(r#"{"epoca":1,"paneles":[[1,0]]}"#)))
        })
        .expect("lanza");
        let rx = c.eventos();
        assert!(eventos_hasta(&rx, Duration::from_secs(5), |e| matches!(e, Evento::Trama(t) if t.tipo == Tipo::Relevo && t.carga.is_empty())).is_some());
        c.enviar(datos(1, b"x"));
        assert!(eventos_hasta(&rx, Duration::from_secs(5), |e| matches!(e, Evento::Trama(t) if t.tipo == Tipo::Relevo && t.carga == RELEVO_CANCELADO)).is_some());
        let v = esperar_tramas(&f, 3);
        let tipos: Vec<Tipo> = v.iter().map(|(t, ..)| *t).collect();
        assert_eq!(tipos, vec![Tipo::Control, Tipo::RelevoListo, Tipo::DatosSec], "{v:?}");
        assert_eq!(dak_trama::secuencia::leer_datos_sec(&v[2].2), Some((0, &b"x"[..])));
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sin_aviso_ni_causa_de_reintento_se_muestra_el_fin() {
        // Un puente que sale con otro código sin avisar: es un error de verdad, no un relevo.
        let c = Conexion::con_lanzador(Politica::default(), || puente_falso("exit 1")).expect("lanza");
        let rx = c.eventos();
        let fin = eventos_hasta(&rx, Duration::from_secs(5), |e| matches!(e, Evento::Fin(_)));
        assert!(fin.is_some(), "debía terminar con un Fin");
        assert!(eventos_hasta(&rx, Duration::from_millis(200), |e| matches!(e, Evento::Reconectando)).is_none());
    }

    #[test]
    fn si_el_demonio_no_vuelve_en_el_limite_se_acaba_con_un_fin() {
        // Aviso de relevo y luego ningún puente vuelve a arrancar: tras el límite, el error de siempre.
        let n = std::sync::atomic::AtomicU32::new(0);
        let lanzador = move || {
            if n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                puente_falso("printf '\\322\\000\\000\\000\\000\\000\\000\\000\\000'; exit 5")
            } else {
                puente_falso("echo 'dakd no arrancó' >&2; exit 3")
            }
        };
        let politica = Politica { reintento: Duration::from_millis(20), limite: Duration::from_millis(400) };
        let c = Conexion::con_lanzador(politica, lanzador).expect("lanza");
        let rx = c.eventos();
        assert!(eventos_hasta(&rx, Duration::from_secs(5), |e| matches!(e, Evento::Reconectando)).is_some());
        let fin = eventos_hasta(&rx, Duration::from_secs(5), |e| matches!(e, Evento::Fin(_))).expect("sin Fin tras el límite");
        let Evento::Fin(m) = fin else { unreachable!() };
        assert!(m.contains("dakd no arrancó"), "{m}");
    }

    #[test]
    fn un_relevo_cancelado_no_provoca_reconexion_aunque_la_conexion_caiga_despues() {
        // El demonio avisó (Relevo) y luego canceló: el siguiente corte, por otra causa, es un error normal.
        let c = Conexion::con_lanzador(Politica::default(), || {
            puente_falso("printf '\\322\\000\\000\\000\\000\\011\\000\\000\\000cancelado'; sleep 0.1; exit 1")
        })
        .expect("lanza");
        let rx = c.eventos();
        assert!(eventos_hasta(&rx, Duration::from_secs(5), |e| matches!(e, Evento::Fin(_))).is_some());
    }
}

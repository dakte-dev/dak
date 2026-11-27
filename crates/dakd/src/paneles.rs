//! Paneles propiedad del demonio: shell en PTY, búfer circular y control de flujo por créditos.

use dak_proto::{PanelEstado, TipoAgente};
use dak_trama::{PanelVivo, PedidoAbrir, Tamano, Tipo, Trama, CREDITO_INICIAL};
use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::sync::mpsc::Sender;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::thread;
use std::time::{Duration, Instant};

use crate::modos::Rastreador;
use crate::volcado::{Blob, PanelMinimo, PanelResto};

/// Tamaño del búfer circular por panel y tope de salida pendiente de enviar.
const TOPE: usize = 256 * 1024;
/// Máximo de bytes por trama `Datos`.
const TROZO: usize = 64 * 1024;
/// Tope de la cola de escritura por panel.
const TOPE_ENTRADA: usize = 1 << 20;
/// Lo más que una conexión con secuencia puede saltar sobre lo aceptado (con la señal de salto): más es un error de protocolo.
const MAX_HUECO: u64 = 1 << 30;
/// Intervalo mínimo entre avisos de descarte por panel.
const AVISO_CADA: Duration = Duration::from_secs(5);
const GRACIA_SIGKILL: Duration = Duration::from_secs(2);
/// Paneles muertos que se conservan (búfer y datos de `Lista`); al pasar de aquí se descarta el más antiguo.
const MAX_MUERTOS: usize = 16;
/// Cada cuánto el lector mira si lo cerraron mientras espera datos del PTY.
const SONDEO_LECTOR_MS: i32 = 1000;
/// Cada cuánto se vuelve a mirar qué corre en primer plano en cada panel vivo.
const REVISAR_AGENTE: Duration = Duration::from_secs(2);
/// Lo que se lee de `/proc/<pid>/cmdline` para reconocer un agente lanzado con Node o Bun.
const MAX_CMDLINE: u64 = 4096;
/// Orden de muerte global: permite descartar primero el muerto más antiguo.
static SECUENCIA_MUERTE: AtomicU64 = AtomicU64::new(0);

struct Estado {
    /// Anillo de `TOPE` bytes con la salida más reciente; lo pendiente de enviar es una vista sobre él.
    anillo: Vec<u8>,
    /// Bytes totales escritos en el anillo desde el inicio.
    total: u64,
    /// Bytes totales ya enviados a la ventana (`total - enviado <= TOPE`).
    enviado: u64,
    credito: u32,
    /// Sin ventana conectada no hay contrapresión: lo nuevo solo se anota en el anillo.
    conectada: bool,
    eof: bool,
    cerrado: bool,
    vivo: bool,
    codigo: Option<i32>,
    /// El vigía ya recogió al hijo: su pid puede reutilizarse, así que no se le envían señales.
    recogido: bool,
    /// Posición en el orden de muerte (0 mientras vive).
    muerte: u64,
    /// Modos de terminal activados por el programa del panel (se reenvían tras el anillo al reenganchar).
    modos: Rastreador,
    /// Panel heredado de un relevo cuyo arranque aún no se ha dado por bueno: lector y vigía no tocan el PTY (si el
    /// arranque falla y se vuelve al demonio anterior, no se ha perdido ni una salida ni un código de salida).
    retenido: bool,
}

impl Estado {
    fn nuevo() -> Self {
        Estado {
            anillo: vec![0u8; TOPE],
            total: 0,
            enviado: 0,
            credito: CREDITO_INICIAL,
            conectada: true,
            eof: false,
            cerrado: false,
            vivo: true,
            codigo: None,
            recogido: false,
            muerte: 0,
            modos: Rastreador::default(),
            retenido: false,
        }
    }

    fn pendiente(&self) -> usize {
        (self.total - self.enviado) as usize
    }

    fn agregar(&mut self, datos: &[u8]) {
        // Copia por trozos (como mucho dos: hasta el final del anillo y desde el principio), no byte a byte.
        let mut resto = datos;
        while !resto.is_empty() {
            let i = (self.total % TOPE as u64) as usize;
            let n = resto.len().min(TOPE - i);
            self.anillo[i..i + n].copy_from_slice(&resto[..n]);
            self.total += n as u64;
            resto = &resto[n..];
        }
    }

    /// Repone el anillo de un volcado: `total` es la posición absoluta del final y `anillo` los últimos bytes. Lo
    /// repuesto cuenta como ya enviado (la ventana que se reengancha recibe el anillo entero).
    fn restaurar_anillo(&mut self, total: u64, anillo: &[u8]) {
        let anillo = &anillo[anillo.len().saturating_sub(TOPE)..];
        self.total = total.saturating_sub(anillo.len() as u64);
        self.agregar(anillo);
        self.enviado = self.total;
    }

    /// Copia `n` bytes del anillo a partir de la posición absoluta `desde`.
    fn copiar(&self, desde: u64, n: usize) -> Vec<u8> {
        let mut v = Vec::with_capacity(n);
        let i = (desde % TOPE as u64) as usize;
        let primero = n.min(TOPE - i);
        v.extend_from_slice(&self.anillo[i..i + primero]);
        v.extend_from_slice(&self.anillo[..n - primero]);
        v
    }
}

struct Compartido {
    estado: Mutex<Estado>,
    cv: Condvar,
    id: u32,
    salida: Sender<Trama>,
}

impl Compartido {
    fn bloquear(&self) -> MutexGuard<'_, Estado> {
        self.estado.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Envía lo pendiente que el crédito permita. Se llama con el cerrojo tomado, así el orden se conserva.
    fn vaciar(&self, e: &mut Estado) {
        if !e.conectada {
            e.enviado = e.total; // nadie escucha: se descarta lo pendiente (queda en el anillo)
            return;
        }
        while e.credito > 0 && e.pendiente() > 0 {
            let n = (e.credito as usize).min(e.pendiente()).min(TROZO);
            let carga = e.copiar(e.enviado, n);
            e.enviado += n as u64;
            e.credito -= n as u32;
            let _ = self.salida.send(Trama { tipo: Tipo::Datos, panel: self.id, carga });
        }
    }
}

/// Puerta del relevo. Los hilos que leen o recogen un PTY (lector, vigía) pasan por ella en lectura mientras
/// mueven un dato del PTY al anillo; el relevo la toma en escritura antes de volcar, así ningún byte queda en
/// el aire entre `read` y el anillo cuando el proceso se reemplaza (`execve`).
pub static PUERTA: RwLock<()> = RwLock::new(());

fn puerta_leer() -> RwLockReadGuard<'static, ()> {
    PUERTA.read().unwrap_or_else(|e| e.into_inner())
}

/// Cola acotada hacia el PTY; un hilo la vuelca para que `escribir` nunca bloquee.
struct Entrada {
    cola: Mutex<ColaEntrada>,
    cv: Condvar,
}

struct ColaEntrada {
    bytes: VecDeque<u8>,
    cerrada: bool,
    /// El relevo está volcando: el escritor no toma más bytes de la cola (siguen en ella).
    congelada: bool,
    /// El escritor está dentro de una llamada a `write` (y de anotar lo escrito): la cola solo es la verdad exacta de
    /// «lo que falta por entregar al PTY» cuando esto es `false`.
    en_vuelo: bool,
    /// Bytes de entrada de la ventana aceptados desde que existe el panel (escritos al PTY o en `bytes`): la cuenta
    /// que la ventana usa para reenviar lo que se perdió en un corte. Viaja en el volcado del relevo.
    consumida: u64,
    /// Con secuencia: descarté entrada de este panel (no cupo en la cola, o llegó con un hueco): la ventana debe reenviar
    /// desde `consumida` (se lo dice el próximo `Entrada`).
    reenviar: bool,
}

impl Entrada {
    fn nueva() -> Arc<Entrada> {
        Arc::new(Entrada {
            cola: Mutex::new(ColaEntrada { bytes: VecDeque::with_capacity(4096), cerrada: false, congelada: false, en_vuelo: false, consumida: 0, reenviar: false }),
            cv: Condvar::new(),
        })
    }

    fn cola(&self) -> MutexGuard<'_, ColaEntrada> {
        self.cola.lock().unwrap_or_else(|x| x.into_inner())
    }
}

/// Lo que se espera, como mucho, a que los escritores cedan antes de volcar la entrada pendiente. Con escritura no
/// bloqueante una llamada dura microsegundos: si pasa de esto, el relevo se aborta (nunca se hace `execve` con un
/// escritor a media llamada).
const ESPERA_ESCRITORES: Duration = Duration::from_secs(5);
/// Cada cuánto el escritor, con el PTY lleno, mira si lo congelan.
const SONDEO_ESCRITOR_MS: i32 = 100;

/// Si es `true`, soltar los paneles no mata a sus hijos ni cierra nada: el arranque heredado de un relevo falló y se
/// va a volver al demonio anterior con los mismos descriptores.
pub static CONSERVAR_AL_CAER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Descriptor del maestro del PTY. Es propio de dakd (un `dup` del de `portable-pty`, o el heredado de un
/// relevo): así es el mismo código para un panel nuevo y para uno heredado.
struct MaestroFd(OwnedFd);

impl MaestroFd {
    fn resize(&self, t: Tamano) {
        let ws = libc::winsize { ws_row: t.filas, ws_col: t.cols, ws_xpixel: 0, ws_ypixel: 0 };
        // SAFETY: ioctl con un `winsize` válido sobre un descriptor que poseemos.
        unsafe { libc::ioctl(self.0.as_raw_fd(), libc::TIOCSWINSZ as _, &ws) };
    }

    /// Grupo de procesos en primer plano del PTY.
    fn grupo_en_primer_plano(&self) -> Option<i32> {
        // SAFETY: llamada de sistema sobre un descriptor que poseemos.
        let g = unsafe { libc::tcgetpgrp(self.0.as_raw_fd()) };
        (g > 0).then_some(g)
    }

    fn duplicar(&self) -> io::Result<OwnedFd> {
        duplicar_fd(self.0.as_raw_fd())
    }
}

/// `dup` con `FD_CLOEXEC` (el `dup` normal lo quita y los hijos heredarían el descriptor).
fn duplicar_fd(fd: i32) -> io::Result<OwnedFd> {
    // SAFETY: `fcntl(F_DUPFD_CLOEXEC)` devuelve un descriptor nuevo que pasa a ser nuestro.
    let n = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(n) })
}

/// Maestro del PTY; el vigía lo suelta cuando el hijo muere y ya no hay nada pendiente.
type Maestro = Arc<Mutex<Option<MaestroFd>>>;

struct PanelPty {
    master: Maestro,
    entrada: Arc<Entrada>,
    ultimo_aviso: Option<Instant>,
    comp: Arc<Compartido>,
    pid: Option<u32>,
    titulo: Option<String>,
    cwd: String,
    /// Proyecto (slug) con la que se abrió el panel.
    proyecto: Option<String>,
    /// Último agente visto en primer plano y cuándo.
    agente: Option<(TipoAgente, Instant)>,
}

pub struct Paneles {
    salida: Sender<Trama>,
    paneles: HashMap<u32, PanelPty>,
    siguiente: u32,
    conectada: bool,
}

/// Lo que el relevo vuelca de los paneles.
pub struct VolcadoPaneles {
    pub minimos: Vec<PanelMinimo>,
    pub restos: Vec<PanelResto>,
    pub blobs: Vec<u8>,
    pub siguiente: u32,
}

/// Espera a que el hijo cambie de estado SIN recogerlo (así se puede recoger con las cerraduras tomadas).
/// `false` si no es hijo nuestro (otro ya lo recogió, o nunca lo fue).
fn esperar_hijo(pid: i32) -> bool {
    loop {
        // SAFETY: `siginfo_t` es de solo salida; `waitid` con WNOWAIT no modifica al hijo.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let r = unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT) };
        if r == 0 {
            return true;
        }
        if io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return false;
        }
    }
}

/// Recoge al hijo ya terminado (no espera) y devuelve su código de salida, como `portable-pty`: el código si
/// salió solo, 1 si lo mató una señal. `None` si no hay nada que recoger.
fn recoger_hijo(pid: i32) -> Option<i32> {
    let mut st: i32 = 0;
    loop {
        // SAFETY: `st` es un entero válido donde `waitpid` escribe el estado.
        let r = unsafe { libc::waitpid(pid, &mut st, 0) };
        if r == pid {
            return Some(if libc::WIFEXITED(st) { libc::WEXITSTATUS(st) } else { 1 });
        }
        if r < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        return None;
    }
}

/// Arranca lector, vigía y escritor de un panel sobre su maestro (nuevo o heredado de un relevo). Devuelve su
/// cola de entrada y el maestro compartido.
fn arrancar_hilos(comp: &Arc<Compartido>, maestro_fd: MaestroFd, pid: Option<u32>) -> io::Result<(Arc<Entrada>, Maestro)> {
    let mut lector = File::from(maestro_fd.duplicar()?);
    let escritor = File::from(maestro_fd.duplicar()?);
    // Escritura no bloqueante (el indicador es del descriptorr de archivo abierto, no del número: lo comparten los
    // duplicados; el lector lo tolera). Así el escritor nunca queda bloqueado dentro de `write`.
    {
        let fd = escritor.as_raw_fd();
        // SAFETY: fcntl sobre un descriptor abierto nuestro.
        unsafe { libc::fcntl(fd, libc::F_SETFL, libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK) };
    }
    // Descriptor propio para esperar datos con `poll` y poder soltar el hilo aunque un nieto retenga el PTY.
    let sondeo = maestro_fd.duplicar()?;
    let entrada = Entrada::nueva();
    let maestro: Maestro = Arc::new(Mutex::new(Some(maestro_fd)));

    // Lector: siempre llena el búfer; deja de leer el PTY si lo pendiente llega al tope.
    let c = comp.clone();
    thread::spawn(move || {
        let mut buf = [0u8; 16 * 1024];
        loop {
            let max = {
                let mut e = c.bloquear();
                while (e.pendiente() >= TOPE || e.retenido) && !e.cerrado {
                    e = c.cv.wait(e).unwrap_or_else(|x| x.into_inner());
                }
                if e.cerrado {
                    break;
                }
                (TOPE - e.pendiente()).min(buf.len())
            };
            let mut pfd = libc::pollfd { fd: sondeo.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            let r = unsafe { libc::poll(&mut pfd, 1, SONDEO_LECTOR_MS) };
            if r <= 0 {
                if c.bloquear().cerrado {
                    break;
                }
                continue;
            }
            // Desde que se lee hasta que se anota en el anillo, la puerta del relevo está abierta en lectura.
            let _puerta = puerta_leer();
            match lector.read(&mut buf[..max]) {
                // El descriptor es no bloqueante (lo comparte el escritor): sin datos todavía, a esperar de nuevo.
                Err(x) if matches!(x.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => continue,
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let mut e = c.bloquear();
                    e.agregar(&buf[..n]);
                    e.modos.alimentar(&buf[..n]);
                    c.vaciar(&mut e);
                    drop(e);
                    c.cv.notify_all();
                }
            }
        }
        c.bloquear().eof = true;
        c.cv.notify_all();
    });

    // Vigía: espera al hijo (un nieto puede retener el PTY, por eso no se depende del EOF).
    if let Some(pid) = pid {
        let (c, en, ma) = (comp.clone(), entrada.clone(), maestro.clone());
        thread::spawn(move || {
            let es_hijo = esperar_hijo(pid as i32);
            {
                // Heredado y aún retenido: no se recoge al hijo hasta dar el arranque por bueno.
                let mut e = c.bloquear();
                while e.retenido && !e.cerrado {
                    e = c.cv.wait(e).unwrap_or_else(|x| x.into_inner());
                }
            }
            let (mut e, codigo) = {
                // Recoger y anotar la muerte va junto y bajo la puerta del relevo: o lo ve el volcado entero o nada.
                let _puerta = puerta_leer();
                let mut e = c.bloquear();
                let codigo = if es_hijo { recoger_hijo(pid as i32).unwrap_or(-1) } else { -1 };
                // La muerte se refleja en `lista()` de inmediato, haya crédito o no.
                e.vivo = false;
                e.recogido = true;
                e.muerte = SECUENCIA_MUERTE.fetch_add(1, Ordering::SeqCst) + 1;
                e.codigo = Some(codigo);
                (e, codigo)
            };
            // Breve margen para que el lector recoja lo último que dejó el hijo.
            e = c.cv.wait_timeout_while(e, Duration::from_millis(200), |e| !e.eof).unwrap_or_else(|x| x.into_inner()).0;
            // `Salida` va después de los datos pendientes, cuando haya crédito para ellos.
            while e.pendiente() > 0 && !e.cerrado {
                e = c.cv.wait(e).unwrap_or_else(|x| x.into_inner());
            }
            if !e.cerrado {
                let _ = c.salida.send(Trama { tipo: Tipo::Salida, panel: c.id, carga: codigo.to_le_bytes().to_vec() });
            }
            // Entregado o descartado lo pendiente: se liberan hilos y descriptores. Solo queda el
            // búfer (en `Estado`) y los datos de `Lista`.
            e.cerrado = true;
            drop(e);
            c.cv.notify_all();
            en.cola().cerrada = true;
            en.cv.notify_all();
            drop(ma.lock().unwrap_or_else(|x| x.into_inner()).take());
        });
    }

    // Escritor: vuelca la cola al PTY con escritura no bloqueante y cuenta exacta de lo escrito. La cola nunca pierde
    // un byte hasta que `write` dice que lo entregó, así que lo no entregado (resto de un trozo y cola) es justo lo que
    // el relevo vuelca. Entre llamadas a `write` cede: si piden parar (`congelada`), no vuelve a escribir.
    let en = entrada.clone();
    thread::spawn(move || {
        let fd = escritor.as_raw_fd();
        let mut trozo = [0u8; 4096];
        loop {
            let n = {
                let mut g = en.cola();
                while (g.bytes.is_empty() || g.congelada) && !g.cerrada {
                    g = en.cv.wait(g).unwrap_or_else(|x| x.into_inner());
                }
                if g.cerrada {
                    break;
                }
                let n = g.bytes.len().min(trozo.len());
                let (a, b) = g.bytes.as_slices();
                let de_a = n.min(a.len());
                trozo[..de_a].copy_from_slice(&a[..de_a]);
                trozo[de_a..n].copy_from_slice(&b[..n - de_a]);
                g.en_vuelo = true;
                n
            };
            // SAFETY: `trozo[..n]` es memoria válida y `fd` un descriptor abierto mientras viva `escritor`.
            let r = unsafe { libc::write(fd, trozo.as_ptr().cast(), n) };
            let error = (r < 0).then(|| io::Error::last_os_error().raw_os_error().unwrap_or(0));
            {
                let mut g = en.cola();
                g.bytes.drain(..r.max(0) as usize);
                g.en_vuelo = false;
            }
            en.cv.notify_all();
            match error {
                None => {}
                Some(libc::EINTR) => {}
                Some(libc::EAGAIN) => {
                    // El programa no lee: espera a que el PTY admita más (o a que lo congelen o cierren).
                    let mut pfd = libc::pollfd { fd, events: libc::POLLOUT, revents: 0 };
                    // SAFETY: un `pollfd` válido sobre un descriptor abierto.
                    unsafe { libc::poll(&mut pfd, 1, SONDEO_ESCRITOR_MS) };
                }
                Some(_) => break,
            }
        }
    });
    Ok((entrada, maestro))
}

impl Paneles {
    /// Las tramas hacia la ventana (`Datos`, `Salida`) salen por `salida`.
    pub fn new(salida: Sender<Trama>) -> Self {
        Paneles { salida, paneles: HashMap::new(), siguiente: 1, conectada: true }
    }

    /// Abre un panel; asigna id, exporta `DAK_PANE_ID` y lanza `$SHELL -l` si no hay argv.
    pub fn abrir(&mut self, p: PedidoAbrir) -> io::Result<u32> {
        self.abrir_con_eco(p, |_| None)
    }

    /// Como `abrir`, pero `eco(id)` (si devuelve una trama) se encola en el MISMO canal ordenado que
    /// los `Datos` del panel, antes de arrancar su lector: la ventana ve el eco antes que su salida.
    pub fn abrir_con_eco(&mut self, p: PedidoAbrir, eco: impl FnOnce(u32) -> Option<Trama>) -> io::Result<u32> {
        self.podar();
        let id = self.siguiente;
        let par = native_pty_system().openpty(tam_pty(p.tam)).map_err(|e| io::Error::other(e.to_string()))?;
        let mut cmd = match p.argv.as_deref() {
            Some([prog, args @ ..]) => {
                let mut c = CommandBuilder::new(prog);
                c.args(args);
                c
            }
            _ => {
                let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into());
                let mut c = CommandBuilder::new(shell);
                c.arg("-l");
                c
            }
        };
        cmd.env("DAK_PANE_ID", id.to_string());
        let cwd = match &p.cwd {
            Some(d) => expandir_tilde(d, std::env::var("HOME").ok().as_deref()),
            None => std::env::current_dir().map(|d| d.display().to_string()).unwrap_or_default(),
        };
        if p.cwd.is_some() {
            cmd.cwd(&cwd);
        }
        let hijo = par.slave.spawn_command(cmd).map_err(|e| io::Error::other(e.to_string()))?;
        drop(par.slave);
        // El maestro es de dakd: un `dup` propio (con CLOEXEC); el de `portable-pty` se suelta al final.
        let raw = par.master.as_raw_fd().ok_or_else(|| io::Error::other("el PTY no tiene descriptor"))?;
        let maestro_fd = MaestroFd(duplicar_fd(raw)?);
        let pid = hijo.process_id();
        // El vigía recoge al hijo con `waitpid` directo (también el heredado en un relevo): el objeto se suelta.
        drop(hijo);
        drop(par.master);
        self.siguiente += 1;
        let inicial = {
            let mut e = Estado::nuevo();
            e.conectada = self.conectada;
            e
        };
        let comp = Arc::new(Compartido { estado: Mutex::new(inicial), cv: Condvar::new(), id, salida: self.salida.clone() });
        if let Some(t) = eco(id) {
            let _ = self.salida.send(t);
        }
        let (entrada, maestro) = arrancar_hilos(&comp, maestro_fd, pid)?;
        self.paneles.insert(id, PanelPty { master: maestro, entrada, ultimo_aviso: None, comp, pid, titulo: p.titulo, cwd, proyecto: p.proyecto, agente: None });
        Ok(id)
    }

    /// Encola `datos` para el PTY sin bloquear. Si la cola (1 MiB) no cabe, descarta y avisa por stderr
    /// (como mucho una vez cada 5 s por panel).
    pub fn escribir(&mut self, id: u32, datos: &[u8]) {
        let Some(p) = self.paneles.get_mut(&id) else { return };
        let mut g = p.entrada.cola();
        if g.cerrada {
            return; // panel muerto o cerrado: nadie lee la cola
        }
        if g.bytes.len() + datos.len() > TOPE_ENTRADA {
            drop(g);
            if p.ultimo_aviso.map_or(true, |t| t.elapsed() >= AVISO_CADA) {
                p.ultimo_aviso = Some(Instant::now());
                eprintln!("dakd: panel {id}: cola de escritura llena, se descartan {} bytes", datos.len());
            }
            return;
        }
        g.bytes.extend(datos);
        g.consumida = g.consumida.wrapping_add(datos.len() as u64);
        drop(g);
        p.entrada.cv.notify_all();
    }

    /// Entrada con su posición (`DatosSec`): `desplazamiento` es el del primer byte en el flujo de entrada del panel.
    /// - Lo ya aceptado (un reenvío de la ventana) se descarta.
    /// - Un hueco (llega por delante de lo aceptado) solo se acepta con la señal de `salto` (la ventana ya no tiene lo que
    ///   falta); sin ella no se acepta nada y se pide reenviar.
    /// - Lo que no cabe en la cola del panel (1 MiB) NO se cuenta como aceptado: la ventana lo reenviará.
    /// `Err` si el desplazamiento es absurdo (desbordaría la cuenta o salta más de `MAX_HUECO`): error de protocolo, que
    /// cierra esa conexión; antes de tocar el panel, así ni su cerrojo ni su cuenta se envenenan.
    pub fn escribir_sec(&mut self, id: u32, desplazamiento: u64, salto: bool, datos: &[u8]) -> Result<(), String> {
        let Some(p) = self.paneles.get(&id) else { return Ok(()) };
        let mut g = p.entrada.cola();
        if g.cerrada {
            return Ok(());
        }
        let largo = datos.len() as u64;
        if desplazamiento.checked_add(largo).is_none() {
            return Err(format!("panel {id}: desplazamiento absurdo ({desplazamiento} + {largo} desborda)"));
        }
        if desplazamiento > g.consumida {
            let hueco = desplazamiento - g.consumida;
            if hueco > MAX_HUECO {
                return Err(format!("panel {id}: desplazamiento absurdo (salta {hueco} bytes sobre lo aceptado)"));
            }
            if !salto {
                g.reenviar = true;
                return Ok(());
            }
            g.consumida = desplazamiento;
        }
        let repetidos = (g.consumida - desplazamiento).min(largo) as usize;
        let nuevos = &datos[repetidos..];
        if nuevos.is_empty() {
            return Ok(());
        }
        let cabe = TOPE_ENTRADA.saturating_sub(g.bytes.len()).min(nuevos.len());
        g.bytes.extend(&nuevos[..cabe]);
        g.consumida += cabe as u64; // no desborda: `desplazamiento + largo` ya se comprobó
        if cabe < nuevos.len() {
            g.reenviar = true;
        }
        drop(g);
        p.entrada.cv.notify_all();
        Ok(())
    }

    /// `(panel, bytes de entrada aceptados)` de los paneles con vida y los paneles que piden reenvío (se limpian al leerlos):
    /// lo que dice `Entrada` a la ventana.
    pub fn entradas_y_reenvios(&self) -> (Vec<(u32, u64)>, Vec<u32>) {
        let (mut v, mut r) = (Vec::new(), Vec::new());
        for (id, p) in &self.paneles {
            let mut g = p.entrada.cola();
            if !g.cerrada {
                v.push((*id, g.consumida));
                if std::mem::take(&mut g.reenviar) {
                    r.push(*id);
                }
            }
        }
        v.sort();
        r.sort();
        (v, r)
    }

    pub fn redimensionar(&mut self, id: u32, t: Tamano) {
        if let Some(p) = self.paneles.get(&id) {
            if let Some(m) = p.master.lock().unwrap_or_else(|x| x.into_inner()).as_ref() {
                m.resize(t);
            }
        }
    }

    /// Concede `bytes` de crédito y envía lo que estaba retenido.
    pub fn credito(&mut self, id: u32, bytes: u32) {
        if let Some(p) = self.paneles.get(&id) {
            let mut e = p.comp.bloquear();
            e.credito = e.credito.saturating_add(bytes);
            p.comp.vaciar(&mut e);
            drop(e);
            p.comp.cv.notify_all();
        }
    }

    /// Quita el panel: SIGHUP al grupo y SIGKILL a los 2 s si algo sigue vivo.
    pub fn cerrar(&mut self, id: u32) {
        let Some(p) = self.paneles.remove(&id) else { return };
        let recogido = {
            let mut e = p.comp.bloquear();
            e.cerrado = true;
            p.comp.cv.notify_all();
            e.recogido
        };
        {
            p.entrada.cola().cerrada = true;
            p.entrada.cv.notify_all();
        }
        // Si el vigía ya recogió al hijo su pid puede haberse reutilizado: no se envían señales
        // (la comprobación y el `kill` van con el cerrojo tomado, que es el que toma el vigía).
        if let (Some(pid), false) = (p.pid, recogido) {
            let pgid = pid as i32; // el PTY hace setsid: el pgid es el pid del hijo
            {
                let e = p.comp.bloquear();
                if !e.recogido {
                    unsafe { libc::kill(-pgid, libc::SIGHUP) };
                }
            }
            let comp = p.comp.clone();
            thread::spawn(move || {
                thread::sleep(GRACIA_SIGKILL);
                let e = comp.bloquear();
                if !e.recogido {
                    unsafe { libc::kill(-pgid, libc::SIGKILL) };
                }
            });
        }
        // `p` se descarta aquí: se cierra el maestro del PTY.
    }

    /// Vuelca los paneles para el relevo. Hay que tener la `PUERTA` en escritura (el guardián es el testigo):
    /// así ningún lector tiene bytes sin anotar. Congela la entrada de cada panel: cada escritor cede entre llamadas
    /// a `write` y no vuelve a escribir; lo no entregado al PTY (resto del trozo y cola) se vuelca en orden. Si algún
    /// escritor no cede en 5 s, descongela y devuelve error: no se debe hacer `execve`.
    pub fn volcar(&mut self, _puerta: &RwLockWriteGuard<'_, ()>) -> Result<VolcadoPaneles, String> {
        let mut ids: Vec<u32> = self.paneles.keys().copied().collect();
        ids.sort();
        for p in self.paneles.values() {
            p.entrada.cola().congelada = true;
            p.entrada.cv.notify_all();
        }
        let limite = Instant::now() + ESPERA_ESCRITORES;
        for &id in &ids {
            let p = &self.paneles[&id];
            let mut c = p.entrada.cola();
            while c.en_vuelo {
                let Some(resto) = limite.checked_duration_since(Instant::now()) else {
                    drop(c);
                    self.descongelar();
                    return Err(format!("relevo: el escritor del panel {id} no pudo parar en {} s", ESPERA_ESCRITORES.as_secs()));
                };
                c = p.entrada.cv.wait_timeout(c, resto).unwrap_or_else(|x| x.into_inner()).0;
            }
        }
        let (mut minimos, mut restos, mut blobs) = (Vec::new(), Vec::new(), Vec::new());
        for id in ids {
            let p = &self.paneles[&id];
            let entrada: Vec<u8> = p.entrada.cola().bytes.iter().copied().collect();
            let entrada_consumida = p.entrada.cola().consumida;
            let (anillo, total, vivo, codigo, muerte, modos) = {
                let e = p.comp.bloquear();
                let n = (e.total as usize).min(TOPE);
                (e.copiar(e.total - n as u64, n), e.total, e.vivo, e.codigo, e.muerte, e.modos.modos().clone())
            };
            let (off_a, off_e) = (blobs.len() as u64, (blobs.len() + anillo.len()) as u64);
            blobs.extend_from_slice(&anillo);
            blobs.extend_from_slice(&entrada);
            let fd = p.master.lock().unwrap_or_else(|x| x.into_inner()).as_ref().map(|m| m.0.as_raw_fd());
            if let (true, Some(fd), Some(pid)) = (vivo, fd, p.pid) {
                minimos.push(PanelMinimo { id, pid: pid as i32, fd });
            }
            restos.push(PanelResto {
                id,
                vivo,
                pid: p.pid.map_or(0, |x| x as i32),
                cwd: p.cwd.clone(),
                titulo: p.titulo.clone(),
                proyecto: p.proyecto.clone(),
                total,
                anillo: Blob { off: off_a, len: anillo.len() as u64 },
                entrada: Blob { off: off_e, len: entrada.len() as u64 },
                codigo,
                muerte,
                modos,
                entrada_consumida,
            });
        }
        Ok(VolcadoPaneles { minimos, restos, blobs, siguiente: self.siguiente })
    }

    /// El relevo se abortó: los escritores vuelven a tomar de sus colas.
    pub fn descongelar(&mut self) {
        for p in self.paneles.values() {
            p.entrada.cola().congelada = false;
            p.entrada.cv.notify_all();
        }
    }

    /// Reconstruye los paneles de un volcado heredado. Con `resto` (formato entendido) recupera anillo, cwd, proyecto,
    /// título y los muertos; sin él (modo rescate) conserva solo los PTY vivos de la parte mínima, con el anillo
    /// vacío: nunca cierra uno por no entender el resto. Los hilos lectores se reanudan sobre los mismos descriptores.
    pub fn heredar(&mut self, v: &crate::volcado::Volcado) {
        self.siguiente = self.siguiente.max(v.minimo.siguiente_panel);
        let resto = |id: u32| v.resto.as_ref().and_then(|r| r.paneles.iter().find(|p| p.id == id));
        let mut max_muerte = 0;
        for m in &v.minimo.paneles {
            // SAFETY: el descriptor viene del volcado de un relevo: el proceso anterior lo dejó abierto (sin
            // CLOEXEC) justo para este y nadie más lo posee.
            let fd = unsafe { OwnedFd::from_raw_fd(m.fd) };
            // Vuelve a ser CLOEXEC: los hijos que lance dakd no deben heredar los maestros.
            unsafe { libc::fcntl(m.fd, libc::F_SETFD, libc::FD_CLOEXEC) };
            let r = resto(m.id);
            let mut e = Estado::nuevo();
            e.conectada = false; // hasta que una ventana se reenganche
            e.retenido = true; // hasta `liberar`: si el arranque falla se vuelve al demonio anterior sin haber tocado nada
            if let Some(r) = r {
                if let Some(anillo) = v.blob(&r.anillo) {
                    e.restaurar_anillo(r.total, anillo);
                }
                e.modos = Rastreador::con(r.modos.clone());
            }
            let comp = Arc::new(Compartido { estado: Mutex::new(e), cv: Condvar::new(), id: m.id, salida: self.salida.clone() });
            let Ok((entrada, maestro)) = arrancar_hilos(&comp, MaestroFd(fd), Some(m.pid as u32)) else {
                eprintln!("dakd: panel {}: no se pudo reanudar su lector tras el relevo", m.id);
                continue;
            };
            // Lo que no llegó a entregarse al PTY se escribe PRIMERO (en orden), pero no antes de `liberar`: si el
            // arranque falla y se vuelve al anterior, el PTY no recibió nada de esta cola y no habría duplicados.
            {
                let mut c = entrada.cola();
                c.congelada = true;
                c.consumida = r.map_or(0, |r| r.entrada_consumida);
                if let Some(pendiente) = r.and_then(|r| v.blob(&r.entrada)).filter(|b| !b.is_empty()) {
                    c.bytes.extend(pendiente);
                }
            }
            self.paneles.insert(
                m.id,
                PanelPty {
                    master: maestro,
                    entrada,
                    ultimo_aviso: None,
                    comp,
                    pid: Some(m.pid as u32),
                    titulo: r.and_then(|r| r.titulo.clone()),
                    cwd: r.map(|r| r.cwd.clone()).unwrap_or_default(),
                    proyecto: r.and_then(|r| r.proyecto.clone()),
                    agente: None,
                },
            );
            self.siguiente = self.siguiente.max(m.id + 1);
            #[cfg(debug_assertions)]
            {
                if crate::relevo::gancho("PANICO_AL_HEREDAR") {
                    panic!("gancho de prueba: pánico al heredar el panel {}", m.id);
                }
                if crate::relevo::gancho("CUELGA_AL_HEREDAR") {
                    loop {
                        std::thread::sleep(Duration::from_secs(3600));
                    }
                }
                if crate::relevo::gancho("ABORT_AL_HEREDAR") {
                    std::process::abort();
                }
                if crate::relevo::gancho("DESBORDE_AL_HEREDAR") {
                    #[allow(unconditional_recursion)]
                    fn recursion(n: u64) -> u64 {
                        let colchon = [n as u8; 4096];
                        std::hint::black_box(&colchon);
                        recursion(n + 1) + colchon[0] as u64
                    }
                    std::hint::black_box(recursion(0));
                }
            }
        }
        // Los muertos (solo con el resto entendido) conservan su búfer y cómo acabaron.
        for r in v.resto.iter().flat_map(|r| r.paneles.iter()).filter(|r| !r.vivo) {
            let mut e = Estado::nuevo();
            if let Some(anillo) = v.blob(&r.anillo) {
                e.restaurar_anillo(r.total, anillo);
            }
            (e.conectada, e.eof, e.cerrado, e.vivo, e.recogido, e.codigo, e.muerte) = (false, true, true, false, true, r.codigo, r.muerte);
            max_muerte = max_muerte.max(r.muerte);
            let comp = Arc::new(Compartido { estado: Mutex::new(e), cv: Condvar::new(), id: r.id, salida: self.salida.clone() });
            let entrada = Entrada::nueva();
            entrada.cola().cerrada = true;
            self.paneles.insert(
                r.id,
                PanelPty { master: Arc::new(Mutex::new(None)), entrada, ultimo_aviso: None, comp, pid: None, titulo: r.titulo.clone(), cwd: r.cwd.clone(), proyecto: r.proyecto.clone(), agente: None },
            );
            self.siguiente = self.siguiente.max(r.id + 1);
        }
        SECUENCIA_MUERTE.fetch_max(max_muerte, Ordering::SeqCst);
    }

    /// El arranque heredado salió bien: lectores, vigías y escritores de los paneles heredados empiezan a trabajar
    /// (lo no entregado del demonio anterior se escribe primero).
    pub fn liberar(&mut self) {
        for p in self.paneles.values() {
            p.comp.bloquear().retenido = false;
            p.comp.cv.notify_all();
            p.entrada.cola().congelada = false;
            p.entrada.cv.notify_all();
        }
    }

    /// Pids de los hijos de los paneles (su vigía los recoge: nadie más debe hacerlo).
    pub fn pids(&self) -> Vec<i32> {
        self.paneles.values().filter_map(|p| p.pid.map(|x| x as i32)).collect()
    }

    /// Descriptores de los maestros de los paneles vivos (para el relevo).
    pub fn fds_maestros(&self) -> Vec<i32> {
        self.paneles.values().filter_map(|p| p.master.lock().unwrap_or_else(|x| x.into_inner()).as_ref().map(|m| m.0.as_raw_fd())).collect()
    }

    /// Muertos que sobran sobre `MAX_MUERTOS`, los más antiguos primero.
    fn sobrantes(&self) -> Vec<u32> {
        let mut muertos: Vec<(u64, u32)> = self
            .paneles
            .iter()
            .filter_map(|(id, p)| {
                let e = p.comp.bloquear();
                (!e.vivo).then_some((e.muerte, *id))
            })
            .collect();
        muertos.sort();
        let sobran = muertos.len().saturating_sub(MAX_MUERTOS);
        muertos.into_iter().take(sobran).map(|(_, id)| id).collect()
    }

    /// Descarta los muertos más antiguos por encima de `MAX_MUERTOS`.
    fn podar(&mut self) {
        for id in self.sobrantes() {
            self.cerrar(id);
        }
    }

    pub fn lista(&self) -> Vec<PanelVivo> {
        let sobran = self.sobrantes();
        let mut v: Vec<PanelVivo> = self
            .paneles
            .iter()
            .filter(|(id, _)| !sobran.contains(id))
            .map(|(id, p)| PanelVivo { panel: *id, titulo: p.titulo.clone(), cwd: p.cwd.clone(), vivo: p.comp.bloquear().vivo })
            .collect();
        v.sort_by_key(|p| p.panel);
        v
    }

    /// Qué corre en primer plano en cada panel vivo. Se recalcula como mucho cada 2 s por panel; los
    /// muertos no se miran (su pid puede haberse reutilizado).
    pub fn agentes(&mut self) -> Vec<(u32, TipoAgente)> {
        let mut v: Vec<(u32, TipoAgente)> = self
            .paneles
            .iter_mut()
            .filter(|(_, p)| p.comp.bloquear().vivo)
            .map(|(id, p)| {
                if p.agente.is_none_or(|(_, t)| t.elapsed() >= REVISAR_AGENTE) {
                    let pgid = p.master.lock().unwrap_or_else(|x| x.into_inner()).as_ref().and_then(|m| m.grupo_en_primer_plano());
                    let a = pgid.filter(|&g| g > 0).map_or(TipoAgente::Consola, |g| agente_de(Path::new("/proc"), g));
                    p.agente = Some((a, Instant::now()));
                }
                (*id, p.agente.map_or(TipoAgente::Consola, |(a, _)| a))
            })
            .collect();
        v.sort_by_key(|(id, _)| *id);
        v
    }

    /// Lo que se publica en `Estado.paneles`: los paneles vivos que corren un agente o se abrieron con
    /// un proyecto (las consolas sueltas no hacen falta).
    pub fn estado_paneles(&mut self) -> Vec<PanelEstado> {
        let agentes = self.agentes();
        agentes
            .into_iter()
            .filter_map(|(id, agente)| {
                let p = self.paneles.get(&id)?;
                (agente != TipoAgente::Consola || p.proyecto.is_some()).then(|| PanelEstado {
                    panel: id,
                    agente,
                    proyecto: p.proyecto.clone(),
                    cwd: p.cwd.clone(),
                    titulo: p.titulo.clone(),
                })
            })
            .collect()
    }

    /// Avisa de que no hay ventana: los paneles siguen leyendo sin contrapresión y el anillo de
    /// 256 KB sobrescribe lo antiguo. Al reenganchar se reanuda el control de flujo.
    pub fn sin_ventana(&mut self) {
        self.conectada = false;
        for p in self.paneles.values() {
            let mut e = p.comp.bloquear();
            e.conectada = false;
            p.comp.vaciar(&mut e);
            drop(e);
            p.comp.cv.notify_all();
        }
    }

    /// Prepara el redibujado para una ventana recién conectada: devuelve, por panel, su búfer completo
    /// (hasta 256 KB) y lo da por enviado, con el crédito inicial restaurado. Así lo emitido mientras
    /// no había ventana no deja el panel sin crédito, y el flujo posterior no repite lo que va en el búfer.
    pub fn reenganchar(&mut self) -> Vec<(u32, Vec<u8>)> {
        self.conectada = true;
        self.podar();
        let mut v: Vec<(u32, Vec<u8>)> = self
            .paneles
            .iter()
            .map(|(id, p)| {
                let mut e = p.comp.bloquear();
                let n = (e.total as usize).min(TOPE);
                let mut b = e.copiar(e.total - n as u64, n);
                // Tras el anillo, los modos de terminal que el programa tenía activados (la ventana hizo `ESC c`).
                if e.vivo {
                    b.extend(e.modos.secuencias());
                }
                e.enviado = e.total;
                e.conectada = true;
                e.credito = CREDITO_INICIAL;
                drop(e);
                p.comp.cv.notify_all();
                (*id, b)
            })
            .collect();
        v.sort_by_key(|(id, _)| *id);
        v
    }

    /// Código de salida de cada panel muerto (por id), para que la ventana que se reengancha
    /// muestre cómo terminó tras redibujar su búfer.
    pub fn salidas(&self) -> Vec<(u32, i32)> {
        let mut v: Vec<(u32, i32)> = self
            .paneles
            .iter()
            .filter_map(|(id, p)| {
                let e = p.comp.bloquear();
                (!e.vivo).then(|| (*id, e.codigo.unwrap_or(-1)))
            })
            .collect();
        v.sort();
        v
    }

    /// Últimos 256 KB de salida del panel (vacío si no existe).
    pub fn bufer(&self, id: u32) -> Vec<u8> {
        self.paneles.get(&id).map(|p| {
                let e = p.comp.bloquear();
                let n = (e.total as usize).min(TOPE);
                e.copiar(e.total - n as u64, n)
            }).unwrap_or_default()
    }
}

impl Drop for Paneles {
    fn drop(&mut self) {
        if CONSERVAR_AL_CAER.load(Ordering::SeqCst) {
            return; // arranque heredado fallido: los hijos y los PTY son del demonio anterior, al que se vuelve
        }
        let ids: Vec<u32> = self.paneles.keys().copied().collect();
        for id in ids {
            self.cerrar(id);
        }
    }
}

/// Qué agente es un proceso a partir de su nombre (`comm`) y sus argumentos (`cmdline`, separados por
/// NUL). Un agente de Node o Bun se reconoce solo por su script (el primer argumento que no es una
/// opción): su nombre (`claude`, `codex.js`) o su paquete (`.../claude-code/cli.js`,
/// `.../gemini-cli/dist/index.js`). Un argumento cualquiera o una carpeta llamada `claude` no cuentan.
pub fn clasificar(comm: &str, cmdline: &[u8]) -> TipoAgente {
    let por_nombre = |n: &str| match n {
        "claude" => Some(TipoAgente::Claude),
        "codex" => Some(TipoAgente::Codex),
        "gemini" => Some(TipoAgente::Gemini),
        _ => None,
    };
    let por_paquete = |n: &str| match n {
        "claude-code" => Some(TipoAgente::Claude),
        "codex" => Some(TipoAgente::Codex),
        "gemini-cli" => Some(TipoAgente::Gemini),
        _ => None,
    };
    let comm = comm.trim().to_ascii_lowercase();
    if let Some(a) = por_nombre(&comm) {
        return a;
    }
    if !matches!(comm.as_str(), "node" | "nodejs" | "bun" | "deno") {
        return TipoAgente::Consola;
    }
    let Some(script) = cmdline.split(|&b| b == 0).skip(1).filter_map(|a| std::str::from_utf8(a).ok()).find(|a| !a.is_empty() && !a.starts_with('-')) else {
        return TipoAgente::Consola;
    };
    let partes: Vec<String> = script.split('/').filter(|p| !p.is_empty()).map(|p| p.to_ascii_lowercase()).collect();
    let Some((base, dirs)) = partes.split_last() else { return TipoAgente::Consola };
    let stem = base.rsplit_once('.').map_or(base.as_str(), |(s, _)| s);
    if let Some(a) = por_nombre(stem) {
        return a;
    }
    // Paquete: la carpeta del script o, si está en una subcarpeta de construcción, la de encima.
    let mut it = dirs.iter().rev();
    let padre = it.next();
    let candidata = match padre.map(String::as_str) {
        Some("dist" | "bin" | "lib" | "build" | "src") => it.next(),
        otro => otro.map(|_| padre.unwrap()),
    };
    candidata.and_then(|c| por_paquete(c)).unwrap_or(TipoAgente::Consola)
}

/// Agente que corre el grupo de procesos `pgid` según `<raiz>/<pgid>/{comm,cmdline}`.
fn agente_de(raiz: &Path, pgid: i32) -> TipoAgente {
    let dir = raiz.join(pgid.to_string());
    let Ok(comm) = std::fs::read_to_string(dir.join("comm")) else { return TipoAgente::Consola };
    let mut cmdline = Vec::new();
    if matches!(comm.trim(), "node" | "nodejs" | "bun" | "deno") {
        if let Ok(f) = std::fs::File::open(dir.join("cmdline")) {
            let _ = f.take(MAX_CMDLINE).read_to_end(&mut cmdline);
        }
    }
    clasificar(&comm, &cmdline)
}

fn tam_pty(t: Tamano) -> PtySize {
    PtySize { rows: t.filas, cols: t.cols, pixel_width: 0, pixel_height: 0 }
}

/// `~` y `~/ruta` se expanden con `home`; cualquier otra ruta se deja igual. La ventana pide
/// `cwd = "~"` para abrir pestañas nuevas en el directorio personal sin conocer el HOME de WSL.
fn expandir_tilde(cwd: &str, home: Option<&str>) -> String {
    match (cwd, home) {
        ("~", Some(h)) => h.to_string(),
        (c, Some(h)) if c.starts_with("~/") => format!("{}{}", h.trim_end_matches('/'), &c[1..]),
        _ => cwd.to_string(),
    }
}

#[cfg(test)]
mod tests_tilde {
    use super::expandir_tilde;

    #[test]
    fn tilde_se_expande_con_home() {
        assert_eq!(expandir_tilde("~", Some("/home/x")), "/home/x");
        assert_eq!(expandir_tilde("~/src", Some("/home/x/")), "/home/x/src");
        assert_eq!(expandir_tilde("/tmp", Some("/home/x")), "/tmp");
        assert_eq!(expandir_tilde("~otro", Some("/home/x")), "~otro");
        assert_eq!(expandir_tilde("~", None), "~");
    }
}

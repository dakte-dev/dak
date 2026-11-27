//! Protocolo binario entre la ventana de Windows y el demonio `dakd`.
//!
//! Trama en el cable: `[tipo u8][panel u32 LE][largo u32 LE][carga]`.
//!
//! La carga de `Tipo::Estado` es el JSON de `dak_proto::Estado`; va como bytes opacos para que
//! este crate no dependa de dak-proto. `Credito`: carga u32 LE con los bytes concedidos por panel
//! (crédito inicial `CREDITO_INICIAL`).
//!
//! Acuerdos entre la ventana y el demonio:
//! - `Datos` con `panel == 0` es un mensaje de texto del demonio (rechazo de ventana, error al abrir),
//!   no salida de un panel.
//! - Un `Abrir` del demonio con el `panel` asignado confirma el `Abrir` pedido por la ventana. Si el
//!   pedido traía `solicitud`, la carga es un `EcoAbrir` con ella; si falló, el eco lleva `panel == 0`
//!   y el `error`. Así la ventana empareja por `solicitud` y no por orden de llegada.
//! - Al conectar, el demonio envía `Lista`, un `Datos` con el búfer de cada panel y el `Estado`.
//!   Sin ventana conectada los paneles no se detienen: el anillo de 256 KB descarta lo antiguo.
//! - `PedidoAbrir.proyecto` (slug): el demonio arma el `cwd` y el `argv` con su configuración
//!   (`espacios.abrir`) y el workspace del espacio; la ventana no lee archivos de WSL. Un slug
//!   desconocido o `espacios.abrir` desactivado se contesta con un `Datos` de panel 0.
//! - `Control` en ambos sentidos: de `dak`/ventana a dakd por `POST /control` (`Enfocar`, `Traer`);
//!   dakd lo reenvía tal cual a la ventana conectada.
//! - `Leer` (ventana -> dakd): carga = JSON de `PedidoLeer`. La respuesta (dakd -> ventana) es otro
//!   `Leer`: `[u32 LE largo_cabecera][JSON de RespuestaLeer][bytes]`. Los bytes de una imagen van
//!   en binario, sin base64 (que costaría un 33 % más en cada lado). La imagen puede llegar a 8 MB,
//!   más que `MAX_CARGA`, así que `Leer` tiene su propio tope (`MAX_CARGA_LEER`) en vez de trocear:
//!   trocear exigiría reensamblar con índice y total en ambos lados y manejar tramos perdidos; subir
//!   el tope de un solo tipo son unas líneas y los demás tipos conservan el de 1 MiB. A cambio, una
//!   respuesta grande ocupa el canal unos milisegundos (un pipe local) y retrasa ese tiempo la
//!   salida de los paneles. La correlación es explícita (`solicitud`); un fallo responde con
//!   `ok: false` y su `error`, nunca callando.
//! - `Editor` (ventana -> dakd): carga = JSON de `PedidoEditor` (Ctrl+clic sobre una ruta de código).
//!   dakd comprueba la ruta con las mismas reglas que `Leer`, ejecuta el comando `editor` de su
//!   configuración (sin shell) y, si falla, avisa con un `Datos` de panel 0 (la ventana lo muestra
//!   como tostada). No hay respuesta en el caso normal.
//! - `Conversaciones` (ventana -> dakd): carga = JSON de `PedidoConversaciones`; dakd responde con otra
//!   trama `Conversaciones` con un `RespuestaConversaciones` (emparejada por `solicitud`): las
//!   conversaciones recientes del proyecto (solo id, fecha, tamaño y título) y si «Retomar» está
//!   disponible. Va aparte del `Estado` para no engordar lo que se emite cada segundo.
//! - `PedidoAbrir.retomar` (uuid de una conversación) junto a `proyecto`: dakd añade `--resume <uuid>`
//!   al comando de abrir el proyecto.
//! - `SuscribirFlujo` (ventana -> dakd): carga = JSON de `PedidoFlujo`. Mientras el panel de flujo está
//!   abierto, la ventana se suscribe a la sesión de su panel enfocado (`None` = ninguna). dakd empuja
//!   entonces `Flujo` (JSON de `dak_proto::FlujoSesion`: textos de pedidos, herramientas y subagentes)
//!   solo de esa sesión, solo cuando cambia y como mucho dos veces por segundo; la primera, al instante.
//!   El detalle no viaja nunca en el `Estado`, que se mantiene ligero. La suscripción vale para esa
//!   conexión: al reconectar hay que repetirla. Una carga `Flujo` no pasa de `MAX_CARGA_FLUJO` (dakd la recorta).
//! - `PedirEsperas` (ventana -> dakd): carga = JSON de `PedidoEsperas`; dakd responde con `Esperas`
//!   (`RespuestaEsperas`, emparejada por `solicitud`): id, título saneado (80 caracteres) y días de las
//!   tarjetas de ese proyecto que esperan al usuario (30 como mucho; `total` cuenta las que había). Solo lectura.
//! - `PedirRutaWin` (ventana -> dakd): carga = JSON de `PedidoRutaWin` (un proyecto o un panel, nunca un
//!   texto libre). dakd toma la ruta que ÉL conoce (workspace del espacio o cwd del panel), la traduce con
//!   `wslpath -w` (sin shell) y responde `RutaWin`. La ventana abre esa ruta en el Explorador, también sin shell.
//! - `PedirEspacio` / `MedirEspacio` (ventana -> dakd): carga = JSON de `PedidoEspacio`; dakd responde con
//!   `Espacio` (`RespuestaEspacio`, emparejada por `solicitud`): cifras de C: y de WSL (`statvfs`, siempre
//!   frescas) y, salvo `solo_disco`, la ultima medicion de `$HOME` por grupos (solo tamanos y nombres de
//!   carpeta). `MedirEspacio` ademas lanza una medicion si no hay una en curso. Solo por el socket Unix.
//! - `PedirPesos` (ventana -> dakd): `PedidoPesos` (un proyecto, nunca una ruta); dakd responde `Pesos`
//!   (`RespuestaPesos`): las 20 carpetas o archivos mas grandes del workspace de ese proyecto (hasta 4 niveles),
//!   solo nombres y tamanos.
//! - `Limpiar` (ventana -> dakd): `PedidoLimpiar` con ids de lo limpiable medido. dakd ejecuta cada limpiador
//!   conocido (sin shell) uno tras otro y envia una `Limpieza` (`AvanceLimpieza`) por paso y una `Fin`.
//! - `PedirRevision` (ventana -> dakd): crea en el gestor de tareas externo la tarjeta de revision del proyecto (texto fijo,
//!   tras confirmacion en la ventana); responde `Revision`.
//! - `PedirProyecto` (ventana -> dakd): `PedidoProyecto`. `Guardar` añade como proyecto (`[[proyecto]]` al final de
//!   `config.toml`, sin tocar lo demás) la carpeta de una sesión que dakd conoce (la ventana manda solo el id de
//!   sesión, nunca una ruta); `AbrirConfiguracion` abre `config.toml` en el editor configurado (lo crea con una
//!   plantilla comentada si no existe). Responde `Proyecto` (`RespuestaProyecto`, emparejada por `solicitud`).
//! - Una trama que supere el tope de su tipo nunca cierra la conexión: dakd registra el hecho y envía
//!   una versión degradada o la omite.
//! - `Relevo` (dakd -> ventana): aviso de que el demonio se reemplaza por una versión nueva sin soltar los
//!   paneles. La conexión se corta enseguida; la ventana reintenta (cada 300 ms, hasta 15 s) y vuelve a
//!   engancharse a los mismos paneles por id, y lo tecleado durante el corte lo guarda en una cola.
//! - `RelevoListo` (ventana -> dakd): acuse de `Relevo`; ver el tipo. El puente la deja pasar como cualquier trama.
//! - Códigos de salida de `dakd puente`: `SALIDA_*`.

pub mod secuencia;

use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};

/// `dakd puente`: la ventana cerró stdin (EOF limpio).
pub const SALIDA_OK: i32 = 0;
/// `dakd puente`: no pudo conectar ni arrancar `dakd`.
pub const SALIDA_NO_ARRANCO: i32 = 3;
/// `dakd puente`: la ventana fue rechazada porque ya hay otra conectada.
pub const SALIDA_RECHAZADA: i32 = 4;
/// `dakd puente`: el socket se cerró por el lado del demonio.
pub const SALIDA_DEMONIO_CERRO: i32 = 5;
/// Carga de `Tipo::Relevo` cuando el relevo se cancela (el `execve` falló): el demonio sigue vivo.
pub const RELEVO_CANCELADO: &[u8] = b"cancelado";
/// Texto con el que empieza el `Datos` de panel 0 que rechaza a una segunda ventana.
pub const RECHAZO_VENTANA: &str = "dakd: ya hay otra ventana conectada";

/// Tope de carga aceptado al leer y escribir (todos los tipos salvo `Leer`).
pub const MAX_CARGA: usize = 1 << 20;
/// Tope de carga de `Flujo`.
pub const MAX_CARGA_FLUJO: usize = 256 * 1024;
/// Tope de carga de `Leer`: una imagen de 8 MB más su cabecera JSON.
pub const MAX_CARGA_LEER: usize = 9 << 20;
/// Crédito inicial de `Datos` por panel (256 KB).
pub const CREDITO_INICIAL: u32 = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Tipo {
    Datos = 0,
    Tamano = 1,
    Abrir = 2,
    Salida = 3,
    Estado = 4,
    Cerrar = 5,
    Lista = 6,
    Credito = 7,
    Control = 8,
    Leer = 9,
    Editor = 10,
    Conversaciones = 11,
    SuscribirFlujo = 12,
    Flujo = 13,
    // Los números 100+ son de la parte visual; los de 200+, del relevo del demonio.
    /// dakd -> ventana: el demonio se va a reemplazar a sí mismo por el binario nuevo (`execve`) y la
    /// conexión se va a cortar un instante. Carga vacía = «vuelvo en un momento»; `RELEVO_CANCELADO` =
    /// el relevo no se pudo hacer y el demonio sigue como estaba.
    Relevo = 210,
    /// ventana -> dakd: acuse de `Relevo`. La ventana dejó de enviar (lo que teclee ahora lo guarda para el
    /// demonio nuevo) y todo lo anterior ya está en el socket: dakd lo sigue leyendo hasta recibir esta trama
    /// (o 1 s, para ventanas antiguas) y solo entonces vuelca y se reemplaza. Carga vacía.
    RelevoListo = 211,
    /// dakd -> ventana: carga = JSON de `InfoEntrada` (época del demonio y, por panel, cuántos bytes de entrada de
    /// la ventana ha aceptado ya). Solo se envía a las ventanas que saludaron con `Control::Secuencia`. Va al
    /// conectar (la ventana reenvía lo que va después de ese punto) y de vez en cuando (la ventana recorta su búfer).
    Entrada = 212,
    /// ventana -> dakd: lo tecleado con su posición: carga = `u64` LE con el desplazamiento acumulado del primer
    /// byte en el flujo de entrada del panel + los bytes. dakd descarta lo que ya aceptó (reenvíos).
    DatosSec = 213,
    // Parte visual: tipos nuevos con numeros ALTOS a proposito (otras ramas anaden los suyos tras `Flujo`
    // con los siguientes numeros; asi no chocan al unir).
    /// Ventana -> dakd: `PedidoEsperas` (las tarjetas que esperan al usuario en un proyecto).
    PedirEsperas = 100,
    /// dakd -> ventana: `RespuestaEsperas`.
    Esperas = 101,
    /// Ventana -> dakd: `PedidoRutaWin` (la ruta de Windows del workspace de un proyecto o del cwd de un panel).
    PedirRutaWin = 102,
    /// dakd -> ventana: `RespuestaRutaWin`.
    RutaWin = 103,
    // Espacio en disco: numeros 120-129 (reservados para esta rama).
    /// Ventana -> dakd: `PedidoEspacio` (cifras de disco y, si no es `solo_disco`, la ultima medicion).
    PedirEspacio = 120,
    /// dakd -> ventana: `RespuestaEspacio`.
    Espacio = 121,
    /// Ventana -> dakd: `PedidoEspacio`; lanza una medicion si no hay una en curso (responde `Espacio`).
    MedirEspacio = 122,
    /// Ventana -> dakd: `PedidoPesos` (lo que mas pesa en el workspace de un proyecto).
    PedirPesos = 123,
    /// dakd -> ventana: `RespuestaPesos`.
    Pesos = 124,
    /// Ventana -> dakd: `PedidoLimpiar` (ids medidos de lo limpiable; responde varias `Limpieza`).
    Limpiar = 125,
    /// dakd -> ventana: `AvanceLimpieza`.
    Limpieza = 126,
    /// Ventana -> dakd: `PedidoRevision` (tarjeta de revision en el gestor de tareas externo, con texto fijo).
    PedirRevision = 127,
    /// dakd -> ventana: `RespuestaRevision`. (El 129 queda reservado.)
    Revision = 128,
    /// Ventana -> dakd: `PedidoProyecto` (guardar una sesión como proyecto o abrir `config.toml` en el editor).
    PedirProyecto = 130,
    /// dakd -> ventana: `RespuestaProyecto`.
    Proyecto = 131,
}

impl Tipo {
    /// Carga máxima aceptada para este tipo.
    pub fn tope(self) -> usize {
        match self {
            Tipo::Leer => MAX_CARGA_LEER,
            Tipo::Flujo => MAX_CARGA_FLUJO,
            _ => MAX_CARGA,
        }
    }

    pub fn de_u8(b: u8) -> Option<Tipo> {
        use Tipo::*;
        Some(match b {
            0 => Datos,
            1 => Tamano,
            2 => Abrir,
            3 => Salida,
            4 => Estado,
            5 => Cerrar,
            6 => Lista,
            7 => Credito,
            8 => Control,
            9 => Leer,
            10 => Editor,
            11 => Conversaciones,
            12 => SuscribirFlujo,
            13 => Flujo,
            210 => Relevo,
            211 => RelevoListo,
            212 => Entrada,
            213 => DatosSec,
            100 => PedirEsperas,
            101 => Esperas,
            102 => PedirRutaWin,
            103 => RutaWin,
            120 => PedirEspacio,
            121 => Espacio,
            122 => MedirEspacio,
            123 => PedirPesos,
            124 => Pesos,
            125 => Limpiar,
            126 => Limpieza,
            127 => PedirRevision,
            128 => Revision,
            130 => PedirProyecto,
            131 => Proyecto,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trama {
    pub tipo: Tipo,
    pub panel: u32,
    pub carga: Vec<u8>,
}

/// Lee una trama. `Ok(None)` si el flujo se cerró limpiamente entre tramas.
/// Tipo desconocido o largo sobre `MAX_CARGA` → `InvalidData` (sin esperar la carga).
pub fn leer(r: &mut impl Read) -> io::Result<Option<Trama>> {
    let mut cab = [0u8; 9];
    let mut n = 0;
    while n < cab.len() {
        match r.read(&mut cab[n..]) {
            Ok(0) if n == 0 => return Ok(None),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let invalido = |m: String| io::Error::new(io::ErrorKind::InvalidData, m);
    let tipo = Tipo::de_u8(cab[0]).ok_or_else(|| invalido(format!("tipo de trama desconocido: {}", cab[0])))?;
    let panel = u32::from_le_bytes(cab[1..5].try_into().unwrap());
    let largo = u32::from_le_bytes(cab[5..9].try_into().unwrap()) as usize;
    if largo > tipo.tope() {
        return Err(invalido(format!("carga de {largo} bytes supera el tope de {}", tipo.tope())));
    }
    let mut carga = vec![0u8; largo];
    r.read_exact(&mut carga)?;
    Ok(Some(Trama { tipo, panel, carga }))
}

/// Desde este tamaño de carga la cabecera y la carga se escriben por separado, para no copiar
/// megabytes (una imagen) a un búfer intermedio.
const CARGA_SIN_COPIA: usize = 64 * 1024;

/// Escribe la trama con un solo `write_all` y flush (las cargas grandes, con dos `write_all`
/// seguidos). Carga sobre el tope de su tipo → `InvalidData`.
pub fn escribir(w: &mut impl Write, t: &Trama) -> io::Result<()> {
    if t.carga.len() > t.tipo.tope() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "carga supera el tope"));
    }
    if t.carga.len() > CARGA_SIN_COPIA {
        let mut cab = [0u8; 9];
        cab[0] = t.tipo as u8;
        cab[1..5].copy_from_slice(&t.panel.to_le_bytes());
        cab[5..9].copy_from_slice(&(t.carga.len() as u32).to_le_bytes());
        w.write_all(&cab)?;
        w.write_all(&t.carga)?;
        return w.flush();
    }
    let mut buf = Vec::with_capacity(9 + t.carga.len());
    buf.push(t.tipo as u8);
    buf.extend_from_slice(&t.panel.to_le_bytes());
    buf.extend_from_slice(&(t.carga.len() as u32).to_le_bytes());
    buf.extend_from_slice(&t.carga);
    w.write_all(&buf)?;
    w.flush()
}

/// Carga JSON de `Tipo::SuscribirFlujo`: la sesión cuyo flujo quiere la ventana (`None` = ninguna).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PedidoFlujo {
    #[serde(default)]
    pub session_id: Option<String>,
}

/// Carga de `Tipo::Tamano`: 4 bytes LE (cols, filas).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tamano {
    pub cols: u16,
    pub filas: u16,
}

impl Default for Tamano {
    fn default() -> Self {
        Tamano { cols: 80, filas: 24 }
    }
}

fn verdadero() -> bool {
    true
}

/// Carga de `Tipo::Salida`: código de salida del proceso, i32 little-endian (4 bytes).
pub fn codigo_a_bytes(codigo: i32) -> [u8; 4] {
    codigo.to_le_bytes()
}

/// `None` si no son exactamente 4 bytes.
pub fn codigo_salida(b: &[u8]) -> Option<i32> {
    Some(i32::from_le_bytes(b.try_into().ok()?))
}

impl Tamano {
    pub fn a_bytes(&self) -> [u8; 4] {
        let c = self.cols.to_le_bytes();
        let f = self.filas.to_le_bytes();
        [c[0], c[1], f[0], f[1]]
    }

    /// `None` si no son exactamente 4 bytes.
    pub fn de_bytes(b: &[u8]) -> Option<Tamano> {
        let b: [u8; 4] = b.try_into().ok()?;
        Some(Tamano { cols: u16::from_le_bytes([b[0], b[1]]), filas: u16::from_le_bytes([b[2], b[3]]) })
    }
}

/// Carga JSON de `Tipo::Abrir`. Tolerante: campos extra se ignoran, los opcionales pueden faltar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PedidoAbrir {
    #[serde(default)]
    pub tam: Tamano,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub argv: Option<Vec<String>>,
    #[serde(default)]
    pub titulo: Option<String>,
    /// Slug de un proyecto (espacio). Si viene, el demonio ignora `cwd` y `argv` y los arma él: `cwd`
    /// = workspace del espacio (o `~`) y `argv` = `$SHELL -lic "<espacios.abrir con {slug}>"`.
    #[serde(default, alias = "marca")]
    pub proyecto: Option<String>,
    /// Número que la ventana asigna al pedido; el demonio lo devuelve en la respuesta (`EcoAbrir`)
    /// para emparejarla sin depender del orden.
    #[serde(default)]
    pub solicitud: Option<u32>,
    /// Uuid de una conversación del proyecto que se quiere retomar (solo con `proyecto`). Se valida como
    /// uuid estricto en el demonio; nunca es texto libre.
    #[serde(default)]
    pub retomar: Option<String>,
}

/// Carga JSON de la respuesta del demonio a un `Abrir` que trajo `solicitud`.
/// Éxito: `Abrir` con el `panel` asignado y `error: None`. Fallo: `Abrir` con `panel == 0` y
/// `error: Some(mensaje)`. Sin `solicitud` el éxito sigue siendo carga vacía y el fallo un `Datos` de panel 0.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EcoAbrir {
    #[serde(default)]
    pub solicitud: Option<u32>,
    #[serde(default)]
    pub error: Option<String>,
}

/// Elemento de la carga JSON de `Tipo::Lista` (`Vec<PanelVivo>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelVivo {
    pub panel: u32,
    #[serde(default)]
    pub titulo: Option<String>,
    #[serde(default)]
    pub cwd: String,
    #[serde(default = "verdadero")]
    pub vivo: bool,
}

/// Carga JSON de `Tipo::Control`, en ambos sentidos.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Control {
    Enfocar { slug: String },
    Traer,
    Reenganchar,
    /// ventana -> dakd, al conectar: «entiendo `Entrada` y `DatosSec`». Un demonio antiguo lo ignora (no es un
    /// `Control` que conozca), y la ventana, sin respuesta, sigue con `Datos` sin secuencia.
    Secuencia,
}

/// Carga JSON de `Tipo::Leer` de la ventana a dakd. `ruta` puede ser absoluta, `~/...` o relativa
/// a `cwd` (el directorio del panel). `desde` (1 = primera línea) y `lineas` son para texto.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PedidoLeer {
    pub solicitud: u32,
    pub ruta: String,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub desde: Option<u32>,
    #[serde(default)]
    pub lineas: Option<u32>,
}

/// Carga JSON de `Tipo::Editor`: abrir `ruta` (como en `PedidoLeer`) en el editor, en `linea`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PedidoEditor {
    pub ruta: String,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub linea: Option<u32>,
}

/// Cabecera JSON de la respuesta de dakd a un `PedidoLeer`; tras ella, los bytes de la imagen
/// (ver `empaquetar_leer`). `tipo` es `"imagen"` o `"texto"`; el texto va en `texto`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RespuestaLeer {
    pub solicitud: u32,
    pub ok: bool,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub tipo: Option<String>,
    #[serde(default)]
    pub texto: Option<String>,
    #[serde(default)]
    pub total_lineas: Option<u32>,
}

impl RespuestaLeer {
    pub fn error(solicitud: u32, mensaje: &str) -> RespuestaLeer {
        RespuestaLeer { solicitud, ok: false, error: Some(mensaje.to_string()), tipo: None, texto: None, total_lineas: None }
    }
}

/// Carga de la respuesta `Leer`: `[u32 LE largo del JSON][JSON][bytes]`.
pub fn empaquetar_leer(cabecera: &RespuestaLeer, bytes: &[u8]) -> Vec<u8> {
    let json = serde_json::to_vec(cabecera).unwrap_or_default();
    let mut v = Vec::with_capacity(4 + json.len() + bytes.len());
    v.extend_from_slice(&(json.len() as u32).to_le_bytes());
    v.extend_from_slice(&json);
    v.extend_from_slice(bytes);
    v
}

/// Separa la carga de una respuesta `Leer` en (JSON de la cabecera, bytes). `None` si está truncada.
pub fn desempaquetar_leer(carga: &[u8]) -> Option<(&[u8], &[u8])> {
    let largo = u32::from_le_bytes(carga.get(..4)?.try_into().ok()?) as usize;
    let json = carga.get(4..4usize.checked_add(largo)?)?;
    Some((json, &carga[4 + largo..]))
}

/// Carga JSON de `Tipo::Conversaciones` de la ventana a dakd.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PedidoConversaciones {
    #[serde(default)]
    pub solicitud: u32,
    #[serde(default)]
    pub slug: String,
}

/// Una conversación reciente de un proyecto. El título sale de los primeros 64 KB del archivo,
/// saneado y recortado; no se guarda nada más de su contenido.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversacionResumen {
    /// Uuid de la conversación (nombre del `.jsonl`).
    #[serde(default)]
    pub id: String,
    /// Última modificación, epoch s.
    #[serde(default)]
    pub fecha_mod: i64,
    #[serde(default)]
    pub kb: u32,
    #[serde(default)]
    pub titulo: String,
}

/// Respuesta de dakd a un `PedidoConversaciones`. Sin `retomar`, la ventana desactiva «Retomar».
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RespuestaConversaciones {
    #[serde(default)]
    pub solicitud: u32,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub retomar: bool,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub conversaciones: Vec<ConversacionResumen>,
}

/// Carga JSON de `Tipo::Entrada`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct InfoEntrada {
    /// Identifica la instancia del demonio: la misma antes y después de un relevo, otra en un demonio recién
    /// arrancado (los ids de panel pueden repetirse entre épocas).
    pub epoca: u64,
    /// `(panel, bytes de entrada aceptados)`.
    pub paneles: Vec<(u32, u64)>,
    /// Paneles de los que el demonio descartó entrada que no le cupo o que llegó con un hueco: la ventana reenvía desde
    /// lo aceptado.
    #[serde(default)]
    pub reenviar: Vec<u32>,
}

/// Carga JSON de `Tipo::PedirEsperas`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PedidoEsperas {
    #[serde(default)]
    pub solicitud: u32,
    #[serde(default)]
    pub slug: String,
}

/// Una tarjeta que espera al usuario: solo id, título saneado y días sin cambio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EsperaItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub titulo: String,
    #[serde(default)]
    pub dias: Option<u32>,
}

/// Respuesta de dakd a un `PedidoEsperas`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RespuestaEsperas {
    #[serde(default)]
    pub solicitud: u32,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub error: Option<String>,
    /// Cuántas esperan en total (puede ser más que `items`, que se recorta).
    #[serde(default)]
    pub total: u32,
    #[serde(default)]
    pub items: Vec<EsperaItem>,
}

/// Carga JSON de `Tipo::PedirRutaWin`: un proyecto (su workspace) o un panel (su cwd). Nunca una ruta.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PedidoRutaWin {
    #[serde(default)]
    pub solicitud: u32,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub panel: Option<u32>,
}

/// Respuesta de dakd a un `PedidoRutaWin`: la ruta de Windows o el motivo por el que no la hay.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RespuestaRutaWin {
    #[serde(default)]
    pub solicitud: u32,
    #[serde(default)]
    pub ruta: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

/// Carga JSON de `Tipo::PedirEspacio` y `Tipo::MedirEspacio`. `solo_disco`: solo las cifras baratas de
/// C: y WSL (para el indicador de la barra de estado), sin los grupos.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PedidoEspacio {
    #[serde(default)]
    pub solicitud: u32,
    #[serde(default)]
    pub solo_disco: bool,
}

/// Espacio en disco de ahora mismo, en bytes. `c_*` faltan si `/mnt/c` no existe.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disco {
    #[serde(default)]
    pub wsl_usado: u64,
    #[serde(default)]
    pub wsl_total: u64,
    #[serde(default)]
    pub c_libre: Option<u64>,
    #[serde(default)]
    pub c_total: Option<u64>,
}

/// Una fila de un grupo: una cache limpiable, un proyecto o una carpeta. `id` es el que se devuelve en
/// `PedidoLimpiar` (nunca una ruta libre: dakd solo limpia lo que el mismo midio); `comando` es el
/// comando exacto que se ejecutaria (solo en lo limpiable).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemEspacio {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub nombre: String,
    #[serde(default)]
    pub bytes: u64,
    /// Slug del proyecto (grupo `proyectos`).
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub comando: Option<String>,
    #[serde(default)]
    pub nota: Option<String>,
}

/// Un grupo de la medicion: `limpiable`, `proyectos`, `herramientas`, `conversaciones` u `otros`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrupoEspacio {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub nombre: String,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub nota: Option<String>,
    #[serde(default)]
    pub items: Vec<ItemEspacio>,
}

/// Respuesta de dakd a `PedirEspacio` / `MedirEspacio`. `medido_ts` (epoch s) falta si nunca se midio;
/// `parcial` = la medicion se corto por tiempo o por numero de entradas.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RespuestaEspacio {
    #[serde(default)]
    pub solicitud: u32,
    #[serde(default)]
    pub disco: Option<Disco>,
    #[serde(default)]
    pub medido_ts: Option<i64>,
    #[serde(default)]
    pub midiendo: bool,
    #[serde(default)]
    pub parcial: bool,
    #[serde(default)]
    pub grupos: Vec<GrupoEspacio>,
    #[serde(default)]
    pub error: Option<String>,
}

/// Carga JSON de `Tipo::PedirPesos`: las cosas que mas pesan dentro del workspace de un proyecto.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PedidoPesos {
    #[serde(default)]
    pub solicitud: u32,
    #[serde(default)]
    pub slug: String,
}

/// Una carpeta o archivo grande dentro del workspace: ruta relativa, solo nombres y tamanos.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PesoItem {
    #[serde(default)]
    pub ruta: String,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub carpeta: bool,
}

/// Respuesta de dakd a `PedirPesos`: hasta 20 `items` de mayor a menor y el `total` del workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RespuestaPesos {
    #[serde(default)]
    pub solicitud: u32,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub parcial: bool,
    #[serde(default)]
    pub items: Vec<PesoItem>,
    #[serde(default)]
    pub error: Option<String>,
}

/// Carga JSON de `Tipo::Limpiar`: los `id` (de `ItemEspacio`) que se quiere limpiar. dakd solo limpia lo
/// que el mismo midio con ese `id`; nunca una ruta ni un comando de la ventana.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PedidoLimpiar {
    #[serde(default)]
    pub solicitud: u32,
    #[serde(default)]
    pub ids: Vec<String>,
}

/// En que va un limpiador. `Fin` cierra la limpieza (su `liberado` es el total; `detalle` lleva el error
/// general si la limpieza ni empezo).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EstadoLimpieza {
    #[default]
    Limpiando,
    Hecho,
    Fallo,
    Omitido,
    Fin,
}

/// Carga JSON de `Tipo::Limpieza` (dakd -> ventana): una por cada paso de cada limpiador y una `Fin`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvanceLimpieza {
    #[serde(default)]
    pub solicitud: u32,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub nombre: String,
    #[serde(default)]
    pub estado: EstadoLimpieza,
    /// Bytes liberados (en `Hecho`; en `Fin`, el total).
    #[serde(default)]
    pub liberado: u64,
    /// Por que fallo o se omitio.
    #[serde(default)]
    pub detalle: Option<String>,
}

/// Carga JSON de `Tipo::PedirRevision`: crear en el gestor de tareas externo la tarjeta «Revisar que archivos grandes se
/// pueden borrar» de un proyecto (texto fijo; la ventana solo manda el slug, tras confirmacion).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PedidoRevision {
    #[serde(default)]
    pub solicitud: u32,
    #[serde(default)]
    pub slug: String,
}

/// Respuesta a `PedirRevision`: el id de la tarjeta creada, un `aviso` si algo quedo a medias (la nota)
/// o el `error`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RespuestaRevision {
    #[serde(default)]
    pub solicitud: u32,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub tarjeta: Option<String>,
    #[serde(default)]
    pub aviso: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

/// Qué se pide con `Tipo::PedirProyecto`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccionProyecto {
    /// Guardar la carpeta de `session_id` como proyecto.
    #[default]
    Guardar,
    /// Abrir `config.toml` en el editor.
    AbrirConfiguracion,
}

/// Carga JSON de `Tipo::PedirProyecto`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PedidoProyecto {
    #[serde(default)]
    pub solicitud: u32,
    #[serde(default)]
    pub accion: AccionProyecto,
    /// La sesión cuya carpeta se guarda (solo con `Guardar`).
    #[serde(default)]
    pub session_id: Option<String>,
}

/// Respuesta a `PedirProyecto`: lo que se hizo (`mensaje`, para mostrar) o el `error`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RespuestaProyecto {
    #[serde(default)]
    pub solicitud: u32,
    #[serde(default)]
    pub accion: AccionProyecto,
    #[serde(default)]
    pub mensaje: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

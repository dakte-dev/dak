//! Formato del volcado del relevo (`dakd relevar`): lo que el demonio viejo le pasa al nuevo por un `memfd`
//! (memoria anónima: nunca toca disco).
//!
//! Dos partes:
//!
//! 1. **Parte mínima, congelada para siempre.** Little-endian, sin versionar sus campos:
//!    ```text
//!    magia[8] "DAKRELVO" | u32 version | u32 relevos | u32 siguiente_panel
//!    u32 n_escucha  × (u32 tipo, i32 fd)        sockets de escucha heredados
//!    u32 n_paneles  × (u32 id, i32 pid, i32 fd) paneles VIVOS con su maestro del PTY
//!    u64 largo_resto
//!    ```
//!    Es lo único que hace falta para no soltar un PTY: cualquier versión futura debe seguir
//!    escribiéndola igual (la prueba `la_parte_minima_esta_congelada` lo vigila).
//! 2. **El resto** (`largo_resto` bytes): `u32 largo_json | JSON de `Resto` | blobs`. Su forma es la de
//!    `version`; si el binario nuevo no la entiende (versión mayor, JSON ilegible, blobs fuera de rango) cae al
//!    **modo rescate**: conserva paneles y sockets con solo la parte mínima y pierde el historial y la línea
//!    de eventos. Nunca cierra un PTY heredado por no entender el resto.

use serde::{Deserialize, Serialize};

use crate::almacen::AlmacenVolcado;

pub const MAGIA: &[u8; 8] = b"DAKRELVO";
pub const VERSION_FORMATO: u32 = 1;

/// Tipos de socket de escucha en la parte mínima.
pub const ESCUCHA_HTTP: u32 = 1;
pub const ESCUCHA_VENTANA: u32 = 2;
pub const ESCUCHA_CONTROL: u32 = 3;

const MAX_ESCUCHA: u32 = 16;
const MAX_PANELES: u32 = 4096;
/// Tope del resto (el volcado entero cabe de sobra: 20 paneles × 256 KB + el almacén).
const MAX_RESTO: u64 = 1 << 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Escucha {
    pub tipo: u32,
    pub fd: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PanelMinimo {
    pub id: u32,
    pub pid: i32,
    pub fd: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Minimo {
    pub version: u32,
    /// Cuántos relevos lleva el demonio (el nuevo suma uno).
    pub relevos: u32,
    pub siguiente_panel: u32,
    pub escucha: Vec<Escucha>,
    pub paneles: Vec<PanelMinimo>,
}

/// Un trozo del área de blobs (bytes binarios que no caben bien en JSON: anillos y colas de entrada).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blob {
    pub off: u64,
    pub len: u64,
}

/// Un panel en el resto: vivo o muerto (los muertos conservan su búfer y su código de salida).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PanelResto {
    pub id: u32,
    pub vivo: bool,
    pub pid: i32,
    pub cwd: String,
    pub titulo: Option<String>,
    #[serde(alias = "marca")]
    pub proyecto: Option<String>,
    /// Bytes totales que ha escrito el panel desde que nació (la posición absoluta del final del anillo).
    pub total: u64,
    /// Los últimos `min(total, 256 KB)` bytes de salida, de más antiguo a más nuevo.
    pub anillo: Blob,
    /// Lo tecleado que aún no se había entregado al PTY.
    pub entrada: Blob,
    pub codigo: Option<i32>,
    /// Orden de muerte (0 si vive).
    pub muerte: u64,
    /// Modos de terminal que tenía activados el programa del panel (se reenvían al reenganchar una ventana).
    #[serde(default)]
    pub modos: crate::modos::Modos,
    /// Bytes de entrada de la ventana aceptados por el panel (ver `Paneles::entradas`).
    #[serde(default)]
    pub entrada_consumida: u64,
}

/// Un hijo externo (sondeo o editor) que seguía en marcha al volcar: el demonio nuevo lo recoge al terminar y lo mata
/// a su plazo (`None` = sin plazo, p. ej. un editor).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sondeo {
    pub pid: i32,
    pub plazo_ms: Option<u64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Resto {
    /// Época del demonio (la misma tras un relevo; otra en uno recién arrancado).
    #[serde(default)]
    pub epoca: u64,
    pub paneles: Vec<PanelResto>,
    /// Sondeos y editores en curso (ver `Sondeo`).
    #[serde(default)]
    pub sondeos: Vec<Sondeo>,
    pub almacen: AlmacenVolcado,
}

/// Resultado de leer un volcado.
#[derive(Debug)]
pub struct Volcado {
    pub minimo: Minimo,
    /// `None` en modo rescate (ver `rescate`).
    pub resto: Option<Resto>,
    pub blobs: Vec<u8>,
    /// Por qué se entró en modo rescate, si se entró.
    pub rescate: Option<String>,
}

impl Volcado {
    /// Los bytes de un blob, si caen dentro del área de blobs.
    pub fn blob(&self, b: &Blob) -> Option<&[u8]> {
        blob_en(&self.blobs, b)
    }
}

fn blob_en<'a>(blobs: &'a [u8], b: &Blob) -> Option<&'a [u8]> {
    let fin = b.off.checked_add(b.len)?;
    blobs.get(usize::try_from(b.off).ok()?..usize::try_from(fin).ok()?)
}

/// Escribe el volcado entero.
pub fn codificar(m: &Minimo, resto: &Resto, blobs: &[u8]) -> Vec<u8> {
    let json = serde_json::to_vec(resto).unwrap_or_default();
    let largo_resto = 4 + json.len() as u64 + blobs.len() as u64;
    let mut v = Vec::with_capacity(96 + 24 * m.paneles.len() + largo_resto as usize);
    v.extend_from_slice(MAGIA);
    v.extend_from_slice(&m.version.to_le_bytes());
    v.extend_from_slice(&m.relevos.to_le_bytes());
    v.extend_from_slice(&m.siguiente_panel.to_le_bytes());
    v.extend_from_slice(&(m.escucha.len() as u32).to_le_bytes());
    for e in &m.escucha {
        v.extend_from_slice(&e.tipo.to_le_bytes());
        v.extend_from_slice(&e.fd.to_le_bytes());
    }
    v.extend_from_slice(&(m.paneles.len() as u32).to_le_bytes());
    for p in &m.paneles {
        v.extend_from_slice(&p.id.to_le_bytes());
        v.extend_from_slice(&p.pid.to_le_bytes());
        v.extend_from_slice(&p.fd.to_le_bytes());
    }
    v.extend_from_slice(&largo_resto.to_le_bytes());
    v.extend_from_slice(&(json.len() as u32).to_le_bytes());
    v.extend_from_slice(&json);
    v.extend_from_slice(blobs);
    v
}

/// Lector de enteros little-endian sobre un trozo de bytes.
struct Lector<'a>(&'a [u8]);

impl<'a> Lector<'a> {
    fn tomar(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.0.len() < n {
            return Err("volcado truncado".to_string());
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.tomar(4)?.try_into().map_err(|_| "volcado truncado")?))
    }
    fn i32(&mut self) -> Result<i32, String> {
        Ok(i32::from_le_bytes(self.tomar(4)?.try_into().map_err(|_| "volcado truncado")?))
    }
    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.tomar(8)?.try_into().map_err(|_| "volcado truncado")?))
    }
}

/// Lee un volcado. `Err` solo si la parte mínima no es válida (entonces no se debe hacer el relevo); un resto que
/// no se entiende no es un error: da `Volcado { resto: None, rescate: Some(motivo) }`.
pub fn decodificar(b: &[u8]) -> Result<Volcado, String> {
    let mut l = Lector(b);
    if l.tomar(8)? != MAGIA {
        return Err("no es un volcado de relevo (magia distinta)".to_string());
    }
    let version = l.u32()?;
    let relevos = l.u32()?;
    let siguiente_panel = l.u32()?;
    let n_escucha = l.u32()?;
    if n_escucha > MAX_ESCUCHA {
        return Err(format!("demasiados sockets de escucha: {n_escucha}"));
    }
    let mut escucha = Vec::new();
    for _ in 0..n_escucha {
        let tipo = l.u32()?;
        let fd = l.i32()?;
        if fd < 0 {
            return Err(format!("descriptor de escucha inválido: {fd}"));
        }
        escucha.push(Escucha { tipo, fd });
    }
    let n_paneles = l.u32()?;
    if n_paneles > MAX_PANELES {
        return Err(format!("demasiados paneles: {n_paneles}"));
    }
    let mut paneles = Vec::new();
    for _ in 0..n_paneles {
        let (id, pid, fd) = (l.u32()?, l.i32()?, l.i32()?);
        if fd < 0 || pid < 0 {
            return Err(format!("panel {id} con descriptor o pid inválido (fd={fd}, pid={pid})"));
        }
        paneles.push(PanelMinimo { id, pid, fd });
    }
    let largo_resto = l.u64()?;
    if largo_resto > MAX_RESTO || largo_resto > l.0.len() as u64 {
        return Err("el resto del volcado está truncado o es absurdo".to_string());
    }
    let minimo = Minimo { version, relevos, siguiente_panel, escucha, paneles };
    let resto_bytes = &l.0[..largo_resto as usize];
    let (resto, blobs, rescate) = leer_resto(version, resto_bytes);
    Ok(Volcado { minimo, resto, blobs, rescate })
}

fn leer_resto(version: u32, bytes: &[u8]) -> (Option<Resto>, Vec<u8>, Option<String>) {
    let rescate = |m: String| (None, Vec::new(), Some(m));
    if version != VERSION_FORMATO {
        return rescate(format!("formato de volcado {version} desconocido (este binario entiende el {VERSION_FORMATO})"));
    }
    let mut l = Lector(bytes);
    let largo_json = match l.u32() {
        Ok(n) => n as usize,
        Err(e) => return rescate(e),
    };
    let Ok(json) = l.tomar(largo_json) else { return rescate("JSON del volcado truncado".to_string()) };
    let resto: Resto = match serde_json::from_slice(json) {
        Ok(r) => r,
        Err(e) => return rescate(format!("JSON del volcado ilegible: {e}")),
    };
    let blobs = l.0.to_vec();
    for p in &resto.paneles {
        if blob_en(&blobs, &p.anillo).is_none() || blob_en(&blobs, &p.entrada).is_none() {
            return rescate(format!("blobs del panel {} fuera de rango", p.id));
        }
    }
    (Some(resto), blobs, None)
}

//! Entrega de la entrada de la ventana a cada panel por secuencia con reenvío (como una retransmisión).
//!
//! Los avisos y acuses de un relevo no pueden ser una garantía: la ventana puede estar lenta, el aviso puede no
//! salir a tiempo y lo que está en el socket cuando el demonio se reemplaza muere con él. Así que cada byte que la
//! ventana envía a un panel tiene un número (desplazamiento acumulado por panel) y la ventana guarda lo último
//! enviado (64 KB por panel, 2 MB en total). El demonio cuenta lo que ha aceptado de cada panel y se lo dice al
//! conectar (`Entrada`, con su época: la misma antes y después de un relevo, otra si es un demonio nuevo); la ventana
//! reenvía exactamente lo que va después de ese punto y el demonio descarta lo repetido. Si la época es otra, no se
//! reenvía nada: los ids de panel ya no son los mismos.
//!
//! Este módulo es la parte pura (sin hilos ni E/S): quien escribe en la conexión llama a sus métodos, que devuelven
//! las tramas a escribir.

use crate::{Control, InfoEntrada, Tipo, Trama};
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

/// Lo último enviado que se conserva por panel para poder reenviarlo.
pub const TOPE_BUFER_PANEL: usize = 64 * 1024;
/// Tope de todo lo guardado, sumados los paneles.
pub const TOPE_BUFER_TOTAL: usize = 2 * 1024 * 1024;
/// Una pausa por aviso de relevo que no se cancela ni se resuelve se levanta sola pasado este tiempo.
pub const PAUSA_MAXIMA: Duration = Duration::from_secs(3);
/// Bytes por trama `DatosSec` al reenviar.
const TROZO: usize = 32 * 1024;

/// Bit alto del desplazamiento de un `DatosSec`: «salto». La ventana lo pone cuando ya no tiene (porque se desbordó su
/// búfer) lo que va antes: el demonio puede aceptar el hueco. Sin esa señal, un hueco no se acepta (se pide reenviar).
const SALTO: u64 = 1 << 63;

/// `DatosSec`: `u64` LE con el desplazamiento del primer byte + los bytes.
pub fn datos_sec(panel: u32, desplazamiento: u64, bytes: &[u8]) -> Trama {
    construir(panel, desplazamiento, false, bytes)
}

/// Como `datos_sec`, con la señal de salto (ver `SALTO`).
pub fn datos_sec_con_salto(panel: u32, desplazamiento: u64, bytes: &[u8]) -> Trama {
    construir(panel, desplazamiento, true, bytes)
}

fn construir(panel: u32, desplazamiento: u64, salto: bool, bytes: &[u8]) -> Trama {
    let mut carga = Vec::with_capacity(8 + bytes.len());
    carga.extend_from_slice(&(desplazamiento & !SALTO | if salto { SALTO } else { 0 }).to_le_bytes());
    carga.extend_from_slice(bytes);
    Trama { tipo: Tipo::DatosSec, panel, carga }
}

/// Desplazamiento (sin la señal de salto) y bytes de una carga `DatosSec`; `None` si es más corta que el desplazamiento.
pub fn leer_datos_sec(carga: &[u8]) -> Option<(u64, &[u8])> {
    leer_datos_sec_ex(carga).map(|(o, _, b)| (o, b))
}

/// Desplazamiento, señal de salto y bytes de una carga `DatosSec`.
pub fn leer_datos_sec_ex(carga: &[u8]) -> Option<(u64, bool, &[u8])> {
    let (cab, bytes) = carga.split_first_chunk::<8>()?;
    let bruto = u64::from_le_bytes(*cab);
    Some((bruto & !SALTO, bruto & SALTO != 0, bytes))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Estado {
    #[default]
    Desconectado,
    /// Conexión nueva, saludo enviado, esperando la PRIMERA trama del demonio: hasta entonces no se escribe entrada.
    Esperando,
    Secuencia,
    /// La primera trama del demonio no fue un saludo (demonio antiguo): `Datos` sin secuencia durante toda la conexión.
    Antiguo,
}

#[derive(Debug, Default)]
struct Flujo {
    /// Desplazamiento del primer byte de `buf` en el flujo de entrada del panel.
    base: u64,
    buf: VecDeque<u8>,
    /// Hasta dónde se ha escrito en la conexión viva.
    escrito: u64,
    /// Lo más lejos que se ha escrito alguna vez (en esta o en una conexión anterior).
    max_escrito: u64,
    /// Ya no se tiene parte de lo que va antes (búfer desbordado): el próximo envío lleva la señal de salto.
    salto: bool,
}

impl Flujo {
    fn fin(&self) -> u64 {
        self.base + self.buf.len() as u64
    }

    /// Descarta `n` bytes del principio. `true` si entre ellos había bytes que nunca se llegaron a escribir.
    fn recortar(&mut self, n: usize) -> bool {
        let n = n.min(self.buf.len());
        self.buf.drain(..n);
        self.base += n as u64;
        let sin_escribir = self.escrito < self.base;
        if sin_escribir {
            self.escrito = self.base;
            self.salto = true;
        }
        sin_escribir
    }
}

#[derive(Debug, Default)]
pub struct Emisor {
    estado: Estado,
    pausado: Option<Instant>,
    epoca: Option<u64>,
    flujos: BTreeMap<u32, Flujo>,
    /// Lo último que el demonio dijo haber aceptado de cada panel (el desplazamiento con el que empieza un flujo nuevo).
    consumidas: BTreeMap<u32, u64>,
    /// Con un demonio antiguo: lo tecleado sin conexión o en pausa.
    antigua: Vec<(u32, Vec<u8>)>,
    perdida: bool,
    descarto: bool,
    /// Una conexión fue en modo antiguo (se enviaron `Datos` sin numerar): lo numerado ya no cuadra con lo que el demonio ha
    /// aceptado. Hasta el próximo saludo con secuencia, lo tecleado se guarda SIN numerar (en `antigua`, en orden) y el saludo
    /// lo numera a continuación de lo aceptado. Así ninguna transición de modo reordena ni pierde entrada.
    desfasado: bool,
}

impl Emisor {
    pub fn pausado(&self) -> bool {
        self.pausado.is_some()
    }

    /// Bytes guardados para reenviar, sumados los paneles.
    pub fn bytes_guardados(&self) -> usize {
        self.flujos.values().map(|f| f.buf.len()).sum()
    }

    /// `true` (una vez) si se perdió entrada: no cupo en el búfer o ya no estaba cuando el demonio pidió reenviarla.
    pub fn perdida_tomar(&mut self) -> bool {
        std::mem::take(&mut self.perdida)
    }

    /// `true` (una vez) si el demonio es otro (época distinta) y se descartó entrada que esperaba reenvío.
    pub fn epoca_cambio_y_descarto(&mut self) -> bool {
        std::mem::take(&mut self.descarto)
    }

    /// Hay conexión nueva: devuelve el saludo (`Control::Secuencia`) y pasa a esperar la primera trama del demonio. La
    /// negociación es de cada conexión y nunca depende del tiempo: hasta esa trama no se envía ninguna entrada.
    pub fn conectar(&mut self, _ahora: Instant) -> Vec<Trama> {
        for f in self.flujos.values_mut() {
            f.escrito = f.base;
        }
        self.estado = Estado::Esperando;
        vec![Trama { tipo: Tipo::Control, panel: 0, carga: serde_json::to_vec(&Control::Secuencia).unwrap_or_default() }]
    }

    /// Llegó la PRIMERA trama de esta conexión. `Some(info)` si es el saludo del demonio (`Entrada`): se sigue por secuencia.
    /// `None` si es cualquier otra cosa (un demonio antiguo): `Datos` sin secuencia hasta que la conexión se corte, sin
    /// cambiar a mitad; lo guardado sale primero.
    pub fn primera_trama(&mut self, saludo: Option<&InfoEntrada>) -> Vec<Trama> {
        match saludo {
            Some(info) => self.saludo(info, Instant::now()),
            None => self.sin_saludo(),
        }
    }

    fn sin_saludo(&mut self) -> Vec<Trama> {
        if self.estado != Estado::Esperando {
            return Vec::new();
        }
        self.estado = Estado::Antiguo;
        self.desfasado = true;
        // Lo guardado y nunca escrito sale como `Datos` (lo ya escrito en una conexión anterior no se repite).
        for (panel, f) in std::mem::take(&mut self.flujos) {
            let desde = f.max_escrito.saturating_sub(f.base) as usize;
            let bytes: Vec<u8> = f.buf.into_iter().skip(desde).collect();
            if !bytes.is_empty() {
                self.antigua.push((panel, bytes));
            }
        }
        if self.pausado.is_none() {
            self.vaciar_antigua()
        } else {
            Vec::new()
        }
    }

    /// La conexión se cortó.
    pub fn desconectar(&mut self) {
        self.estado = Estado::Desconectado;
        self.pausado = None;
    }

    fn vaciar_antigua(&mut self) -> Vec<Trama> {
        std::mem::take(&mut self.antigua).into_iter().map(|(panel, carga)| Trama { tipo: Tipo::Datos, panel, carga }).collect()
    }

    /// Escribe lo que aún no está escrito de cada flujo (reenvío o reanudación).
    fn pendientes(&mut self) -> Vec<Trama> {
        let mut v = Vec::new();
        for (&panel, f) in self.flujos.iter_mut() {
            if f.escrito < f.base {
                f.escrito = f.base;
            }
            let desde = (f.escrito - f.base) as usize;
            if desde >= f.buf.len() {
                continue;
            }
            let bytes: Vec<u8> = f.buf.iter().skip(desde).copied().collect();
            let mut off = f.escrito;
            for trozo in bytes.chunks(TROZO) {
                v.push(if std::mem::take(&mut f.salto) { datos_sec_con_salto(panel, off, trozo) } else { datos_sec(panel, off, trozo) });
                off += trozo.len() as u64;
            }
            f.escrito = f.fin();
            f.max_escrito = f.max_escrito.max(f.escrito);
        }
        v
    }

    /// Guarda `bytes` al final del flujo de `panel` (numerados a continuación de lo que se sabe aceptado) con los topes de
    /// búfer; lo que no cabe se cuenta como pérdida.
    fn anexar(&mut self, panel: u32, bytes: &[u8]) {
        let base = self.consumidas.get(&panel).copied().unwrap_or(0);
        let f = self.flujos.entry(panel).or_insert_with(|| Flujo { base, buf: VecDeque::new(), escrito: base, max_escrito: base, salto: false });
        f.buf.extend(bytes);
        if f.buf.len() > TOPE_BUFER_PANEL {
            let exceso = f.buf.len() - TOPE_BUFER_PANEL;
            self.perdida |= f.recortar(exceso);
        }
        while self.bytes_guardados() > TOPE_BUFER_TOTAL {
            let exceso = self.bytes_guardados() - TOPE_BUFER_TOTAL;
            let Some(f) = self.flujos.values_mut().max_by_key(|f| f.buf.len()) else { break };
            self.perdida |= f.recortar(exceso);
        }
    }

    /// El usuario tecleó (o pegó) `bytes` en `panel`. Devuelve lo que hay que escribir ya en la conexión.
    pub fn teclear(&mut self, panel: u32, bytes: &[u8], _ahora: Instant) -> Vec<Trama> {
        if bytes.is_empty() {
            return Vec::new();
        }
        if self.estado == Estado::Antiguo && self.pausado.is_none() {
            return vec![Trama { tipo: Tipo::Datos, panel, carga: bytes.to_vec() }];
        }
        if self.estado == Estado::Antiguo || self.desfasado {
            let ya: usize = self.antigua.iter().filter(|(p, _)| *p == panel).map(|(_, b)| b.len()).sum();
            let caben = TOPE_BUFER_PANEL.saturating_sub(ya).min(bytes.len());
            if caben > 0 {
                self.antigua.push((panel, bytes[..caben].to_vec()));
            }
            if caben < bytes.len() {
                self.perdida = true; // no cupo: se avisa
            }
            return Vec::new();
        }
        self.anexar(panel, bytes);
        if self.estado == Estado::Secuencia && self.pausado.is_none() {
            return self.pendientes();
        }
        Vec::new()
    }

    /// Llegó `Entrada` del demonio: el saludo (primera de la conexión) o una confirmación. Devuelve lo que hay que reenviar.
    pub fn saludo(&mut self, info: &InfoEntrada, _ahora: Instant) -> Vec<Trama> {
        // Un saludo fuera de lugar (conexión cortada, o un demonio que ya se dio por antiguo en esta conexión) no cambia nada.
        if !matches!(self.estado, Estado::Esperando | Estado::Secuencia) {
            return Vec::new();
        }
        let primero = self.estado == Estado::Esperando;
        let primera_vez = self.epoca.is_none();
        if self.epoca.is_some_and(|e| e != info.epoca) {
            // Otro demonio: los ids de panel pueden ser otros. Nada de reenviar, y las colas se vacían.
            self.descarto = self.flujos.values().any(|f| !f.buf.is_empty()) || !self.antigua.is_empty();
            self.flujos.clear();
            self.antigua.clear();
        }
        self.epoca = Some(info.epoca);
        self.consumidas = info.paneles.iter().copied().collect();
        if primera_vez {
            // Primera conexión de esta ventana: lo tecleado antes del saludo se numera a partir de lo que el demonio
            // ya había aceptado (de otra ventana anterior).
            for (&panel, f) in self.flujos.iter_mut() {
                let c = self.consumidas.get(&panel).copied().unwrap_or(0);
                f.base = c;
                f.escrito = c;
                f.max_escrito = f.max_escrito.max(c);
            }
        }
        // Entrada que quedó guardada en modo antiguo (una pausa por aviso de relevo en una conexión sin secuencia): pasa a la
        // secuencia de su panel, numerada a continuación de lo aceptado en esta época. Ninguna transición de modo deja entrada
        // sin enviar: si el panel ya no existe se avisa (y con otra época ya se descartó arriba, con aviso).
        for (panel, bytes) in std::mem::take(&mut self.antigua) {
            if self.consumidas.contains_key(&panel) {
                self.anexar(panel, &bytes);
            } else {
                self.perdida = true;
            }
        }
        self.desfasado = false;
        let consumidas = self.consumidas.clone();
        self.flujos.retain(|panel, _| consumidas.contains_key(panel));
        for (panel, f) in self.flujos.iter_mut() {
            let c = consumidas[panel];
            if c > f.fin() {
                // El demonio aceptó más de lo que se numeró (tramo en modo antiguo): se parte de su cuenta.
                f.buf.clear();
                f.base = c;
                f.escrito = c;
                f.max_escrito = f.max_escrito.max(c);
            } else if c >= f.base {
                let n = (c - f.base) as usize;
                f.buf.drain(..n);
                f.base = c;
                if f.escrito < c {
                    f.escrito = c;
                }
            } else {
                // Lo que el demonio no recibió ya no está en el búfer: se avisa y el reenvío lleva la señal de salto.
                self.perdida = true;
                f.salto = true;
            }
            // En el saludo se reenvía todo lo no aceptado; después, solo los paneles que el demonio pide (descartó parte).
            if primero || info.reenviar.contains(panel) {
                f.escrito = f.base;
            }
        }
        self.estado = Estado::Secuencia;
        if (primero || !info.reenviar.is_empty()) && self.pausado.is_none() {
            return self.pendientes();
        }
        Vec::new()
    }

    /// El demonio avisó de un relevo: devuelve el acuse (`RelevoListo`) y, hasta `reanudar`, nada se escribe.
    pub fn pausar(&mut self, ahora: Instant) -> Vec<Trama> {
        self.pausado = Some(ahora);
        if self.estado == Estado::Desconectado {
            return Vec::new();
        }
        vec![Trama { tipo: Tipo::RelevoListo, panel: 0, carga: Vec::new() }]
    }

    /// El relevo se canceló (o la pausa venció): lo guardado se entrega por la misma conexión.
    pub fn reanudar(&mut self, _ahora: Instant) -> Vec<Trama> {
        self.pausado = None;
        match self.estado {
            Estado::Secuencia => self.pendientes(),
            Estado::Antiguo => self.vaciar_antigua(),
            _ => Vec::new(),
        }
    }

    /// Reloj: solo vence la pausa por aviso de relevo que nadie resuelve. La negociación no depende del tiempo.
    pub fn tick(&mut self, ahora: Instant) -> Vec<Trama> {
        if self.pausado.is_some_and(|d| ahora.saturating_duration_since(d) >= PAUSA_MAXIMA) {
            return self.reanudar(ahora);
        }
        Vec::new()
    }
}

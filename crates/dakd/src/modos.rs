//! Rastreador barato de los modos de terminal que activa el programa de un panel.
//!
//! Al reengancharse, la ventana hace `ESC c` (reinicio completo) y redibuja el anillo de 256 KB: los modos que el
//! programa activó antes (pegado entre corchetes, teclas de cursor de aplicación, teclado numérico, ratón, foco)
//! se pierden, y con ellos el pegado multilínea de Claude Code. El rastreador mira la salida de cada panel buscando
//! `CSI ? n h/l` de esa lista y `ESC =`/`ESC >`, guarda el estado y dakd lo reenvía tras el anillo.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Los modos privados que se siguen.
pub const MODOS_SEGUIDOS: [u16; 7] = [1, 1000, 1002, 1003, 1004, 1006, 2004];
/// Largo máximo de los parámetros de una secuencia; más allá se descarta (basura).
const MAX_PARAMS: usize = 128;

/// Estado que se conserva (y viaja en el volcado del relevo).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Modos {
    #[serde(default)]
    pub activos: BTreeSet<u16>,
    /// `ESC =` (teclado numérico de aplicación) activo.
    #[serde(default)]
    pub teclado_aplicacion: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Fase {
    #[default]
    Normal,
    Esc,
    /// Tras `ESC [`.
    Csi,
}

#[derive(Debug, Clone, Default)]
pub struct Rastreador {
    modos: Modos,
    fase: Fase,
    privada: bool,
    /// Parámetros acumulados (dígitos y `;`) de la secuencia en curso.
    params: Vec<u8>,
    /// La secuencia en curso no sirve (demasiado larga o con bytes raros): se ignora hasta su final.
    descartada: bool,
}

impl Rastreador {
    pub fn con(modos: Modos) -> Self {
        Rastreador { modos, ..Default::default() }
    }

    pub fn modos(&self) -> &Modos {
        &self.modos
    }

    fn reiniciar_secuencia(&mut self) {
        self.fase = Fase::Normal;
        self.privada = false;
        self.params.clear();
        self.descartada = false;
    }

    /// Procesa una lectura de salida del panel. Las secuencias pueden venir partidas entre lecturas.
    pub fn alimentar(&mut self, datos: &[u8]) {
        for &b in datos {
            match self.fase {
                Fase::Normal => {
                    if b == 0x1b {
                        self.fase = Fase::Esc;
                    }
                }
                Fase::Esc => match b {
                    b'[' => {
                        self.fase = Fase::Csi;
                        self.privada = false;
                        self.params.clear();
                        self.descartada = false;
                    }
                    b'=' => {
                        self.modos.teclado_aplicacion = true;
                        self.reiniciar_secuencia();
                    }
                    b'>' => {
                        self.modos.teclado_aplicacion = false;
                        self.reiniciar_secuencia();
                    }
                    b'c' => {
                        self.modos = Modos::default();
                        self.reiniciar_secuencia();
                    }
                    0x1b => {} // otro ESC: sigue esperando
                    _ => self.reiniciar_secuencia(),
                },
                Fase::Csi => match b {
                    0x1b => {
                        self.reiniciar_secuencia();
                        self.fase = Fase::Esc;
                    }
                    // CAN y SUB cancelan la secuencia; los demás C0 se ejecutan y la secuencia continúa (como `vte`).
                    0x18 | 0x1a => self.reiniciar_secuencia(),
                    0x00..=0x17 | 0x19 | 0x1c..=0x1f => {}
                    b'?' if self.params.is_empty() && !self.privada => self.privada = true,
                    b'0'..=b'9' | b';' => {
                        if self.params.len() >= MAX_PARAMS {
                            self.descartada = true;
                        } else {
                            self.params.push(b);
                        }
                    }
                    b'h' | b'l' => {
                        if self.privada && !self.descartada {
                            self.aplicar(b == b'h');
                        }
                        self.reiniciar_secuencia();
                    }
                    // Cualquier otro byte (final de otra secuencia, intermedios, controles): no es lo que se busca.
                    _ => self.reiniciar_secuencia(),
                },
            }
        }
    }

    fn aplicar(&mut self, activar: bool) {
        for p in self.params.split(|&b| b == b';') {
            let Some(n) = std::str::from_utf8(p).ok().and_then(|t| t.parse::<u16>().ok()) else { continue };
            if !MODOS_SEGUIDOS.contains(&n) {
                continue;
            }
            if activar {
                self.modos.activos.insert(n);
            } else {
                self.modos.activos.remove(&n);
            }
        }
    }

    /// Lo que hay que enviar a una terminal recién reiniciada para dejar los modos como estaban: `CSI ? n h` de cada
    /// modo activo (en orden numérico) y `ESC =` si el teclado numérico es de aplicación.
    pub fn secuencias(&self) -> Vec<u8> {
        let mut v = Vec::new();
        for n in &self.modos.activos {
            v.extend_from_slice(format!("\x1b[?{n}h").as_bytes());
        }
        if self.modos.teclado_aplicacion {
            v.extend_from_slice(b"\x1b=");
        }
        v
    }
}

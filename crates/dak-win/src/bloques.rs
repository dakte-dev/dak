//! Bloques por comando (integración de shell OSC 133). Parte pura, sin GPUI ni alacritty:
//! un prefiltro de bytes que detecta `ESC ] 133 ; X [; ...] (BEL | ESC \)` aunque llegue cortada
//! entre trozos, y el modelo de bloques con su tope por panel.
//!
//! Las líneas son absolutas: historial del grid más fila del cursor en el punto de la señal.

use crate::saneado::sanear;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Tope de bloques por panel: al pasarse se descarta el más antiguo.
pub const MAX_BLOQUES: usize = 500;
/// Carga máxima de una secuencia OSC; una más larga se abandona sin señal.
const MAX_OSC: usize = 4096;
/// Máximo de caracteres de la orden que se guardan en la carga OSC (el modelo la recorta más).
const MAX_ORDEN: usize = 1000;
/// Máximo de caracteres de la orden que guarda un bloque.
const MAX_ORDEN_BLOQUE: usize = 300;

/// Orden apta para pintar: sin controles C0/C1 ni caracteres de formato invisible (bidi, ancho cero),
/// los saltos de línea como espacio y recortada. La orden viene del flujo del panel y cualquier programa puede forjarla.
pub fn sanear_orden(o: &str) -> String {
    let con_espacios: String = o.chars().map(|c| if matches!(c, '\n' | '\r' | '\t') { ' ' } else { c }).collect();
    sanear(&con_espacios, None).chars().take(MAX_ORDEN_BLOQUE).collect()
}

/// Señal OSC 133 ya interpretada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Senal {
    /// `A`: empieza el prompt.
    Prompt,
    /// `B`: termina el prompt (empieza lo que teclea el usuario).
    FinPrompt,
    /// `C`: empieza la salida; la integración de Dak añade `cmd=<orden>`.
    Salida { orden: Option<String> },
    /// `D[;código]`: fin del comando.
    Fin { codigo: Option<i32> },
    /// `ESC [ 3 J` (borrar historial, lo que hace `clear`) o `ESC c` (reset): las líneas absolutas
    /// guardadas dejan de valer. No es OSC 133, pero invalida los bloques igual.
    BorrarHistorial,
    /// OSC 7 (`file://host/ruta`): directorio actual del shell, ya decodificado. No es una señal de
    /// bloque; el panel lo guarda para resolver rutas relativas.
    Cwd(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Estado {
    #[default]
    Normal,
    /// Se vio ESC.
    Esc,
    /// Dentro de `ESC [`, acumulando parámetros hasta el byte final.
    Csi,
    /// Dentro de `ESC ]`, acumulando la carga.
    Carga,
    /// Dentro de la carga se vio ESC (¿cierre `ESC \`?).
    CargaEsc,
}

/// Detector de OSC 133 sobre el flujo de bytes. No modifica nada: solo dice dónde terminan las
/// secuencias, para que quien lo use pase los bytes enteros al parser por tramos.
#[derive(Debug, Default)]
pub struct Prefiltro {
    estado: Estado,
    carga: Vec<u8>,
    /// La carga superó `MAX_OSC`: se ignora hasta el terminador.
    excedida: bool,
}

impl Prefiltro {
    /// Recorre `bytes` y devuelve, por cada señal 133 completa, el índice (exclusivo) donde acaba
    /// su terminador dentro de este trozo. El estado se conserva entre llamadas.
    pub fn cortes(&mut self, bytes: &[u8]) -> Vec<(usize, Senal)> {
        let mut out = Vec::new();
        for (i, &b) in bytes.iter().enumerate() {
            match self.estado {
                Estado::Normal => {
                    if b == 0x1b {
                        self.estado = Estado::Esc;
                    }
                }
                Estado::Esc => match b {
                    b']' => self.abrir(),
                    b'[' => {
                        self.estado = Estado::Csi;
                        self.carga.clear();
                    }
                    b'c' => {
                        self.estado = Estado::Normal;
                        out.push((i + 1, Senal::BorrarHistorial));
                    }
                    0x1b => {}
                    _ => self.estado = Estado::Normal,
                },
                Estado::Csi => match b {
                    // Parámetros e intermedios (0x20..=0x3f): se acumulan, con tope.
                    0x20..=0x3f => {
                        if self.carga.len() < 16 {
                            self.carga.push(b);
                        } else {
                            self.estado = Estado::Normal;
                        }
                    }
                    0x40..=0x7e => {
                        self.estado = Estado::Normal;
                        if b == b'J' && self.carga == b"3" {
                            out.push((i + 1, Senal::BorrarHistorial));
                        }
                    }
                    0x1b => self.estado = Estado::Esc,
                    _ => self.estado = Estado::Normal,
                },
                Estado::Carga => match b {
                    0x07 => self.cerrar(i + 1, &mut out),
                    0x1b => self.estado = Estado::CargaEsc,
                    // CAN y SUB cancelan la secuencia.
                    0x18 | 0x1a => self.estado = Estado::Normal,
                    _ => {
                        if self.carga.len() < MAX_OSC {
                            self.carga.push(b);
                        } else {
                            self.excedida = true;
                        }
                    }
                },
                Estado::CargaEsc => match b {
                    b'\\' => self.cerrar(i + 1, &mut out),
                    b']' => self.abrir(),
                    0x1b => {}
                    _ => self.estado = Estado::Normal,
                },
            }
        }
        out
    }

    fn abrir(&mut self) {
        self.estado = Estado::Carga;
        self.carga.clear();
        self.excedida = false;
    }

    fn cerrar(&mut self, fin: usize, out: &mut Vec<(usize, Senal)>) {
        self.estado = Estado::Normal;
        if !self.excedida {
            if let Some(m) = interpretar(&self.carga) {
                out.push((fin, m));
            }
        }
        self.carga.clear();
    }
}

/// Ruta de un OSC 7 (`7;file://host/ruta`): se quita el equipo, se decodifica el `%XX` y se exige
/// UTF-8 sin controles (el flujo del panel lo puede forjar cualquier programa).
fn cwd_de_osc7(carga: &[u8]) -> Option<String> {
    let resto = carga.strip_prefix(b"7;file://")?;
    let ruta = &resto[resto.iter().position(|&b| b == b'/')?..];
    let mut bytes = Vec::with_capacity(ruta.len());
    let mut i = 0;
    while i < ruta.len() {
        if ruta[i] == b'%' {
            let h = std::str::from_utf8(ruta.get(i + 1..i + 3)?).ok()?;
            bytes.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            bytes.push(ruta[i]);
            i += 1;
        }
    }
    let t = String::from_utf8(bytes).ok()?;
    (!t.chars().any(char::is_control)).then_some(t)
}

/// Interpreta la carga de una OSC (`133;X[;...]` u `7;file://...`); `None` si no es una señal conocida.
fn interpretar(carga: &[u8]) -> Option<Senal> {
    if carga.starts_with(b"7;") {
        return cwd_de_osc7(carga).map(Senal::Cwd);
    }
    let resto = carga.strip_prefix(b"133;")?;
    let (letra, params) = match resto.iter().position(|&b| b == b';') {
        Some(i) => (&resto[..i], &resto[i + 1..]),
        None => (resto, &resto[resto.len()..]),
    };
    match letra {
        b"A" => Some(Senal::Prompt),
        b"B" => Some(Senal::FinPrompt),
        b"C" => {
            let orden = if let Some(o) = params.strip_prefix(b"cmd=") {
                Some(o)
            } else {
                params.windows(5).position(|w| w == b";cmd=").map(|i| &params[i + 5..])
            };
            let orden = orden.map(|o| String::from_utf8_lossy(o).chars().take(MAX_ORDEN).collect::<String>());
            Some(Senal::Salida { orden })
        }
        b"D" => {
            let primero = params.split(|&b| b == b';').next().unwrap_or(&[]);
            let codigo = std::str::from_utf8(primero).ok().and_then(|t| t.trim().parse::<i32>().ok());
            Some(Senal::Fin { codigo })
        }
        _ => None,
    }
}

/// Un comando y su salida. Todas las líneas son absolutas.
#[derive(Debug, Clone, PartialEq)]
pub struct Bloque {
    /// Primera línea del prompt (`A`).
    pub inicio: usize,
    /// Línea de la orden (`B`: donde acaba el prompt); la cabecera del bloque se dibuja sobre ella.
    /// Sin `B` es `inicio`.
    pub cabecera: usize,
    /// Primera línea de la salida (`C`); sin ella el bloque aún es solo un prompt.
    pub salida: Option<usize>,
    /// Línea siguiente a la última de la salida (`D`).
    pub fin: Option<usize>,
    pub orden: String,
    pub codigo: Option<i32>,
    pub desde: Option<Instant>,
    pub duracion: Option<Duration>,
}

impl Bloque {
    /// Ejecutándose: ya empezó la salida y todavía no terminó.
    pub fn en_curso(&self) -> bool {
        self.salida.is_some() && self.fin.is_none()
    }

    fn cerrar(&mut self, fin: usize, codigo: Option<i32>, ahora: Instant) {
        self.fin = Some(fin);
        self.codigo = codigo;
        self.duracion = self.desde.map(|d| ahora.saturating_duration_since(d));
    }

    /// Terminó con código distinto de 0.
    pub fn mal(&self) -> bool {
        matches!(self.codigo, Some(c) if c != 0)
    }
}

/// Bloques de un panel, del más antiguo al más reciente.
#[derive(Debug, Default)]
pub struct Bloques {
    lista: VecDeque<Bloque>,
}

impl Bloques {
    /// Registra una señal en la línea y columna absolutas del cursor. `alterna`: la pantalla
    /// alterna está activa y no se arma nada (`vim`, `htop`).
    pub fn señal(&mut self, m: Senal, linea: usize, columna: usize, alterna: bool, ahora: Instant) {
        if m == Senal::BorrarHistorial {
            self.lista.clear();
            return;
        }
        if alterna || matches!(m, Senal::Cwd(_)) {
            return;
        }
        match m {
            Senal::Prompt => {
                match self.lista.back_mut() {
                    // Prompt que nunca ejecutó nada (Enter vacío, Ctrl+C): se sustituye.
                    Some(u) if u.salida.is_none() => {
                        self.lista.pop_back();
                    }
                    // Salida sin `D`: se cierra sin código.
                    Some(u) if u.en_curso() => u.cerrar(linea, None, ahora),
                    _ => {}
                }
                self.lista.push_back(Bloque { inicio: linea, cabecera: linea, salida: None, fin: None, orden: String::new(), codigo: None, desde: None, duracion: None });
                while self.lista.len() > MAX_BLOQUES {
                    self.lista.pop_front();
                }
            }
            Senal::BorrarHistorial | Senal::Cwd(_) => {}
            Senal::FinPrompt => {
                if let Some(u) = self.lista.back_mut().filter(|u| u.salida.is_none()) {
                    u.cabecera = linea;
                }
            }
            Senal::Salida { orden } => {
                if let Some(u) = self.lista.back_mut().filter(|u| u.salida.is_none()) {
                    u.salida = Some(linea);
                    u.orden = sanear_orden(&orden.unwrap_or_default());
                    u.desde = Some(ahora);
                }
            }
            Senal::Fin { codigo } => {
                if let Some(u) = self.lista.back_mut().filter(|u| u.en_curso()) {
                    // Con el cursor a mitad de línea, esa línea también es salida.
                    u.cerrar(linea + usize::from(columna > 0), codigo, ahora);
                }
            }
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Bloque> {
        self.lista.iter()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.lista.len()
    }

    pub fn vaciar(&mut self) {
        self.lista.clear();
    }

    /// Olvida los bloques que empiezan antes de `linea` (el historial ya no los conserva).
    pub fn descartar_antes(&mut self, linea: usize) {
        while self.lista.front().is_some_and(|b| b.inicio < linea) {
            self.lista.pop_front();
        }
    }

    /// Índice del bloque cuya cabecera (`cabecera..salida`: la línea de la orden) contiene la línea.
    pub fn cabecera_en(&self, linea: usize) -> Option<usize> {
        self.lista.iter().rposition(|b| b.salida.is_some_and(|s| b.cabecera <= linea && linea < s))
    }

    /// Líneas `(primera, última)` de la salida del bloque; en curso, hasta `hasta`.
    pub fn rango_salida(&self, i: usize, hasta: usize) -> Option<(usize, usize)> {
        let b = self.lista.get(i)?;
        let primera = b.salida?;
        let ultima = match b.fin {
            Some(f) => f.checked_sub(1)?,
            None => hasta,
        };
        (ultima >= primera).then_some((primera, ultima))
    }

    /// Inicio del último bloque que empieza antes de `linea`.
    pub fn anterior(&self, linea: usize) -> Option<usize> {
        self.lista.iter().rev().find(|b| b.salida.is_some() && b.inicio < linea).map(|b| b.inicio)
    }

    /// Inicio del primer bloque (con salida) que empieza después de `linea`.
    pub fn siguiente(&self, linea: usize) -> Option<usize> {
        self.lista.iter().find(|b| b.salida.is_some() && b.inicio > linea).map(|b| b.inicio)
    }
}

/// Fila de pantalla de una línea absoluta (negativa por encima de la vista, `>= filas` por debajo).
/// `base`: líneas ya descartadas del historial; `desplaz`: líneas que la vista está desplazada hacia arriba.
pub fn fila_de(linea: usize, base: usize, historial: usize, desplaz: usize) -> i64 {
    linea as i64 - (base + historial) as i64 + desplaz as i64
}

/// Línea absoluta de una fila de pantalla (inversa de `fila_de`); `None` si queda antes del origen.
pub fn linea_de(fila: i64, base: usize, historial: usize, desplaz: usize) -> Option<usize> {
    usize::try_from(fila + (base + historial) as i64 - desplaz as i64).ok()
}

/// Duración como en el diseño: `0,1 s`, `3,8 s`, `1 m 13 s`, `2 h 5 m`.
pub fn duracion_texto(d: Duration) -> String {
    let decimas = (d.as_millis() + 50) / 100;
    if decimas < 600 {
        return format!("{},{} s", decimas / 10, decimas % 10);
    }
    let s = d.as_secs();
    if s < 3600 {
        format!("{} m {} s", s / 60, s % 60)
    } else {
        format!("{} h {} m", s / 3600, s % 3600 / 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t0() -> Instant {
        Instant::now()
    }

    fn todas(p: &mut Prefiltro, trozos: &[&[u8]]) -> Vec<Senal> {
        trozos.iter().flat_map(|t| p.cortes(t).into_iter().map(|(_, m)| m)).collect()
    }

    #[test]
    fn prefiltro_detecta_las_cuatro_senales_con_bel_y_st() {
        let mut p = Prefiltro::default();
        let r = p.cortes(b"\x1b]133;A\x07$ \x1b]133;B\x1b\\ls\r\n\x1b]133;C;cmd=ls -la\x07out\x1b]133;D;2\x07");
        let señales: Vec<_> = r.iter().map(|(_, m)| m.clone()).collect();
        assert_eq!(
            señales,
            vec![Senal::Prompt, Senal::FinPrompt, Senal::Salida { orden: Some("ls -la".into()) }, Senal::Fin { codigo: Some(2) }]
        );
        // El corte cae justo después del terminador.
        assert_eq!(r[0].0, b"\x1b]133;A\x07".len());
    }

    #[test]
    fn prefiltro_secuencia_cortada_entre_trozos() {
        let mut p = Prefiltro::default();
        assert!(p.cortes(b"hola\x1b").is_empty());
        assert!(p.cortes(b"]13").is_empty());
        let r = p.cortes(b"3;D;7\x1b");
        assert!(r.is_empty());
        let r = p.cortes(b"\\resto");
        assert_eq!(r, vec![(1, Senal::Fin { codigo: Some(7) })]);
        // Byte a byte da el mismo resultado.
        let mut p = Prefiltro::default();
        let seq = b"x\x1b]133;C;cmd=a;b\x07y";
        let trozos: Vec<&[u8]> = seq.chunks(1).collect();
        assert_eq!(todas(&mut p, &trozos), vec![Senal::Salida { orden: Some("a;b".into()) }]);
    }

    #[test]
    fn prefiltro_ignora_otras_osc_y_basura() {
        let mut p = Prefiltro::default();
        let r = p.cortes(b"\x1b]0;titulo\x07\x1b]9;otra\x07\x1b[31mrojo\x1b]1337;x\x07\x1b]133;Z\x07");
        assert!(r.is_empty());
        // Una OSC 133 interrumpida por otra ESC ] empieza de nuevo.
        let r = p.cortes(b"\x1b]133;A\x1b]133;D\x07");
        assert_eq!(r.into_iter().map(|(_, m)| m).collect::<Vec<_>>(), vec![Senal::Fin { codigo: None }]);
        // Una carga desmesurada se abandona y el flujo se recupera.
        let mut larga = b"\x1b]133;C;cmd=".to_vec();
        larga.extend(std::iter::repeat(b'x').take(MAX_OSC + 10));
        larga.extend_from_slice(b"\x07\x1b]133;A\x07");
        assert_eq!(p.cortes(&larga).into_iter().map(|(_, m)| m).collect::<Vec<_>>(), vec![Senal::Prompt]);
    }

    #[test]
    fn osc7_captura_el_cwd() {
        let mut p = Prefiltro::default();
        let r = p.cortes(b"x\x1b]7;file://miequipo/home/u/Mi%20carpeta/%C3%B1\x07y");
        assert_eq!(r, vec![(b"x\x1b]7;file://miequipo/home/u/Mi%20carpeta/%C3%B1\x07".len(), Senal::Cwd("/home/u/Mi carpeta/ñ".into()))]);
        // Sin equipo, con terminador ST y cortado entre trozos.
        let mut p = Prefiltro::default();
        assert!(p.cortes(b"\x1b]7;file:///tm").is_empty());
        assert_eq!(todas(&mut p, &[b"p/x\x1b", b"\\"]), vec![Senal::Cwd("/tmp/x".into())]);
        // Lo que no es un `file://` con ruta absoluta limpia no es un cwd: ni una URL ajena, ni bytes
        // inválidos, ni controles forjados con %0A o %00, ni una ruta relativa.
        let mut p = Prefiltro::default();
        for malo in [
            &b"\x1b]7;http://x/tmp\x07"[..],
            b"\x1b]7;file://h/tmp/%FF%FE\x07",
            b"\x1b]7;file://h/tmp/a%0Ab\x07",
            b"\x1b]7;file://h/tmp/a%00b\x07",
            b"\x1b]7;file://h/tmp/a%1b[31m\x07",
            b"\x1b]7;file://h\x07",
            b"\x1b]7;relativo\x07",
            b"\x1b]7;file://h/tmp/%zz\x07",
        ] {
            assert!(p.cortes(malo).is_empty(), "{}", String::from_utf8_lossy(malo));
        }
        // Una señal 133 sigue funcionando después.
        assert_eq!(todas(&mut p, &[b"\x1b]133;A\x07"]), vec![Senal::Prompt]);
    }

    #[test]
    fn prefiltro_detecta_el_borrado_del_historial() {
        let mut p = Prefiltro::default();
        // `clear` envía ESC[H ESC[2J ESC[3J; RIS es ESC c. Otras CSI (incluida ESC[2J sola) no cuentan.
        let r = p.cortes(b"\x1b[H\x1b[2J\x1b[3;1H\x1b[31m\x1b[3J\x1b");
        assert_eq!(r, vec![(b"\x1b[H\x1b[2J\x1b[3;1H\x1b[31m\x1b[3J".len(), Senal::BorrarHistorial)]);
        assert_eq!(p.cortes(b"c"), vec![(1, Senal::BorrarHistorial)]);
        // Cortada entre trozos.
        let mut p = Prefiltro::default();
        assert!(p.cortes(b"\x1b[").is_empty());
        assert!(p.cortes(b"3").is_empty());
        assert_eq!(p.cortes(b"Jx"), vec![(1, Senal::BorrarHistorial)]);
    }

    #[test]
    fn borrar_historial_descarta_los_bloques() {
        let mut b = Bloques::default();
        let ahora = t0();
        b.señal(Senal::Prompt, 0, 0, false, ahora);
        b.señal(Senal::Salida { orden: Some("x".into()) }, 1, 0, false, ahora);
        b.señal(Senal::BorrarHistorial, 5, 0, false, ahora);
        assert_eq!(b.len(), 0);
    }

    #[test]
    fn osc133_arma_bloque() {
        let mut b = Bloques::default();
        let ahora = t0();
        b.señal(Senal::Prompt, 10, 0, false, ahora);
        b.señal(Senal::FinPrompt, 11, 2, false, ahora); // prompt de dos líneas
        b.señal(Senal::Salida { orden: Some("git status".into()) }, 12, 0, false, ahora);
        assert_eq!(b.len(), 1);
        let x = b.iter().next().unwrap();
        assert_eq!((x.inicio, x.cabecera, x.salida, x.fin), (10, 11, Some(12), None));
        assert_eq!(x.orden, "git status");
        assert!(x.en_curso());
        b.señal(Senal::Fin { codigo: Some(0) }, 14, 0, false, ahora + Duration::from_millis(100));
        let x = b.iter().next().unwrap();
        assert_eq!(x.fin, Some(14));
        assert_eq!(x.duracion, Some(Duration::from_millis(100)));
        assert!(!x.en_curso());
        assert_eq!(b.cabecera_en(10), None, "la primera línea del prompt no es cabecera");
        assert_eq!(b.cabecera_en(11), Some(0));
        assert_eq!(b.cabecera_en(12), None, "la salida no es cabecera");
        assert_eq!(b.rango_salida(0, 99), Some((12, 13)));
        // Un Enter vacío (A, D sin C) no deja bloque; un A sin C se sustituye por el siguiente.
        b.señal(Senal::Prompt, 14, 0, false, ahora);
        b.señal(Senal::Fin { codigo: Some(0) }, 15, 0, false, ahora);
        b.señal(Senal::Prompt, 15, 0, false, ahora);
        assert_eq!(b.len(), 2);
        assert_eq!(b.iter().last().unwrap().inicio, 15);
        // Un D con la columna > 0 incluye esa última línea (salida sin salto final).
        b.señal(Senal::Salida { orden: Some("printf x".into()) }, 16, 0, false, ahora);
        b.señal(Senal::Fin { codigo: Some(0) }, 16, 1, false, ahora);
        assert_eq!(b.rango_salida(1, 99), Some((16, 16)));
    }

    #[test]
    fn orden_hostil_se_sanea() {
        let hostil = "ls\n\x1b[31mrojo\x07\u{85}\u{202E}gnp.exe\u{2066}x\u{2069}\tfin";
        assert_eq!(sanear_orden(hostil), "ls [31mrojognp.exex fin");
        assert_eq!(sanear_orden(&"a".repeat(1000)).chars().count(), 300);
        // LRM, RLM, ALM, ancho cero y U+2028/2029.
        assert_eq!(sanear_orden("a\u{200E}b\u{200F}c\u{061C}d\u{200B}e\u{2028}f\u{2029}g"), "abcde f g");
        let mut b = Bloques::default();
        let ahora = t0();
        b.señal(Senal::Prompt, 0, 0, false, ahora);
        b.señal(Senal::Salida { orden: Some(hostil.into()) }, 1, 0, false, ahora);
        let o = &b.iter().next().unwrap().orden;
        assert!(!o.chars().any(|c| c.is_control() || ('\u{202A}'..='\u{202E}').contains(&c)), "{o:?}");
    }

    #[test]
    fn codigo_de_salida() {
        let mut b = Bloques::default();
        let ahora = t0();
        for (i, cod) in [Some(0), Some(1), Some(130), None].into_iter().enumerate() {
            b.señal(Senal::Prompt, i * 3, 0, false, ahora);
            b.señal(Senal::Salida { orden: Some(format!("c{i}")) }, i * 3 + 1, 0, false, ahora);
            b.señal(Senal::Fin { codigo: cod }, i * 3 + 2, 0, false, ahora);
        }
        let v: Vec<_> = b.iter().map(|x| (x.codigo, x.mal())).collect();
        assert_eq!(v, vec![(Some(0), false), (Some(1), true), (Some(130), true), (None, false)]);
    }

    #[test]
    fn sin_bloques_en_pantalla_alterna() {
        let mut b = Bloques::default();
        let ahora = t0();
        b.señal(Senal::Prompt, 0, 0, true, ahora);
        b.señal(Senal::Salida { orden: Some("vim".into()) }, 1, 0, true, ahora);
        b.señal(Senal::Fin { codigo: Some(0) }, 2, 0, true, ahora);
        assert_eq!(b.len(), 0);
    }

    #[test]
    fn bloques_acotados() {
        let mut b = Bloques::default();
        let ahora = t0();
        for i in 0..MAX_BLOQUES + 20 {
            b.señal(Senal::Prompt, i * 2, 0, false, ahora);
            b.señal(Senal::Salida { orden: Some(i.to_string()) }, i * 2 + 1, 0, false, ahora);
            b.señal(Senal::Fin { codigo: Some(0) }, i * 2 + 2, 0, false, ahora);
        }
        assert_eq!(b.len(), MAX_BLOQUES);
        assert_eq!(b.iter().next().unwrap().orden, "20", "se descartan los más antiguos");
    }

    #[test]
    fn descartar_antes_olvida_lo_que_sale_del_historial() {
        let mut b = Bloques::default();
        let ahora = t0();
        for i in 0..3 {
            b.señal(Senal::Prompt, 10 * i, 0, false, ahora);
            b.señal(Senal::Salida { orden: Some(i.to_string()) }, 10 * i + 1, 0, false, ahora);
            b.señal(Senal::Fin { codigo: Some(0) }, 10 * i + 9, 0, false, ahora);
        }
        b.descartar_antes(10);
        assert_eq!(b.iter().map(|x| x.orden.as_str()).collect::<Vec<_>>(), vec!["1", "2"]);
        b.descartar_antes(11);
        assert_eq!(b.len(), 1);
    }

    #[test]
    fn navegacion_entre_bloques() {
        let mut b = Bloques::default();
        let ahora = t0();
        for i in 0..3 {
            b.señal(Senal::Prompt, 10 * i, 0, false, ahora);
            b.señal(Senal::Salida { orden: Some("x".into()) }, 10 * i + 1, 0, false, ahora);
            b.señal(Senal::Fin { codigo: Some(0) }, 10 * i + 9, 0, false, ahora);
        }
        assert_eq!(b.anterior(10), Some(0));
        assert_eq!(b.anterior(15), Some(10));
        assert_eq!(b.anterior(0), None);
        assert_eq!(b.siguiente(10), Some(20));
        assert_eq!(b.siguiente(0), Some(10));
        assert_eq!(b.siguiente(20), None);
    }

    #[test]
    fn filas_y_lineas_absolutas() {
        // 100 líneas de historial, 20 ya descartadas antes, vista pegada abajo: la línea 120 es la fila 0.
        assert_eq!(fila_de(120, 20, 100, 0), 0);
        assert_eq!(fila_de(125, 20, 100, 0), 5);
        // Con la vista 10 líneas arriba, esa misma línea baja 10 filas.
        assert_eq!(fila_de(120, 20, 100, 10), 10);
        assert_eq!(fila_de(100, 20, 100, 0), -20);
        assert_eq!(linea_de(5, 20, 100, 0), Some(125));
        assert_eq!(linea_de(10, 20, 100, 10), Some(120));
        assert_eq!(linea_de(-200, 20, 100, 0), None);
    }

    #[test]
    fn duraciones_como_el_diseno() {
        let ms = Duration::from_millis;
        assert_eq!(duracion_texto(ms(100)), "0,1 s");
        assert_eq!(duracion_texto(ms(3_800)), "3,8 s");
        assert_eq!(duracion_texto(ms(10)), "0,0 s");
        assert_eq!(duracion_texto(Duration::from_secs(73)), "1 m 13 s");
        assert_eq!(duracion_texto(Duration::from_secs(2 * 3600 + 5 * 60 + 9)), "2 h 5 m");
    }
}

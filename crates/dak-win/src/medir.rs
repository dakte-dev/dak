//! Medición de latencia de teclado (`--medir`): cada tecla se cierra con el primer cuadro pintado
//! tras llegar datos suyos. Escribe `%TEMP%\\dak-latencia.csv`.

use std::collections::VecDeque;
use std::io::{BufWriter, Write};
use std::time::{Duration, Instant};

/// Tiempo tras el cual una tecla sin eco se da por perdida.
const CADUCA_SIN_ECO: Duration = Duration::from_secs(5);
/// Maximo de teclas pendientes (tecleo muy rapido sin eco).
const MAX_PENDIENTES: usize = 64;

struct Pend {
    t: Instant,
    con_datos: bool,
}

/// Teclas cerradas en una llamada: `eco` tienen su cuadro pintado; `expiradas` no produjeron eco.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Cierres {
    pub eco: Vec<Instant>,
    pub expiradas: Vec<Instant>,
}

/// Cola FIFO de teclas pendientes del panel enfocado (el ultimo que recibio una tecla).
/// Una tecla se cierra con el primer cuadro pintado de ese panel tras llegar datos suyos
/// posteriores a la tecla; una llegada de datos atiende solo la tecla pendiente mas antigua.
#[derive(Default)]
pub struct Cola {
    pend: VecDeque<Pend>,
    foco: u32,
}

impl Cola {
    /// Teclas sin datos tras `CADUCA_SIN_ECO` se dan por perdidas (flecha, modificador...).
    fn expirar(&mut self, ahora: Instant, c: &mut Cierres) {
        self.pend.retain(|p| {
            let caduca = !p.con_datos && ahora.saturating_duration_since(p.t) >= CADUCA_SIN_ECO;
            if caduca {
                c.expiradas.push(p.t);
            }
            !caduca
        });
    }

    pub fn tecla(&mut self, panel: u32, t: Instant) -> Cierres {
        let mut c = Cierres::default();
        self.foco = panel;
        self.expirar(t, &mut c);
        self.pend.push_back(Pend { t, con_datos: false });
        while self.pend.len() > MAX_PENDIENTES {
            if let Some(p) = self.pend.pop_front() {
                c.expiradas.push(p.t);
            }
        }
        c
    }

    pub fn datos(&mut self, panel: u32) {
        if panel == self.foco {
            if let Some(p) = self.pend.iter_mut().find(|p| !p.con_datos) {
                p.con_datos = true;
            }
        }
    }

    pub fn pintado(&mut self, panel: u32, ahora: Instant) -> Cierres {
        let mut c = Cierres::default();
        if panel != self.foco {
            return c;
        }
        self.expirar(ahora, &mut c);
        while self.pend.front().is_some_and(|p| p.con_datos) {
            c.eco.push(self.pend.pop_front().unwrap().t);
        }
        c
    }
}

/// Medidor con salida a CSV. Columnas: `tecla`, `us_fin_pintado_cpu`,
/// `us_inicio_cuadro_siguiente`, `estado` (`eco` | `sin_eco`).
pub struct Medidor {
    pub cola: Cola,
    n: u64,
    csv: BufWriter<std::fs::File>,
}

impl Medidor {
    pub fn nuevo() -> std::io::Result<Self> {
        let ruta = std::env::temp_dir().join("dak-latencia.csv");
        let mut csv = BufWriter::new(std::fs::File::create(ruta)?);
        writeln!(csv, "tecla,us_fin_pintado_cpu,us_inicio_cuadro_siguiente,estado")?;
        csv.flush()?;
        Ok(Self { cola: Cola::default(), n: 0, csv })
    }

    pub fn escribir(&mut self, c: &Cierres, cpu: Instant, siguiente: Option<Instant>) {
        for t in &c.eco {
            self.n += 1;
            let sig = siguiente.map(|s| s.duration_since(*t).as_micros().to_string()).unwrap_or_default();
            let _ = writeln!(self.csv, "{},{},{},eco", self.n, cpu.duration_since(*t).as_micros(), sig);
        }
        for _ in &c.expiradas {
            self.n += 1;
            let _ = writeln!(self.csv, "{},,,sin_eco", self.n);
        }
        let _ = self.csv.flush();
    }

    pub fn tecla(&mut self, panel: u32) {
        let c = self.cola.tecla(panel, Instant::now());
        self.escribir(&c, Instant::now(), None);
    }

    pub fn datos(&mut self, panel: u32) {
        self.cola.datos(panel);
    }
}

/// Fin del pintado del panel: cierra las teclas con eco y programa la segunda medida en el
/// inicio del cuadro siguiente (`on_next_frame`), que ya ocurre despues de `present()`.
#[cfg(windows)]
pub fn medir_pintado(m: &std::rc::Rc<std::cell::RefCell<Medidor>>, panel: u32, window: &gpui::Window) {
    let ahora = Instant::now();
    let c = m.borrow_mut().cola.pintado(panel, ahora);
    if c.eco.is_empty() && c.expiradas.is_empty() {
        return;
    }
    if c.eco.is_empty() {
        m.borrow_mut().escribir(&c, ahora, None);
        return;
    }
    let m2 = m.clone();
    window.on_next_frame(move |_, _| {
        m2.borrow_mut().escribir(&c, ahora, Some(Instant::now()));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: fn() -> Instant = Instant::now;

    fn ms(t: Instant, n: u64) -> Instant {
        t + Duration::from_millis(n)
    }

    #[test]
    fn datos_de_otro_panel_no_cierran_la_tecla() {
        let t = T0();
        let mut c = Cola::default();
        c.tecla(0, t);
        c.datos(1);
        assert_eq!(c.pintado(0, ms(t, 10)), Cierres::default());
        c.datos(0);
        assert_eq!(c.pintado(0, ms(t, 20)).eco, vec![t]);
    }

    #[test]
    fn pintado_de_otro_panel_no_cierra() {
        let t = T0();
        let mut c = Cola::default();
        c.tecla(0, t);
        c.datos(0);
        assert_eq!(c.pintado(1, ms(t, 10)), Cierres::default());
        assert_eq!(c.pintado(0, ms(t, 20)).eco, vec![t]);
    }

    #[test]
    fn sin_datos_el_pintado_no_cierra_nada() {
        let t = T0();
        let mut c = Cola::default();
        c.tecla(0, t);
        assert_eq!(c.pintado(0, ms(t, 30)), Cierres::default());
    }

    #[test]
    fn fifo_una_llegada_de_datos_cierra_solo_la_tecla_mas_antigua() {
        let (t1, t2) = (T0(), ms(T0(), 5));
        let mut c = Cola::default();
        c.tecla(0, t1);
        c.tecla(0, t2);
        c.datos(0);
        assert_eq!(c.pintado(0, ms(t1, 20)).eco, vec![t1]);
        // La segunda sigue pendiente: no se vacio.
        assert_eq!(c.pintado(0, ms(t1, 25)), Cierres::default());
        c.datos(0);
        assert_eq!(c.pintado(0, ms(t1, 40)).eco, vec![t2]);
    }

    #[test]
    fn datos_sin_tecla_pendiente_no_adelantan_la_siguiente() {
        let t = T0();
        let mut c = Cola::default();
        c.datos(0);
        c.tecla(0, t);
        assert_eq!(c.pintado(0, ms(t, 10)), Cierres::default());
    }

    #[test]
    fn muestras_lentas_no_se_descartan() {
        let t = T0();
        let mut c = Cola::default();
        c.tecla(0, t);
        c.datos(0);
        assert_eq!(c.pintado(0, ms(t, 800)).eco, vec![t]);
    }

    #[test]
    fn sin_eco_caduca_a_los_5_segundos() {
        let t = T0();
        let mut c = Cola::default();
        c.tecla(0, t);
        assert_eq!(c.pintado(0, ms(t, 4900)), Cierres::default());
        assert_eq!(c.pintado(0, ms(t, 5100)).expiradas, vec![t]);
        // Ya no esta pendiente.
        c.datos(0);
        assert_eq!(c.pintado(0, ms(t, 5200)), Cierres::default());
        // Tambien caduca al llegar otra tecla.
        let t2 = ms(t, 6000);
        c.tecla(0, t2);
        assert_eq!(c.tecla(0, ms(t2, 5500)).expiradas, vec![t2]);
    }

    #[test]
    fn la_tecla_cambia_el_panel_enfocado() {
        let t = T0();
        let mut c = Cola::default();
        c.tecla(1, t);
        c.datos(0);
        assert_eq!(c.pintado(1, ms(t, 10)), Cierres::default());
        c.datos(1);
        assert_eq!(c.pintado(1, ms(t, 20)).eco, vec![t]);
    }
}

//! Ritmo de repintado adaptativo de la ventana.
//!
//! Lo que manda el coste es cuántos cuadros por segundo se piden, y lo que cuesta cada uno depende de cómo
//! pinta Windows. Hay dos modos, que fija quien llama según lo que detecta (`es_software`, no se infiere de
//! la CPU):
//!
//! - **Acelerado** (GPU de verdad): intervalo mínimo de 16 ms entre cuadros pedidos por la salida de los
//!   programas; solo sube, hasta 100 ms, si el coste medido de pintar es alto.
//! - **Software** (el controlador gráfico no funciona y Windows usa WARP, ~40 ms de CPU por cuadro en hilos que
//!   el reloj de `render` no ve): `intervalo = clamp(coste_cuadro / PRESUPUESTO, 16 ms, 450 ms)`.
//!
//! El coste de un cuadro es la CPU **del proceso** en una ventana corta que rodea el cuadro (de su inicio a
//! `min(intervalo, 80 ms)` después; la segunda lectura la toma un temporizador de un disparo) menos la tasa
//! de CPU de fondo, estimada con los tramos entre ventanas. Se descartan las medidas absurdas (más CPU que
//! núcleos × ventana) y los fallos de lectura de `GetProcessTimes` (0, o menos que la lectura anterior).
//! El intervalo se mueve con histéresis (banda muerta y pasos acotados).
//!
//! Tras una entrada del usuario, durante `VENTANA_ENTRADA` los cuadros son inmediatos pero con un mínimo
//! entre ellos (33 ms acelerado, 66 ms software): el eco no espera y una tecla mantenida con salida continua
//! queda acotada. Núcleo puro con el reloj y la CPU inyectados.

use std::time::{Duration, Instant};

/// Fracción de un núcleo que puede gastar el pintado con salida continua.
pub const PRESUPUESTO: f64 = 0.12;
/// Piso (60 cuadros/s) y techos de cada modo.
pub const PISO: Duration = Duration::from_millis(16);
pub const TECHO_ACELERADO: Duration = Duration::from_millis(100);
pub const TECHO_SOFTWARE: Duration = Duration::from_millis(450);
/// Intervalo antes de tener ninguna medida.
pub const INICIAL_ACELERADO: Duration = Duration::from_millis(33);
pub const INICIAL_SOFTWARE: Duration = Duration::from_millis(125);
/// Tras una entrada del usuario (tecla, pegado, ratón al programa) la salida se pinta sin esperar al intervalo...
pub const VENTANA_ENTRADA: Duration = Duration::from_millis(300);
/// ...pero con este mínimo entre cuadros.
pub const MINIMO_ENTRADA_ACELERADO: Duration = Duration::from_millis(33);
pub const MINIMO_ENTRADA_SOFTWARE: Duration = Duration::from_millis(66);
/// Largo máximo de la ventana de medida del coste de un cuadro.
const VENTANA_MEDIDA: Duration = Duration::from_millis(80);

/// Dos avisos de cuadro con menos de esto entre sí son el mismo cuadro (se pide al notificar y se anota al pintar).
const MISMO_CUADRO: Duration = Duration::from_millis(4);
/// Tramos de fondo más cortos que esto no se miden.
const TRAMO_MINIMO: Duration = Duration::from_millis(5);
/// Peso de cada medida nueva en la media móvil del coste, y cuántas medidas iniciales se descartan (compilación de
/// shaders y otros arranques). La tasa de fondo se acumula con este olvido por tramo.
const PESO: f64 = 0.3;
const OLVIDO_FONDO: f64 = 0.97;
const DESCARTADAS: u32 = 3;
/// Banda muerta del intervalo (no se mueve si el objetivo está a menos de esta razón) y paso máximo por medida.
const BANDA: f64 = 1.15;
const PASO: f64 = 1.5;

/// Cómo pinta Windows esta ventana.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modo {
    Acelerado,
    Software,
}

/// Qué hacer con una petición de repintado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// Repintar ya.
    Ahora,
    /// Repintar cuando pase este tiempo.
    En(Duration),
}

/// ¿Pinta por software? WARP cargado y ningún controlador de GPU cargado (WARP también aparece a veces junto a
/// una GPU real, por DirectWrite o Direct2D: solo es software si no hay controlador de GPU).
pub fn es_software(warp_cargado: bool, controlador_gpu_cargado: bool) -> bool {
    warp_cargado && !controlador_gpu_cargado
}

#[derive(Debug, Clone, Copy)]
pub struct Ritmo {
    modo: Modo,
    ventana_entrada: Duration,
    nucleos: u32,
    ultimo_cuadro: Option<Instant>,
    ultima_entrada: Option<Instant>,
    ultimo_pintado: Option<Instant>,
    /// Ventana de medida en curso: inicio y CPU acumulada entonces.
    en_medida: Option<(Instant, Duration)>,
    /// Fin de la última ventana (instante y CPU), origen del siguiente tramo de fondo.
    fin_medida: Option<(Instant, Duration)>,
    /// CPU y segundos acumulados (con olvido) de los tramos sin cuadro: la tasa de fondo es su cociente.
    fondo_cpu: f64,
    fondo_seg: f64,
    /// Media móvil del coste de pintar un cuadro, en segundos.
    coste: Option<f64>,
    medidas: u32,
    intervalo: Duration,
    avisado: bool,
}

impl Default for Ritmo {
    fn default() -> Self {
        let nucleos = std::thread::available_parallelism().map_or(8, |n| n.get() as u32);
        Ritmo::nuevo(VENTANA_ENTRADA, nucleos)
    }
}

impl Ritmo {
    pub fn nuevo(ventana_entrada: Duration, nucleos: u32) -> Self {
        Ritmo {
            modo: Modo::Acelerado,
            ventana_entrada,
            nucleos: nucleos.max(1),
            ultimo_cuadro: None,
            ultima_entrada: None,
            ultimo_pintado: None,
            en_medida: None,
            fin_medida: None,
            fondo_cpu: 0.0,
            fondo_seg: 0.0,
            coste: None,
            medidas: 0,
            intervalo: INICIAL_ACELERADO,
            avisado: false,
        }
    }

    pub fn modo(&self) -> Modo {
        self.modo
    }

    /// Fija el modo detectado. Devuelve `true` la única vez que se pasa a software (para avisar una vez). Al cambiar
    /// de modo el intervalo vuelve al inicial del modo y se olvida el coste medido en el otro.
    pub fn fijar_modo(&mut self, modo: Modo) -> bool {
        if modo != self.modo {
            self.modo = modo;
            self.intervalo = self.inicial();
            self.coste = None;
            self.medidas = 0;
        }
        if modo == Modo::Software && !self.avisado {
            self.avisado = true;
            return true;
        }
        false
    }

    fn inicial(&self) -> Duration {
        match self.modo {
            Modo::Acelerado => INICIAL_ACELERADO,
            Modo::Software => INICIAL_SOFTWARE,
        }
    }

    fn techo(&self) -> Duration {
        match self.modo {
            Modo::Acelerado => TECHO_ACELERADO,
            Modo::Software => TECHO_SOFTWARE,
        }
    }

    fn minimo_entrada(&self) -> Duration {
        match self.modo {
            Modo::Acelerado => MINIMO_ENTRADA_ACELERADO,
            Modo::Software => MINIMO_ENTRADA_SOFTWARE,
        }
    }

    /// El usuario acaba de escribir o pulsar algo que llega al programa.
    pub fn entrada(&mut self, ahora: Instant) {
        self.ultima_entrada = Some(ahora);
    }

    /// Se acaba de pedir un cuadro (venga de lo que venga): los demás repintados se miden desde aquí.
    pub fn cuadro(&mut self, ahora: Instant) {
        match self.ultimo_cuadro {
            // El mismo cuadro anotado dos veces no mueve la referencia.
            Some(u) if ahora.saturating_duration_since(u) < MISMO_CUADRO => {}
            _ => self.ultimo_cuadro = Some(ahora),
        }
    }

    /// Empieza a pintarse un cuadro (`render`); `cpu` es la CPU acumulada del proceso (usuario + núcleo; cero si la
    /// lectura falló). Fija el último cuadro y, si no hay una ventana de medida en curso, la abre: devuelve cuánto
    /// esperar para tomar la segunda lectura con `medido`. Antes cierra el tramo de fondo desde la ventana anterior.
    pub fn pintado(&mut self, ahora: Instant, cpu: Duration) -> Option<Duration> {
        // Un cuadro que nadie pidió por el ritmo (un repintado directo) también es referencia para los siguientes.
        let pedido_desde_el_ultimo_pintado = self.ultimo_cuadro.is_some_and(|u| self.ultimo_pintado.is_none_or(|p| u > p));
        if !pedido_desde_el_ultimo_pintado {
            self.ultimo_cuadro = Some(ahora);
        }
        self.ultimo_pintado = Some(ahora);
        // Una ventana que nunca se cerró (temporizador perdido) no bloquea las siguientes.
        if self.en_medida.is_some_and(|(t, _)| ahora.saturating_duration_since(t) > Duration::from_secs(1)) {
            self.en_medida = None;
        }
        if self.en_medida.is_some() || cpu.is_zero() {
            return None;
        }
        if let Some((t1, c1)) = self.fin_medida {
            self.acumular_fondo(ahora.saturating_duration_since(t1), cpu.checked_sub(c1));
        }
        self.en_medida = Some((ahora, cpu));
        Some(self.intervalo.min(VENTANA_MEDIDA))
    }

    fn acumular_fondo(&mut self, tramo: Duration, cpu: Option<Duration>) {
        let Some(cpu) = cpu else { return };
        if tramo < TRAMO_MINIMO || self.absurdo(cpu, tramo) {
            return;
        }
        self.fondo_cpu = self.fondo_cpu * OLVIDO_FONDO + cpu.as_secs_f64();
        self.fondo_seg = self.fondo_seg * OLVIDO_FONDO + tramo.as_secs_f64();
    }

    /// Más CPU que núcleos × tiempo no puede ser real.
    fn absurdo(&self, cpu: Duration, tramo: Duration) -> bool {
        cpu.as_secs_f64() > tramo.as_secs_f64() * f64::from(self.nucleos)
    }

    fn tasa_fondo(&self) -> f64 {
        if self.fondo_seg > 0.0 { self.fondo_cpu / self.fondo_seg } else { 0.0 }
    }

    /// Segunda lectura de la ventana abierta por `pintado`: actualiza el coste del cuadro y el intervalo.
    pub fn medido(&mut self, ahora: Instant, cpu: Duration) {
        let Some((t0, c0)) = self.en_medida.take() else { return };
        let ventana = ahora.saturating_duration_since(t0);
        // Fallo de lectura (0) o lectura que retrocede: la ventana no sirve y no se toma como origen del fondo.
        let Some(delta) = cpu.checked_sub(c0).filter(|_| !cpu.is_zero()) else { return };
        self.fin_medida = Some((ahora, cpu));
        if ventana.is_zero() || self.absurdo(delta, ventana) {
            return;
        }
        self.medidas += 1;
        if self.medidas <= DESCARTADAS {
            return;
        }
        let neto = (delta.as_secs_f64() - self.tasa_fondo() * ventana.as_secs_f64()).max(0.0);
        let coste = match self.coste {
            None => neto,
            Some(c) => c + (neto - c) * PESO,
        };
        self.coste = Some(coste);
        self.mover_intervalo(coste);
    }

    fn mover_intervalo(&mut self, coste: f64) {
        let techo = self.techo();
        let objetivo = Duration::try_from_secs_f64(coste / PRESUPUESTO).unwrap_or(techo).clamp(PISO, techo);
        let (o, a) = (objetivo.as_secs_f64(), self.intervalo.as_secs_f64());
        // Fuera de la banda se mueve; en un tope (piso o techo) se llega hasta él aunque falte menos que la banda.
        let en_tope = objetivo == PISO || objetivo == techo;
        let nuevo = if o > a * BANDA || (en_tope && o > a) {
            (a * PASO).min(o)
        } else if o < a / BANDA || (en_tope && o < a) {
            (a / PASO).max(o)
        } else {
            a
        };
        self.intervalo = Duration::try_from_secs_f64(nuevo).unwrap_or(self.intervalo).clamp(PISO, techo);
    }

    /// Intervalo mínimo vigente entre cuadros pedidos por salida de programas.
    pub fn intervalo(&self) -> Duration {
        self.intervalo
    }

    /// Coste medio de pintar un cuadro (ms), si ya hay medida.
    pub fn coste_ms(&self) -> Option<f64> {
        self.coste.map(|c| c * 1000.0)
    }

    /// Tasa de CPU de fondo estimada (fracción de un núcleo).
    pub fn fondo(&self) -> f64 {
        self.tasa_fondo()
    }

    /// Cadencia de los cuadros de una animación que quiere `base`: esa misma si el intervalo vigente deja pintar a
    /// ese ritmo y el doble si no (cuadro caro).
    pub fn cadencia_animacion(&self, base: Duration) -> Duration {
        if self.intervalo > base { base * 2 } else { base }
    }

    /// Un panel visible tiene salida nueva y quiere repintar.
    pub fn pedir(&self, ahora: Instant) -> Plan {
        // Con una entrada reciente no se espera al intervalo, solo a un mínimo corto entre cuadros.
        let tras_entrada = self.ultima_entrada.is_some_and(|e| ahora.saturating_duration_since(e) < self.ventana_entrada);
        let minimo = if tras_entrada { self.minimo_entrada() } else { self.intervalo };
        match self.ultimo_cuadro {
            None => Plan::Ahora,
            Some(u) => {
                let desde = ahora.saturating_duration_since(u);
                if desde >= minimo {
                    Plan::Ahora
                } else {
                    Plan::En(minimo - desde)
                }
            }
        }
    }
}

/// Segundos de CPU de un `FILETIME` (intervalos de 100 ns).
pub fn duracion_de_filetime(f: u64) -> Duration {
    Duration::from_nanos(f.saturating_mul(100))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Estado de una simulación: instante y CPU acumulada del proceso.
    struct Sim {
        t: Instant,
        cpu: Duration,
        /// CPU de fondo (otros hilos, el programa de dentro...) en segundos de CPU por segundo.
        fondo: f64,
    }

    impl Sim {
        fn nueva(fondo: f64) -> Sim {
            Sim { t: Instant::now(), cpu: Duration::from_secs(1), fondo }
        }

        fn avanzar(&mut self, d: Duration) {
            self.t += d;
            self.cpu += Duration::from_secs_f64(self.fondo * d.as_secs_f64());
        }

        /// Un cuadro tras `hueco`: lectura al empezar, el cuadro gasta `coste` dentro de la ventana, lectura al acabar.
        fn cuadro(&mut self, r: &mut Ritmo, hueco: Duration, coste: Duration) {
            self.avanzar(hueco);
            r.cuadro(self.t);
            let Some(w) = r.pintado(self.t, self.cpu) else { return };
            self.avanzar(w);
            self.cpu += coste;
            r.medido(self.t, self.cpu);
        }

        fn correr(&mut self, r: &mut Ritmo, n: usize, hueco: Duration, coste: Duration) {
            for _ in 0..n {
                self.cuadro(r, hueco, coste);
            }
        }
    }

    fn acelerado() -> Ritmo {
        let mut r = Ritmo::default();
        r.fijar_modo(Modo::Acelerado);
        r
    }

    fn software() -> Ritmo {
        let mut r = Ritmo::default();
        r.fijar_modo(Modo::Software);
        r
    }

    #[test]
    fn el_primer_cuadro_sale_ya() {
        assert_eq!(Ritmo::default().pedir(Instant::now()), Plan::Ahora);
    }

    #[test]
    fn sin_medidas_el_intervalo_es_el_inicial_del_modo() {
        assert_eq!(acelerado().intervalo(), INICIAL_ACELERADO);
        assert_eq!(software().intervalo(), INICIAL_SOFTWARE);
        let t0 = Instant::now();
        let mut r = software();
        r.cuadro(t0);
        assert_eq!(r.pedir(t0 + ms(25)), Plan::En(INICIAL_SOFTWARE - ms(25)));
        assert_eq!(r.pedir(t0 + INICIAL_SOFTWARE), Plan::Ahora);
    }

    #[test]
    fn gpu_rapida_va_a_60() {
        // Un cuadro de 3 ms de CPU: el presupuesto (12 %) deja un cuadro cada 25 ms.
        let mut r = acelerado();
        let mut s = Sim::nueva(0.01);
        s.correr(&mut r, 60, ms(20), ms(3));
        assert!(r.intervalo() >= PISO && r.intervalo() <= ms(33), "{:?}", r.intervalo());
        // Con un cuadro casi gratis, el piso de 16 ms.
        let mut r3 = acelerado();
        let mut s3 = Sim::nueva(0.0);
        s3.correr(&mut r3, 80, ms(20), ms(1));
        assert_eq!(r3.intervalo(), PISO);
    }

    #[test]
    fn fondo_alto_con_gpu_no_baja_de_60() {
        // El proceso gasta el 20 % de un núcleo en otras cosas: no es coste de pintar (y sin WARP no hay aviso).
        let mut r = acelerado();
        let mut s = Sim::nueva(0.20);
        s.correr(&mut r, 300, ms(20), ms(3));
        assert!(r.intervalo() <= ms(33), "{:?}", r.intervalo());
        assert!(r.coste_ms().unwrap() < 6.0, "{:?}", r.coste_ms());
        assert_eq!(r.modo(), Modo::Acelerado);
    }

    #[test]
    fn con_gpu_el_intervalo_sube_a_100_ms_como_mucho() {
        let mut r = acelerado();
        let mut s = Sim::nueva(0.0);
        s.correr(&mut r, 80, ms(100), ms(70));
        assert_eq!(r.intervalo(), TECHO_ACELERADO);
    }

    #[test]
    fn warp_se_limita() {
        // Un cuadro de 40 ms de CPU: 40 / 0,12 = 333 ms.
        let mut r = software();
        let mut s = Sim::nueva(0.01);
        s.correr(&mut r, 60, ms(300), ms(40));
        assert!(r.intervalo() >= ms(290) && r.intervalo() <= ms(380), "{:?}", r.intervalo());
        // Más caro todavía: el techo de 450 ms.
        let mut r2 = software();
        let mut s2 = Sim::nueva(0.01);
        s2.correr(&mut r2, 80, ms(450), ms(90));
        assert_eq!(r2.intervalo(), TECHO_SOFTWARE);
    }

    #[test]
    fn histeresis() {
        let mut r = software();
        let mut s = Sim::nueva(0.0);
        s.correr(&mut r, 60, ms(300), ms(40));
        let fijo = r.intervalo();
        // Costes que bailan ±10 % no mueven el intervalo.
        for i in 0..30 {
            let c = if i % 2 == 0 { ms(36) } else { ms(44) };
            s.cuadro(&mut r, ms(300), c);
            assert_eq!(r.intervalo(), fijo, "medida {i}");
        }
        // Un cambio grande y sostenido sí lo mueve, pero por pasos (nunca más de ×1,5 de golpe).
        let mut previo = r.intervalo();
        for _ in 0..12 {
            s.cuadro(&mut r, ms(100), ms(5));
            let ahora = r.intervalo();
            assert!(ahora.as_secs_f64() >= previo.as_secs_f64() / 1.5 - 1e-9, "salto brusco {previo:?} -> {ahora:?}");
            previo = ahora;
        }
        assert!(r.intervalo() < fijo / 3);
    }

    #[test]
    fn fallo_de_lectura_no_dispara_el_techo() {
        let mut r = acelerado();
        let mut s = Sim::nueva(0.0);
        s.correr(&mut r, 60, ms(30), ms(3));
        let (i, c) = (r.intervalo(), r.coste_ms());
        // GetProcessTimes falla: lectura 0 al acabar la ventana.
        for _ in 0..20 {
            s.avanzar(ms(30));
            let w = r.pintado(s.t, s.cpu).unwrap();
            s.avanzar(w);
            r.medido(s.t, Duration::ZERO);
        }
        assert_eq!((r.intervalo(), r.coste_ms()), (i, c), "lectura 0");
        // Lectura que va hacia atrás.
        for _ in 0..20 {
            s.avanzar(ms(30));
            let w = r.pintado(s.t, s.cpu).unwrap();
            s.avanzar(w);
            r.medido(s.t, s.cpu.saturating_sub(ms(500)));
        }
        assert_eq!((r.intervalo(), r.coste_ms()), (i, c), "lectura que retrocede");
        // Y un fallo al empezar (lectura 0) tampoco cuenta.
        s.avanzar(ms(30));
        assert_eq!(r.pintado(s.t, Duration::ZERO), None);
    }

    #[test]
    fn coste_absurdo_no_entra_en_panico() {
        let mut r = acelerado();
        let mut s = Sim::nueva(0.0);
        s.correr(&mut r, 60, ms(30), ms(3));
        let (i, c) = (r.intervalo(), r.coste_ms());
        s.avanzar(ms(30));
        let w = r.pintado(s.t, s.cpu).unwrap();
        s.avanzar(w);
        // Más CPU que núcleos × ventana: no puede ser de un cuadro.
        r.medido(s.t, s.cpu + Duration::from_secs(3600));
        r.medido(s.t, Duration::MAX);
        assert_eq!((r.intervalo(), r.coste_ms()), (i, c));
        // Lecturas extremas al empezar tampoco hacen pánico.
        let mut r2 = software();
        r2.pintado(s.t, Duration::MAX);
        r2.medido(s.t + ms(80), Duration::MAX);
        r2.pintado(s.t + ms(200), Duration::from_secs(1));
        r2.medido(s.t + ms(280), Duration::MAX);
        assert_eq!(r2.coste_ms(), None);
    }

    #[test]
    fn las_primeras_medidas_se_descartan() {
        let mut r = software();
        let mut s = Sim::nueva(0.0);
        s.correr(&mut r, 3, ms(25), ms(70));
        assert_eq!(r.coste_ms(), None);
        assert_eq!(r.intervalo(), INICIAL_SOFTWARE);
    }

    #[test]
    fn eco_de_tecla_inmediato() {
        // Aunque el cuadro sea carísimo y el intervalo esté en el techo, lo que sale justo tras escribir no espera.
        let mut r = software();
        let mut s = Sim::nueva(0.0);
        s.correr(&mut r, 80, ms(450), ms(90));
        assert_eq!(r.intervalo(), TECHO_SOFTWARE);
        let t = s.t;
        r.cuadro(t);
        assert!(matches!(r.pedir(t + ms(100)), Plan::En(_)));
        r.entrada(t + ms(100));
        assert_eq!(r.pedir(t + ms(170)), Plan::Ahora);
    }

    #[test]
    fn eco_lento_tambien_es_inmediato() {
        // Con Claude Code ocupado o ssh lento el eco llega 250 ms después de la tecla: también sin espera.
        let mut r = software();
        let mut s = Sim::nueva(0.0);
        s.correr(&mut r, 80, ms(450), ms(90));
        let t = s.t;
        r.cuadro(t);
        r.entrada(t + ms(100));
        assert_eq!(r.pedir(t + ms(350)), Plan::Ahora, "250 ms tras la tecla");
        assert_eq!(r.pedir(t + ms(399)), Plan::Ahora);
        assert!(matches!(r.pedir(t + ms(401)), Plan::En(_)), "pasada la ventana de 300 ms vuelve a esperar");
    }

    #[test]
    fn tecla_mantenida_queda_acotada() {
        // Una tecla mantenida (entrada cada 30 ms) con salida continua: los cuadros no pasan del mínimo del modo.
        for (mut r, minimo, tope) in [(acelerado(), MINIMO_ENTRADA_ACELERADO, 61), (software(), MINIMO_ENTRADA_SOFTWARE, 31)] {
            let t0 = Instant::now();
            let mut cuadros = 0;
            for k in 0..2000u64 {
                let t = t0 + ms(k);
                if k % 30 == 0 {
                    r.entrada(t);
                }
                if r.pedir(t) == Plan::Ahora {
                    r.cuadro(t);
                    cuadros += 1;
                }
            }
            assert!(cuadros <= tope, "{minimo:?}: {cuadros} cuadros en 2 s");
            assert!(cuadros >= tope / 2, "pero sí se pinta: {cuadros}");
        }
    }

    #[test]
    fn todos_los_paneles_apuntan_al_mismo_instante() {
        let t0 = Instant::now();
        let mut r = software();
        r.cuadro(t0);
        let (Plan::En(da), Plan::En(db)) = (r.pedir(t0 + ms(10)), r.pedir(t0 + ms(40))) else { panic!() };
        assert_eq!(t0 + ms(10) + da, t0 + ms(40) + db);
    }

    #[test]
    fn dos_avisos_del_mismo_cuadro_cuentan_uno() {
        let t0 = Instant::now();
        let mut r = software();
        r.cuadro(t0);
        r.cuadro(t0 + ms(2));
        assert_eq!(r.pedir(t0 + INICIAL_SOFTWARE), Plan::Ahora, "la referencia no se movió con el segundo aviso");
    }

    #[test]
    fn pintado_fija_el_ultimo_cuadro() {
        // Un cuadro que nadie pidió por el ritmo (un repintado directo) también es referencia: lo siguiente espera.
        let t0 = Instant::now();
        let mut r = software();
        r.pintado(t0, Duration::from_secs(1));
        assert_eq!(r.pedir(t0 + ms(10)), Plan::En(INICIAL_SOFTWARE - ms(10)));
        assert_eq!(r.pedir(t0 + INICIAL_SOFTWARE), Plan::Ahora);
    }

    #[test]
    fn la_animacion_baja_sola_si_el_cuadro_es_caro() {
        let base = ms(400);
        let mut gpu = acelerado();
        Sim::nueva(0.0).correr(&mut gpu, 40, ms(30), ms(3));
        assert_eq!(gpu.cadencia_animacion(base), base);
        let mut warp = software();
        Sim::nueva(0.0).correr(&mut warp, 80, ms(450), ms(90));
        assert_eq!(warp.cadencia_animacion(base), ms(800));
        let mut medio = software();
        Sim::nueva(0.0).correr(&mut medio, 60, ms(300), ms(40));
        assert_eq!(medio.cadencia_animacion(base), base);
    }

    #[test]
    fn el_aviso_de_software_sale_una_vez() {
        let mut r = Ritmo::default();
        assert_eq!(r.modo(), Modo::Acelerado);
        assert!(!r.fijar_modo(Modo::Acelerado));
        assert!(r.fijar_modo(Modo::Software), "primera vez que se detecta");
        assert_eq!(r.modo(), Modo::Software);
        assert!(!r.fijar_modo(Modo::Software), "ya avisado");
        assert!(!r.fijar_modo(Modo::Acelerado));
        assert!(!r.fijar_modo(Modo::Software), "y no vuelve a avisar");
    }

    #[test]
    fn es_software_exige_warp_y_ningun_controlador_de_gpu() {
        assert!(es_software(true, false));
        assert!(!es_software(true, true), "WARP también se carga a veces junto a una GPU real");
        assert!(!es_software(false, false));
        assert!(!es_software(false, true));
    }

    #[test]
    fn cambiar_de_modo_reinicia_el_intervalo_y_respeta_el_techo() {
        let mut r = software();
        Sim::nueva(0.0).correr(&mut r, 80, ms(450), ms(90));
        assert_eq!(r.intervalo(), TECHO_SOFTWARE);
        r.fijar_modo(Modo::Acelerado);
        assert!(r.intervalo() <= TECHO_ACELERADO);
    }

    #[test]
    fn filetime_son_intervalos_de_100_ns() {
        assert_eq!(duracion_de_filetime(10_000_000), Duration::from_secs(1));
        assert_eq!(duracion_de_filetime(0), Duration::ZERO);
        assert_eq!(duracion_de_filetime(u64::MAX).as_secs(), 18_446_744_073);
    }
}

//! Diagnóstico de rendimiento (`DAK_PERFIL=1`): cuenta cuántas veces corre cada bloque de la
//! ventana y cuánto tarda, y una vez por segundo escribe un resumen en el registro. Sin la
//! variable no hace nada (una comprobación de un booleano por llamada).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Cada cuánto se escribe el resumen.
const PERIODO: Duration = Duration::from_secs(1);

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
struct Cuenta {
    n: u64,
    total: Duration,
    max: Duration,
}

/// Cuentas por nombre desde el último resumen. Núcleo puro: el reloj lo pone quien llama.
#[derive(Default)]
pub struct Acumulador {
    cuentas: BTreeMap<&'static str, Cuenta>,
    desde: Option<Instant>,
}

impl Acumulador {
    /// Anota una ejecución de `nombre` que duró `d` (`Duration::ZERO` si solo interesa contarla).
    pub fn registrar(&mut self, nombre: &'static str, d: Duration) {
        let c = self.cuentas.entry(nombre).or_default();
        c.n += 1;
        c.total += d;
        c.max = c.max.max(d);
    }

    /// Si pasó el periodo desde el último resumen (o desde la primera consulta), devuelve la línea
    /// y empieza de cero; si no, `None`. Sin anotaciones tampoco hay línea.
    pub fn resumen_si(&mut self, ahora: Instant) -> Option<String> {
        let desde = *self.desde.get_or_insert(ahora);
        let t = ahora.saturating_duration_since(desde);
        if t < PERIODO {
            return None;
        }
        self.desde = Some(ahora);
        if self.cuentas.is_empty() {
            return None;
        }
        let seg = t.as_secs_f64();
        let mut s = format!("perfil {seg:.2}s");
        for (nombre, c) in std::mem::take(&mut self.cuentas) {
            let por_s = c.n as f64 / seg;
            if c.total.is_zero() {
                s.push_str(&format!(" | {nombre} {por_s:.1}/s"));
            } else {
                let media = c.total.as_secs_f64() * 1000.0 / c.n as f64;
                s.push_str(&format!(" | {nombre} {por_s:.1}/s media {media:.2}ms max {:.2}ms", c.max.as_secs_f64() * 1000.0));
            }
        }
        Some(s)
    }
}

static ACTIVO: AtomicBool = AtomicBool::new(false);
static ACUM: Mutex<Option<Acumulador>> = Mutex::new(None);
static SUMIDERO: OnceLock<fn(&str)> = OnceLock::new();

/// Lee `DAK_PERFIL` y fija a dónde van los resúmenes. Se llama una vez al arrancar.
pub fn iniciar(sumidero: fn(&str)) {
    if perfil_pedido(std::env::var("DAK_PERFIL").ok().as_deref()) {
        let _ = SUMIDERO.set(sumidero);
        ACTIVO.store(true, Ordering::Relaxed);
    }
}

pub fn activo() -> bool {
    ACTIVO.load(Ordering::Relaxed)
}

fn anotar(nombre: &'static str, d: Duration) {
    let linea = {
        let Ok(mut g) = ACUM.lock() else { return };
        let a = g.get_or_insert_with(Acumulador::default);
        a.registrar(nombre, d);
        a.resumen_si(Instant::now())
    };
    if let (Some(l), Some(f)) = (linea, SUMIDERO.get()) {
        f(&l);
    }
}

/// ¿Está pedido el diagnóstico? `DAK_PERFIL` puesto y distinto de vacío y de `0`.
pub fn perfil_pedido(valor: Option<&str>) -> bool {
    valor.is_some_and(|v| !v.is_empty() && v != "0")
}

/// Bloques de `DAK_PERFIL_OCULTAR`: solo cuentan con el diagnóstico encendido.
pub fn lista_ocultar(perfil: bool, valor: Option<&str>) -> Vec<String> {
    match valor {
        Some(v) if perfil => v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
        _ => Vec::new(),
    }
}

/// Milisegundos de `DAK_PERFIL_PULSO` (mayor que 0): solo cuentan con el diagnóstico encendido.
pub fn pulso_ms(perfil: bool, valor: Option<&str>) -> Option<u64> {
    valor.filter(|_| perfil).and_then(|v| v.parse::<u64>().ok()).filter(|&m| m > 0)
}

/// Diagnóstico (con `DAK_PERFIL=1`): `DAK_PERFIL_OCULTAR=lateral,flujo,franjas,rejilla,panel_bg,opacidad,realce`
/// deja de dibujar esos bloques para ver cuánto cuesta cada uno (no se usa en el uso normal).
pub fn ocultar(bloque: &str) -> bool {
    static LISTA: OnceLock<Vec<String>> = OnceLock::new();
    LISTA
        .get_or_init(|| lista_ocultar(activo(), std::env::var("DAK_PERFIL_OCULTAR").ok().as_deref()))
        .iter()
        .any(|b| b == bloque)
}

/// Diagnóstico (con `DAK_PERFIL=1`): `DAK_PERFIL_PULSO=<ms>` repinta la ventana cada tanto aunque no cambie nada.
pub fn pulso() -> Option<u64> {
    pulso_ms(activo(), std::env::var("DAK_PERFIL_PULSO").ok().as_deref())
}

/// Anota una duración ya medida por quien llama.
pub fn anotar_duracion(nombre: &'static str, d: Duration) {
    if activo() {
        anotar(nombre, d.max(Duration::from_nanos(1)));
    }
}

/// Cuenta una ejecución de `nombre` (sin tiempo).
pub fn contar(nombre: &'static str) {
    if activo() {
        anotar(nombre, Duration::ZERO);
    }
}

/// Mide hasta que se suelta. Con el diagnóstico apagado no guarda nada.
pub struct Medida(Option<(&'static str, Instant)>);

pub fn medir(nombre: &'static str) -> Medida {
    Medida(activo().then(|| (nombre, Instant::now())))
}

impl Drop for Medida {
    fn drop(&mut self) {
        if let Some((n, t)) = self.0.take() {
            // Un tiempo de 0 ns se contaría como «solo cuenta»: se anota al menos 1 ns.
            anotar(n, t.elapsed().max(Duration::from_nanos(1)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn no_hay_resumen_antes_del_periodo() {
        let t0 = Instant::now();
        let mut a = Acumulador::default();
        assert_eq!(a.resumen_si(t0), None);
        a.registrar("raiz", ms(2));
        assert_eq!(a.resumen_si(t0 + ms(999)), None);
    }

    #[test]
    fn el_resumen_da_veces_por_segundo_media_y_maximo_y_reinicia() {
        let t0 = Instant::now();
        let mut a = Acumulador::default();
        a.resumen_si(t0);
        a.registrar("raiz", ms(2));
        a.registrar("raiz", ms(4));
        a.registrar("panel", ms(10));
        let s = a.resumen_si(t0 + ms(2000)).unwrap();
        assert!(s.starts_with("perfil 2.00s"), "{s}");
        assert!(s.contains("raiz 1.0/s media 3.00ms max 4.00ms"), "{s}");
        assert!(s.contains("panel 0.5/s media 10.00ms max 10.00ms"), "{s}");
        // Tras el resumen se empieza de cero: sin nuevas anotaciones no hay línea.
        assert_eq!(a.resumen_si(t0 + ms(4000)), None);
    }

    #[test]
    fn contar_sin_tiempo_solo_da_la_frecuencia() {
        let t0 = Instant::now();
        let mut a = Acumulador::default();
        a.resumen_si(t0);
        for _ in 0..30 {
            a.registrar("cuadro", Duration::ZERO);
        }
        let s = a.resumen_si(t0 + ms(1000)).unwrap();
        assert!(s.contains("cuadro 30.0/s") && !s.contains("media"), "{s}");
    }

    #[test]
    fn apagado_no_mide_nada() {
        // Sin `iniciar` el diagnóstico está apagado: ni cuenta ni guarda el instante.
        assert!(medir("x").0.is_none());
    }

    #[test]
    fn ocultar_y_pulso_solo_valen_con_dak_perfil() {
        // Sin DAK_PERFIL=1 las variables de diagnóstico se ignoran aunque estén puestas.
        assert!(lista_ocultar(false, Some("lateral,flujo")).is_empty());
        assert_eq!(pulso_ms(false, Some("100")), None);
        // Con él valen.
        assert_eq!(lista_ocultar(true, Some("lateral, flujo")), vec!["lateral".to_string(), "flujo".to_string()]);
        assert!(lista_ocultar(true, None).is_empty());
        assert_eq!(pulso_ms(true, Some("100")), Some(100));
        assert_eq!(pulso_ms(true, Some("0")), None);
        assert_eq!(pulso_ms(true, Some("x")), None);
        assert_eq!(pulso_ms(true, None), None);
    }

    #[test]
    fn dak_perfil_vacio_o_cero_esta_apagado() {
        assert!(!perfil_pedido(None));
        assert!(!perfil_pedido(Some("")));
        assert!(!perfil_pedido(Some("0")));
        assert!(perfil_pedido(Some("1")));
    }
}

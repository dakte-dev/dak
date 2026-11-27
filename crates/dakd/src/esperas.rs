//! `PedirEsperas`: las tarjetas que esperan al usuario en un proyecto (menú «Ver lo que te espera»).
//!
//! Se pide bajo demanda y es solo lectura: se vuelve a leer `espacios.listar` (el mismo comando que ya
//! sondea `fuentes::espacios`, sin shell y con tiempo límite) y se queda solo con id, título saneado y
//! días de las tarjetas `esperando` de ese proyecto. Los títulos se recortan a 80 caracteres y no se
//! devuelven más de 30; `total` dice cuántas había.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use dak_trama::{EsperaItem, RespuestaEsperas};
use serde_json::Value;

use crate::comando;
use crate::fuentes::{una_linea, TOPE_ID};

/// Tarjetas que se devuelven como mucho.
pub const MAX_ESPERAS: usize = 30;
/// Caracteres de cada título.
pub const TOPE_TITULO: usize = 80;
/// Largo máximo de un slug aceptado (solo se compara con lo que dice el comando; nunca se ejecuta).
const MAX_SLUG: usize = 64;
const LIMITE_COMANDO: Duration = Duration::from_secs(5);

/// Cuánto vale una respuesta guardada por proyecto: `espacios.listar` es un comando externo y el menú puede
/// abrirse muchas veces seguidas.
pub const VIDA_CACHE: Duration = Duration::from_secs(30);
/// Proyectos que se guardan como mucho.
pub const MAX_CACHE: usize = 64;

/// Última respuesta buena por proyecto.
#[derive(Debug, Default)]
pub struct CacheEsperas {
    por_proyecto: HashMap<String, (Instant, RespuestaEsperas)>,
}

impl CacheEsperas {
    pub fn len(&self) -> usize {
        self.por_proyecto.len()
    }

    /// La respuesta guardada de `slug` si tiene menos de `VIDA_CACHE`, con la solicitud de ahora.
    pub fn vigente(&self, slug: &str, solicitud: u32, ahora: Instant) -> Option<RespuestaEsperas> {
        let (t, r) = self.por_proyecto.get(slug)?;
        (ahora.saturating_duration_since(*t) < VIDA_CACHE).then(|| RespuestaEsperas { solicitud, ..r.clone() })
    }

    /// Guarda una respuesta buena (un error no se guarda: se reintenta). Poda lo caducado y respeta el tope.
    pub fn guardar(&mut self, slug: &str, r: RespuestaEsperas, ahora: Instant) {
        if r.error.is_some() {
            return;
        }
        self.por_proyecto.retain(|_, (t, _)| ahora.saturating_duration_since(*t) < VIDA_CACHE);
        if self.por_proyecto.len() >= MAX_CACHE && !self.por_proyecto.contains_key(slug) {
            if let Some(vieja) = self.por_proyecto.iter().min_by_key(|(_, (t, _))| *t).map(|(k, _)| k.clone()) {
                self.por_proyecto.remove(&vieja);
            }
        }
        self.por_proyecto.insert(slug.chars().take(MAX_SLUG).collect(), (ahora, r));
    }
}

fn cache() -> &'static Mutex<CacheEsperas> {
    static C: OnceLock<Mutex<CacheEsperas>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(CacheEsperas::default()))
}

/// La respuesta guardada de `slug` (si vale), para contestar sin volver a correr el comando.
pub fn de_cache(slug: &str, solicitud: u32) -> Option<RespuestaEsperas> {
    cache().lock().unwrap_or_else(|e| e.into_inner()).vigente(slug, solicitud, Instant::now())
}

/// Como `listar`, guardando la respuesta buena en la caché de 30 s.
pub fn listar_con_cache(argv: Option<&[String]>, slug: &str, solicitud: u32) -> RespuestaEsperas {
    if let Some(r) = de_cache(slug, solicitud) {
        return r;
    }
    let r = listar(argv, slug, solicitud);
    cache().lock().unwrap_or_else(|e| e.into_inner()).guardar(slug, r.clone(), Instant::now());
    r
}

/// `espacios.listar` de la configuración (el comando que produce `espacios.listar`); lo fija `main`.
static COMANDO: std::sync::Mutex<Option<Vec<String>>> = std::sync::Mutex::new(None);

pub fn fijar_comando(c: Option<Vec<String>>) {
    *COMANDO.lock().unwrap_or_else(|e| e.into_inner()) = c;
}

pub fn comando_actual() -> Option<Vec<String>> {
    COMANDO.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Lee las esperas del proyecto `slug` del JSON de `espacios.listar`. Nunca falla: un problema va en
/// `error`, en español, y la lista queda vacía.
pub fn interpretar(json: &[u8], slug: &str, solicitud: u32) -> RespuestaEsperas {
    let base = RespuestaEsperas { solicitud, slug: slug.chars().take(MAX_SLUG).collect(), ..Default::default() };
    let con_error = |e: String| RespuestaEsperas { error: Some(e), ..base.clone() };
    let v: Value = match serde_json::from_slice(json) {
        Ok(v) => v,
        Err(e) => return con_error(format!("resumen: {e}")),
    };
    match v.get("version").and_then(Value::as_u64) {
        Some(1) => {}
        otra => return con_error(format!("resumen: versi\u{f3}n {} no soportada", otra.map_or("?".to_string(), |n| n.to_string()))),
    }
    let proyecto = v
        .get("proyectos")
        .and_then(Value::as_array)
        .filter(|_| slug.chars().count() <= MAX_SLUG)
        .and_then(|l| l.iter().find(|p| p.get("slug").and_then(Value::as_str) == Some(slug)));
    let Some(proyecto) = proyecto else { return con_error("proyecto desconocido".to_string()) };
    let tarjetas = proyecto.get("esperando").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let items = tarjetas
        .iter()
        .take(MAX_ESPERAS)
        .map(|t| {
            let titulo = t.get("titulo").and_then(Value::as_str).map(|x| una_linea(x, TOPE_TITULO)).unwrap_or_default();
            EsperaItem {
                id: t.get("id").and_then(Value::as_str).map(|x| x.chars().filter(|c| !c.is_control()).take(TOPE_ID).collect()).unwrap_or_default(),
                titulo: if titulo.trim().is_empty() { "(sin t\u{ed}tulo)".to_string() } else { titulo },
                dias: t.get("dias_sin_cambio").and_then(Value::as_u64).map(|d| d.min(u32::MAX as u64) as u32),
            }
        })
        .collect();
    RespuestaEsperas { total: tarjetas.len() as u32, items, ..base }
}

/// Corre el comando de `espacios.listar` (sin shell) y devuelve las esperas de `slug`.
pub fn listar(argv: Option<&[String]>, slug: &str, solicitud: u32) -> RespuestaEsperas {
    let base = RespuestaEsperas { solicitud, slug: slug.chars().take(MAX_SLUG).collect(), ..Default::default() };
    let Some(argv) = argv.filter(|a| !a.is_empty()) else {
        return RespuestaEsperas { error: Some("el listado de espacios est\u{e1} desactivado".to_string()), ..base };
    };
    match comando::correr(argv, LIMITE_COMANDO) {
        Ok(json) => interpretar(&json, slug, solicitud),
        Err(e) => RespuestaEsperas { error: Some(e), ..base },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resumen(tarjetas: usize) -> String {
        let ts: Vec<String> = (0..tarjetas)
            .map(|i| format!(r#"{{"id":"TK-{i:04}","titulo":"Tarjeta número {i}","dias_sin_cambio":{}}}"#, i % 9))
            .collect();
        format!(
            r#"{{"version":1,"proyectos":[
              {{"slug":"otra","nombre":"Otra","esperando":[{{"id":"X-1","titulo":"ajena","dias_sin_cambio":1}}]}},
              {{"slug":"aurora","nombre":"Aurora","esperando":[{}]}}]}}"#,
            ts.join(",")
        )
    }

    #[test]
    fn devuelve_solo_las_tarjetas_de_esa_proyecto() {
        let r = interpretar(resumen(3).as_bytes(), "aurora", 7);
        assert_eq!((r.solicitud, r.slug.as_str(), r.total, r.error.clone()), (7, "aurora", 3, None));
        let ids: Vec<&str> = r.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["TK-0000", "TK-0001", "TK-0002"]);
        assert_eq!(r.items[1].titulo, "Tarjeta n\u{fa}mero 1");
        assert_eq!(r.items[2].dias, Some(2));
    }

    #[test]
    fn recorta_a_30_y_cuenta_el_total() {
        let r = interpretar(resumen(45).as_bytes(), "aurora", 1);
        assert_eq!((r.items.len(), r.total), (MAX_ESPERAS, 45));
    }

    #[test]
    fn los_titulos_se_sanean_y_se_recortan_a_80() {
        let largo = "x".repeat(300);
        let json = format!(
            r#"{{"version":1,"proyectos":[{{"slug":"a","esperando":[
               {{"id":"T-1","titulo":"con\u001b[31m escape \u202e y\nsalto"}},
               {{"id":"T-2","titulo":"{largo}"}},
               {{"id":"T-3"}},
               {{"id":"T-4","titulo":"   "}}]}}]}}"#
        );
        let r = interpretar(json.as_bytes(), "a", 1);
        assert_eq!(r.items[0].titulo, "con escape y salto");
        assert_eq!(r.items[1].titulo.chars().count(), TOPE_TITULO);
        assert_eq!(r.items[2].titulo, "(sin t\u{ed}tulo)");
        assert_eq!(r.items[3].titulo, "(sin t\u{ed}tulo)");
    }

    #[test]
    fn el_id_se_sanea_y_acota() {
        let json = format!(r#"{{"version":1,"proyectos":[{{"slug":"a","esperando":[{{"id":"T\u0007-{}","titulo":"x"}}]}}]}}"#, "9".repeat(500));
        let r = interpretar(json.as_bytes(), "a", 1);
        assert!(r.items[0].id.starts_with("T-9") && !r.items[0].id.chars().any(char::is_control));
        assert_eq!(r.items[0].id.chars().count(), TOPE_ID);
    }

    #[test]
    fn proyecto_desconocida_version_distinta_y_json_roto_dan_error() {
        let r = interpretar(resumen(1).as_bytes(), "nadie", 1);
        assert_eq!((r.items.len(), r.error.as_deref()), (0, Some("proyecto desconocido")));
        let r = interpretar(br#"{"version":2,"proyectos":[]}"#, "a", 1);
        assert!(r.error.unwrap().contains("versi\u{f3}n 2"));
        let r = interpretar(b"no es json", "a", 1);
        assert!(r.error.is_some() && r.items.is_empty());
        let r = interpretar(resumen(1).as_bytes(), &"s".repeat(200), 1);
        assert_eq!(r.error.as_deref(), Some("proyecto desconocido"), "un slug absurdo no coincide con nada");
    }

    #[test]
    fn sin_tarjetas_no_es_un_error() {
        let r = interpretar(br#"{"version":1,"proyectos":[{"slug":"a","esperando":[]}]}"#, "a", 4);
        assert_eq!((r.total, r.items.len(), r.error), (0, 0, None));
    }

    #[test]
    fn listar_corre_el_comando_sin_shell() {
        let dir = std::env::temp_dir().join(format!("dak-esperas-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("resumen.json");
        std::fs::write(&f, resumen(2)).unwrap();
        // `cat <archivo>`: un argv, no una linea de shell (un `;` en el slug no hace nada).
        let argv = vec!["cat".to_string(), f.to_string_lossy().to_string()];
        let r = listar(Some(&argv), "aurora", 3);
        assert_eq!((r.total, r.error.clone()), (2, None));
        let r = listar(Some(&argv), "aurora; touch /tmp/pwned", 3);
        assert_eq!(r.error.as_deref(), Some("proyecto desconocido"));
        assert!(!std::path::Path::new("/tmp/pwned").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn listar_sin_comando_o_con_un_comando_que_falla_da_error() {
        assert!(listar(None, "a", 1).error.unwrap().contains("desactivad"));
        let malo = vec!["false".to_string()];
        let r = listar(Some(&malo), "a", 1);
        assert!(r.error.is_some() && r.items.is_empty());
        let r = listar(Some(&["no-existe-este-programa".to_string()]), "a", 1);
        assert!(r.error.is_some());
    }

    fn resp(slug: &str, n: usize) -> RespuestaEsperas {
        RespuestaEsperas { solicitud: 1, slug: slug.into(), error: None, total: n as u32, items: vec![] }
    }

    #[test]
    fn la_cache_dura_30_s_por_proyecto_y_cambia_la_solicitud() {
        let t0 = Instant::now();
        let mut c = CacheEsperas::default();
        assert!(c.vigente("aurora", 5, t0).is_none());
        c.guardar("aurora", resp("aurora", 2), t0);
        let r = c.vigente("aurora", 9, t0 + Duration::from_secs(29)).expect("vigente a los 29 s");
        assert_eq!((r.solicitud, r.total), (9, 2), "la respuesta lleva la solicitud de quien pregunta ahora");
        assert!(c.vigente("aurora", 9, t0 + Duration::from_secs(31)).is_none(), "a los 30 s se vuelve a leer");
        assert!(c.vigente("otra", 9, t0).is_none(), "cada proyecto tiene la suya");
        assert_eq!(VIDA_CACHE, Duration::from_secs(30));
    }

    #[test]
    fn la_cache_no_guarda_errores_ni_crece_sin_limite() {
        let t0 = Instant::now();
        let mut c = CacheEsperas::default();
        let mut mala = resp("a", 0);
        mala.error = Some("tiempo agotado".into());
        c.guardar("a", mala, t0);
        assert!(c.vigente("a", 1, t0).is_none(), "un fallo se reintenta en la siguiente peticion");
        for i in 0..200 {
            c.guardar(&format!("m{i}"), resp("x", 1), t0 + Duration::from_millis(i));
        }
        assert!(c.len() <= MAX_CACHE, "{}", c.len());
        // Lo caducado se poda al guardar.
        c.guardar("nueva", resp("nueva", 1), t0 + Duration::from_secs(120));
        assert_eq!(c.len(), 1);
    }
}

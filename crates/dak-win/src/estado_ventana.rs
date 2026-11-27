//! Estado recordado de la ventana (`%LOCALAPPDATA%\Dak\estado.json`). Lectura y escritura
//! tolerantes: si el archivo no existe o está roto, valores por defecto; escribir nunca falla.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Proyectos fijadas arriba que se recuerdan como mucho (y largo máximo de cada slug).
pub const MAX_FIJADAS: usize = 200;
const MAX_SLUG: usize = 120;
/// Largo máximo (en caracteres) del nombre que se da a una pestaña.
pub const MAX_NOMBRE_PESTANA: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EstadoVentana {
    /// Panel de flujo abierto (cerrado por defecto).
    pub flujo_abierto: bool,
    /// Id del tema de color elegido (ver `tema::por_id`). `None` = no elegido (se usa `dak`);
    /// al guardar, `None` no borra el que ya hubiera en el archivo.
    pub tema: Option<String>,
    /// Grupo «Cerradas» de la barra lateral desplegado. `None` = no se toca el valor guardado.
    pub cerradas_abiertas: Option<bool>,
    /// Slugs de los proyectos fijadas arriba. `None` = no se toca el valor guardado.
    pub fijadas: Option<Vec<String>>,
    /// Nombres puestos a mano a las pestañas, por slug de proyecto (renombrar no cambia nada en dakd).
    /// `None` = no se toca el valor guardado.
    pub nombres_pestana: Option<BTreeMap<String, String>>,
}

/// ¿Texto válido para guardar como nombre o slug? No vacío y sin caracteres de control.
fn sin_control(s: &str) -> bool {
    !s.trim().is_empty() && !s.chars().any(char::is_control)
}

impl EstadoVentana {
    pub fn desde_json(texto: &str) -> Self {
        let v: serde_json::Value = serde_json::from_str(texto).unwrap_or_default();
        EstadoVentana {
            flujo_abierto: v.get("flujo_abierto").and_then(|b| b.as_bool()).unwrap_or(false),
            tema: v.get("tema").and_then(|t| t.as_str()).map(str::to_string),
            cerradas_abiertas: v.get("cerradas_abiertas").and_then(|b| b.as_bool()),
            fijadas: v.get("fijadas").and_then(|l| l.as_array()).map(|l| {
                l.iter().filter_map(|x| x.as_str()).filter(|s| sin_control(s) && s.chars().count() <= MAX_SLUG).take(MAX_FIJADAS).map(str::to_string).collect()
            }),
            nombres_pestana: v.get("nombres_pestana").and_then(|m| m.as_object()).map(|m| {
                m.iter()
                    .filter_map(|(k, x)| Some((k, x.as_str()?)))
                    .filter(|(k, n)| sin_control(k) && k.chars().count() <= MAX_SLUG && sin_control(n))
                    .take(MAX_FIJADAS)
                    .map(|(k, n)| (k.clone(), n.chars().take(MAX_NOMBRE_PESTANA).collect()))
                    .collect()
            }),
        }
    }

    pub fn cargar(ruta: &Path) -> Self {
        std::fs::read_to_string(ruta).map(|t| Self::desde_json(&t)).unwrap_or_default()
    }

    /// Lo que se guarda al plegar o abrir el panel de flujo: no lleva tema, así que no pisa el elegido.
    pub fn al_plegar_flujo(abierto: bool) -> Self {
        EstadoVentana { flujo_abierto: abierto, tema: None, cerradas_abiertas: None, ..Default::default() }
    }

    /// Lo que se guarda al elegir un tema (con el estado actual del flujo).
    pub fn al_elegir_tema(flujo_abierto: bool, id: &str) -> Self {
        EstadoVentana { flujo_abierto, tema: Some(id.to_string()), cerradas_abiertas: None, ..Default::default() }
    }

    /// Lo que se guarda al plegar o desplegar el grupo «Cerradas» (con el estado actual del flujo).
    pub fn al_desplegar_cerradas(flujo_abierto: bool, abiertas: bool) -> Self {
        EstadoVentana { flujo_abierto, tema: None, cerradas_abiertas: Some(abiertas), ..Default::default() }
    }

    /// Lo que se guarda al fijar o soltar proyectos (con el estado actual del flujo).
    pub fn al_fijar(flujo_abierto: bool, fijadas: Vec<String>) -> Self {
        EstadoVentana { flujo_abierto, fijadas: Some(fijadas), ..Default::default() }
    }

    /// Lo que se guarda al renombrar una pestaña (con el estado actual del flujo).
    pub fn al_renombrar(flujo_abierto: bool, nombres: BTreeMap<String, String>) -> Self {
        EstadoVentana { flujo_abierto, nombres_pestana: Some(nombres), ..Default::default() }
    }

    /// Guarda el estado conservando los campos que no conoce; la escritura es atómica (temporal
    /// con nombre único, `fsync` y rename). Si el archivo existe pero no se puede leer, o no es un
    /// objeto JSON válido, no se escribe nada (para no perder los campos que tuviera). Devuelve si
    /// escribió. Los errores (disco, permisos) se ignoran: es solo una comodidad.
    pub fn guardar(&self, ruta: &Path) -> bool {
        if let Some(dir) = ruta.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let mut v = match std::fs::read_to_string(ruta) {
            Ok(t) => match serde_json::from_str::<serde_json::Value>(&t) {
                Ok(v) if v.is_object() => v,
                _ => return false,
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
            Err(_) => return false,
        };
        v["flujo_abierto"] = serde_json::Value::Bool(self.flujo_abierto);
        if let Some(t) = &self.tema {
            v["tema"] = serde_json::Value::String(t.clone());
        }
        if let Some(c) = self.cerradas_abiertas {
            v["cerradas_abiertas"] = serde_json::Value::Bool(c);
        }
        if let Some(f) = &self.fijadas {
            v["fijadas"] = serde_json::json!(f.iter().take(MAX_FIJADAS).collect::<Vec<_>>());
        }
        if let Some(n) = &self.nombres_pestana {
            v["nombres_pestana"] = serde_json::json!(n);
        }
        let tmp = nombre_temporal(ruta);
        let escrito = (|| -> std::io::Result<()> {
            use std::io::Write as _;
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(v.to_string().as_bytes())?;
            f.sync_all()?;
            drop(f);
            std::fs::rename(&tmp, ruta)
        })();
        if escrito.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        escrito.is_ok()
    }
}

/// Temporal junto a `ruta` con nombre único (pid y contador): dos ventanas o dos guardados a la vez
/// no se pisan el temporal.
fn nombre_temporal(ruta: &Path) -> PathBuf {
    static CONTADOR: AtomicU64 = AtomicU64::new(0);
    let n = CONTADOR.fetch_add(1, Ordering::Relaxed);
    let base = ruta.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
    ruta.with_file_name(format!("{base}.{}.{n}.tmp", std::process::id()))
}

/// `%LOCALAPPDATA%\Dak\estado.json`; `None` si la variable no existe.
pub fn ruta_por_defecto() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Dak").join("estado.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dak-estado-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn sin_archivo_valores_por_defecto() {
        assert_eq!(EstadoVentana::cargar(&dir("a").join("estado.json")), EstadoVentana { flujo_abierto: false, tema: None, cerradas_abiertas: None, ..Default::default() });
    }

    #[test]
    fn archivo_roto_valores_por_defecto() {
        assert!(!EstadoVentana::desde_json("{no es json").flujo_abierto);
        assert!(!EstadoVentana::desde_json(r#"{"flujo_abierto":"si"}"#).flujo_abierto);
        assert!(EstadoVentana::desde_json(r#"{"flujo_abierto":true,"otro":1}"#).flujo_abierto);
    }

    #[test]
    fn guardar_conserva_campos_desconocidos() {
        let ruta = dir("c").join("estado.json");
        std::fs::create_dir_all(ruta.parent().unwrap()).unwrap();
        std::fs::write(&ruta, r#"{"flujo_abierto":false,"otro":{"x":1},"n":7}"#).unwrap();
        EstadoVentana { flujo_abierto: true, tema: None, cerradas_abiertas: None, ..Default::default() }.guardar(&ruta);
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&ruta).unwrap()).unwrap();
        assert_eq!(v["flujo_abierto"], true);
        assert_eq!(v["otro"]["x"], 1);
        assert_eq!(v["n"], 7);
        assert_eq!(std::fs::read_dir(ruta.parent().unwrap()).unwrap().count(), 1, "no quedan temporales");
        let _ = std::fs::remove_dir_all(ruta.parent().unwrap());
    }

    #[test]
    fn guardar_y_cargar_crea_la_carpeta() {
        let ruta = dir("b").join("Dak").join("estado.json");
        EstadoVentana { flujo_abierto: true, tema: None, cerradas_abiertas: None, ..Default::default() }.guardar(&ruta);
        assert!(EstadoVentana::cargar(&ruta).flujo_abierto);
        let _ = std::fs::remove_dir_all(ruta.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn el_tema_se_lee_y_se_guarda() {
        assert_eq!(EstadoVentana::desde_json(r#"{"tema":"nord"}"#).tema.as_deref(), Some("nord"));
        assert_eq!(EstadoVentana::desde_json("{}").tema, None);
        assert_eq!(EstadoVentana::desde_json(r#"{"tema":7}"#).tema, None, "un tema que no es texto se ignora");
        let ruta = dir("t").join("estado.json");
        std::fs::create_dir_all(ruta.parent().unwrap()).unwrap();
        std::fs::write(&ruta, r#"{"flujo_abierto":true,"otro":3}"#).unwrap();
        EstadoVentana { flujo_abierto: true, tema: Some("gruvbox".into()), cerradas_abiertas: None, ..Default::default() }.guardar(&ruta);
        let e = EstadoVentana::cargar(&ruta);
        assert_eq!((e.flujo_abierto, e.tema.as_deref()), (true, Some("gruvbox")));
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&ruta).unwrap()).unwrap();
        assert_eq!(v["otro"], 3, "conserva los campos que no conoce");
        // Guardar sin tema (p. ej. al plegar el flujo) no borra el elegido.
        EstadoVentana { flujo_abierto: false, tema: None, cerradas_abiertas: None, ..Default::default() }.guardar(&ruta);
        let e = EstadoVentana::cargar(&ruta);
        assert_eq!((e.flujo_abierto, e.tema.as_deref()), (false, Some("gruvbox")));
        let _ = std::fs::remove_dir_all(ruta.parent().unwrap());
    }

    #[test]
    fn archivo_roto_o_que_no_es_objeto_no_se_pisa() {
        let ruta = dir("r").join("estado.json");
        std::fs::create_dir_all(ruta.parent().unwrap()).unwrap();
        for contenido in ["{roto", "[1,2]", "7", "", "null"] {
            std::fs::write(&ruta, contenido).unwrap();
            let escrito = EstadoVentana { flujo_abierto: true, tema: Some("nord".into()), cerradas_abiertas: None, ..Default::default() }.guardar(&ruta);
            assert!(!escrito, "{contenido:?}");
            assert_eq!(std::fs::read_to_string(&ruta).unwrap(), contenido, "no debe tocar un archivo que no entiende");
        }
        assert_eq!(std::fs::read_dir(ruta.parent().unwrap()).unwrap().count(), 1, "sin temporales");
        let _ = std::fs::remove_dir_all(ruta.parent().unwrap());
    }

    #[test]
    fn error_de_lectura_distinto_de_no_existe_no_escribe() {
        // La ruta es una carpeta: leerla falla con un error que no es NotFound.
        let ruta = dir("d").join("estado.json");
        std::fs::create_dir_all(&ruta).unwrap();
        assert!(!EstadoVentana { flujo_abierto: true, tema: None, cerradas_abiertas: None, ..Default::default() }.guardar(&ruta));
        assert!(ruta.is_dir(), "la carpeta sigue ahí");
        let _ = std::fs::remove_dir_all(ruta.parent().unwrap());
    }

    #[test]
    fn archivo_ausente_se_crea_y_devuelve_true() {
        let ruta = dir("n").join("estado.json");
        assert!(EstadoVentana { flujo_abierto: true, tema: None, cerradas_abiertas: None, ..Default::default() }.guardar(&ruta));
        assert!(EstadoVentana::cargar(&ruta).flujo_abierto);
        let _ = std::fs::remove_dir_all(ruta.parent().unwrap());
    }

    #[test]
    fn temporal_con_nombre_unico() {
        let ruta = Path::new("/x/estado.json");
        let (a, b) = (nombre_temporal(ruta), nombre_temporal(ruta));
        assert_ne!(a, b);
        assert_eq!(a.parent(), ruta.parent());
        let n = a.file_name().unwrap().to_string_lossy().to_string();
        assert!(n.contains(&std::process::id().to_string()) && n.ends_with(".tmp"), "{n}");
    }

    #[test]
    fn lo_que_se_guarda_no_pisa_el_otro_campo() {
        // Plegar el flujo no lleva tema (no pisa el elegido); elegir tema lleva el flujo actual.
        assert_eq!(EstadoVentana::al_plegar_flujo(true), EstadoVentana { flujo_abierto: true, tema: None, cerradas_abiertas: None, ..Default::default() });
        assert_eq!(EstadoVentana::al_elegir_tema(true, "nord"), EstadoVentana { flujo_abierto: true, tema: Some("nord".into()), cerradas_abiertas: None, ..Default::default() });
        let ruta = dir("p").join("estado.json");
        EstadoVentana::al_elegir_tema(false, "gruvbox").guardar(&ruta);
        EstadoVentana::al_plegar_flujo(true).guardar(&ruta);
        let e = EstadoVentana::cargar(&ruta);
        assert_eq!((e.flujo_abierto, e.tema.as_deref()), (true, Some("gruvbox")));
        let _ = std::fs::remove_dir_all(ruta.parent().unwrap());
    }

    #[test]
    fn cerradas_abiertas_se_recuerda_sin_pisar_lo_demas() {
        let ruta = dir("ca").join("estado.json");
        assert_eq!(EstadoVentana::desde_json("{}").cerradas_abiertas, None);
        assert_eq!(EstadoVentana::desde_json(r#"{"cerradas_abiertas":"si"}"#).cerradas_abiertas, None);
        assert_eq!(EstadoVentana::desde_json(r#"{"cerradas_abiertas":true}"#).cerradas_abiertas, Some(true));
        EstadoVentana::al_elegir_tema(true, "nord").guardar(&ruta);
        EstadoVentana::al_desplegar_cerradas(true, true).guardar(&ruta);
        let e = EstadoVentana::cargar(&ruta);
        assert_eq!((e.cerradas_abiertas, e.tema.as_deref()), (Some(true), Some("nord")));
        // Plegar el flujo o elegir tema no deshacen lo de las cerradas.
        EstadoVentana::al_plegar_flujo(false).guardar(&ruta);
        EstadoVentana::al_elegir_tema(false, "gruvbox").guardar(&ruta);
        assert_eq!(EstadoVentana::cargar(&ruta).cerradas_abiertas, Some(true));
        EstadoVentana::al_desplegar_cerradas(false, false).guardar(&ruta);
        assert_eq!(EstadoVentana::cargar(&ruta).cerradas_abiertas, Some(false));
        let _ = std::fs::remove_dir_all(ruta.parent().unwrap());
    }

    #[test]
    fn las_fijadas_se_leen_se_saneanse_y_se_guardan_sin_pisar_lo_demas() {
        assert_eq!(EstadoVentana::desde_json("{}").fijadas, None);
        assert_eq!(EstadoVentana::desde_json(r#"{"fijadas":"x"}"#).fijadas, None, "algo que no es lista se ignora");
        let e = EstadoVentana::desde_json(r#"{"fijadas":["aurora",7,"","faro",null]}"#);
        assert_eq!(e.fijadas, Some(vec!["aurora".to_string(), "faro".to_string()]), "solo textos no vacios");
        let largo = "x".repeat(500);
        let e = EstadoVentana::desde_json(&format!(r#"{{"fijadas":["{largo}","ok"]}}"#));
        assert_eq!(e.fijadas, Some(vec!["ok".to_string()]), "un slug absurdo se descarta");
        let muchas: Vec<String> = (0..500).map(|i| format!("m{i}")).collect();
        let e = EstadoVentana::desde_json(&serde_json::json!({ "fijadas": muchas }).to_string());
        assert_eq!(e.fijadas.unwrap().len(), MAX_FIJADAS);

        let ruta = dir("fj").join("estado.json");
        EstadoVentana::al_elegir_tema(true, "nord").guardar(&ruta);
        EstadoVentana::al_fijar(true, vec!["aurora".into()]).guardar(&ruta);
        let e = EstadoVentana::cargar(&ruta);
        assert_eq!((e.fijadas, e.tema.as_deref()), (Some(vec!["aurora".to_string()]), Some("nord")));
        // Plegar el flujo no borra las fijadas; quitar la ultima deja la lista vacia.
        EstadoVentana::al_plegar_flujo(false).guardar(&ruta);
        assert_eq!(EstadoVentana::cargar(&ruta).fijadas, Some(vec!["aurora".to_string()]));
        EstadoVentana::al_fijar(false, vec![]).guardar(&ruta);
        assert_eq!(EstadoVentana::cargar(&ruta).fijadas, Some(vec![]));
        let _ = std::fs::remove_dir_all(ruta.parent().unwrap());
    }

    #[test]
    fn los_nombres_de_pestana_se_guardan_acotados() {
        let e = EstadoVentana::desde_json(r#"{"nombres_pestana":{"aurora":"Tienda","faro":7,"":"x","c":"a\u0007b"}}"#);
        let n = e.nombres_pestana.unwrap();
        assert_eq!(n.get("aurora").map(String::as_str), Some("Tienda"));
        assert_eq!(n.len(), 1, "se descartan lo que no es texto, la clave vacia y el nombre con control: {n:?}");
        let largo = "y".repeat(80);
        let e = EstadoVentana::desde_json(&format!(r#"{{"nombres_pestana":{{"a":"{largo}"}}}}"#));
        assert_eq!(e.nombres_pestana.unwrap()["a"].chars().count(), MAX_NOMBRE_PESTANA);

        let ruta = dir("np").join("estado.json");
        let mut m = std::collections::BTreeMap::new();
        m.insert("aurora".to_string(), "Tienda".to_string());
        EstadoVentana::al_elegir_tema(false, "nord").guardar(&ruta);
        EstadoVentana::al_renombrar(false, m.clone()).guardar(&ruta);
        EstadoVentana::al_plegar_flujo(true).guardar(&ruta);
        let e = EstadoVentana::cargar(&ruta);
        assert_eq!((e.nombres_pestana, e.tema.as_deref(), e.flujo_abierto), (Some(m), Some("nord"), true));
        let _ = std::fs::remove_dir_all(ruta.parent().unwrap());
    }
}

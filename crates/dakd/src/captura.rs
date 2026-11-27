//! Modo de captura: guarda los cuerpos recibidos como líneas JSON para obtener muestras reales.
//!
//! Guarda solo la FORMA de lo que llega, en todas las rutas: las claves de cada objeto, los números
//! y booleanos, y las cadenas solo si su clave es un identificador conocido (`CLAVES_ID`, recortadas
//! a 96 caracteres); el resto de cadenas queda como `"<texto N>"`. Nunca texto de usuario.
//!
//! La telemetría trae correo e id de cuenta: directorio 0700, archivos 0600. Cada archivo tiene un
//! tope; al llegar se deja de escribir (no rota) y se anota una vez en el log.

use std::collections::HashMap;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::registro::Registro;

pub const TOPE_ARCHIVO: u64 = 5 * 1024 * 1024;

struct Archivo {
    ruta: PathBuf,
    f: Option<File>,
    tam: u64,
    lleno: bool,
}

pub struct Captura {
    dir: PathBuf,
    tope: u64,
    archivos: HashMap<&'static str, Archivo>,
}

use serde_json::Value;

/// Cadenas que sí se conservan, por nombre de clave (o de atributo OTLP): identificadores conocidos
/// que no son texto de usuario. Todo lo demás se guarda como `"<texto N>"`. La lista es corta a
/// propósito: un campo nuevo o no listado nunca se filtra.
const CLAVES_ID: [&str; 14] = [
    "hook_event_name", "session_id", "notification_type", "expansion_type", "tool_name", "agent_type", "agent_id", "tool_use_id",
    "permission_mode", "aggregationTemporality", "event.name", "session.id", "agent.name", "display_name",
];
/// Largo máximo de una cadena conservada o de una clave.
const MAX_CONSERVADA: usize = 96;

fn recortar(s: &str) -> String {
    s.chars().take(MAX_CONSERVADA).collect()
}

/// Una cadena de solo cifras (los enteros de OTLP viajan como cadena: `"intValue": "100"`).
fn es_numero(s: &str) -> bool {
    !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit())
}

/// Solo la forma de un valor: claves de objeto (recortadas), números y booleanos tal cual, cadenas
/// solo si su clave es un identificador conocido (recortadas) o son un número escrito como cadena;
/// el resto, `"<texto N>"` con N = su largo en caracteres.
///
/// `clave` es la de la cadena (o la `key` del atributo OTLP en el que está); `metrica` indica un
/// elemento de `metrics`, cuyo `name` (nombre de la métrica) también se conserva.
fn forma(v: &Value, clave: &str, metrica: bool) -> Value {
    match v {
        Value::Object(o) => {
            // Atributo OTLP `{key, value|stringValue...}`: su valor se juzga por el nombre del atributo.
            let atributo = o.get("key").and_then(Value::as_str).map(str::to_owned);
            Value::Object(
                o.iter()
                    .map(|(k, x)| {
                        let k2 = recortar(k);
                        let x2 = if k == "key" && atributo.is_some() {
                            Value::String(recortar(x.as_str().unwrap_or_default()))
                        } else if metrica && k == "name" && x.is_string() {
                            Value::String(recortar(x.as_str().unwrap_or_default()))
                        } else {
                            {
                                // El envoltorio del valor de un atributo (`value`, `stringValue`) hereda su nombre.
                                let heredada = if matches!(k.as_str(), "value" | "stringValue") { clave } else { k };
                                forma_hijo(x, atributo.as_deref().unwrap_or(heredada), k == "metrics")
                            }
                        };
                        (k2, x2)
                    })
                    .collect(),
            )
        }
        Value::Array(a) => Value::Array(a.iter().map(|x| forma(x, clave, metrica)).collect()),
        Value::String(s) => {
            if CLAVES_ID.contains(&clave) || es_numero(s) {
                Value::String(recortar(s))
            } else {
                Value::String(format!("<texto {}>", s.chars().count()))
            }
        }
        otro => otro.clone(),
    }
}

/// Valor de una clave de objeto; si la clave es `metrics`, sus elementos son métricas.
fn forma_hijo(x: &Value, clave: &str, es_metrics: bool) -> Value {
    match (es_metrics, x) {
        (true, Value::Array(a)) => Value::Array(a.iter().map(|m| forma(m, clave, true)).collect()),
        _ => forma(x, clave, false),
    }
}

/// Línea JSON compacta: solo la forma del cuerpo si es JSON válido; si no, `{"crudo_omitido": <bytes>}`
/// (un cuerpo que no se entiende no se guarda en crudo: podría llevar texto de usuario).
fn linea(_nombre: &str, cuerpo: &[u8]) -> String {
    match serde_json::from_slice::<Value>(cuerpo) {
        Ok(v) => forma(&v, "", false).to_string(),
        Err(_) => serde_json::json!({ "crudo_omitido": cuerpo.len() }).to_string(),
    }
}

impl Captura {
    pub fn new(estado_dir: &std::path::Path, tope: u64) -> Self {
        Captura { dir: estado_dir.join("capturas"), tope, archivos: HashMap::new() }
    }

    /// Abre (o reabre) el archivo con permisos 0700/0600, corrigiendo los de uno que ya existiera.
    fn abrir(&self, ruta: &Path, log: &Registro) -> Option<File> {
        let f = DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)
            .and_then(|_| fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700)))
            .and_then(|_| OpenOptions::new().create(true).append(true).mode(0o600).open(ruta))
            .and_then(|f| f.set_permissions(fs::Permissions::from_mode(0o600)).map(|_| f));
        match f {
            Ok(f) => Some(f),
            Err(e) => {
                log.escribir(&format!("captura: no se pudo abrir {}: {e}", ruta.display()));
                None
            }
        }
    }

    pub fn guardar(&mut self, nombre: &'static str, cuerpo: &[u8], log: &Registro) {
        let mut l = linea(nombre, cuerpo);
        l.push('\n');
        if !self.archivos.contains_key(nombre) {
            let ruta = self.dir.join(format!("{nombre}.jsonl"));
            self.archivos.insert(nombre, Archivo { ruta, f: None, tam: 0, lleno: false });
        }
        // Se reabre si nunca se abrió, si la ruta ya no existe o apunta a otro archivo (otro inodo).
        let ruta = self.archivos[nombre].ruta.clone();
        let vigente = self.archivos[nombre].f.as_ref().is_some_and(|f| {
            match (f.metadata(), fs::metadata(&ruta)) {
                (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
                _ => false,
            }
        });
        if !vigente {
            let f = self.abrir(&ruta, log);
            let tam = fs::metadata(&ruta).map(|m| m.len()).unwrap_or(0);
            let a = self.archivos.get_mut(nombre).expect("recién insertado");
            *a = Archivo { ruta, f, tam, lleno: false };
        }
        let Some(a) = self.archivos.get_mut(nombre) else { return };
        if a.lleno {
            return;
        }
        if a.tam + l.len() as u64 > self.tope {
            a.lleno = true;
            log.escribir(&format!("captura: {nombre}.jsonl llegó al tope de {} bytes; se deja de escribir", self.tope));
            return;
        }
        if let Some(f) = a.f.as_mut() {
            if f.write_all(l.as_bytes()).is_ok() {
                a.tam += l.len() as u64;
            }
        }
    }
}

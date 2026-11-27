//! Registro en archivo con tope de tamaño: al pasarlo, `dakd.log` pasa a `dakd.log.1`.

use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::Mutex;

pub const TOPE: u64 = 1_000_000;

pub struct Registro {
    ruta: PathBuf,
    tope: u64,
    interno: Mutex<(Option<File>, u64)>,
}

impl Registro {
    pub fn new(dir: &std::path::Path, tope: u64) -> Self {
        // El log puede traer rutas y mensajes de las fuentes: carpeta 0700 y archivo 0600, también si ya existían.
        let _ = DirBuilder::new().recursive(true).mode(0o700).create(dir);
        let _ = fs::set_permissions(dir, Permissions::from_mode(0o700));
        let ruta = dir.join("dakd.log");
        let tam = fs::metadata(&ruta).map(|m| m.len()).unwrap_or(0);
        let f = abrir(&ruta);
        Registro { ruta, tope, interno: Mutex::new((f, tam)) }
    }

    pub fn escribir(&self, msg: &str) {
        let linea = format!("{} {}\n", ahora_ms(), msg);
        let Ok(mut g) = self.interno.lock() else { return };
        if g.1 + linea.len() as u64 > self.tope {
            let mut vieja = self.ruta.clone().into_os_string();
            vieja.push(".1");
            let _ = fs::rename(&self.ruta, vieja);
            g.0 = abrir(&self.ruta);
            g.1 = 0;
        }
        if let Some(f) = g.0.as_mut() {
            if f.write_all(linea.as_bytes()).is_ok() {
                g.1 += linea.len() as u64;
            }
        }
    }
}

fn abrir(ruta: &std::path::Path) -> Option<File> {
    let f = OpenOptions::new().create(true).append(true).mode(0o600).open(ruta).ok()?;
    let _ = f.set_permissions(Permissions::from_mode(0o600));
    Some(f)
}

pub fn ahora_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

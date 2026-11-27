//! Ayudante de las pruebas: carpetas temporales que se quitan solas.

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// Una carpeta única bajo el directorio temporal que se quita entera (`remove_dir_all`) al soltarse, también si la prueba
/// falla. Solo borra SU propia carpeta: la ruta se construye aquí (`<tmp>/dakd-<prefijo>-<pid>-<n>`) y se vuelve a comprobar
/// antes de borrar.
pub struct Dir(PathBuf);

impl Dir {
    pub fn nueva(prefijo: &str) -> Dir {
        static N: AtomicU32 = AtomicU32::new(0);
        loop {
            let d = std::env::temp_dir().join(format!("dakd-{prefijo}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
            if std::fs::create_dir(&d).is_ok() {
                return Dir(d);
            }
        }
    }
}

impl Deref for Dir {
    type Target = PathBuf;
    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl AsRef<Path> for Dir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let nombre_ok = self.0.file_name().is_some_and(|n| n.to_string_lossy().starts_with("dakd-"));
        if self.0.parent() == Some(std::env::temp_dir().as_path()) && nombre_ok {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

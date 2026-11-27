//! La ventana de Windows desde WSL: dónde está `dak-win.exe`, si hay una conectada y cómo lanzarla.

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Usuario de Windows a partir de la salida de `cmd.exe /c echo %USERNAME%`: la última línea no
/// vacía (cmd.exe avisa antes si su carpeta actual es una ruta UNC). Sin expandir no vale.
pub fn usuario_de_cmd(salida: &str) -> Option<String> {
    let u = salida.lines().map(str::trim).filter(|l| !l.is_empty()).last()?;
    (!u.contains('%')).then(|| u.to_string())
}

/// `ventana.exe` de la configuración, o la ruta por defecto con el usuario de Windows.
pub fn ruta_exe(configurada: Option<&str>, usuario: Option<&str>) -> Option<PathBuf> {
    match (configurada, usuario) {
        (Some(c), _) => Some(PathBuf::from(c)),
        (None, Some(u)) => Some(PathBuf::from(format!("/mnt/c/Users/{u}/AppData/Local/Dak/dak-win.exe"))),
        (None, None) => None,
    }
}

/// `ventana` de la respuesta de `GET /salud`; sin el campo (dakd antiguo) o ilegible, `false`.
pub fn hay_ventana(salud: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(salud).ok().and_then(|v| v.get("ventana")?.as_bool()).unwrap_or(false)
}

/// Pregunta a Windows por el usuario (`cmd.exe` desde `/mnt/c` para evitar el aviso de ruta UNC).
pub fn usuario_de_windows() -> Option<String> {
    let s = Command::new("cmd.exe").args(["/c", "echo %USERNAME%"]).current_dir("/mnt/c").stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    usuario_de_cmd(&String::from_utf8_lossy(&s.stdout))
}

/// Lanza la ventana desacoplada y con `/mnt/c` como carpeta actual.
pub fn lanzar(exe: &Path) -> Result<(), String> {
    if !exe.exists() {
        return Err(format!("no encuentro {}; indica su ruta en [ventana] exe de ~/.config/dak/config.toml", exe.display()));
    }
    let mut cmd = Command::new(exe);
    cmd.current_dir("/mnt/c").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd.spawn().map(|_| ()).map_err(|e| format!("no pude lanzar {}: {e}", exe.display()))
}

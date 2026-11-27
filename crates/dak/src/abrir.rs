//! Cómo se abre un proyecto: argv del comando, pestaña de Windows Terminal y `exec`.

use dakd::config::Config;

/// El comando que abre `slug`: el `abrir` del proyecto si hay proyectos en la configuración; si no, `espacios.abrir`
/// con `{slug}` sustituido. Vacío si no hay nada que ejecutar.
pub fn argv(cfg: &Config, slug: &str) -> Vec<String> {
    if !cfg.proyectos.is_empty() {
        return cfg.proyectos.iter().find(|p| p.slug == slug).map(|p| p.abrir.clone()).unwrap_or_default();
    }
    cfg.espacios_abrir.as_ref().map(|a| a.iter().map(|x| x.replace("{slug}", slug)).collect()).unwrap_or_default()
}

/// La carpeta de un proyecto de la configuración.
pub fn carpeta(cfg: &Config, slug: &str) -> Option<String> {
    cfg.proyectos.iter().find(|p| p.slug == slug).map(|p| p.carpeta.to_string_lossy().into_owned())
}

/// El `$SHELL` del usuario, con bash de respaldo.
pub fn shell(var: Option<String>) -> String {
    var.filter(|s| !s.is_empty()).unwrap_or_else(|| "bash".to_string())
}

fn entrecomillar(a: &str) -> String {
    let seguro = a == "~" || !a.is_empty() && a.chars().all(|c| c.is_ascii_alphanumeric() || "_-./=:@%+,".contains(c));
    if seguro {
        a.to_string()
    } else {
        format!("'{}'", a.replace('\'', r"'\''"))
    }
}

/// Pestaña nueva de Windows Terminal:
/// `wt.exe -w 0 new-tab --title <nombre> wsl.exe -d <distro> --cd <cwd> -- <shell> -ic "<comando>"`.
pub fn wt_argv(nombre: &str, distro: Option<&str>, shell: &str, comando: &[String], cwd: &str) -> Vec<String> {
    let mut a: Vec<String> = ["wt.exe", "-w", "0", "new-tab", "--title", nombre, "wsl.exe"].map(String::from).to_vec();
    if let Some(d) = distro {
        a.extend(["-d".to_string(), d.to_string()]);
    }
    a.extend(["--cd".to_string(), cwd.to_string(), "--".to_string()]);
    a.push(shell.to_string());
    a.push("-ic".to_string());
    a.push(comando.iter().map(|x| entrecomillar(x)).collect::<Vec<_>>().join(" "));
    a
}

/// El comando de `wt_argv` como una sola línea, para copiarlo a mano.
pub fn linea_copiable(argv: &[String]) -> String {
    argv.iter().map(|x| entrecomillar(x)).collect::<Vec<_>>().join(" ")
}

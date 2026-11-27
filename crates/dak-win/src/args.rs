//! Línea de órdenes: `dak-win.exe [--distro <d>] [--dakd <ruta>] [--medir] [--enviar <texto>] [--demo <nombre>] [--copiar-al-seleccionar] [--tema <id>]`.

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Args {
    /// Distro de WSL (por defecto la predeterminada).
    pub distro: Option<String>,
    /// `dakd` en WSL: nombre (se resuelve en el PATH del login shell) o ruta absoluta.
    pub dakd: String,
    /// Escribe `%TEMP%\dak-latencia.csv` con la latencia de cada tecla.
    pub medir: bool,
    /// Prueba: texto que se envía al panel cuando está abierto (`\n` = Enter, `\\` = barra; ver `desescapar`).
    pub enviar: Option<String>,
    /// Prueba: guion de atajos que la ventana ejecuta sola (ver `pestanas::guion_demo`).
    pub demo: Option<String>,
    /// Copia al portapapeles al soltar el ratón tras seleccionar (por defecto no; Ctrl+Shift+C siempre copia).
    pub copiar_al_seleccionar: bool,
    /// Arranca con este tema (id del catálogo) en vez del recordado; no se guarda. Para pruebas y capturas.
    pub tema: Option<String>,
    /// Prueba: la ventana se muestra sin activarse ni tomar el foco (no roba las teclas de quien escribe).
    pub sin_foco: bool,
}

impl Args {
    pub fn de<I: IntoIterator<Item = String>>(it: I) -> Args {
        let mut a = Args { dakd: "dakd".to_string(), ..Args::default() };
        let mut it = it.into_iter();
        while let Some(x) = it.next() {
            match x.as_str() {
                "--distro" => a.distro = it.next(),
                "--dakd" => {
                    if let Some(d) = it.next() {
                        a.dakd = d;
                    }
                }
                "--medir" => a.medir = true,
                "--enviar" => a.enviar = it.next(),
                "--demo" => a.demo = it.next(),
                "--copiar-al-seleccionar" => a.copiar_al_seleccionar = true,
                "--tema" => a.tema = it.next(),
                "--sin-foco" => a.sin_foco = true,
                _ => {}
            }
        }
        a
    }
}

/// Texto de `--enviar` como bytes para el panel: `\n` = Enter (CR) y `\\` = una barra.
/// Cualquier otra barra se conserva tal cual.
pub fn desescapar(texto: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(texto.len());
    let mut it = texto.chars().peekable();
    while let Some(c) = it.next() {
        let mut buf = [0u8; 4];
        match (c, it.peek()) {
            ('\\', Some('n')) => {
                it.next();
                out.push(b'\r');
            }
            ('\\', Some('\\')) => {
                it.next();
                out.push(b'\\');
            }
            _ => out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Args {
        Args::de(v.iter().map(|s| s.to_string()))
    }

    #[test]
    fn tema_opcional_para_arrancar_con_uno_concreto() {
        assert_eq!(a(&[]).tema, None);
        assert_eq!(a(&["--tema", "nord"]).tema.as_deref(), Some("nord"));
        assert_eq!(a(&["--tema"]).tema, None);
    }

    #[test]
    fn sin_foco_es_opcional_y_apagado_por_defecto() {
        assert!(!a(&[]).sin_foco);
        assert!(a(&["--sin-foco"]).sin_foco);
    }

    #[test]
    fn copiar_al_seleccionar_es_opcional_y_apagado_por_defecto() {
        assert!(!a(&[]).copiar_al_seleccionar);
        assert!(a(&["--copiar-al-seleccionar"]).copiar_al_seleccionar);
    }

    #[test]
    fn por_defecto_dakd_del_path_y_distro_predeterminada() {
        let x = a(&[]);
        assert_eq!(x.dakd, "dakd");
        assert_eq!((x.distro, x.medir, x.enviar, x.demo), (None, false, None, None));
    }

    #[test]
    fn reconoce_todas_las_opciones() {
        let x = a(&["--distro", "Debian", "--dakd", "/ruta/dakd", "--medir", "--enviar", "ls\\n", "--demo", "ocho"]);
        assert_eq!(x.distro.as_deref(), Some("Debian"));
        assert_eq!(x.dakd, "/ruta/dakd");
        assert!(x.medir);
        assert_eq!(x.enviar.as_deref(), Some("ls\\n"));
        assert_eq!(x.demo.as_deref(), Some("ocho"));
    }

    #[test]
    fn ignora_opciones_desconocidas_y_valores_que_faltan() {
        let x = a(&["--raro", "--distro"]);
        assert_eq!((x.distro, x.dakd.as_str()), (None, "dakd"));
    }

    #[test]
    fn desescapar_enter_y_barra_literal() {
        assert_eq!(desescapar("ls\\n"), b"ls\r");
        // Para que el shell reciba un `\n` literal (p. ej. dentro de printf) se escribe `\\n`.
        assert_eq!(desescapar("printf 'h%sla\\\\n' o\\n"), b"printf 'h%sla\\n' o\r");
        assert_eq!(desescapar("a\\tb"), b"a\\tb");
        assert_eq!(desescapar("sin escapes"), b"sin escapes");
    }
}

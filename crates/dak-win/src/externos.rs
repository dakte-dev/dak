//! Lo que la ventana abre fuera de sí misma: enlaces en el navegador y carpetas en el Explorador.
//!
//! Aquí solo se VALIDA y se normaliza; abrir lo hace GPUI (`cx.open_url` y `cx.open_with_system`, que
//! acaban en `ShellExecuteW` con un único argumento). Nunca se construye una línea de órdenes: ni la
//! del programa del Explorador (que parte la suya por comas y admite opciones), ni intérprete alguno.

use std::path::{Path, PathBuf};

/// Largo máximo de una ruta que se abre.
const MAX_RUTA: usize = 1024;

/// La URL normalizada que se abriría, si la regla estricta (`enlaces::evaluar`) la admite. Es exactamente
/// la cadena que enseña la tarjeta del enlace.
pub fn url_para_navegador(url: &str) -> Option<String> {
    crate::enlaces::validar_url(url).map(|u| u.url)
}

/// La ruta si es una ruta de Windows aceptable: `X:\...` o `\\servidor\...`, sin controles ni caracteres de
/// formato y de tamaño razonable. Una ruta que empieza por `/` o `-` no es de Windows.
pub fn ruta_para_explorador(ruta: &str) -> Option<String> {
    if ruta.chars().count() > MAX_RUTA || ruta.chars().any(|c| c.is_control() || matches!(c as u32, 0x200B..=0x200F | 0x202A..=0x202E | 0x2066..=0x2069 | 0xFEFF)) {
        return None;
    }
    let mut c = ruta.chars();
    let con_unidad = matches!((c.next(), c.next(), c.next()), (Some(l), Some(':'), Some('\\')) if l.is_ascii_alphabetic());
    let unc = ruta.strip_prefix("\\\\").is_some_and(|r| !r.is_empty());
    (con_unidad || unc).then(|| ruta.to_string())
}

/// La carpeta lista para abrir con el sistema: ruta de Windows válida y que ES un directorio justo ahora.
/// `es_dir` se inyecta para poder probarlo.
pub fn carpeta_para_abrir(ruta: &str, es_dir: impl Fn(&Path) -> bool) -> Result<PathBuf, String> {
    let r = ruta_para_explorador(ruta).ok_or("ruta no v\u{e1}lida")?;
    let p = PathBuf::from(r);
    if es_dir(&p) {
        Ok(p)
    } else {
        Err("la carpeta ya no existe".to_string())
    }
}

/// Verbo de `ShellExecuteW` para abrir una carpeta: `explore` abre el Explorador sin depender de la acción
/// por defecto registrada (que con `open` podría ser otra).
pub const VERBO_CARPETA: &str = "explore";

/// Abre la carpeta en el Explorador con `ShellExecuteW` (verbo `explore`), con la ruta como un único valor:
/// sin línea de órdenes ni intérprete.
#[cfg(windows)]
pub fn abrir_carpeta(p: &Path) -> Result<(), String> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let ruta = HSTRING::from(p.as_os_str());
    let verbo = HSTRING::from(VERBO_CARPETA);
    // SAFETY: las cadenas viven hasta que vuelve la llamada y terminan en nulo (HSTRING).
    let r = unsafe { ShellExecuteW(None, &verbo, &ruta, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    if r.0 as isize > 32 {
        Ok(())
    } else {
        Err("no se pudo abrir la carpeta".to_string())
    }
}

/// ¿Es un directorio? (la comprobación real, justo antes de abrir)
pub fn es_directorio(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solo_rutas_de_windows_bien_formadas() {
        assert_eq!(ruta_para_explorador("C:\\Users\\x\\proyecto").as_deref(), Some("C:\\Users\\x\\proyecto"));
        assert_eq!(ruta_para_explorador("\\\\wsl.localhost\\Ubuntu\\home\\x").as_deref(), Some("\\\\wsl.localhost\\Ubuntu\\home\\x"));
        assert_eq!(ruta_para_explorador("d:\\a b\\c, d").as_deref(), Some("d:\\a b\\c, d"), "con espacios y comas esta bien: nunca pasa por una linea de ordenes");
        for mala in ["", "/home/x", "relativa\\x", "-C:\\x", "/select,C:\\x", "C:\\a\nb", "C:\\a\u{7}b", "C:\\x\0", "http://example.com", "C:", "\\\\", "C:\\a\u{202e}b", "C:\\a\u{200b}"] {
            assert_eq!(ruta_para_explorador(mala), None, "{mala:?}");
        }
        assert_eq!(ruta_para_explorador(&format!("C:\\{}", "a".repeat(2000))), None);
    }

    #[test]
    fn las_carpetas_se_abren_con_el_verbo_explore() {
        // `open` sobre una carpeta puede ejecutar la accion por defecto que haya registrada para ella;
        // `explore` abre siempre el Explorador.
        assert_eq!(VERBO_CARPETA, "explore");
    }

    #[test]
    fn la_carpeta_se_comprueba_como_directorio_justo_antes_de_abrir() {
        assert_eq!(carpeta_para_abrir("C:\\x\\y", |_| true).unwrap(), PathBuf::from("C:\\x\\y"));
        assert!(carpeta_para_abrir("C:\\x\\y", |_| false).unwrap_err().contains("ya no existe"));
        assert!(carpeta_para_abrir("/etc", |_| true).is_err(), "una ruta que no es de Windows nunca llega a comprobarse");
        // Con comas o caracteres raros sigue siendo un solo valor, el mismo que se abrio.
        let p = carpeta_para_abrir("C:\\a,b\\/root,c", |_| true).unwrap();
        assert_eq!(p, PathBuf::from("C:\\a,b\\/root,c"));
        // De verdad: un directorio sale, un archivo y lo que no existe, no.
        assert!(es_directorio(&std::env::temp_dir()));
        assert!(!es_directorio(Path::new("/no/existe/de/verdad")));
    }

    #[test]
    fn la_url_que_se_abre_es_la_normalizada_y_estricta() {
        assert_eq!(url_para_navegador("https://example.com/a?b=1&c=2#x").as_deref(), Some("https://example.com/a?b=1&c=2#x"));
        assert_eq!(url_para_navegador("HTTP://EXAMPLE.COM").as_deref(), Some("http://example.com"));
        assert_eq!(url_para_navegador("http://[::1]:8080/x").as_deref(), Some("http://[::1]:8080/x"));
        for mala in [
            "", "ftp://a.com", "file:///C:/Windows/System32/calc.exe", "javascript:alert(1)", "calc.exe", "C:\\Windows\\x.exe",
            "https://a.com/ b", "https://a.com/\n", "https://a.com/\u{7}", "https://", "http://%", "-https://a.com", "/select,C:\\x",
            "https://evil.com\\@google.com/", "https://a.com/,/root,C:\\x", "http://a@b", "https://%65vil.com/", "https://a.com\u{202e}/",
            "https://exämple.com/",
        ] {
            assert_eq!(url_para_navegador(mala), None, "{mala:?}");
        }
        assert_eq!(url_para_navegador(&format!("https://a.com/{}", "x".repeat(2100))), None);
    }

    #[test]
    fn el_modulo_nunca_construye_una_linea_de_ordenes() {
        // Ni explorer.exe ni cmd ni `Command`: abrir lo hace GPUI con ShellExecuteW y un solo argumento.
        let fuente = include_str!("externos.rs");
        let (antes, _) = fuente.split_once("#[cfg(test)]").unwrap();
        for prohibido in [["Com", "mand"].concat(), ["explorer", ".exe"].concat(), ["cmd", " /c"].concat(), ["spa", "wn("].concat()] {
            assert!(!antes.contains(&prohibido), "no debe aparecer {prohibido}");
        }
    }
}

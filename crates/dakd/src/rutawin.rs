//! `PedirRutaWin`: la ruta de Windows de la carpeta de un proyecto o de un panel (menú «Abrir carpeta en el
//! Explorador»).
//!
//! La ventana nunca manda una ruta: manda un proyecto o un panel, y dakd toma la ruta que ÉL conoce
//! (workspace del espacio o cwd del panel), comprueba que es una carpeta de verdad y la traduce con
//! `wslpath -w`, sin shell y con tiempo límite. La respuesta es lo que sale de `wslpath`, validado.

use std::path::{Path, PathBuf};
use std::time::Duration;

use dak_proto::Estado;
use dak_trama::{PedidoRutaWin, RespuestaRutaWin};

use crate::comando;

/// Largo máximo de una ruta (de WSL o de Windows) aceptada.
pub const MAX_RUTA: usize = 1024;
const LIMITE_COMANDO: Duration = Duration::from_secs(3);

/// `~` y `~/ruta` con `home`; cualquier otra ruta, igual.
fn expandir_tilde(ruta: &str, home: &str) -> String {
    match ruta.strip_prefix('~') {
        Some("") => home.to_string(),
        Some(resto) if resto.starts_with('/') => format!("{}{resto}", home.trim_end_matches('/')),
        _ => ruta.to_string(),
    }
}

/// La ruta de WSL que dakd conoce para el pedido (workspace del proyecto o cwd del panel). Nunca sale del
/// pedido: este solo trae un slug o un número de panel.
pub fn ruta_conocida(estado: &Estado, p: &PedidoRutaWin, home: &str) -> Result<String, String> {
    if let Some(slug) = &p.slug {
        let e = estado.espacios.iter().find(|e| &e.slug == slug).ok_or("proyecto desconocido")?;
        let ws = e.workspace.as_deref().filter(|w| !w.trim().is_empty()).ok_or("el proyecto no tiene carpeta conocida")?;
        return Ok(expandir_tilde(ws, home));
    }
    if let Some(id) = p.panel {
        let x = estado.paneles.iter().find(|x| x.panel == id).ok_or("panel desconocido")?;
        if x.cwd.trim().is_empty() {
            return Err("el panel no tiene carpeta conocida".to_string());
        }
        return Ok(expandir_tilde(&x.cwd, home));
    }
    Err("hace falta un proyecto o un panel".to_string())
}

/// Comprueba que es una ruta absoluta, sin controles, de tamaño razonable y que existe como carpeta.
pub fn validar_carpeta(ruta: &str) -> Result<PathBuf, String> {
    if ruta.is_empty() || ruta.chars().count() > MAX_RUTA || ruta.chars().any(char::is_control) {
        return Err("ruta no v\u{e1}lida".to_string());
    }
    let p = PathBuf::from(ruta);
    if !p.is_absolute() {
        return Err("la ruta no es absoluta".to_string());
    }
    if !p.is_dir() {
        return Err("la carpeta no existe".to_string());
    }
    Ok(p)
}

/// Valida lo que imprimió `wslpath -w`: una sola línea, sin controles, con forma de ruta de Windows
/// (`C:\...` o `\\servidor\...`).
pub fn validar_salida(salida: &[u8]) -> Result<String, String> {
    let t = std::str::from_utf8(salida).map_err(|_| "wslpath no devolvi\u{f3} texto".to_string())?;
    let t = t.strip_suffix('\n').unwrap_or(t);
    let t = t.strip_suffix('\r').unwrap_or(t);
    if t.is_empty() || t.chars().count() > MAX_RUTA || t.chars().any(char::is_control) {
        return Err("wslpath devolvi\u{f3} una ruta no v\u{e1}lida".to_string());
    }
    let mut c = t.chars();
    let con_unidad = matches!((c.next(), c.next(), c.next()), (Some(l), Some(':'), Some('\\')) if l.is_ascii_alphabetic());
    if !(con_unidad || t.starts_with("\\\\")) {
        return Err("wslpath no devolvi\u{f3} una ruta de Windows".to_string());
    }
    Ok(t.to_string())
}

/// Traduce con `prog -w <ruta>` (`wslpath`); la ruta va como argumento, nunca por un shell.
pub fn traducir(prog: &str, ruta: &Path) -> Result<String, String> {
    let argv = vec![prog.to_string(), "-w".to_string(), ruta.to_string_lossy().to_string()];
    let salida = comando::correr_con_tope(&argv, LIMITE_COMANDO, 8 * MAX_RUTA)?;
    validar_salida(&salida)
}

/// Atiende el pedido entero. Todo problema va en `error`, en español.
pub fn resolver(estado: &Estado, p: &PedidoRutaWin, home: &str, prog: &str) -> RespuestaRutaWin {
    let r = ruta_conocida(estado, p, home).and_then(|r| validar_carpeta(&r)).and_then(|d| traducir(prog, &d));
    match r {
        Ok(ruta) => RespuestaRutaWin { solicitud: p.solicitud, ruta: Some(ruta), error: None },
        Err(e) => RespuestaRutaWin { solicitud: p.solicitud, ruta: None, error: Some(e) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn estado() -> Estado {
        serde_json::from_str(
            r#"{"version":1,"espacios":[
                {"slug":"aurora","nombre":"Aurora","workspace":"/tmp"},
                {"slug":"sinws","nombre":"Sin"},
                {"slug":"rota","nombre":"Rota","workspace":"/no/existe/de/verdad"},
                {"slug":"rel","nombre":"Rel","workspace":"relativa/x"}],
               "paneles":[
                {"panel":3,"agente":"consola","cwd":"/tmp"},
                {"panel":4,"agente":"consola","cwd":"~"},
                {"panel":5,"agente":"consola","cwd":""}]}"#,
        )
        .unwrap()
    }

    fn pedido(slug: Option<&str>, panel: Option<u32>) -> PedidoRutaWin {
        PedidoRutaWin { solicitud: 1, slug: slug.map(String::from), panel }
    }

    /// Un `wslpath` de mentira: imprime una ruta fija de Windows.
    fn falso(cuerpo: &str) -> (PathBuf, String) {
        let dir = std::env::temp_dir().join(format!("dak-rutawin-{}-{}", std::process::id(), cuerpo.len()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("wslpath");
        std::fs::write(&exe, format!("#!/bin/sh\n{cuerpo}\n")).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        (dir.clone(), exe.to_string_lossy().to_string())
    }

    #[test]
    fn tilde_con_home() {
        assert_eq!(expandir_tilde("~", "/home/x"), "/home/x");
        assert_eq!(expandir_tilde("~/a/b", "/home/x"), "/home/x/a/b");
        assert_eq!(expandir_tilde("/tmp/a", "/home/x"), "/tmp/a");
        assert_eq!(expandir_tilde("~otro/a", "/home/x"), "~otro/a", "solo ~ y ~/");
    }

    #[test]
    fn la_ruta_sale_del_estado_de_dakd_nunca_del_pedido() {
        let e = estado();
        assert_eq!(ruta_conocida(&e, &pedido(Some("aurora"), None), "/h").unwrap(), "/tmp");
        assert_eq!(ruta_conocida(&e, &pedido(None, Some(3)), "/h").unwrap(), "/tmp");
        assert_eq!(ruta_conocida(&e, &pedido(None, Some(4)), "/home/x").unwrap(), "/home/x");
        assert!(ruta_conocida(&e, &pedido(Some("nadie"), None), "/h").unwrap_err().contains("desconocido"));
        assert!(ruta_conocida(&e, &pedido(Some("sinws"), None), "/h").unwrap_err().contains("carpeta"));
        assert!(ruta_conocida(&e, &pedido(None, Some(99)), "/h").unwrap_err().contains("panel"));
        assert!(ruta_conocida(&e, &pedido(None, Some(5)), "/h").is_err(), "cwd vacio");
        assert!(ruta_conocida(&e, &pedido(None, None), "/h").is_err(), "sin proyecto ni panel no hay nada que traducir");
    }

    #[test]
    fn validar_carpeta_exige_absoluta_existente_y_limpia() {
        assert_eq!(validar_carpeta("/tmp").unwrap(), PathBuf::from("/tmp"));
        assert!(validar_carpeta("relativa").is_err());
        assert!(validar_carpeta("/no/existe/de/verdad").is_err());
        assert!(validar_carpeta("/etc/passwd").is_err(), "un archivo no es una carpeta");
        assert!(validar_carpeta("/tmp\n/etc").is_err());
        assert!(validar_carpeta("/tmp/\u{7}x").is_err());
        assert!(validar_carpeta(&format!("/{}", "a".repeat(2000))).is_err());
        assert!(validar_carpeta("").is_err());
    }

    #[test]
    fn validar_salida_acepta_rutas_de_windows_y_rechaza_el_resto() {
        assert_eq!(validar_salida(b"C:\\Users\\x\\proyecto\n").unwrap(), "C:\\Users\\x\\proyecto");
        assert_eq!(validar_salida(b"\\\\wsl.localhost\\Ubuntu\\home\\x\r\n").unwrap(), "\\\\wsl.localhost\\Ubuntu\\home\\x");
        assert!(validar_salida(b"").is_err());
        assert!(validar_salida(b"\n").is_err());
        assert!(validar_salida(b"/home/x\n").is_err(), "no es una ruta de Windows");
        assert!(validar_salida(b"C:\\a\nC:\\b\n").is_err(), "una sola linea");
        assert!(validar_salida(b"C:\\a\x07b\n").is_err());
        assert!(validar_salida(&[b'C', b':', b'\\', 0xff, 0xfe]).is_err(), "no es UTF-8");
        let mut largo = b"C:\\".to_vec();
        largo.extend(std::iter::repeat(b'a').take(2000));
        assert!(validar_salida(&largo).is_err());
        assert!(validar_salida(b"-C:\\x\n").is_err(), "no puede empezar como una opcion");
    }

    #[test]
    fn traducir_pasa_la_ruta_como_argumento_sin_shell() {
        let (dir, exe) = falso(r#"printf 'C:\\fake\\%s\n' "$2""#);
        // `wslpath -w <ruta>`: $1 = -w, $2 = la ruta tal cual (con espacios y `;`, sin interpretarse).
        let r = traducir(&exe, Path::new("/tmp")).unwrap();
        assert_eq!(r, "C:\\fake\\/tmp");
        let (_, exe2) = falso("exit 3");
        assert!(traducir(&exe2, Path::new("/tmp")).is_err());
        assert!(traducir("no-existe-wslpath", Path::new("/tmp")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolver_de_punta_a_punta() {
        let (dir, exe) = falso(r#"printf 'C:\\ws\\%s\n' "$2""#);
        let e = estado();
        let r = resolver(&e, &pedido(Some("aurora"), None), "/h", &exe);
        assert_eq!((r.solicitud, r.ruta.as_deref(), r.error), (1, Some("C:\\ws\\/tmp"), None));
        let r = resolver(&e, &pedido(Some("rota"), None), "/h", &exe);
        assert!(r.ruta.is_none() && r.error.is_some(), "una carpeta que no existe no se traduce");
        let r = resolver(&e, &pedido(Some("rel"), None), "/h", &exe);
        assert!(r.ruta.is_none() && r.error.is_some(), "una ruta relativa no se traduce");
        let r = resolver(&e, &pedido(Some("nadie"), None), "/h", &exe);
        assert!(r.error.unwrap().contains("desconocido"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

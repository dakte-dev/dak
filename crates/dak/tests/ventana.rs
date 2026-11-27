use dak::ventana::{hay_ventana, ruta_exe, usuario_de_cmd};
use std::path::PathBuf;

#[test]
fn usuario_de_cmd_toma_la_ultima_linea() {
    assert_eq!(usuario_de_cmd("usuario_prueba\r\n").as_deref(), Some("usuario_prueba"));
    // cmd.exe avisa de rutas UNC antes del eco.
    let t = "'\\\\wsl.localhost\\Debian\\home'\r\nCMD.EXE se inició con esta ruta como carpeta actual.\r\nSe usará la carpeta de Windows.\r\nusuario_prueba\r\n";
    assert_eq!(usuario_de_cmd(t).as_deref(), Some("usuario_prueba"));
    assert_eq!(usuario_de_cmd("").as_deref(), None);
    // Sin expandir (%USERNAME% tal cual) no es un usuario.
    assert_eq!(usuario_de_cmd("%USERNAME%\r\n").as_deref(), None);
}

#[test]
fn ruta_del_exe_por_configuracion_o_por_usuario() {
    assert_eq!(ruta_exe(Some("/mnt/c/x/dak-win.exe"), None), Some(PathBuf::from("/mnt/c/x/dak-win.exe")));
    assert_eq!(
        ruta_exe(None, Some("usuario_prueba")),
        Some(PathBuf::from("/mnt/c/Users/usuario_prueba/AppData/Local/Dak/dak-win.exe"))
    );
    // La configuración manda sobre el usuario.
    assert_eq!(ruta_exe(Some("/a/b.exe"), Some("usuario_prueba")), Some(PathBuf::from("/a/b.exe")));
    assert_eq!(ruta_exe(None, None), None);
}

#[test]
fn salud_dice_si_hay_ventana() {
    assert!(hay_ventana(br#"{"version":"0.1.0","pid":1,"ventana":true}"#));
    assert!(!hay_ventana(br#"{"version":"0.1.0","pid":1,"ventana":false}"#));
    // Un dakd antiguo no informa el campo: se toma como sin ventana.
    assert!(!hay_ventana(br#"{"version":"0.1.0","pid":1}"#));
    assert!(!hay_ventana(b"no es json"));
}

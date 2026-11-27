//! dak-win: la ventana de Dak para Windows (GPUI + alacritty_terminal).
//!
//! Lanza `wsl.exe -e dakd puente`, habla el protocolo de `dak-trama` y dibuja un panel de terminal.
//! Subsistema GUI sin consola; los errores van a `%TEMP%\dak-win.log`. Fuera de Windows solo
//! compilan los módulos puros (para que `cargo test --workspace` funcione en WSL).
#![cfg_attr(not(any(test, debug_assertions)), windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code))]

mod args;
mod bloques;
mod busqueda;
mod cierre;
mod celda;
mod codigo;
mod conexion;
mod disposicion;
mod enlaces;
mod estado_ventana;
mod externos;
mod flujo;
mod iconos;
mod proyectos;
mod lista_esperas;
mod markdown;
mod menu;
mod medir;
mod panel_espacio;
mod perfil;
mod pestanas;
mod previa;
mod renombrar;
mod retomar;
mod ritmo;
mod rutas;
mod saneado;
mod selector_temas;
mod rutas_vivas;
mod seleccion;
mod sesion;
mod teclas;
mod tema;
mod visor;
mod vista_modelo;
mod vocab;

#[cfg(windows)]
mod activos;
#[cfg(windows)]
mod ficha;
#[cfg(windows)]
mod franja;
#[cfg(windows)]
mod lateral;
#[cfg(windows)]
mod medido;
#[cfg(windows)]
mod menu_vista;
#[cfg(windows)]
mod panel;
#[cfg(windows)]
mod rejilla;
#[cfg(windows)]
mod sistema;
#[cfg(windows)]
mod ventana;

#[cfg(windows)]
fn main() {
    ventana::main();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("dak-win solo funciona en Windows");
    std::process::exit(1);
}

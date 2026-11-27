//! Las fuentes JetBrains Mono se incluyen en el binario con `include_bytes!`: si cambian, se recompila.
//! En Windows se incrusta además el icono (`icono/dak.ico`) como recurso del exe.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=fuentes");
    println!("cargo:rerun-if-changed=recursos");
    println!("cargo:rerun-if-changed=icono");
    println!("cargo:rerun-if-changed=icono.rc");
    #[cfg(windows)]
    embed_resource::compile("icono.rc", embed_resource::NONE).manifest_optional().unwrap();
}

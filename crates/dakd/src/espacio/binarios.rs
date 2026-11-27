//! Resolución SEGURA de los programas con los que se limpia: ruta absoluta verificada, nunca por `PATH` ni por proxys.
//!
//! - `cargo`: el binario real de la toolchain (`~/.rustup/toolchains/<t>/bin/cargo`), no el proxy de `~/.cargo/bin` (que
//!   obedece a `rust-toolchain.toml` y a `RUSTUP_*`).
//! - `npm`: el del sistema, o el de `nvm` con la versión elegida por orden NUMÉRICO (v24 > v9). Se ejecuta como
//!   `node <npm-cli.js>`, con rutas absolutas, para no depender del `PATH` ni de un `#!/usr/bin/env node`.
//! - `uv` y `pip`: rutas fijas conocidas.
//!
//! Cada binario debe ser un archivo regular (tras resolver enlaces), propiedad del usuario o de root, no escribible por
//! otros (ni su carpeta), y no estar bajo `/mnt/` (unidades de Windows). Si algo no cumple, ese limpiador no se ofrece.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::medicion::Herr;

/// Un programa resuelto: su ruta, los argumentos que van antes de los de la orden (p. ej. el `npm-cli.js` de `node`)
/// y, para cargo, el `rustc` de la misma toolchain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resuelto {
    pub exe: PathBuf,
    pub previos: Vec<String>,
    pub rustc: Option<PathBuf>,
}

#[derive(Debug, Clone)]
enum Modo {
    /// Rutas del sistema y de las herramientas del usuario (`~/.rustup`, `~/.nvm`, `~/.local/bin`).
    Sistema { home: PathBuf },
    /// Solo estas carpetas, por nombre de programa (pruebas).
    Dirs(Vec<PathBuf>),
}

#[derive(Debug, Clone)]
pub struct Binarios {
    modo: Modo,
}

/// ¿Está bajo `/mnt/` (drvfs: archivos de Windows, escribibles por cualquiera de allí)?
pub fn bajo_mnt(p: &Path) -> bool {
    p.starts_with("/mnt")
}

fn euid() -> u32 {
    // SAFETY: llamada sin argumentos ni efectos.
    unsafe { libc::geteuid() }
}

/// ¿Está `p` en un sistema de archivos que no es nativo de Linux (9p/drvfs de WSL, FUSE, CIFS/SMB, NFS)? Allí los permisos y
/// los dueños no significan lo que parecen y otro lado (Windows, la red) puede cambiar el archivo.
pub fn fs_no_nativo(p: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else { return false };
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` es una cadena C válida y `s` un búfer del tamaño que espera la llamada.
    if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 {
        return false;
    }
    const NO_NATIVOS: [u32; 7] = [
        0x0102_1997, // 9p (drvfs de WSL2)
        0x6573_5546, // FUSE
        0xFF53_4D42, // CIFS
        0xFE53_4D42, // SMB2
        0x517B,      // SMB
        0x6969,      // NFS
        0x7461_636F, // OCFS2 / sistemas de clúster
    ];
    NO_NATIVOS.contains(&(s.f_type as u32))
}

/// Lo que no se acepta nunca como sitio de un binario: bajo `/mnt/` o en un sistema de archivos no nativo.
pub fn ruta_prohibida(p: &Path) -> bool {
    bajo_mnt(p) || fs_no_nativo(p)
}

/// `p` resuelto y verificado, o `None`. `ejecutable`: exige además algún bit de ejecución.
pub fn archivo_seguro(p: &Path, ejecutable: bool) -> Option<PathBuf> {
    archivo_seguro_con(p, ejecutable, &ruta_prohibida)
}

/// Como `archivo_seguro` con el criterio de «ruta prohibida» inyectable (las pruebas simulan un montaje de Windows).
/// Además del archivo, se comprueban TODOS sus ancestros: de tu usuario o de root, y no escribibles por otros (un ancestro
/// con el bit «sticky», como `/tmp`, vale: otros no pueden renombrar ni borrar lo ajeno; la carpeta inmediata, no).
pub fn archivo_seguro_con(p: &Path, ejecutable: bool, prohibida: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    if !p.is_absolute() || prohibida(p) {
        return None;
    }
    let canon = fs::canonicalize(p).ok()?;
    if prohibida(&canon) {
        return None;
    }
    // Un enlace solo vale si apunta dentro de su propia carpeta o de otra del mismo árbol de la toolchain/instalación:
    // aquí, mientras no salga a otra carpeta madre distinta.
    if fs::symlink_metadata(p).ok()?.file_type().is_symlink() {
        let madre = fs::canonicalize(p.parent()?).ok()?;
        if canon.parent() != Some(madre.as_path()) {
            return None;
        }
    }
    let m = fs::metadata(&canon).ok()?;
    let propio = |uid: u32| uid == euid() || uid == 0;
    if !m.is_file() || !propio(m.uid()) || m.mode() & 0o022 != 0 || (ejecutable && m.mode() & 0o111 == 0) {
        return None;
    }
    for (i, a) in canon.ancestors().skip(1).enumerate() {
        if prohibida(a) {
            return None;
        }
        let d = fs::metadata(a).ok()?;
        let escribible_por_otros = d.mode() & 0o022 != 0;
        let sticky = d.mode() & 0o1000 != 0;
        if !propio(d.uid()) || (escribible_por_otros && (i == 0 || !sticky)) {
            return None;
        }
    }
    Some(canon)
}

/// `v24.12.0` → `(24, 12, 0)`. Orden numérico: v24 > v10 > v9 (el de texto diría lo contrario).
fn version_numerica(nombre: &str) -> Option<(u64, u64, u64)> {
    let mut it = nombre.strip_prefix('v')?.split('.');
    let n = |s: Option<&str>| s.and_then(|x| x.parse::<u64>().ok());
    let r = (n(it.next())?, n(it.next())?, n(it.next())?);
    it.next().is_none().then_some(r)
}

/// El nombre de toolchain por defecto de rustup: `default_toolchain` de su `settings.toml` o, si no, la `stable-*` única.
fn toolchain(rustup_home: &Path) -> Option<String> {
    let valido = |t: &str| !t.is_empty() && !t.contains('/') && !t.starts_with('.') && fs::symlink_metadata(rustup_home.join("toolchains").join(t)).is_ok_and(|m| m.is_dir());
    if let Ok(s) = fs::read_to_string(rustup_home.join("settings.toml")) {
        let t = s.lines().find_map(|l| l.trim().strip_prefix("default_toolchain")?.trim().strip_prefix('=').map(|v| v.trim().trim_matches('"').to_string()));
        if let Some(t) = t.filter(|t| valido(t)) {
            return Some(t);
        }
    }
    let mut stables: Vec<String> = fs::read_dir(rustup_home.join("toolchains")).ok()?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("stable-") && valido(n)).collect();
    stables.sort();
    (stables.len() == 1).then(|| stables.remove(0))
}

impl Binarios {
    pub fn del_entorno(home: &Path) -> Binarios {
        // Gancho de pruebas (solo compilaciones de depuración): un demonio de prueba usa SOLO esta carpeta.
        if cfg!(debug_assertions) {
            if let Some(d) = std::env::var_os("DAKD_PRUEBA_BINARIOS").filter(|d| !d.is_empty()) {
                return Binarios { modo: Modo::Dirs(vec![PathBuf::from(d)]) };
            }
        }
        Binarios { modo: Modo::Sistema { home: home.to_path_buf() } }
    }

    pub fn con_dirs(dirs: Vec<PathBuf>) -> Binarios {
        Binarios { modo: Modo::Dirs(dirs) }
    }

    /// Nada resuelto (ningún limpiador se ofrece).
    pub fn ninguno() -> Binarios {
        Binarios { modo: Modo::Dirs(vec![]) }
    }

    /// El programa de `h`, verificado, o `None` si no se puede resolver con seguridad.
    pub fn resolver(&self, h: Herr) -> Option<Resuelto> {
        match &self.modo {
            Modo::Dirs(dirs) => {
                let buscar = |nombre: &str| dirs.iter().find_map(|d| archivo_seguro(&d.join(nombre), true));
                let exe = buscar(h.programa())?;
                Some(Resuelto { exe, previos: vec![], rustc: (h == Herr::Cargo).then(|| buscar("rustc")).flatten() })
            }
            Modo::Sistema { home } => match h {
                Herr::Cargo => {
                    let rh = home.join(".rustup");
                    let bin = rh.join("toolchains").join(toolchain(&rh)?).join("bin");
                    Some(Resuelto { exe: archivo_seguro(&bin.join("cargo"), true)?, previos: vec![], rustc: Some(archivo_seguro(&bin.join("rustc"), true)?) })
                }
                Herr::Uv => [home.join(".local/bin/uv"), "/usr/local/bin/uv".into(), "/usr/bin/uv".into()].iter().find_map(|p| archivo_seguro(p, true)).map(|exe| Resuelto { exe, previos: vec![], rustc: None }),
                Herr::Pip => ["/usr/bin/pip", "/usr/bin/pip3", "/usr/local/bin/pip", "/usr/local/bin/pip3"].iter().find_map(|p| archivo_seguro(Path::new(p), true)).map(|exe| Resuelto { exe, previos: vec![], rustc: None }),
                Herr::Npm => {
                    if let Some(exe) = ["/usr/bin/npm", "/usr/local/bin/npm"].iter().find_map(|p| archivo_seguro(Path::new(p), true)) {
                        return Some(Resuelto { exe, previos: vec![], rustc: None });
                    }
                    // nvm: la versión más alta por NÚMEROS; si esa no se puede verificar, no se prueba otra (ante la duda, nada).
                    let raiz = home.join(".nvm/versions/node");
                    let mejor = fs::read_dir(&raiz).ok()?.flatten().filter_map(|e| Some((version_numerica(&e.file_name().to_string_lossy())?, e.path()))).max_by_key(|(v, _)| *v)?.1;
                    let node = archivo_seguro(&mejor.join("bin/node"), true)?;
                    let js = archivo_seguro(&mejor.join("lib/node_modules/npm/bin/npm-cli.js"), false)?;
                    Some(Resuelto { exe: node, previos: vec![js.to_string_lossy().into_owned()], rustc: None })
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use crate::espacio::prueba::Dir;

    fn dir_unico() -> Dir {
        Dir::nueva("bin")
    }

    fn archivo(p: &Path, modo: u32) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(p, fs::Permissions::from_mode(modo)).unwrap();
    }

    #[test]
    fn las_versiones_de_nvm_se_ordenan_por_numero_y_no_por_texto() {
        assert!(version_numerica("v24.12.0") > version_numerica("v9.11.2"), "24 > 9 aunque «v9» > «v2» como texto");
        assert!(version_numerica("v10.0.0") > version_numerica("v9.99.99"));
        assert_eq!(version_numerica("v24.12.0.1"), None);
        assert_eq!(version_numerica("latest"), None);
        let home = dir_unico();
        for v in ["v9.11.2", "v24.12.0", "v10.5.1"] {
            archivo(&home.join(format!(".nvm/versions/node/{v}/bin/node")), 0o755);
            archivo(&home.join(format!(".nvm/versions/node/{v}/lib/node_modules/npm/bin/npm-cli.js")), 0o644);
        }
        let r = Binarios { modo: Modo::Sistema { home: home.clone() } }.resolver(Herr::Npm);
        // (Si el sistema tiene `/usr/bin/npm`, gana el del sistema: la prueba solo comprueba nvm cuando no lo hay.)
        if !Path::new("/usr/bin/npm").exists() && !Path::new("/usr/local/bin/npm").exists() {
            let r = r.expect("npm de nvm");
            assert!(r.exe.ends_with("v24.12.0/bin/node"), "{:?}", r.exe);
            assert_eq!(r.previos.len(), 1);
            assert!(r.previos[0].ends_with("v24.12.0/lib/node_modules/npm/bin/npm-cli.js"));
        }
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn cargo_es_el_de_la_toolchain_y_no_el_proxy_de_cargo_bin() {
        let home = dir_unico();
        archivo(&home.join(".cargo/bin/cargo"), 0o755); // el proxy de rustup: NO se usa
        for t in ["nightly-x86_64-unknown-linux-gnu", "stable-x86_64-unknown-linux-gnu"] {
            archivo(&home.join(format!(".rustup/toolchains/{t}/bin/cargo")), 0o755);
            archivo(&home.join(format!(".rustup/toolchains/{t}/bin/rustc")), 0o755);
        }
        fs::write(home.join(".rustup/settings.toml"), "version = \"12\"\ndefault_toolchain = \"stable-x86_64-unknown-linux-gnu\"\n").unwrap();
        let b = Binarios { modo: Modo::Sistema { home: home.clone() } };
        let r = b.resolver(Herr::Cargo).expect("cargo de la toolchain");
        assert!(r.exe.ends_with("toolchains/stable-x86_64-unknown-linux-gnu/bin/cargo"), "{:?}", r.exe);
        assert!(r.rustc.as_ref().unwrap().ends_with("stable-x86_64-unknown-linux-gnu/bin/rustc"));
        assert!(!r.exe.starts_with(home.join(".cargo")));
        // Sin `settings.toml` y con dos toolchains `stable-*`, la duda gana: no se ofrece.
        let home2 = dir_unico();
        for t in ["stable-a", "stable-b"] {
            archivo(&home2.join(format!(".rustup/toolchains/{t}/bin/cargo")), 0o755);
            archivo(&home2.join(format!(".rustup/toolchains/{t}/bin/rustc")), 0o755);
        }
        assert!(Binarios { modo: Modo::Sistema { home: home2.clone() } }.resolver(Herr::Cargo).is_none());
        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&home2);
    }

    #[test]
    fn rechaza_lo_que_no_es_de_fiar() {
        let d = dir_unico();
        archivo(&d.join("bueno"), 0o755);
        assert!(archivo_seguro(&d.join("bueno"), true).is_some());
        archivo(&d.join("escribible_por_otros"), 0o757);
        assert!(archivo_seguro(&d.join("escribible_por_otros"), true).is_none());
        archivo(&d.join("escribible_por_el_grupo"), 0o775);
        assert!(archivo_seguro(&d.join("escribible_por_el_grupo"), true).is_none());
        archivo(&d.join("sin_ejecucion"), 0o644);
        assert!(archivo_seguro(&d.join("sin_ejecucion"), true).is_none());
        assert!(archivo_seguro(&d.join("sin_ejecucion"), false).is_some());
        assert!(archivo_seguro(Path::new("relativo"), true).is_none());
        assert!(archivo_seguro(&d.join("no_existe"), true).is_none());
        assert!(archivo_seguro(&d, true).is_none(), "una carpeta no es un binario");
        // Un enlace que sale a otra carpeta.
        let otra = dir_unico();
        archivo(&otra.join("ajeno"), 0o755);
        std::os::unix::fs::symlink(otra.join("ajeno"), d.join("enlace_fuera")).unwrap();
        assert!(archivo_seguro(&d.join("enlace_fuera"), true).is_none());
        // Uno que apunta dentro de su carpeta, sí.
        std::os::unix::fs::symlink("bueno", d.join("enlace_dentro")).unwrap();
        assert!(archivo_seguro(&d.join("enlace_dentro"), true).is_some());
        // Carpeta escribible por otros.
        let abierta = dir_unico();
        archivo(&abierta.join("x"), 0o755);
        fs::set_permissions(&abierta, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(archivo_seguro(&abierta.join("x"), true).is_none());
        // Unidades de Windows.
        assert!(bajo_mnt(Path::new("/mnt/c/Windows/cargo.exe")) && bajo_mnt(Path::new("/mnt")) && !bajo_mnt(Path::new("/mntx/y")));
        assert!(archivo_seguro(Path::new("/mnt/c/cargo"), true).is_none());
        for x in [&d, &otra, &abierta] {
            let _ = fs::remove_dir_all(x);
        }
    }

    #[test]
    fn por_carpetas_se_busca_por_nombre_de_programa() {
        let d = dir_unico();
        archivo(&d.join("uv"), 0o755);
        archivo(&d.join("cargo"), 0o755);
        let b = Binarios::con_dirs(vec![d.clone()]);
        assert_eq!(b.resolver(Herr::Uv).unwrap().exe, fs::canonicalize(d.join("uv")).unwrap());
        assert!(b.resolver(Herr::Cargo).unwrap().rustc.is_none());
        assert!(b.resolver(Herr::Pip).is_none());
        assert!(Binarios::ninguno().resolver(Herr::Uv).is_none());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn con_las_herramientas_reales_resuelve_rutas_absolutas_seguras() {
        // Depende de la máquina: solo comprueba lo que haya.
        let home = crate::cliente::home();
        let b = Binarios::del_entorno(&home);
        for h in [Herr::Cargo, Herr::Uv, Herr::Pip, Herr::Npm] {
            if let Some(r) = b.resolver(h) {
                assert!(r.exe.is_absolute() && !bajo_mnt(&r.exe) && !r.exe.starts_with(home.join(".cargo/bin")), "{h:?}: {:?}", r.exe);
            }
        }
    }

    #[test]
    fn rechaza_lo_que_este_bajo_mnt_o_en_un_sistema_de_archivos_no_nativo() {
        // El criterio por sí solo.
        assert!(ruta_prohibida(Path::new("/mnt/c/Windows/cargo.exe")) && ruta_prohibida(Path::new("/mnt/wsl/x")));
        assert!(!ruta_prohibida(Path::new("/usr/bin")));
        // El criterio decide: un archivo PERFECTO (de tu usuario, 0755, en una carpeta cerrada) se rechaza si su ruta cae en
        // una «unidad de Windows»; sin esa regla la prueba pasaría a verde (por eso es una prueba real del rechazo).
        let d = Dir::nueva("bin");
        archivo(&d.join("x"), 0o755);
        assert!(archivo_seguro_con(&d.join("x"), true, &|_| false).is_some());
        let montaje = d.to_path_buf();
        assert!(archivo_seguro_con(&d.join("x"), true, &|p| p.starts_with(&montaje)).is_none(), "ruta prohibida");
        // También si el enlace resuelve a un sitio prohibido.
        let otro = Dir::nueva("bin");
        archivo(&otro.join("real"), 0o755);
        std::os::unix::fs::symlink(otro.join("real"), otro.join("enlace")).unwrap();
        let o = otro.to_path_buf();
        assert!(archivo_seguro_con(&otro.join("enlace"), true, &|p| p.starts_with(&o) && p.ends_with("real")).is_none(), "el destino resuelto está prohibido");
        // Con la máquina real: /mnt/c (9p/drvfs) es no nativo y /tmp no.
        if Path::new("/mnt/c").exists() {
            assert!(fs_no_nativo(Path::new("/mnt/c")), "9p/drvfs");
        }
        assert!(!fs_no_nativo(&std::env::temp_dir()));
        assert!(!fs_no_nativo(Path::new("/no/existe")));
    }

    #[test]
    fn comprueba_el_dueno_y_los_permisos_de_todos_los_ancestros() {
        let d = Dir::nueva("bin");
        let bin = d.join("a/b/bin");
        archivo(&bin.join("x"), 0o755);
        assert!(archivo_seguro(&bin.join("x"), true).is_some());
        // Un ancestro LEJANO escribible por el grupo (no sticky): ya no vale.
        fs::set_permissions(d.join("a"), fs::Permissions::from_mode(0o775)).unwrap();
        assert!(archivo_seguro(&bin.join("x"), true).is_none(), "ancestro escribible por el grupo");
        fs::set_permissions(d.join("a"), fs::Permissions::from_mode(0o757)).unwrap();
        assert!(archivo_seguro(&bin.join("x"), true).is_none(), "ancestro escribible por todos");
        // Con el bit sticky (como /tmp) un ancestro lejano sí vale...
        fs::set_permissions(d.join("a"), fs::Permissions::from_mode(0o1777)).unwrap();
        assert!(archivo_seguro(&bin.join("x"), true).is_some(), "sticky");
        // ...pero la carpeta inmediata no puede ser escribible por otros ni siquiera con sticky.
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o1777)).unwrap();
        assert!(archivo_seguro(&bin.join("x"), true).is_none(), "la carpeta inmediata es estricta");
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(d.join("a"), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(archivo_seguro(&bin.join("x"), true).is_some());
    }
}

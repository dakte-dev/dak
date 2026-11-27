//! Limpieza de cachés regenerables. Dak NO borra nada por su cuenta: solo ejecuta, sin shell, la herramienta propia de
//! cada caché (`cargo clean`, `npm cache clean`, `pip cache purge`, `uv cache clean`). Nada de `rm` ni de
//! `remove_dir_all` en este módulo.
//!
//! Modelo de seguridad (cada punto tiene sus pruebas, con las herramientas reales):
//!
//! 1. **Qué se limpia:** solo un `id` que dakd mismo midió; la ruta se vuelve a validar con el disco tal como está AHORA
//!    (carpeta real bajo `$HOME`, sin enlaces en el camino; un `target` con la estructura exacta de cargo y la firma de
//!    `CACHEDIR.TAG`; una caché de npm, pip o uv es exactamente su carpeta conocida) y sin un `cargo`/`rustc` trabajando.
//! 2. **Dónde corre:** en un directorio vacío, recién creado (0700) bajo el directorio de estado de dakd, cuyos ancestros no
//!    contienen configuración de cargo, rustup, uv, npm ni pip (si la hay, no se limpia): las herramientas leen
//!    configuración de los directorios por encima de su cwd, y el del demonio puede ser cualquiera (p. ej. `/mnt/c`).
//! 3. **Con qué entorno:** construido desde cero (`PATH` mínimo, un `HOME` vacío propio, `LANG=C`): nada de `CARGO_*`,
//!    `RUSTUP_*`, `UV_*`, `npm_config_*`, `PIP_*` ni `XDG_*` heredados.
//! 4. **Qué binarios:** por ruta absoluta resuelta y verificada (`binarios.rs`), nunca por `PATH` ni por proxys.
//! 5. **Con qué configuración:** cada herramienta con su caché fijada y su configuración desactivada (ver `orden`).
//! 6. **Comprobación posterior, estructural:** la herramienta corre aislada y con su caché fijada, así que lo que se vigila es
//!    lo que PUDO tocar: la carpeta objetivo sigue siendo la misma (mismo inodo) o desapareció, su carpeta madre sigue siendo la
//!    misma y los hermanos de primer nivel del objetivo siguen ahí (con un segundo vistazo a los 2 s antes de dar el error).
//!    Si algo falla, ese limpiador queda «sospechoso» (no se ofrece hasta reiniciar dakd) y se registra; las demás
//!    herramientas siguen. Siempre se cuentan los bytes realmente liberados, y «hecho» solo si la caché se redujo de verdad.

use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dak_trama::{AvanceLimpieza, EstadoLimpieza};

use super::binarios::{Binarios, Resuelto};
use super::medicion::{self, es_archivo_normal, es_target_de_cargo, Herr, Limpiable, Opciones};
use super::{sanear, Servicio};
use crate::comando::{self, Aislado};

/// Plazo de cada limpiador.
pub const PLAZO_LIMPIADOR: Duration = Duration::from_secs(5 * 60);
/// Plazo total de una limpieza (varios limpiadores uno tras otro).
pub const PLAZO_TOTAL: Duration = Duration::from_secs(15 * 60);
/// Ids que se aceptan en un pedido.
pub const MAX_IDS: usize = 16;
/// Firma con la que cargo identifica sus carpetas de caché (<https://bford.info/cachedir/>).
const FIRMA_CARGO: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";
/// Procesos y descriptores que se miran como mucho al comprobar si cargo trabaja (más = duda = no se limpia).
const MAX_PROCESOS: usize = 4000;
const MAX_FDS: usize = 512;
/// Hermanos del objetivo que se anotan como mucho.
const MAX_HERMANOS: usize = 20_000;

/// Los archivos de configuración que alteran a CADA herramienta si están en el cwd o por encima de él, y por qué.
fn configuracion(h: Herr) -> &'static [(&'static str, &'static str)] {
    match h {
        Herr::Cargo => &[
            (".cargo/config.toml", "puede redirigir dónde borra cargo o ejecutar un wrapper"),
            (".cargo/config", "puede redirigir dónde borra cargo o ejecutar un wrapper"),
            ("rust-toolchain.toml", "puede hacer que se ejecute otro cargo"),
            ("rust-toolchain", "puede hacer que se ejecute otro cargo"),
        ],
        Herr::Uv => &[("uv.toml", "puede cambiar la caché que limpia uv"), ("pyproject.toml", "puede cambiar la caché que limpia uv")],
        Herr::Pip => &[("pip.conf", "puede cambiar la caché que limpia pip"), ("pip.ini", "puede cambiar la caché que limpia pip")],
        Herr::Npm => &[(".npmrc", "puede cambiar la caché que limpia npm"), ("package.json", "hace que npm busque ahí su configuración de proyecto")],
    }
}

/// Lo que la limpieza necesita del entorno (todo inyectable para las pruebas).
pub struct Contexto<'a> {
    pub servicio: &'a Servicio,
    pub binarios: &'a Binarios,
    pub home: &'a Path,
    /// Dónde está `/proc`.
    pub proc_dir: &'a Path,
    /// Plazo de cada limpiador y de toda la limpieza.
    pub plazo: Duration,
    pub plazo_total: Duration,
    /// Espera antes del segundo vistazo cuando un hermano del objetivo parece haber desaparecido.
    pub segundo_vistazo: Duration,
    /// Dónde dejar el detalle de lo sospechoso (el registro de dakd).
    pub log: Option<&'a crate::registro::Registro>,
    /// Directorio de estado de dakd: aquí se crea el directorio de trabajo aislado. Sin él no se limpia.
    pub estado: Option<&'a Path>,
}

fn euid() -> u32 {
    // SAFETY: llamada sin argumentos ni efectos.
    unsafe { libc::geteuid() }
}

/// El directorio de trabajo y el `HOME` propios de una limpieza, y las rutas de configuración vacías de npm.
#[derive(Debug)]
pub struct Aislamiento {
    pub raiz: PathBuf,
    pub cwd: PathBuf,
    pub home: PathBuf,
    pub cargo_home: PathBuf,
    pub npm_user: PathBuf,
    pub npm_global: PathBuf,
}

impl Aislamiento {
    /// El entorno COMPLETO del hijo: nada más que esto.
    pub fn entorno(&self, herr: Herr) -> Vec<(String, String)> {
        let mut v = vec![("PATH".to_string(), "/usr/bin:/bin".to_string()), ("HOME".to_string(), self.home.to_string_lossy().into_owned()), ("LANG".to_string(), "C".to_string())];
        if herr == Herr::Cargo {
            v.push(("CARGO_HOME".to_string(), self.cargo_home.to_string_lossy().into_owned()));
        }
        v
    }
}

fn crear_privado(p: &Path) -> Result<(), String> {
    fs::DirBuilder::new().mode(0o700).create(p).map_err(|e| format!("no se pudo crear {}: {e}", p.display()))
}

/// Ni `d` ni sus ancestros hasta `/` pueden ser enlaces, de otro usuario ni escribibles por otros (salvo con el bit «sticky»,
/// como `/tmp`).
pub fn comprobar_permisos_ancestros(d: &Path) -> Result<(), String> {
    for a in d.ancestors() {
        let m = fs::symlink_metadata(a).map_err(|e| format!("no se pudo mirar {}: {e}", a.display()))?;
        if m.file_type().is_symlink() {
            return Err(format!("{} es un enlace", a.display()));
        }
        let propio = m.uid() == euid() || m.uid() == 0;
        let abierto = m.mode() & 0o022 != 0 && m.mode() & 0o1000 == 0;
        if !propio || abierto {
            return Err(format!("{} es de otro usuario o lo puede escribir cualquiera", a.display()));
        }
    }
    Ok(())
}

/// Ni `d` ni sus ancestros hasta `/` contienen configuración que altere a `h` (ver `configuracion`): solo esa herramienta se
/// ve afectada (un `~/.npmrc` no impide limpiar cargo). El mensaje dice qué archivo, dónde y por qué.
pub fn comprobar_ancestros(d: &Path, h: Herr) -> Result<(), String> {
    for a in d.ancestors() {
        for (c, porque) in configuracion(h) {
            if fs::symlink_metadata(a.join(c)).is_ok() {
                return Err(format!("{} contiene {c}: {porque}; no se limpia {} hasta que lo muevas o lo quites", a.display(), h.programa()));
            }
        }
    }
    Ok(())
}

/// Crea el directorio de trabajo aislado (nuevo, vacío, 0700) de UNA limpieza bajo `<estado>/limpieza/`.
pub fn crear_aislamiento(estado: &Path) -> Result<Aislamiento, String> {
    let base = estado.join("limpieza");
    match fs::symlink_metadata(&base) {
        Ok(m) if m.file_type().is_dir() && m.uid() == euid() => {}
        Ok(_) => return Err(format!("{} no es una carpeta propia", base.display())),
        Err(_) => crear_privado(&base)?,
    }
    fs::set_permissions(&base, std::os::unix::fs::PermissionsExt::from_mode(0o700)).map_err(|e| format!("{}: {e}", base.display()))?;
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let raiz = base.join(format!("{}-{nanos:x}", std::process::id()));
    crear_privado(&raiz)?;
    let (cwd, home, cargo_home) = (raiz.join("cwd"), raiz.join("home"), raiz.join("cargo-home"));
    for d in [&cwd, &home, &cargo_home] {
        crear_privado(d)?;
    }
    // Configuración de npm vacía y propia (`/dev/null` para las dos choca: npm no acepta cargar el mismo archivo como usuario y
    // global). Se crean una vez en la carpeta base y se comprueba cada vez que siguen siendo archivos propios y vacíos.
    let mut npm = Vec::new();
    for nombre in ["vacio-usuario.npmrc", "vacio-global.npmrc"] {
        let f = base.join(nombre);
        match fs::symlink_metadata(&f) {
            Ok(m) if m.file_type().is_file() && m.uid() == euid() && m.len() == 0 => {}
            Ok(_) => return Err(format!("{} no es un archivo propio y vacío", f.display())),
            Err(_) => {
                fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&f).map_err(|e| format!("no se pudo crear {}: {e}", f.display()))?;
            }
        }
        npm.push(f);
    }
    let (npm_global, npm_user) = (npm.remove(1), npm.remove(0));
    comprobar_permisos_ancestros(&cwd)?;
    Ok(Aislamiento { raiz, cwd, home, cargo_home, npm_user, npm_global })
}

/// Quita (con `remove_dir`, que solo borra carpetas VACÍAS) las carpetas de trabajo de una limpieza. Lo que haya dejado una
/// herramienta dentro se queda; nunca se borra ningún archivo.
pub fn recoger_aislamiento(a: &Aislamiento) {
    for d in [&a.cwd, &a.home, &a.cargo_home, &a.raiz] {
        let _ = fs::remove_dir(d);
    }
}

fn es_directorio_real(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_dir())
}

/// La carpeta de cada caché conocida bajo `$HOME`.
fn ruta_cache(home: &Path, h: Herr) -> Option<PathBuf> {
    Some(home.join(match h {
        Herr::Npm => ".npm/_cacache",
        Herr::Pip => ".cache/pip",
        Herr::Uv => ".cache/uv",
        Herr::Cargo => return None,
    }))
}

/// `ruta` sin enlaces en ningún tramo y dentro de `$HOME`.
fn ruta_sin_enlaces_dentro(home: &Path, ruta: &Path) -> Result<(), String> {
    let normal = ruta.is_absolute() && ruta.components().all(|c| matches!(c, Component::RootDir | Component::Normal(_)));
    if !normal {
        return Err("la ruta no es absoluta y limpia".into());
    }
    if !es_directorio_real(ruta) {
        return Err("no es una carpeta real (falta o es un enlace)".into());
    }
    let (Some(padre), Some(nombre)) = (ruta.parent(), ruta.file_name()) else { return Err("ruta sin carpeta madre".into()) };
    let canon_padre = fs::canonicalize(padre).map_err(|e| format!("no se puede resolver la ruta: {e}"))?;
    if fs::canonicalize(ruta).ok().as_deref() != Some(canon_padre.join(nombre).as_path()) {
        return Err("la ruta pasa por un enlace".into());
    }
    // `$HOME` puede llegar por un enlace (p. ej. `/home -> /datos/home`): se compara con su ruta resuelta.
    let dentro = fs::canonicalize(home).ok().is_some_and(|b| canon_padre.starts_with(b));
    if !dentro {
        return Err("fuera de tu carpeta personal".into());
    }
    Ok(())
}

/// ¿Contiene `CACHEDIR.TAG` la firma de cargo? Se abre con `O_NOFOLLOW|O_NONBLOCK` y se comprueba con `fstat` que es un archivo
/// regular (un FIFO o un enlace no se abren ni se esperan); solo se leen los primeros 64 bytes.
pub fn tiene_firma_de_cargo(tag: &Path) -> bool {
    let Ok(f) = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(tag) else { return false };
    if !f.metadata().is_ok_and(|m| m.file_type().is_file()) {
        return false;
    }
    let mut buf = Vec::with_capacity(64);
    f.take(64).read_to_end(&mut buf).is_ok() && buf.starts_with(FIRMA_CARGO)
}

/// ¿Hay algo que pueda estar usando este `target`? Devuelve el motivo si lo hay o si no se puede descartar (ante la duda,
/// no se limpia). Mira, de los procesos del usuario: un `cargo`/`rustc`/`rustdoc`/build-script con el `target` en su línea de
/// órdenes o su entorno (`CARGO_TARGET_DIR`), con su carpeta de trabajo en el workspace (salvo que su entorno apunte a otro
/// `target`), y CUALQUIER proceso con un archivo abierto bajo el `target`.
pub fn trabajando(proc_dir: &Path, target: &Path) -> Option<String> {
    let workspace = target.parent();
    let buscado = target.as_os_str().as_encoded_bytes();
    let contiene = |h: &[u8]| !buscado.is_empty() && h.windows(buscado.len()).any(|v| v == buscado);
    let rd = fs::read_dir(proc_dir).ok()?;
    let mut vistos = 0usize;
    for e in rd.flatten() {
        if !e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        vistos += 1;
        if vistos > MAX_PROCESOS {
            return Some("hay demasiados procesos para comprobar que nadie usa el target".to_string());
        }
        let p = e.path();
        // Solo los procesos del usuario se pueden mirar (los de otros no se leen: tampoco usan su carpeta).
        if fs::metadata(&p).is_ok_and(|m| m.uid() != euid()) {
            continue;
        }
        let Ok(comm) = fs::read_to_string(p.join("comm")) else { continue };
        let comm = comm.trim();
        // Cualquier proceso que se EJECUTE desde el target (un binario de prueba, un servidor lanzado desde `target/`) o que
        // tenga ahí su carpeta de trabajo. (`exe` puede acabar en « (deleted)»: el prefijo sigue valiendo.)
        for (enlace, que) in [("exe", "se ejecuta desde el target"), ("cwd", "tiene su carpeta de trabajo en el target")] {
            if fs::read_link(p.join(enlace)).is_ok_and(|d| d.starts_with(target)) {
                return Some(format!("el proceso {} ({comm}) {que}", e.file_name().to_string_lossy()));
            }
        }
        // Cualquier proceso con un archivo abierto bajo el target.
        if let Ok(fds) = fs::read_dir(p.join("fd")) {
            for (n, f) in fds.flatten().enumerate() {
                if n >= MAX_FDS {
                    return Some(format!("el proceso {} ({comm}) tiene demasiados archivos abiertos para comprobarlos", e.file_name().to_string_lossy()));
                }
                if fs::read_link(f.path()).is_ok_and(|d| d.starts_with(target)) {
                    return Some(format!("el proceso {} ({comm}) tiene archivos abiertos en el target", e.file_name().to_string_lossy()));
                }
            }
        }
        if !(matches!(comm, "cargo" | "rustc" | "rustdoc") || comm.starts_with("build-script") || comm.starts_with("cargo-")) {
            continue;
        }
        if fs::read(p.join("cmdline")).is_ok_and(|c| contiene(&c)) {
            return Some(format!("hay un {comm} con este target en sus argumentos"));
        }
        let entorno = match fs::read(p.join("environ")) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(_) => return Some(format!("no se pudo leer el entorno de un {comm} en marcha (ante la duda, no se limpia)")),
        };
        if contiene(&entorno) {
            return Some(format!("hay un {comm} con este target en su entorno"));
        }
        let cwd_en_workspace = fs::read_link(p.join("cwd")).ok().zip(workspace).is_some_and(|(c, w)| c.starts_with(w));
        if cwd_en_workspace {
            // Un cargo que trabaja en este workspace pero con su `CARGO_TARGET_DIR` en otra parte no usa este target.
            let otro_destino = entorno.split(|b| *b == 0).any(|v| v.starts_with(b"CARGO_TARGET_DIR=") || v.starts_with(b"CARGO_BUILD_TARGET_DIR="));
            if !otro_destino {
                return Some(format!("hay un {comm} trabajando en ese workspace"));
            }
        }
    }
    None
}

/// Comprueba que `l` se puede limpiar ahora (ruta y estructura); no mira los binarios.
fn validar(ctx: &Contexto, l: &Limpiable) -> Result<(), String> {
    match l.herr {
        Herr::Cargo => {
            ruta_sin_enlaces_dentro(ctx.home, &l.ruta)?;
            if !es_target_de_cargo(&l.ruta) {
                return Err("ya no tiene la estructura de un target de cargo (carpeta `target` junto a un Cargo.toml, con CACHEDIR.TAG y .rustc_info.json, sin .git)".into());
            }
            if !tiene_firma_de_cargo(&l.ruta.join("CACHEDIR.TAG")) {
                return Err("la carpeta no tiene CACHEDIR.TAG con la firma de cargo".into());
            }
            let manifest = l.manifest.as_deref().ok_or("sin Cargo.toml para ejecutar cargo")?;
            if l.ruta.parent().map(|d| d.join("Cargo.toml")).as_deref() != Some(manifest) || !es_archivo_normal(manifest) {
                return Err("el Cargo.toml ya no está al lado del target".into());
            }
            if let Some(motivo) = trabajando(ctx.proc_dir, &l.ruta) {
                return Err(motivo);
            }
        }
        h => {
            // La carpeta de una caché es siempre la conocida: no se fía de la ruta guardada.
            if ruta_cache(ctx.home, h).as_deref() != Some(l.ruta.as_path()) {
                return Err("no es la carpeta conocida de esa caché".into());
            }
            ruta_sin_enlaces_dentro(ctx.home, &l.ruta)?;
        }
    }
    Ok(())
}

/// Una ruta que se pasa a cargo dentro de un valor TOML (`--config clave="ruta"`): UTF-8 sin controles, comillas ni barras
/// invertidas, para que no pueda escapar de la cadena.
fn para_toml(p: &Path) -> Result<&str, String> {
    let s = p.to_str().ok_or("la ruta no es UTF-8")?;
    if s.chars().any(|c| c.is_control() || c == '"' || c == '\\') {
        return Err("la ruta tiene caracteres no admitidos (controles, comillas o barras invertidas)".into());
    }
    Ok(s)
}

/// La orden COMPLETA de una limpieza (sin shell): el programa por su ruta resuelta, y su caché fijada y su configuración
/// desactivada.
/// - cargo: `clean --offline --manifest-path <M> --target-dir <T>` con `build.build-dir` igualado al target (si no, una
///   configuración de `build-dir` redirige el borrado a otra carpeta), `build.rustc` fijado al `rustc` de la misma toolchain y
///   `build.rustc-wrapper`/`build.rustc-workspace-wrapper` vacíos (un wrapper de la configuración se ejecutaría).
/// - npm: `--cache <~/.npm>` (borra `<cache>/_cacache`) con `--userconfig` y `--globalconfig` vacíos propios.
/// - pip: `--isolated cache purge --cache-dir <ruta>`; uv: `cache clean --no-config --cache-dir <ruta>`.
pub fn orden(l: &Limpiable, r: &Resuelto, ap: &Aislamiento) -> Result<Vec<String>, String> {
    let s = |p: &Path| p.to_string_lossy().into_owned();
    let mut v = vec![s(&r.exe)];
    v.extend(r.previos.iter().cloned());
    match l.herr {
        Herr::Cargo => {
            let manifest = l.manifest.as_deref().ok_or("sin Cargo.toml")?;
            let rustc = r.rustc.as_deref().ok_or("sin el rustc de la misma toolchain")?;
            let t = para_toml(&l.ruta)?;
            para_toml(manifest)?;
            let rustc_t = para_toml(rustc)?;
            v.extend(["clean", "--offline", "--manifest-path"].map(String::from));
            v.push(s(manifest));
            v.push("--target-dir".into());
            v.push(s(&l.ruta));
            for c in [format!("build.build-dir=\"{t}\""), format!("build.rustc=\"{rustc_t}\""), "build.rustc-wrapper=\"\"".to_string(), "build.rustc-workspace-wrapper=\"\"".to_string()] {
                v.push("--config".into());
                v.push(c);
            }
        }
        Herr::Npm => {
            v.extend(["cache", "clean", "--force", "--cache"].map(String::from));
            v.push(s(l.ruta.parent().ok_or("sin carpeta madre")?));
            v.extend(["--userconfig".to_string(), s(&ap.npm_user), "--globalconfig".to_string(), s(&ap.npm_global), "--no-update-notifier".to_string(), "--logs-max=0".to_string()]);
        }
        Herr::Pip => {
            v.extend(["--isolated", "cache", "purge", "--cache-dir"].map(String::from));
            v.push(s(&l.ruta));
        }
        Herr::Uv => {
            v.extend(["cache", "clean", "--no-config", "--cache-dir"].map(String::from));
            v.push(s(&l.ruta));
        }
    }
    Ok(v)
}

/// Lo que se anota de lo que la herramienta PUDO tocar, antes de ejecutarla: la identidad (dispositivo + inodo) del
/// objetivo y de su carpeta madre, y los nombres de sus hermanos de primer nivel.
struct Vigia {
    objetivo: Option<(u64, u64)>,
    padre: Option<(u64, u64)>,
    padre_ruta: PathBuf,
    hermanos: Vec<OsString>,
}

fn identidad(p: &Path) -> Option<(u64, u64)> {
    fs::symlink_metadata(p).ok().map(|m| (m.dev(), m.ino()))
}

impl Vigia {
    fn tomar(objetivo: &Path) -> Vigia {
        let padre_ruta = objetivo.parent().map(Path::to_path_buf).unwrap_or_default();
        let nombre = objetivo.file_name().map(OsString::from);
        let hermanos = fs::read_dir(&padre_ruta).map(|rd| rd.flatten().map(|e| e.file_name()).filter(|n| Some(n) != nombre.as_ref()).take(MAX_HERMANOS).collect()).unwrap_or_default();
        Vigia { objetivo: identidad(objetivo), padre: identidad(&padre_ruta), padre_ruta, hermanos }
    }

    /// `None` si todo sigue bien; si no, el motivo. El objetivo debe ser el mismo directorio o haber desaparecido, la carpeta
    /// madre la misma, y los hermanos seguir ahí: si uno falta se vuelve a mirar tras `espera` (algo ajeno puede haberlo
    /// movido un instante) antes de dar el error.
    fn comprobar(&self, objetivo: &Path, espera: Duration) -> Option<String> {
        if let (Some(antes), Some(ahora)) = (self.objetivo, identidad(objetivo)) {
            if antes != ahora {
                return Some("la carpeta objetivo es ahora otra distinta (otro inodo)".into());
            }
        }
        if self.padre.is_some() && identidad(&self.padre_ruta) != self.padre {
            return Some("la carpeta madre del objetivo cambió o desapareció".into());
        }
        let faltan = |v: &Vigia| -> Vec<OsString> { v.hermanos.iter().filter(|h| fs::symlink_metadata(v.padre_ruta.join(h)).is_err()).cloned().collect() };
        if faltan(self).is_empty() {
            return None;
        }
        std::thread::sleep(espera);
        let aun = faltan(self);
        if aun.is_empty() {
            return None;
        }
        let lista: Vec<String> = aun.iter().take(3).map(|n| sanear(&n.to_string_lossy(), 80)).collect();
        Some(format!("desaparecieron junto a la caché: {}{}", lista.join(", "), if aun.len() > 3 { " y más" } else { "" }))
    }
}

fn bytes_de(ruta: &Path) -> u64 {
    medicion::medir_ruta(ruta, &Opciones::default())
}

/// Resultado de un limpiador.
#[derive(Debug, PartialEq, Eq)]
pub enum Resultado {
    /// La caché se redujo de verdad.
    Hecho,
    Fallo(String),
    Omitido(String),
    /// La comprobación estructural posterior falló: el limpiador queda «sospechoso» hasta reiniciar dakd.
    Sospechoso(String),
}

/// (bytes realmente liberados, resultado). Los bytes se cuentan SIEMPRE (también si la herramienta falló a medias).
fn limpiar_uno(ctx: &Contexto, ap: &Aislamiento, l: &Limpiable) -> (u64, Resultado) {
    let omitido = |m: String| (0, Resultado::Omitido(m));
    if ctx.servicio.sospechoso(l.herr) {
        return omitido(format!("{} está marcado como sospechoso tras un cambio inesperado; reinicia dakd para volver a ofrecerlo", l.herr.programa()));
    }
    if let Err(m) = validar(ctx, l) {
        return omitido(m);
    }
    if let Err(m) = comprobar_ancestros(&ap.cwd, l.herr) {
        return omitido(m);
    }
    let Some(r) = ctx.binarios.resolver(l.herr) else {
        return omitido(format!("no hay un {} verificable (ruta absoluta, de tu usuario o root, no escribible por otros)", l.herr.programa()));
    };
    let argv = match orden(l, &r, ap) {
        Ok(a) => a,
        Err(m) => return omitido(m),
    };
    let antes = bytes_de(&l.ruta);
    if antes == 0 {
        return omitido("no había nada que limpiar".into());
    }
    let vigia = Vigia::tomar(&l.ruta);
    let entorno = ap.entorno(l.herr);
    let resultado = comando::correr_aislado(&argv, ctx.plazo, &Aislado { cwd: &ap.cwd, entorno: &entorno });
    let liberado = antes.saturating_sub(bytes_de(&l.ruta));
    // La comprobación va ANTES de mirar el resultado: aunque la herramienta falle, si tocó lo de al lado hay que saberlo.
    if let Some(motivo) = vigia.comprobar(&l.ruta, ctx.segundo_vistazo) {
        if let Some(log) = ctx.log {
            log.escribir(&format!("espacio: {} marcado como sospechoso al limpiar {:?}: {motivo}", l.herr.programa(), l.ruta.display().to_string()));
        }
        return (liberado, Resultado::Sospechoso(motivo));
    }
    match resultado {
        Err(e) => (liberado, Resultado::Fallo(e.replace(&*r.exe.to_string_lossy(), l.herr.programa()))),
        Ok(_) if liberado > 0 => (liberado, Resultado::Hecho),
        Ok(_) => (0, Resultado::Fallo("la herramienta terminó bien pero la caché no se redujo".into())),
    }
}

/// Limpia `ids` uno tras otro e informa de cada paso por `avance`: `Limpiando`, luego `Hecho`, `Fallo` u `Omitido`, y al final
/// `Fin` con el total liberado (de verdad: también lo que liberó una herramienta que falló a medias). Un `id` que dakd no midió
/// se omite sin ejecutar nada. Un limpiador sospechoso se señala y deja de ofrecerse; los demás siguen.
pub fn limpiar(ctx: &Contexto, solicitud: u32, ids: &[String], mut avance: impl FnMut(AvanceLimpieza)) {
    let fin = |liberado: u64, detalle: Option<String>| AvanceLimpieza { solicitud, estado: EstadoLimpieza::Fin, liberado, detalle, ..Default::default() };
    let Some(estado) = ctx.estado else { return avance(fin(0, Some("no hay directorio de estado donde preparar un directorio de trabajo aislado".into()))) };
    let ap = match crear_aislamiento(estado) {
        Ok(a) => a,
        Err(m) => return avance(fin(0, Some(format!("no se puede limpiar con seguridad: {m}")))),
    };
    let inicio = Instant::now();
    let mut total = 0u64;
    let mut vistos: Vec<&str> = Vec::new();
    for id in ids.iter().take(MAX_IDS) {
        if vistos.contains(&id.as_str()) {
            continue;
        }
        vistos.push(id);
        let base = AvanceLimpieza { solicitud, id: id.clone(), ..Default::default() };
        let Some(l) = ctx.servicio.limpiable(id) else {
            avance(AvanceLimpieza { estado: EstadoLimpieza::Omitido, detalle: Some("no está en la lista medida".into()), ..base });
            continue;
        };
        let nombre = ctx.servicio.nombre_de(id).unwrap_or_else(|| sanear(id, 80));
        let base = AvanceLimpieza { nombre, ..base };
        if inicio.elapsed() >= ctx.plazo_total {
            avance(AvanceLimpieza { estado: EstadoLimpieza::Omitido, detalle: Some("se agotó el plazo total de la limpieza".into()), ..base });
            continue;
        }
        avance(AvanceLimpieza { estado: EstadoLimpieza::Limpiando, ..base.clone() });
        let (liberado, resultado) = limpiar_uno(ctx, &ap, &l);
        total = total.saturating_add(liberado);
        if liberado > 0 {
            ctx.servicio.tras_limpiar(id, l.bytes.saturating_sub(liberado).min(bytes_de(&l.ruta)), ctx.estado);
        }
        match resultado {
            Resultado::Hecho => avance(AvanceLimpieza { estado: EstadoLimpieza::Hecho, liberado, ..base }),
            Resultado::Fallo(e) => avance(AvanceLimpieza { estado: EstadoLimpieza::Fallo, liberado, detalle: Some(e), ..base }),
            Resultado::Omitido(e) => avance(AvanceLimpieza { estado: EstadoLimpieza::Omitido, detalle: Some(e), ..base }),
            Resultado::Sospechoso(m) => {
                ctx.servicio.poner_sospechoso(l.herr);
                let d = format!("SOSPECHOSO: {m}. {} deja de ofrecerse hasta reiniciar dakd.", l.herr.programa());
                avance(AvanceLimpieza { estado: EstadoLimpieza::Fallo, liberado, detalle: Some(d), ..base });
            }
        }
    }
    recoger_aislamiento(&ap);
    avance(fin(total, None));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::espacio::medicion::{medir, Entorno, Medicion};
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    const MB: usize = 1 << 20;

    pub(super) fn dir_unico() -> crate::espacio::prueba::Dir {
        crate::espacio::prueba::Dir::nueva("limpieza")
    }

    pub(super) fn escribir(p: &Path, bytes: usize) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, vec![7u8; bytes]).unwrap();
    }

    pub(super) const TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n# fake\n";

    /// Un mundo de prueba: HOME falso, una carpeta de binarios, un `/proc` falso y un directorio de estado.
    pub(super) struct Mundo {
        pub raiz: crate::espacio::prueba::Dir,
        pub home: PathBuf,
        pub bin: PathBuf,
        pub proc_dir: PathBuf,
        pub estado: PathBuf,
        pub registro: PathBuf,
        pub servicio: Arc<Servicio>,
        pub binarios: Binarios,
    }

    impl Mundo {
        pub fn nuevo() -> Mundo {
            let raiz = dir_unico();
            let m = Mundo {
                home: raiz.join("home"),
                bin: raiz.join("bin"),
                proc_dir: raiz.join("proc"),
                estado: raiz.join("estado"),
                registro: raiz.join("registro.log"),
                servicio: Servicio::nuevo(),
                binarios: Binarios::con_dirs(vec![raiz.join("bin")]),
                raiz,
            };
            for d in [&m.home, &m.bin, &m.proc_dir, &m.estado] {
                fs::create_dir_all(d).unwrap();
            }
            m
        }

        /// Herramienta falsa: anota sus argumentos, su cwd y su entorno, ejecuta `extra` y sale con `codigo`.
        pub fn herramienta(&self, nombre: &str, codigo: i32, extra: &str) {
            let p = self.bin.join(nombre);
            fs::write(&p, format!("#!/bin/sh\necho \"{nombre} $@\" >> {r}\npwd > {d}/cwd-{nombre}.log\nenv | sort > {d}/env-{nombre}.log\n{extra}\nexit {codigo}\n", r = self.registro.display(), d = self.raiz.display())).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }

        pub fn ejecuciones(&self) -> Vec<String> {
            fs::read_to_string(&self.registro).map(|s| s.lines().map(String::from).collect()).unwrap_or_default()
        }

        pub fn medir(&self) {
            let e = Entorno { home: self.home.clone(), extras: Vec::new(), proyectos: vec![], binarios: self.binarios.clone() };
            self.servicio.fijar(medir(&e, &Opciones::default(), 1));
        }

        pub fn limpiar(&self, ids: &[&str]) -> Vec<AvanceLimpieza> {
            self.limpiar_con(ids, Duration::from_secs(20), PLAZO_TOTAL)
        }

        pub fn limpiar_con(&self, ids: &[&str], plazo: Duration, plazo_total: Duration) -> Vec<AvanceLimpieza> {
            self.limpiar_completo(ids, plazo, plazo_total, Duration::from_millis(300))
        }

        pub fn limpiar_completo(&self, ids: &[&str], plazo: Duration, plazo_total: Duration, segundo_vistazo: Duration) -> Vec<AvanceLimpieza> {
            let ctx = Contexto { servicio: &self.servicio, binarios: &self.binarios, home: &self.home, proc_dir: &self.proc_dir, plazo, plazo_total, segundo_vistazo, log: None, estado: Some(&self.estado) };
            let mut v = Vec::new();
            let ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
            limpiar(&ctx, 5, &ids, |a| v.push(a));
            v
        }

        /// Un proyecto de cargo con su `target` (estructura completa) bajo el HOME falso.
        pub fn target(&self, rel: &str) -> PathBuf {
            let t = self.home.join(rel).join("target");
            escribir(&self.home.join(rel).join("Cargo.toml"), 10);
            fs::create_dir_all(&t).unwrap();
            fs::write(t.join("CACHEDIR.TAG"), TAG).unwrap();
            fs::write(t.join(".rustc_info.json"), "{}").unwrap();
            escribir(&t.join("debug/grande"), 2 * MB);
            t
        }

        pub fn con_cargo_falso(&self, extra: &str) {
            self.herramienta("cargo", 0, extra);
            self.herramienta("rustc", 0, "");
        }
    }

    fn estados(v: &[AvanceLimpieza]) -> Vec<(String, EstadoLimpieza)> {
        v.iter().map(|a| (a.id.clone(), a.estado)).collect()
    }

    fn fin(v: &[AvanceLimpieza]) -> &AvanceLimpieza {
        v.last().unwrap()
    }

    #[test]
    fn solo_rutas_medidas() {
        let m = Mundo::nuevo();
        m.con_cargo_falso("");
        m.herramienta("npm", 0, "");
        let t = m.target("proy");
        m.medir();
        let ajeno = m.raiz.join("ajeno/target");
        escribir(&ajeno.join("CACHEDIR.TAG"), 0);
        fs::write(ajeno.join("CACHEDIR.TAG"), TAG).unwrap();
        let ids = [format!("cargo:{}", ajeno.display()), "rm -rf /".to_string(), "../../etc".to_string(), "npm".to_string(), String::new()];
        let r = m.limpiar(&ids.iter().map(String::as_str).collect::<Vec<_>>());
        assert!(r.iter().filter(|a| a.estado != EstadoLimpieza::Fin).all(|a| a.estado == EstadoLimpieza::Omitido), "{r:?}");
        assert_eq!(fin(&r).estado, EstadoLimpieza::Fin);
        assert!(m.ejecuciones().is_empty(), "{:?}", m.ejecuciones());
        assert!(t.exists() && ajeno.exists());
    }

    #[test]
    fn limpia_el_target_con_la_orden_aislada_completa_y_entorno_desde_cero() {
        // El proceso de prueba corre bajo cargo: su entorno tiene CARGO_*, RUSTUP_*, etc. Ninguno debe llegar al limpiador.
        assert!(std::env::vars().any(|(k, _)| k.starts_with("CARGO_")), "la prueba corre bajo cargo");
        let m = Mundo::nuevo();
        let t = m.target("proy");
        m.con_cargo_falso(&format!("find {}/debug -type f -delete", t.display()));
        m.medir();
        let id = format!("cargo:{}", t.display());
        let r = m.limpiar(&[&id]);
        assert_eq!(estados(&r), [(id.clone(), EstadoLimpieza::Limpiando), (id.clone(), EstadoLimpieza::Hecho), (String::new(), EstadoLimpieza::Fin)], "{r:?}");
        assert!(r[1].liberado >= 2 * MB as u64, "{r:?}");
        assert_eq!(r[2].liberado, r[1].liberado);
        let ej = m.ejecuciones();
        assert_eq!(ej.len(), 1);
        let (mt, tt) = (m.home.join("proy/Cargo.toml"), t.display().to_string());
        let rustc = fs::canonicalize(m.bin.join("rustc")).unwrap();
        let esperado = format!("cargo clean --offline --manifest-path {} --target-dir {tt} --config build.build-dir=\"{tt}\" --config build.rustc=\"{}\" --config build.rustc-wrapper=\"\" --config build.rustc-workspace-wrapper=\"\"", mt.display(), rustc.display());
        assert_eq!(ej[0], esperado);
        // Directorio de trabajo: uno propio, bajo el estado, no el cwd del demonio.
        let cwd = fs::read_to_string(m.raiz.join("cwd-cargo.log")).unwrap();
        assert!(cwd.trim().starts_with(&*m.estado.join("limpieza").to_string_lossy()) && cwd.trim().ends_with("/cwd"), "{cwd}");
        assert_ne!(Path::new(cwd.trim()), std::env::current_dir().unwrap());
        // Entorno: SOLO lo mínimo (más lo que añade `sh`: PWD, SHLVL, _, OLDPWD).
        let env = fs::read_to_string(m.raiz.join("env-cargo.log")).unwrap();
        let claves: Vec<&str> = env.lines().filter_map(|l| l.split('=').next()).collect();
        for k in &claves {
            assert!(["PATH", "HOME", "LANG", "CARGO_HOME", "PWD", "SHLVL", "_", "OLDPWD"].contains(k), "variable heredada: {k}");
        }
        assert!(env.contains("PATH=/usr/bin:/bin\n") && env.contains("LANG=C\n"), "{env}");
        let home = env.lines().find_map(|l| l.strip_prefix("HOME=")).unwrap();
        assert!(home.starts_with(&*m.estado.join("limpieza").to_string_lossy()) && home.ends_with("/home"), "{home}");
        assert_ne!(Path::new(home), crate::cliente::home().as_path());
        assert!(env.lines().any(|l| l.starts_with("CARGO_HOME=") && l.contains("/cargo-home")));
        // Y las carpetas de trabajo se recogen (quedan vacías: se quitan).
        assert!(fs::read_dir(m.estado.join("limpieza")).unwrap().flatten().all(|e| e.file_type().unwrap().is_file()), "carpetas de trabajo sin recoger");
    }

    #[test]
    fn cada_limpiador_lleva_su_cache_fijada_y_su_configuracion_desactivada() {
        let m = Mundo::nuevo();
        escribir(&m.home.join(".npm/_cacache/a"), MB);
        escribir(&m.home.join(".cache/pip/a"), MB);
        escribir(&m.home.join(".cache/uv/a"), MB);
        m.herramienta("npm", 0, &format!("find {}/.npm/_cacache -type f -delete", m.home.display()));
        m.herramienta("pip", 0, &format!("find {}/.cache/pip -type f -delete", m.home.display()));
        m.herramienta("uv", 0, &format!("find {}/.cache/uv -type f -delete", m.home.display()));
        m.medir();
        let r = m.limpiar(&["npm", "pip", "uv"]);
        assert!(r.iter().filter(|a| a.estado == EstadoLimpieza::Hecho).count() == 3, "{r:?}");
        let ej = m.ejecuciones();
        let e = |p: &str| ej.iter().find(|l| l.starts_with(p)).unwrap_or_else(|| panic!("falta {p}: {ej:?}")).clone();
        let h = m.home.display();
        let n = e("npm ");
        assert!(n.starts_with(&format!("npm cache clean --force --cache {h}/.npm --userconfig ")) && n.contains("vacio-usuario.npmrc --globalconfig ") && n.contains("vacio-global.npmrc") && n.ends_with("--no-update-notifier --logs-max=0"), "{n}");
        assert_eq!(e("pip "), format!("pip --isolated cache purge --cache-dir {h}/.cache/pip"));
        assert_eq!(e("uv "), format!("uv cache clean --no-config --cache-dir {h}/.cache/uv"));
    }

    #[test]
    fn target_sin_tag_no_se_toca() {
        let m = Mundo::nuevo();
        m.con_cargo_falso("");
        let t = m.target("proy");
        m.medir();
        let id = format!("cargo:{}", t.display());
        for contenido in [None, Some("Signature: otra-cosa\n")] {
            match contenido {
                None => fs::remove_file(t.join("CACHEDIR.TAG")).unwrap(),
                Some(c) => fs::write(t.join("CACHEDIR.TAG"), c).unwrap(),
            }
            let r = m.limpiar(&[&id]);
            assert_eq!(r[1].estado, EstadoLimpieza::Omitido, "{r:?}");
            assert!(r[1].detalle.as_deref().unwrap().contains("CACHEDIR.TAG") || r[1].detalle.as_deref().unwrap().contains("estructura"));
        }
        assert!(m.ejecuciones().is_empty());
        assert!(t.join("debug/grande").exists());
    }

    #[test]
    fn un_target_que_cambio_de_estructura_ya_no_se_limpia() {
        let m = Mundo::nuevo();
        m.con_cargo_falso("");
        let t = m.target("proy");
        m.medir();
        let id = format!("cargo:{}", t.display());
        // Después de medir aparece un `.git` dentro (un repositorio, no una caché), o desaparece `.rustc_info.json`.
        fs::create_dir(t.join(".git")).unwrap();
        assert_eq!(m.limpiar(&[&id])[1].estado, EstadoLimpieza::Omitido);
        fs::remove_dir(t.join(".git")).unwrap();
        fs::remove_file(t.join(".rustc_info.json")).unwrap();
        assert_eq!(m.limpiar(&[&id])[1].estado, EstadoLimpieza::Omitido);
        fs::write(t.join(".rustc_info.json"), "{}").unwrap();
        fs::write(t.join("Cargo.toml"), "[package]").unwrap();
        assert_eq!(m.limpiar(&[&id])[1].estado, EstadoLimpieza::Omitido, "un Cargo.toml propio no es una caché");
        assert!(m.ejecuciones().is_empty());
    }

    #[test]
    fn enlace_no_se_toca_ni_aunque_el_home_llegue_por_un_enlace() {
        let m = Mundo::nuevo();
        m.con_cargo_falso("");
        let t = m.target("proy");
        m.medir();
        let id = format!("cargo:{}", t.display());
        // El `target` medido se cambia por un enlace a otra carpeta (con todo) fuera del HOME.
        let ajena = m.raiz.join("ajena");
        fs::rename(&t, &ajena).unwrap();
        std::os::unix::fs::symlink(&ajena, &t).unwrap();
        assert_eq!(m.limpiar(&[&id])[1].estado, EstadoLimpieza::Omitido);
        assert!(m.ejecuciones().is_empty() && ajena.join("debug/grande").exists());
        // Un tramo intermedio que es un enlace a otra parte tampoco vale.
        fs::remove_file(&t).unwrap();
        fs::rename(&ajena, &t).unwrap();
        let real = m.home.join("proy");
        let movido = m.raiz.join("proy-movido");
        fs::rename(&real, &movido).unwrap();
        std::os::unix::fs::symlink(&movido, &real).unwrap();
        let r = m.limpiar(&[&id]);
        assert_eq!(r[1].estado, EstadoLimpieza::Omitido, "{r:?}");
        assert!(m.ejecuciones().is_empty());
    }

    #[test]
    fn el_home_por_un_enlace_funciona_y_un_enlace_hacia_fuera_no() {
        let m = Mundo::nuevo();
        m.con_cargo_falso("");
        let enlace = m.raiz.join("enlace-home");
        std::os::unix::fs::symlink(&m.home, &enlace).unwrap();
        // HOME = el enlace: la ruta medida pasa por él y aun así es válida (se compara con la ruta resuelta de HOME).
        let t = m.target("proy");
        let t_enlace = enlace.join("proy/target");
        assert!(ruta_sin_enlaces_dentro(&enlace, &t_enlace).is_ok(), "{:?}", ruta_sin_enlaces_dentro(&enlace, &t_enlace));
        // Un enlace dentro del HOME que sale fuera: no.
        let fuera = m.raiz.join("fuera");
        let tf = fuera.join("proy/target");
        fs::create_dir_all(&tf).unwrap();
        std::os::unix::fs::symlink(&fuera, m.home.join("sale")).unwrap();
        let e = ruta_sin_enlaces_dentro(&m.home, &m.home.join("sale/proy/target")).unwrap_err();
        assert!(e.contains("fuera de tu carpeta") || e.contains("enlace"), "{e}");
        assert!(t.exists());
    }

    #[test]
    fn ruta_fuera_de_home_no_se_toca() {
        let m = Mundo::nuevo();
        m.con_cargo_falso("");
        let fuera = m.raiz.join("fuera/target");
        fs::create_dir_all(&fuera).unwrap();
        fs::write(fuera.join("CACHEDIR.TAG"), TAG).unwrap();
        fs::write(fuera.join(".rustc_info.json"), "{}").unwrap();
        escribir(&m.raiz.join("fuera/Cargo.toml"), 5);
        let l = Limpiable { id: "cargo:fuera".into(), herr: Herr::Cargo, ruta: fuera.clone(), bytes: 1, manifest: Some(m.raiz.join("fuera/Cargo.toml")) };
        m.servicio.fijar(Medicion { limpiables: vec![l], ..Default::default() });
        let r = m.limpiar(&["cargo:fuera"]);
        assert_eq!(r[1].estado, EstadoLimpieza::Omitido, "{r:?}");
        assert!(r[1].detalle.as_deref().unwrap().contains("fuera de tu carpeta"));
        assert!(m.ejecuciones().is_empty());
    }

    /// Un proceso falso en el `/proc` falso.
    fn proceso(m: &Mundo, pid: &str, comm: &str, cwd: &Path, cmdline: &[u8], environ: &[u8], abre: Option<&Path>) {
        let d = m.proc_dir.join(pid);
        fs::create_dir_all(d.join("fd")).unwrap();
        fs::write(d.join("comm"), format!("{comm}\n")).unwrap();
        let _ = fs::remove_file(d.join("cwd"));
        std::os::unix::fs::symlink(cwd, d.join("cwd")).unwrap();
        fs::write(d.join("cmdline"), cmdline).unwrap();
        fs::write(d.join("environ"), environ).unwrap();
        if let Some(a) = abre {
            let _ = fs::remove_file(d.join("fd/3"));
            std::os::unix::fs::symlink(a, d.join("fd/3")).unwrap();
        }
    }

    #[test]
    fn no_limpia_si_cargo_trabaja_ni_ante_la_duda() {
        let m = Mundo::nuevo();
        m.con_cargo_falso("");
        let t = m.target("proy");
        m.medir();
        let id = format!("cargo:{}", t.display());
        let ws = m.home.join("proy");
        let ok = |m: &Mundo| m.limpiar(&[&id])[1].estado;
        // No estorban: no es cargo, o está en otro lado.
        proceso(&m, "10", "bash", &ws, b"bash\0", b"", None);
        proceso(&m, "11", "cargo", &m.raiz, b"cargo\0build\0", b"PATH=/x\0", None);
        // Un cargo en este workspace pero con su CARGO_TARGET_DIR en otra parte: usa otro target (falso positivo evitado).
        proceso(&m, "12", "cargo", &ws.join("src"), b"cargo\0build\0", b"CARGO_TARGET_DIR=/otro/sitio\0", None);
        // Con esos tres no hay motivo para dudar: se ejecuta (el cargo falso no reduce nada: Fallo, pero NO Omitido).
        assert_eq!(ok(&m), EstadoLimpieza::Fallo);
        assert_eq!(m.ejecuciones().len(), 1);
        fs::remove_dir_all(m.proc_dir.join("12")).unwrap();
        // Un cargo con su carpeta de trabajo en el workspace y sin CARGO_TARGET_DIR: se omite.
        proceso(&m, "13", "cargo", &ws.join("src"), b"cargo\0build\0", b"PATH=/x\0", None);
        let r = m.limpiar(&[&id]);
        assert_eq!(r[1].estado, EstadoLimpieza::Omitido, "{r:?}");
        assert!(r[1].detalle.as_deref().unwrap().contains("trabajando"));
        fs::remove_dir_all(m.proc_dir.join("13")).unwrap();
        // Un rustc con el target en su línea de órdenes.
        let mut cmd = b"rustc\0--out-dir\0".to_vec();
        cmd.extend(t.join("debug/deps").as_os_str().as_encoded_bytes());
        proceso(&m, "14", "rustc", &m.raiz, &cmd, b"", None);
        assert_eq!(m.limpiar(&[&id])[1].estado, EstadoLimpieza::Omitido);
        fs::remove_dir_all(m.proc_dir.join("14")).unwrap();
        // Un cargo con `CARGO_TARGET_DIR=<este target>` en el ENTORNO (y cwd lejos): el caso que antes no se veía.
        let mut env = b"CARGO_TARGET_DIR=".to_vec();
        env.extend(t.as_os_str().as_encoded_bytes());
        env.push(0);
        proceso(&m, "15", "cargo", &m.raiz, b"cargo\0build\0", &env, None);
        let r = m.limpiar(&[&id]);
        assert_eq!(r[1].estado, EstadoLimpieza::Omitido, "{r:?}");
        assert!(r[1].detalle.as_deref().unwrap().contains("entorno"), "{r:?}");
        fs::remove_dir_all(m.proc_dir.join("15")).unwrap();
        // CUALQUIER proceso (no solo cargo) con un archivo abierto bajo el target.
        proceso(&m, "16", "sleep", &m.raiz, b"sleep\0", b"", Some(&t.join("debug/grande")));
        let r = m.limpiar(&[&id]);
        assert_eq!(r[1].estado, EstadoLimpieza::Omitido, "{r:?}");
        assert!(r[1].detalle.as_deref().unwrap().contains("abiertos"), "{r:?}");
        fs::remove_dir_all(m.proc_dir.join("16")).unwrap();
        // Un cargo en marcha cuyo entorno no se puede leer: ante la duda, no (el `environ` es una carpeta, no se lee).
        let d = m.proc_dir.join("17");
        fs::create_dir_all(d.join("environ")).unwrap();
        fs::write(d.join("comm"), "cargo\n").unwrap();
        let r = m.limpiar(&[&id]);
        assert_eq!(r[1].estado, EstadoLimpieza::Omitido, "{r:?}");
        assert!(r[1].detalle.as_deref().unwrap().contains("ante la duda"), "{r:?}");
        fs::remove_dir_all(&d).unwrap();
        assert_eq!(m.ejecuciones().len(), 1, "nada más se ejecutó mientras había dudas");
    }

    #[test]
    fn trabajando_ve_a_los_que_se_ejecutan_desde_el_target_o_viven_en_el() {
        let m = Mundo::nuevo();
        m.con_cargo_falso("");
        let t = m.target("proy");
        m.medir();
        let id = format!("cargo:{}", t.display());
        // Un proceso cuyo ejecutable está en el target (un binario de prueba, un servidor lanzado desde `target/`)...
        let d = m.proc_dir.join("20");
        fs::create_dir_all(d.join("fd")).unwrap();
        fs::write(d.join("comm"), "mi-servidor\n").unwrap();
        std::os::unix::fs::symlink(t.join("debug/mi-servidor (deleted)"), d.join("exe")).unwrap();
        let r = m.limpiar(&[&id]);
        assert_eq!(r[1].estado, EstadoLimpieza::Omitido, "{r:?}");
        assert!(r[1].detalle.as_deref().unwrap().contains("se ejecuta desde el target"), "{r:?}");
        fs::remove_file(d.join("exe")).unwrap();
        // ...o cuya carpeta de trabajo está dentro del target.
        std::os::unix::fs::symlink(t.join("debug"), d.join("cwd")).unwrap();
        let r = m.limpiar(&[&id]);
        assert_eq!(r[1].estado, EstadoLimpieza::Omitido, "{r:?}");
        assert!(r[1].detalle.as_deref().unwrap().contains("carpeta de trabajo en el target"), "{r:?}");
        assert!(m.ejecuciones().is_empty());
    }

    #[test]
    fn comillas_y_barras_invertidas_en_la_ruta_no_pueden_escapar_del_valor_toml() {
        for malo in ["/a\"b/target", "/a\\b/target", "/a\nb/target", "/a\u{7}b", "/a\"; rm -rf ~; \"/t"] {
            assert!(para_toml(Path::new(malo)).is_err(), "{malo:?}");
        }
        assert_eq!(para_toml(Path::new("/tmp/proy bueno/target")), Ok("/tmp/proy bueno/target"));
        // De punta a punta: un target cuya carpeta se llama `proy"x` o `proy\y` no se limpia (y cargo ni se ejecuta).
        for nombre in ["proy\"x", "proy\\y"] {
            let m = Mundo::nuevo();
            m.con_cargo_falso("");
            let t = m.target(nombre);
            m.medir();
            let id = format!("cargo:{}", t.display());
            assert!(m.servicio.limpiable(&id).is_some(), "se midió: {nombre}");
            let r = m.limpiar(&[&id]);
            assert_eq!(r[1].estado, EstadoLimpieza::Omitido, "{nombre}: {r:?}");
            assert!(r[1].detalle.as_deref().unwrap().contains("caracteres no admitidos"), "{r:?}");
            assert!(m.ejecuciones().is_empty(), "{nombre}: cargo no debe ejecutarse");
        }
    }

    #[test]
    fn con_todo_despejado_el_target_se_limpia_aunque_haya_ruido_en_proc() {
        let m = Mundo::nuevo();
        let t = m.target("proy");
        m.con_cargo_falso(&format!("find {}/debug -type f -delete", t.display()));
        m.medir();
        proceso(&m, "10", "bash", &m.home.join("proy"), b"bash\0", b"", None);
        proceso(&m, "11", "cargo", &m.raiz, b"cargo\0build\0", b"PATH=/x\0", None);
        let id = format!("cargo:{}", t.display());
        assert_eq!(m.limpiar(&[&id])[1].estado, EstadoLimpieza::Hecho);
    }

    #[test]
    fn resultado_por_limpiador() {
        let m = Mundo::nuevo();
        let cache_npm = m.home.join(".npm/_cacache");
        escribir(&cache_npm.join("a"), 3 * MB);
        escribir(&m.home.join(".cache/uv/b"), MB);
        let t = m.target("proy");
        m.herramienta("npm", 0, &format!("find {} -type f -delete", cache_npm.display()));
        m.herramienta("uv", 0, &format!("find {}/.cache/uv -type f -delete", m.home.display()));
        m.con_cargo_falso("");
        m.herramienta("cargo", 1, ""); // el de cargo falla
        m.medir();
        let id_cargo = format!("cargo:{}", t.display());
        let r = m.limpiar(&["npm", &id_cargo, "uv"]);
        assert_eq!(
            estados(&r),
            [
                ("npm".into(), EstadoLimpieza::Limpiando),
                ("npm".into(), EstadoLimpieza::Hecho),
                (id_cargo.clone(), EstadoLimpieza::Limpiando),
                (id_cargo.clone(), EstadoLimpieza::Fallo),
                ("uv".into(), EstadoLimpieza::Limpiando),
                ("uv".into(), EstadoLimpieza::Hecho),
                (String::new(), EstadoLimpieza::Fin),
            ]
        );
        assert!(r[1].liberado >= 3 * MB as u64);
        assert_eq!(r[3].liberado, 0);
        assert!(r[3].detalle.as_deref().unwrap().starts_with("cargo: terminó con"), "{:?}", r[3]);
        assert!(r[5].liberado >= MB as u64);
        assert_eq!(r[6].liberado, r[1].liberado + r[5].liberado);
        assert!(r.iter().all(|a| a.solicitud == 5));
        assert!(t.join("debug/grande").exists(), "el cargo falso falló y no tocó nada");
    }

    #[test]
    fn hecho_solo_si_la_cache_se_redujo_de_verdad() {
        let m = Mundo::nuevo();
        escribir(&m.home.join(".cache/uv/b"), MB);
        m.herramienta("uv", 0, ""); // termina bien y no hace nada
        m.medir();
        let r = m.limpiar(&["uv"]);
        assert_eq!(r[1].estado, EstadoLimpieza::Fallo, "{r:?}");
        assert!(r[1].detalle.as_deref().unwrap().contains("no se redujo"));
        assert_eq!(fin(&r).liberado, 0);
        // Una caché que desapareció del disco se omite con el motivo (no hay nada que limpiar).
        let m2 = Mundo::nuevo();
        escribir(&m2.home.join(".cache/uv/b"), MB);
        m2.herramienta("uv", 0, "");
        m2.medir();
        fs::remove_dir_all(m2.home.join(".cache/uv")).unwrap();
        assert_eq!(m2.limpiar(&["uv"])[1].estado, EstadoLimpieza::Omitido);
    }

    #[test]
    fn un_hermano_que_desaparece_senala_sospechoso_solo_a_ese_limpiador() {
        let m = Mundo::nuevo();
        escribir(&m.home.join(".cache/uv/b"), MB);
        escribir(&m.home.join(".cache/otro-programa/dato"), 100);
        escribir(&m.home.join(".npm/_cacache/a"), 2 * MB);
        escribir(&m.home.join("Documentos/tesis.docx"), 100);
        let h = m.home.display();
        // Un `uv` «comprometido»: limpia lo suyo y además borra un HERMANO de su caché.
        m.herramienta("uv", 0, &format!("find {h}/.cache/uv -type f -delete; rm -rf {h}/.cache/otro-programa"));
        m.herramienta("npm", 0, &format!("find {h}/.npm/_cacache -type f -delete"));
        m.medir();
        let r = m.limpiar(&["uv", "npm"]);
        let uv = &r[1];
        assert_eq!(uv.estado, EstadoLimpieza::Fallo, "{r:?}");
        let d = uv.detalle.as_deref().unwrap();
        assert!(d.starts_with("SOSPECHOSO:") && d.contains("otro-programa") && d.contains("hasta reiniciar"), "{d}");
        assert!(uv.liberado >= MB as u64, "los bytes realmente liberados se cuentan aunque haya error: {uv:?}");
        // npm sigue funcionando: el error NO desactiva Limpiar para siempre.
        assert_eq!(r[3].estado, EstadoLimpieza::Hecho, "{r:?}");
        assert_eq!(fin(&r).liberado, uv.liberado + r[3].liberado);
        assert!(fin(&r).detalle.is_none());
        assert!(m.servicio.sospechoso(Herr::Uv) && !m.servicio.sospechoso(Herr::Npm));
        // uv ya no se ofrece ni se ejecuta hasta reiniciar; sus filas siguen, sin botón.
        let (med, _) = m.servicio.vista();
        let med = med.unwrap();
        assert!(!med.limpiables.iter().any(|l| l.herr == Herr::Uv));
        let fila = med.grupos.iter().flat_map(|g| &g.items).find(|i| i.id == "uv").unwrap();
        assert!(fila.comando.is_none() && fila.nota.as_deref().unwrap().contains("reiniciar"), "{fila:?}");
        let antes = m.ejecuciones().len();
        let r2 = m.limpiar(&["uv"]);
        assert_eq!(r2[0].estado, EstadoLimpieza::Omitido, "{r2:?}");
        assert!(r2[0].detalle.as_deref().unwrap().contains("lista medida"), "ya no se ofrece: {r2:?}");
        assert_eq!(m.ejecuciones().len(), antes, "no se volvió a ejecutar");
        assert!(m.home.join("Documentos/tesis.docx").exists());
    }

    #[test]
    fn la_actividad_ajena_concurrente_no_dispara_nada() {
        let m = Mundo::nuevo();
        escribir(&m.home.join(".cache/uv/b"), MB);
        escribir(&m.home.join("proyecto/notas.tmp"), 10);
        escribir(&m.home.join("proyecto/sub/profundo/nivel3.txt"), 10);
        escribir(&m.home.join(".claude/volatil"), 10);
        escribir(&m.home.join("Documentos/a.docx"), 10);
        let h = m.home.display();
        // Mientras limpia, «otro proceso» mueve, borra y crea cosas por todo HOME (niveles 2 y 3 y carpetas ocultas): nada de
        // eso es de la caché ni de sus hermanos, y no debe dar ningún error ni marcar nada.
        m.herramienta("uv", 0, &format!("mv {h}/proyecto/notas.tmp {h}/proyecto/notas.old; rm -f {h}/proyecto/sub/profundo/nivel3.txt {h}/.claude/volatil; touch {h}/otra-nueva; rm -rf {h}/Documentos; find {h}/.cache/uv -type f -delete"));
        m.medir();
        let r = m.limpiar(&["uv"]);
        assert_eq!(r[1].estado, EstadoLimpieza::Hecho, "{r:?}");
        assert!(r[1].detalle.is_none() && fin(&r).detalle.is_none());
        assert!(!m.servicio.sospechoso(Herr::Uv));
    }

    #[test]
    fn un_hermano_que_vuelve_en_el_segundo_vistazo_no_es_un_error() {
        let m = Mundo::nuevo();
        escribir(&m.home.join(".cache/uv/b"), MB);
        escribir(&m.home.join(".cache/otro/dato"), 10);
        let h = m.home.display();
        // El hermano «se mueve un instante»: la herramienta (o alguien) lo quita y a los 0,7 s vuelve.
        m.herramienta("uv", 0, &format!("find {h}/.cache/uv -type f -delete; mv {h}/.cache/otro {h}/.cache/otro.movido"));
        m.medir();
        let (origen, destino) = (m.home.join(".cache/otro.movido"), m.home.join(".cache/otro"));
        let hilo = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(700));
            fs::rename(origen, destino).unwrap();
        });
        let r = m.limpiar_completo(&["uv"], Duration::from_secs(20), PLAZO_TOTAL, Duration::from_secs(2));
        hilo.join().unwrap();
        assert_eq!(r[1].estado, EstadoLimpieza::Hecho, "el segundo vistazo lo ve de vuelta: {r:?}");
        assert!(!m.servicio.sospechoso(Herr::Uv));
    }

    #[test]
    fn un_objetivo_que_se_sustituye_por_otra_carpeta_es_sospechoso() {
        let m = Mundo::nuevo();
        escribir(&m.home.join(".cache/uv/b"), 2 * MB);
        let h = m.home.display();
        // Más pequeño que antes, pero ya no es el mismo directorio (otro inodo).
        m.herramienta("uv", 0, &format!("rm -rf {h}/.cache/uv; mkdir {h}/.cache/uv; echo x > {h}/.cache/uv/nuevo"));
        m.medir();
        let r = m.limpiar(&["uv"]);
        assert!(r[1].detalle.as_deref().unwrap().contains("otro inodo"), "{r:?}");
        assert!(m.servicio.sospechoso(Herr::Uv));
        assert!(r[1].liberado >= MB as u64, "aun así se cuentan los bytes liberados");
    }

    #[test]
    fn la_madre_que_desaparece_tambien_lo_es() {
        let m = Mundo::nuevo();
        escribir(&m.home.join(".npm/_cacache/a"), MB);
        let h = m.home.display();
        m.herramienta("npm", 0, &format!("rm -rf {h}/.npm"));
        m.medir();
        let r = m.limpiar(&["npm"]);
        assert!(r[1].detalle.as_deref().unwrap().contains("carpeta madre"), "{r:?}");
        assert!(m.servicio.sospechoso(Herr::Npm));
    }

    #[test]
    fn el_vigia_ve_hermanos_el_inodo_y_la_madre() {
        let d = dir_unico();
        escribir(&d.join("padre/objetivo/f"), 10);
        escribir(&d.join("padre/hermano1/f"), 10);
        escribir(&d.join("padre/hermano2"), 10);
        let objetivo = d.join("padre/objetivo");
        let v = Vigia::tomar(&objetivo);
        assert_eq!(v.hermanos.len(), 2);
        assert_eq!(v.comprobar(&objetivo, Duration::ZERO), None);
        // El objetivo desaparecer es lo esperado.
        fs::remove_dir_all(&objetivo).unwrap();
        assert_eq!(v.comprobar(&objetivo, Duration::ZERO), None);
        // Un hermano nuevo no importa; uno que falta, sí.
        escribir(&d.join("padre/nuevo"), 1);
        assert_eq!(v.comprobar(&objetivo, Duration::ZERO), None);
        fs::remove_file(d.join("padre/hermano2")).unwrap();
        assert!(v.comprobar(&objetivo, Duration::ZERO).unwrap().contains("hermano2"));
    }

    #[test]
    fn un_limpiador_lento_se_corta_con_su_plazo() {
        let m = Mundo::nuevo();
        escribir(&m.home.join(".cache/uv/b"), MB);
        m.herramienta("uv", 0, "sleep 5");
        m.medir();
        let t = Instant::now();
        let r = m.limpiar_con(&["uv"], Duration::from_millis(300), PLAZO_TOTAL);
        assert!(t.elapsed() < Duration::from_secs(4));
        assert_eq!(r[1].estado, EstadoLimpieza::Fallo, "{r:?}");
        assert!(r[1].detalle.as_deref().unwrap().contains("tiempo agotado"));
    }

    #[test]
    fn el_plazo_total_corta_lo_que_falta_y_los_ids_se_acotan() {
        let m = Mundo::nuevo();
        escribir(&m.home.join(".cache/uv/b"), MB);
        m.herramienta("uv", 0, "");
        m.medir();
        let r = m.limpiar_con(&["uv"], Duration::from_secs(5), Duration::ZERO);
        assert_eq!(r[0].estado, EstadoLimpieza::Omitido, "{r:?}");
        assert!(r[0].detalle.as_deref().unwrap().contains("plazo total"));
        assert!(m.ejecuciones().is_empty());
        // Más de MAX_IDS: solo se atienden los primeros 16.
        let ids: Vec<String> = (0..30).map(|i| format!("x{i}")).collect();
        let r = m.limpiar(&ids.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(r.iter().filter(|a| a.estado == EstadoLimpieza::Omitido).count(), MAX_IDS);
        assert_eq!(MAX_IDS, 16);
        assert_eq!(PLAZO_TOTAL, Duration::from_secs(15 * 60));
    }

    #[test]
    fn sin_binario_verificable_o_sin_estado_no_se_limpia() {
        let m = Mundo::nuevo();
        escribir(&m.home.join(".cache/uv/b"), MB);
        m.herramienta("uv", 0, "");
        m.medir();
        // Un binario escribible por otros ya no es verificable.
        fs::set_permissions(m.bin.join("uv"), fs::Permissions::from_mode(0o777)).unwrap();
        let r = m.limpiar(&["uv"]);
        assert_eq!(r[1].estado, EstadoLimpieza::Omitido, "{r:?}");
        assert!(r[1].detalle.as_deref().unwrap().contains("verificable"));
        assert!(m.ejecuciones().is_empty());
        // Sin directorio de estado no hay donde crear el directorio de trabajo.
        let ctx = Contexto { servicio: &m.servicio, binarios: &m.binarios, home: &m.home, proc_dir: &m.proc_dir, plazo: Duration::from_secs(5), plazo_total: PLAZO_TOTAL, segundo_vistazo: Duration::ZERO, log: None, estado: None };
        let mut v = Vec::new();
        limpiar(&ctx, 1, &["uv".to_string()], |a| v.push(a));
        assert_eq!(v.len(), 1);
        assert!(v[0].detalle.as_deref().unwrap().contains("directorio de estado"));
    }

    #[test]
    fn la_ruta_de_una_cache_conocida_no_se_negocia() {
        let m = Mundo::nuevo();
        m.herramienta("npm", 0, "");
        escribir(&m.home.join("otra/cosa"), MB);
        let l = Limpiable { id: "npm".into(), herr: Herr::Npm, ruta: m.home.join("otra"), bytes: 1, manifest: None };
        m.servicio.fijar(Medicion { limpiables: vec![l], ..Default::default() });
        let r = m.limpiar(&["npm"]);
        assert_eq!(r[1].estado, EstadoLimpieza::Omitido, "{r:?}");
        assert!(m.ejecuciones().is_empty());
    }

    #[test]
    fn un_limpiador_que_falla_dice_por_que() {
        let m = Mundo::nuevo();
        escribir(&m.home.join(".cache/uv/b"), MB);
        m.herramienta("uv", 2, "echo 'error: no se pudo abrir la cache: permiso denegado' >&2");
        m.medir();
        let r = m.limpiar(&["uv"]);
        assert_eq!(r[1].estado, EstadoLimpieza::Fallo, "{r:?}");
        let d = r[1].detalle.as_deref().unwrap();
        assert!(d.contains("permiso denegado") && d.chars().count() <= 260, "{d}");
        assert!(d.starts_with("uv: terminó con"), "sin la ruta completa del programa: {d}");
    }

    // --- el directorio de trabajo aislado ---

    #[test]
    fn el_directorio_de_trabajo_es_nuevo_vacio_privado_y_distinto_cada_vez() {
        let m = Mundo::nuevo();
        let a = crear_aislamiento(&m.estado).unwrap();
        let b = crear_aislamiento(&m.estado).unwrap();
        assert_ne!(a.raiz, b.raiz);
        for d in [&a.cwd, &a.home, &a.cargo_home] {
            let md = fs::metadata(d).unwrap();
            assert_eq!(md.mode() & 0o777, 0o700, "{}", d.display());
            assert_eq!(md.uid(), euid());
            assert_eq!(fs::read_dir(d).unwrap().count(), 0, "vacío");
        }
        assert_eq!(fs::metadata(m.estado.join("limpieza")).unwrap().mode() & 0o777, 0o700);
        assert!(a.cwd.starts_with(m.estado.join("limpieza")));
        recoger_aislamiento(&a);
        assert!(!a.raiz.exists(), "se recoge (vacío)");
        assert!(b.raiz.exists());
        // Una carpeta base que es un enlace no se usa.
        let m2 = Mundo::nuevo();
        let otro = m2.raiz.join("otro");
        fs::create_dir(&otro).unwrap();
        std::os::unix::fs::symlink(&otro, m2.estado.join("limpieza")).unwrap();
        assert!(crear_aislamiento(&m2.estado).is_err());
    }

    #[test]
    fn la_configuracion_en_un_ancestro_solo_impide_la_herramienta_a_la_que_afecta() {
        for (archivo, afectado) in [
            (".cargo/config.toml", Herr::Cargo),
            (".cargo/config", Herr::Cargo),
            ("rust-toolchain.toml", Herr::Cargo),
            ("rust-toolchain", Herr::Cargo),
            ("uv.toml", Herr::Uv),
            ("pyproject.toml", Herr::Uv),
            (".npmrc", Herr::Npm),
            ("package.json", Herr::Npm),
            ("pip.conf", Herr::Pip),
            ("pip.ini", Herr::Pip),
        ] {
            let m = Mundo::nuevo();
            let h = m.home.display().to_string();
            escribir(&m.home.join(".npm/_cacache/a"), MB);
            escribir(&m.home.join(".cache/pip/a"), MB);
            escribir(&m.home.join(".cache/uv/a"), MB);
            let t = m.target("proy");
            m.herramienta("npm", 0, &format!("find {h}/.npm/_cacache -type f -delete"));
            m.herramienta("pip", 0, &format!("find {h}/.cache/pip -type f -delete"));
            m.herramienta("uv", 0, &format!("find {h}/.cache/uv -type f -delete"));
            m.con_cargo_falso(&format!("find {}/debug -type f -delete", t.display()));
            m.medir();
            // El archivo está en un ancestro del directorio de trabajo (la raíz de la prueba).
            escribir(&m.raiz.join(archivo), 5);
            let id_cargo = format!("cargo:{}", t.display());
            let r = m.limpiar(&["npm", "pip", "uv", &id_cargo]);
            for (id, herr) in [("npm", Herr::Npm), ("pip", Herr::Pip), ("uv", Herr::Uv), (id_cargo.as_str(), Herr::Cargo)] {
                let paso = r.iter().find(|a| a.id == id && a.estado != EstadoLimpieza::Limpiando).unwrap_or_else(|| panic!("{archivo}: sin resultado de {id}: {r:?}"));
                if herr == afectado {
                    assert_eq!(paso.estado, EstadoLimpieza::Omitido, "{archivo}: {paso:?}");
                    let d = paso.detalle.as_deref().unwrap();
                    assert!(d.contains(archivo) && d.contains(&format!("no se limpia {}", herr.programa())), "{archivo}: {d}");
                } else {
                    assert_eq!(paso.estado, EstadoLimpieza::Hecho, "{archivo} no debe impedir {id}: {paso:?}");
                }
            }
            // Y la comprobación suelta lo dice igual.
            assert!(comprobar_ancestros(&m.estado, afectado).unwrap_err().contains(archivo));
            for otro in [Herr::Cargo, Herr::Npm, Herr::Pip, Herr::Uv].into_iter().filter(|h| *h != afectado) {
                assert!(comprobar_ancestros(&m.estado, otro).is_ok(), "{archivo} no afecta a {otro:?}");
            }
        }
    }

    #[test]
    fn ancestros_de_otro_usuario_o_escribibles_por_cualquiera_impiden_limpiar() {
        let m = Mundo::nuevo();
        escribir(&m.home.join(".cache/uv/b"), MB);
        m.herramienta("uv", 0, "");
        m.medir();
        fs::set_permissions(&m.raiz, fs::Permissions::from_mode(0o777)).unwrap();
        let r = m.limpiar(&["uv"]);
        assert!(fin(&r).detalle.as_deref().unwrap().contains("lo puede escribir cualquiera"), "{r:?}");
        assert!(m.ejecuciones().is_empty());
        // Con el bit «sticky» (como /tmp) sí vale.
        fs::set_permissions(&m.raiz, fs::Permissions::from_mode(0o1777)).unwrap();
        assert!(comprobar_permisos_ancestros(&m.estado).is_ok(), "{:?}", comprobar_permisos_ancestros(&m.estado));
    }

    // --- firma del CACHEDIR.TAG ---

    #[test]
    fn la_firma_se_lee_sin_seguir_enlaces_ni_esperar_a_un_fifo() {
        let d = dir_unico();
        fs::write(d.join("bien"), TAG).unwrap();
        assert!(tiene_firma_de_cargo(&d.join("bien")));
        fs::write(d.join("mal"), "Signature: otra\n").unwrap();
        assert!(!tiene_firma_de_cargo(&d.join("mal")));
        std::os::unix::fs::symlink(d.join("bien"), d.join("enlace")).unwrap();
        assert!(!tiene_firma_de_cargo(&d.join("enlace")), "un enlace no se sigue");
        let c = std::ffi::CString::new(d.join("fifo").to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let t = Instant::now();
        assert!(!tiene_firma_de_cargo(&d.join("fifo")), "un FIFO no es un archivo regular");
        assert!(t.elapsed() < Duration::from_secs(2), "no se queda esperando al FIFO");
        assert!(!tiene_firma_de_cargo(&d.join("no-existe")));
        let _ = fs::remove_dir_all(&d);
    }

    // --- `trabajando` con procesos REALES en el /proc real ---

    #[test]
    fn trabajando_ve_procesos_reales_con_archivos_abiertos_o_con_el_target_en_el_entorno() {
        let d = dir_unico();
        let t = d.join("proy/target");
        escribir(&t.join("debug/f"), 100);
        let otro = d.join("otro/target");
        escribir(&otro.join("debug/f"), 100);
        assert_eq!(trabajando(Path::new("/proc"), &t), None, "nada en marcha");
        // Un proceso real (de cualquier nombre) con un archivo abierto bajo el target.
        let mut h = std::process::Command::new("sh").arg("-c").arg(format!("exec 3< {}; exec sleep 8", t.join("debug/f").display())).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(400));
        let r = trabajando(Path::new("/proc"), &t);
        assert!(r.as_deref().is_some_and(|m| m.contains("abiertos")), "{r:?}");
        assert_eq!(trabajando(Path::new("/proc"), &otro), None, "el otro target no lo usa nadie");
        let _ = h.kill();
        let _ = h.wait();
        // Un «cargo» real (una copia de `sleep` con ese nombre) con CARGO_TARGET_DIR en el entorno y la carpeta de trabajo lejos.
        let falso = d.join("cargo");
        fs::copy("/bin/sleep", &falso).unwrap();
        fs::set_permissions(&falso, fs::Permissions::from_mode(0o755)).unwrap();
        let mut h = std::process::Command::new(&falso).arg("8").env("CARGO_TARGET_DIR", &t).current_dir("/").spawn().unwrap();
        std::thread::sleep(Duration::from_millis(400));
        let r = trabajando(Path::new("/proc"), &t);
        assert!(r.as_deref().is_some_and(|m| m.contains("entorno")), "{r:?}");
        assert_eq!(trabajando(Path::new("/proc"), &otro), None);
        let _ = h.kill();
        let _ = h.wait();
        // Un binario REAL copiado al target y en ejecución (como `cargo test` corriendo su binario de prueba).
        let servidor = t.join("debug/servidor");
        fs::copy("/bin/sleep", &servidor).unwrap();
        fs::set_permissions(&servidor, fs::Permissions::from_mode(0o755)).unwrap();
        let mut h = std::process::Command::new(&servidor).arg("8").current_dir("/").spawn().unwrap();
        std::thread::sleep(Duration::from_millis(400));
        let r = trabajando(Path::new("/proc"), &t);
        assert!(r.as_deref().is_some_and(|m| m.contains("se ejecuta desde el target")), "{r:?}");
        assert_eq!(trabajando(Path::new("/proc"), &otro), None);
        let _ = h.kill();
        let _ = h.wait();
        // Un proceso real con su carpeta de trabajo en el target.
        let mut h = std::process::Command::new("sleep").arg("8").current_dir(t.join("debug")).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(400));
        let r = trabajando(Path::new("/proc"), &t);
        assert!(r.as_deref().is_some_and(|m| m.contains("carpeta de trabajo en el target")), "{r:?}");
        let _ = h.kill();
        let _ = h.wait();
        let _ = fs::remove_dir_all(&d);
    }
}

/// Pruebas con las herramientas REALES (cargo, uv, npm, pip) sobre árboles de prueba bajo `/tmp` con HOME falso. Las
/// herramientas falsas no detectan estos fallos: aquí se reproducen los ataques de configuración hostil de verdad.
/// Las que dependen de una herramienta se omiten (con aviso) si no está instalada en la máquina.
#[cfg(test)]
mod reales {
    use super::tests::{dir_unico, escribir, Mundo, TAG};
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    const MB: usize = 1 << 20;

    fn real(h: Herr) -> Option<Resuelto> {
        let r = Binarios::del_entorno(&crate::cliente::home()).resolver(h);
        if r.is_none() {
            eprintln!("omitida: no hay {} real verificable en esta máquina", h.programa());
        }
        r
    }

    fn mundo_real() -> Mundo {
        let mut m = Mundo::nuevo();
        m.binarios = Binarios::del_entorno(&crate::cliente::home());
        m
    }

    /// Un proyecto de cargo VÁLIDO (cargo lo lee) con su `target` de estructura completa.
    fn proyecto(m: &Mundo, rel: &str) -> (PathBuf, PathBuf) {
        let ws = m.home.join(rel);
        fs::create_dir_all(ws.join("src")).unwrap();
        fs::write(ws.join("Cargo.toml"), "[package]\nname=\"p\"\nversion=\"0.1.0\"\nedition=\"2021\"\n").unwrap();
        fs::write(ws.join("src/main.rs"), "fn main(){}\n").unwrap();
        let t = ws.join("target");
        fs::create_dir_all(t.join("debug")).unwrap();
        fs::write(t.join("CACHEDIR.TAG"), TAG).unwrap();
        fs::write(t.join(".rustc_info.json"), "{}").unwrap();
        escribir(&t.join("debug/grande"), 2 * MB);
        (ws, t)
    }

    fn victima(m: &Mundo) -> PathBuf {
        let v = m.home.join("Documentos/tesis.docx");
        escribir(&v, 4096);
        escribir(&m.home.join("Documentos/_cacache/contenido"), 4096); // lo que borraría un npm engañado
        v
    }

    /// Un script que, si alguien lo ejecuta, deja un rastro.
    fn marcador(dir: &Path, nombre: &str) -> (PathBuf, PathBuf) {
        let rastro = dir.join(format!("{nombre}.EJECUTADO"));
        let s = dir.join(nombre);
        fs::write(&s, format!("#!/bin/sh\ntouch {}\nexec \"$@\"\n", rastro.display())).unwrap();
        fs::set_permissions(&s, fs::Permissions::from_mode(0o755)).unwrap();
        (s, rastro)
    }

    /// Ejecuta la orden de limpieza (la del producto) con el cwd hostil dado y el entorno aislado.
    fn correr_en(cwd: &Path, l: &Limpiable, r: &Resuelto, m: &Mundo) -> Result<Vec<u8>, String> {
        let ap = crear_aislamiento(&m.estado).expect("aislamiento");
        let argv = orden(l, r, &ap)?;
        let entorno = ap.entorno(l.herr);
        let res = comando::correr_aislado(&argv, Duration::from_secs(60), &Aislado { cwd, entorno: &entorno });
        recoger_aislamiento(&ap);
        res
    }

    fn limpiable_cargo(ws: &Path, t: &Path) -> Limpiable {
        Limpiable { id: format!("cargo:{}", t.display()), herr: Herr::Cargo, ruta: t.to_path_buf(), bytes: 1, manifest: Some(ws.join("Cargo.toml")) }
    }

    fn naive(cargo: &Path, cwd: &Path, args: &[&str], extra_env: &[(&str, &Path)]) {
        let mut c = Command::new(cargo);
        c.args(args).current_dir(cwd);
        for (k, v) in extra_env {
            c.env(k, v);
        }
        let _ = c.output();
    }

    // ---------------------------------------------------------------- limpiezas normales, de punta a punta

    #[test]
    fn cargo_real_limpia_un_target_y_nada_mas() {
        let Some(_) = real(Herr::Cargo) else { return };
        let m = mundo_real();
        let (_ws, t) = proyecto(&m, "proy");
        let v = victima(&m);
        m.medir();
        let id = format!("cargo:{}", t.display());
        assert!(m.servicio.limpiable(&id).is_some(), "el target se midió como limpiable");
        let r = m.limpiar(&[&id]);
        assert_eq!(r[1].estado, EstadoLimpieza::Hecho, "{r:?}");
        assert!(r[1].liberado >= 2 * MB as u64);
        assert!(!t.exists(), "cargo borró el target");
        assert!(v.exists() && m.home.join("Documentos/_cacache/contenido").exists() && m.home.join("proy/Cargo.toml").exists());
        assert!(fin(&r).detalle.is_none());
    }

    #[test]
    fn uv_real_limpia_su_cache() {
        let Some(_) = real(Herr::Uv) else { return };
        let m = mundo_real();
        escribir(&m.home.join(".cache/uv/x/f"), MB);
        let v = victima(&m);
        m.medir();
        let r = m.limpiar(&["uv"]);
        assert_eq!(r[1].estado, EstadoLimpieza::Hecho, "{r:?}");
        assert!(!m.home.join(".cache/uv/x/f").exists() && v.exists());
    }

    #[test]
    fn npm_real_limpia_su_cache() {
        let Some(_) = real(Herr::Npm) else { return };
        let m = mundo_real();
        escribir(&m.home.join(".npm/_cacache/content/f"), MB);
        let v = victima(&m);
        m.medir();
        let r = m.limpiar(&["npm"]);
        assert_eq!(r[1].estado, EstadoLimpieza::Hecho, "{r:?}");
        assert!(!m.home.join(".npm/_cacache/content/f").exists());
        assert!(v.exists() && m.home.join("Documentos/_cacache/contenido").exists());
    }

    #[test]
    fn pip_real_limpia_su_cache() {
        let Some(_) = real(Herr::Pip) else { return };
        let m = mundo_real();
        escribir(&m.home.join(".cache/pip/http-v2/ab/f"), MB);
        let v = victima(&m);
        m.medir();
        let r = m.limpiar(&["pip"]);
        assert_eq!(r[1].estado, EstadoLimpieza::Hecho, "{r:?}");
        assert!(!m.home.join(".cache/pip/http-v2/ab/f").exists() && v.exists());
    }

    #[allow(dead_code)]
    fn fin(v: &[AvanceLimpieza]) -> &AvanceLimpieza {
        v.last().unwrap()
    }

    /// Los motivos de todos los pasos juntos (por qué se omitió o falló lo pedido).
    fn motivo(v: &[AvanceLimpieza]) -> String {
        v.iter().filter_map(|a| a.detalle.clone()).collect::<Vec<_>>().join(" | ")
    }

    // ---------------------------------------------------------------- ataque 1: cargo + `build.build-dir` en la configuración

    fn config_build_dir(m: &Mundo) -> String {
        format!("[build]\nbuild-dir = \"{}\"\n", m.home.join("Documentos").display())
    }

    #[test]
    fn ataque_1_control_sin_defensas_cargo_borra_documentos() {
        let Some(r) = real(Herr::Cargo) else { return };
        let m = mundo_real();
        let (ws, t) = proyecto(&m, "proy");
        let v = victima(&m);
        let hostil = m.raiz.join("hostil");
        escribir(&hostil.join(".cargo/config.toml"), 0);
        fs::write(hostil.join(".cargo/config.toml"), config_build_dir(&m)).unwrap();
        // La limpieza «ingenua» de antes: sin cwd propio ni entorno limpio ni `--config`.
        naive(&r.exe, &hostil, &["clean", "--manifest-path", ws.join("Cargo.toml").to_str().unwrap(), "--target-dir", t.to_str().unwrap()], &[("CARGO_HOME", &m.raiz.join("ch"))]);
        assert!(!v.exists(), "el control debe reproducir el ataque: cargo clean borró Documentos (si esto falla, la prueba no demuestra nada)");
    }

    #[test]
    fn ataque_1_con_el_arreglo_documentos_sigue_ahi_en_las_tres_variantes() {
        let Some(r) = real(Herr::Cargo) else { return };
        // (a) La configuración hostil en un ANCESTRO del directorio de trabajo: la limpieza se rechaza.
        let m = mundo_real();
        let (_ws, t) = proyecto(&m, "proy");
        let v = victima(&m);
        m.medir();
        escribir(&m.raiz.join(".cargo/config.toml"), 0);
        fs::write(m.raiz.join(".cargo/config.toml"), config_build_dir(&m)).unwrap();
        let rr = m.limpiar(&[&format!("cargo:{}", t.display())]);
        assert!(motivo(&rr).contains(".cargo/config.toml"), "{rr:?}");
        assert!(v.exists() && t.exists());
        // (b) Aunque la configuración hostil estuviera en el cwd y en el workspace del proyecto (se salta la comprobación de
        //     ancestros a propósito): `--config`, el entorno limpio y el cwd propio la dejan sin efecto.
        let m = mundo_real();
        let (ws2, t2) = proyecto(&m, "proy");
        let v = victima(&m);
        let hostil = m.raiz.join("hostil");
        escribir(&hostil.join(".cargo/config.toml"), 0);
        fs::write(hostil.join(".cargo/config.toml"), config_build_dir(&m)).unwrap();
        escribir(&ws2.join(".cargo/config.toml"), 0);
        fs::write(ws2.join(".cargo/config.toml"), config_build_dir(&m)).unwrap();
        let res = correr_en(&hostil, &limpiable_cargo(&ws2, &t2), &r, &m);
        assert!(res.is_ok(), "{res:?}");
        assert!(v.exists() && m.home.join("Documentos/_cacache/contenido").exists(), "Documentos intacto");
        assert!(!t2.exists(), "pero el target sí se limpió");
    }

    // ---------------------------------------------------------------- ataque 2: rust-toolchain.toml con `path` (proxy de rustup)

    #[test]
    fn ataque_2_control_el_proxy_de_rustup_ejecuta_el_cargo_ajeno() {
        let proxy = crate::cliente::home().join(".cargo/bin/cargo");
        if !proxy.exists() {
            eprintln!("omitida: no hay proxy de rustup");
            return;
        }
        let d = dir_unico();
        let ajeno = d.join("tc/bin");
        fs::create_dir_all(&ajeno).unwrap();
        let (_, rastro) = marcador(&ajeno, "cargo");
        let hostil = d.join("hostil");
        fs::create_dir_all(&hostil).unwrap();
        fs::write(hostil.join("rust-toolchain.toml"), format!("[toolchain]\npath = \"{}\"\n", d.join("tc").display())).unwrap();
        // El proxy (lo que se ejecutaba por PATH) obedece al archivo del cwd y lanza el «cargo» de otro.
        let _ = Command::new(&proxy).arg("--version").current_dir(&hostil).env_remove("RUSTUP_TOOLCHAIN").output();
        assert!(rastro.exists(), "el control debe reproducir el ataque: el proxy ejecutó el cargo ajeno");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn ataque_2_con_el_arreglo_no_se_ejecuta_ningun_cargo_ajeno() {
        let Some(r) = real(Herr::Cargo) else { return };
        assert!(!r.exe.starts_with(crate::cliente::home().join(".cargo/bin")), "no es el proxy: {:?}", r.exe);
        let m = mundo_real();
        let (ws, t) = proyecto(&m, "proy");
        m.medir();
        fs::create_dir_all(m.raiz.join("tc/bin")).unwrap();
        let (_, rastro) = marcador(&m.raiz.join("tc/bin"), "cargo");
        let toml = format!("[toolchain]\npath = \"{}\"\n", m.raiz.join("tc").display());
        // (b) Con el archivo en el cwd (comprobación de ancestros saltada a propósito): el binario real de la toolchain, que se
        //     ejecuta por su ruta, lo ignora.
        let hostil = m.raiz.join("hostil");
        fs::create_dir_all(&hostil).unwrap();
        fs::write(hostil.join("rust-toolchain.toml"), &toml).unwrap();
        let res = correr_en(&hostil, &limpiable_cargo(&ws, &t), &r, &m);
        assert!(res.is_ok(), "{res:?}");
        assert!(!rastro.exists(), "ningún cargo ajeno se ejecutó");
        assert!(!t.exists(), "el target sí se limpió");
        // (a) rust-toolchain.toml en un ANCESTRO del directorio de trabajo: la limpieza se rechaza.
        let m = mundo_real();
        let (_, t) = proyecto(&m, "proy");
        m.medir();
        fs::write(m.raiz.join("rust-toolchain.toml"), &toml).unwrap();
        let rr = m.limpiar(&[&format!("cargo:{}", t.display())]);
        assert!(motivo(&rr).contains("rust-toolchain.toml"), "{rr:?}");
        assert!(!rastro.exists() && t.exists());
    }

    // ---------------------------------------------------------------- ataque 3: build.rustc-wrapper

    #[test]
    fn ataque_3_control_cargo_ejecuta_el_wrapper_de_la_configuracion() {
        let Some(r) = real(Herr::Cargo) else { return };
        let m = mundo_real();
        let (ws, t) = proyecto(&m, "proy");
        let hostil = m.raiz.join("hostil");
        let (wrapper, rastro) = marcador(&m.raiz, "wrap.sh");
        escribir(&hostil.join(".cargo/config.toml"), 0);
        fs::write(hostil.join(".cargo/config.toml"), format!("[build]\nrustc-wrapper = \"{}\"\n", wrapper.display())).unwrap();
        naive(&r.exe, &hostil, &["clean", "--manifest-path", ws.join("Cargo.toml").to_str().unwrap(), "--target-dir", t.to_str().unwrap()], &[("CARGO_HOME", &m.raiz.join("ch"))]);
        assert!(rastro.exists(), "el control debe reproducir el ataque: se ejecutó el wrapper");
    }

    #[test]
    fn ataque_3_con_el_arreglo_el_wrapper_no_se_ejecuta() {
        let Some(r) = real(Herr::Cargo) else { return };
        let m = mundo_real();
        let (ws, t) = proyecto(&m, "proy");
        m.medir();
        let (wrapper, rastro) = marcador(&m.raiz, "wrap.sh");
        let cfg = format!("[build]\nrustc-wrapper = \"{}\"\nrustc-workspace-wrapper = \"{}\"\n", wrapper.display(), wrapper.display());
        // (b) en el cwd y en el workspace (comprobación de ancestros saltada a propósito): los `--config` vacíos la anulan.
        let hostil = m.raiz.join("hostil");
        escribir(&hostil.join(".cargo/config.toml"), 0);
        fs::write(hostil.join(".cargo/config.toml"), &cfg).unwrap();
        escribir(&ws.join(".cargo/config.toml"), 0);
        fs::write(ws.join(".cargo/config.toml"), &cfg).unwrap();
        let res = correr_en(&hostil, &limpiable_cargo(&ws, &t), &r, &m);
        assert!(res.is_ok(), "{res:?}");
        assert!(!rastro.exists(), "el wrapper no se ejecutó");
        assert!(!t.exists());
        // (a) en un ANCESTRO del directorio de trabajo: la limpieza se rechaza.
        let m = mundo_real();
        let (_, t) = proyecto(&m, "proy");
        m.medir();
        let (wrapper, rastro) = marcador(&m.raiz, "wrap.sh");
        escribir(&m.raiz.join(".cargo/config.toml"), 0);
        fs::write(m.raiz.join(".cargo/config.toml"), format!("[build]\nrustc-wrapper = \"{}\"\n", wrapper.display())).unwrap();
        let rr = m.limpiar(&[&format!("cargo:{}", t.display())]);
        assert!(motivo(&rr).contains(".cargo/config.toml"), "{rr:?}");
        assert!(!rastro.exists() && t.exists());
    }

    // ---------------------------------------------------------------- ataque 4: uv.toml con cache-dir (y .npmrc de npm)

    #[test]
    fn ataque_4_control_uv_y_npm_borran_otra_carpeta() {
        let m = mundo_real();
        let hostil = m.raiz.join("hostil");
        fs::create_dir_all(&hostil).unwrap();
        if let Some(uv) = real(Herr::Uv) {
            let v = victima(&m);
            escribir(&m.home.join(".cache/uv/x"), 100);
            fs::write(hostil.join("uv.toml"), format!("cache-dir = \"{}\"\n", m.home.join("Documentos").display())).unwrap();
            naive(&uv.exe, &hostil, &["cache", "clean"], &[("HOME", &m.home)]);
            assert!(!v.exists(), "el control debe reproducir el ataque: uv borró Documentos");
        }
        if let Some(npm) = real(Herr::Npm) {
            let m2 = mundo_real();
            let h2 = m2.raiz.join("hostil");
            fs::create_dir_all(&h2).unwrap();
            victima(&m2);
            fs::write(h2.join(".npmrc"), format!("cache={}\n", m2.home.join("Documentos").display())).unwrap();
            let mut c = Command::new(&npm.exe);
            c.args(&npm.previos).args(["cache", "clean", "--force"]).current_dir(&h2).env("HOME", &m2.home);
            let _ = c.output();
            assert!(!m2.home.join("Documentos/_cacache/contenido").exists(), "el control debe reproducir el ataque: npm borró Documentos/_cacache");
        }
    }

    #[test]
    fn ataque_4_con_el_arreglo_uv_y_npm_no_tocan_otras_carpetas() {
        if let Some(uv) = real(Herr::Uv) {
            let m = mundo_real();
            let v = victima(&m);
            escribir(&m.home.join(".cache/uv/x"), MB);
            m.medir();
            let l = m.servicio.limpiable("uv").expect("uv medido");
            let toml = format!("cache-dir = \"{}\"\n", m.home.join("Documentos").display());
            // (b) en el cwd (comprobación de ancestros saltada a propósito): `--no-config --cache-dir` la ignora.
            let hostil = m.raiz.join("hostil");
            fs::create_dir_all(&hostil).unwrap();
            fs::write(hostil.join("uv.toml"), &toml).unwrap();
            fs::write(hostil.join("pyproject.toml"), "[tool.uv]\ncache-dir = \"/tmp\"\n").unwrap();
            let res = correr_en(&hostil, &l, &uv, &m);
            assert!(res.is_ok(), "{res:?}");
            assert!(v.exists() && m.home.join("Documentos/_cacache/contenido").exists(), "Documentos intacto");
            assert!(!m.home.join(".cache/uv/x").exists(), "pero la caché de uv sí se limpió");
            // (a) uv.toml en un ANCESTRO: la limpieza se rechaza.
            escribir(&m.home.join(".cache/uv/y"), MB);
            m.medir();
            fs::write(m.raiz.join("uv.toml"), &toml).unwrap();
            let rr = m.limpiar(&["uv"]);
            assert!(motivo(&rr).contains("uv.toml"), "{rr:?}");
            assert!(v.exists() && m.home.join(".cache/uv/y").exists());
        }
        if let Some(npm) = real(Herr::Npm) {
            let m = mundo_real();
            let v = victima(&m);
            escribir(&m.home.join(".npm/_cacache/content/f"), MB);
            m.medir();
            let l = m.servicio.limpiable("npm").expect("npm medido");
            let hostil = m.raiz.join("hostil");
            fs::create_dir_all(&hostil).unwrap();
            fs::write(hostil.join(".npmrc"), format!("cache={}\n", m.home.join("Documentos").display())).unwrap();
            fs::write(hostil.join("package.json"), "{}").unwrap();
            let res = correr_en(&hostil, &l, &npm, &m);
            assert!(res.is_ok(), "{res:?}");
            assert!(v.exists() && m.home.join("Documentos/_cacache/contenido").exists(), "Documentos intacto");
            assert!(!m.home.join(".npm/_cacache/content/f").exists(), "pero la caché de npm sí se limpió");
        }
    }
}

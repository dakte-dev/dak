//! Lectura segura de archivos que pide la ventana (vista previa de imágenes y de código).
//!
//! Reglas (no se relajan): solo bajo `$HOME`, `/mnt/<letra>` o `/tmp`; la ruta se canonicaliza
//! (los enlaces que salen de esas raíces y los `..` quedan fuera); nada dentro de un directorio
//! oculto (`.ssh`, `.claude`, `.config`, `.git`...) ni ningún archivo oculto (`.netrc`), y ningún archivo llamado `.env*`, `*.pem`,
//! `*.key`, `.mcp.json` o `settings*.json`. Las reglas de nombre se aplican a la ruta tal como
//! viene y a la canónica (un enlace `ok.png` hacia `~/.ssh/x` no pasa) y sin distinguir mayúsculas
//! (en `/mnt/c` el disco no las distingue). El motivo de un rechazo es siempre el mismo, exista
//! o no el archivo, para que no sirva de sonda.
//!
//! Topes: 8 MB por imagen y 256 KB por fragmento de texto.

use dak_trama::{empaquetar_leer, PedidoLeer, RespuestaLeer};
use std::fs::File;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

pub const MAX_IMAGEN: usize = 8 * 1024 * 1024;
pub const MAX_FRAGMENTO: usize = 256 * 1024;
/// Un archivo de texto mayor que esto no se abre (el fragmento sale de su principio).
const MAX_TEXTO_ARCHIVO: usize = 8 * 1024 * 1024;
const LINEAS_POR_DEFECTO: u32 = 100;
const MAX_LINEAS: u32 = 2000;
const NO_PERMITIDA: &str = "ruta no permitida";

const EXT_IMAGEN: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];

fn es_imagen(ruta: &Path) -> bool {
    ruta.extension().and_then(|e| e.to_str()).is_some_and(|e| EXT_IMAGEN.contains(&e.to_ascii_lowercase().as_str()))
}

/// `/mnt/<letra>` (una sola letra) como prefijo de la ruta absoluta.
fn raiz_mnt(ruta: &Path) -> Option<PathBuf> {
    let mut it = ruta.components();
    if it.next() != Some(Component::RootDir) || it.next() != Some(Component::Normal("mnt".as_ref())) {
        return None;
    }
    let Some(Component::Normal(l)) = it.next() else { return None };
    let l = l.to_str()?;
    (l.len() == 1 && l.as_bytes()[0].is_ascii_alphabetic()).then(|| Path::new("/mnt").join(l))
}

/// Raíz permitida más larga que contiene la ruta (`home` debe estar ya canonicalizado).
fn raiz_de(ruta: &Path, home: &Path) -> Option<PathBuf> {
    let mut candidatas: Vec<PathBuf> = Vec::new();
    if home.is_absolute() && home != Path::new("/") {
        candidatas.push(home.to_path_buf());
    }
    candidatas.push(PathBuf::from("/tmp"));
    candidatas.extend(raiz_mnt(ruta));
    candidatas.into_iter().filter(|r| ruta.starts_with(r)).max_by_key(|r| r.components().count())
}

/// ¿La ruta absoluta (ya normalizada) cuelga de `$HOME`, `/mnt/<letra>` o `/tmp`?
pub fn raiz_permitida(ruta: &Path, home: &Path) -> bool {
    raiz_de(ruta, home).is_some()
}

/// Quita `.` y resuelve `..` sin tocar el disco.
fn normalizar(ruta: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in ruta.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !matches!(out.components().next_back(), Some(Component::RootDir) | None) {
                    out.pop();
                }
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
}

/// Nombre de archivo sensible (comparado en minúsculas).
fn nombre_sensible(n: &str) -> bool {
    let n = n.to_ascii_lowercase();
    const PREFIJOS: [&str; 6] = [".env", "credentials", "id_rsa", "id_ed25519", "id_ecdsa", "token"];
    const SUFIJOS: [&str; 7] = [".pem", ".key", ".p12", ".pfx", ".kdbx", ".ovpn", ".keystore"];
    const EXACTOS: [&str; 3] = [".mcp.json", "hosts.yml", ".git-credentials"];
    PREFIJOS.iter().any(|p| n.starts_with(p))
        || SUFIJOS.iter().any(|x| n.ends_with(x))
        || EXACTOS.contains(&n.as_str())
        || n.contains("secret")
        || (n.starts_with("settings") && n.ends_with(".json"))
}

/// Alias corto 8.3 de Windows (`DBUS-K~1`): `~` seguido de una cifra. En `/mnt/<letra>` el disco
/// devuelve ese alias tal cual (también `realpath` y `/proc/self/fd`), y esconde un nombre oculto o
/// sensible tras uno que no lo parece; por eso allí se rechaza el componente entero.
fn alias_83(n: &str) -> bool {
    n.as_bytes().windows(2).any(|w| w[0] == b'~' && w[1].is_ascii_digit())
}

/// Reglas de nombre y de directorios ocultos, sobre la parte de la ruta que cuelga de su raíz
/// (o la ruta entera si no cuelga de ninguna).
fn sensible(ruta: &Path, home: &Path) -> bool {
    let rel = match raiz_de(ruta, home) {
        Some(r) => ruta.strip_prefix(&r).unwrap_or(ruta),
        None => ruta,
    };
    let nombres: Vec<String> = rel.components().filter_map(|c| if let Component::Normal(n) = c { Some(n.to_string_lossy().into_owned()) } else { None }).collect();
    let Some(ultimo) = nombres.last() else { return false };
    // Cualquier componente oculto (directorio o el propio archivo: `~/.netrc`, `/tmp/.x`).
    nombres.iter().any(|n| n.starts_with('.'))
        || nombre_sensible(ultimo)
        || (raiz_mnt(ruta).is_some() && nombres.iter().any(|n| alias_83(n)))
}

/// Comprueba una ruta absoluta y devuelve su forma canónica. `home` es el HOME sin canonicalizar.
pub fn permitido(ruta: &Path, home: &Path) -> Result<PathBuf, String> {
    let home = std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    if !ruta.is_absolute() {
        return Err("la ruta debe ser absoluta".to_string());
    }
    // 1. Por el texto de la ruta, antes de tocar el disco: así `~/.ssh/x` no revela si existe.
    let lexica = normalizar(ruta);
    if sensible(&lexica, &home) {
        return Err(NO_PERMITIDA.to_string());
    }
    // 2. Por lo que es de verdad: sin enlaces ni `..`.
    let real = std::fs::canonicalize(&lexica).map_err(|_| "no se puede leer el archivo".to_string())?;
    if !raiz_permitida(&real, &home) || sensible(&real, &home) {
        return Err(NO_PERMITIDA.to_string());
    }
    Ok(real)
}

/// Ruta absoluta de lo que pidió la ventana: `~` y `~/...` con el HOME, relativas con `cwd`
/// (que también puede empezar por `~`). Sin `cwd` una ruta relativa no se puede resolver.
pub fn resolver_ruta(ruta: &str, cwd: Option<&str>, home: &Path) -> Result<PathBuf, String> {
    if ruta.is_empty() || ruta.contains('\0') || cwd.is_some_and(|c| c.contains('\0')) {
        return Err("ruta inválida".to_string());
    }
    let tilde = |t: &str| -> Option<PathBuf> {
        if t == "~" {
            Some(home.to_path_buf())
        } else {
            t.strip_prefix("~/").map(|r| home.join(r))
        }
    };
    if let Some(p) = tilde(ruta) {
        return Ok(normalizar(&p));
    }
    if ruta.starts_with('/') {
        return Ok(normalizar(Path::new(ruta)));
    }
    let cwd = cwd.filter(|c| !c.is_empty()).ok_or("no se conoce el directorio del panel")?;
    let base = tilde(cwd).unwrap_or_else(|| PathBuf::from(cwd));
    if !base.is_absolute() {
        return Err("el directorio del panel no es absoluto".to_string());
    }
    Ok(normalizar(&base.join(ruta)))
}

/// Abre y comprueba lo ABIERTO, no lo que decía la ruta un instante antes: sin seguir un enlace en
/// el último componente (`O_NOFOLLOW`), sin bloquear (un FIFO en /tmp colgaría el hilo), solo
/// archivos regulares (`fstat`), y las reglas se aplican a la ruta real del descriptor
/// (`/proc/self/fd/N`), que resuelve también los enlaces de los directorios intermedios. Un enlace
/// puesto entre `permitido` y esta apertura no salta las reglas.
fn abrir(real: &Path, home: &Path) -> Result<(File, u64), String> {
    let no = || "no se puede leer el archivo".to_string();
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(real)
        .map_err(|_| no())?;
    let m = f.metadata().map_err(|_| no())?;
    if !m.is_file() {
        return Err("no es un archivo".to_string());
    }
    let del_fd = std::fs::read_link(format!("/proc/self/fd/{}", f.as_raw_fd())).map_err(|_| no())?;
    let home = std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    if !raiz_permitida(&del_fd, &home) || sensible(&del_fd, &home) {
        return Err(NO_PERMITIDA.to_string());
    }
    Ok((f, m.len()))
}

fn leer_hasta(f: File, tope: usize) -> Result<Vec<u8>, String> {
    let mut v = Vec::new();
    f.take(tope as u64 + 1).read_to_end(&mut v).map_err(|_| "no se puede leer el archivo".to_string())?;
    Ok(v)
}

/// Primeros `tope` bytes de un archivo que DEBE colgar de `raiz` (p. ej. `~/.claude/projects`, que
/// `permitido` rechazaría por ser un directorio oculto). Mismas defensas de apertura que `abrir`:
/// sin seguir enlaces en el último componente, sin bloquear, solo archivos regulares y la ruta real
/// del descriptor (que resuelve también los enlaces de los directorios intermedios) comprobada contra
/// la raíz canónica.
pub fn leer_inicio_bajo(raiz: &Path, ruta: &Path, tope: usize) -> Result<Vec<u8>, String> {
    let no = || "no se puede leer el archivo".to_string();
    let raiz = std::fs::canonicalize(raiz).map_err(|_| no())?;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(ruta)
        .map_err(|_| no())?;
    if !f.metadata().map_err(|_| no())?.is_file() {
        return Err("no es un archivo".to_string());
    }
    let real = std::fs::read_link(format!("/proc/self/fd/{}", f.as_raw_fd())).map_err(|_| no())?;
    if !real.starts_with(&raiz) {
        return Err(NO_PERMITIDA.to_string());
    }
    let mut v = Vec::new();
    f.take(tope as u64).read_to_end(&mut v).map_err(|_| no())?;
    Ok(v)
}

/// Para abrir en el editor: la ruta pedida con las mismas reglas que una lectura (resuelta,
/// permitida y abierta como archivo regular sin seguir enlaces). Devuelve la ruta canónica.
pub fn comprobar_archivo(ruta: &str, cwd: Option<&str>, home: &Path) -> Result<PathBuf, String> {
    let real = resolver_ruta(ruta, cwd, home).and_then(|r| permitido(&r, home))?;
    abrir(&real, home)?;
    Ok(real)
}

fn imagen(real: &Path, home: &Path, solicitud: u32) -> Result<Vec<u8>, String> {
    let (f, len) = abrir(real, home)?;
    if len as usize > MAX_IMAGEN {
        return Err("imagen demasiado grande (más de 8 MB)".to_string());
    }
    // La carga se arma de una vez: cabecera y bytes en el mismo búfer, del tamaño justo, sin copias
    // intermedias (una imagen de 8 MB no debe llegar a ocupar 24 MB en el demonio).
    let cab = RespuestaLeer { solicitud, ok: true, error: None, tipo: Some("imagen".to_string()), texto: None, total_lineas: None };
    let mut carga = empaquetar_leer(&cab, &[]);
    let inicio = carga.len();
    carga.reserve_exact(len as usize + 64);
    f.take(MAX_IMAGEN as u64 + 1).read_to_end(&mut carga).map_err(|_| "no se puede leer el archivo".to_string())?;
    if carga.len() - inicio > MAX_IMAGEN {
        return Err("imagen demasiado grande (más de 8 MB)".to_string());
    }
    Ok(carga)
}

fn texto(real: &Path, home: &Path, p: &PedidoLeer) -> Result<Vec<u8>, String> {
    let (f, len) = abrir(real, home)?;
    if len as usize > MAX_TEXTO_ARCHIVO {
        return Err("archivo demasiado grande".to_string());
    }
    let datos = leer_hasta(f, MAX_TEXTO_ARCHIVO)?;
    let desde = p.desde.unwrap_or(1).max(1) as usize;
    let max_lineas = p.lineas.unwrap_or(LINEAS_POR_DEFECTO).clamp(1, MAX_LINEAS) as usize;
    let mut salida: Vec<u8> = Vec::new();
    let mut total = 0u32;
    for (i, l) in datos.split_inclusive(|&b| b == b'\n').enumerate() {
        total += 1;
        let n = i + 1;
        if n >= desde && n < desde + max_lineas && salida.len() + l.len() <= MAX_FRAGMENTO {
            salida.extend_from_slice(l);
        }
    }
    // Un fragmento con bytes nulos o que no es UTF-8 no es texto: la ventana dice «archivo binario».
    // Solo cuenta lo pedido (un archivo de texto con basura lejos del fragmento se ve bien).
    let texto = if salida.contains(&0) { None } else { String::from_utf8(salida).ok() };
    let cab = match texto {
        Some(t) => RespuestaLeer { solicitud: p.solicitud, ok: true, error: None, tipo: Some("texto".to_string()), texto: Some(t), total_lineas: Some(total) },
        None => RespuestaLeer { solicitud: p.solicitud, ok: true, error: None, tipo: Some("binario".to_string()), texto: None, total_lineas: None },
    };
    Ok(empaquetar_leer(&cab, &[]))
}

/// Atiende un pedido: la carga de la respuesta `Leer` (cabecera JSON y bytes) y, si falló, el
/// motivo (para el registro). Un fallo es una respuesta con `ok: false`. Lee del disco: va en un hilo aparte.
pub fn atender(p: &PedidoLeer, home: &Path) -> (Vec<u8>, Option<String>) {
    atender_con(p, home, &|_| {})
}

/// Como `atender`, con un gancho que se llama entre la comprobación de la ruta y su apertura (las
/// pruebas lo usan para cambiar el archivo justo ahí).
pub fn atender_con(p: &PedidoLeer, home: &Path, gancho: &dyn Fn(&Path)) -> (Vec<u8>, Option<String>) {
    let r = resolver_ruta(&p.ruta, p.cwd.as_deref(), home).and_then(|ruta| permitido(&ruta, home)).and_then(|real| {
        gancho(&real);
        if es_imagen(&real) {
            imagen(&real, home, p.solicitud)
        } else {
            texto(&real, home, p)
        }
    });
    match r {
        Ok(carga) => (carga, None),
        Err(e) => (empaquetar_leer(&RespuestaLeer::error(p.solicitud, &e), &[]), Some(e)),
    }
}

/// Como `atender`, solo la carga.
pub fn responder(p: &PedidoLeer, home: &Path) -> Vec<u8> {
    atender(p, home).0
}

/// Respuesta inmediata cuando ya hay `Cupo` lecturas en curso.
pub fn ocupado(solicitud: u32) -> Vec<u8> {
    empaquetar_leer(&RespuestaLeer::error(solicitud, "dakd está ocupado leyendo; prueba de nuevo"), &[])
}

/// Cupo de lecturas simultáneas: una lectura grande no debe acumular memoria ni hilos.
#[derive(Clone)]
pub struct Cupo {
    max: usize,
    usadas: Arc<AtomicUsize>,
}

/// Una lectura en curso; al soltarla libera su sitio.
pub struct Permiso(Arc<AtomicUsize>);

impl Drop for Permiso {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Cupo {
    pub fn new(max: usize) -> Cupo {
        Cupo { max, usadas: Arc::new(AtomicUsize::new(0)) }
    }

    /// `None` si ya hay `max` lecturas.
    pub fn tomar(&self) -> Option<Permiso> {
        let mut n = self.usadas.load(Ordering::SeqCst);
        loop {
            if n >= self.max {
                return None;
            }
            match self.usadas.compare_exchange(n, n + 1, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => return Some(Permiso(self.usadas.clone())),
                Err(actual) => n = actual,
            }
        }
    }
}

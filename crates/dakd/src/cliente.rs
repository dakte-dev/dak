//! Utilidades de cliente compartidas por `dak` y `dak-statusline`: HTTP/1.0 a mano contra el
//! demonio y arranque desacoplado de `dakd`.

use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const ENTRE_ARRANQUES_S: u64 = 30;
/// Tope de lo que se lee de una respuesta.
const TOPE_RESPUESTA: u64 = 4 << 20;

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

pub fn ruta_config() -> PathBuf {
    home().join(".config/dak/config.toml")
}

/// Envía el JSON con tiempo límite total. `Err(kind)` solo se usa para distinguir "conexión rechazada".
/// Con `panel` añade la cabecera `X-Dak-Pane`.
pub fn reenviar(puerto: u16, ruta: &str, cuerpo: &[u8], panel: Option<u32>, limite: Duration) -> Result<(), ErrorKind> {
    let inicio = Instant::now();
    let addr = SocketAddr::from(([127, 0, 0, 1], puerto));
    let mut s = TcpStream::connect_timeout(&addr, limite).map_err(|e| e.kind())?;
    let resto = || limite.saturating_sub(inicio.elapsed()).max(Duration::from_millis(1));
    let _ = s.set_write_timeout(Some(resto()));
    let pane = panel.map(|p| format!("X-Dak-Pane: {p}\r\n")).unwrap_or_default();
    let cabecera = format!(
        "POST {ruta} HTTP/1.0\r\nHost: 127.0.0.1:{puerto}\r\n{pane}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        cuerpo.len()
    );
    let mut peticion = cabecera.into_bytes();
    peticion.extend_from_slice(cuerpo);
    if s.write_all(&peticion).is_err() {
        return Ok(());
    }
    let _ = s.set_read_timeout(Some(resto()));
    let mut resp = [0u8; 64];
    let _ = s.read(&mut resp); // basta con que el demonio lo recoja
    Ok(())
}

/// `POST` del JSON con tiempo límite total; devuelve el código HTTP de la respuesta.
pub fn publicar(puerto: u16, ruta: &str, cuerpo: &[u8], limite: Duration) -> Result<u16, String> {
    let inicio = Instant::now();
    let addr = SocketAddr::from(([127, 0, 0, 1], puerto));
    let mut s = TcpStream::connect_timeout(&addr, limite).map_err(|e| e.to_string())?;
    let resto = || limite.saturating_sub(inicio.elapsed()).max(Duration::from_millis(1));
    let _ = s.set_write_timeout(Some(resto()));
    let cabecera = format!(
        "POST {ruta} HTTP/1.0\r\nHost: 127.0.0.1:{puerto}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        cuerpo.len()
    );
    let mut peticion = cabecera.into_bytes();
    peticion.extend_from_slice(cuerpo);
    s.write_all(&peticion).map_err(|e| e.to_string())?;
    let _ = s.set_read_timeout(Some(resto()));
    let mut resp = [0u8; 64];
    let n = s.read(&mut resp).map_err(|e| e.to_string())?;
    let linea = String::from_utf8_lossy(&resp[..n]);
    linea.split_whitespace().nth(1).and_then(|c| c.parse().ok()).ok_or_else(|| "respuesta ilegible".to_string())
}

/// `GET <ruta>` con tiempo límite total. Devuelve el cuerpo si la respuesta es 200.
pub fn obtener(puerto: u16, ruta: &str, limite: Duration) -> Result<Vec<u8>, String> {
    let inicio = Instant::now();
    let addr = SocketAddr::from(([127, 0, 0, 1], puerto));
    let mut s = TcpStream::connect_timeout(&addr, limite).map_err(|e| e.to_string())?;
    let resto = || limite.saturating_sub(inicio.elapsed()).max(Duration::from_millis(1));
    let _ = s.set_write_timeout(Some(resto()));
    s.write_all(format!("GET {ruta} HTTP/1.0\r\nHost: 127.0.0.1:{puerto}\r\n\r\n").as_bytes()).map_err(|e| e.to_string())?;
    let mut crudo = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let _ = s.set_read_timeout(Some(resto()));
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                crudo.extend_from_slice(&buf[..n]);
                if crudo.len() as u64 > TOPE_RESPUESTA {
                    return Err("respuesta demasiado grande".into());
                }
            }
            Err(e) => return Err(e.to_string()),
        }
        if inicio.elapsed() >= limite {
            return Err("tiempo agotado".into());
        }
    }
    let corte = crudo.windows(4).position(|w| w == b"\r\n\r\n").ok_or("respuesta incompleta")?;
    let cabecera = String::from_utf8_lossy(&crudo[..corte]);
    let linea = cabecera.lines().next().unwrap_or("");
    if !linea.starts_with("HTTP/1.") || linea.split_whitespace().nth(1) != Some("200") {
        return Err(format!("respuesta inesperada: {linea}"));
    }
    Ok(crudo[corte + 4..].to_vec())
}

fn ahora_s() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Lanza `dakd` desacoplado, salvo que ya se intentara hace menos de 30 s.
pub fn arrancar_dakd() {
    let dir = std::env::var_os("DAK_ESTADO_DIR").map(PathBuf::from).unwrap_or_else(|| home().join(".local/state/dak"));
    let hito = dir.join("arranque");
    let ahora = ahora_s();
    if let Some(t) = std::fs::read_to_string(&hito).ok().and_then(|t| t.trim().parse::<u64>().ok()) {
        if ahora.saturating_sub(t) < ENTRE_ARRANQUES_S && t <= ahora {
            return;
        }
    }
    let _ = std::fs::create_dir_all(&dir);
    if std::fs::write(&hito, ahora.to_string()).is_err() {
        return; // sin hito no se puede garantizar la frecuencia: mejor no lanzar
    }
    let _ = lanzar_dakd();
}

/// Lanza `dakd` desacoplado sin límite de frecuencia y devuelve el proceso (o por qué no se pudo).
pub fn lanzar_dakd() -> Result<std::process::Child, String> {
    let prog = std::env::var_os("DAK_DAKD").unwrap_or_else(|| "dakd".into());
    let mut cmd = Command::new(prog);
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd.spawn().map_err(|e| e.to_string())
}

//! Rutas de Windows a rutas de WSL para los archivos soltados en la ventana. Puro.

/// Convierte una ruta de Windows a su ruta en WSL, ya entre comillas simples y escapada
/// (`'` se escribe `'\''`). `distro` es la distribución que usa la ventana (vacía = la
/// predeterminada: se acepta cualquier `\\wsl.localhost\<distro>`).
pub fn windows_a_wsl(ruta: &str, distro: &str) -> String {
    comillas(&convertir(ruta, distro))
}

fn convertir(ruta: &str, distro: &str) -> String {
    let barras = ruta.replace('\\', "/");
    // \\wsl.localhost\<distro>\... o \\wsl$\<distro>\...
    for pref in ["//wsl.localhost/", "//wsl$/"] {
        if let Some(resto) = barras.strip_prefix(pref) {
            let (d, camino) = resto.split_once('/').unwrap_or((resto, ""));
            if distro.is_empty() || d.eq_ignore_ascii_case(distro) {
                return format!("/{camino}");
            }
            // Otra distribución: no hay ruta que ella vea desde esta; se deja la de Windows.
            return ruta.to_string();
        }
    }
    // Unidad: C:\x -> /mnt/c/x
    let mut it = barras.chars();
    if let (Some(l), Some(':')) = (it.next(), it.next()) {
        if l.is_ascii_alphabetic() {
            let resto = barras[2..].trim_start_matches('/');
            return if resto.is_empty() { format!("/mnt/{}", l.to_ascii_lowercase()) } else { format!("/mnt/{}/{resto}", l.to_ascii_lowercase()) };
        }
    }
    barras
}

fn comillas(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ruta_windows_a_wsl() {
        assert_eq!(windows_a_wsl(r"C:\Users\x\a b.png", "Debian"), "'/mnt/c/Users/x/a b.png'");
        assert_eq!(windows_a_wsl(r"D:\datos\canción ñandú.txt", ""), "'/mnt/d/datos/canción ñandú.txt'");
        assert_eq!(windows_a_wsl(r"C:\Users\x\l'ago.txt", ""), r"'/mnt/c/Users/x/l'\''ago.txt'");
        assert_eq!(windows_a_wsl(r"\\wsl.localhost\Debian\home\x", "Debian"), "'/home/x'");
        assert_eq!(windows_a_wsl(r"\\wsl.localhost\Debian\home\x\a b", ""), "'/home/x/a b'");
        assert_eq!(windows_a_wsl(r"\\wsl$\debian\tmp", "Debian"), "'/tmp'");
        assert_eq!(windows_a_wsl(r"\\wsl.localhost\Debian", "Debian"), "'/'");
        assert_eq!(windows_a_wsl(r"C:\", ""), "'/mnt/c'");
    }

    #[test]
    fn ruta_de_otra_distro_se_deja_como_esta() {
        assert_eq!(windows_a_wsl(r"\\wsl.localhost\Ubuntu\home\x", "Debian"), r"'\\wsl.localhost\Ubuntu\home\x'");
    }
}

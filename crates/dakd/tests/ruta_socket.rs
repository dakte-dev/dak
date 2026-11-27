use dakd::socket::ruta_con;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[test]
fn ruta_del_socket_con_y_sin_runtime_dir() {
    let estado = Path::new("/home/u/.local/state/dak");
    // Con XDG_RUNTIME_DIR manda ese.
    let r = ruta_con(Some(OsString::from("/run/x")), 1000, |_| false, estado);
    assert_eq!(r, PathBuf::from("/run/x/dak/dakd.sock"));
    // Vacío cuenta como ausente. Sin variable pero con /run/user/<uid>, se usa ese directorio.
    let r = ruta_con(Some(OsString::new()), 1000, |p| p == Path::new("/run/user/1000"), estado);
    assert_eq!(r, PathBuf::from("/run/user/1000/dak/dakd.sock"));
    let r = ruta_con(None, 1234, |p| p == Path::new("/run/user/1234"), estado);
    assert_eq!(r, PathBuf::from("/run/user/1234/dak/dakd.sock"));
    // Sin nada de lo anterior, el directorio de estado.
    let r = ruta_con(None, 1000, |_| false, estado);
    assert_eq!(r, PathBuf::from("/home/u/.local/state/dak/dakd.sock"));
}

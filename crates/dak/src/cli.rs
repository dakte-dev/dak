//! Interpretación de los argumentos de `dak`.

pub const AYUDA: &str = "\
dak: centro de control para Claude Code en Windows

uso:
  dak                  abre la ventana (o la trae al frente si ya está abierta)
  dak status           resumen en una línea
  dak status --vivo    panel de texto que se refresca
  dak instalar [--sin-telemetria]
                       escribe la configuración de la status line y los hooks (sin las OTEL_* con la opción)
  dak desinstalar      quita ese archivo (si lo escribió Dak)
  dak proyecto a\u{f1}adir [carpeta]
                       añade la carpeta (por defecto, la actual) como proyecto en config.toml
  dak <proyecto>       enfoca el proyecto en la ventana o, si está cerrado, lo abre (con confirmación)
  dak abrir <proyecto> igual que `dak <proyecto>`; funciona siempre
  dak --help           esta ayuda

Los nombres reservados son status, instalar, desinstalar, proyecto y abrir: `dak <proyecto>` ejecuta el
comando, no usa un proyecto con ese nombre. Para esos proyectos usa `dak abrir <proyecto>`.
";

#[derive(Debug, PartialEq, Eq)]
pub enum Orden {
    Ventana,
    Vivo,
    Status,
    Instalar { sin_telemetria: bool },
    Desinstalar,
    Abrir(String),
    /// `dak proyecto añadir [carpeta]`.
    ProyectoAnadir(Option<String>),
    Ayuda,
    Uso,
}

fn es_anadir(a: &str) -> bool {
    a == "a\u{f1}adir" || a == "anadir"
}

pub fn interpretar(args: &[String]) -> Orden {
    match args {
        [] => Orden::Ventana,
        [a] if a == "status" => Orden::Status,
        [a, v] if a == "status" && v == "--vivo" => Orden::Vivo,
        [a] if a == "instalar" => Orden::Instalar { sin_telemetria: false },
        [a, b] if a == "instalar" && b == "--sin-telemetria" => Orden::Instalar { sin_telemetria: true },
        [a] if a == "desinstalar" => Orden::Desinstalar,
        [a] if a == "--help" || a == "-h" => Orden::Ayuda,
        [a, b] if a == "proyecto" && es_anadir(b) => Orden::ProyectoAnadir(None),
        [a, b, c] if a == "proyecto" && es_anadir(b) => Orden::ProyectoAnadir(Some(c.clone())),
        [a, ..] if a == "proyecto" => Orden::Uso,
        [a, m] if a == "abrir" => Orden::Abrir(m.clone()),
        [a] if a == "abrir" => Orden::Uso,
        [m] => Orden::Abrir(m.clone()),
        _ => Orden::Uso,
    }
}

//! `dak`: abre la ventana de Dak, `dak status [--vivo]`, `dak instalar`, `dak proyecto añadir`, `dak <proyecto>` y `dak abrir <proyecto>`.

use std::io::ErrorKind;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use dak::cli::{self, Orden, AYUDA};
use dak::{abrir, control, instalar, texto, ventana, vista};
use dak_trama::Control;
use dak_proto::Estado;
use dakd::cliente::{arrancar_dakd, home, obtener, ruta_config};
use dakd::config::{self, Config};
use dakd::proyectos;

const REFRESCO: Duration = Duration::from_secs(1);
const ESPERA_ARRANQUE: Duration = Duration::from_secs(2);
const LIMITE_HTTP: Duration = Duration::from_millis(500);
const ESPERA_VENTANA: Duration = Duration::from_secs(15);

fn salud(puerto: u16) -> bool {
    obtener(puerto, "/salud", LIMITE_HTTP).is_ok()
}

/// Si el demonio no responde, lo lanza y reintenta durante 2 s.
fn asegurar_demonio(puerto: u16) -> bool {
    if salud(puerto) {
        return true;
    }
    arrancar_dakd();
    let inicio = Instant::now();
    while inicio.elapsed() < ESPERA_ARRANQUE {
        std::thread::sleep(Duration::from_millis(100));
        if salud(puerto) {
            return true;
        }
    }
    false
}

fn leer_estado(puerto: u16) -> Result<Estado, String> {
    let cuerpo = obtener(puerto, "/estado", LIMITE_HTTP)?;
    serde_json::from_slice(&cuerpo).map_err(|e| format!("estado ilegible: {e}"))
}

fn estado_o_salir(cfg: &Config) -> Estado {
    if !asegurar_demonio(cfg.puerto) {
        eprintln!("dak: dakd no responde en 127.0.0.1:{}", cfg.puerto);
        std::process::exit(1);
    }
    leer_estado(cfg.puerto).unwrap_or_else(|e| {
        eprintln!("dak: {e}");
        std::process::exit(1);
    })
}

fn salir(msg: &str) -> ! {
    eprintln!("dak: {msg}");
    std::process::exit(1);
}

/// ¿Hay una ventana conectada a dakd?
fn ventana_conectada(puerto: u16) -> bool {
    obtener(puerto, "/salud", LIMITE_HTTP).map(|b| ventana::hay_ventana(&b)).unwrap_or(false)
}

/// Lanza `dak-win.exe` (config `ventana.exe` o la ruta por defecto con el usuario de Windows).
fn lanzar_ventana(cfg: &Config) {
    let usuario = if cfg.ventana_exe.is_none() { ventana::usuario_de_windows() } else { None };
    let Some(exe) = ventana::ruta_exe(cfg.ventana_exe.as_deref(), usuario.as_deref()) else {
        salir("no sé quién es el usuario de Windows (cmd.exe no respondió); indica [ventana] exe en ~/.config/dak/config.toml");
    };
    if let Err(e) = ventana::lanzar(&exe) {
        salir(&e);
    }
}

/// Lanza la ventana si no hay ninguna y espera a que se conecte a dakd.
fn asegurar_ventana(cfg: &Config) {
    if ventana_conectada(cfg.puerto) {
        return;
    }
    lanzar_ventana(cfg);
    let inicio = Instant::now();
    while inicio.elapsed() < ESPERA_VENTANA {
        std::thread::sleep(Duration::from_millis(200));
        if ventana_conectada(cfg.puerto) {
            return;
        }
    }
    salir("la ventana no se conectó a dakd en 15 s");
}

/// `dak`: abre la ventana, o la trae al frente si ya hay una conectada.
fn abrir_ventana(cfg: &Config) {
    if !asegurar_demonio(cfg.puerto) {
        salir(&format!("dakd no responde en 127.0.0.1:{}", cfg.puerto));
    }
    if ventana_conectada(cfg.puerto) {
        if let Err(e) = control::enviar(cfg.puerto, &Control::Traer) {
            salir(&e);
        }
    } else {
        lanzar_ventana(cfg);
    }
}

/// `dak <proyecto>`: la ventana enfoca el proyecto o, si está cerrado, pide confirmar para abrirlo.
fn proyecto(cfg: &Config, nombre: &str) {
    let estado = estado_o_salir(cfg);
    if !estado.espacios.iter().any(|e| e.slug == nombre) {
        eprintln!("dak: el proyecto '{nombre}' no existe. Disponibles:");
        for e in &estado.espacios {
            eprintln!("  {}", e.slug);
        }
        std::process::exit(1);
    }
    asegurar_ventana(cfg);
    let ctl = Control::Enfocar { slug: nombre.to_string() };
    // Recién conectada, la ventana puede tardar un instante en figurar como conectada para /control.
    for _ in 0..10 {
        match control::enviar(cfg.puerto, &ctl) {
            Ok(()) => return,
            Err(e) if e.starts_with("409") => std::thread::sleep(Duration::from_millis(200)),
            Err(e) => salir(&e),
        }
    }
    salir("no hay ventana conectada");
}

/// Lanza la pestaña de Windows Terminal. `Ok` con el mensaje a mostrar.
fn abrir_pestana(cfg: &Config, estado: &Estado, sel: usize) -> String {
    let Some(esp) = estado.espacios.get(sel) else {
        return "Esa fila no es un proyecto: no hay nada que abrir".into();
    };
    let cmd = abrir::argv(cfg, &esp.slug);
    if cmd.is_empty() {
        return "no hay comando para abrir este proyecto en la configuración".into();
    }
    let cwd = abrir::carpeta(cfg, &esp.slug).unwrap_or_else(|| "~".to_string());
    let nombre = if esp.nombre.is_empty() { &esp.slug } else { &esp.nombre };
    let distro = std::env::var("WSL_DISTRO_NAME").ok();
    let shell = abrir::shell(std::env::var("SHELL").ok());
    let wt = abrir::wt_argv(nombre, distro.as_deref(), &shell, &cmd, &cwd);
    match Command::new(&wt[0]).args(&wt[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        Ok(mut h) => {
            std::thread::spawn(move || {
                let _ = h.wait();
            });
            format!("Abierta '{}' en una pestaña nueva", esp.slug)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            format!("wt.exe no está. Copia: {}", abrir::linea_copiable(&wt))
        }
        Err(e) => format!("no pude lanzar wt.exe: {e}"),
    }
}

fn panel(cfg: &Config) {
    let mut estado = if asegurar_demonio(cfg.puerto) { leer_estado(cfg.puerto).ok() } else { None };
    let mut fallo = estado.is_none();
    let vacio: Estado = serde_json::from_str(r#"{"version":1}"#).unwrap();
    let mut sel = 0usize;
    let mut confirmar = false;
    let mut mensaje: Option<String> = None;
    let mut ultimo = Instant::now();
    let mut term = ratatui::init();
    loop {
        let e = estado.as_ref().unwrap_or(&vacio);
        let pregunta;
        let msg: Option<&str> = if confirmar {
            pregunta = format!(
                "¿Abrir '{}' en una pestaña nueva? Enciende una sesión. (s/n)",
                e.espacios.get(sel).map(|x| x.slug.as_str()).unwrap_or("")
            );
            Some(&pregunta)
        } else if let Some(m) = &mensaje {
            Some(m.as_str())
        } else if fallo {
            Some("dakd no responde, reintentando…")
        } else {
            None
        };
        if term.draw(|f| vista::dibujar_con(f, e, sel, msg)).is_err() {
            break;
        }
        let resto = REFRESCO.saturating_sub(ultimo.elapsed());
        if event::poll(resto).unwrap_or(false) {
            let Ok(Event::Key(k)) = event::read() else { continue };
            if k.kind != KeyEventKind::Press {
                continue;
            }
            let filas = vista::filas(e);
            if confirmar {
                confirmar = false;
                if matches!(k.code, KeyCode::Char('s') | KeyCode::Char('S')) {
                    mensaje = Some(abrir_pestana(cfg, e, sel));
                } else {
                    mensaje = None;
                }
                continue;
            }
            mensaje = None;
            match k.code {
                KeyCode::Char('q') | KeyCode::Esc => break,
                KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => break,
                KeyCode::Down | KeyCode::Char('j') => sel = (sel + 1).min(filas.saturating_sub(1)),
                KeyCode::Up | KeyCode::Char('k') => sel = sel.saturating_sub(1),
                KeyCode::Enter => {
                    if sel < e.espacios.len() {
                        confirmar = true;
                    } else {
                        mensaje = Some("Esa fila no es un proyecto: no hay nada que abrir".into());
                    }
                }
                _ => {}
            }
        }
        if ultimo.elapsed() >= REFRESCO {
            ultimo = Instant::now();
            match leer_estado(cfg.puerto) {
                Ok(n) => {
                    sel = sel.min(vista::filas(&n).saturating_sub(1));
                    estado = Some(n);
                    fallo = false;
                }
                Err(_) => fallo = true,
            }
        }
    }
    ratatui::restore();
}

/// `dak proyecto añadir [carpeta]`: agrega la carpeta (o la actual) a `config.toml`; dakd lo ve en unos segundos.
fn proyecto_anadir(carpeta: Option<String>) {
    let carpeta = match carpeta {
        Some(c) => std::path::PathBuf::from(c),
        None => std::env::current_dir().unwrap_or_else(|e| salir(&format!("no sé cuál es la carpeta actual: {e}"))),
    };
    match proyectos::anadir(&ruta_config(), &carpeta, &home()) {
        Ok(proyectos::Anadido::Nuevo(p)) => println!("dak: proyecto '{}' añadido a {} ({}). dakd lo ve en unos segundos.", p.slug, ruta_config().display(), p.carpeta.display()),
        Ok(proyectos::Anadido::Existente(p)) => println!("dak: la carpeta ya estaba como proyecto '{}'", p.slug),
        Err(e) => salir(&e),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cfg = config::cargar(&ruta_config());
    match cli::interpretar(&args) {
        Orden::Ventana => abrir_ventana(&cfg),
        Orden::Vivo => panel(&cfg),
        Orden::Status => println!("{}", texto::resumen(&estado_o_salir(&cfg))),
        Orden::ProyectoAnadir(carpeta) => proyecto_anadir(carpeta),
        Orden::Instalar { sin_telemetria } => {
            let entorno: Vec<(String, String)> = std::env::vars().collect();
            let propios = instalar::detectar_otel_propio(&home(), &entorno);
            match instalar::instalar_con(&home(), cfg.puerto, Some(&instalar::destino(&home(), cfg.instalar_archivo.as_deref())), !sin_telemetria) {
                Ok(instalar::Resultado::Escrito(r)) => {
                    println!("dak: escrito {}", r.display());
                    println!("{}", instalar::explicacion(&r));
                    if sin_telemetria {
                        println!("Escrito sin telemetría: el archivo no lleva variables OTEL_*.");
                    } else if !propios.is_empty() {
                        println!("Atención: ya tienes un destino de telemetría propio, y las sesiones abiertas desde Dak lo sustituirían por el de Dak:");
                        for p in &propios {
                            println!("  - {p}");
                        }
                        println!("Si prefieres conservarlo: `dak instalar --sin-telemetria`.");
                    }
                }
                Ok(instalar::Resultado::Ajeno(r)) => {
                    eprintln!("dak: {} existe y no lo escribió Dak (falta env.DAK_GESTIONADO=1); no lo toco", r.display());
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("dak: no pude escribir el archivo de ajustes: {e}");
                    std::process::exit(1);
                }
            }
        }
        Orden::Desinstalar => match instalar::desinstalar(&home(), Some(&instalar::destino(&home(), cfg.instalar_archivo.as_deref()))) {
            Ok(instalar::Quitado::Quitado(r)) => {
                println!("dak: quitado {}", r.display());
                println!("Las sesiones que ya estaban abiertas siguen con ese archivo hasta que las cierres. La integración de shell se quita aparte (ver el README).");
            }
            Ok(instalar::Quitado::NoExiste(r)) => println!("dak: no había nada que quitar en {}", r.display()),
            Ok(instalar::Quitado::Ajeno(r)) => {
                eprintln!("dak: {} existe y no lo escribió Dak (falta env.DAK_GESTIONADO=1); no lo toco", r.display());
                std::process::exit(1);
            }
            Err(e) => {
                eprintln!("dak: no pude quitar el archivo de ajustes: {e}");
                std::process::exit(1);
            }
        },
        Orden::Abrir(m) => proyecto(&cfg, &m),
        Orden::Ayuda => print!("{AYUDA}"),
        Orden::Uso => {
            eprint!("{AYUDA}");
            std::process::exit(2);
        }
    }
}

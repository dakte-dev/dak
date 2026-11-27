//! `dak instalar`: escribe un archivo de ajustes de Claude Code (por defecto `~/.config/dak/claude-settings.json`;
//! se cambia con `[instalar] archivo`) con solo `statusLine`, `hooks` y `env`. Claude Code no lo lee solo: se le pasa
//! con `claude --settings <archivo>` (o lo combina la orden que lance tus sesiones). El archivo lleva la señal
//! `env.DAK_GESTIONADO=1` y Dak no pisa uno que no haya escrito él.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

/// Los 9 eventos de Claude Code que Dak recibe por HTTP.
pub const EVENTOS: [&str; 9] = [
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "SubagentStart",
    "SubagentStop",
    "Notification",
    "Stop",
    "SessionEnd",
];

#[derive(Debug, PartialEq)]
pub enum Resultado {
    Escrito(PathBuf),
    /// Ya existe y no lo escribió Dak: no se toca.
    Ajeno(PathBuf),
}

/// El destino por defecto.
pub fn ruta(home: &Path) -> PathBuf {
    home.join(".config/dak/claude-settings.json")
}

/// El destino que dice la configuración (`~` se expande) o, sin ella, el de por defecto.
pub fn destino(home: &Path, configurado: Option<&str>) -> PathBuf {
    dakd::proyectos::ruta_ajustes(home, configurado)
}

/// Lo que `dak instalar` cuenta tras escribir el archivo: qué es, dónde está, cómo lo usa Dak y cómo deshacerlo.
pub fn explicacion(archivo: &Path) -> String {
    let a = archivo.display();
    format!(
        "Qué se ha escrito: {a}\n\
         \x20 Solo contiene `statusLine` (el comando dak-statusline), `hooks` (nueve eventos de Claude Code que hacen POST a\n\
         \x20 http://127.0.0.1:<puerto>/hook, solo en esta máquina) y `env` (telemetría local). No toca ~/.claude/settings.json.\n\
         Cómo lo usa Dak: al abrir o retomar un proyecto con `claude`, Dak añade solo `--settings {a}`.\n\
         \x20 En una consola de la ventana de Dak, la función `claude` de la integración de shell hace lo mismo\n\
         \x20 (DAK_SIN_ENVOLTORIO=1 la desactiva). Fuera de Dak, usa `claude --settings {a}` si quieres que informe.\n\
         Telemetría: en las sesiones abiertas desde Dak se fijan variables OTEL_* (y CLAUDE_CODE_ENABLE_TELEMETRY) que mandan\n\
         \x20 las métricas y registros de Claude Code a 127.0.0.1:<puerto>, el demonio local, para ver el gasto. Nada sale de la\n\
         \x20 máquina. Si no lo quieres: `dak instalar --sin-telemetria` (Dak sigue con hooks y línea de estado; el gasto puede no verse).\n\
         Cómo deshacerlo: `dak desinstalar` (quita este archivo; Dak nunca borra uno que no escribió él)."
    )
}

/// Qué pasó al quitar el archivo de ajustes.
#[derive(Debug, PartialEq)]
pub enum Quitado {
    Quitado(PathBuf),
    /// No había nada que quitar.
    NoExiste(PathBuf),
    /// Existe y no lo escribió Dak: no se toca.
    Ajeno(PathBuf),
}

/// Quita el archivo de ajustes (`destino` o el de por defecto) si lo escribió Dak (`env.DAK_GESTIONADO=1`).
pub fn desinstalar(home: &Path, destino: Option<&Path>) -> io::Result<Quitado> {
    let ruta = destino.map(Path::to_path_buf).unwrap_or_else(|| ruta(home));
    match fs::read_to_string(&ruta) {
        Ok(t) if es_de_dak(&t) => {
            fs::remove_file(&ruta)?;
            Ok(Quitado::Quitado(ruta))
        }
        Ok(_) => Ok(Quitado::Ajeno(ruta)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Quitado::NoExiste(ruta)),
        // Ilegible (no es texto, sin permisos...): no se toca.
        Err(_) => Ok(Quitado::Ajeno(ruta)),
    }
}

pub fn generar(home: &Path, puerto: u16) -> Value {
    generar_con(home, puerto, true)
}

/// El archivo de ajustes. Con `telemetria` lleva también `CLAUDE_CODE_ENABLE_TELEMETRY` y las `OTEL_*` que mandan el gasto
/// al demonio local; sin ella, solo `statusLine`, `hooks` y la señal de que es de Dak.
pub fn generar_con(home: &Path, puerto: u16, telemetria: bool) -> Value {
    let url = format!("http://127.0.0.1:{puerto}/hook");
    let mut hooks = Map::new();
    for e in EVENTOS {
        hooks.insert(e.into(), json!([{ "hooks": [{ "type": "http", "url": url, "timeout": 2 }] }]));
    }
    let mut env = Map::new();
    env.insert("DAK_GESTIONADO".into(), json!("1"));
    if telemetria {
        for (k, v) in [
            ("CLAUDE_CODE_ENABLE_TELEMETRY", "1".to_string()),
            ("OTEL_METRICS_EXPORTER", "otlp".to_string()),
            ("OTEL_LOGS_EXPORTER", "otlp".to_string()),
            ("OTEL_EXPORTER_OTLP_PROTOCOL", "http/json".to_string()),
            ("OTEL_EXPORTER_OTLP_ENDPOINT", format!("http://127.0.0.1:{puerto}")),
            ("OTEL_METRIC_EXPORT_INTERVAL", "10000".to_string()),
            ("OTEL_LOG_TOOL_DETAILS", "1".to_string()),
        ] {
            env.insert(k.into(), json!(v));
        }
    }
    json!({
        "statusLine": { "type": "command", "command": home.join(".local/bin/dak-statusline").to_string_lossy() },
        "hooks": hooks,
        "env": env
    })
}

/// Variables `OTEL_EXPORTER_OTLP_*` de destino que ya tiene el usuario, en su entorno o en los ajustes de Claude Code
/// (`~/.claude/settings.json` y `settings.local.json`), para avisarle de que las sesiones abiertas desde Dak las
/// sustituirían. Devuelve una descripción por cada una; las que ya apuntan a un `127.0.0.1` no cuentan.
pub fn detectar_otel_propio(home: &Path, entorno: &[(String, String)]) -> Vec<String> {
    let es_destino = |k: &str| k.starts_with("OTEL_EXPORTER_OTLP_") && k.ends_with("ENDPOINT");
    let es_local = |v: &str| v.contains("127.0.0.1") || v.contains("localhost");
    let mut v = Vec::new();
    for (k, valor) in entorno.iter().filter(|(k, valor)| es_destino(k) && !valor.is_empty() && !es_local(valor)) {
        v.push(format!("{k}={valor} (en tu entorno)"));
    }
    for archivo in ["settings.json", "settings.local.json"] {
        let ruta = home.join(".claude").join(archivo);
        let Some(json) = fs::read_to_string(&ruta).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { continue };
        let Some(env) = json["env"].as_object() else { continue };
        for (k, valor) in env.iter().filter(|(k, _)| es_destino(k)) {
            if let Some(valor) = valor.as_str().filter(|x| !x.is_empty() && !es_local(x)) {
                v.push(format!("{k}={valor} (en ~/.claude/{archivo})"));
            }
        }
    }
    v
}

fn es_de_dak(texto: &str) -> bool {
    serde_json::from_str::<Value>(texto).ok().and_then(|v| v["env"]["DAK_GESTIONADO"].as_str().map(|s| s == "1")).unwrap_or(false)
}

pub fn instalar(home: &Path, puerto: u16, destino: Option<&Path>) -> io::Result<Resultado> {
    instalar_con(home, puerto, destino, true)
}

/// Como `instalar`; con `telemetria: false` el archivo no lleva las variables `OTEL_*`.
pub fn instalar_con(home: &Path, puerto: u16, destino: Option<&Path>, telemetria: bool) -> io::Result<Resultado> {
    let destino = destino.map(Path::to_path_buf).unwrap_or_else(|| ruta(home));
    if let Ok(previo) = fs::read_to_string(&destino) {
        if !es_de_dak(&previo) {
            return Ok(Resultado::Ajeno(destino));
        }
    } else if destino.exists() {
        return Ok(Resultado::Ajeno(destino));
    }
    if let Some(dir) = destino.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut texto = serde_json::to_string_pretty(&generar_con(home, puerto, telemetria)).expect("json");
    texto.push('\n');
    let tmp = destino.with_extension("json.tmp");
    fs::write(&tmp, texto)?;
    fs::rename(&tmp, &destino)?;
    Ok(Resultado::Escrito(destino))
}

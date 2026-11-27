//! Intérprete de hooks de Claude Code. Lectura por rutas sobre `Value`: un campo
//! nuevo o ausente no rompe; el evento desconocido no es error (contrato tolerante).
//! Del texto del pedido (`prompt`) se leen solo los primeros 120 caracteres, y solo para la memoria.

use super::{limpiar, una_linea, Cambio, ErrorFormato, TOPE_ID, TOPE_PEDIDO, TOPE_RESULTADO, TOPE_RESUMEN, TOPE_RUTA, TOPE_TEXTO};
use dak_proto::Actividad;
use serde_json::Value;

/// Texto del campo, sin controles y recortado a `max` caracteres; vacío = ausente.
fn texto_max(v: &Value, clave: &str, max: usize) -> Option<String> {
    Some(limpiar(v.get(clave)?.as_str()?, max)).filter(|s| !s.is_empty())
}

fn texto(v: &Value, clave: &str) -> Option<String> {
    texto_max(v, clave, TOPE_TEXTO)
}

/// Nombre del skill en `PreToolUse` con `tool_name == "Skill"`. La documentación no fija el
/// esquema de `tool_input` de `Skill`: se prueba `skill` y, por tolerancia, otros nombres.
fn nombre_skill(v: &Value) -> Option<String> {
    let entrada = v.get("tool_input")?;
    ["skill", "skill_name", "name", "command"].iter().find_map(|k| texto(entrada, k))
}

/// Nombre de la etiqueta que abre una línea (`<system-reminder>` → `system-reminder`). Solo es etiqueta
/// `<[a-zA-Z][\w-]*[ >]`: un `<- mira esto` o un `<3` son texto.
fn etiqueta_abierta(l: &str) -> Option<&str> {
    let r = l.strip_prefix('<')?;
    if !r.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let fin = r.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_')))?;
    matches!(r[fin..].chars().next(), Some(' ' | '>')).then(|| &r[..fin])
}

/// Las primeras palabras de un `prompt`. Si empieza con `<` (bloques del sistema o pegados) se saltan
/// los bloques de etiquetas y se toma la primera línea de texto que quede fuera de ellos. `None` si no
/// hay nada visible.
fn texto_pedido(prompt: &str) -> Option<String> {
    let bruto = if etiqueta_abierta(prompt.trim_start()).is_some() {
        let mut dentro: Option<String> = None;
        let mut hallada = None;
        for l in prompt.lines() {
            let l = l.trim();
            if let Some(nombre) = &dentro {
                if l.contains(&format!("</{nombre}>")) {
                    dentro = None;
                }
                continue;
            }
            if l.is_empty() {
                continue;
            }
            if let Some(nombre) = etiqueta_abierta(l) {
                if !l.contains(&format!("</{nombre}>")) && !l.ends_with("/>") {
                    dentro = Some(nombre.to_string());
                }
                continue;
            }
            hallada = Some(l);
            break;
        }
        hallada?
    } else {
        prompt
    };
    Some(una_linea(bruto, TOPE_PEDIDO)).filter(|t| !t.is_empty())
}

/// Topes de los textos de una llamada a `Agent` y del nombre de una herramienta (caracteres).
const TOPE_DESCRIPCION: usize = 80;
const TOPE_MODELO: usize = 40;
const TOPE_NOMBRE_HERRAMIENTA: usize = 48;

/// Herramientas que lanzan un subagente (`Task` era el nombre anterior).
fn es_agente(nombre: &str) -> bool {
    matches!(nombre, "Agent" | "Task")
}

/// Último componente de una ruta (con `/` o `\`); vacío si termina en separador.
fn basename(ruta: &str) -> &str {
    ruta.rsplit(['/', '\\']).next().unwrap_or("")
}

/// Solo el dominio de una URL: sin esquema, usuario, puerto, ruta ni consulta. La autoridad es lo que va
/// hasta la primera `/`, `?` o `#`; el usuario y la clave, hasta el ÚLTIMO `@` de ella. `None` si algo no
/// cuadra (puerto que no es un número, anfitrión que no es un dominio, IPv6...).
fn dominio(url: &str) -> Option<String> {
    let url = url.trim();
    let resto = match url.split_once("://") {
        Some((esquema, r)) if !esquema.is_empty() && esquema.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) => r,
        Some(_) => return None,
        None => url,
    };
    let autoridad = resto.split(['/', '?', '#']).next()?;
    // Un navegador toma `\` por `/` y ignora ciertos caracteres: con alguno en la autoridad no se sabe a qué
    // anfitrión va (`https://evil.com\@good.com` va a evil.com), así que no se enseña nada.
    if autoridad.chars().any(|c| c == '\\' || c.is_whitespace() || c.is_control()) {
        return None;
    }
    let anfitrion_y_puerto = autoridad.rsplit('@').next()?;
    let (anfitrion, puerto) = match anfitrion_y_puerto.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (anfitrion_y_puerto, None),
    };
    if let Some(p) = puerto {
        if p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()) || p.parse::<u32>().ok()? > 65_535 {
            return None;
        }
    }
    let anfitrion = anfitrion.to_ascii_lowercase();
    let etiquetas: Vec<&str> = anfitrion.split('.').collect();
    let etiquetas_validas = etiquetas.iter().all(|e| {
        !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && !e.starts_with('-') && !e.ends_with('-')
    });
    if !(anfitrion.len() <= 253 && etiquetas.len() >= 2 && etiquetas_validas) {
        return None;
    }
    Some(registrable(&etiquetas))
}

/// El dominio registrable aproximado: las dos últimas etiquetas, o las tres si la penúltima es genérica
/// (`co`, `com`, `org`, `net`, `gov`, `edu`) y la última tiene dos letras (`ejemplo.co.uk`). Así un token
/// puesto en un subdominio no se enseña.
fn registrable(etiquetas: &[&str]) -> String {
    let n = etiquetas.len();
    let tres = n >= 3 && matches!(etiquetas[n - 2], "co" | "com" | "org" | "net" | "gov" | "edu") && etiquetas[n - 1].len() == 2;
    etiquetas[n - if tres { 3 } else { 2 }..].join(".")
}

/// Una palabra de la línea de shell ya sin comillas. `limpia`: en el texto original no llevaba comillas ni
/// barras invertidas, así que lo que se ve es lo que bash ejecutaría sin interpretar nada.
struct Palabra {
    texto: String,
    limpia: bool,
}

/// Las palabras del primer comando de una línea de shell, troceadas como lo hace bash: solo el espacio y el
/// tabulador separan (el espacio duro NO), y se corta en el primer `|`, `;`, `&` o salto de línea que no
/// esté entre comillas. Una comilla sin cerrar se lleva el resto de la línea.
fn palabras_del_primer_comando(linea: &str) -> Vec<Palabra> {
    let mut palabras = Vec::new();
    let mut actual = String::new();
    let mut hay = false;
    let mut limpia = true;
    let mut comilla: Option<char> = None;
    let mut it = linea.chars();
    while let Some(c) = it.next() {
        match (comilla, c) {
            (Some(q), c) if c == q => comilla = None,
            (Some('"'), '\\') => {
                if let Some(x) = it.next() {
                    actual.push(x);
                }
            }
            (Some(_), c) => actual.push(c),
            (None, '\'' | '"') => {
                comilla = Some(c);
                hay = true;
                limpia = false;
            }
            (None, '\\') => {
                limpia = false;
                if let Some(x) = it.next() {
                    actual.push(x);
                    hay = true;
                }
            }
            (None, '|' | ';' | '&' | '\n') => break,
            (None, ' ' | '\t') => {
                if hay {
                    palabras.push(Palabra { texto: std::mem::take(&mut actual), limpia });
                    hay = false;
                    limpia = true;
                }
            }
            (None, c) => {
                actual.push(c);
                hay = true;
            }
        }
    }
    if hay {
        palabras.push(Palabra { texto: actual, limpia });
    }
    palabras
}

/// Órdenes cuyo nombre se puede enseñar. Cualquier otra (un script, una herramienta propia, un token pegado
/// donde iría la orden) se resume como «comando»: el nombre mismo podría ser un secreto.
const ORDENES_CONOCIDAS: &[&str] = &[
    "git", "cargo", "npm", "pnpm", "npx", "yarn", "bun", "node", "deno", "python", "python3", "pip", "pip3", "uv", "ls", "cat", "head", "tail",
    "grep", "rg", "find", "sed", "awk", "jq", "curl", "wget", "docker", "docker-compose", "kubectl", "helm", "ssh", "scp", "rsync", "make", "cmake",
    "bash", "sh", "zsh", "mkdir", "cp", "mv", "rm", "touch", "chmod", "chown", "tar", "unzip", "zip", "gzip", "gh", "dak", "dakd",
    "ffmpeg", "psql", "mysql", "sqlite3", "wrangler", "vercel", "netlify", "go", "rustc", "rustup", "tsc", "eslint", "prettier", "vitest", "jest",
    "pytest", "ruff", "mypy", "black", "cd", "echo", "printf", "export", "pwd", "which", "env", "diff", "patch", "less", "more", "wc", "sort", "uniq",
    "cut", "tr", "xargs", "tee", "date", "sleep", "kill", "ps", "df", "du", "ln", "stat", "file", "code", "vim", "nvim", "nano", "claude", "tmux",
    "terraform", "aws", "gcloud", "az", "dotnet", "java", "javac", "mvn", "gradle", "ruby", "gem", "bundle", "rake", "php", "composer", "systemctl",
    "journalctl", "test", "true", "false",
];

/// De esas, las que tienen subcomandos (`git status`) y, por orden, los únicos que se enseñan: cualquier otra
/// segunda palabra (un token pegado donde iría el subcomando) no se muestra.
const SUBCOMANDOS: &[(&str, &[&str])] = &[
    ("git", &["status", "diff", "log", "add", "commit", "push", "pull", "fetch", "checkout", "switch", "branch", "merge", "rebase", "stash", "show", "restore", "reset", "tag", "clone", "worktree"]),
    ("cargo", &["build", "test", "check", "run", "clippy", "fmt", "clean", "add", "update", "doc", "bench", "install"]),
    ("npm", &["install", "run", "test", "build", "ci", "add", "remove", "update", "exec", "dev", "start"]),
    ("pnpm", &["install", "run", "test", "build", "ci", "add", "remove", "update", "exec", "dev", "start"]),
    ("docker", &["build", "run", "ps", "logs", "exec", "compose", "pull", "push", "images"]),
    ("kubectl", &["get", "describe", "logs", "apply", "delete"]),
    ("gh", &["pr", "issue", "repo", "run", "auth", "api"]),
    ("uv", &["install", "sync", "run", "add", "pip"]),
    ("pip", &["install", "sync", "run", "add", "pip"]),
    ("go", &["build", "test", "run", "mod", "vet", "fmt"]),
    ("rustup", &["update", "show", "default"]),
    ("dak", &["status", "instalar", "abrir"]),
    (
        "wrangler",
        &[
            "docs", "complete", "email", "auth", "login", "logout", "whoami", "ai", "ai-search", "browser", "containers", "delete", "deploy", "deployments", "dev",
            "dispatch-namespace", "init", "pages", "preview", "queues", "rollback", "secret", "setup", "tail", "triggers", "types", "versions", "vpc", "workflows",
            "d1", "hyperdrive", "kv", "pipelines", "r2", "secrets-store", "vectorize", "cert", "mtls-certificate", "tunnel",
        ],
    ),
];

fn es_asignacion(p: &str) -> bool {
    match p.split_once('=') {
        Some((n, _)) => n.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
        None => false,
    }
}

/// Qué enseñar de un comando de Bash sin `description`: por lista blanca. La orden del primer comando si
/// es conocida y se escribió sin comillas ni barras invertidas, y su subcomando solo si está en la lista de
/// esa orden; si no, «comando». Nunca argumentos, opciones, rutas, URLs ni valores (pueden llevar secretos).
/// `None` si la línea está vacía.
fn orden_corta(comando: &str) -> Option<String> {
    let palabras = palabras_del_primer_comando(comando);
    if palabras.is_empty() {
        return None;
    }
    let mut resto = palabras.iter().skip_while(|p| es_asignacion(&p.texto));
    let Some(orden) = resto.next() else { return Some("comando".to_string()) };
    // Si la orden necesita des-entrecomillado (`"git"`, `g\it`) no se adivina qué ejecuta.
    let nombre = basename(&orden.texto);
    if !orden.limpia || !ORDENES_CONOCIDAS.contains(&nombre) {
        return Some("comando".to_string());
    }
    let permitidos = SUBCOMANDOS.iter().find(|(o, _)| *o == nombre).map(|(_, s)| *s);
    match (resto.next(), permitidos) {
        (Some(sub), Some(lista)) if sub.limpia && lista.contains(&sub.texto.as_str()) => Some(format!("{nombre} {}", sub.texto)),
        _ => Some(nombre.to_string()),
    }
}

/// Resumen corto de lo que hace una herramienta, para mostrarlo al usuario. Nunca contenido de archivos,
/// ni el comando entero, ni lo que se busca o se pide: la regla está probada en `tests/hooks.rs`.
pub fn resumen_herramienta(nombre: &str, entrada: Option<&Value>) -> Option<String> {
    let campo = |k: &str| entrada.and_then(|e| e.get(k)).and_then(Value::as_str);
    let r = match nombre {
        "Bash" => match campo("description").map(|d| una_linea(d, TOPE_RESUMEN)).filter(|d| !d.is_empty()) {
            Some(d) => Some(d),
            None => campo("command").and_then(orden_corta),
        },
        "Read" | "Edit" | "Write" | "MultiEdit" => campo("file_path").map(|p| una_linea(basename(p), TOPE_RESUMEN)),
        "NotebookEdit" | "NotebookRead" => campo("notebook_path").map(|p| una_linea(basename(p), TOPE_RESUMEN)),
        "Grep" | "Glob" => Some("buscar".to_string()),
        // Una URL rara no se enseña: «web».
        "WebFetch" => campo("url").map(|u| dominio(u).unwrap_or_else(|| "web".to_string())),
        _ => None,
    };
    r.filter(|t| !t.is_empty())
}

/// Primera línea con algo visible de un texto, saneada y de a lo sumo `TOPE_RESULTADO` caracteres.
fn primera_linea(texto: &str) -> Option<String> {
    let inicio: String = texto.chars().take(TOPE_RESULTADO * 40).collect();
    inicio.lines().map(|l| una_linea(l, TOPE_RESULTADO)).find(|l| !l.is_empty())
}

/// `notification_type` que significan «espera al usuario».
const ESPERA: [&str; 5] =
    ["permission_prompt", "idle_prompt", "elicitation_dialog", "elicitation_url_dialog", "agent_needs_input"];

fn ahora_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn interpretar(json: &[u8]) -> Result<Vec<Cambio>, ErrorFormato> {
    interpretar_en(json, ahora_ms())
}

/// Igual que `interpretar`, con la hora (ms) que se pone a los cambios con sello de tiempo:
/// los hooks no traen la suya.
pub fn interpretar_en(json: &[u8], ahora_ms: i64) -> Result<Vec<Cambio>, ErrorFormato> {
    let v: Value = serde_json::from_slice(json).map_err(|e| ErrorFormato(format!("JSON inválido: {e}")))?;
    let evento = texto(&v, "hook_event_name").ok_or_else(|| ErrorFormato("falta hook_event_name".into()))?;
    let sesion = || texto_max(&v, "session_id", TOPE_ID).ok_or_else(|| ErrorFormato("falta session_id".into()));
    let actividad = |session_id: String, a: Actividad| Cambio::Actividad {
        session_id,
        cwd: texto_max(&v, "cwd", TOPE_RUTA),
        actividad: a,
    };
    let subagente = |inicio: bool| -> Result<Vec<Cambio>, ErrorFormato> {
        Ok(vec![Cambio::Subagente {
            session_id: sesion()?,
            inicio,
            agente_id: texto(&v, "agent_id"),
            tipo: texto(&v, "agent_type"),
            ts_ms: ahora_ms,
            resultado: if inicio { None } else { v.get("last_assistant_message").and_then(Value::as_str).and_then(primera_linea) },
        }])
    };
    match evento.as_str() {
        "SessionStart" => {
            let id = sesion()?;
            Ok(vec![actividad(id.clone(), Actividad::Quieta), Cambio::Inicio { session_id: id }])
        }
        "Stop" => {
            let id = sesion()?;
            Ok(vec![actividad(id.clone(), Actividad::Quieta), Cambio::Parada { session_id: id }])
        }
        "Notification" => {
            let id = sesion()?;
            // Solo los avisos que esperan al usuario cambian la actividad; `auth_success`,
            // `agent_completed`, etc. no. Sin `notification_type` se mantiene la espera.
            let espera = match texto(&v, "notification_type").as_deref() {
                None => true,
                Some(t) => ESPERA.contains(&t),
            };
            Ok(if espera { vec![actividad(id, Actividad::EsperandoRespuesta)] } else { vec![] })
        }
        "UserPromptExpansion" => {
            let id = sesion()?;
            let mut r = Vec::new();
            // Solo `slash_command` (skills y comandos); un `mcp_prompt` no es un skill.
            let es_skill = texto(&v, "expansion_type").as_deref() == Some("slash_command");
            if let (true, Some(nombre)) = (es_skill, texto(&v, "command_name")) {
                r.push(Cambio::Skill { session_id: id.clone(), nombre });
            }
            r.push(Cambio::Pedido { session_id: id, ts_ms: ahora_ms, texto: None });
            Ok(r)
        }
        "PostToolUse" => {
            let id = sesion()?;
            let mut r = vec![actividad(id.clone(), Actividad::Trabajando)];
            // Un `Agent` lanzado en segundo plano responde con el id del subagente y su modelo resuelto.
            if texto(&v, "tool_name").as_deref().is_some_and(es_agente) {
                let leer = |de: Option<&Value>, k: &str, max: usize| {
                    de.and_then(|x| x.get(k)).and_then(Value::as_str).map(|t| una_linea(t, max)).filter(|t| !t.is_empty())
                };
                let (resp, entrada) = (v.get("tool_response"), v.get("tool_input"));
                let tool_use_id = texto_max(&v, "tool_use_id", TOPE_ID);
                let descripcion = leer(resp, "description", TOPE_DESCRIPCION).or_else(|| leer(entrada, "description", TOPE_DESCRIPCION));
                if let Some(agente_id) = leer(resp, "agentId", TOPE_ID) {
                    let asincrono = resp.is_some_and(|x| x.get("isAsync").and_then(Value::as_bool) == Some(true) || x.get("status").and_then(Value::as_str) == Some("async_launched"));
                    r.push(Cambio::AgenteLanzado {
                        session_id: id,
                        agente_id,
                        segundo_plano: asincrono,
                        tool_use_id,
                        descripcion,
                        modelo: leer(resp, "resolvedModel", TOPE_MODELO).or_else(|| leer(entrada, "model", TOPE_MODELO)),
                    });
                } else {
                    r.push(Cambio::LlamadaTerminada { session_id: id, tool_use_id, descripcion });
                }
            }
            Ok(r)
        }
        "UserPromptSubmit" => {
            let id = sesion()?;
            let prompt = v.get("prompt").and_then(Value::as_str);
            let mut r = vec![actividad(id.clone(), Actividad::Trabajando)];
            // El aviso de una tarea en segundo plano que terminó lo escribe el sistema, no el usuario:
            // no abre una tarjeta nueva en el flujo.
            if !prompt.is_some_and(|p| p.trim_start().starts_with("<task-notification")) {
                r.push(Cambio::Pedido { session_id: id, ts_ms: ahora_ms, texto: prompt.and_then(texto_pedido) });
            }
            Ok(r)
        }
        "PreToolUse" => {
            let id = sesion()?;
            let mut r = vec![actividad(id.clone(), Actividad::Trabajando)];
            match texto(&v, "tool_name").as_deref() {
                Some("Skill") => {
                    if let Some(nombre) = nombre_skill(&v) {
                        r.push(Cambio::Skill { session_id: id, nombre });
                    }
                }
                Some(n) if es_agente(n) => {
                    let de = |k: &str, max: usize| {
                        v.get("tool_input").and_then(|x| x.get(k)).and_then(Value::as_str).map(|t| una_linea(t, max)).filter(|t| !t.is_empty())
                    };
                    r.push(Cambio::LlamadaAgente {
                        session_id: id,
                        tipo: de("subagent_type", TOPE_TEXTO),
                        descripcion: de("description", TOPE_DESCRIPCION),
                        modelo: de("model", TOPE_MODELO),
                        segundo_plano: v.get("tool_input").and_then(|x| x.get("run_in_background")).and_then(Value::as_bool) == Some(true),
                        tool_use_id: texto_max(&v, "tool_use_id", TOPE_ID),
                    });
                }
                Some(n) => r.push(Cambio::Herramienta {
                    session_id: id,
                    agente_id: texto(&v, "agent_id"),
                    nombre: una_linea(n, TOPE_NOMBRE_HERRAMIENTA),
                    resumen: resumen_herramienta(n, v.get("tool_input")),
                }),
                None => {}
            }
            Ok(r)
        }
        "SubagentStart" => subagente(true),
        "SubagentStop" => subagente(false),
        "SessionEnd" => Ok(vec![Cambio::Fin { session_id: sesion()? }]),
        _ => Ok(vec![]),
    }
}

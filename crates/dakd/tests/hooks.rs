use dak_proto::Actividad;
use dakd::fuentes::{hooks::interpretar_en, Cambio};

const AHORA: i64 = 1_700_000_000_000;
const SID: &str = "sesion-hook-0001";
const CWD: &str = "/ruta/de/prueba";

fn act(a: Actividad) -> Cambio {
    Cambio::Actividad { session_id: SID.into(), cwd: Some(CWD.into()), actividad: a }
}

macro_rules! fx {
    ($n:literal) => {
        include_bytes!(concat!("fixtures/", $n)) as &[u8]
    };
}

#[test]
fn session_start_deja_quieta_y_reinicia() {
    assert_eq!(interpretar_en(fx!("hook-session-start.json"), AHORA).unwrap(), vec![act(Actividad::Quieta), Cambio::Inicio { session_id: SID.into() }]);
}

#[test]
fn user_prompt_submit_trabaja_y_senala_pedido_con_sus_primeras_palabras() {
    let r = interpretar_en(fx!("hook-user-prompt-submit.json"), AHORA).unwrap();
    assert_eq!(
        r,
        vec![act(Actividad::Trabajando), Cambio::Pedido { session_id: SID.into(), ts_ms: AHORA, texto: Some("TEXTO-INVENTADO-DEL-PEDIDO".into()) }]
    );
}

/// El `Cambio::Pedido` que sale de un `UserPromptSubmit` con ese `prompt`.
fn pedido_de(prompt: &str) -> Option<Option<String>> {
    let j = serde_json::json!({"session_id": SID, "hook_event_name": "UserPromptSubmit", "prompt": prompt});
    interpretar_en(j.to_string().as_bytes(), AHORA).unwrap().into_iter().find_map(|c| match c {
        Cambio::Pedido { texto, .. } => Some(texto),
        _ => None,
    })
}

#[test]
fn prompt_recortado_120() {
    let t = pedido_de(&"a".repeat(300)).unwrap().unwrap();
    assert_eq!(t.chars().count(), 120);
    // Por caracteres, no por bytes: nunca parte una letra con tilde.
    let t = pedido_de(&"\u{f1}".repeat(300)).unwrap().unwrap();
    assert_eq!((t.chars().count(), t.chars().all(|c| c == '\u{f1}')), (120, true));
    // Corto: tal cual.
    assert_eq!(pedido_de("arregla el lateral").unwrap().as_deref(), Some("arregla el lateral"));
}

#[test]
fn prompt_saneado() {
    // Controles, escapes de terminal, caracteres bidireccionales y de ancho cero.
    let t = pedido_de("hola\u{1b}[31m\tmun\u{200b}do\u{202e} \u{7}fin\u{1b}]0;titulo\u{7}!").unwrap().unwrap();
    assert_eq!(t, "hola mundo fin!");
    // Saltos de línea y espacios repetidos pasan a un espacio.
    assert_eq!(pedido_de("  uno\n\n  dos \r\n tres  ").unwrap().as_deref(), Some("uno dos tres"));
    // Sin nada visible: no hay texto, pero el pedido existe.
    assert_eq!(pedido_de(" \n\u{1b}[0m\u{200b}\t").unwrap(), None);
}

#[test]
fn prompt_salta_etiquetas() {
    // Un prompt que empieza con etiquetas: se salta el bloque y se toma la primera línea de texto.
    let p = "<system-reminder>\nLo que dice el recordatorio\ny más\n</system-reminder>\n<otra-cosa>x</otra-cosa>\nHaz el cambio pedido\nsegunda línea";
    assert_eq!(pedido_de(p).unwrap().as_deref(), Some("Haz el cambio pedido"));
    // Etiqueta de una sola línea.
    assert_eq!(pedido_de("<contexto a=\"1\">algo</contexto>\nPide esto").unwrap().as_deref(), Some("Pide esto"));
    // Solo etiquetas: sin texto.
    assert_eq!(pedido_de("<system-reminder>\nsolo recordatorio\n</system-reminder>").unwrap(), None);
    // Sin etiquetas, un `<` en medio no importa.
    assert_eq!(pedido_de("usa Vec<u8> aquí").unwrap().as_deref(), Some("usa Vec<u8> aquí"));
}

#[test]
fn aviso_de_tarea_del_sistema_no_es_un_pedido_del_usuario() {
    let p = "<task-notification>\n<task-id>abc</task-id>\n<summary>listo</summary>\n</task-notification>";
    let j = serde_json::json!({"session_id": SID, "cwd": CWD, "hook_event_name": "UserPromptSubmit", "prompt": p});
    // Sigue trabajando, pero no abre una tarjeta nueva en el flujo.
    assert_eq!(interpretar_en(j.to_string().as_bytes(), AHORA).unwrap(), vec![act(Actividad::Trabajando)]);
}

#[test]
fn prompt_ausente_o_no_texto_da_pedido_sin_texto() {
    let j = br#"{"session_id":"s","hook_event_name":"UserPromptSubmit"}"#;
    assert!(interpretar_en(j, AHORA).unwrap().contains(&Cambio::Pedido { session_id: "s".into(), ts_ms: AHORA, texto: None }));
    let j = br#"{"session_id":"s","hook_event_name":"UserPromptSubmit","prompt":{"a":1}}"#;
    assert!(interpretar_en(j, AHORA).unwrap().contains(&Cambio::Pedido { session_id: "s".into(), ts_ms: AHORA, texto: None }));
}

#[test]
fn pre_tool_use_skill_da_actividad_y_skill() {
    assert_eq!(
        interpretar_en(fx!("hook-pre-tool-use-skill.json"), AHORA).unwrap(),
        vec![act(Actividad::Trabajando), Cambio::Skill { session_id: SID.into(), nombre: "plantillas:brainstorming".into() }]
    );
}

#[test]
fn pre_tool_use_otras_herramientas_trabajan_y_se_anotan() {
    assert_eq!(
        interpretar_en(fx!("hook-pre-tool-use-bash.json"), AHORA).unwrap(),
        vec![act(Actividad::Trabajando), herramienta(None, "Bash", Some("Lista"))]
    );
}

#[test]
fn post_tool_use_trabaja() {
    assert_eq!(interpretar_en(fx!("hook-post-tool-use.json"), AHORA).unwrap(), vec![act(Actividad::Trabajando)]);
}

#[test]
fn subagent_start() {
    assert_eq!(
        interpretar_en(fx!("hook-subagent-start.json"), AHORA).unwrap(),
        vec![Cambio::Subagente {
            session_id: SID.into(),
            inicio: true,
            agente_id: Some("agent-abc123".into()),
            tipo: Some("Explore".into()),
            ts_ms: AHORA,
            resultado: None
        }]
    );
}

#[test]
fn subagent_stop() {
    assert_eq!(
        interpretar_en(fx!("hook-subagent-stop.json"), AHORA).unwrap(),
        vec![Cambio::Subagente {
            session_id: SID.into(),
            inicio: false,
            agente_id: Some("agent-abc123".into()),
            tipo: Some("Explore".into()),
            ts_ms: AHORA,
            resultado: Some("Listo.".into())
        }]
    );
}

#[test]
fn subagente_sin_id_ni_tipo() {
    let j = br#"{"session_id":"s","hook_event_name":"SubagentStart"}"#;
    assert_eq!(
        interpretar_en(j, AHORA).unwrap(),
        vec![Cambio::Subagente { session_id: "s".into(), inicio: true, agente_id: None, tipo: None, ts_ms: AHORA, resultado: None }]
    );
}

#[test]
fn notification_espera_respuesta() {
    assert_eq!(interpretar_en(fx!("hook-notification.json"), AHORA).unwrap(), vec![act(Actividad::EsperandoRespuesta)]);
}

#[test]
fn stop_deja_quieta_y_senala_la_parada() {
    assert_eq!(interpretar_en(fx!("hook-stop.json"), AHORA).unwrap(), vec![act(Actividad::Quieta), Cambio::Parada { session_id: SID.into() }]);
}

#[test]
fn session_end_es_fin() {
    assert_eq!(interpretar_en(fx!("hook-session-end.json"), AHORA).unwrap(), vec![Cambio::Fin { session_id: SID.into() }]);
}

#[test]
fn evento_desconocido_no_es_error() {
    assert_eq!(interpretar_en(fx!("hook-desconocido.json"), AHORA).unwrap(), vec![]);
}

#[test]
fn sin_session_id_es_error() {
    assert!(interpretar_en(fx!("hook-sin-session.json"), AHORA).is_err());
}

#[test]
fn json_roto_o_sin_evento_es_error() {
    assert!(interpretar_en(b"{", AHORA).is_err());
    assert!(interpretar_en(br#"{"session_id":"s"}"#, AHORA).is_err());
}

#[test]
fn skill_sin_nombre_solo_da_actividad() {
    let j = br#"{"session_id":"s","hook_event_name":"PreToolUse","tool_name":"Skill","tool_input":{}}"#;
    assert_eq!(
        interpretar_en(j, AHORA).unwrap(),
        vec![Cambio::Actividad { session_id: "s".into(), cwd: None, actividad: Actividad::Trabajando }]
    );
}

#[test]
fn notification_que_no_espera_no_cambia_actividad() {
    assert_eq!(interpretar_en(fx!("hook-notification-auth.json"), AHORA).unwrap(), vec![]);
    for t in ["idle_prompt", "elicitation_dialog"] {
        let j = format!(r#"{{"session_id":"s","hook_event_name":"Notification","notification_type":"{t}"}}"#);
        assert_eq!(interpretar_en(j.as_bytes(), AHORA).unwrap().len(), 1, "{t}");
    }
}

#[test]
fn notification_sin_tipo_espera_respuesta() {
    let j = br#"{"session_id":"s","hook_event_name":"Notification"}"#;
    assert_eq!(
        interpretar_en(j, AHORA).unwrap(),
        vec![Cambio::Actividad { session_id: "s".into(), cwd: None, actividad: Actividad::EsperandoRespuesta }]
    );
}

#[test]
fn user_prompt_expansion_da_skill_y_pedido_sin_texto() {
    let r = interpretar_en(fx!("hook-user-prompt-expansion.json"), AHORA).unwrap();
    assert_eq!(
        r,
        vec![
            Cambio::Skill { session_id: SID.into(), nombre: "my-plugin:example-skill".into() },
            Cambio::Pedido { session_id: SID.into(), ts_ms: AHORA, texto: None }
        ]
    );
    assert!(!format!("{r:?}").contains("SECRETO"));
}

#[test]
fn mcp_prompt_no_es_skill() {
    let j = br#"{"session_id":"s","hook_event_name":"UserPromptExpansion","expansion_type":"mcp_prompt","command_name":"servidor:prompt"}"#;
    assert_eq!(interpretar_en(j, AHORA).unwrap(), vec![Cambio::Pedido { session_id: "s".into(), ts_ms: AHORA, texto: None }]);
}

fn herramienta(agente: Option<&str>, nombre: &str, resumen: Option<&str>) -> Cambio {
    Cambio::Herramienta { session_id: SID.into(), agente_id: agente.map(Into::into), nombre: nombre.into(), resumen: resumen.map(Into::into) }
}

/// El resumen del `Cambio::Herramienta` que sale de un `PreToolUse` de `nombre` con ese `tool_input`.
fn resumen_de(nombre: &str, entrada: serde_json::Value) -> Option<String> {
    let j = serde_json::json!({"session_id": SID, "hook_event_name": "PreToolUse", "tool_name": nombre, "tool_input": entrada});
    interpretar_en(j.to_string().as_bytes(), AHORA).unwrap().into_iter().find_map(|c| match c {
        Cambio::Herramienta { resumen, .. } => Some(resumen),
        _ => None,
    })?
}

#[test]
fn bash_sin_comando_entero() {
    // Con `description`, esa (la escribe el modelo para el usuario).
    assert_eq!(
        resumen_de("Bash", serde_json::json!({"command": "curl -H 'Authorization: Bearer SECRETO' x", "description": "Pide la lista"})).as_deref(),
        Some("Pide la lista")
    );
    let r = |c: &str| resumen_de("Bash", serde_json::json!({ "command": c }));
    // Sin ella: la orden (si es conocida) y su subcomando (si es una palabra suelta), nunca los argumentos.
    assert_eq!(r("cargo test --workspace -- --nocapture").as_deref(), Some("cargo test"));
    assert_eq!(r("git commit -m \"mensaje SECRETO\"").as_deref(), Some("git commit"));
    assert_eq!(r("/usr/bin/git status").as_deref(), Some("git status"));
    assert_eq!(r("ls").as_deref(), Some("ls"));
    assert_eq!(r("cat /etc/passwd").as_deref(), Some("cat"));
    assert_eq!(r("curl https://usuario:SECRETO@host.example/x").as_deref(), Some("curl"));
    assert_eq!(r("docker run -e X=1 imagen").as_deref(), Some("docker run"));
    assert_eq!(r("gh auth login --with-token").as_deref(), Some("gh auth"));
    // Asignaciones de entorno delante, con comillas y espacios: se saltan enteras.
    assert_eq!(r("TOKEN=SECRETO cargo build").as_deref(), Some("cargo build"));
    assert_eq!(r("TOKEN='abc def' cargo build").as_deref(), Some("cargo build"));
    assert_eq!(r("PGPASSWORD=\"mi clave\" psql").as_deref(), Some("psql"));
    assert_eq!(r("A=1 B='x y' C=\"z w\" npm install").as_deref(), Some("npm install"));
    // De una tubería o una lista, solo el primer comando.
    assert_eq!(r("cat archivo | grep SECRETO").as_deref(), Some("cat"));
    assert_eq!(r("cd /x && cargo test").as_deref(), Some("cd"));
    // El segundo token solo si la primera orden admite subcomandos y es [a-z][a-z-]{0,14}.
    assert_eq!(r("git ghp_SECRETO123").as_deref(), Some("git"));
    assert_eq!(r("git Commit").as_deref(), Some("git"));
    assert_eq!(r("cargo subcomandomuylargoquenoes").as_deref(), Some("cargo"));
    assert_eq!(r("git -c algo=SECRETO status").as_deref(), Some("git"));
    assert_eq!(r("ls hunter2").as_deref(), Some("ls"), "ls no admite subcomandos");
    // Fuera de la lista blanca: «comando», sin más.
    assert_eq!(r("echo hunter2 | sudo -S apt update").as_deref(), Some("echo"));
    assert_eq!(r("sudo -S apt update").as_deref(), Some("comando"));
    assert_eq!(r("./deploy.sh SuperSecreta123").as_deref(), Some("comando"));
    assert_eq!(r("sk-ant-api03-SECRETO").as_deref(), Some("comando"));
    assert_eq!(r("ghp_SECRETO | gh auth login --with-token").as_deref(), Some("comando"));
    assert_eq!(r("mi-herramienta-rara --clave SECRETO").as_deref(), Some("comando"));
    assert_eq!(r("FOO=bar").as_deref(), Some("comando"), "solo asignaciones");
    assert_eq!(r("TOKEN='sin cerrar cargo build").as_deref(), Some("comando"));
    assert_eq!(r("$(cat ~/.secreto) status").as_deref(), Some("comando"));
    assert_eq!(r("   ").as_deref(), None);
    // En ningún caso sale un secreto.
    for c in [
        "echo hunter2 | sudo -S apt update",
        "echo ghp_SECRETO | gh auth login --with-token",
        "./deploy.sh SuperSecreta123",
        "PGPASSWORD=\"mi clave\" psql -h x",
        "TOKEN='abc def' cargo build",
        "sk-ant-api03-SECRETO",
        "export API_KEY=SECRETO",
        "curl -u admin:SECRETO https://x.example",
        "mysql -pSECRETO",
    ] {
        let t = r(c).unwrap_or_default();
        for malo in ["hunter2", "SECRETO", "SuperSecreta123", "mi clave", "abc def", "sk-ant", "ghp_", "admin"] {
            assert!(!t.contains(malo), "{c:?} -> {t:?} deja ver {malo}");
        }
    }
    // Nunca más de 60 caracteres, ni saltos de línea, ni la descripción vacía.
    let largo = resumen_de("Bash", serde_json::json!({"description": "d".repeat(200)})).unwrap();
    assert_eq!(largo.chars().count(), 60);
    assert_eq!(resumen_de("Bash", serde_json::json!({"command": "echo a", "description": ""})).as_deref(), Some("echo"));
    assert_eq!(resumen_de("Bash", serde_json::json!({"description": "uno\ndos\u{1b}[31m"})).as_deref(), Some("uno dos"));
}

#[test]
fn edit_solo_basename() {
    let r = |n: &str, k: &str, v: &str| resumen_de(n, serde_json::json!({ k: v, "old_string": "SECRETO", "content": "SECRETO", "new_string": "SECRETO" }));
    assert_eq!(r("Edit", "file_path", "/home/u/proyecto/src/lateral.rs").as_deref(), Some("lateral.rs"));
    assert_eq!(r("Write", "file_path", "/home/u/.ssh/clave-inventada").as_deref(), Some("clave-inventada"));
    assert_eq!(r("Read", "file_path", "C:\\Users\\u\\notas.md").as_deref(), Some("notas.md"));
    assert_eq!(r("NotebookEdit", "notebook_path", "/a/b/analisis.ipynb").as_deref(), Some("analisis.ipynb"));
    assert_eq!(r("Edit", "file_path", "/solo/directorio/").as_deref(), None);
    assert_eq!(r("Edit", "file_path", "").as_deref(), None);
    assert_eq!(resumen_de("Edit", serde_json::json!({"old_string": "SECRETO"})), None);
    // Grep y Glob: no se dice qué se busca.
    assert_eq!(resumen_de("Grep", serde_json::json!({"pattern": "SECRETO", "path": "/x"})).as_deref(), Some("buscar"));
    assert_eq!(resumen_de("Glob", serde_json::json!({"pattern": "**/*.rs"})).as_deref(), Some("buscar"));
}

#[test]
fn web_solo_dominio() {
    let r = |u: &str| resumen_de("WebFetch", serde_json::json!({"url": u, "prompt": "SECRETO"}));
    assert_eq!(r("https://docs.example.org/guia/uno?token=SECRETO#x").as_deref(), Some("example.org"));
    assert_eq!(r("http://usuario:clave@Host.Example.com:8080/p").as_deref(), Some("example.com"));
    assert_eq!(r("sin-esquema.example/ruta").as_deref(), Some("sin-esquema.example"));
    // El usuario y la clave llegan hasta el ÚLTIMO `@` de la autoridad, aunque la clave lleve arrobas.
    assert_eq!(r("https://usuario:cla@ve@host.example/x").as_deref(), Some("host.example"));
    // Un `@` después de la ruta no es de la autoridad; con la autoridad rara no se enseña nada.
    assert_eq!(r("https://john.doe:pa/ss@host.example").as_deref(), Some("web"));
    assert_eq!(r("https://john.doe/ss@host.example").as_deref(), Some("john.doe"));
    assert_eq!(r("https://host.example:99999999/x").as_deref(), Some("web"));
    for rara in ["https://[::1]/x", "no es una url", "", "https://", "https://@/x", "ftp://a b.example", "https://-.example/", "javascript:alert(1)"] {
        assert_eq!(r(rara).as_deref(), Some("web"), "{rara:?}");
    }
    // Nada del secreto sale nunca.
    let t = r("https://u:SECRETO@host.example/p?k=SECRETO").unwrap();
    assert!(!t.contains("SECRETO") && t == "host.example");
    // La búsqueda web no tiene dominio: no se dice qué se busca.
    assert_eq!(resumen_de("WebSearch", serde_json::json!({"query": "SECRETO"})), None);
}

#[test]
fn otras_herramientas_solo_su_nombre() {
    let j = br#"{"session_id":"s","hook_event_name":"PreToolUse","tool_name":"mcp__servidor__haz_algo","tool_input":{"a":"SECRETO"}}"#;
    let r = interpretar_en(j, AHORA).unwrap();
    assert_eq!(r[1], Cambio::Herramienta { session_id: "s".into(), agente_id: None, nombre: "mcp__servidor__haz_algo".into(), resumen: None });
    assert!(!format!("{r:?}").contains("SECRETO"));
    // Sin tool_name no hay herramienta que anotar.
    let j = br#"{"session_id":"s","hook_event_name":"PreToolUse"}"#;
    assert_eq!(interpretar_en(j, AHORA).unwrap().len(), 1);
}

#[test]
fn agent_descripcion_y_modelo() {
    // Antes de lanzarse: lo que el usuario ve de la llamada (el prompt del agente no se lee).
    let r = interpretar_en(fx!("hook-pre-tool-use-agent.json"), AHORA).unwrap();
    assert_eq!(
        r,
        vec![
            act(Actividad::Trabajando),
            Cambio::LlamadaAgente {
                session_id: SID.into(),
                tipo: Some("general-purpose".into()),
                descripcion: Some("Listar carpeta".into()),
                modelo: Some("haiku".into()),
                segundo_plano: false,
                tool_use_id: Some("toolu_agente1".into())
            }
        ]
    );
    assert!(!format!("{r:?}").contains("INSTRUCCIONES"));
    // `Task` es el nombre antiguo de la misma herramienta.
    let j = br#"{"session_id":"s","hook_event_name":"PreToolUse","tool_name":"Task","tool_input":{"description":"Revisar","subagent_type":"ayudante"}}"#;
    assert_eq!(
        interpretar_en(j, AHORA).unwrap()[1],
        Cambio::LlamadaAgente { session_id: "s".into(), tipo: Some("ayudante".into()), descripcion: Some("Revisar".into()), modelo: None, segundo_plano: false, tool_use_id: None }
    );
    // Al lanzarse en segundo plano llega su id y el modelo ya resuelto.
    let r = interpretar_en(fx!("hook-post-tool-use-agent-async.json"), AHORA).unwrap();
    assert_eq!(
        r,
        vec![
            act(Actividad::Trabajando),
            Cambio::AgenteLanzado {
                session_id: SID.into(),
                agente_id: "ac817fa7".into(),
                descripcion: Some("Listar carpeta".into()),
                modelo: Some("claude-haiku-5-5".into()),
                segundo_plano: true,
                tool_use_id: Some("toolu_agente1".into())
            }
        ]
    );
    assert!(!format!("{r:?}").contains("INSTRUCCIONES"));
    // Sin `agentId` en la respuesta (el subagente no llegó a arrancar): la llamada termina sin dueño.
    let j = br#"{"session_id":"s","hook_event_name":"PostToolUse","tool_name":"Agent","tool_use_id":"toolu_x","tool_input":{"description":"x"},"tool_response":{"status":"completed"}}"#;
    let r = interpretar_en(j, AHORA).unwrap();
    assert_eq!(r.len(), 2);
    assert_eq!(r[1], Cambio::LlamadaTerminada { session_id: "s".into(), tool_use_id: Some("toolu_x".into()), descripcion: Some("x".into()) });
}

#[test]
fn herramienta_en_subagente() {
    // Las herramientas que usa un subagente llegan con su `agent_id`.
    assert_eq!(
        interpretar_en(fx!("hook-pre-tool-use-en-subagente.json"), AHORA).unwrap(),
        vec![act(Actividad::Trabajando), herramienta(Some("ac817fa7"), "Bash", Some("Lista los archivos de la carpeta"))]
    );
}

#[test]
fn resultado_primera_linea() {
    let r = interpretar_en(fx!("hook-subagent-stop-real.json"), AHORA).unwrap();
    assert_eq!(
        r,
        vec![Cambio::Subagente {
            session_id: SID.into(),
            inicio: false,
            agente_id: Some("ac817fa7".into()),
            tipo: Some("general-purpose".into()),
            ts_ms: AHORA,
            resultado: Some("Resultado: listo".into())
        }]
    );
    let stop = |m: serde_json::Value| {
        let j = serde_json::json!({"session_id": "s", "hook_event_name": "SubagentStop", "last_assistant_message": m});
        match &interpretar_en(j.to_string().as_bytes(), AHORA).unwrap()[0] {
            Cambio::Subagente { resultado, .. } => resultado.clone(),
            c => panic!("{c:?}"),
        }
    };
    assert_eq!(stop(serde_json::json!("x".repeat(500))).unwrap().chars().count(), 120);
    assert_eq!(stop(serde_json::json!(" \n\t\n  \u{1b}[0m\nhecho\u{202e}\n")).as_deref(), Some("hecho"));
    assert_eq!(stop(serde_json::json!("")), None);
    assert_eq!(stop(serde_json::json!(5)), None);
    assert_eq!(stop(serde_json::Value::Null), None);
}

#[test]
fn run_in_background_senala_la_llamada() {
    let j = br#"{"session_id":"s","hook_event_name":"PreToolUse","tool_name":"Agent","tool_use_id":"t1","tool_input":{"description":"x","run_in_background":true}}"#;
    assert!(matches!(&interpretar_en(j, AHORA).unwrap()[1], Cambio::LlamadaAgente { segundo_plano: true, .. }));
    let j = br#"{"session_id":"s","hook_event_name":"PreToolUse","tool_name":"Agent","tool_input":{"description":"x","run_in_background":false}}"#;
    assert!(matches!(&interpretar_en(j, AHORA).unwrap()[1], Cambio::LlamadaAgente { segundo_plano: false, .. }));
}

#[test]
fn prompt_sin_invisibles() {
    // Etiquetas Unicode (U+E0000..E007F), guion blando, selectores de variación, mongol, hangul de relleno.
    let sucio = "a\u{E0041}\u{E007F}b\u{AD}c\u{FE0F}d\u{FE00}\u{E0100}\u{E01EF}e\u{180E}f\u{3164}g\u{E0000}";
    assert_eq!(pedido_de(sucio).unwrap().as_deref(), Some("abcdefg"));
    // Lo mismo en el resultado de un subagente y en un resumen.
    let j = serde_json::json!({"session_id": "s", "hook_event_name": "SubagentStop", "last_assistant_message": sucio});
    match &interpretar_en(j.to_string().as_bytes(), AHORA).unwrap()[0] {
        Cambio::Subagente { resultado, .. } => assert_eq!(resultado.as_deref(), Some("abcdefg")),
        c => panic!("{c:?}"),
    }
    assert_eq!(resumen_de("Bash", serde_json::json!({"description": sucio})).as_deref(), Some("abcdefg"));
    // Un texto solo de invisibles no es texto.
    assert_eq!(pedido_de("\u{E0041}\u{AD}\u{3164}").unwrap(), None);
    // Los acentos, el emoji y los cuerpos legítimos de ZWJ no se tocan salvo lo que es invisible de verdad.
    assert_eq!(pedido_de("ñandú \u{1f600} ok").unwrap().as_deref(), Some("ñandú \u{1f600} ok"));
}

#[test]
fn pedido_que_empieza_por_menor_sin_ser_etiqueta() {
    for t in ["<- mira esto, por favor", "<3 gracias", "< 5 y > 2", "<>", "<1abc> no es etiqueta", "<=algo", "<\u{f1}and\u{fa}>"] {
        assert_eq!(pedido_de(t).unwrap().as_deref(), Some(t), "{t:?}");
    }
    // Y una línea que parece etiqueta dentro de un bloque no hace perder el texto que viene después.
    assert_eq!(pedido_de("<system-reminder>\nx\n</system-reminder>\n<- ahora esto\nsegunda").unwrap().as_deref(), Some("<- ahora esto"));
    // Las etiquetas de verdad, como siempre.
    assert_eq!(pedido_de("<a href=\"x\">enlace</a>\nHaz esto").unwrap().as_deref(), Some("Haz esto"));
    assert_eq!(pedido_de("<system-reminder>\nrecordatorio\n</system-reminder>\nHaz aquello").unwrap().as_deref(), Some("Haz aquello"));
}

#[test]
fn bash_segundo_token_solo_de_lista_blanca() {
    let r = |c: &str| resumen_de("Bash", serde_json::json!({ "command": c }));
    // Casos que antes dejaban ver un secreto puesto donde iría el subcomando.
    for (c, esperado) in [
        ("cargo hunter", "cargo"),
        ("git hunterpass", "git"),
        ("npm abcdefghijklmno", "npm"),
        ("go supersecretpw", "go"),
        ("uv hunter-two", "uv"),
        ("/usr/bin/git hunter", "git"),
        ("git secreto", "git"),
        ("docker hunter2pw", "docker"),
        ("kubectl secretoabc", "kubectl"),
    ] {
        assert_eq!(r(c).as_deref(), Some(esperado), "{c:?}");
    }
    // Los subcomandos reales siguen viéndose.
    for c in ["git status", "git worktree add x", "cargo clippy", "npm run build", "pnpm install", "docker compose up", "kubectl get pods", "gh pr list", "uv sync", "go vet ./...", "rustup update", "dak status", "wrangler deploy"] {
        let esperado = c.split(' ').take(2).collect::<Vec<_>>().join(" ");
        assert_eq!(r(c).as_deref(), Some(esperado.as_str()), "{c:?}");
    }
}

#[test]
fn bash_trocea_como_bash() {
    let r = |c: &str| resumen_de("Bash", serde_json::json!({ "command": c }));
    // Con comillas o barras invertidas la orden necesita des-entrecomillado: no se adivina.
    assert_eq!(r("\"git\" \"secreto\"").as_deref(), Some("comando"));
    assert_eq!(r("g\\it sec\\reto").as_deref(), Some("comando"));
    assert_eq!(r("'git' status").as_deref(), Some("comando"));
    // Un subcomando entrecomillado tampoco se enseña (pero la orden limpia sí).
    assert_eq!(r("git \"status\"").as_deref(), Some("git"));
    // El espacio duro (NBSP) no separa palabras en bash: es una sola palabra, y no es una orden conocida.
    assert_eq!(r("git\u{a0}secreto").as_deref(), Some("comando"));
    assert_eq!(r("git status\u{a0}secreto").as_deref(), Some("git"));
    // Los tabuladores sí separan.
    assert_eq!(r("git\tstatus").as_deref(), Some("git status"));
}

#[test]
fn web_dominio_registrable_y_autoridad_rara() {
    let r = |u: &str| resumen_de("WebFetch", serde_json::json!({"url": u, "prompt": "x"}));
    // Una barra invertida en la autoridad: un navegador la toma por `/`, así que el destino es otro.
    assert_eq!(r("https://evil.com\\@good.com").as_deref(), Some("web"));
    assert_eq!(r("https://evil.com\\x/p").as_deref(), Some("web"));
    assert_eq!(r("https://a.example\t@b.example/").as_deref(), Some("web"));
    assert_eq!(r("https://a.example\u{7}.b/").as_deref(), Some("web"));
    assert_eq!(r("https://a .example/").as_deref(), Some("web"));
    // Subdominios: solo el dominio registrable aproximado (un token en un subdominio no se ve).
    assert_eq!(r("https://tokenSECRETO123.api.ejemplo.org/x").as_deref(), Some("ejemplo.org"));
    assert_eq!(r("https://a.b.c.ejemplo.dev").as_deref(), Some("ejemplo.dev"));
    assert_eq!(r("https://docs.ejemplo.co.uk/x").as_deref(), Some("ejemplo.co.uk"));
    assert_eq!(r("https://x.ejemplo.com.ar/").as_deref(), Some("ejemplo.com.ar"));
    assert_eq!(r("https://secreto.ejemplo.com/").as_deref(), Some("ejemplo.com"));
    assert_eq!(r("https://ejemplo.com/").as_deref(), Some("ejemplo.com"));
    // La penúltima genérica pero la última no tiene 2 letras: dos etiquetas.
    assert_eq!(r("https://x.co.example/").as_deref(), Some("co.example"));
    assert_eq!(r("https://x.com.example/").as_deref(), Some("com.example"));
}

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use dakd::captura::Captura;
use dakd::registro::Registro;

fn tmp(n: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("dakd-capt-{n}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn modo(p: &std::path::Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[test]
fn captura_reabre_si_se_borra() {
    let d = tmp("reabre");
    let log = Registro::new(&d, 1_000_000);
    let mut c = Captura::new(&d, 1_000_000);
    c.guardar("hooks", br#"{"a":1}"#, &log);
    let ruta = d.join("capturas/hooks.jsonl");
    std::fs::remove_file(&ruta).unwrap();
    c.guardar("hooks", br#"{"a":2}"#, &log);
    assert_eq!(std::fs::read_to_string(&ruta).unwrap(), "{\"a\":2}\n");
    // También si se reemplaza por otro archivo (otro inodo).
    std::fs::rename(&ruta, d.join("capturas/vieja")).unwrap();
    std::fs::write(&ruta, "").unwrap();
    c.guardar("hooks", br#"{"a":3}"#, &log);
    assert_eq!(std::fs::read_to_string(&ruta).unwrap(), "{\"a\":3}\n");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn captura_respeta_tope() {
    let d = tmp("tope");
    let log = Registro::new(&d, 1_000_000);
    let mut c = Captura::new(&d, 30);
    for i in 0..10 {
        c.guardar("hooks", format!(r#"{{"n":{i}}}"#).as_bytes(), &log);
    }
    let ruta = d.join("capturas/hooks.jsonl");
    let t = std::fs::metadata(&ruta).unwrap().len();
    assert!(t <= 30 && t > 0, "tamaño {t}");
    assert_eq!(std::fs::read_to_string(&ruta).unwrap().lines().count(), 3); // 3 x 9 bytes = 27
    let aviso = std::fs::read_to_string(d.join("dakd.log")).unwrap();
    assert_eq!(aviso.matches("llegó al tope").count(), 1, "{aviso}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn captura_corrige_permisos_existentes() {
    let d = tmp("permisos");
    let log = Registro::new(&d, 1_000_000);
    let dir = d.join("capturas");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let ruta = dir.join("hooks.jsonl");
    std::fs::write(&ruta, "").unwrap();
    std::fs::set_permissions(&ruta, std::fs::Permissions::from_mode(0o644)).unwrap();
    let mut c = Captura::new(&d, 1_000_000);
    c.guardar("hooks", b"{}", &log);
    assert_eq!(modo(&dir), 0o700);
    assert_eq!(modo(&ruta), 0o600);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn registro_permisos_estrictos() {
    let d = tmp("registro");
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
    let ruta = d.join("dakd.log");
    std::fs::write(&ruta, "").unwrap();
    std::fs::set_permissions(&ruta, std::fs::Permissions::from_mode(0o644)).unwrap();
    let log = Registro::new(&d, 1_000_000);
    log.escribir("hola");
    assert_eq!(modo(&d), 0o700);
    assert_eq!(modo(&ruta), 0o600);
    // Tras rotar, el log nuevo también es 0600.
    let log = Registro::new(&d, 20);
    log.escribir("una linea larga que rota");
    assert_eq!(modo(&ruta), 0o600);
    assert_eq!(modo(&d.join("dakd.log.1")), 0o600);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn captura_no_guarda_texto_de_usuario() {
    let d = tmp("sin-texto");
    let log = Registro::new(&d, 1_000_000);
    let mut c = Captura::new(&d, 1_000_000);
    let hook = serde_json::json!({
        "session_id": "s-1", "hook_event_name": "PreToolUse", "tool_name": "Bash", "cwd": "/x",
        "prompt": "SECRETO-PROMPT",
        "tool_input": {"command": "echo SECRETO-CMD", "description": "SECRETO-D", "anidado": {"k": "SECRETO-N"}},
        "tool_response": {"stdout": "SECRETO-OUT"},
        "command_args": "SECRETO-ARGS",
        "message": "SECRETO-MSG",
        "last_assistant_message": "SECRETO-ASIST",
    });
    c.guardar("hooks", hook.to_string().as_bytes(), &log);
    let logs = serde_json::json!({"resourceLogs": [{"resource": {"attributes": []}, "scopeLogs": [{"logRecords": [{
        "body": {"stringValue": "claude_code.tool_result"},
        "attributes": [
            {"key": "event.name", "value": {"stringValue": "tool_result"}},
            {"key": "session.id", "value": {"stringValue": "s-1"}},
            {"key": "prompt", "value": {"stringValue": "SECRETO-P2"}},
            {"key": "tool_parameters", "value": {"stringValue": "{\"bash_command\":\"SECRETO-BASH\"}"}},
            {"key": "full_command", "value": {"stringValue": "SECRETO-FULL"}},
            {"key": "tool_input", "value": {"stringValue": "SECRETO-TI"}},
            {"key": "prompt_length", "value": {"intValue": "9"}},
        ]}]}]}]});
    c.guardar("otlp-logs", logs.to_string().as_bytes(), &log);
    // Un cuerpo que no es JSON no se guarda en crudo en las rutas con texto de usuario.
    c.guardar("hooks", b"SECRETO-CRUDO no es json", &log);

    let h = std::fs::read_to_string(d.join("capturas/hooks.jsonl")).unwrap();
    let l = std::fs::read_to_string(d.join("capturas/otlp-logs.jsonl")).unwrap();
    assert!(!h.contains("SECRETO") && !l.contains("SECRETO"), "{h}\n{l}");
    let h0: serde_json::Value = serde_json::from_str(h.lines().next().unwrap()).unwrap();
    // Queda la forma: los nombres de campo, y lo que no es texto de usuario.
    assert_eq!(h0["session_id"], "s-1");
    assert_eq!(h0["tool_name"], "Bash");
    assert!(h0["tool_input"].get("command").is_some() && h0["tool_input"]["anidado"].get("k").is_some(), "{h0}");
    assert!(h0.get("prompt").is_some() && h0.get("message").is_some());
    let l0: serde_json::Value = serde_json::from_str(l.lines().next().unwrap()).unwrap();
    let attrs = l0["resourceLogs"][0]["scopeLogs"][0]["logRecords"][0]["attributes"].as_array().unwrap();
    let claves: Vec<&str> = attrs.iter().map(|a| a["key"].as_str().unwrap()).collect();
    assert!(claves.contains(&"tool_parameters") && claves.contains(&"prompt_length"), "{claves:?}");
    assert!(l.contains("\"9\""), "lo que no es texto se conserva: {l}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn captura_solo_guarda_forma() {
    let d = tmp("forma");
    let log = Registro::new(&d, 10_000_000);
    let mut c = Captura::new(&d, 10_000_000);
    let largo = "x".repeat(500);
    let cuerpos = [
        ("hooks", serde_json::json!({"hook_event_name": "Stop", "session_id": "s-1", "campo_nuevo": "secreto", "summary": "secreto", "permission_suggestions": [{"rule": "secreto"}], "agent_type": largo, "n": 5, "ok": true})),
        ("statusline", serde_json::json!({"session_id": "s-1", "cwd": "/secreto/ruta", "model": {"display_name": "Opus"}, "cost": {"total_cost_usd": 1.5}, "campo_nuevo": "secreto"})),
        ("otlp-metrics", serde_json::json!({"resourceMetrics": [{"resource": {"attributes": [{"key": "user.email", "value": {"stringValue": "secreto@x"}}, {"key": "session.id", "value": {"stringValue": "s-1"}}]},
            "scopeMetrics": [{"scope": {"name": "secreto"}, "metrics": [{"name": "claude_code.cost.usage", "description": "secreto", "sum": {"aggregationTemporality": 1, "dataPoints": [
                {"asDouble": 0.5, "timeUnixNano": "3000", "attributes": [{"key": "agent.name", "value": {"stringValue": "Explore"}}, {"key": "extra", "value": {"stringValue": "secreto"}}]}]}}]}]}]})),
        ("otlp-logs", serde_json::json!({"resourceLogs": [{"scopeLogs": [{"logRecords": [{"body": {"stringValue": "secreto"}, "attributes": [{"key": "event.name", "value": {"stringValue": "user_prompt"}}, {"key": "otro", "value": {"stringValue": "secreto"}}]}]}]}]})),
        ("otlp-traces", serde_json::json!({"resourceSpans": [{"scopeSpans": [{"spans": [{"name": "secreto", "attributes": [{"key": "cualquiera", "value": {"stringValue": "secreto"}}]}]}]}]})),
    ];
    for (n, v) in &cuerpos {
        c.guardar(n, v.to_string().as_bytes(), &log);
    }
    c.guardar("statusline", b"secreto no es json", &log);
    for (n, _) in &cuerpos {
        let t = std::fs::read_to_string(d.join(format!("capturas/{n}.jsonl"))).unwrap();
        assert!(!t.contains("secreto") && !t.contains(&"x".repeat(97)), "{n}: {t}");
    }
    let h: serde_json::Value = serde_json::from_str(std::fs::read_to_string(d.join("capturas/hooks.jsonl")).unwrap().lines().next().unwrap()).unwrap();
    assert_eq!((h["hook_event_name"].as_str(), h["session_id"].as_str(), h["n"].as_i64(), h["ok"].as_bool()), (Some("Stop"), Some("s-1"), Some(5), Some(true)));
    assert_eq!(h["campo_nuevo"], "<texto 7>");
    assert_eq!(h["agent_type"].as_str().unwrap().chars().count(), 96);
    let m = std::fs::read_to_string(d.join("capturas/otlp-metrics.jsonl")).unwrap();
    assert!(m.contains("claude_code.cost.usage") && m.contains("aggregationTemporality") && m.contains("Explore") && m.contains("0.5"), "{m}");
    let l = std::fs::read_to_string(d.join("capturas/otlp-logs.jsonl")).unwrap();
    assert!(l.contains("user_prompt") && l.contains("\"otro\"") && l.contains("<texto 7>"), "{l}");
    let _ = std::fs::remove_dir_all(&d);
}

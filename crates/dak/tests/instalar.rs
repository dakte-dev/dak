use dak::instalar::{self, Resultado};
use serde_json::Value;
use std::fs;
use std::path::PathBuf;

fn home_temporal(nombre: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("dak-instalar-{nombre}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn instalar_genera_json() {
    let home = home_temporal("genera");
    let r = instalar::instalar(&home, 47100, None).unwrap();
    assert_eq!(r, Resultado::Escrito(home.join(".config/dak/claude-settings.json")));
    let v: Value = serde_json::from_str(&fs::read_to_string(home.join(".config/dak/claude-settings.json")).unwrap()).unwrap();
    let obj = v.as_object().unwrap();
    let mut claves: Vec<_> = obj.keys().cloned().collect();
    claves.sort();
    assert_eq!(claves, ["env", "hooks", "statusLine"]);
    assert_eq!(v["statusLine"]["type"], "command");
    assert_eq!(v["statusLine"]["command"], home.join(".local/bin/dak-statusline").to_str().unwrap());
    let eventos = ["SessionStart", "UserPromptSubmit", "PreToolUse", "PostToolUse", "SubagentStart", "SubagentStop", "Notification", "Stop", "SessionEnd"];
    assert_eq!(v["hooks"].as_object().unwrap().len(), 9);
    for e in eventos {
        let h = &v["hooks"][e][0]["hooks"][0];
        assert_eq!(h["type"], "http", "{e}");
        assert_eq!(h["url"], "http://127.0.0.1:47100/hook", "{e}");
        assert_eq!(h["timeout"], 2, "{e}");
        assert_eq!(v["hooks"][e].as_array().unwrap().len(), 1);
    }
    let env = &v["env"];
    assert_eq!(env["DAK_GESTIONADO"], "1");
    assert_eq!(env["CLAUDE_CODE_ENABLE_TELEMETRY"], "1");
    assert_eq!(env["OTEL_METRICS_EXPORTER"], "otlp");
    assert_eq!(env["OTEL_LOGS_EXPORTER"], "otlp");
    assert_eq!(env["OTEL_EXPORTER_OTLP_PROTOCOL"], "http/json");
    assert_eq!(env["OTEL_EXPORTER_OTLP_ENDPOINT"], "http://127.0.0.1:47100");
    assert_eq!(env["OTEL_METRIC_EXPORT_INTERVAL"], "10000");
    assert_eq!(env["OTEL_LOG_TOOL_DETAILS"], "1");
    assert_eq!(env.as_object().unwrap().len(), 8);
}

#[test]
fn instalar_usa_el_puerto_dado() {
    let home = home_temporal("puerto");
    instalar::instalar(&home, 5555, None).unwrap();
    let t = fs::read_to_string(home.join(".config/dak/claude-settings.json")).unwrap();
    assert!(t.contains("http://127.0.0.1:5555/hook"));
    assert!(!t.contains("47100"));
}

#[test]
fn instalar_no_pisa_ajeno() {
    let home = home_temporal("ajeno");
    let ruta = home.join(".config/dak/claude-settings.json");
    fs::create_dir_all(ruta.parent().unwrap()).unwrap();
    fs::write(&ruta, r#"{"env":{"X":"1"}}"#).unwrap();
    assert_eq!(instalar::instalar(&home, 47100, None).unwrap(), Resultado::Ajeno(ruta.clone()));
    assert_eq!(fs::read_to_string(&ruta).unwrap(), r#"{"env":{"X":"1"}}"#);
    // ilegible tampoco se pisa
    fs::write(&ruta, "no es json").unwrap();
    assert_eq!(instalar::instalar(&home, 47100, None).unwrap(), Resultado::Ajeno(ruta.clone()));
    assert_eq!(fs::read_to_string(&ruta).unwrap(), "no es json");
}

#[test]
fn instalar_actualiza_el_propio() {
    let home = home_temporal("propio");
    instalar::instalar(&home, 1111, None).unwrap();
    assert!(matches!(instalar::instalar(&home, 2222, None).unwrap(), Resultado::Escrito(_)));
    let t = fs::read_to_string(home.join(".config/dak/claude-settings.json")).unwrap();
    assert!(t.contains(":2222/hook") && !t.contains("1111"));
}

#[test]
fn instalar_en_el_archivo_que_indica_la_configuracion() {
    let home = home_temporal("destino");
    let otro = home.join("otra-carpeta/ajustes.json");
    let r = instalar::instalar(&home, 47100, Some(&otro)).unwrap();
    assert_eq!(r, Resultado::Escrito(otro.clone()));
    assert!(otro.exists());
    assert!(!home.join(".config/dak/claude-settings.json").exists(), "el destino por defecto no se toca");
}

#[test]
fn una_ruta_con_tilde_de_la_configuracion_va_al_directorio_personal() {
    assert_eq!(instalar::destino(std::path::Path::new("/home/u"), Some("~/ajustes/dak.json")), PathBuf::from("/home/u/ajustes/dak.json"));
    assert_eq!(instalar::destino(std::path::Path::new("/home/u"), Some("/abs/dak.json")), PathBuf::from("/abs/dak.json"));
    assert_eq!(instalar::destino(std::path::Path::new("/home/u"), None), PathBuf::from("/home/u/.config/dak/claude-settings.json"));
    assert_eq!(instalar::destino(std::path::Path::new("/home/u"), Some("")), PathBuf::from("/home/u/.config/dak/claude-settings.json"));
}

#[test]
fn desinstalar_quita_el_archivo_propio_y_solo_ese() {
    use instalar::Quitado;
    let home = home_temporal("desinst");
    // Sin archivo: nada que quitar.
    assert_eq!(instalar::desinstalar(&home, None).unwrap(), Quitado::NoExiste(home.join(".config/dak/claude-settings.json")));
    instalar::instalar(&home, 47100, None).unwrap();
    let ruta = home.join(".config/dak/claude-settings.json");
    assert!(ruta.exists());
    assert_eq!(instalar::desinstalar(&home, None).unwrap(), Quitado::Quitado(ruta.clone()));
    assert!(!ruta.exists());
    // La carpeta y lo demás de ~/.config/dak no se tocan.
    assert!(home.join(".config/dak").is_dir());
}

#[test]
fn desinstalar_no_toca_un_archivo_ajeno_ni_ilegible() {
    use instalar::Quitado;
    let home = home_temporal("desinst-ajeno");
    let ruta = home.join(".config/dak/claude-settings.json");
    fs::create_dir_all(ruta.parent().unwrap()).unwrap();
    fs::write(&ruta, r#"{"env":{"X":"1"}}"#).unwrap();
    assert_eq!(instalar::desinstalar(&home, None).unwrap(), Quitado::Ajeno(ruta.clone()));
    fs::write(&ruta, "no es json").unwrap();
    assert_eq!(instalar::desinstalar(&home, None).unwrap(), Quitado::Ajeno(ruta.clone()));
    assert!(ruta.exists(), "lo que no es de Dak se queda");
}

#[test]
fn desinstalar_respeta_el_destino_de_la_configuracion() {
    use instalar::Quitado;
    let home = home_temporal("desinst-destino");
    let otro = home.join("x/ajustes.json");
    instalar::instalar(&home, 1, Some(&otro)).unwrap();
    assert_eq!(instalar::desinstalar(&home, Some(&otro)).unwrap(), Quitado::Quitado(otro.clone()));
    assert!(!otro.exists());
}

#[test]
fn el_texto_de_instalar_explica_que_escribe_donde_y_como_deshacerlo() {
    let t = instalar::explicacion(std::path::Path::new("/home/u/.config/dak/claude-settings.json"));
    for esperado in ["/home/u/.config/dak/claude-settings.json", "statusLine", "hooks", "127.0.0.1", "dak desinstalar", "--settings"] {
        assert!(t.contains(esperado), "falta {esperado:?} en:\n{t}");
    }
    assert!(!t.contains("{archivo}"), "sin marcadores sin sustituir");
}

// ---- telemetría: avisar de OTEL_* y --sin-telemetria ----

#[test]
fn sin_telemetria_el_archivo_no_lleva_variables_otel_pero_si_hooks_y_status_line() {
    let v = instalar::generar_con(std::path::Path::new("/home/u"), 47100, false);
    let env = v["env"].as_object().unwrap();
    assert_eq!(env.len(), 1, "{env:?}");
    assert_eq!(env["DAK_GESTIONADO"], "1");
    assert!(v["statusLine"]["command"].as_str().unwrap().ends_with("dak-statusline"));
    assert_eq!(v["hooks"].as_object().unwrap().len(), 9);
    // Con telemetría (lo de siempre) siguen las 8 claves.
    assert_eq!(instalar::generar_con(std::path::Path::new("/home/u"), 47100, true)["env"].as_object().unwrap().len(), 8);
    assert_eq!(instalar::generar(std::path::Path::new("/home/u"), 47100), instalar::generar_con(std::path::Path::new("/home/u"), 47100, true));
}

#[test]
fn instalar_sin_telemetria_escribe_el_archivo_corto() {
    let home = home_temporal("sin-tel");
    instalar::instalar_con(&home, 47100, None, false).unwrap();
    let t = fs::read_to_string(home.join(".config/dak/claude-settings.json")).unwrap();
    assert!(!t.contains("OTEL_") && !t.contains("TELEMETRY") && t.contains("DAK_GESTIONADO"));
    // Y se puede volver a instalar con telemetría encima (es un archivo de Dak).
    instalar::instalar_con(&home, 47100, None, true).unwrap();
    assert!(fs::read_to_string(home.join(".config/dak/claude-settings.json")).unwrap().contains("OTEL_EXPORTER_OTLP_ENDPOINT"));
}

#[test]
fn se_detecta_un_endpoint_otel_propio_en_el_entorno_o_en_los_ajustes_de_claude() {
    let home = home_temporal("otel-propio");
    let ninguno: Vec<(String, String)> = vec![("PATH".into(), "/bin".into())];
    assert!(instalar::detectar_otel_propio(&home, &ninguno).is_empty(), "sin nada propio no avisa");
    // En el entorno.
    let con_entorno = vec![("OTEL_EXPORTER_OTLP_ENDPOINT".to_string(), "http://colector.example:4318".to_string())];
    let d = instalar::detectar_otel_propio(&home, &con_entorno);
    assert_eq!(d.len(), 1);
    assert!(d[0].contains("entorno") && d[0].contains("OTEL_EXPORTER_OTLP_ENDPOINT"), "{d:?}");
    // En los ajustes de Claude.
    fs::create_dir_all(home.join(".claude")).unwrap();
    fs::write(home.join(".claude/settings.json"), r#"{"env":{"OTEL_EXPORTER_OTLP_METRICS_ENDPOINT":"http://otro.example:4318"}}"#).unwrap();
    let d = instalar::detectar_otel_propio(&home, &ninguno);
    assert_eq!(d.len(), 1);
    assert!(d[0].contains("settings.json") && d[0].contains("OTEL_EXPORTER_OTLP_METRICS_ENDPOINT"), "{d:?}");
    // Un endpoint que ya es el de Dak no cuenta; un ajuste ilegible tampoco rompe nada.
    let suyo = vec![("OTEL_EXPORTER_OTLP_ENDPOINT".to_string(), "http://127.0.0.1:47100".to_string())];
    fs::write(home.join(".claude/settings.json"), "no es json").unwrap();
    assert!(instalar::detectar_otel_propio(&home, &suyo).is_empty());
}

#[test]
fn la_explicacion_avisa_de_la_telemetria_local_y_de_como_evitarla() {
    let t = instalar::explicacion(std::path::Path::new("/home/u/.config/dak/claude-settings.json"));
    for esperado in ["OTEL_", "127.0.0.1", "--sin-telemetria", "gasto"] {
        assert!(t.contains(esperado), "falta {esperado:?} en:\n{t}");
    }
}

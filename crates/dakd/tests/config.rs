use dakd::config::cargar;
use std::path::PathBuf;

/// Ruta de un `config.toml` en un directorio temporal que se borra al soltarlo.
struct Cfg(PathBuf);

impl std::ops::Deref for Cfg {
    type Target = std::path::Path;
    fn deref(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for Cfg {
    fn drop(&mut self) {
        if let Some(d) = self.0.parent() {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

fn tmp(nombre: &str, contenido: Option<&str>) -> Cfg {
    let d = std::env::temp_dir().join(format!("dakd-cfg-{}-{}", std::process::id(), nombre));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let p = d.join("config.toml");
    if let Some(c) = contenido { std::fs::write(&p, c).unwrap(); }
    Cfg(p)
}

#[test]
fn config_por_defecto() {
    let c = cargar(&tmp("ausente", None));
    assert_eq!(c.puerto, 47100);
    // Sin configuración no hay sistema externo: los valores por defecto son neutros.
    assert_eq!((c.espacios_listar, c.espacios_abrir, c.pedidos_listar), (None, None, None));
    assert!(c.proyectos.is_empty() && c.nombre_grupo.is_none() && c.pedidos_crear.is_none());
    assert_eq!(c.agentes_listar, vec!["claude", "agents", "--json"]);
    assert_eq!((c.cada_agentes_s, c.cada_espacios_s), (5, 30));
    assert_eq!(c.umbrales.contexto_pct, 60.0);
    assert_eq!(c.umbrales.contexto_tokens, 150_000);
}

#[test]
fn config_parcial() {
    let c = cargar(&tmp("parcial", Some("puerto = 5000\n")));
    assert_eq!(c.puerto, 5000);
    assert_eq!(c.cada_espacios_s, 30);
    assert_eq!(c.espacios_listar, None);
}

#[test]
fn config_rota() {
    let c = cargar(&tmp("rota", Some("puerto = [[[ nope")));
    assert_eq!(c.puerto, 47100);
}

#[test]
fn config_completa_y_espacios_desactivados() {
    let c = cargar(&tmp("full", Some("puerto = 1\n[espacios]\nlistar = []\nabrir = [\"x\",\"{slug}\"]\n[alerta]\ncontexto_pct = 50.0\ncontexto_tokens = 1000\n[sondeo]\nagentes_s = 2\nespacios_s = 9\n[agentes]\nlistar = [\"a\"]\n")));
    assert_eq!(c.espacios_listar, None);
    assert_eq!(c.espacios_abrir, Some(vec!["x".into(), "{slug}".into()]));
    assert_eq!((c.umbrales.contexto_pct, c.umbrales.contexto_tokens), (50.0, 1000));
    assert_eq!((c.cada_agentes_s, c.cada_espacios_s), (2, 9));
    assert_eq!(c.agentes_listar, vec!["a"]);
}

#[test]
fn config_tipo_equivocado_da_defecto() {
    let c = cargar(&tmp("tipo", Some("puerto = \"hola\"\n")));
    assert_eq!(c.puerto, 47100);
}

#[test]
fn config_captura() {
    assert!(!cargar(&tmp("capt-def", None)).captura);
    assert!(cargar(&tmp("capt-on", Some("captura = true\n"))).captura);
    assert!(!cargar(&tmp("capt-mal", Some("captura = \"si\"\n"))).captura);
}

#[test]
fn config_ventana_exe() {
    assert_eq!(cargar(&tmp("sin-ventana", Some("puerto = 1\n"))).ventana_exe, None);
    let c = cargar(&tmp("con-ventana", Some("[ventana]\nexe = \"/mnt/c/x/dak-win.exe\"\n")));
    assert_eq!(c.ventana_exe.as_deref(), Some("/mnt/c/x/dak-win.exe"));
}

#[test]
fn editor_por_defecto_y_configurable() {
    assert_eq!(cargar(&tmp("ed-ausente", None)).editor, Some(vec!["code".into(), "-g".into(), "{ruta}:{linea}".into()]));
    let c = cargar(&tmp("ed-propio", Some("editor = [\"touch\", \"/tmp/dak-editor-{linea}\"]\n")));
    assert_eq!(c.editor, Some(vec!["touch".into(), "/tmp/dak-editor-{linea}".into()]));
    // `[]` lo desactiva.
    assert_eq!(cargar(&tmp("ed-vacio", Some("editor = []\n"))).editor, None);
}

#[test]
fn conversaciones_raiz_se_puede_cambiar_o_desactivar() {
    let c = cargar(&tmp("conv-ruta", Some("[conversaciones]\nraiz = \"/x/y\"\n")));
    assert_eq!(c.conversaciones_raiz, Some(PathBuf::from("/x/y")));
    let c = cargar(&tmp("conv-off", Some("[conversaciones]\nraiz = \"\"\n")));
    assert_eq!(c.conversaciones_raiz, None);
    let c = cargar(&tmp("conv-def", None));
    if let Some(h) = std::env::var_os("HOME") {
        assert_eq!(c.conversaciones_raiz, Some(PathBuf::from(h).join(".claude/projects")));
    }
}

#[test]
fn pedidos_listar_por_defecto_y_desactivable() {
    assert_eq!(cargar(&tmp("ped-def", None)).pedidos_listar, None);
    assert_eq!(cargar(&tmp("ped-off", Some("[pedidos]\nlistar = []\n"))).pedidos_listar, None);
    assert_eq!(cargar(&tmp("ped-x", Some("[pedidos]\nlistar = [\"x\"]\n"))).pedidos_listar, Some(vec!["x".into()]));
}

#[test]
fn equipos_raiz_y_cadencia() {
    if let Some(h) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        assert_eq!(cargar(&tmp("eq-def", None)).equipos_raiz, Some(PathBuf::from(h).join(".claude")));
    }
    assert_eq!(cargar(&tmp("eq-def2", None)).cada_equipos_s, 30);
    let c = cargar(&tmp("eq-x", Some("[equipos]\nraiz = \"/x/y\"\n[sondeo]\nequipos_s = 5\n")));
    assert_eq!((c.equipos_raiz, c.cada_equipos_s), (Some(PathBuf::from("/x/y")), 5));
    assert_eq!(cargar(&tmp("eq-off", Some("[equipos]\nraiz = \"\"\n"))).equipos_raiz, None);
}

#[test]
fn carpetas_extra_del_espacio_vacias_por_defecto_y_configurables() {
    assert!(cargar(&tmp("ce-def", None)).espacio_carpetas_extra.is_empty());
    let c = cargar(&tmp("ce-x", Some("[espacio]\ncarpetas_extra = [\"/var/tmp/x-*\", \"~/cache\"]\n")));
    assert_eq!(c.espacio_carpetas_extra, vec!["/var/tmp/x-*", "~/cache"]);
}

#[test]
fn espacio_medir_por_defecto_y_desactivable() {
    assert!(cargar(&tmp("esp-def", None)).espacio_medir, "por defecto mide solo una vez al día");
    assert!(!cargar(&tmp("esp-off", Some("[espacio]\nmedir = false\n"))).espacio_medir);
    assert!(cargar(&tmp("esp-on", Some("[espacio]\nmedir = true\n"))).espacio_medir);
}

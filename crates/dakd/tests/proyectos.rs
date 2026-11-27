//! Proyectos por configuración (`[[proyecto]]`): lectura, slugs, apertura sin shell, retomar y `añadir`.

use std::path::{Path, PathBuf};

use dak_proto::{Estado, OrigenProyectos};
use dak_trama::{PedidoAbrir, Tamano};
use dakd::abrir::resolver_proyecto;
use dakd::config::cargar;
use dakd::proyectos::{a_espacios, anadir, expandir, orden_abrir, orden_retomar, slug_de, Anadido, Proyecto};

/// Carpeta temporal única que se borra al soltarla.
struct Dir(PathBuf);
impl Dir {
    fn nueva(n: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("dakd-proy-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    fn ruta(&self, r: &str) -> PathBuf {
        self.0.join(r)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn config(d: &Dir, texto: &str) -> dakd::config::Config {
    let p = d.ruta("config.toml");
    std::fs::write(&p, texto).unwrap();
    cargar(&p)
}

const UUID: &str = "0f1e2d3c-4b5a-4968-8776-655443322110";

fn proyecto(carpeta: &Path) -> Proyecto {
    Proyecto { nombre: "Aurora".into(), slug: "aurora".into(), carpeta: carpeta.to_path_buf(), abrir: vec!["claude".into()], retomar: vec!["claude".into(), "--resume".into(), "{id}".into()] }
}

fn pedido(proyecto: &str, retomar: Option<&str>) -> PedidoAbrir {
    PedidoAbrir { tam: Tamano { cols: 100, filas: 30 }, cwd: None, argv: None, titulo: None, proyecto: Some(proyecto.into()), solicitud: None, retomar: retomar.map(String::from) }
}

fn estado(slug: &str) -> Estado {
    serde_json::from_str(&format!(r#"{{"version":1,"espacios":[{{"slug":"{slug}","nombre":"X"}}]}}"#)).unwrap()
}

#[test]
fn sin_proyectos_la_lista_esta_vacia() {
    let d = Dir::nueva("vacia");
    assert!(config(&d, "puerto = 5000\n").proyectos.is_empty());
}

#[test]
fn un_proyecto_toma_los_valores_por_defecto() {
    let d = Dir::nueva("defecto");
    let c = config(&d, "[[proyecto]]\nnombre = \"Mi tienda\"\ncarpeta = \"/home/u/tienda\"\n");
    assert_eq!(c.proyectos.len(), 1);
    let p = &c.proyectos[0];
    assert_eq!((p.nombre.as_str(), p.slug.as_str()), ("Mi tienda", "mi-tienda"));
    assert_eq!(p.carpeta, PathBuf::from("/home/u/tienda"));
    assert_eq!(p.abrir, vec!["claude"]);
    assert_eq!(p.retomar, vec!["claude", "--resume", "{id}"]);
}

#[test]
fn slug_explicito_abrir_y_retomar_propios() {
    let d = Dir::nueva("propios");
    let c = config(&d, "[[proyecto]]\nnombre = \"Faro\"\nslug = \"f1\"\ncarpeta = \"/x\"\nabrir = [\"claude\", \"--model\", \"opus\"]\nretomar = [\"claude\", \"-r\", \"{id}\"]\n");
    let p = &c.proyectos[0];
    assert_eq!(p.slug, "f1");
    assert_eq!(p.abrir, vec!["claude", "--model", "opus"]);
    assert_eq!(p.retomar, vec!["claude", "-r", "{id}"]);
}

#[test]
fn los_slugs_repetidos_se_distinguen() {
    let d = Dir::nueva("repetidos");
    let c = config(&d, "[[proyecto]]\nnombre = \"Delta\"\ncarpeta = \"/a\"\n[[proyecto]]\nnombre = \"delta\"\ncarpeta = \"/b\"\n[[proyecto]]\nnombre = \"Otro\"\nslug = \"delta\"\ncarpeta = \"/c\"\n");
    let slugs: Vec<&str> = c.proyectos.iter().map(|p| p.slug.as_str()).collect();
    assert_eq!(slugs, ["delta", "delta-2", "delta-3"]);
}

#[test]
fn entradas_sin_nombre_o_sin_carpeta_se_ignoran() {
    let d = Dir::nueva("incompletas");
    let c = config(&d, "[[proyecto]]\ncarpeta = \"/a\"\n[[proyecto]]\nnombre = \"Sin carpeta\"\n[[proyecto]]\nnombre = \"Bien\"\ncarpeta = \"/b\"\n");
    assert_eq!(c.proyectos.len(), 1);
    assert_eq!(c.proyectos[0].slug, "bien");
}

#[test]
fn abrir_vacio_desactiva_la_apertura_pero_el_proyecto_se_ve() {
    let d = Dir::nueva("abrir-vacio");
    let c = config(&d, "[[proyecto]]\nnombre = \"Brisa\"\ncarpeta = \"/b\"\nabrir = []\n");
    assert!(c.proyectos[0].abrir.is_empty());
    let e = orden_abrir(&c.proyectos[0], "bash").unwrap_err();
    assert!(e.contains("abrir"), "{e}");
}

#[test]
fn nombre_del_grupo_y_comandos_de_revision() {
    let d = Dir::nueva("ui");
    let c = config(&d, "[ui]\nnombre_grupo = \"Obras\"\n[pedidos]\ncrear = [\"gestor\", \"add\", \"{slug}\", \"{titulo}\"]\nnota = [\"gestor\", \"nota\", \"{id}\", \"{nota}\"]\n");
    assert_eq!(c.nombre_grupo.as_deref(), Some("Obras"));
    assert_eq!(c.pedidos_crear.as_ref().map(|v| v[0].as_str()), Some("gestor"));
    assert_eq!(c.pedidos_nota.as_ref().map(|v| v.len()), Some(4));
    let c = config(&d, "puerto = 1\n");
    assert_eq!((c.nombre_grupo, c.pedidos_crear, c.pedidos_nota), (None, None, None));
}

#[test]
fn slug_de_normaliza() {
    assert_eq!(slug_de("Mi tienda"), "mi-tienda");
    assert_eq!(slug_de("  Árbol/Verde!! "), "arbol-verde");
    assert_eq!(slug_de("###"), "proyecto");
    assert_eq!(slug_de("a".repeat(100).as_str()).len(), 40);
}

#[test]
fn expandir_la_tilde() {
    assert_eq!(expandir("~/p/x", Path::new("/home/u")), PathBuf::from("/home/u/p/x"));
    assert_eq!(expandir("~", Path::new("/home/u")), PathBuf::from("/home/u"));
    assert_eq!(expandir("/abs", Path::new("/home/u")), PathBuf::from("/abs"));
    assert_eq!(expandir("~otro/x", Path::new("/home/u")), PathBuf::from("~otro/x"));
}

#[test]
fn los_proyectos_son_espacios_sin_esperas_ni_avisos() {
    let d = Dir::nueva("espacios");
    let e = a_espacios(&[proyecto(&d.0)]);
    assert_eq!(e.len(), 1);
    assert_eq!((e[0].slug.as_str(), e[0].nombre.as_str()), ("aurora", "Aurora"));
    assert_eq!(e[0].workspace.as_deref(), Some(d.0.to_str().unwrap()));
    assert_eq!((e[0].esperando, e[0].avisos.len(), e[0].ultimo_cierre.clone()), (0, 0, None));
}

#[test]
fn abrir_va_sin_shell_para_los_argumentos() {
    let d = Dir::nueva("orden");
    let mut p = proyecto(&d.0);
    p.abrir = vec!["claude".into(), "--model".into(), "a b; rm -rf x $(id)".into()];
    let (cwd, argv) = orden_abrir(&p, "/usr/bin/zsh").unwrap();
    assert_eq!(cwd, d.0.to_str().unwrap());
    // Los argumentos viajan como parámetros posicionales: el shell nunca los interpreta.
    assert_eq!(argv, ["/usr/bin/zsh", "-lic", "exec \"$@\"", "dak", "claude", "--model", "a b; rm -rf x $(id)"]);
}

#[test]
fn la_carpeta_debe_existir_y_ser_directorio() {
    let d = Dir::nueva("carpeta");
    let e = orden_abrir(&proyecto(&d.ruta("no-existe")), "bash").unwrap_err();
    assert!(e.contains("no existe"), "{e}");
    std::fs::write(d.ruta("archivo"), "x").unwrap();
    let e = orden_abrir(&proyecto(&d.ruta("archivo")), "bash").unwrap_err();
    assert!(e.contains("no es una carpeta"), "{e}");
    assert!(orden_abrir(&proyecto(&d.0), "bash").is_ok());
}

#[test]
fn retomar_sustituye_el_id_validado() {
    let d = Dir::nueva("retomar");
    let (cwd, argv) = orden_retomar(&proyecto(&d.0), UUID, "bash").unwrap();
    assert_eq!(cwd, d.0.to_str().unwrap());
    assert_eq!(&argv[3..], ["dak", "claude", "--resume", UUID]);
    // Plantilla propia, con el id dentro de un argumento.
    let mut p = proyecto(&d.0);
    p.retomar = vec!["claude".into(), "--resume={id}".into()];
    assert_eq!(orden_retomar(&p, UUID, "bash").unwrap().1[5], format!("--resume={UUID}"));
}

#[test]
fn retomar_rechaza_ids_que_no_son_uuid_y_plantillas_sin_id() {
    let d = Dir::nueva("retomar-mal");
    for malo in ["", "x", "$(id)", "0f1e2d3c-4b5a-4968-8776-65544332211", "0f1e2d3c-4b5a-4968-8776-655443322110; ls", "../etc/passwd"] {
        let e = orden_retomar(&proyecto(&d.0), malo, "bash").unwrap_err();
        assert!(e.contains("uuid"), "{malo}: {e}");
    }
    let mut p = proyecto(&d.0);
    p.retomar = vec!["claude".into(), "--continue".into()];
    assert!(orden_retomar(&p, UUID, "bash").unwrap_err().contains("{id}"));
    p.retomar = vec![];
    assert!(orden_retomar(&p, UUID, "bash").unwrap_err().contains("retomar"));
}

#[test]
fn resolver_proyecto_arma_cwd_y_argv() {
    let d = Dir::nueva("resolver");
    let ps = vec![proyecto(&d.0)];
    let r = resolver_proyecto(pedido("aurora", None), &estado("aurora"), &ps, "bash").unwrap();
    assert_eq!(r.cwd.as_deref(), d.0.to_str());
    assert_eq!(r.argv.unwrap()[2], "exec \"$@\"");
    let r = resolver_proyecto(pedido("aurora", Some(UUID)), &estado("aurora"), &ps, "bash").unwrap();
    assert_eq!(r.argv.unwrap().last().map(String::as_str), Some(UUID));
    // Sin proyecto el pedido no cambia.
    let mut libre = pedido("aurora", None);
    libre.proyecto = None;
    assert_eq!(resolver_proyecto(libre.clone(), &estado("aurora"), &ps, "bash").unwrap(), libre);
}

#[test]
fn resolver_proyecto_rechaza_lo_desconocido_o_peligroso() {
    let d = Dir::nueva("resolver-mal");
    let ps = vec![proyecto(&d.0)];
    assert!(resolver_proyecto(pedido("nada", None), &estado("aurora"), &ps, "bash").unwrap_err().contains("nada"));
    assert!(resolver_proyecto(pedido("aurora", Some("no-uuid")), &estado("aurora"), &ps, "bash").unwrap_err().contains("uuid"));
    // Una conversación ya abierta no se retoma otra vez.
    let viva: Estado = serde_json::from_str(&format!(r#"{{"version":1,"espacios":[{{"slug":"aurora","nombre":"A","sesiones":[{{"session_id":"{UUID}","cwd":"/x"}}]}}]}}"#)).unwrap();
    assert!(resolver_proyecto(pedido("aurora", Some(UUID)), &viva, &ps, "bash").unwrap_err().contains("ya está abierta"));
    // La carpeta se comprueba al abrir.
    let sin = vec![proyecto(&d.ruta("fuera"))];
    assert!(resolver_proyecto(pedido("aurora", None), &estado("aurora"), &sin, "bash").unwrap_err().contains("no existe"));
}

#[test]
fn anadir_agrega_al_final_y_conserva_los_comentarios() {
    let d = Dir::nueva("anadir");
    let cfg = d.ruta("config.toml");
    let previo = "# mi configuración\npuerto = 5000 # el de siempre\n\n[sondeo]\nagentes_s = 3\n";
    std::fs::write(&cfg, previo).unwrap();
    let carpeta = d.ruta("mi-tienda");
    std::fs::create_dir(&carpeta).unwrap();
    let r = anadir(&cfg, &carpeta, Path::new("/home/u")).unwrap();
    let Anadido::Nuevo(p) = r else { panic!("{r:?}") };
    assert_eq!((p.nombre.as_str(), p.slug.as_str()), ("mi-tienda", "mi-tienda"));
    let texto = std::fs::read_to_string(&cfg).unwrap();
    assert!(texto.starts_with(previo), "lo anterior queda intacto, comentarios incluidos:\n{texto}");
    let c = cargar(&cfg);
    assert_eq!(c.puerto, 5000);
    assert_eq!(c.cada_agentes_s, 3);
    assert_eq!(c.proyectos.len(), 1);
    assert_eq!(c.proyectos[0].carpeta, carpeta.canonicalize().unwrap());
    // Un segundo proyecto con el mismo nombre de carpeta recibe otro slug.
    let otra = d.ruta("otro/mi-tienda");
    std::fs::create_dir_all(&otra).unwrap();
    let Anadido::Nuevo(q) = anadir(&cfg, &otra, Path::new("/home/u")).unwrap() else { panic!() };
    assert_eq!(q.slug, "mi-tienda-2");
    assert_eq!(cargar(&cfg).proyectos.len(), 2);
}

#[test]
fn anadir_crea_el_archivo_si_no_existe_y_no_repite_carpetas() {
    let d = Dir::nueva("anadir-nuevo");
    let cfg = d.ruta("sub/config.toml");
    let carpeta = d.ruta("faro");
    std::fs::create_dir(&carpeta).unwrap();
    assert!(matches!(anadir(&cfg, &carpeta, Path::new("/home/u")).unwrap(), Anadido::Nuevo(_)));
    let Anadido::Existente(p) = anadir(&cfg, &carpeta, Path::new("/home/u")).unwrap() else { panic!("debía existir") };
    assert_eq!(p.slug, "faro");
    assert_eq!(cargar(&cfg).proyectos.len(), 1);
}

#[test]
fn anadir_rechaza_carpetas_inexistentes_y_configuraciones_rotas() {
    let d = Dir::nueva("anadir-mal");
    let cfg = d.ruta("config.toml");
    assert!(anadir(&cfg, &d.ruta("no-existe"), Path::new("/home/u")).unwrap_err().contains("no existe"));
    assert!(!cfg.exists(), "no se crea nada si falla");
    std::fs::write(&cfg, "puerto = [[[ roto").unwrap();
    let carpeta = d.ruta("c");
    std::fs::create_dir(&carpeta).unwrap();
    let e = anadir(&cfg, &carpeta, Path::new("/home/u")).unwrap_err();
    assert!(e.contains("no es válido"), "{e}");
    assert_eq!(std::fs::read_to_string(&cfg).unwrap(), "puerto = [[[ roto", "la configuración rota no se toca");
}

#[test]
fn anadir_escapa_el_texto_del_toml() {
    let d = Dir::nueva("anadir-escape");
    let cfg = d.ruta("config.toml");
    let carpeta = d.ruta("a \"b\" \\ c");
    std::fs::create_dir(&carpeta).unwrap();
    let Anadido::Nuevo(p) = anadir(&cfg, &carpeta, Path::new("/home/u")).unwrap() else { panic!() };
    let c = cargar(&cfg);
    assert_eq!(c.proyectos[0].nombre, p.nombre);
    assert_eq!(c.proyectos[0].carpeta, carpeta.canonicalize().unwrap());
}

#[test]
fn el_origen_de_los_proyectos_se_decide_por_la_configuracion() {
    use dakd::proyectos::origen;
    assert_eq!(origen(1, false), OrigenProyectos::Config);
    assert_eq!(origen(1, true), OrigenProyectos::Config);
    assert_eq!(origen(0, true), OrigenProyectos::Externo);
    assert_eq!(origen(0, false), OrigenProyectos::Ninguno);
}

#[test]
fn asegurar_config_crea_una_plantilla_comentada_que_no_cambia_nada() {
    use dakd::proyectos::asegurar_config;
    let d = Dir::nueva("plantilla");
    let cfg = d.ruta("dak/config.toml");
    assert!(asegurar_config(&cfg).unwrap(), "se creó");
    let texto = std::fs::read_to_string(&cfg).unwrap();
    assert!(texto.contains("[[proyecto]]") && texto.contains("# "), "explica cómo añadir proyectos: {texto}");
    let c = cargar(&cfg);
    assert!(c.proyectos.is_empty(), "la plantilla va toda comentada");
    assert_eq!(c.puerto, 47100);
    // Si ya existe no se toca.
    std::fs::write(&cfg, "puerto = 5\n").unwrap();
    assert!(!asegurar_config(&cfg).unwrap());
    assert_eq!(std::fs::read_to_string(&cfg).unwrap(), "puerto = 5\n");
}

// ---- `--settings` automático para las sesiones de Claude de un proyecto ----

mod ajustes {
    use super::*;
    use dakd::proyectos::{aviso_settings_propio, con_ajustes, orden_abrir_con, orden_retomar_con, ruta_ajustes, Ajustes};

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    /// Un archivo de ajustes que existe.
    fn archivo(d: &Dir) -> PathBuf {
        let p = d.ruta("claude-settings.json");
        std::fs::write(&p, "{}").unwrap();
        p
    }

    #[test]
    fn a_claude_se_le_pone_settings_justo_tras_el_programa() {
        let d = Dir::nueva("aj-basico");
        let a = archivo(&d);
        let (o, r) = con_ajustes(v(&["claude"]), Some(&a));
        assert_eq!((o, r), (v(&["claude", "--settings", a.to_str().unwrap()]), Ajustes::Anadidos));
        let (o, _) = con_ajustes(v(&["claude", "--model", "opus"]), Some(&a));
        assert_eq!(o, v(&["claude", "--settings", a.to_str().unwrap(), "--model", "opus"]));
        // Con ruta al ejecutable también cuenta como claude.
        let (o, r) = con_ajustes(v(&["/usr/local/bin/claude", "--resume", "x"]), Some(&a));
        assert_eq!((o[1].as_str(), r), ("--settings", Ajustes::Anadidos));
    }

    #[test]
    fn otros_programas_no_se_tocan() {
        let d = Dir::nueva("aj-otros");
        let a = archivo(&d);
        for p in ["mi-claude", "claude-code", "sh", "otro", "/x/claudes"] {
            let (o, r) = con_ajustes(v(&[p, "--x"]), Some(&a));
            assert_eq!((o, r), (v(&[p, "--x"]), Ajustes::NoAplica), "{p}");
        }
        assert_eq!(con_ajustes(vec![], Some(&a)).1, Ajustes::NoAplica);
    }

    #[test]
    fn si_el_usuario_puso_su_settings_se_respeta_y_no_se_duplica() {
        let d = Dir::nueva("aj-propio");
        let a = archivo(&d);
        for orden in [v(&["claude", "--settings", "/mio.json"]), v(&["claude", "--settings=/mio.json"]), v(&["claude", "-p", "x", "--settings", "/m"])] {
            let (o, r) = con_ajustes(orden.clone(), Some(&a));
            assert_eq!((o, r), (orden, Ajustes::Propios));
        }
    }

    #[test]
    fn sin_archivo_o_con_ruta_dudosa_no_se_añade_nada() {
        let d = Dir::nueva("aj-sin");
        assert_eq!(con_ajustes(v(&["claude"]), None).1, Ajustes::SinArchivo);
        assert_eq!(con_ajustes(v(&["claude"]), Some(&d.ruta("no-existe.json"))).1, Ajustes::SinArchivo);
        // Una carpeta no es un archivo; una ruta relativa no vale.
        assert_eq!(con_ajustes(v(&["claude"]), Some(&d.0)).1, Ajustes::SinArchivo);
        assert_eq!(con_ajustes(v(&["claude"]), Some(Path::new("relativa.json"))).1, Ajustes::SinArchivo);
    }

    #[test]
    fn abrir_y_retomar_de_un_proyecto_llevan_settings() {
        let d = Dir::nueva("aj-orden");
        let a = archivo(&d);
        let p = proyecto(&d.0);
        let (_, argv) = orden_abrir_con(&p, "bash", Some(&a)).unwrap();
        assert_eq!(&argv[3..], ["dak", "claude", "--settings", a.to_str().unwrap()]);
        let (_, argv) = orden_retomar_con(&p, UUID, "bash", Some(&a)).unwrap();
        assert_eq!(&argv[3..], ["dak", "claude", "--settings", a.to_str().unwrap(), "--resume", UUID]);
        // Sin archivo, igual que antes.
        let (_, argv) = orden_abrir_con(&p, "bash", None).unwrap();
        assert_eq!(&argv[3..], ["dak", "claude"]);
    }

    #[test]
    fn una_orden_propia_del_proyecto_queda_identica() {
        let d = Dir::nueva("aj-idem");
        let a = archivo(&d);
        let mut p = proyecto(&d.0);
        p.abrir = v(&["mi-lanzador", "abrir", "--settings", "/suyo.json"]);
        assert_eq!(orden_abrir_con(&p, "bash", Some(&a)).unwrap(), orden_abrir_con(&p, "bash", None).unwrap());
    }

    #[test]
    fn la_ruta_de_los_ajustes_sale_de_la_configuracion() {
        let h = Path::new("/home/u");
        assert_eq!(ruta_ajustes(h, None), PathBuf::from("/home/u/.config/dak/claude-settings.json"));
        assert_eq!(ruta_ajustes(h, Some("~/a/b.json")), PathBuf::from("/home/u/a/b.json"));
        assert_eq!(ruta_ajustes(h, Some("/abs/x.json")), PathBuf::from("/abs/x.json"));
        assert_eq!(ruta_ajustes(h, Some("  ")), PathBuf::from("/home/u/.config/dak/claude-settings.json"));
    }

    #[test]
    fn el_aviso_de_settings_propio_sale_una_sola_vez() {
        assert!(aviso_settings_propio());
        assert!(!aviso_settings_propio());
        assert!(!aviso_settings_propio());
    }
}

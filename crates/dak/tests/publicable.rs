//! Lo que debe cumplir el árbol para poder publicarse: sin correos ajenos y, si se da una lista, sin esos términos.

mod comun_publicable;

use comun_publicable::{buscar, correos, lista, leer_lista, ofuscados, revisar, sin_permitidos, Reglas};
use std::path::PathBuf;

fn raiz() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn leer(r: &str) -> String {
    std::fs::read_to_string(raiz().join(r)).unwrap_or_else(|e| panic!("{r}: {e}"))
}

#[test]
fn el_icono_de_claude_no_esta_en_las_caracteristicas_por_defecto() {
    let cargo = leer("crates/dak-win/Cargo.toml");
    let features = cargo.split("[features]").nth(1).expect("falta [features]").split("\n[").next().unwrap();
    let default: Vec<&str> = features.lines().filter(|l| l.trim_start().starts_with("default")).collect();
    assert_eq!(default.len(), 1, "{features}");
    assert_eq!(default[0].replace(' ', ""), "default=[]", "el logotipo de Anthropic solo se compila a petición");
    assert!(features.contains("icono-claude = []"), "la característica sigue existiendo para quien ponga su archivo");
}

#[test]
fn instalar_respeta_las_caracteristicas_pedidas() {
    let sh = leer("scripts/instalar.sh");
    assert!(sh.contains("DAK_CARACTERISTICAS"), "instalar.sh debe leer DAK_CARACTERISTICAS");
    let win = leer("scripts/win-build.sh");
    assert!(win.contains("build)"), "win-build.sh sigue aceptando argumentos de cargo");
}

#[test]
fn el_buscador_respeta_palabras_enteras_y_mayusculas() {
    let t = lista(&["zorro"]);
    assert!(buscar("el Zorro corre", &t).is_some());
    assert!(buscar("zorro-app", &t).is_some(), "el guion separa");
    assert!(buscar("test_zorro_x", &t).is_some(), "el guion bajo separa");
    assert!(buscar("zorros", &t).is_none(), "otra palabra");
    assert!(buscar("azorro", &t).is_none());
    assert!(buscar("ZORRO", &t).is_some());
    assert!(buscar("la tienda Zorro Plata", &lista(&["zorro plata"])).is_some());
    assert!(buscar("x = \"lince\";", &lista(&["\"lince\""])).is_some());
    assert!(buscar("lince es un animal", &lista(&["\"lince\""])).is_none());
    assert!(buscar("/home/ana", &lista(&["/home/ana"])).is_some());
    assert!(buscar("la ÑANDÚ es", &lista(&["ñandú"])).is_some());
    assert!(buscar("zorro", &[]).is_none());
}

#[test]
fn una_frase_permitida_se_quita_antes_de_buscar() {
    let t = lista(&["zorro"]);
    assert!(buscar("la cuenta zorro-dev", &t).is_some(), "sin quitarlo, coincide");
    assert!(buscar(&sin_permitidos("ejemplo.test/Zorro-Dev/x y zorro-dev", &["zorro-dev"]), &t).is_none());
    assert!(buscar(&sin_permitidos("el zorro", &["zorro-dev"]), &t).is_some(), "solo se quita la frase permitida");
}

#[test]
fn armar_un_termino_a_trozos_con_concat_se_detecta() {
    let t = lista(&["zorro"]);
    assert_eq!(ofuscados("let x = concat!(\"zor\", \"ro\");", &t), ["zorro"]);
    assert_eq!(ofuscados("let x = concat!(\"Z\", \"o\", \"rr\", \"o\");", &t), ["zorro"]);
    assert!(ofuscados("let x = concat!(\"lin\", \"ce\");", &t).is_empty());
    assert!(ofuscados("let y = \"zor\".to_string() + \"ro\";", &t).is_empty(), "solo se vigila concat!");
}

#[test]
fn los_correos_se_detectan_salvo_los_permitidos() {
    let ajeno = format!("ana@{}", "correo.es");
    assert_eq!(correos(&format!("escribe a {ajeno} ya")), [ajeno.as_str()]);
    assert!(correos("alguien@users.noreply.github.com").is_empty());
    assert!(correos("a@example.com b@example.org c@x.example d@host.invalid e@mail.example.net").is_empty());
    assert!(correos("family=Geist:wght@400;500 y x @ y y `@types/node` y @media").is_empty());
    assert!(correos("usuario@host (sin punto)").is_empty());
}

#[test]
fn revisar_encuentra_un_termino_en_el_contenido_en_el_nombre_y_un_correo() {
    let d = std::env::temp_dir().join(format!("dak-publicable-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("crates/x/src")).unwrap();
    std::fs::write(d.join("Cargo.toml"), "[workspace]\n").unwrap();
    std::fs::write(d.join("crates/x/src/lib.rs"), "// todo limpio\n").unwrap();
    let t = lista(&["zorro"]);
    let raices = vec![d.join("Cargo.toml"), d.join("crates")];
    let reglas = Reglas { terminos: &t, permitidos: &[], excluidos: &[], prefijo_excluido: None };
    assert!(revisar(&d, &raices, &reglas).is_empty(), "un árbol limpio no da problemas");
    std::fs::write(d.join("crates/x/src/lib.rs"), "// el zorro\n").unwrap();
    std::fs::write(d.join("crates/x/zorro-1.json"), "{}").unwrap();
    std::fs::write(d.join("crates/x/src/otro.rs"), format!("// ana@{}\n", "correo.es")).unwrap();
    let p = revisar(&d, &raices, &reglas);
    assert!(p.iter().any(|m| m.contains("lib.rs") && m.contains("contiene")), "{p:?}");
    assert!(p.iter().any(|m| m.contains("zorro-1.json") && m.contains("el nombre")), "{p:?}");
    assert!(p.iter().any(|m| m.contains("otro.rs") && m.contains("correo")), "{p:?}");
    // `target` no se mira; lo excluido y los archivos con el prefijo excluido, tampoco.
    std::fs::create_dir_all(d.join("crates/x/target")).unwrap();
    std::fs::write(d.join("crates/x/target/z.rs"), "zorro").unwrap();
    std::fs::write(d.join("crates/x/tests_aparte.rs"), "zorro").unwrap();
    let reglas = Reglas { terminos: &t, permitidos: &[], excluidos: &["crates/x/src"], prefijo_excluido: Some("tests_") };
    let p = revisar(&d, &raices, &reglas);
    assert_eq!(p.iter().filter(|m| m.contains("target") || m.contains("tests_aparte") || m.contains("src/")).count(), 0, "{p:?}");
    let _ = std::fs::remove_dir_all(&d);
}

/// El árbol que se publica no lleva correos ajenos. Si se pone en `DAK_TERMINOS_NO_PERMITIDOS` la ruta de un archivo
/// con una lista de términos (uno por línea), tampoco lleva ninguno de ellos. Sin lista, solo se miran los correos.
#[test]
fn sin_correos_ni_terminos_no_permitidos() {
    let raiz = raiz();
    let terminos = std::env::var_os("DAK_TERMINOS_NO_PERMITIDOS").map(|r| leer_lista(std::path::Path::new(&r))).unwrap_or_default();
    let mut raices: Vec<PathBuf> = ["Cargo.toml", "Cargo.lock", "crates", "scripts", "README.md", "README.en.md", "LICENSE", "LICENSES-THIRD-PARTY.md", "CONTRIBUTING.md", "SECURITY.md"]
        .iter()
        .map(|p| raiz.join(p))
        .collect();
    // Los textos de `docs/` (solo los `.md` de primer nivel).
    if let Ok(d) = std::fs::read_dir(raiz.join("docs")) {
        raices.extend(d.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "md")));
    }
    let reglas = Reglas { terminos: &terminos, permitidos: &[], excluidos: &[], prefijo_excluido: None };
    let problemas = revisar(&raiz, &raices, &reglas);
    assert!(problemas.is_empty(), "no debería haber:\n{}", problemas.join("\n"));
}

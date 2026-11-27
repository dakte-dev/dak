//! Tamaño de las conversaciones por proyecto: solo metadatos (tamaño y fecha), nunca el contenido.

use dak_proto::Conversaciones;
use dakd::almacen::EspacioFuente;
use dakd::conversaciones::{CacheRespuestas, codificar, emparejar, es_uuid, listar, medir, CacheTitulos};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

fn tmp() -> PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    loop {
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let d = std::env::temp_dir().join(format!("dakd-conv-{}-{n}", std::process::id()));
        if std::fs::create_dir(&d).is_ok() {
            return d;
        }
    }
}

fn esp(slug: &str, ws: Option<&str>, repos: &[&str]) -> EspacioFuente {
    EspacioFuente {
        slug: slug.into(),
        nombre: slug.into(),
        workspace: ws.map(|s| s.to_string()),
        repos: repos.iter().map(|s| s.to_string()).collect(),
        esperando: 0,
        dias_espera_max: None,
        ultimo_cierre: None,
        avisos: vec![],
    }
}

/// Crea `rel` con `n` bytes y fecha de modificación `epoch_s`.
fn archivo(raiz: &Path, rel: &str, n: usize, epoch_s: u64) {
    let p = raiz.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    let f = std::fs::File::create(&p).unwrap();
    f.set_len(n as u64).unwrap();
    f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(epoch_s)).unwrap();
}

fn pronto() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

// 2026-09-03 12:00 UTC y 2026-11-01 12:00 UTC
const SEP3: u64 = 1_788_436_800;
const NOV1: u64 = 1_793_534_400;

#[test]
fn carpeta_codificada() {
    assert_eq!(codificar("/home/u/proyectos/aurora"), "-home-u-proyectos-aurora");
    // Todo carácter que no es alfanumérico pasa a `-` (así lo hace Claude Code).
    assert_eq!(codificar("/home/u/proyectos/aurora/web/mi_app.v2"), "-home-u-proyectos-aurora-web-mi-app-v2");
    assert_eq!(codificar("/tmp/a.b c"), "-tmp-a-b-c");
}

#[test]
fn empareja_exacto_subcarpeta_y_gana_la_mas_larga() {
    let e = vec![
        esp("aurora", Some("/home/u/proyectos/aurora"), &[]),
        esp("aurora-app", Some("/home/u/proyectos/aurora-app"), &[]),
        esp("delta", Some("/home/u/proyectos/delta"), &["/home/u/proyectos/delta/web"]),
        esp("otro", Some("/home/u/proyectos/delta/docs"), &[]),
    ];
    assert_eq!(emparejar("-home-u-proyectos-aurora", &e), Some(0));
    assert_eq!(emparejar("-home-u-proyectos-aurora-sub", &e), Some(0)); // abierta en una subcarpeta
    assert_eq!(emparejar("-home-u-proyectos-aurora-app", &e), Some(1)); // la más larga, no `aurora`
    assert_eq!(emparejar("-home-u-proyectos-aurora-app-x", &e), Some(1));
    assert_eq!(emparejar("-home-u-proyectos-delta-api", &e), Some(2));
    assert_eq!(emparejar("-home-u-proyectos-delta-docs-x", &e), Some(3));
    // El repo de `delta` (más largo) gana al workspace de `otro`.
    assert_eq!(emparejar("-home-u-proyectos-delta-docs", &e), Some(3));
    assert_eq!(emparejar("-home-u-proyectos-delta-web", &e), Some(2));
}

#[test]
fn no_empareja_prefijos_sin_guion_ni_ajenos() {
    let e = vec![esp("granito", Some("/home/u/granito"), &[])];
    assert_eq!(emparejar("-home-u-granitos", &e), None);
    assert_eq!(emparejar("-home-u", &e), None);
    assert_eq!(emparejar("-tmp", &e), None);
    // Rutas vacías o `/` no casan con todo.
    let raras = vec![esp("x", Some(""), &["/", "relativa"])];
    assert_eq!(emparejar("-home-u-granito", &raras), None);
}

#[test]
fn mide_sin_leer() {
    let raiz = tmp();
    archivo(&raiz, "-home-u-granito/a.jsonl", 1_048_576, NOV1);
    archivo(&raiz, "-home-u-granito/sub/b.jsonl", 2_097_152, SEP3);
    archivo(&raiz, "-home-u-granito-repo/c.jsonl", 1_048_576, NOV1);
    archivo(&raiz, "-home-u-granito-app/d.jsonl", 5_242_880, NOV1);
    // Sin permiso de lectura: si se intentara abrir, fallaría. Los metadatos bastan.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let p = raiz.join("-home-u-granito/a.jsonl");
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0)).unwrap();
    }
    let e = vec![esp("granito", Some("/home/u/granito"), &["/home/u/granito/repo"]), esp("app", Some("/home/u/granito-app"), &[])];
    let r = medir(&raiz, &e, pronto(), 100_000).unwrap();
    assert_eq!(r["granito"].clone().unwrap(), Conversaciones { archivos: 3, mb: 4.0, mas_antigua: Some("2026-09-03".into()) });
    assert_eq!(r["app"].clone().unwrap(), Conversaciones { archivos: 1, mb: 5.0, mas_antigua: Some("2026-11-01".into()) });
    std::fs::remove_dir_all(&raiz).unwrap();
}

#[test]
fn sin_carpeta_sin_dato() {
    let raiz = tmp();
    archivo(&raiz, "-home-u-granito/a.jsonl", 10, NOV1);
    let e = vec![esp("granito", Some("/home/u/granito"), &[]), esp("nada", Some("/home/u/nada"), &[]), esp("sinws", None, &[])];
    let r = medir(&raiz, &e, pronto(), 100_000).unwrap();
    assert!(r.contains_key("granito"));
    assert!(!r.contains_key("nada"));
    assert!(!r.contains_key("sinws"));
    // La raíz no existe: tampoco hay dato (y no es un error).
    let r = medir(&raiz.join("no-existe"), &e, pronto(), 100_000).unwrap();
    assert!(r.is_empty());
    std::fs::remove_dir_all(&raiz).unwrap();
}

#[test]
fn con_tope_de_archivos_o_de_tiempo_no_da_medida_parcial() {
    let raiz = tmp();
    for i in 0..5 {
        archivo(&raiz, &format!("-home-u-granito/{i}.jsonl"), 10, NOV1);
    }
    let e = vec![esp("granito", Some("/home/u/granito"), &[])];
    assert!(medir(&raiz, &e, pronto(), 3).is_none());
    assert!(medir(&raiz, &e, Instant::now() - Duration::from_secs(1), 100_000).is_none());
    assert!(medir(&raiz, &e, pronto(), 5).is_some());
    std::fs::remove_dir_all(&raiz).unwrap();
}

#[test]
fn no_sigue_enlaces_simbolicos() {
    let raiz = tmp();
    let fuera = tmp();
    archivo(&fuera, "grande.bin", 9_000_000, NOV1);
    std::fs::create_dir_all(raiz.join("-home-u-granito")).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&fuera, raiz.join("-home-u-granito/enlace")).unwrap();
        std::os::unix::fs::symlink(&fuera, raiz.join("-home-u-granito-enlace")).unwrap();
    }
    archivo(&raiz, "-home-u-granito/a.jsonl", 1_048_576, NOV1);
    let e = vec![esp("granito", Some("/home/u/granito"), &[])];
    let r = medir(&raiz, &e, pronto(), 100_000).unwrap();
    assert_eq!(r["granito"].as_ref().unwrap().mb, 1.0);
    let _: HashMap<String, Option<Conversaciones>> = r;
    std::fs::remove_dir_all(&raiz).unwrap();
    std::fs::remove_dir_all(&fuera).unwrap();
}

#[cfg(unix)]
fn sin_permiso(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0)).unwrap();
}
#[cfg(unix)]
fn con_permiso(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn raiz_ilegible_conserva_ultimo() {
    let raiz = tmp();
    archivo(&raiz, "-home-u-granito/a.jsonl", 10, NOV1);
    let e = vec![esp("granito", Some("/home/u/granito"), &[])];
    sin_permiso(&raiz);
    // Raíz ilegible: ninguna medida (no "vacío"), para que el almacén conserve la última buena.
    let r = medir(&raiz, &e, pronto(), 100_000);
    con_permiso(&raiz);
    assert!(r.is_none());
    std::fs::remove_dir_all(&raiz).unwrap();
}

#[cfg(unix)]
#[test]
fn carpeta_de_proyecto_ilegible_es_none_solo_para_esa_proyecto() {
    let raiz = tmp();
    archivo(&raiz, "-home-u-granito/a.jsonl", 10, NOV1);
    archivo(&raiz, "-home-u-granito/sub/b.jsonl", 10, NOV1);
    archivo(&raiz, "-home-u-otra/c.jsonl", 10, NOV1);
    sin_permiso(&raiz.join("-home-u-granito/sub"));
    let e = vec![esp("granito", Some("/home/u/granito"), &[]), esp("otra", Some("/home/u/otra"), &[])];
    let r = medir(&raiz, &e, pronto(), 100_000).unwrap();
    con_permiso(&raiz.join("-home-u-granito/sub"));
    assert_eq!(r["granito"], None);
    assert_eq!(r["otra"].as_ref().unwrap().archivos, 1);
    std::fs::remove_dir_all(&raiz).unwrap();
}

#[test]
fn tope_proyecto_parcial() {
    // Pasado el tope no se publica ninguna medida (ni parcial): se conserva la última buena.
    let raiz = tmp();
    for i in 0..5 {
        archivo(&raiz, &format!("-home-u-granito/{i}.jsonl"), 10, NOV1);
    }
    archivo(&raiz, "-home-u-otra/x.jsonl", 10, NOV1);
    let e = vec![esp("granito", Some("/home/u/granito"), &[]), esp("otra", Some("/home/u/otra"), &[])];
    assert!(medir(&raiz, &e, pronto(), 3).is_none());
    assert!(medir(&raiz, &e, Instant::now() - Duration::from_secs(1), 100_000).is_none());
    std::fs::remove_dir_all(&raiz).unwrap();
}

// ---- Lista de conversaciones recientes con título (Retomar) ----

const U1: &str = "11111111-2222-4333-8444-555555555551";
const U2: &str = "11111111-2222-4333-8444-555555555552";
const U3: &str = "11111111-2222-4333-8444-555555555553";
const U4: &str = "11111111-2222-4333-8444-555555555554";
/// 2026-11-25 12:00 UTC.
const HOY: u64 = 1_795_608_000;
const DIA: u64 = 86_400;

fn ahora() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(HOY)
}

/// Crea `-home-u-ws-granito/<id>.jsonl` con ese contenido y fecha de modificación.
fn conv(raiz: &Path, id: &str, contenido: &str, mod_s: u64) {
    let p = raiz.join("-home-u-ws-granito").join(format!("{id}.jsonl"));
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, contenido).unwrap();
    let f = std::fs::OpenOptions::new().write(true).open(&p).unwrap();
    f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(mod_s)).unwrap();
}

fn usuario(texto: &str) -> String {
    format!("{}\n", serde_json::json!({"type":"user","message":{"role":"user","content":texto}}))
}

fn espacios() -> Vec<EspacioFuente> {
    vec![esp("granito", Some("/home/u/ws/granito"), &[]), esp("otra", Some("/home/u/ws/otra"), &[])]
}

fn lista(raiz: &Path, c: &mut CacheTitulos) -> Vec<dak_trama::ConversacionResumen> {
    listar(raiz, "granito", &espacios(), ahora(), c)
}

#[test]
fn titulo_de_summary() {
    let r = tmp();
    let c = format!("{}{}{}", usuario("primer mensaje"), "{\"type\":\"summary\",\"summary\":\"Arreglo del carrito\",\"leafUuid\":\"x\"}\n", usuario("otro"));
    conv(&r, U1, &c, HOY - 100);
    let v = lista(&r, &mut CacheTitulos::default());
    assert_eq!(v.len(), 1);
    assert_eq!((v[0].id.as_str(), v[0].titulo.as_str(), v[0].fecha_mod), (U1, "Arreglo del carrito", (HOY - 100) as i64));
}

#[test]
fn titulo_de_primer_mensaje() {
    let r = tmp();
    // Antes del primer mensaje real hay líneas de otro tipo, un mensaje de sistema y uno de meta.
    let meta = format!("{}\n", serde_json::json!({"type":"user","isMeta":true,"message":{"role":"user","content":"caveat"}}));
    let tag = usuario("<command-name>/clear</command-name>");
    let bloques = format!("{}\n", serde_json::json!({"type":"user","message":{"role":"user","content":[{"type":"text","text":"Revisa el login"}]}}));
    let c = format!("{{\"type\":\"mode\",\"mode\":\"x\"}}\n{meta}{tag}{bloques}{}", usuario("segundo"));
    conv(&r, U1, &c, HOY - 100);
    conv(&r, U2, &format!("{{\"type\":\"mode\"}}\n{}", usuario("Texto simple")), HOY - 50);
    let v = lista(&r, &mut CacheTitulos::default());
    assert_eq!(v.iter().map(|x| x.titulo.as_str()).collect::<Vec<_>>(), ["Texto simple", "Revisa el login"]);
    // Sin ningún mensaje legible el título queda vacío (la ventana pone «sin título»).
    conv(&r, U3, "{\"type\":\"mode\"}\n", HOY - 10);
    assert_eq!(lista(&r, &mut CacheTitulos::default())[0].titulo, "");
}

#[test]
fn solo_64kb() {
    let r = tmp();
    // El primer mensaje empieza pasados los 64 KB: no se lee.
    let relleno = format!("{{\"type\":\"mode\",\"x\":\"{}\"}}\n", "a".repeat(70 * 1024));
    conv(&r, U1, &format!("{relleno}{}", usuario("tarde")), HOY - 10);
    let mut c = CacheTitulos::default();
    let v = lista(&r, &mut c);
    assert_eq!(v[0].titulo, "(mensaje largo)", "no se lee más allá de 64 KB y no se dice «sin título»");
    assert!(c.bytes_leidos <= 64 * 1024, "se leyeron {} bytes", c.bytes_leidos);
    assert!(v[0].kb >= 70, "el tamaño sí sale de los metadatos: {}", v[0].kb);
}

#[test]
fn titulo_saneado() {
    let r = tmp();
    let sucio = format!("  Hola\u{202e}\u{200b} mundo\t\x1b[31m\n\n con   espacios {}", "x".repeat(200));
    conv(&r, U1, &usuario(&sucio), HOY - 10);
    let t = lista(&r, &mut CacheTitulos::default())[0].titulo.clone();
    assert!(t.starts_with("Hola mundo [31m con espacios x"), "{t:?}");
    assert!(t.chars().count() <= 80, "{}", t.chars().count());
    assert!(!t.chars().any(|c| c.is_control() || c == '\u{202e}' || c == '\u{200b}'), "{t:?}");
}

#[test]
fn cache_por_mtime() {
    let r = tmp();
    conv(&r, U1, &usuario("uno"), HOY - 100);
    let mut c = CacheTitulos::default();
    lista(&r, &mut c);
    lista(&r, &mut c);
    assert_eq!(c.lecturas, 1, "mismo archivo y misma fecha: no se vuelve a leer");
    // Cambia la fecha: se relee y se ve el título nuevo.
    conv(&r, U1, &usuario("dos"), HOY - 5);
    assert_eq!(lista(&r, &mut c)[0].titulo, "dos");
    assert_eq!(c.lecturas, 2);
}

#[test]
fn solo_ultimos_14_dias() {
    let r = tmp();
    conv(&r, U1, &usuario("vieja"), HOY - 15 * DIA);
    conv(&r, U2, &usuario("justa"), HOY - 13 * DIA);
    conv(&r, U3, &usuario("nueva"), HOY - 60);
    // Un nombre que no es uuid no se puede retomar; una subcarpeta no es una conversación.
    conv(&r, "no-es-uuid", &usuario("rara"), HOY - 30);
    std::fs::create_dir_all(r.join("-home-u-ws-granito").join(U4)).unwrap();
    std::fs::write(r.join("-home-u-ws-granito").join(U4).join("sub.jsonl"), usuario("subagente")).unwrap();
    // Otro proyecto, aparte.
    let o = r.join("-home-u-ws-otra");
    std::fs::create_dir_all(&o).unwrap();
    std::fs::write(o.join(format!("{U4}.jsonl")), usuario("ajena")).unwrap();
    let v = lista(&r, &mut CacheTitulos::default());
    assert_eq!(v.iter().map(|x| x.titulo.as_str()).collect::<Vec<_>>(), ["nueva", "justa"], "más recientes primero");
}

#[test]
fn como_mucho_15_por_proyecto() {
    let r = tmp();
    for i in 0..20u64 {
        conv(&r, &format!("11111111-2222-4333-8444-{:012}", i), &usuario(&format!("c{i}")), HOY - 1000 - i);
    }
    let v = lista(&r, &mut CacheTitulos::default());
    assert_eq!(v.len(), 15);
    assert_eq!((v[0].titulo.as_str(), v[14].titulo.as_str()), ("c0", "c14"));
}

#[test]
fn no_sigue_enlaces_ni_sale_de_la_raiz() {
    let r = tmp();
    let fuera = tmp();
    std::fs::write(fuera.join("secreto.txt"), usuario("contenido ajeno")).unwrap();
    let dir = r.join("-home-u-ws-granito");
    std::fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(fuera.join("secreto.txt"), dir.join(format!("{U1}.jsonl"))).unwrap();
    let v = lista(&r, &mut CacheTitulos::default());
    assert!(v.iter().all(|x| !x.titulo.contains("ajeno")), "{v:?}");
}

#[test]
fn la_primera_linea_cortada_a_64kb_da_su_texto_visible() {
    let r = tmp();
    // El primer mensaje real es una línea de 100 KB: el título sale del principio que sí se lee.
    let largo = format!("Revisa esto con calma {}", "x".repeat(100 * 1024));
    let linea = format!("{}\n", serde_json::json!({"type":"user","message":{"role":"user","content":largo}}));
    conv(&r, U1, &linea, HOY - 10);
    let t = lista(&r, &mut CacheTitulos::default())[0].titulo.clone();
    assert!(t.starts_with("Revisa esto con calma xxxx"), "{t:?}");
    assert!(t.chars().count() <= 80);
    // Una línea cortada que no es de usuario no da título inventado.
    let relleno = format!("{{\"type\":\"assistant\",\"x\":\"{}\"}}\n", "a".repeat(70 * 1024));
    conv(&r, U2, &relleno, HOY - 5);
    assert_eq!(lista(&r, &mut CacheTitulos::default())[0].titulo, "(mensaje largo)");
}

#[test]
fn solo_la_carpeta_exacta_del_workspace_para_retomar() {
    let r = tmp();
    conv(&r, U1, &usuario("del workspace"), HOY - 10);
    // Subcarpetas y worktrees (`<ws>-...`) casan para medir MB, pero no para retomar.
    let sub = r.join("-home-u-ws-granito-worktrees-rama");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join(format!("{U2}.jsonl")), usuario("de un worktree")).unwrap();
    let v = lista(&r, &mut CacheTitulos::default());
    assert_eq!(v.iter().map(|x| x.titulo.as_str()).collect::<Vec<_>>(), ["del workspace"]);
}

#[test]
fn es_uuid_estricto() {
    assert!(es_uuid("0b9f3c0e-1111-4222-8333-444455556666"));
    assert!(es_uuid("0B9F3C0E-1111-4222-8333-444455556666"), "se aceptan mayúsculas: son hexadecimales válidos y claude las lee");
    // Exactamente 36 caracteres con un carácter peligroso en cada posición de guion y en posiciones hex.
    let base = "0b9f3c0e-1111-4222-8333-444455556666".to_string();
    assert_eq!(base.len(), 36);
    for malo in [';', '$', '`', ' ', '\n', '|', '&', '\'', '"', '(', '>', '\\', '\0'] {
        for pos in [0usize, 5, 8, 13, 18, 23, 24, 35] {
            let mut v: Vec<char> = base.chars().collect();
            v[pos] = malo;
            let s: String = v.into_iter().collect();
            assert_eq!(s.chars().count(), 36);
            assert!(!es_uuid(&s), "{s:?}");
        }
    }
    // Guiones en sitios que no son, y longitudes cercanas.
    assert!(!es_uuid("0b9f3c0e11114222-8333-4444555566666"));
    assert!(!es_uuid("0b9f3c0e-1111-4222-8333-44445555666"));
    assert!(!es_uuid("0b9f3c0e-1111-4222-8333-4444555566666"));
    assert!(!es_uuid("0b9f3c0e-1111-4222-8333-444455556666\n"));
    assert!(!es_uuid("ñ9f3c0e-1111-4222-8333-444455556666"));
}

#[test]
fn la_cache_de_respuestas_no_guarda_proyectos_desconocidas_ni_fallos_y_se_poda() {
    use dak_trama::RespuestaConversaciones;
    let resp = |slug: &str, retomar: bool| RespuestaConversaciones { solicitud: 1, slug: slug.into(), retomar, error: None, conversaciones: vec![] };
    let t0 = Instant::now();
    let mut c = CacheRespuestas::default();
    c.guardar("granito", true, resp("granito", true), t0);
    c.guardar("fantasma", false, resp("fantasma", true), t0);
    c.guardar("otra", true, resp("otra", false), t0);
    assert_eq!(c.len(), 1, "ni desconocidas ni respuestas sin retomar");
    assert!(c.vigente("granito", t0 + Duration::from_secs(59)).is_some());
    assert!(c.vigente("granito", t0 + Duration::from_secs(61)).is_none(), "a los 60 s se recalcula");
    // Lo caducado se poda al guardar.
    c.guardar("b", true, resp("b", true), t0 + Duration::from_secs(120));
    assert_eq!(c.len(), 1);
    // Y hay un tope aunque todas estén vigentes.
    for i in 0..500 {
        c.guardar(&format!("m{i}"), true, resp("x", true), t0 + Duration::from_secs(121));
    }
    assert!(c.len() <= 64, "{}", c.len());
}

use dak_proto::Limite;
use dakd::fuentes::{statusline::interpretar, Cambio};

const INICIO: &[u8] = include_bytes!("fixtures/statusline-inicio.json");
const MEDIA: &[u8] = include_bytes!("fixtures/statusline-media.json");
const LIMITES: &[u8] = include_bytes!("fixtures/statusline-limites.json");

#[test]
fn muestra_inicio() {
    match interpretar(INICIO).expect("el inicio no es error") {
        Cambio::Uso { session_id, contexto_pct, contexto_tokens, limite_5h, limite_7d, .. } => {
            assert_eq!(session_id, "sesion-inicio-0001");
            assert_eq!(contexto_pct, None);
            assert_eq!(contexto_tokens, None);
            assert_eq!(limite_5h, None);
            assert_eq!(limite_7d, None);
        }
        otro => panic!("se esperaba Uso, llegó {otro:?}"),
    }
}

#[test]
fn muestra_media() {
    match interpretar(MEDIA).unwrap() {
        Cambio::Uso { cwd, modelo, contexto_pct, contexto_tokens, costo_usd, .. } => {
            assert_eq!(cwd.as_deref(), Some("/ruta/de/prueba"));
            assert_eq!(modelo.as_deref(), Some("Opus"));
            assert_eq!(contexto_pct, Some(8.0));
            assert_eq!(contexto_tokens, Some(15500));
            assert_eq!(costo_usd, Some(0.01234));
        }
        otro => panic!("se esperaba Uso, llegó {otro:?}"),
    }
}

#[test]
fn con_limites() {
    match interpretar(LIMITES).unwrap() {
        Cambio::Uso { contexto_pct, limite_5h, limite_7d, .. } => {
            assert_eq!(contexto_pct, Some(45.5));
            assert_eq!(limite_5h, Some(Limite { usado_pct: 23.5, reinicia: 1738425600 }));
            assert_eq!(limite_7d, Some(Limite { usado_pct: 41.2, reinicia: 1738857600 }));
        }
        otro => panic!("se esperaba Uso, llegó {otro:?}"),
    }
}

#[test]
fn sin_session_id_es_error() {
    assert!(interpretar(br#"{"cwd":"/x","model":{"display_name":"Opus"}}"#).is_err());
}

#[test]
fn json_roto_es_error() {
    assert!(interpretar(b"{").is_err());
}

#[test]
fn cwd_cae_a_workspace_current_dir() {
    let j = br#"{"session_id":"s","workspace":{"current_dir":"/w"}}"#;
    match interpretar(j).unwrap() {
        Cambio::Uso { cwd, .. } => assert_eq!(cwd.as_deref(), Some("/w")),
        otro => panic!("{otro:?}"),
    }
}

#[test]
fn limite_sin_resets_at_se_omite() {
    let j = br#"{"session_id":"s","rate_limits":{"five_hour":{"used_percentage":10}}}"#;
    match interpretar(j).unwrap() {
        Cambio::Uso { limite_5h, .. } => assert_eq!(limite_5h, None),
        otro => panic!("{otro:?}"),
    }
}

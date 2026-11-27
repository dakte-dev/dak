use dak_trama::{PedidoAbrir, Tamano, Tipo, Trama};
use dak_proto::TipoAgente;
use dakd::paneles::{clasificar, Paneles};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

fn pedido(argv: &[&str]) -> PedidoAbrir {
    PedidoAbrir {
        tam: Tamano { cols: 80, filas: 24 },
        cwd: None,
        argv: Some(argv.iter().map(|s| s.to_string()).collect()),
        titulo: None,
        proyecto: None,
        solicitud: None,
        retomar: None,
    }
}

fn sh(cmd: &str) -> PedidoAbrir {
    pedido(&["sh", "-c", cmd])
}

/// Junta `Datos` del panel hasta que contengan `aguja` o venza el plazo.
fn esperar(rx: &Receiver<Trama>, panel: u32, aguja: &str, plazo: Duration) -> String {
    let fin = Instant::now() + plazo;
    let mut acc = Vec::new();
    while Instant::now() < fin {
        if let Ok(t) = rx.recv_timeout(Duration::from_millis(50)) {
            if t.tipo == Tipo::Datos && t.panel == panel {
                acc.extend(t.carga);
            }
        }
        if String::from_utf8_lossy(&acc).contains(aguja) {
            break;
        }
    }
    String::from_utf8_lossy(&acc).into_owned()
}

fn hasta(mut cond: impl FnMut() -> bool, plazo: Duration) -> bool {
    let fin = Instant::now() + plazo;
    while Instant::now() < fin {
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    cond()
}

#[test]
fn abre_y_ejecuta() {
    let (tx, rx) = channel();
    let mut p = Paneles::new(tx);
    let id = p.abrir(sh("printf 'h%sla' o")).unwrap();
    assert!(esperar(&rx, id, "hola", Duration::from_secs(20)).contains("hola"));
}

#[test]
fn env_pane_id() {
    let (tx, rx) = channel();
    let mut p = Paneles::new(tx);
    let id = p.abrir(sh("echo id=$DAK_PANE_ID.")).unwrap();
    let s = esperar(&rx, id, ".\r", Duration::from_secs(20));
    assert!(s.contains(&format!("id={id}.")), "{s:?}");
}

#[test]
fn cwd_respetado() {
    let (tx, rx) = channel();
    let mut p = Paneles::new(tx);
    let mut ped = sh("pwd");
    ped.cwd = Some("/usr".into());
    let id = p.abrir(ped).unwrap();
    assert!(esperar(&rx, id, "/usr", Duration::from_secs(20)).contains("/usr"));
    assert_eq!(p.lista()[0].cwd, "/usr");
}

#[test]
fn bufer_guarda_ultimo() {
    let (tx, rx) = channel();
    let mut p = Paneles::new(tx);
    let id = p.abrir(sh("head -c 300000 /dev/zero | tr '\\0' x; printf FINAL")).unwrap();
    assert!(hasta(|| p.bufer(id).ends_with(b"FINAL"), Duration::from_secs(30)));
    let b = p.bufer(id);
    assert_eq!(b.len(), 256 * 1024);
    drop(rx);
}

#[test]
fn rafaga_no_bloquea_otros() {
    let (tx, rx) = channel();
    let mut p = Paneles::new(tx);
    let uno = p.abrir(sh("head -c 50000000 /dev/zero")).unwrap();
    std::thread::sleep(Duration::from_millis(300)); // el panel 1 agota su crédito y se frena
    let t0 = Instant::now();
    let dos = p.abrir(sh("printf 'h%sla' o")).unwrap();
    let mut volcado1 = 0;
    let mut dos_ok = false;
    let mut acc = Vec::new();
    while t0.elapsed() < Duration::from_millis(500) && !dos_ok {
        if let Ok(t) = rx.recv_timeout(Duration::from_millis(20)) {
            if t.tipo == Tipo::Datos && t.panel == uno {
                volcado1 += t.carga.len();
            } else if t.tipo == Tipo::Datos && t.panel == dos {
                acc.extend(t.carga);
                dos_ok = String::from_utf8_lossy(&acc).contains("hola");
            }
        }
    }
    assert!(dos_ok, "el panel 2 no ejecutó en 500 ms");
    // El panel 1 sí estaba volcando: llenó el búfer y solo se entregó su crédito inicial.
    assert_eq!(p.bufer(uno).len(), 256 * 1024);
    while let Ok(t) = rx.try_recv() {
        if t.tipo == Tipo::Datos && t.panel == uno {
            volcado1 += t.carga.len();
        }
    }
    assert_eq!(volcado1, 256 * 1024);
    p.cerrar(uno);
    p.cerrar(dos);
}

#[test]
fn escritura_a_panel_que_no_lee_no_bloquea() {
    let (tx, rx) = channel();
    let mut p = Paneles::new(tx);
    let mudo = p.abrir(sh("sleep 1000")).unwrap();
    let otro = p.abrir(sh("printf 'h%sla' o")).unwrap();
    let t0 = Instant::now();
    let bloque = vec![b'a'; 64 * 1024];
    for _ in 0..32 {
        p.escribir(mudo, &bloque); // 2 MiB en total
    }
    assert!(t0.elapsed() < Duration::from_millis(100), "escribir bloqueó {:?}", t0.elapsed());
    assert!(esperar(&rx, otro, "hola", Duration::from_millis(500)).contains("hola"));
    p.cerrar(mudo);
    p.cerrar(otro);
}

#[test]
fn muerte_sin_credito_se_ve_en_lista() {
    let (tx, rx) = channel();
    let mut p = Paneles::new(tx);
    // Más salida que crédito: queda pendiente y `Salida` no puede salir aún.
    let id = p.abrir(sh("head -c 400000 /dev/zero; exit 3")).unwrap();
    assert!(hasta(|| p.lista().iter().any(|v| v.panel == id && !v.vivo), Duration::from_secs(20)));
    assert!(!rx.try_iter().any(|t| t.tipo == Tipo::Salida));
    p.credito(id, 1 << 20);
    let t = loop {
        let t = rx.recv_timeout(Duration::from_secs(20)).expect("sin Salida");
        if t.tipo == Tipo::Salida {
            break t;
        }
    };
    assert_eq!(i32::from_le_bytes(t.carga.try_into().unwrap()), 3);
}

fn rss_kb() -> u64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap();
    let l = s.lines().find(|l| l.starts_with("VmRSS:")).unwrap();
    l.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[test]
fn rss_ocho_paneles_sin_credito() {
    let (tx, _rx) = channel();
    let mut p = Paneles::new(tx);
    let antes = rss_kb();
    let ids: Vec<u32> = (0..8).map(|_| p.abrir(sh("head -c 1000000 /dev/zero | tr '\\0' x; sleep 30")).unwrap()).collect();
    for &id in &ids {
        p.credito(id, 0);
        assert!(hasta(|| p.bufer(id).len() == 256 * 1024, Duration::from_secs(30)));
    }
    std::thread::sleep(Duration::from_millis(300));
    let delta = rss_kb().saturating_sub(antes);
    eprintln!("RSS: antes={antes} KB, delta con 8 paneles={delta} KB");
    assert!(delta < 19 * 1024, "delta de RSS {delta} KB");
    for id in ids {
        p.cerrar(id);
    }
}

#[test]
fn credito_reanuda() {
    let (tx, rx) = channel();
    let mut p = Paneles::new(tx);
    let id = p.abrir(sh("head -c 1000000 /dev/zero | tr '\\0' x")).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let mut total = 0;
    while let Ok(t) = rx.try_recv() {
        if t.tipo == Tipo::Datos {
            total += t.carga.len();
        }
    }
    assert_eq!(total, 256 * 1024);
    p.credito(id, 100_000);
    std::thread::sleep(Duration::from_millis(300));
    let mut mas = 0;
    while let Ok(t) = rx.try_recv() {
        mas += t.carga.len();
    }
    assert_eq!(mas, 100_000);
    p.cerrar(id);
}

#[test]
fn salida_con_codigo() {
    let (tx, rx) = channel();
    let mut p = Paneles::new(tx);
    let id = p.abrir(sh("exit 7")).unwrap();
    let t = loop {
        let t = rx.recv_timeout(Duration::from_secs(20)).expect("sin Salida");
        if t.tipo == Tipo::Salida {
            break t;
        }
    };
    assert_eq!(t.panel, id);
    assert_eq!(i32::from_le_bytes(t.carga.try_into().unwrap()), 7);
    let l = p.lista();
    assert_eq!(l.len(), 1);
    assert!(!l[0].vivo);
    p.cerrar(id);
    assert!(p.lista().is_empty());
}

fn vivo(pid: i32) -> bool {
    // kill 0 también acierta con zombis; se mira /proc para excluirlos.
    std::fs::read_to_string(format!("/proc/{pid}/stat")).map(|s| !s.contains(") Z")).unwrap_or(false)
}

#[test]
fn cerrar_mata_grupo() {
    let (tx, rx) = channel();
    let mut p = Paneles::new(tx);
    let id = p.abrir(sh("sleep 307 & echo nieto=$!.; wait")).unwrap();
    let s = esperar(&rx, id, ".\r", Duration::from_secs(20));
    let pid: i32 = s.split("nieto=").nth(1).and_then(|r| r.split('.').next()).unwrap().parse().unwrap();
    assert!(vivo(pid));
    p.cerrar(id);
    assert!(hasta(|| !vivo(pid), Duration::from_secs(20)), "el nieto sobrevivió");
}

#[test]
fn cerrar_un_muerto_ya_recogido_no_senala_al_grupo() {
    let (tx, rx) = channel();
    let mut p = Paneles::new(tx);
    // El nieto ignora SIGHUP y sobrevive al shell: solo un SIGKILL al grupo podría matarlo.
    let id = p.abrir(sh("trap '' HUP; sleep 308 & echo nieto=$!.; exit 0")).unwrap();
    let s = esperar(&rx, id, ".\r", Duration::from_secs(20));
    let pid: i32 = s.split("nieto=").nth(1).and_then(|r| r.split('.').next()).unwrap().parse().unwrap();
    assert!(hasta(|| p.lista().iter().any(|v| v.panel == id && !v.vivo), Duration::from_secs(20)));
    p.cerrar(id);
    std::thread::sleep(Duration::from_millis(2600)); // más que la gracia antes del SIGKILL
    let sigue = vivo(pid);
    unsafe { libc::kill(pid, libc::SIGKILL) };
    assert!(sigue, "se señaló al grupo de un hijo que el vigía ya había recogido");
}

// ---- Tipo de agente en primer plano ----

#[test]
fn clasifica_por_nombre_y_por_argumentos() {
    use TipoAgente::*;
    assert_eq!(clasificar("claude", b""), Claude);
    assert_eq!(clasificar("codex", b""), Codex);
    assert_eq!(clasificar("gemini", b""), Gemini);
    assert_eq!(clasificar("bash", b"bash\0-l\0"), Consola);
    assert_eq!(clasificar("zsh", b""), Consola);
    // Los agentes de Node o Bun se reconocen por su script, componente a componente.
    assert_eq!(clasificar("node", b"node\0/usr/lib/node_modules/@anthropic-ai/claude-code/cli.js\0"), Claude);
    assert_eq!(clasificar("node", b"node\0/usr/lib/node_modules/@openai/codex/bin/codex.js\0--x\0"), Codex);
    assert_eq!(clasificar("bun", b"bun\0/home/u/.bun/install/global/node_modules/@google/gemini-cli/dist/index.js\0"), Gemini);
    // Un nombre parecido o un programa cualquiera de Node no cuenta.
    assert_eq!(clasificar("node", b"node\0/home/u/proyectos/claude-notes/server.js\0"), Consola);
    assert_eq!(clasificar("node", b"node\0server.js\0"), Consola);
    assert_eq!(clasificar("node", b""), Consola);
    // Solo el programa y sus argumentos, no la ruta del propio intérprete.
    assert_eq!(clasificar("python3", b"python3\0/home/u/claude/x.py\0"), Consola);
}

fn agente_falso(nombre: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!("dakd-agente-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join(nombre);
    std::fs::write(&f, "#!/bin/sh\nsleep 30\n").unwrap();
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
    f
}

#[test]
fn el_agente_en_primer_plano_de_un_pty_se_detecta() {
    for (nombre, esperado) in [("claude", TipoAgente::Claude), ("codex", TipoAgente::Codex), ("gemini", TipoAgente::Gemini), ("cualquiera", TipoAgente::Consola)] {
        let (tx, _rx) = channel();
        let mut p = Paneles::new(tx);
        let f = agente_falso(nombre);
        let id = p.abrir(pedido(&[f.to_str().unwrap()])).unwrap();
        let mut visto = None;
        // Se recalcula cada 2 s: se da margen para que el hijo ya haya ejecutado el script.
        let ok = hasta(
            || {
                visto = p.agentes().into_iter().find(|(i, _)| *i == id).map(|(_, a)| a);
                visto == Some(esperado)
            },
            Duration::from_secs(8),
        );
        assert!(ok, "{nombre}: se vio {visto:?}");
        p.cerrar(id);
    }
}

#[test]
fn los_paneles_muertos_no_se_miran_y_el_estado_trae_proyecto_y_agente() {
    let (tx, _rx) = channel();
    let mut p = Paneles::new(tx);
    let f = agente_falso("claude");
    let mut ped = pedido(&[f.to_str().unwrap()]);
    ped.proyecto = Some("granito".into());
    ped.titulo = Some("Granito".into());
    let vivo = p.abrir(ped).unwrap();
    let muerto = p.abrir(sh("exit 0")).unwrap();
    assert!(hasta(|| p.lista().iter().any(|x| x.panel == muerto && !x.vivo), Duration::from_secs(5)));
    assert!(hasta(|| p.estado_paneles().iter().any(|x| x.panel == vivo && x.agente == TipoAgente::Claude), Duration::from_secs(8)));
    let e = p.estado_paneles();
    assert!(e.iter().all(|x| x.panel != muerto), "un panel muerto no publica agente: {e:?}");
    let x = e.iter().find(|x| x.panel == vivo).unwrap();
    assert_eq!((x.proyecto.as_deref(), x.titulo.as_deref()), (Some("granito"), Some("Granito")));
    p.cerrar(vivo);
}

#[test]
fn clasificar_solo_mira_el_script_y_no_cualquier_argumento() {
    use TipoAgente::*;
    // El primer argumento que no es opción es el script; solo su nombre y su paquete cuentan.
    assert_eq!(clasificar("node", b"node\0app.js\0--dir\0/tmp/codex\0"), Consola);
    assert_eq!(clasificar("node", b"node\0/home/u/claude/server.js\0"), Consola, "una carpeta llamada claude no es un agente");
    assert_eq!(clasificar("node", b"node\0--inspect\0server.js\0claude\0"), Consola, "ni un argumento del script");
    assert_eq!(clasificar("bun", b"bun\0run\0/home/u/gemini/x.ts\0"), Consola);
    // Los agentes de verdad, con opciones del intérprete delante.
    assert_eq!(clasificar("node", b"node\0--no-warnings\0/usr/lib/node_modules/@anthropic-ai/claude-code/cli.js\0"), Claude);
    assert_eq!(clasificar("node", b"node\0/usr/lib/node_modules/@openai/codex/bin/codex.js\0"), Codex);
    assert_eq!(clasificar("node", b"node\0/usr/lib/node_modules/@google/gemini-cli/dist/index.js\0--x\0"), Gemini);
    assert_eq!(clasificar("node", b"node\0/home/u/.local/bin/claude\0"), Claude);
}

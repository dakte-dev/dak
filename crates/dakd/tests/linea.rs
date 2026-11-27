use dak_proto::{Actividad, EventoLinea, Sesion, TipoEvento};
use dakd::almacen::{Almacen, Umbrales};
use dakd::fuentes::Cambio;

const S: &str = "s1";

fn nuevo() -> Almacen {
    Almacen::new(Umbrales::default())
}

/// El detalle completo de la línea (lo que va en la trama `Flujo`, no en el `Estado`).
fn linea(a: &Almacen, t: i64) -> Vec<EventoLinea> {
    a.flujo(S, t).map(|f| f.linea).unwrap_or_default()
}

/// La línea tal como sale en el `Estado` (ligera).
fn linea_ligera(a: &Almacen, t: i64) -> Vec<EventoLinea> {
    let e = a.estado(t);
    let mut v: Vec<Sesion> = e.espacios.into_iter().flat_map(|e| e.sesiones).collect();
    v.extend(e.sin_espacio);
    v.into_iter().find(|s| s.session_id == S).map(|s| s.linea).unwrap_or_default()
}

fn pedido(ts: i64) -> Cambio {
    Cambio::Pedido { session_id: S.into(), ts_ms: ts, texto: None }
}
fn pedido_con(ts: i64, texto: &str) -> Cambio {
    Cambio::Pedido { session_id: S.into(), ts_ms: ts, texto: Some(texto.into()) }
}
fn skill(n: &str) -> Cambio {
    Cambio::Skill { session_id: S.into(), nombre: n.into() }
}
fn sub(inicio: bool, id: Option<&str>, tipo: Option<&str>, ts: i64) -> Cambio {
    Cambio::Subagente {
        session_id: S.into(),
        inicio,
        agente_id: id.map(Into::into),
        tipo: tipo.map(Into::into),
        ts_ms: ts,
        resultado: None,
    }
}
fn sub_fin(id: &str, tipo: &str, ts: i64, resultado: Option<&str>) -> Cambio {
    Cambio::Subagente {
        session_id: S.into(),
        inicio: false,
        agente_id: Some(id.into()),
        tipo: Some(tipo.into()),
        ts_ms: ts,
        resultado: resultado.map(Into::into),
    }
}
fn herr(agente: Option<&str>, nombre: &str, resumen: Option<&str>) -> Cambio {
    Cambio::Herramienta { session_id: S.into(), agente_id: agente.map(Into::into), nombre: nombre.into(), resumen: resumen.map(Into::into) }
}
fn llamada(tipo: Option<&str>, descripcion: &str, modelo: Option<&str>) -> Cambio {
    llamada_id(tipo, descripcion, modelo, None, false)
}
fn llamada_id(tipo: Option<&str>, descripcion: &str, modelo: Option<&str>, tool_use_id: Option<&str>, segundo_plano: bool) -> Cambio {
    Cambio::LlamadaAgente { session_id: S.into(), tipo: tipo.map(Into::into), descripcion: Some(descripcion.into()), modelo: modelo.map(Into::into), segundo_plano, tool_use_id: tool_use_id.map(Into::into) }
}
fn lanzado(id: &str, descripcion: &str, modelo: &str) -> Cambio {
    lanzado_id(id, descripcion, modelo, None, false)
}
fn lanzado_id(id: &str, descripcion: &str, modelo: &str, tool_use_id: Option<&str>, segundo_plano: bool) -> Cambio {
    Cambio::AgenteLanzado { session_id: S.into(), agente_id: id.into(), descripcion: Some(descripcion.into()), modelo: Some(modelo.into()), segundo_plano, tool_use_id: tool_use_id.map(Into::into) }
}
fn parada() -> Cambio {
    Cambio::Parada { session_id: S.into() }
}
fn inicio() -> Cambio {
    Cambio::Inicio { session_id: S.into() }
}
fn activos(a: &Almacen, t: i64) -> u32 {
    let e = a.estado(t);
    let mut v: Vec<Sesion> = e.espacios.into_iter().flat_map(|e| e.sesiones).collect();
    v.extend(e.sin_espacio);
    v.into_iter().find(|s| s.session_id == S).map_or(0, |s| s.subagentes_activos)
}
fn act(a: Actividad) -> Cambio {
    Cambio::Actividad { session_id: S.into(), cwd: None, actividad: a }
}
fn tokens(agente: Option<&str>, c: f64, delta: bool) -> Cambio {
    Cambio::Tokens { session_id: S.into(), agente: agente.map(Into::into), costo_usd: c, delta }
}

#[test]
fn pedido_skill_subagente_en_orden() {
    let mut a = nuevo();
    a.aplicar(pedido(1000), 1000);
    a.aplicar(skill("brainstorming"), 1100);
    a.aplicar(sub(true, Some("a1"), Some("Explore"), 1200), 1200);
    a.aplicar(sub(false, Some("a1"), Some("Explore"), 4200), 4200);
    let l = linea(&a, 5000);
    let tipos: Vec<_> = l.iter().map(|e| e.tipo).collect();
    assert_eq!(tipos, vec![TipoEvento::Pedido, TipoEvento::Skill, TipoEvento::Subagente]);
    assert_eq!(l[1].etiqueta.as_deref(), Some("brainstorming"));
    assert_eq!(l[2].etiqueta.as_deref(), Some("Explore"));
    assert_eq!(l[2].ts_ms, 1200);
    assert_eq!(l[2].fin_ms, Some(4200));
}

#[test]
fn el_pedido_guarda_sus_primeras_palabras() {
    let mut a = nuevo();
    a.aplicar(pedido_con(1000, "primer pedido"), 1000);
    a.aplicar(pedido_con(9000, "segundo pedido"), 9000);
    let l = linea(&a, 10_000);
    assert_eq!(l.iter().map(|e| e.texto.as_deref()).collect::<Vec<_>>(), [Some("primer pedido"), Some("segundo pedido")]);
}

#[test]
fn pedidos_fundidos_conservan_el_texto_que_llegue() {
    // `/skill`: UserPromptExpansion (sin texto) y UserPromptSubmit (con texto) en menos de 2 s.
    let mut a = nuevo();
    a.aplicar(pedido(1000), 1000);
    a.aplicar(pedido_con(1500, "/mi-skill con argumentos"), 1500);
    let l = linea(&a, 2000);
    assert_eq!(l.len(), 1);
    assert_eq!(l[0].texto.as_deref(), Some("/mi-skill con argumentos"));
    // Si ya había texto, el primero se queda.
    a.aplicar(pedido_con(1800, "otro"), 1800);
    assert_eq!(linea(&a, 2000)[0].texto.as_deref(), Some("/mi-skill con argumentos"));
}

#[test]
fn pedidos_cercanos_se_funden() {
    let mut a = nuevo();
    a.aplicar(pedido(1000), 1000);
    a.aplicar(pedido(2500), 2500); // < 2 s: mismo pedido
    a.aplicar(pedido(5000), 5000); // > 2 s desde el anterior pedido guardado
    let l = linea(&a, 6000);
    assert_eq!(l.len(), 2);
    assert_eq!(l[0].ts_ms, 1000);
    assert_eq!(l[1].ts_ms, 5000);
}

#[test]
fn subagentes_paralelos() {
    let mut a = nuevo();
    for (i, id) in ["x", "y", "z"].iter().enumerate() {
        a.aplicar(sub(true, Some(id), Some("Explore"), 100 + i as i64), 100);
    }
    assert!(linea(&a, 200).iter().all(|e| e.fin_ms.is_none()));
    a.aplicar(sub(false, Some("y"), Some("Explore"), 500), 500);
    a.aplicar(sub(false, Some("z"), Some("Explore"), 700), 700);
    a.aplicar(sub(false, Some("x"), Some("Explore"), 900), 900);
    let l = linea(&a, 1000);
    let fin = |id: &str| l.iter().find(|e| e.agente_id.as_deref() == Some(id)).unwrap().fin_ms;
    assert_eq!(fin("x"), Some(900));
    assert_eq!(fin("y"), Some(500));
    assert_eq!(fin("z"), Some(700));
}

#[test]
fn fin_sin_id_cierra_el_mas_antiguo_abierto_del_mismo_tipo() {
    let mut a = nuevo();
    a.aplicar(sub(true, None, Some("Plan"), 100), 100);
    a.aplicar(sub(true, None, Some("Explore"), 200), 200);
    a.aplicar(sub(true, None, Some("Plan"), 300), 300);
    a.aplicar(sub(false, None, Some("Plan"), 400), 400);
    let l = linea(&a, 500);
    assert_eq!(l[0].fin_ms, Some(400));
    assert_eq!(l[1].fin_ms, None);
    assert_eq!(l[2].fin_ms, None);
}

#[test]
fn costo_por_subagente() {
    let mut a = nuevo();
    a.aplicar(sub(true, Some("a1"), Some("Explore"), 100), 100);
    a.aplicar(sub(true, Some("a2"), Some("Plan"), 110), 110);
    a.aplicar(tokens(Some("Explore"), 0.25, true), 200);
    a.aplicar(tokens(Some("Explore"), 0.25, true), 300); // delta suma
    a.aplicar(tokens(Some("Plan"), 0.5, false), 300);
    a.aplicar(tokens(Some("Plan"), 0.75, false), 400); // acumulativo reemplaza
    a.aplicar(tokens(None, 9.0, true), 400); // sin agente: no es de ningún subagente
    let l = linea(&a, 500);
    assert_eq!(l[0].costo_usd, Some(0.5));
    assert_eq!(l[1].costo_usd, Some(0.75));
}

#[test]
fn subagente_sin_costo_queda_en_none() {
    let mut a = nuevo();
    a.aplicar(sub(true, Some("a1"), Some("Explore"), 100), 100);
    assert_eq!(linea(&a, 200)[0].costo_usd, None);
}

#[test]
fn costo_por_agente_acotado() {
    let mut a = nuevo();
    a.aplicar(sub(true, Some("a1"), Some("t0"), 1), 1);
    for i in 0..200 {
        a.aplicar(tokens(Some(&format!("t{i}")), 1.0, true), 10);
    }
    // los primeros 50 tipos entran; t0 sigue contando y los posteriores se ignoran
    a.aplicar(tokens(Some("t0"), 1.0, true), 20);
    assert_eq!(linea(&a, 30)[0].costo_usd, Some(2.0));
    a.aplicar(sub(true, Some("a9"), Some("t199"), 40), 40);
    assert_eq!(linea(&a, 50)[1].costo_usd, None);
}

#[test]
fn linea_acotada() {
    let mut a = nuevo();
    a.aplicar(pedido(1), 1);
    for i in 0..500 {
        a.aplicar(skill(&format!("k{i}")), 10 + i);
    }
    let l = linea(&a, 1000);
    assert_eq!(l.len(), 60);
    assert_eq!(l[0].tipo, TipoEvento::Pedido, "el ultimo pedido se conserva");
    assert_eq!(l[59].etiqueta.as_deref(), Some("k499"));
    assert_eq!(l[1].etiqueta.as_deref(), Some("k441"));
}

#[test]
fn espera_se_cierra() {
    let mut a = nuevo();
    a.aplicar(act(Actividad::EsperandoRespuesta), 1000);
    a.aplicar(act(Actividad::EsperandoRespuesta), 1500); // no abre otra
    let l = linea(&a, 2000);
    assert_eq!(l.len(), 1);
    assert_eq!((l[0].tipo, l[0].ts_ms, l[0].fin_ms), (TipoEvento::Espera, 1000, None));
    a.aplicar(act(Actividad::Trabajando), 3000);
    let l = linea(&a, 3500);
    assert_eq!(l[0].fin_ms, Some(3000));

    // con el siguiente pedido
    a.aplicar(act(Actividad::EsperandoRespuesta), 4000);
    a.aplicar(pedido(6000), 6000);
    let l = linea(&a, 7000);
    assert_eq!(l[1].tipo, TipoEvento::Espera);
    assert_eq!(l[1].fin_ms, Some(6000));
    assert_eq!(l[2].tipo, TipoEvento::Pedido);
}

fn el_subagente(l: &[EventoLinea], id: &str) -> EventoLinea {
    l.iter().find(|e| e.agente_id.as_deref() == Some(id)).unwrap().clone()
}

#[test]
fn herramientas_del_turno_se_cuentan_en_su_pedido() {
    let mut a = nuevo();
    a.aplicar(herr(None, "Bash", None), 50); // antes de cualquier pedido: no hay turno al que sumarla
    a.aplicar(pedido(100), 100);
    for n in ["Bash", "Edit", "Bash", "Bash", "Edit"] {
        a.aplicar(herr(None, n, Some("x")), 200);
    }
    a.aplicar(pedido(5000), 5000);
    a.aplicar(herr(None, "Read", None), 5100);
    let l = linea(&a, 6000);
    fn cuenta(e: &EventoLinea) -> Vec<(&str, u32)> {
        e.herramientas.iter().map(|c| (c.nombre.as_str(), c.n)).collect()
    }
    assert_eq!(cuenta(&l[0]), [("Bash", 3), ("Edit", 2)]);
    assert_eq!(cuenta(&l[1]), [("Read", 1)]);
}

#[test]
fn conteo_de_herramientas_acotado() {
    let mut a = nuevo();
    a.aplicar(pedido(100), 100);
    for i in 0..100 {
        a.aplicar(herr(None, &format!("mcp__s__h{i}"), None), 200);
    }
    a.aplicar(herr(None, "mcp__s__h0", None), 300); // una ya contada sigue sumando
    let l = linea(&a, 400);
    assert_eq!(l[0].herramientas.len(), 16);
    assert_eq!(l[0].herramientas[0].n, 2);
}

#[test]
fn herramienta_en_subagente_va_a_sus_acciones_y_no_al_turno() {
    let mut a = nuevo();
    a.aplicar(pedido(100), 100);
    a.aplicar(sub(true, Some("a1"), Some("ayudante"), 200), 200);
    a.aplicar(herr(Some("a1"), "Bash", Some("cargo test")), 300);
    a.aplicar(herr(Some("a1"), "Edit", Some("lateral.rs")), 400);
    a.aplicar(herr(Some("a1"), "Grep", None), 450);
    a.aplicar(herr(Some("desconocido"), "Bash", Some("no tiene dónde ir")), 500);
    let l = linea(&a, 600);
    assert!(l[0].herramientas.is_empty(), "las del subagente no cuentan en el turno: {:?}", l[0].herramientas);
    let acc: Vec<_> = el_subagente(&l, "a1").acciones.iter().map(|x| (x.herramienta.clone(), x.texto.clone())).collect();
    assert_eq!(
        acc,
        [("Bash".into(), Some("cargo test".into())), ("Edit".into(), Some("lateral.rs".into())), ("Grep".into(), None)]
    );
}

#[test]
fn ocho_ultimas_por_subagente() {
    let mut a = nuevo();
    a.aplicar(sub(true, Some("a1"), Some("t"), 100), 100);
    a.aplicar(sub(true, Some("a2"), Some("t"), 100), 100);
    for i in 0..30 {
        a.aplicar(herr(Some("a1"), "Bash", Some(&format!("paso {i}"))), 200 + i);
    }
    a.aplicar(herr(Some("a2"), "Read", Some("solo.rs")), 300);
    let l = linea(&a, 400);
    let textos: Vec<_> = el_subagente(&l, "a1").acciones.iter().map(|x| x.texto.clone().unwrap()).collect();
    assert_eq!(textos.len(), 8);
    assert_eq!((textos[0].as_str(), textos[7].as_str()), ("paso 22", "paso 29"));
    assert_eq!(el_subagente(&l, "a2").acciones.len(), 1);
}

#[test]
fn agent_descripcion_y_modelo_llegan_al_subagente() {
    let mut a = nuevo();
    // Dos llamadas seguidas de distinto tipo; los subagentes arrancan en otro orden.
    a.aplicar(llamada(Some("ayudante"), "Revisión de estilo", Some("opus")), 100);
    a.aplicar(llamada(Some("programador"), "Barra ordenada", None), 110);
    a.aplicar(sub(true, Some("i1"), Some("programador"), 200), 200);
    a.aplicar(sub(true, Some("r1"), Some("ayudante"), 210), 210);
    let l = linea(&a, 300);
    let (i, r) = (el_subagente(&l, "i1"), el_subagente(&l, "r1"));
    assert_eq!((i.descripcion.as_deref(), i.modelo.as_deref()), (Some("Barra ordenada"), None));
    assert_eq!((r.descripcion.as_deref(), r.modelo.as_deref()), (Some("Revisión de estilo"), Some("opus")));
    // El modelo ya resuelto que informa PostToolUse gana al que se pidió.
    a.aplicar(lanzado("r1", "Revisión de estilo", "claude-opus-5"), 400);
    assert_eq!(el_subagente(&linea(&a, 500), "r1").modelo.as_deref(), Some("claude-opus-5"));
}

#[test]
fn agente_lanzado_antes_de_arrancar_es_el_que_manda() {
    // En segundo plano, PostToolUse(Agent) llega antes que SubagentStart (comprobado con claude 2.1.332).
    let mut a = nuevo();
    a.aplicar(llamada(Some("general-purpose"), "Uno", Some("haiku")), 100);
    a.aplicar(llamada(Some("general-purpose"), "Dos", None), 101);
    a.aplicar(lanzado("x2", "Dos", "claude-sonnet-5"), 150); // el segundo arranca primero
    a.aplicar(lanzado("x1", "Uno", "claude-haiku-5"), 151);
    a.aplicar(sub(true, Some("x2"), Some("general-purpose"), 200), 200);
    a.aplicar(sub(true, Some("x1"), Some("general-purpose"), 210), 210);
    let l = linea(&a, 300);
    let (x1, x2) = (el_subagente(&l, "x1"), el_subagente(&l, "x2"));
    assert_eq!((x1.descripcion.as_deref(), x1.modelo.as_deref()), (Some("Uno"), Some("claude-haiku-5")));
    assert_eq!((x2.descripcion.as_deref(), x2.modelo.as_deref()), (Some("Dos"), Some("claude-sonnet-5")));
}

#[test]
fn llamadas_sin_arrancar_no_se_acumulan() {
    let mut a = nuevo();
    for i in 0..100 {
        a.aplicar(llamada(Some("t"), &format!("d{i}"), None), i);
    }
    for i in 0..100 {
        a.aplicar(lanzado(&format!("id{i}"), &format!("d{i}"), "m"), i);
    }
    // Sigue funcionando y la línea no creció: las llamadas viven en una cola acotada.
    a.aplicar(sub(true, Some("nuevo"), Some("t"), 500), 500);
    let l = linea(&a, 600);
    assert_eq!(l.len(), 1);
}

#[test]
fn resultado_primera_linea_llega_al_subagente_y_lo_cierra() {
    let mut a = nuevo();
    a.aplicar(sub(true, Some("a1"), Some("ayudante"), 100), 100);
    a.aplicar(sub_fin("a1", "ayudante", 900, Some("Listo con cambios menores")), 900);
    let e = el_subagente(&linea(&a, 1000), "a1");
    assert_eq!((e.fin_ms, e.resultado.as_deref()), (Some(900), Some("Listo con cambios menores")));
    // Sin resultado (el hook no lo trae): se omite, sin inventarlo.
    a.aplicar(sub(true, Some("a2"), Some("ayudante"), 1100), 1100);
    a.aplicar(sub_fin("a2", "ayudante", 1200, None), 1200);
    assert_eq!(el_subagente(&linea(&a, 1300), "a2").resultado, None);
}

#[test]
fn el_pedido_se_cierra_con_el_stop_y_recuerda_el_costo_de_partida() {
    let mut a = nuevo();
    a.aplicar(Cambio::Uso { session_id: S.into(), cwd: None, modelo: None, contexto_pct: None, contexto_tokens: None, costo_usd: Some(1.5), limite_5h: None, limite_7d: None, panel: None }, 50);
    a.aplicar(pedido(100), 100);
    assert_eq!((linea(&a, 120)[0].fin_ms, linea(&a, 120)[0].costo_base), (None, Some(1.5)));
    a.aplicar(act(Actividad::Trabajando), 150);
    assert_eq!(linea(&a, 160)[0].fin_ms, None);
    a.aplicar(act(Actividad::Quieta), 3500); // SessionStart (p. ej. al compactar a mitad de turno): no cierra el pedido
    a.aplicar(inicio(), 3500);
    assert_eq!(linea(&a, 3600)[0].fin_ms, None);
    a.aplicar(act(Actividad::Quieta), 4000); // Stop
    a.aplicar(parada(), 4000);
    assert_eq!(linea(&a, 4100)[0].fin_ms, Some(4000));
    // Un segundo Stop no mueve el cierre.
    a.aplicar(parada(), 9000);
    assert_eq!(linea(&a, 9100)[0].fin_ms, Some(4000));
    // Sin costo conocido al empezar el pedido: sin partida.
    let mut b = nuevo();
    b.aplicar(pedido(100), 100);
    assert_eq!(linea(&b, 120)[0].costo_base, None);
}

#[test]
fn con_herramientas_la_linea_no_pierde_pedidos_ni_se_hincha() {
    let mut a = nuevo();
    for t in 0..10 {
        a.aplicar(pedido(t * 10_000), t * 10_000);
        for i in 0..200 {
            a.aplicar(herr(None, if i % 2 == 0 { "Bash" } else { "Read" }, Some("x")), t * 10_000 + 1);
        }
    }
    let l = linea(&a, 200_000);
    assert_eq!(l.len(), 10, "las herramientas se cuentan, no ocupan eventos");
    assert!(l.iter().all(|e| e.herramientas.iter().map(|c| c.n).sum::<u32>() == 200));
}

fn pedido_en(id: &str, ts: i64, texto: &str) -> Cambio {
    Cambio::Pedido { session_id: id.into(), ts_ms: ts, texto: Some(texto.into()) }
}

#[test]
fn estado_ligero_no_lleva_detalle() {
    let mut a = nuevo();
    a.aplicar(pedido_con(1000, "PISTA-PEDIDO"), 1000);
    a.aplicar(herr(None, "Bash", Some("PISTA-BASH")), 1100);
    a.aplicar(llamada(Some("ayudante"), "PISTA-DESCRIPCION", Some("opus")), 1150);
    a.aplicar(sub(true, Some("a1"), Some("ayudante"), 1200), 1200);
    a.aplicar(herr(Some("a1"), "Edit", Some("PISTA-ARCHIVO.rs")), 1300);
    a.aplicar(sub_fin("a1", "ayudante", 2000, Some("PISTA-RESULTADO")), 2000);
    let ligera = linea_ligera(&a, 3000);
    assert_eq!(ligera.len(), 2);
    // Lo de siempre se conserva...
    assert_eq!((ligera[1].tipo, ligera[1].etiqueta.as_deref(), ligera[1].agente_id.as_deref(), ligera[1].fin_ms), (TipoEvento::Subagente, Some("ayudante"), Some("a1"), Some(2000)));
    // ...y nada del detalle sale en el Estado.
    let json = serde_json::to_string(&a.estado(3000)).unwrap();
    for m in ["PISTA-PEDIDO", "PISTA-BASH", "PISTA-DESCRIPCION", "PISTA-ARCHIVO", "PISTA-RESULTADO", "opus"] {
        assert!(!json.contains(m), "{m} salió en el Estado: {json}");
    }
    // El detalle sí está en la trama de flujo.
    let detalle = serde_json::to_string(&a.flujo(S, 3000).unwrap()).unwrap();
    for m in ["PISTA-PEDIDO", "PISTA-DESCRIPCION", "PISTA-ARCHIVO", "PISTA-RESULTADO"] {
        assert!(detalle.contains(m), "{m} falta en el flujo: {detalle}");
    }
    assert!(a.flujo("no-existe", 3000).is_none());
}

/// Sesiones con la línea llena (60 eventos) y, en lo que llega de fuera, acentos y emoji. Con `maximo`,
/// cada texto llega a su tope de caracteres (4 bytes por emoji): el peor caso real.
fn llenar(a: &mut Almacen, sesiones: usize, maximo: bool) {
    let emoji = |n: usize| "\u{1f600}".repeat(n);
    let (t_pedido, t_nombre, t_resumen, t_desc, t_res) = if maximo { (120, 40, 60, 80, 120) } else { (12, 6, 8, 8, 12) };
    for n in 0..sesiones {
        let id = format!("carga-\u{f1}and\u{fa}-{n}");
        let t0 = n as i64 * 5_000;
        for t in 0..20 {
            let ts = t0 + t * 2_500;
            a.aplicar(pedido_en(&id, ts, &format!("pedido {t} \u{e1}\u{e9}\u{ed}\u{f3}\u{fa} {}", emoji(t_pedido))), ts);
            for h in 0..16 {
                let nombre = format!("mcp__srv\u{e9}__{h}{}", emoji(t_nombre));
                a.aplicar(Cambio::Herramienta { session_id: id.clone(), agente_id: None, nombre, resumen: Some(emoji(t_resumen)) }, ts + 1);
            }
            for k in 0..2 {
                let aid = format!("agente-{n}-{t}-{k}");
                let tipo = format!("plugin:agente-\u{f1}and\u{fa}-\u{1f600}-{k}");
                a.aplicar(Cambio::LlamadaAgente { session_id: id.clone(), tipo: Some(tipo.clone()), descripcion: Some(emoji(t_desc)), modelo: Some("opus".into()), segundo_plano: false, tool_use_id: None }, ts + 2);
                a.aplicar(Cambio::Subagente { session_id: id.clone(), inicio: true, agente_id: Some(aid.clone()), tipo: Some(tipo.clone()), ts_ms: ts + 3, resultado: None }, ts + 3);
                for h in 0..12 {
                    a.aplicar(Cambio::Herramienta { session_id: id.clone(), agente_id: Some(aid.clone()), nombre: emoji(t_nombre), resumen: Some(format!("{h}{}", emoji(t_resumen))) }, ts + 4);
                }
                a.aplicar(Cambio::Subagente { session_id: id.clone(), inicio: false, agente_id: Some(aid), tipo: Some(tipo), ts_ms: ts + 5, resultado: Some(emoji(t_res)) }, ts + 5);
            }
        }
    }
}

#[test]
fn estado_ligero_con_64_sesiones_llenas() {
    let mut a = nuevo();
    llenar(&mut a, 64, false);
    let e = a.estado(400_000);
    let n = e.espacios.iter().flat_map(|x| x.sesiones.iter()).chain(e.sin_espacio.iter()).count();
    assert_eq!(n, 64);
    assert!(e.sin_espacio.iter().all(|s| s.linea.len() == 60));
    let bytes = serde_json::to_vec(&e).unwrap().len();
    assert!(bytes < 600_000, "el Estado ligero pesa {bytes} bytes");
}

#[test]
fn detalle_global_acotado() {
    use dakd::almacen::TOPE_DETALLE_BYTES;
    let mut a = nuevo();
    llenar(&mut a, 64, true);
    assert!(a.bytes_detalle() <= TOPE_DETALLE_BYTES, "el detalle ocupa {} bytes", a.bytes_detalle());
    // Se descarta el detalle de las más antiguas: las recientes lo conservan y todas siguen existiendo (ligeras).
    let reciente = a.flujo("carga-\u{f1}and\u{fa}-63", 400_000).unwrap();
    assert!(reciente.linea.iter().any(|e| e.texto.is_some()), "la más reciente perdió su detalle");
    let vieja = a.flujo("carga-\u{f1}and\u{fa}-0", 400_000).unwrap();
    assert!(vieja.linea.iter().all(|e| e.texto.is_none() && e.acciones.is_empty() && e.herramientas.is_empty()), "la más antigua conserva detalle");
    assert_eq!(vieja.linea.len(), 60, "la línea ligera de la antigua sigue");
}

#[test]
fn acotar_el_detalle_conserva_el_estado_del_subagente_de_segundo_plano() {
    let mut a = nuevo();
    // La sesión más antigua tiene un subagente de segundo plano vivo.
    a.aplicar(pedido_con(-9_000, "pedido viejo"), -9_000);
    a.aplicar(llamada_id(Some("t"), "descripcion de bg", Some("opus"), Some("tu1"), true), -8_900);
    a.aplicar(lanzado_id("bg1", "descripcion de bg", "opus", Some("tu1"), true), -8_800);
    a.aplicar(sub(true, Some("bg1"), Some("t"), -8_700), -8_700);
    llenar(&mut a, 63, true);
    assert!(a.bytes_detalle() <= dakd::almacen::TOPE_DETALLE_BYTES);
    let l = linea(&a, 1_000);
    assert!(l.iter().all(|e| e.texto.is_none() && e.descripcion.is_none() && e.modelo.is_none()), "el detalle de la antigua debía soltarse");
    let bg = el_subagente(&l, "bg1");
    assert!(bg.segundo_plano, "se perdió segundo_plano al acotar");
    assert_eq!(bg.fin_ms, None, "el de segundo plano sigue abierto");
}

#[test]
fn flujo_recorta_sin_fallar() {
    use dak_proto::{AccionAgente, ConteoHerramienta, FlujoSesion};
    use dakd::flujo::{serializar_acotado, TOPE_FLUJO};
    let pesado = |i: i64, pedido: bool| EventoLinea {
        ts_ms: i,
        tipo: if pedido { TipoEvento::Pedido } else { TipoEvento::Subagente },
        etiqueta: Some("t".repeat(96)),
        texto: Some(format!("p{i} ").repeat(30)),
        herramientas: (0..16).map(|h| ConteoHerramienta { nombre: format!("herramienta-{h}-{}", "x".repeat(30)), n: 9 }).collect(),
        descripcion: Some("d".repeat(300)),
        resultado: Some(format!("r{i} ").repeat(100)),
        acciones: (0..8).map(|h| AccionAgente { herramienta: "Bash".into(), texto: Some(format!("acci\u{f3}n {h} ").repeat(30)) }).collect(),
        ..Default::default()
    };
    let linea: Vec<_> = (0..60).map(|i| pesado(i, i % 6 == 0)).collect();
    let f = FlujoSesion { session_id: "s".into(), linea };
    assert!(serde_json::to_vec(&f).unwrap().len() > TOPE_FLUJO, "la prueba necesita pasarse del tope");
    let b = serializar_acotado(f.clone(), TOPE_FLUJO);
    assert!(b.len() <= TOPE_FLUJO, "{} bytes", b.len());
    let r: FlujoSesion = serde_json::from_slice(&b).unwrap();
    assert_eq!(r.session_id, "s");
    assert_eq!(r.linea.last().unwrap().ts_ms, 59, "lo más reciente se conserva");
    // Primero se pierden resultados y acciones de lo más antiguo, no los turnos.
    let sin_acciones = r.linea.iter().take_while(|e| e.acciones.is_empty()).count();
    assert!(sin_acciones > 0 && r.linea.last().unwrap().acciones.len() == 8);
    // Con un tope diminuto tampoco falla: se queda con lo último, siempre válido.
    for tope in [20_000, 3_000, 700, 10] {
        let b = serializar_acotado(f.clone(), tope);
        assert!(b.len() <= tope.max(60), "tope {tope}: {} bytes", b.len());
        let r: FlujoSesion = serde_json::from_slice(&b).unwrap();
        assert_eq!(r.session_id, "s");
    }
    // Si cabe, no se toca.
    let chica = FlujoSesion { session_id: "s".into(), linea: vec![pesado(1, true)] };
    assert_eq!(serializar_acotado(chica.clone(), TOPE_FLUJO), serde_json::to_vec(&chica).unwrap());
}

const MIN30: i64 = 30 * 60 * 1000;

#[test]
fn el_contador_sale_de_los_eventos_abiertos() {
    let mut a = nuevo();
    a.aplicar(sub(true, Some("a"), Some("t"), 100), 100);
    a.aplicar(sub(true, Some("b"), Some("t"), 110), 110);
    assert_eq!(activos(&a, 200), 2);
    a.aplicar(sub_fin("a", "t", 300, None), 300);
    assert_eq!(activos(&a, 400), 1);
    // Un fin sin su inicio (el evento ya no está) no deja el contador en negativo ni inventa uno.
    a.aplicar(sub_fin("zzz", "otro", 500, None), 500);
    assert_eq!(activos(&a, 600), 1);
}

#[test]
fn stop_perdido_por_cola_llena() {
    // El SubagentStop de un subagente de primer plano se perdió (cola llena): el Stop de la sesión lo cierra.
    let mut a = nuevo();
    a.aplicar(pedido(100), 100);
    a.aplicar(sub(true, Some("a1"), Some("t"), 200), 200);
    assert_eq!(activos(&a, 300), 1);
    a.aplicar(parada(), 5000);
    let e = el_subagente(&linea(&a, 5100), "a1");
    assert_eq!((e.fin_ms, e.sin_cierre), (Some(5000), true));
    assert_eq!(activos(&a, 5100), 0, "el contador se recalcula desde los eventos abiertos");
    // Uno cerrado como debe no se señala.
    a.aplicar(sub(true, Some("a2"), Some("t"), 6000), 6000);
    a.aplicar(sub_fin("a2", "t", 6100, Some("ok")), 6100);
    a.aplicar(parada(), 6200);
    assert!(!el_subagente(&linea(&a, 6300), "a2").sin_cierre);
}

#[test]
fn stop_perdido_por_interrupcion() {
    // El usuario interrumpe: no hay Stop (ni SubagentStop). El siguiente pedido cierra el de primer plano.
    let mut a = nuevo();
    a.aplicar(pedido(100), 100);
    a.aplicar(sub(true, Some("a1"), Some("t"), 200), 200);
    a.aplicar(pedido(10_000), 10_000);
    let e = el_subagente(&linea(&a, 10_100), "a1");
    assert_eq!((e.fin_ms, e.sin_cierre), (Some(10_000), true));
    assert_eq!(activos(&a, 10_100), 0);
}

#[test]
fn los_de_segundo_plano_sobreviven_al_stop_y_al_pedido_y_cierran_con_su_stop() {
    let mut a = nuevo();
    a.aplicar(pedido(100), 100);
    a.aplicar(llamada_id(Some("t"), "bg", None, Some("tu1"), true), 150);
    a.aplicar(lanzado_id("bg1", "bg", "m", Some("tu1"), true), 160);
    a.aplicar(sub(true, Some("bg1"), Some("t"), 200), 200);
    a.aplicar(sub(true, Some("fg1"), Some("t"), 210), 210);
    a.aplicar(parada(), 5000);
    let l = linea(&a, 5100);
    assert_eq!(el_subagente(&l, "bg1").fin_ms, None, "el de segundo plano sigue");
    assert_eq!(el_subagente(&l, "fg1").fin_ms, Some(5000));
    assert_eq!(activos(&a, 5100), 1);
    a.aplicar(pedido(20_000), 20_000);
    assert_eq!(el_subagente(&linea(&a, 20_100), "bg1").fin_ms, None);
    a.aplicar(sub_fin("bg1", "t", 30_000, Some("listo")), 30_000);
    let e = el_subagente(&linea(&a, 30_100), "bg1");
    assert_eq!((e.fin_ms, e.sin_cierre, e.resultado.as_deref()), (Some(30_000), false, Some("listo")));
    assert_eq!(activos(&a, 30_100), 0);
}

#[test]
fn el_de_segundo_plano_sin_noticias_se_cierra_a_los_30_minutos() {
    let mut a = nuevo();
    // La sesión sigue viva para `claude agents` (si no, caduca a los 10 minutos).
    a.fijar_vivas(vec![dakd::almacen::SesionViva { session_id: S.into(), cwd: "/x".into(), nombre: None, ocupada: true, pid: None }], 0);
    a.aplicar(lanzado_id("bg1", "bg", "m", None, true), 100);
    a.aplicar(sub(true, Some("bg1"), Some("t"), 1000), 1000);
    a.aplicar(herr(Some("bg1"), "Bash", Some("ls")), 60_000); // actividad suya
    assert_eq!(activos(&a, 60_000 + MIN30 - 1), 1);
    assert_eq!(el_subagente(&linea(&a, 60_000 + MIN30 - 1), "bg1").fin_ms, None);
    // Pasados 30 minutos sin ningún evento suyo, se ve cerrado (y «sin cierre») aunque no llegue nada más.
    let tarde = 60_000 + MIN30 + 1;
    let e = el_subagente(&linea(&a, tarde), "bg1");
    assert_eq!((e.fin_ms, e.sin_cierre), (Some(60_000), true));
    assert_eq!(activos(&a, tarde), 0);
    // Y también queda cerrado de verdad cuando llega cualquier cambio.
    a.aplicar(act(Actividad::Trabajando), tarde);
    assert_eq!(el_subagente(&linea(&a, tarde), "bg1").fin_ms, Some(60_000));
}

#[test]
fn session_start_reinicia_todo() {
    let mut a = nuevo();
    a.aplicar(pedido(100), 100);
    a.aplicar(llamada(Some("t"), "pendiente", None), 150);
    a.aplicar(lanzado_id("bg1", "bg", "m", None, true), 160);
    a.aplicar(sub(true, Some("bg1"), Some("t"), 200), 200);
    a.aplicar(sub(true, Some("fg1"), Some("t"), 210), 210);
    a.aplicar(inicio(), 9000);
    let l = linea(&a, 9100);
    assert!(el_subagente(&l, "bg1").sin_cierre && el_subagente(&l, "fg1").sin_cierre);
    assert_eq!(activos(&a, 9100), 0);
    // Las llamadas y lanzamientos pendientes se olvidan: el siguiente subagente no hereda la tarea de uno que nunca llegó.
    a.aplicar(sub(true, Some("nuevo"), Some("t"), 9500), 9500);
    assert_eq!(el_subagente(&linea(&a, 9600), "nuevo").descripcion, None);
}

#[test]
fn la_llamada_que_no_arranca_no_descoloca_a_las_siguientes() {
    let mut a = nuevo();
    // Una llamada (permiso denegado, hook que bloquea...) que termina sin subagente.
    a.aplicar(llamada_id(Some("t"), "huerfana", None, Some("tu-1"), false), 100);
    a.aplicar(Cambio::LlamadaTerminada { session_id: S.into(), tool_use_id: Some("tu-1".into()), descripcion: Some("huerfana".into()) }, 150);
    a.aplicar(llamada_id(Some("t"), "buena", None, Some("tu-2"), false), 200);
    a.aplicar(sub(true, Some("a1"), Some("t"), 300), 300);
    assert_eq!(el_subagente(&linea(&a, 400), "a1").descripcion.as_deref(), Some("buena"));
}

#[test]
fn las_llamadas_de_primer_plano_caducan_con_el_siguiente_pedido() {
    let mut a = nuevo();
    a.aplicar(pedido(100), 100);
    a.aplicar(llamada_id(Some("t"), "vieja", None, Some("tu-1"), false), 150);
    a.aplicar(llamada_id(Some("t"), "en segundo plano", None, Some("tu-2"), true), 160);
    a.aplicar(pedido(10_000), 10_000); // la de primer plano no arrancó nunca: se olvida
    a.aplicar(sub(true, Some("a1"), Some("t"), 10_500), 10_500);
    assert_eq!(el_subagente(&linea(&a, 10_600), "a1").descripcion.as_deref(), Some("en segundo plano"), "la de segundo plano sigue esperando");
}

#[test]
fn la_llamada_caduca_a_los_60_s_sin_arrancar() {
    let mut a = nuevo();
    a.aplicar(llamada(Some("t"), "huerfana", None), 1000);
    a.aplicar(llamada(Some("t"), "buena", None), 70_000); // otra llamada 69 s después
    a.aplicar(sub(true, Some("a1"), Some("t"), 70_500), 70_500);
    assert_eq!(el_subagente(&linea(&a, 70_600), "a1").descripcion.as_deref(), Some("buena"));
    // Dentro de los 60 s sigue valiendo.
    a.aplicar(llamada(Some("u"), "reciente", None), 100_000);
    a.aplicar(sub(true, Some("a2"), Some("u"), 130_000), 130_000);
    assert_eq!(el_subagente(&linea(&a, 130_100), "a2").descripcion.as_deref(), Some("reciente"));
}

#[test]
fn las_llamadas_se_emparejan_en_orden_de_llegada() {
    // Misma clase, sin ids que las distingan: la primera llamada es de la primera que arranca (FIFO, no LIFO).
    let mut a = nuevo();
    a.aplicar(llamada(Some("t"), "primera", None), 100);
    a.aplicar(llamada(Some("t"), "segunda", None), 110);
    a.aplicar(llamada(Some("t"), "tercera", None), 120);
    for (i, id) in ["x1", "x2", "x3"].iter().enumerate() {
        a.aplicar(sub(true, Some(id), Some("t"), 200 + i as i64), 200 + i as i64);
    }
    let l = linea(&a, 300);
    let d = |id: &str| el_subagente(&l, id).descripcion.unwrap();
    assert_eq!((d("x1").as_str(), d("x2").as_str(), d("x3").as_str()), ("primera", "segunda", "tercera"));
}

#[test]
fn acotar_detalle_no_borra_el_estado_solo_los_textos() {
    use dakd::almacen::TOPE_DETALLE_BYTES;
    let mut a = nuevo();
    // La sesión más antigua: costo de la sesión, un pedido con texto y un subagente en segundo plano.
    let t0 = -100_000;
    a.aplicar(Cambio::Uso { session_id: S.into(), cwd: None, modelo: None, contexto_pct: None, contexto_tokens: None, costo_usd: Some(1.25), limite_5h: None, limite_7d: None, panel: None }, t0);
    a.aplicar(pedido_con(t0 + 10, "TEXTO-DEL-PEDIDO"), t0 + 10);
    a.aplicar(llamada_id(Some("t"), "TAREA-BG", Some("opus"), Some("tu1"), true), t0 + 20);
    a.aplicar(lanzado_id("bg1", "TAREA-BG", "opus", Some("tu1"), true), t0 + 30);
    a.aplicar(sub(true, Some("bg1"), Some("t"), t0 + 40), t0 + 40);
    a.aplicar(herr(Some("bg1"), "Bash", Some("ls")), t0 + 50);
    let antes = linea(&a, t0 + 60);
    assert!(el_subagente(&antes, "bg1").segundo_plano);
    assert_eq!(antes[0].costo_base, Some(1.25));
    // 63 sesiones más, hasta pasar el tope global del detalle: se descarta el de la más antigua.
    llenar(&mut a, 63, true);
    assert!(a.bytes_detalle() <= TOPE_DETALLE_BYTES);
    let despues = a.flujo(S, 300_000).expect("la sesión sigue").linea;
    assert!(despues.iter().all(|e| e.texto.is_none() && e.descripcion.is_none() && e.acciones.is_empty()), "los textos se quitan: {despues:?}");
    // Pero el estado sigue: el segundo plano, el costo de partida y el último aviso del subagente.
    let bg = el_subagente(&despues, "bg1");
    assert!(bg.segundo_plano, "perdió segundo_plano");
    assert_eq!(bg.ultimo_ms, t0 + 50, "perdió ultimo_ms");
    assert_eq!(despues[0].costo_base, Some(1.25), "perdió costo_base");
    // Y sigue contando como subagente activo (si perdiera segundo_plano se cerraría con el Stop).
    a.aplicar(parada(), 300_000);
    assert_eq!(el_subagente(&a.flujo(S, 300_100).unwrap().linea, "bg1").fin_ms, None);
}

#[test]
fn un_pedido_nuevo_sin_stop_cierra_el_anterior() {
    let mut a = nuevo();
    a.aplicar(pedido_con(1_000, "uno"), 1_000);
    // Sin Stop de por medio (se interrumpió): el segundo pedido llega mucho después de la fusión.
    a.aplicar(pedido_con(20_000, "dos"), 20_000);
    let l = linea(&a, 20_100);
    assert_eq!((l[0].texto.as_deref(), l[0].fin_ms), (Some("uno"), Some(20_000)), "el primero acaba donde empieza el segundo");
    assert_eq!((l[1].texto.as_deref(), l[1].fin_ms), (Some("dos"), None));
}

#[test]
fn session_start_olvida_las_llamadas_y_lanzamientos_pendientes() {
    let mut a = nuevo();
    // Una llamada y un lanzamiento que nunca arrancaron.
    a.aplicar(llamada(Some("t"), "LLAMADA-QUE-NUNCA-LLEGO", None), 100);
    a.aplicar(lanzado_id("fantasma", "LANZADO-QUE-NUNCA-LLEGO", "m", None, true), 110);
    a.aplicar(inicio(), 200);
    // El siguiente subagente del mismo tipo (o con el id del lanzado) no hereda nada.
    a.aplicar(sub(true, Some("nuevo"), Some("t"), 300), 300);
    a.aplicar(sub(true, Some("fantasma"), Some("x"), 310), 310);
    let l = linea(&a, 400);
    assert_eq!(el_subagente(&l, "nuevo").descripcion, None);
    let f = el_subagente(&l, "fantasma");
    assert_eq!((f.descripcion, f.segundo_plano), (None, false));
}

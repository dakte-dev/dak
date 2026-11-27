//! Todo texto que llega de fuera al almacén tiene tope: una entrada enorme no hincha la memoria
//! ni el JSON del Estado.

use dak_proto::TipoEvento;
use dakd::almacen::{Almacen, Umbrales};
use dakd::fuentes::{agentes, espacios, hooks, otlp, statusline, Cambio};
use serde_json::{json, Value};

const T: i64 = 1_700_000_000_000;

fn enorme(c: char) -> String {
    std::iter::repeat(c).take(1_000_000).collect()
}

/// Mucho mayor que cualquier tope, pero barato de repetir miles de veces.
fn grande(c: char) -> String {
    std::iter::repeat(c).take(4_000).collect()
}

/// Con controles al principio y en medio, para comprobar que se quitan antes de contar.
fn sucio(c: char) -> String {
    format!("\u{1b}[31m{}\u{7}{}", enorme(c), "\u{85}fin")
}

fn n_chars(s: &str) -> usize {
    s.chars().count()
}

fn sin_controles(s: &str) -> bool {
    !s.chars().any(char::is_control)
}

fn hook(v: Value) -> Vec<Cambio> {
    hooks::interpretar_en(v.to_string().as_bytes(), T).unwrap()
}

#[test]
fn textos_largos_se_recortan() {
    // Hooks: agent_type, agent_id, nombre de skill, session_id y cwd.
    let r = hook(json!({"hook_event_name": "SubagentStart", "session_id": sucio('s'), "agent_type": sucio('é'), "agent_id": sucio('i')}));
    let Cambio::Subagente { session_id, agente_id, tipo, .. } = &r[0] else { panic!("{r:?}") };
    let (tipo, agente_id) = (tipo.as_ref().unwrap(), agente_id.as_ref().unwrap());
    assert_eq!((n_chars(tipo), n_chars(agente_id)), (96, 96));
    assert!(n_chars(session_id) <= 128 && sin_controles(session_id) && sin_controles(tipo) && sin_controles(agente_id));

    let r = hook(json!({"hook_event_name": "PreToolUse", "session_id": "s", "cwd": sucio('/'), "tool_name": "Skill", "tool_input": {"skill": sucio('k')}}));
    let Cambio::Actividad { cwd, .. } = &r[0] else { panic!() };
    assert_eq!(n_chars(cwd.as_ref().unwrap()), 256);
    let Cambio::Skill { nombre, .. } = &r[1] else { panic!() };
    assert_eq!(n_chars(nombre), 96);

    let r = hook(json!({"hook_event_name": "UserPromptExpansion", "session_id": "s", "expansion_type": "slash_command", "command_name": sucio('c')}));
    let Cambio::Skill { nombre, .. } = &r[0] else { panic!() };
    assert_eq!(n_chars(nombre), 96);

    // OTLP: session.id y agent.name.
    let cuerpo = json!({"resourceMetrics": [{"resource": {"attributes": []}, "scopeMetrics": [{"metrics": [{
        "name": "claude_code.cost.usage", "sum": {"aggregationTemporality": 1, "dataPoints": [{"asDouble": 1.0, "attributes": [
            {"key": "session.id", "value": {"stringValue": sucio('o')}},
            {"key": "agent.name", "value": {"stringValue": sucio('a')}}]}]}}]}]}]});
    let r = otlp::interpretar(cuerpo.to_string().as_bytes()).unwrap();
    let Cambio::Tokens { session_id, agente, .. } = &r[0] else { panic!() };
    assert!(n_chars(session_id) <= 128 && sin_controles(session_id));
    assert_eq!(n_chars(agente.as_ref().unwrap()), 96);

    // Status line: session_id, cwd y modelo.
    let r = statusline::interpretar(json!({"session_id": sucio('s'), "cwd": sucio('d'), "model": {"display_name": sucio('m')}}).to_string().as_bytes()).unwrap();
    let Cambio::Uso { session_id, cwd, modelo, .. } = r else { panic!() };
    assert!(n_chars(&session_id) <= 128);
    assert_eq!((n_chars(cwd.as_ref().unwrap()), n_chars(modelo.as_ref().unwrap())), (256, 96));

    // claude agents.
    let r = agentes::interpretar(json!([{"kind": "interactive", "sessionId": sucio('v'), "cwd": sucio('w'), "name": sucio('n'), "status": "busy"}]).to_string().as_bytes()).unwrap();
    assert!(n_chars(&r[0].session_id) <= 128 && n_chars(&r[0].cwd) == 256 && n_chars(r[0].nombre.as_ref().unwrap()) == 96);

    // espacios.listar: nombres, rutas, avisos.
    let aviso = json!({"texto": sucio('x'), "nivel": "info", "fecha": sucio('f')});
    let r = espacios::interpretar(
        json!({"version": 1, "proyectos": [{"slug": sucio('p'), "nombre": sucio('q'), "workspace": sucio('/'), "repos": [sucio('r')], "ultimo_cierre": sucio('u'), "avisos": [aviso]}]}).to_string().as_bytes(),
    )
    .unwrap();
    let e = &r[0];
    assert_eq!((n_chars(&e.slug), n_chars(&e.nombre)), (96, 96));
    assert_eq!((n_chars(e.workspace.as_ref().unwrap()), n_chars(&e.repos[0])), (256, 256));
    assert!(n_chars(e.ultimo_cierre.as_ref().unwrap()) <= 64);
    assert_eq!(n_chars(&e.avisos[0].texto), 256);
    assert!(n_chars(e.avisos[0].fecha.as_ref().unwrap()) <= 64 && sin_controles(&e.avisos[0].texto));
}

#[test]
fn estado_acotado_con_entradas_enormes() {
    let mut a = Almacen::new(Umbrales::default());
    let mut t = T;
    // 64 sesiones, cada una con muchos eventos de 4 KB por texto.
    for s in 0..64 {
        let id = format!("{s:03}{}", grande('s'));
        let cwd = grande('/');
        let aplicar = |a: &mut Almacen, c: Vec<Cambio>, t: i64| c.into_iter().for_each(|c| a.aplicar(c, t));
        aplicar(&mut a, vec![statusline::interpretar(json!({"session_id": id, "cwd": cwd, "model": {"display_name": grande('m')}}).to_string().as_bytes()).unwrap()], t);
        for e in 0..70 {
            t += 3_000; // más de la fusión de pedidos
            let tipo = format!("{e:02}{}", grande('é'));
            aplicar(&mut a, hook(json!({"hook_event_name": "SubagentStart", "session_id": id, "agent_type": tipo, "agent_id": format!("{e:02}{}", grande('i'))})), t);
            aplicar(&mut a, hook(json!({"hook_event_name": "UserPromptExpansion", "session_id": id, "expansion_type": "slash_command", "command_name": format!("{e:02}{}", grande('k'))})), t);
            let o = json!({"resourceMetrics": [{"resource": {"attributes": []}, "scopeMetrics": [{"metrics": [{
                "name": "claude_code.cost.usage", "sum": {"aggregationTemporality": 1, "dataPoints": [{"asDouble": 1.0, "attributes": [
                    {"key": "session.id", "value": {"stringValue": id}},
                    {"key": "agent.name", "value": {"stringValue": format!("{e:02}{}", grande('a'))}}]}]}}]}]}]});
            aplicar(&mut a, otlp::interpretar(o.to_string().as_bytes()).unwrap(), t);
        }
    }
    let vivas = agentes::interpretar(json!([{"kind": "interactive", "sessionId": grande('v'), "cwd": grande('w'), "name": grande('n'), "status": "busy"}]).to_string().as_bytes()).unwrap();
    a.fijar_vivas(vivas, t);
    let proyectos: Vec<Value> = (0..40)
        .map(|i| json!({"slug": format!("{i}{}", grande('p')), "nombre": grande('q'), "workspace": grande('/'), "repos": (0..100).map(|_| grande('r')).collect::<Vec<_>>(),
            "ultimo_cierre": grande('u'), "avisos": (0..100).map(|_| json!({"texto": grande('x'), "nivel": "info", "fecha": grande('f')})).collect::<Vec<_>>()}))
        .collect();
    a.fijar_espacios(espacios::interpretar(json!({"version": 1, "proyectos": proyectos}).to_string().as_bytes()).unwrap());

    let estado = a.estado(t);
    let json = serde_json::to_string(&estado).unwrap();
    assert!(json.len() < 2_000_000, "el Estado ocupa {} bytes", json.len());
    // Y la línea sigue limitada a sus 60 eventos.
    let max_linea = estado.espacios.iter().flat_map(|e| &e.sesiones).chain(&estado.sin_espacio).map(|s| s.linea.len()).max().unwrap();
    assert_eq!(max_linea, 60);
    assert!(estado.sin_espacio.iter().any(|s| s.linea.iter().any(|e| e.tipo == TipoEvento::Subagente)));
}

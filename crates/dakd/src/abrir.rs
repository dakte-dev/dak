//! Apertura de un proyecto pedido por la ventana: arma `cwd` y `argv` con la configuración del demonio.

use std::time::Duration;

use dak_proto::Estado;
use dak_trama::PedidoAbrir;

use crate::{comando, conversaciones::es_uuid, proyectos::{self, Proyecto}};

/// Tiempo máximo del `--dry-run` de la plantilla de abrir.
const LIMITE_DRY_RUN: Duration = Duration::from_secs(5);
/// Una línea de comando más larga que esto no es la que se espera.
const MAX_LINEA: usize = 8192;

/// Entrecomilla un argumento para el shell. Solo queda sin comillas lo que se compone de una lista
/// blanca estricta; `=` y `~` no están en ella (zsh expande `=cmd` y `~` al inicio de palabra).
pub fn entrecomillar(a: &str) -> String {
    let seguro = !a.is_empty() && a.chars().all(|c| c.is_ascii_alphanumeric() || "_-./:@+".contains(c));
    if seguro {
        a.to_string()
    } else {
        format!("'{}'", a.replace('\'', r"'\''"))
    }
}

/// Comando completo de una línea que imprime la plantilla de abrir con `--dry-run` (`cd "<ws>" && ...
/// claude ...`). Para retomar una conversación se le añade `--resume`, así que se exige la forma
/// esperada: exactamente una línea, que lance ` claude ` y que no traiga ya `--continue`/`--resume`.
/// Si la orden de abrir falla, tarda o cambia de forma, no hay retomar (abrir normal sigue funcionando).
pub fn linea_abrir(abrir: &[String], slug: &str) -> Result<String, String> {
    // Forma inesperada = el formato de la orden de abrir cambió (`FormatoCambio`); un fallo al ejecutarlo
    // (error, tiempo agotado) es pasajero: otro texto, para que quien llama no lo confunda.
    let no = |m: &str| format!("retomar no disponible: {m}");
    let ahora = |m: &str| format!("retomar no disponible ahora: {m}");
    let mut argv: Vec<String> = abrir.iter().map(|a| a.replace("{slug}", slug)).collect();
    argv.push("--dry-run".to_string());
    let salida = comando::correr(&argv, LIMITE_DRY_RUN).map_err(|e| ahora(&e))?;
    let texto = String::from_utf8(salida).map_err(|_| no("la salida no es texto"))?;
    let linea = texto.trim_end_matches(['\n', '\r']);
    if linea.trim().is_empty() || linea.contains(['\n', '\0']) {
        return Err(no("el dry-run no imprime una sola línea"));
    }
    if linea.len() > MAX_LINEA {
        return Err(no("la línea del dry-run es demasiado larga"));
    }
    if !linea.contains(" claude ") {
        return Err(no("el dry-run no lanza claude"));
    }
    if linea.contains("--continue") || linea.contains("--resume") {
        return Err(no("el comando ya retoma una conversación"));
    }
    // `--resume` se añade al final: nada de lo que siga a ` claude ` puede encadenar otro comando,
    // redirigir ni sustituir (si no, el `--resume` caería en otro programa).
    let tras = linea.rsplit_once(" claude ").map_or("", |(_, t)| t);
    if tras.contains(['|', ';', '&', '>', '<', '`']) || tras.contains("$(") {
        return Err(no("tras claude hay más de un comando"));
    }
    Ok(linea.to_string())
}

/// Si el pedido trae `proyecto`, devuelve el pedido con `cwd` (workspace del espacio, o `~`) y
/// `argv` = `<shell> -lic "<espacios.abrir con {slug}>"`. Sin `proyecto` lo devuelve igual.
pub fn resolver_proyecto_externo(mut p: PedidoAbrir, estado: &Estado, abrir: Option<&[String]>, shell: &str) -> Result<PedidoAbrir, String> {
    let Some(slug) = p.proyecto.clone() else {
        return if p.retomar.is_some() { Err("retomar necesita un proyecto".to_string()) } else { Ok(p) };
    };
    // El id va al shell: solo se acepta un uuid estricto, comprobado antes de ejecutar nada.
    if let Some(id) = p.retomar.as_deref().filter(|id| !es_uuid(id)) {
        return Err(format!("retomar: {id:?} no es un uuid"));
    }
    // Una conversación que ya tiene una sesión viva no se retoma otra vez (dos `claude` sobre el
    // mismo archivo se pisan); la ventana la enfoca en su pestaña.
    if let Some(id) = p.retomar.as_deref() {
        let viva = estado.espacios.iter().flat_map(|e| e.sesiones.iter()).chain(estado.sin_espacio.iter()).any(|s| s.session_id.eq_ignore_ascii_case(id));
        if viva {
            return Err("retomar: esa conversaci\u{f3}n ya est\u{e1} abierta".to_string());
        }
    }
    let esp = estado.espacios.iter().find(|e| e.slug == slug).ok_or_else(|| format!("el proyecto '{slug}' no existe"))?;
    let abrir = abrir.filter(|a| !a.is_empty()).ok_or("espacios.abrir está desactivado en la configuración")?;
    let comando = match p.retomar.as_deref() {
        Some(id) => format!("{} --resume {id}", linea_abrir(abrir, &slug)?),
        None => abrir.iter().map(|a| entrecomillar(&a.replace("{slug}", &slug))).collect::<Vec<_>>().join(" "),
    };
    p.cwd = Some(esp.workspace.clone().filter(|w| !w.is_empty()).unwrap_or_else(|| "~".to_string()));
    p.argv = Some(vec![shell.to_string(), "-lic".to_string(), comando]);
    Ok(p)
}

/// Como `resolver_proyecto_externo`, pero para los proyectos de la configuración (`[[proyecto]]`): `cwd` es la carpeta del
/// proyecto (debe existir) y `argv` ejecuta su orden de abrir o de retomar sin que el shell vea los argumentos.
pub fn resolver_proyecto(mut p: PedidoAbrir, estado: &Estado, proyectos: &[Proyecto], shell: &str) -> Result<PedidoAbrir, String> {
    let Some(slug) = p.proyecto.clone() else {
        return if p.retomar.is_some() { Err("retomar necesita un proyecto".to_string()) } else { Ok(p) };
    };
    if let Some(id) = p.retomar.as_deref().filter(|id| !es_uuid(id)) {
        return Err(format!("retomar: {id:?} no es un uuid"));
    }
    if let Some(id) = p.retomar.as_deref() {
        let viva = estado.espacios.iter().flat_map(|e| e.sesiones.iter()).chain(estado.sin_espacio.iter()).any(|s| s.session_id.eq_ignore_ascii_case(id));
        if viva {
            return Err("retomar: esa conversaci\u{f3}n ya est\u{e1} abierta".to_string());
        }
    }
    let proyecto = proyectos.iter().find(|x| x.slug == slug).ok_or_else(|| format!("el proyecto '{slug}' no existe"))?;
    let (cwd, argv) = match p.retomar.as_deref() {
        Some(id) => proyectos::orden_retomar(proyecto, id, shell)?,
        None => proyectos::orden_abrir(proyecto, shell)?,
    };
    p.cwd = Some(cwd);
    p.argv = Some(argv);
    Ok(p)
}

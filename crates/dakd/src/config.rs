//! Configuración de `dakd` (`~/.config/dak/config.toml`). Nunca falla: ante cualquier problema, valores por defecto.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::almacen::Umbrales;
use crate::proyectos::{self, CrudoProyecto, Proyecto};

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub puerto: u16,
    /// Orden externa que lista los espacios (JSON: ver docs/fuentes-externas.md); `None` = no hay. Solo se usa si
    /// no hay `[[proyecto]]`.
    pub espacios_listar: Option<Vec<String>>,
    /// Orden externa que abre un espacio de `espacios_listar` (`{slug}`); `None` = abrir desactivado.
    pub espacios_abrir: Option<Vec<String>>,
    pub agentes_listar: Vec<String>,
    /// Orden externa que lista los pedidos entre proyectos (JSON: ver docs/fuentes-externas.md); `None` = desactivado.
    pub pedidos_listar: Option<Vec<String>>,
    pub umbrales: Umbrales,
    pub cada_agentes_s: u64,
    pub cada_espacios_s: u64,
    /// Guarda los cuerpos recibidos en `<estado>/capturas/*.jsonl`.
    pub captura: bool,
    /// Ruta (de WSL) de `dak-win.exe`; `None` = la de siempre, con el usuario de Windows.
    pub ventana_exe: Option<String>,
    /// Comando para abrir una ruta en el editor (`{ruta}` y `{linea}`); `None` = desactivado.
    pub editor: Option<Vec<String>>,
    /// Carpeta de las conversaciones de Claude Code (solo se miden sus metadatos); `None` = desactivado.
    pub conversaciones_raiz: Option<PathBuf>,
    /// Carpeta `~/.claude`: de ella solo se leen `teams` y `tasks` (equipos de agentes nativos); `None` = desactivado.
    pub equipos_raiz: Option<PathBuf>,
    pub cada_equipos_s: u64,
    /// Medición automática diaria del espacio en disco (`[espacio] medir`). Pedirla desde la ventana funciona siempre.
    pub espacio_medir: bool,
    /// Carpetas fuera de `$HOME` que también se miden en «Otros» (`[espacio] carpetas_extra`; absolutas o con `~`; una `*` final
    /// vale como prefijo: `/var/tmp/x-*`). Vacío por defecto. Solo se miden: nunca se limpian.
    pub espacio_carpetas_extra: Vec<String>,
    /// Proyectos de `[[proyecto]]`. Si hay alguno, son la fuente de la barra; si no, `espacios_listar`.
    pub proyectos: Vec<Proyecto>,
    /// Etiqueta (plural) del grupo de proyectos en la ventana (`[ui] nombre_grupo`); `None` = «Proyectos».
    pub nombre_grupo: Option<String>,
    /// Orden que crea la tarjeta de revisión (`{slug}` y `{titulo}`; imprime el id); `None` = sin esa función.
    pub pedidos_crear: Option<Vec<String>>,
    /// Orden que añade la nota a la tarjeta (`{slug}`, `{id}` y `{nota}`); `None` = no se añade nota.
    pub pedidos_nota: Option<Vec<String>>,
    /// Archivo donde `dak instalar` escribe los hooks y la status line (`[instalar] archivo`); `None` = el de siempre.
    pub instalar_archivo: Option<String>,
    /// Archivo del que se leyó esta configuración (para releer los proyectos si cambia).
    pub ruta: Option<PathBuf>,
}

fn v(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

impl Default for Config {
    fn default() -> Self {
        Config {
            puerto: 47100,
            espacios_listar: None,
            espacios_abrir: None,
            agentes_listar: v(&["claude", "agents", "--json"]),
            pedidos_listar: None,
            umbrales: Umbrales::default(),
            cada_agentes_s: 5,
            cada_espacios_s: 30,
            captura: false,
            ventana_exe: None,
            editor: Some(v(&["code", "-g", "{ruta}:{linea}"])),
            conversaciones_raiz: std::env::var_os("HOME").filter(|h| !h.is_empty()).map(|h| PathBuf::from(h).join(".claude/projects")),
            equipos_raiz: std::env::var_os("HOME").filter(|h| !h.is_empty()).map(|h| PathBuf::from(h).join(".claude")),
            cada_equipos_s: 30,
            espacio_medir: true,
            espacio_carpetas_extra: Vec::new(),
            proyectos: Vec::new(),
            nombre_grupo: None,
            pedidos_crear: None,
            pedidos_nota: None,
            instalar_archivo: None,
            ruta: None,
        }
    }
}

#[derive(Deserialize, Default)]
struct Crudo {
    puerto: Option<u16>,
    captura: Option<bool>,
    editor: Option<Vec<String>>,
    #[serde(default)]
    espacios: CrudoEspacios,
    #[serde(default)]
    agentes: CrudoAgentes,
    #[serde(default)]
    pedidos: CrudoPedidos,
    #[serde(default)]
    alerta: CrudoAlerta,
    #[serde(default)]
    sondeo: CrudoSondeo,
    #[serde(default)]
    ventana: CrudoVentana,
    #[serde(default)]
    conversaciones: CrudoConversaciones,
    #[serde(default)]
    equipos: CrudoEquipos,
    #[serde(default)]
    espacio: CrudoEspacio,
    #[serde(default)]
    proyecto: Vec<CrudoProyecto>,
    #[serde(default)]
    ui: CrudoUi,
    #[serde(default)]
    instalar: CrudoInstalar,
}
#[derive(Deserialize, Default)]
struct CrudoInstalar {
    archivo: Option<String>,
}
#[derive(Deserialize, Default)]
struct CrudoUi {
    nombre_grupo: Option<String>,
}
#[derive(Deserialize, Default)]
struct CrudoEspacio {
    medir: Option<bool>,
    carpetas_extra: Option<Vec<String>>,
}
#[derive(Deserialize, Default)]
struct CrudoEquipos {
    raiz: Option<String>,
}
#[derive(Deserialize, Default)]
struct CrudoConversaciones {
    raiz: Option<String>,
}
#[derive(Deserialize, Default)]
struct CrudoVentana {
    exe: Option<String>,
}
#[derive(Deserialize, Default)]
struct CrudoEspacios {
    listar: Option<Vec<String>>,
    abrir: Option<Vec<String>>,
}
#[derive(Deserialize, Default)]
struct CrudoAgentes {
    listar: Option<Vec<String>>,
}
#[derive(Deserialize, Default)]
struct CrudoPedidos {
    listar: Option<Vec<String>>,
    crear: Option<Vec<String>>,
    nota: Option<Vec<String>>,
}
#[derive(Deserialize, Default)]
struct CrudoAlerta {
    contexto_pct: Option<f32>,
    contexto_tokens: Option<u64>,
}
#[derive(Deserialize, Default)]
struct CrudoSondeo {
    agentes_s: Option<u64>,
    espacios_s: Option<u64>,
    equipos_s: Option<u64>,
}

/// Un comando vacío (`[]`) desactiva el proveedor.
fn opcional(valor: Option<Vec<String>>, defecto: Option<Vec<String>>) -> Option<Vec<String>> {
    match valor {
        None => defecto,
        Some(l) if l.is_empty() => None,
        Some(l) => Some(l),
    }
}

/// Los proyectos y la etiqueta del grupo de un `config.toml`, sin tocar lo demás (para releerlos en caliente).
/// `None` si el archivo no se puede leer o no es un TOML válido: se conserva lo que había.
pub fn cargar_proyectos(ruta: &Path) -> Option<(Vec<Proyecto>, Option<String>)> {
    let texto = std::fs::read_to_string(ruta).ok()?;
    let c = toml::from_str::<Crudo>(&texto).ok()?;
    Some((proyectos::normalizar(c.proyecto, &home()), etiqueta(c.ui.nombre_grupo)))
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

/// Una etiqueta vacía o con solo espacios no cuenta; se quitan los controles y se recorta a 24 caracteres.
fn etiqueta(n: Option<String>) -> Option<String> {
    let n: String = n?.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(24).collect();
    (!n.is_empty()).then_some(n)
}

pub fn cargar(ruta: &Path) -> Config {
    let mut d = Config::default();
    d.ruta = Some(ruta.to_path_buf());
    let Ok(texto) = std::fs::read_to_string(ruta) else { return d };
    let Ok(c) = toml::from_str::<Crudo>(&texto) else { return d };
    Config {
        ruta: d.ruta.clone(),
        proyectos: proyectos::normalizar(c.proyecto, &home()),
        nombre_grupo: etiqueta(c.ui.nombre_grupo),
        instalar_archivo: c.instalar.archivo.filter(|a| !a.trim().is_empty()),
        pedidos_crear: c.pedidos.crear.filter(|l| !l.is_empty()),
        pedidos_nota: c.pedidos.nota.filter(|l| !l.is_empty()),
        puerto: c.puerto.unwrap_or(d.puerto),
        espacios_listar: opcional(c.espacios.listar, d.espacios_listar),
        espacios_abrir: opcional(c.espacios.abrir, d.espacios_abrir),
        agentes_listar: c.agentes.listar.filter(|l| !l.is_empty()).unwrap_or(d.agentes_listar),
        pedidos_listar: opcional(c.pedidos.listar, d.pedidos_listar),
        umbrales: Umbrales {
            contexto_pct: c.alerta.contexto_pct.unwrap_or(d.umbrales.contexto_pct),
            contexto_tokens: c.alerta.contexto_tokens.unwrap_or(d.umbrales.contexto_tokens),
        },
        cada_agentes_s: c.sondeo.agentes_s.unwrap_or(d.cada_agentes_s),
        cada_espacios_s: c.sondeo.espacios_s.unwrap_or(d.cada_espacios_s),
        captura: c.captura.unwrap_or(d.captura),
        ventana_exe: c.ventana.exe.filter(|e| !e.is_empty()),
        editor: opcional(c.editor, d.editor),
        // `raiz = ""` lo desactiva.
        conversaciones_raiz: match c.conversaciones.raiz {
            None => d.conversaciones_raiz,
            Some(r) if r.is_empty() => None,
            Some(r) => Some(PathBuf::from(r)),
        },
        equipos_raiz: match c.equipos.raiz {
            None => d.equipos_raiz,
            Some(r) if r.is_empty() => None,
            Some(r) => Some(PathBuf::from(r)),
        },
        cada_equipos_s: c.sondeo.equipos_s.unwrap_or(d.cada_equipos_s),
        espacio_medir: c.espacio.medir.unwrap_or(d.espacio_medir),
        espacio_carpetas_extra: c.espacio.carpetas_extra.unwrap_or_default().into_iter().map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect(),
    }
}

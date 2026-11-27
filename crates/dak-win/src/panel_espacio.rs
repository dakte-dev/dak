//! Panel «Espacio» (lista centrada, como «Retomar…» y «Ver lo que te espera»): máquina de
//! estados pura, sin GPUI. La ventana le pasa teclas y clics y ejecuta el `Efecto` que devuelve.
//!
//! Muestra cuánto queda en C: y en WSL, en qué se va el disco (grupos que mide `dakd`), deja liberar
//! lo que es seguro («Limpiar…», solo cachés regenerables, con casillas y confirmación) y ver qué pesa
//! dentro de un proyecto. Abierto, se queda con todas las teclas: ninguna llega al shell. Aquí no hay
//! nada que borre: la ventana solo pide; `dakd` ejecuta la herramienta de cada caché.

use std::collections::HashSet;

use dak_trama::{AvanceLimpieza, Disco, EstadoLimpieza, GrupoEspacio, RespuestaEspacio, RespuestaPesos, RespuestaRevision};

/// Por debajo de esto libre en C: el indicador pasa a ámbar.
pub const UMBRAL_ATENCION: u64 = 20 << 30;
/// Por debajo de esto libre en C: el indicador pasa a rojo.
pub const UMBRAL_CRITICO: u64 = 8 << 30;
/// Segundos que se espera «qué pesa» o la tarjeta antes de decir «no disponible ahora».
pub const ESPERA_LARGA_S: u64 = 90;
/// Cada cuántos segundos se piden las cifras baratas del indicador.
pub const CADA_INDICADOR_S: u64 = 60;
const MAX_FILAS_PESOS: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nivel {
    Normal,
    Atencion,
    Critico,
}

/// Color del indicador según lo que queda libre en C:.
pub fn nivel_disco(c_libre: Option<u64>) -> Nivel {
    match c_libre {
        Some(l) if l < UMBRAL_CRITICO => Nivel::Critico,
        Some(l) if l < UMBRAL_ATENCION => Nivel::Atencion,
        _ => Nivel::Normal,
    }
}

/// Tamaño legible con coma decimal: `32 GB`, `1,6 GB`, `340 MB`, `12 KB`.
pub fn tam(bytes: u64) -> String {
    const K: f64 = 1024.0;
    let b = bytes as f64;
    if b >= 10.0 * K * K * K {
        format!("{:.0} GB", b / (K * K * K))
    } else if b >= K * K * K {
        format!("{:.1} GB", b / (K * K * K)).replace('.', ",")
    } else if b >= K * K {
        format!("{:.0} MB", b / (K * K))
    } else {
        format!("{:.0} KB", b / K)
    }
}

/// `disco: C: 32 GB libres · WSL 119 GB`; sin `/mnt/c`, solo la mitad de WSL. `None` sin datos de WSL.
pub fn texto_indicador(d: &Disco) -> Option<String> {
    if d.wsl_total == 0 && d.c_libre.is_none() {
        return None;
    }
    let wsl = (d.wsl_total > 0).then(|| format!("WSL {}", tam(d.wsl_usado)));
    let c = d.c_libre.map(|l| format!("C: {} libres", tam(l)));
    Some(format!("disco: {}", [c, wsl].into_iter().flatten().collect::<Vec<_>>().join(" \u{b7} ")))
}

/// `hace un momento`, `hace 5 min`, `hace 2 h`, `hace 3 d`.
pub fn hace(ahora_s: i64, ts: i64) -> String {
    let d = ahora_s.saturating_sub(ts).max(0);
    match d {
        0..=59 => "hace un momento".to_string(),
        60..=3599 => format!("hace {} min", d / 60),
        3600..=86_399 => format!("hace {} h", d / 3600),
        _ => format!("hace {} d", d / 86_400),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Efecto {
    Nada,
    /// Pedir a dakd las cifras (`solo_disco`) o las cifras y la última medición.
    Pedir { solicitud: u32, solo_disco: bool },
    /// Lanzar una medición nueva (`Tipo::MedirEspacio`).
    Medir { solicitud: u32 },
    Cerrar,
    PedirPesos { solicitud: u32, slug: String },
    /// Limpiar estos ids (los de `ItemEspacio`; dakd solo acepta los que él midió).
    Limpiar { solicitud: u32, ids: Vec<String> },
    PedirRevision { solicitud: u32, slug: String },
    /// Abrir la carpeta del proyecto en el Explorador (el camino seguro de siempre: dakd traduce la ruta).
    AbrirCarpeta { slug: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Paso {
    id: String,
    nombre: String,
    estado: EstadoLimpieza,
    liberado: u64,
    detalle: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FilaLimpiar {
    id: String,
    nombre: String,
    bytes: u64,
    comando: Option<String>,
}

#[derive(Debug)]
enum Modo {
    Lista,
    /// Las filas se copian al abrir la confirmación y las casillas son un conjunto de IDS marcados (no posiciones): una
    /// medición nueva no puede reasignar una casilla a otra fila.
    ConfirmarLimpiar { filas: Vec<FilaLimpiar>, marcados: HashSet<String> },
    Limpiando { solicitud: u32, pasos: Vec<Paso>, fin: Option<(u64, Option<String>)> },
    Pesos { slug: String, nombre: String, solicitud: u32, datos: Option<RespuestaPesos>, sin_tiempo: bool },
    ConfirmarRevision { slug: String, nombre: String, total: u64 },
    Revision { slug: String, nombre: String, solicitud: u32, resultado: Option<RespuestaRevision>, sin_tiempo: bool },
}

/// Una línea de la vista: lo único que la parte GPUI tiene que dibujar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Linea {
    Titulo(String),
    Nota(String),
    /// `caja`: casilla (`Some(marcada)`) en la lista de limpiar. `nivel`: color del valor.
    Fila { texto: String, valor: String, seleccionable: Option<usize>, caja: Option<bool>, nivel: Nivel, detalle: Option<String> },
    Boton { texto: String, seleccionable: usize },
    Separador,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vista {
    pub titulo: String,
    pub lineas: Vec<Linea>,
    pub indice: usize,
    /// Índice (en `lineas`) de la línea seleccionable elegida: la ventana la mantiene a la vista al desplazar.
    pub linea_activa: Option<usize>,
    /// (tecla, qué hace) del pie.
    pub teclas: Vec<(&'static str, &'static str)>,
}

#[derive(Debug, Default)]
pub struct PanelEspacio {
    abierto: bool,
    modo: Option<Modo>,
    indice: usize,
    siguiente: u32,
    disco: Option<Disco>,
    grupos: Vec<GrupoEspacio>,
    medido_ts: Option<i64>,
    midiendo: bool,
    parcial: bool,
    error: Option<String>,
    /// Pidió «volver a medir» y aún no hay respuesta.
    pidiendo_medir: bool,
    /// Hay que desplazar la lista hasta la línea activa (cambió la selección o la pantalla).
    desplazar: bool,
    /// Aviso de la lista principal (p. ej. la confirmación se cerró porque cambió la medición); se quita con la siguiente tecla.
    aviso_lista: Option<String>,
    /// Hay una orden configurada para crear la tarjeta de revisión (`[pedidos] crear`): sin ella no se ofrece.
    revision: bool,
}

fn nombre_item_limpiable(g: &GrupoEspacio) -> Vec<&dak_trama::ItemEspacio> {
    g.items.iter().filter(|i| i.comando.is_some()).collect()
}

impl PanelEspacio {
    /// Fija si se ofrece «Pedir revisión» (depende de la configuración de dakd).
    pub fn fijar_revision(&mut self, disponible: bool) {
        self.revision = disponible;
        self.ajustar_indice();
    }

    pub fn abierto(&self) -> bool {
        self.abierto
    }

    /// Mientras esté abierto se queda con todas las teclas.
    pub fn consume_teclas(&self) -> bool {
        self.abierto
    }

    /// Las cifras de disco que se tienen (para el indicador de la barra de estado), incluso con el panel cerrado.
    pub fn disco(&self) -> Option<&Disco> {
        self.disco.as_ref()
    }

    pub fn siguiente_solicitud(&mut self) -> u32 {
        self.siguiente += 1;
        self.siguiente
    }

    /// ¿Hay que desplazar la lista hasta la línea activa? Devuelve `true` una sola vez por cambio de selección o de
    /// pantalla (así la rueda del ratón no se pisa en cada repintado).
    pub fn tomar_desplazamiento(&mut self) -> bool {
        std::mem::take(&mut self.desplazar)
    }

    fn firma(&self) -> (u8, usize) {
        let m = match &self.modo {
            None => 0,
            Some(Modo::Lista) => 1,
            Some(Modo::ConfirmarLimpiar { .. }) => 2,
            Some(Modo::Limpiando { .. }) => 3,
            Some(Modo::Pesos { .. }) => 4,
            Some(Modo::ConfirmarRevision { .. }) => 5,
            Some(Modo::Revision { .. }) => 6,
        };
        (m, self.indice)
    }

    /// Abre el panel y pide las cifras con la última medición.
    pub fn abrir(&mut self) -> Efecto {
        self.desplazar = true;
        self.abierto = true;
        self.modo = Some(Modo::Lista);
        self.indice = 0;
        Efecto::Pedir { solicitud: self.siguiente_solicitud(), solo_disco: false }
    }

    pub fn cerrar(&mut self) {
        self.abierto = false;
        self.modo = None;
    }

    /// Respuesta a `PedirEspacio`/`MedirEspacio` (o la que dakd empuja al terminar de medir). `true` si hay que repintar.
    pub fn recibir_espacio(&mut self, r: &RespuestaEspacio) -> bool {
        if let Some(e) = &r.error {
            self.error = Some(e.clone());
            self.pidiendo_medir = false;
            return self.abierto;
        }
        self.error = None;
        if r.disco.is_some() {
            self.disco = r.disco.clone();
        }
        // Una respuesta `solo_disco` no trae ni medición ni grupos: no borra lo que ya se tenía.
        if r.medido_ts.is_some() || r.midiendo || !r.grupos.is_empty() {
            // Con la confirmación de limpiar abierta, una medición DISTINTA la cierra: las filas ya no son las que se vieron.
            let cambio = self.medido_ts != r.medido_ts || self.midiendo != r.midiendo || self.grupos != r.grupos;
            if cambio && matches!(self.modo, Some(Modo::ConfirmarLimpiar { .. })) {
                self.modo = Some(Modo::Lista);
                self.indice = 0;
                self.desplazar = true;
                self.aviso_lista = Some("La medici\u{f3}n cambi\u{f3} mientras elegías: vuelve a abrir \u{ab}Limpiar\u{2026}\u{bb} para ver lo de ahora.".to_string());
            }
            self.grupos = r.grupos.clone();
            self.medido_ts = r.medido_ts;
            self.midiendo = r.midiendo;
            self.parcial = r.parcial;
            self.pidiendo_medir = false;
        }
        self.ajustar_indice();
        self.abierto
    }

    fn limpiables(&self) -> Vec<&dak_trama::ItemEspacio> {
        self.grupos.iter().find(|g| g.id == "limpiable").map(nombre_item_limpiable).unwrap_or_default()
    }

    fn proyectos(&self) -> Vec<(String, String, u64)> {
        let g = self.grupos.iter().find(|g| g.id == "proyectos");
        g.map(|g| g.items.iter().filter_map(|i| Some((i.slug.clone()?, i.nombre.clone(), i.bytes))).collect()).unwrap_or_default()
    }

    /// Seleccionables de la lista principal, en orden: «Volver a medir», «Limpiar…» (si hay algo) y los proyectos.
    fn hay_limpiar(&self) -> bool {
        !self.midiendo && !self.limpiables().is_empty()
    }

    fn n_seleccionables(&self) -> usize {
        match &self.modo {
            Some(Modo::Lista) => 1 + usize::from(self.hay_limpiar()) + self.proyectos().len(),
            Some(Modo::ConfirmarLimpiar { filas, .. }) => filas.len(),
            Some(Modo::Pesos { .. }) => 1 + usize::from(self.revision),
            _ => 0,
        }
    }

    fn ajustar_indice(&mut self) {
        let n = self.n_seleccionables();
        if n == 0 || self.indice >= n {
            self.indice = 0;
        }
    }

    /// Respuesta de `PedirPesos`.
    pub fn recibir_pesos(&mut self, r: &RespuestaPesos) -> bool {
        match self.modo.as_mut() {
            Some(Modo::Pesos { solicitud, datos, sin_tiempo, .. }) if *solicitud == r.solicitud => {
                *datos = Some(r.clone());
                *sin_tiempo = false;
                true
            }
            _ => false,
        }
    }

    /// Pasaron `ESPERA_LARGA_S` sin respuesta: se deja de «medir» y se dice que no está disponible.
    pub fn caducar(&mut self, solicitud: u32) -> bool {
        match self.modo.as_mut() {
            Some(Modo::Pesos { solicitud: s, datos, sin_tiempo, .. }) if *s == solicitud && datos.is_none() => {
                *sin_tiempo = true;
                true
            }
            Some(Modo::Revision { solicitud: s, resultado, sin_tiempo, .. }) if *s == solicitud && resultado.is_none() => {
                *sin_tiempo = true;
                true
            }
            _ => false,
        }
    }

    /// Un paso de la limpieza en curso (`Tipo::Limpieza`).
    pub fn recibir_limpieza(&mut self, a: &AvanceLimpieza) -> bool {
        let Some(Modo::Limpiando { solicitud, pasos, fin }) = self.modo.as_mut() else { return false };
        if *solicitud != a.solicitud {
            return false;
        }
        if a.estado == EstadoLimpieza::Fin {
            *fin = Some((a.liberado, a.detalle.clone()));
            return true;
        }
        let paso = Paso { id: a.id.clone(), nombre: if a.nombre.is_empty() { a.id.clone() } else { a.nombre.clone() }, estado: a.estado, liberado: a.liberado, detalle: a.detalle.clone() };
        match pasos.iter_mut().find(|p| p.id == a.id) {
            Some(p) => *p = paso,
            None => pasos.push(paso),
        }
        true
    }

    /// Respuesta de `PedirRevision`.
    pub fn recibir_revision(&mut self, r: &RespuestaRevision) -> bool {
        match self.modo.as_mut() {
            Some(Modo::Revision { solicitud, resultado, sin_tiempo, .. }) if *solicitud == r.solicitud => {
                *resultado = Some(r.clone());
                *sin_tiempo = false;
                true
            }
            _ => false,
        }
    }

    fn volver_a_lista(&mut self) -> Efecto {
        self.modo = Some(Modo::Lista);
        self.indice = 0;
        Efecto::Pedir { solicitud: self.siguiente_solicitud(), solo_disco: false }
    }

    /// Tecla con el panel abierto. Las flechas dan la vuelta; Enter acciona (un Enter mantenido, no).
    pub fn tecla(&mut self, key: &str, repetida: bool) -> Efecto {
        let antes = self.firma();
        self.aviso_lista = None;
        let e = self.tecla_interna(key, repetida);
        self.desplazar |= self.firma() != antes;
        e
    }

    fn tecla_interna(&mut self, key: &str, repetida: bool) -> Efecto {
        if !self.abierto {
            return Efecto::Nada;
        }
        let n = self.n_seleccionables();
        if matches!(key, "down" | "up") && n > 0 {
            self.indice = if key == "down" { (self.indice + 1) % n } else { (self.indice + n - 1) % n };
            return Efecto::Nada;
        }
        match self.modo.take() {
            Some(Modo::Lista) | None => {
                self.modo = Some(Modo::Lista);
                match key {
                    "escape" => {
                        self.cerrar();
                        Efecto::Cerrar
                    }
                    "enter" if !repetida => self.accionar(self.indice),
                    _ => Efecto::Nada,
                }
            }
            Some(Modo::ConfirmarLimpiar { filas, mut marcados }) => {
                let efecto = match key {
                    "escape" => return self.volver_a_lista(),
                    "space" => {
                        if let Some(f) = filas.get(self.indice) {
                            if !marcados.remove(&f.id) {
                                marcados.insert(f.id.clone());
                            }
                        }
                        Efecto::Nada
                    }
                    "enter" if !repetida => {
                        let ids: Vec<String> = filas.iter().filter(|f| marcados.contains(&f.id)).map(|f| f.id.clone()).collect();
                        if ids.is_empty() {
                            Efecto::Nada
                        } else {
                            let solicitud = self.siguiente_solicitud();
                            self.modo = Some(Modo::Limpiando { solicitud, pasos: vec![], fin: None });
                            return Efecto::Limpiar { solicitud, ids };
                        }
                    }
                    _ => Efecto::Nada,
                };
                self.modo = Some(Modo::ConfirmarLimpiar { filas, marcados });
                efecto
            }
            Some(Modo::Limpiando { solicitud, pasos, fin }) => match (key, fin.is_some()) {
                // La limpieza sigue en dakd aunque se cierre el panel.
                ("escape", false) => {
                    self.cerrar();
                    Efecto::Cerrar
                }
                ("escape" | "enter", true) if !(key == "enter" && repetida) => self.volver_a_lista(),
                _ => {
                    self.modo = Some(Modo::Limpiando { solicitud, pasos, fin });
                    Efecto::Nada
                }
            },
            Some(Modo::Pesos { slug, nombre, solicitud, datos, sin_tiempo }) => {
                let total = datos.as_ref().map_or(0, |d| d.total);
                match key {
                    "escape" => return self.volver_a_lista(),
                    "enter" if !repetida && self.indice == 0 => {
                        self.modo = Some(Modo::Pesos { slug: slug.clone(), nombre, solicitud, datos, sin_tiempo });
                        Efecto::AbrirCarpeta { slug }
                    }
                    "enter" if !repetida && self.revision => {
                        self.modo = Some(Modo::ConfirmarRevision { slug, nombre, total });
                        Efecto::Nada
                    }
                    _ => {
                        self.modo = Some(Modo::Pesos { slug, nombre, solicitud, datos, sin_tiempo });
                        Efecto::Nada
                    }
                }
            }
            Some(Modo::ConfirmarRevision { slug, nombre, total }) => match key {
                "escape" => {
                    let solicitud = self.siguiente_solicitud();
                    self.modo = Some(Modo::Pesos { slug: slug.clone(), nombre, solicitud, datos: None, sin_tiempo: false });
                    self.indice = 1;
                    Efecto::PedirPesos { solicitud, slug }
                }
                "enter" if !repetida => {
                    let solicitud = self.siguiente_solicitud();
                    self.modo = Some(Modo::Revision { slug: slug.clone(), nombre, solicitud, resultado: None, sin_tiempo: false });
                    Efecto::PedirRevision { solicitud, slug }
                }
                _ => {
                    self.modo = Some(Modo::ConfirmarRevision { slug, nombre, total });
                    Efecto::Nada
                }
            },
            Some(Modo::Revision { slug, nombre, solicitud, resultado, sin_tiempo }) => {
                let terminado = resultado.is_some() || sin_tiempo;
                if matches!(key, "escape" | "enter") && terminado && !(key == "enter" && repetida) {
                    let solicitud = self.siguiente_solicitud();
                    self.modo = Some(Modo::Pesos { slug: slug.clone(), nombre, solicitud, datos: None, sin_tiempo: false });
                    self.indice = 0;
                    return Efecto::PedirPesos { solicitud, slug };
                }
                self.modo = Some(Modo::Revision { slug, nombre, solicitud, resultado, sin_tiempo });
                Efecto::Nada
            }
        }
    }

    /// Enter sobre el seleccionable `i` de la lista principal.
    fn accionar(&mut self, i: usize) -> Efecto {
        let con_limpiar = self.hay_limpiar();
        if i == 0 {
            self.pidiendo_medir = true;
            return Efecto::Medir { solicitud: self.siguiente_solicitud() };
        }
        if con_limpiar && i == 1 {
            let filas: Vec<FilaLimpiar> = self.limpiables().iter().map(|i| FilaLimpiar { id: i.id.clone(), nombre: crate::saneado::sanear(&i.nombre, None), bytes: i.bytes, comando: i.comando.as_deref().map(|c| crate::saneado::sanear(c, None)) }).collect();
            let marcados = filas.iter().map(|f| f.id.clone()).collect();
            self.modo = Some(Modo::ConfirmarLimpiar { filas, marcados });
            self.indice = 0;
            return Efecto::Nada;
        }
        let k = i - 1 - usize::from(con_limpiar);
        let Some((slug, nombre, _)) = self.proyectos().into_iter().nth(k) else { return Efecto::Nada };
        let solicitud = self.siguiente_solicitud();
        self.modo = Some(Modo::Pesos { slug: slug.clone(), nombre, solicitud, datos: None, sin_tiempo: false });
        self.indice = 0;
        Efecto::PedirPesos { solicitud, slug }
    }

    /// Clic en el seleccionable `i` (botón o fila). En la lista de limpiar alterna la casilla.
    pub fn elegir(&mut self, i: usize) -> Efecto {
        let antes = self.firma();
        let e = self.elegir_interno(i);
        self.desplazar |= self.firma() != antes;
        e
    }

    fn elegir_interno(&mut self, i: usize) -> Efecto {
        if !self.abierto || i >= self.n_seleccionables() {
            return Efecto::Nada;
        }
        self.indice = i;
        if matches!(self.modo, Some(Modo::Lista)) {
            return self.accionar(i);
        }
        if matches!(self.modo, Some(Modo::Pesos { .. })) {
            return self.tecla_interna("enter", false);
        }
        if let Some(Modo::ConfirmarLimpiar { filas, marcados }) = self.modo.as_mut() {
            if let Some(f) = filas.get(i) {
                if !marcados.remove(&f.id) {
                    marcados.insert(f.id.clone());
                }
            }
        }
        Efecto::Nada
    }

    /// Cuánto se liberaría con las casillas marcadas.
    fn a_liberar(filas: &[FilaLimpiar], marcados: &HashSet<String>) -> u64 {
        filas.iter().filter(|f| marcados.contains(&f.id)).map(|f| f.bytes).sum()
    }

    pub fn vista(&self, ahora_s: i64) -> Option<Vista> {
        if !self.abierto {
            return None;
        }
        let modo = self.modo.as_ref()?;
        let nota = |t: &str| Linea::Nota(t.to_string());
        let fila = |texto: String, valor: String| Linea::Fila { texto, valor, seleccionable: None, caja: None, nivel: Nivel::Normal, detalle: None };
        let mut l: Vec<Linea> = Vec::new();
        let (titulo, teclas): (String, Vec<(&'static str, &'static str)>) = match modo {
            Modo::Lista => {
                self.lineas_lista(&mut l, ahora_s);
                ("Espacio".into(), vec![("\u{2191}\u{2193}", "elegir"), ("Enter", "abrir"), ("Esc", "cerrar")])
            }
            Modo::ConfirmarLimpiar { filas, marcados } => {
                l.push(nota("Dak solo ejecuta la herramienta de cada cach\u{e9}; no borra tus archivos."));
                for (k, f) in filas.iter().enumerate() {
                    l.push(Linea::Fila { texto: f.nombre.clone(), valor: tam(f.bytes), seleccionable: Some(k), caja: Some(marcados.contains(&f.id)), nivel: Nivel::Normal, detalle: f.comando.clone() });
                }
                l.push(Linea::Separador);
                let total = Self::a_liberar(filas, marcados);
                l.push(fila("Se liberar\u{e1}n unos".into(), tam(total)));
                ("Limpiar cach\u{e9}s".into(), vec![("\u{2191}\u{2193}", "elegir"), ("Espacio", "marcar"), ("Enter", "limpiar"), ("Esc", "cancelar")])
            }
            Modo::Limpiando { pasos, fin, .. } => {
                for p in pasos {
                    let (valor, nivel) = match p.estado {
                        EstadoLimpieza::Limpiando => ("limpiando\u{2026}".to_string(), Nivel::Normal),
                        EstadoLimpieza::Hecho => (format!("liber\u{f3} {}", tam(p.liberado)), Nivel::Normal),
                        EstadoLimpieza::Fallo => ("fall\u{f3}".to_string(), Nivel::Critico),
                        _ => ("omitido".to_string(), Nivel::Atencion),
                    };
                    l.push(Linea::Fila { texto: p.nombre.clone(), valor, seleccionable: None, caja: None, nivel, detalle: None });
                    // El motivo va en una nota que se ajusta al ancho (no en una línea que se corta): es lo que el usuario necesita leer.
                    if let Some(d) = &p.detalle {
                        l.push(Linea::Nota(crate::saneado::sanear(d, None))); // ya empieza por el nombre del programa
                    }
                }
                let teclas = match fin {
                    Some((total, detalle)) => {
                        l.push(Linea::Separador);
                        match detalle {
                            Some(d) => l.push(Linea::Nota(format!("No se pudo limpiar: {d}"))),
                            None => l.push(fila("Liberado en total".into(), tam(*total))),
                        }
                        vec![("Enter", "volver"), ("Esc", "volver")]
                    }
                    None => {
                        l.push(nota("Limpiando una por una\u{2026} puedes cerrar: sigue en segundo plano."));
                        vec![("Esc", "cerrar")]
                    }
                };
                ("Limpiando".into(), teclas)
            }
            Modo::Pesos { nombre, datos, sin_tiempo, .. } => {
                match datos {
                    None if *sin_tiempo => l.push(nota("No disponible ahora: dakd no contest\u{f3} a tiempo")),
                    None => l.push(nota("midiendo\u{2026}")),
                    Some(d) => {
                        if let Some(e) = &d.error {
                            l.push(Linea::Nota(format!("No se pudo medir: {}", crate::saneado::sanear(e, None))));
                        } else {
                            for i in d.items.iter().take(MAX_FILAS_PESOS) {
                                let ruta = crate::saneado::sanear(&i.ruta, None);
                                l.push(fila(if i.carpeta { format!("{ruta}/") } else { ruta }, tam(i.bytes)));
                            }
                            l.push(Linea::Separador);
                            l.push(fila("Total".into(), format!("{}{}", tam(d.total), if d.parcial { " (parcial)" } else { "" })));
                        }
                    }
                }
                l.push(Linea::Separador);
                l.push(Linea::Boton { texto: "Abrir carpeta".into(), seleccionable: 0 });
                if self.revision {
                    l.push(Linea::Boton { texto: "Pedir revisi\u{f3}n".into(), seleccionable: 1 });
                }
                (format!("Qu\u{e9} pesa en {nombre}"), if self.revision { vec![("\u{2191}\u{2193}", "elegir"), ("Enter", "abrir"), ("Esc", "volver")] } else { vec![("Enter", "abrir"), ("Esc", "volver")] })
            }
            Modo::ConfirmarRevision { nombre, total, .. } => {
                l.push(Linea::Nota(format!("Dak crear\u{e1} para {nombre} la tarjeta \u{ab}Revisar qu\u{e9} archivos grandes se pueden borrar ({})\u{bb}, con la lista de lo que m\u{e1}s pesa.", tam(*total))));
                l.push(Linea::Nota(format!("No se borra nada: {nombre} decide qu\u{e9} revisar.")));
                (format!("Pedir a {nombre} que lo revise"), vec![("Enter", "pedir"), ("Esc", "cancelar")])
            }
            Modo::Revision { nombre, resultado, sin_tiempo, .. } => {
                let teclas = match resultado {
                    None if *sin_tiempo => {
                        l.push(nota("No disponible ahora: dakd no contest\u{f3} a tiempo"));
                        vec![("Esc", "volver")]
                    }
                    None => {
                        l.push(nota("creando la tarjeta\u{2026}"));
                        vec![]
                    }
                    Some(r) => {
                        match (&r.tarjeta, &r.error) {
                            (Some(t), _) => l.push(Linea::Nota(format!("Tarjeta {} creada en {nombre}.", crate::saneado::sanear(t, None)))),
                            (None, Some(e)) => l.push(Linea::Nota(format!("No se pudo crear la tarjeta: {}", crate::saneado::sanear(e, None)))),
                            (None, None) => l.push(nota("No se pudo crear la tarjeta.")),
                        }
                        if let Some(a) = &r.aviso {
                            l.push(Linea::Nota(crate::saneado::sanear(a, None)));
                        }
                        vec![("Enter", "volver"), ("Esc", "volver")]
                    }
                };
                (format!("Pedir a {nombre} que lo revise"), teclas)
            }
        };
        let linea_activa = l.iter().position(|x| match x {
            Linea::Boton { seleccionable, .. } => *seleccionable == self.indice,
            Linea::Fila { seleccionable: Some(s), .. } => *s == self.indice,
            _ => false,
        });
        Some(Vista { titulo, lineas: l, indice: self.indice, linea_activa, teclas })
    }

    fn lineas_lista(&self, l: &mut Vec<Linea>, ahora_s: i64) {
        let fila = |texto: String, valor: String, nivel: Nivel| Linea::Fila { texto, valor, seleccionable: None, caja: None, nivel, detalle: None };
        if let Some(d) = &self.disco {
            if let (Some(libre), Some(total)) = (d.c_libre, d.c_total) {
                l.push(fila("C:".into(), format!("{} libres de {}", tam(libre), tam(total)), nivel_disco(Some(libre))));
            }
            if d.wsl_total > 0 {
                l.push(fila("WSL".into(), format!("{} usados de {}", tam(d.wsl_usado), tam(d.wsl_total)), Nivel::Normal));
            }
            l.push(Linea::Nota("WSL vive dentro de C:: lo que liberes en WSL vuelve a C:.".into()));
        }
        if let Some(a) = &self.aviso_lista {
            l.push(Linea::Nota(a.clone()));
        }
        if let Some(e) = &self.error {
            l.push(Linea::Nota(format!("No se pudo leer el espacio: {}", crate::saneado::sanear(e, None))));
        }
        let estado = if self.midiendo || self.pidiendo_medir {
            "midiendo\u{2026} (con prioridad baja, puede tardar)".to_string()
        } else {
            match self.medido_ts {
                None => "sin datos todav\u{ed}a".to_string(),
                Some(ts) => format!("medido {}{}", hace(ahora_s, ts), if self.parcial { " \u{b7} parcial: la medici\u{f3}n se cort\u{f3} por tiempo" } else { "" }),
            }
        };
        l.push(Linea::Nota(estado));
        l.push(Linea::Boton { texto: "Volver a medir".into(), seleccionable: 0 });
        let con_limpiar = self.hay_limpiar();
        for g in &self.grupos {
            if g.items.is_empty() && g.id != "limpiable" {
                continue;
            }
            l.push(Linea::Separador);
            // El grupo de proyectos se llama como el resto de la interfaz (dakd manda un título fijo).
            let nombre_grupo = if g.id == "proyectos" { crate::vocab::plural() } else { crate::saneado::sanear(&g.nombre, None) };
            l.push(Linea::Titulo(format!("{} \u{b7} {}", nombre_grupo, tam(g.bytes))));
            if let Some(n) = &g.nota {
                l.push(Linea::Nota(crate::saneado::sanear(n, None)));
            }
            if g.id == "proyectos" {
                let primera = 1 + usize::from(con_limpiar);
                for (k, i) in g.items.iter().filter(|i| i.slug.is_some()).enumerate() {
                    l.push(Linea::Fila { texto: crate::saneado::sanear(&i.nombre, None), valor: tam(i.bytes), seleccionable: Some(primera + k), caja: None, nivel: Nivel::Normal, detalle: None });
                }
                continue;
            }
            for i in &g.items {
                l.push(Linea::Fila { texto: crate::saneado::sanear(&i.nombre, None), valor: tam(i.bytes), seleccionable: None, caja: None, nivel: Nivel::Normal, detalle: i.comando.as_deref().map(|c| crate::saneado::sanear(c, None)) });
            }
            if g.id == "limpiable" && con_limpiar {
                l.push(Linea::Boton { texto: "Limpiar\u{2026}".into(), seleccionable: 1 });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dak_trama::{ItemEspacio, PesoItem};

    const GB: u64 = 1 << 30;
    const MB: u64 = 1 << 20;

    fn disco(c_libre: Option<u64>) -> Disco {
        Disco { wsl_usado: 119 * GB, wsl_total: 1007 * GB, c_libre, c_total: c_libre.map(|_| 465 * GB) }
    }

    fn item(id: &str, nombre: &str, bytes: u64, slug: Option<&str>, comando: Option<&str>) -> ItemEspacio {
        ItemEspacio { id: id.into(), nombre: nombre.into(), bytes, slug: slug.map(String::from), comando: comando.map(String::from), nota: None }
    }

    fn grupo(id: &str, nombre: &str, items: Vec<ItemEspacio>) -> GrupoEspacio {
        GrupoEspacio { id: id.into(), nombre: nombre.into(), bytes: items.iter().map(|i| i.bytes).sum(), nota: None, items }
    }

    fn respuesta() -> RespuestaEspacio {
        RespuestaEspacio {
            solicitud: 1,
            disco: Some(disco(Some(32 * GB))),
            medido_ts: Some(1_000),
            midiendo: false,
            parcial: false,
            grupos: vec![
                grupo("limpiable", "Se puede limpiar sin riesgo", vec![item("cargo:/h/a/target", "~/a/target (cargo)", 10 * GB, None, Some("cargo clean ...")), item("npm", "npm", 2 * GB, None, Some("npm cache clean --force"))]),
                grupo("proyectos", "Carpetas de dakd", vec![item("proyecto:aurora", "Aurora", 5 * GB, Some("aurora"), None), item("proyecto:brisa", "Brisa", GB, Some("brisa"), None)]),
                grupo("herramientas", "Herramientas", vec![item("h", "~/.nvm", GB, None, None)]),
            ],
            error: None,
        }
    }

    fn abierto() -> PanelEspacio {
        let mut p = PanelEspacio::default();
        assert!(matches!(p.abrir(), Efecto::Pedir { solo_disco: false, .. }));
        p.recibir_espacio(&respuesta());
        p.fijar_revision(true);
        p
    }

    fn filas(v: &Vista) -> Vec<(String, String)> {
        v.lineas.iter().filter_map(|l| if let Linea::Fila { texto, valor, .. } = l { Some((texto.clone(), valor.clone())) } else { None }).collect()
    }

    fn notas(v: &Vista) -> Vec<String> {
        v.lineas.iter().filter_map(|l| if let Linea::Nota(t) = l { Some(t.clone()) } else { None }).collect()
    }

    #[test]
    fn tamanos_con_coma_decimal() {
        assert_eq!(tam(32 * GB), "32 GB");
        assert_eq!(tam(1_717_986_918), "1,6 GB");
        assert_eq!(tam(340 * MB), "340 MB");
        assert_eq!(tam(12 * 1024), "12 KB");
        assert_eq!(tam(0), "0 KB");
    }

    #[test]
    fn umbrales_de_color_de_c() {
        assert_eq!(nivel_disco(Some(32 * GB)), Nivel::Normal);
        assert_eq!(nivel_disco(Some(20 * GB)), Nivel::Normal, "justo en el umbral aun es normal");
        assert_eq!(nivel_disco(Some(20 * GB - 1)), Nivel::Atencion);
        assert_eq!(nivel_disco(Some(8 * GB)), Nivel::Atencion);
        assert_eq!(nivel_disco(Some(8 * GB - 1)), Nivel::Critico);
        assert_eq!(nivel_disco(Some(0)), Nivel::Critico);
        assert_eq!(nivel_disco(None), Nivel::Normal, "sin /mnt/c no hay alarma");
    }

    #[test]
    fn texto_del_indicador() {
        assert_eq!(texto_indicador(&disco(Some(32 * GB))).as_deref(), Some("disco: C: 32 GB libres \u{b7} WSL 119 GB"));
        assert_eq!(texto_indicador(&disco(None)).as_deref(), Some("disco: WSL 119 GB"), "sin /mnt/c se omite esa mitad");
        assert_eq!(texto_indicador(&Disco::default()), None);
        assert_eq!(texto_indicador(&Disco { c_libre: Some(GB + GB / 2), c_total: Some(465 * GB), ..Default::default() }).as_deref(), Some("disco: C: 1,5 GB libres"));
    }

    #[test]
    fn hace_cuanto() {
        assert_eq!(hace(1000, 990), "hace un momento");
        assert_eq!(hace(1000, 1000 - 300), "hace 5 min");
        assert_eq!(hace(10_000, 10_000 - 7200), "hace 2 h");
        assert_eq!(hace(1_000_000, 1_000_000 - 3 * 86_400), "hace 3 d");
        assert_eq!(hace(5, 100), "hace un momento", "reloj adelantado");
    }

    #[test]
    fn abrir_pide_y_se_queda_con_las_teclas_y_las_cifras_sobreviven_a_cerrar() {
        let mut p = PanelEspacio::default();
        assert!(!p.abierto() && !p.consume_teclas());
        assert_eq!(p.abrir(), Efecto::Pedir { solicitud: 1, solo_disco: false });
        assert!(p.abierto() && p.consume_teclas());
        // Solo cifras (el sondeo del indicador): no borra una medicion ya recibida.
        p.recibir_espacio(&respuesta());
        p.recibir_espacio(&RespuestaEspacio { solicitud: 9, disco: Some(disco(Some(7 * GB))), ..Default::default() });
        assert_eq!(p.disco().unwrap().c_libre, Some(7 * GB));
        assert_eq!(p.vista(2_000).unwrap().lineas.iter().filter(|l| matches!(l, Linea::Titulo(_))).count(), 3);
        assert_eq!(p.tecla("escape", false), Efecto::Cerrar);
        assert!(!p.abierto() && p.disco().is_some() && p.vista(0).is_none());
    }

    #[test]
    fn estados_sin_datos_midiendo_y_parcial() {
        let mut p = PanelEspacio::default();
        p.abrir();
        p.recibir_espacio(&RespuestaEspacio { solicitud: 1, disco: Some(disco(Some(32 * GB))), ..Default::default() });
        let v = p.vista(0).unwrap();
        assert!(notas(&v).iter().any(|n| n == "sin datos todav\u{ed}a"), "{:?}", notas(&v));
        // Midiendo.
        p.recibir_espacio(&RespuestaEspacio { solicitud: 1, midiendo: true, ..Default::default() });
        assert!(notas(&p.vista(0).unwrap()).iter().any(|n| n.starts_with("midiendo")));
        // Parcial.
        let mut r = respuesta();
        r.parcial = true;
        p.recibir_espacio(&r);
        let v = p.vista(1_000 + 7200).unwrap();
        let n = notas(&v).join("|");
        assert!(n.contains("medido hace 2 h") && n.contains("parcial"), "{n}");
        // Pedir medir muestra «midiendo» al instante, antes de que dakd conteste.
        assert_eq!(p.tecla("enter", false), Efecto::Medir { solicitud: 2 });
        assert!(notas(&p.vista(0).unwrap()).iter().any(|n| n.starts_with("midiendo")));
        p.recibir_espacio(&respuesta());
        assert!(!notas(&p.vista(0).unwrap()).iter().any(|n| n.starts_with("midiendo")));
    }

    #[test]
    fn cifras_de_c_y_wsl_y_aclaracion_del_vhdx() {
        let p = abierto();
        let v = p.vista(2_000).unwrap();
        let f = filas(&v);
        assert_eq!(f[0], ("C:".into(), "32 GB libres de 465 GB".into()));
        assert_eq!(f[1], ("WSL".into(), "119 GB usados de 1007 GB".into()));
        assert!(notas(&v).iter().any(|n| n == "WSL vive dentro de C:: lo que liberes en WSL vuelve a C:."));
    }

    #[test]
    fn la_lista_ordena_grupos_y_proyectos_como_vienen_y_cada_grupo_lleva_su_total() {
        let p = abierto();
        let v = p.vista(2_000).unwrap();
        let titulos: Vec<String> = v.lineas.iter().filter_map(|l| if let Linea::Titulo(t) = l { Some(t.clone()) } else { None }).collect();
        assert_eq!(titulos, ["Se puede limpiar sin riesgo \u{b7} 12 GB", "Proyectos \u{b7} 6,0 GB", "Herramientas \u{b7} 1,0 GB"]);
        // Seleccionables: volver a medir (0), Limpiar… (1), Aurora (2), Brisa (3).
        let sels: Vec<usize> = v.lineas.iter().filter_map(|l| match l {
            Linea::Boton { seleccionable, .. } => Some(*seleccionable),
            Linea::Fila { seleccionable: Some(s), .. } => Some(*s),
            _ => None,
        }).collect();
        assert_eq!(sels, [0, 1, 2, 3]);
    }

    #[test]
    fn sin_nada_limpiable_o_midiendo_no_hay_boton_limpiar() {
        let mut r = respuesta();
        r.grupos[0] = grupo("limpiable", "Se puede limpiar sin riesgo", vec![]);
        let mut p = PanelEspacio::default();
        p.abrir();
        p.recibir_espacio(&r);
        let v = p.vista(0).unwrap();
        assert!(!v.lineas.iter().any(|l| matches!(l, Linea::Boton { texto, .. } if texto.starts_with("Limpiar"))));
        // Primera proyecto = seleccionable 1.
        p.tecla("down", false);
        assert!(matches!(p.tecla("enter", false), Efecto::PedirPesos { slug, .. } if slug == "aurora"));
        let mut p = abierto();
        let mut r = respuesta();
        r.midiendo = true;
        p.recibir_espacio(&r);
        assert!(!p.vista(0).unwrap().lineas.iter().any(|l| matches!(l, Linea::Boton { texto, .. } if texto.starts_with("Limpiar"))));
    }

    #[test]
    fn las_flechas_dan_la_vuelta() {
        let mut p = abierto();
        p.tecla("up", false);
        assert_eq!(p.vista(0).unwrap().indice, 3);
        p.tecla("down", false);
        assert_eq!(p.vista(0).unwrap().indice, 0);
    }

    #[test]
    fn limpiar_lista_todo_marcado_con_comando_y_total_y_enter_confirma() {
        let mut p = abierto();
        p.tecla("down", false);
        assert_eq!(p.tecla("enter", false), Efecto::Nada, "abre la confirmacion, no limpia");
        let v = p.vista(0).unwrap();
        assert_eq!(v.titulo, "Limpiar cach\u{e9}s");
        let marcadas: Vec<Option<bool>> = v.lineas.iter().filter_map(|l| if let Linea::Fila { caja, seleccionable: Some(_), .. } = l { Some(*caja) } else { None }).collect();
        assert_eq!(marcadas, [Some(true), Some(true)]);
        let comandos: Vec<Option<String>> = v.lineas.iter().filter_map(|l| if let Linea::Fila { detalle, seleccionable: Some(_), .. } = l { Some(detalle.clone()) } else { None }).collect();
        assert_eq!(comandos, [Some("cargo clean ...".into()), Some("npm cache clean --force".into())]);
        assert_eq!(filas(&v).last().unwrap(), &("Se liberar\u{e1}n unos".to_string(), "12 GB".to_string()));
        assert_eq!(v.teclas.iter().map(|t| t.0).collect::<Vec<_>>(), ["\u{2191}\u{2193}", "Espacio", "Enter", "Esc"]);
        // Desmarcar la primera baja el total y deja solo npm.
        p.tecla("space", false);
        assert_eq!(filas(&p.vista(0).unwrap()).last().unwrap().1, "2,0 GB");
        // Enter mantenido no acepta; Enter suelto sí, solo con lo marcado.
        assert_eq!(p.tecla("enter", true), Efecto::Nada);
        assert_eq!(p.tecla("enter", false), Efecto::Limpiar { solicitud: 2, ids: vec!["npm".into()] });
    }

    #[test]
    fn sin_casillas_marcadas_enter_no_limpia_y_esc_cancela() {
        let mut p = abierto();
        p.tecla("down", false);
        p.tecla("enter", false);
        p.tecla("space", false);
        p.tecla("down", false);
        p.tecla("space", false);
        assert_eq!(p.tecla("enter", false), Efecto::Nada);
        assert!(matches!(p.tecla("escape", false), Efecto::Pedir { .. }));
        assert_eq!(p.vista(0).unwrap().titulo, "Espacio");
        assert!(p.abierto());
    }

    #[test]
    fn el_clic_en_una_fila_de_limpiar_alterna_la_casilla() {
        let mut p = abierto();
        p.elegir(1);
        assert_eq!(p.elegir(0), Efecto::Nada);
        let v = p.vista(0).unwrap();
        assert!(v.lineas.iter().any(|l| matches!(l, Linea::Fila { caja: Some(false), .. })));
        assert_eq!(p.elegir(99), Efecto::Nada);
    }

    #[test]
    fn la_limpieza_muestra_cada_paso_y_el_total_y_luego_vuelve() {
        let mut p = abierto();
        p.elegir(1);
        let Efecto::Limpiar { solicitud, ids } = p.tecla("enter", false) else { panic!() };
        assert_eq!(ids.len(), 2);
        let av = |id: &str, estado, liberado, detalle: Option<&str>| AvanceLimpieza { solicitud, id: id.into(), nombre: id.into(), estado, liberado, detalle: detalle.map(String::from) };
        assert!(p.recibir_limpieza(&av("npm", EstadoLimpieza::Limpiando, 0, None)));
        assert!(!p.recibir_limpieza(&AvanceLimpieza { solicitud: solicitud + 1, ..av("npm", EstadoLimpieza::Hecho, 1, None) }), "otra solicitud");
        assert_eq!(p.tecla("enter", false), Efecto::Nada, "no se sale a medias con Enter");
        p.recibir_limpieza(&av("npm", EstadoLimpieza::Hecho, 3 * GB, None));
        p.recibir_limpieza(&av("cargo", EstadoLimpieza::Fallo, 0, Some("cargo: termin\u{f3} con 1")));
        let v = p.vista(0).unwrap();
        let f = filas(&v);
        assert!(f.contains(&("npm".into(), "liber\u{f3} 3,0 GB".into())) && f.contains(&("cargo".into(), "fall\u{f3}".into())), "{f:?}");
        assert!(notas(&v).iter().any(|n| n.starts_with("cargo: ") && n.contains("termin\u{f3} con 1")), "el motivo del fallo se ve: {:?}", notas(&v));
        assert!(p.recibir_limpieza(&av("", EstadoLimpieza::Fin, 3 * GB, None)));
        assert_eq!(filas(&p.vista(0).unwrap()).last().unwrap(), &("Liberado en total".to_string(), "3,0 GB".to_string()));
        assert!(matches!(p.tecla("enter", false), Efecto::Pedir { solo_disco: false, .. }));
        assert_eq!(p.vista(0).unwrap().titulo, "Espacio");
    }

    #[test]
    fn una_limpieza_que_ni_empezo_dice_por_que() {
        let mut p = abierto();
        p.elegir(1);
        let Efecto::Limpiar { solicitud, .. } = p.tecla("enter", false) else { panic!() };
        p.recibir_limpieza(&AvanceLimpieza { solicitud, estado: EstadoLimpieza::Fin, detalle: Some("ya hay una limpieza en curso".into()), ..Default::default() });
        assert!(notas(&p.vista(0).unwrap()).iter().any(|n| n.contains("ya hay una limpieza en curso")));
    }

    #[test]
    fn esc_durante_la_limpieza_cierra_y_la_limpieza_sigue_en_dakd() {
        let mut p = abierto();
        p.elegir(1);
        p.tecla("enter", false);
        assert_eq!(p.tecla("escape", false), Efecto::Cerrar);
        assert!(!p.abierto());
        assert!(!p.recibir_limpieza(&AvanceLimpieza { solicitud: 3, estado: EstadoLimpieza::Fin, ..Default::default() }));
    }

    fn pesos(solicitud: u32) -> RespuestaPesos {
        RespuestaPesos {
            solicitud,
            slug: "aurora".into(),
            total: 5 * GB,
            parcial: false,
            items: vec![PesoItem { ruta: "target".into(), bytes: 4 * GB, carpeta: true }, PesoItem { ruta: "datos.bin".into(), bytes: 600 * MB, carpeta: false }],
            error: None,
        }
    }

    #[test]
    fn ver_que_pesa_pide_los_pesos_de_la_proyecto_y_los_muestra() {
        let mut p = abierto();
        p.elegir(2);
        let v = p.vista(0).unwrap();
        assert_eq!(v.titulo, "Qu\u{e9} pesa en Aurora");
        assert!(notas(&v).iter().any(|n| n.starts_with("midiendo")));
        assert!(!p.recibir_pesos(&pesos(99)), "otra solicitud");
        assert!(p.recibir_pesos(&pesos(2)));
        let v = p.vista(0).unwrap();
        let f = filas(&v);
        assert_eq!(f[0], ("target/".into(), "4,0 GB".into()));
        assert_eq!(f[1], ("datos.bin".into(), "600 MB".into()));
        assert_eq!(f[2], ("Total".into(), "5,0 GB".into()));
        let botones: Vec<&str> = v.lineas.iter().filter_map(|l| if let Linea::Boton { texto, .. } = l { Some(texto.as_str()) } else { None }).collect();
        assert_eq!(botones, ["Abrir carpeta", "Pedir revisi\u{f3}n"]);
        // Abrir carpeta no cierra; Esc vuelve a la lista.
        assert_eq!(p.tecla("enter", false), Efecto::AbrirCarpeta { slug: "aurora".into() });
        assert_eq!(p.vista(0).unwrap().titulo, "Qu\u{e9} pesa en Aurora");
        assert!(matches!(p.tecla("escape", false), Efecto::Pedir { .. }));
        assert_eq!(p.vista(0).unwrap().titulo, "Espacio");
    }

    #[test]
    fn sin_orden_para_crear_tarjetas_no_hay_pedir_revision() {
        let mut p = abierto();
        p.fijar_revision(false);
        p.elegir(2);
        p.recibir_pesos(&pesos(2));
        let v = p.vista(0).unwrap();
        let botones: Vec<&str> = v.lineas.iter().filter_map(|l| if let Linea::Boton { texto, .. } = l { Some(texto.as_str()) } else { None }).collect();
        assert_eq!(botones, ["Abrir carpeta"]);
        // La flecha no baja a un boton que no existe y Enter sigue abriendo la carpeta.
        p.tecla("down", false);
        assert_eq!(p.tecla("enter", false), Efecto::AbrirCarpeta { slug: "aurora".into() });
        assert!(matches!(p.vista(0).unwrap().titulo.as_str(), t if t.starts_with("Qu\u{e9} pesa")));
    }

    #[test]
    fn el_grupo_de_proyectos_se_titula_con_el_vocabulario() {
        let p = abierto();
        let titulos: Vec<String> = p.vista(0).unwrap().lineas.iter().filter_map(|l| if let Linea::Titulo(t) = l { Some(t.clone()) } else { None }).collect();
        assert!(titulos.iter().any(|t| t.starts_with("Proyectos \u{b7} ")), "{titulos:?}");
        assert!(titulos.iter().all(|t| !t.starts_with("Carpetas")), "el título fijo de dakd se cambia por la etiqueta: {titulos:?}");
    }

    #[test]
    fn pesos_con_error_o_sin_respuesta_a_tiempo() {
        let mut p = abierto();
        p.elegir(2);
        assert!(p.caducar(2));
        assert!(notas(&p.vista(0).unwrap()).iter().any(|n| n.contains("No disponible ahora")));
        assert!(p.recibir_pesos(&RespuestaPesos { solicitud: 2, error: Some("proyecto desconocido".into()), ..Default::default() }), "llega tarde y se acepta");
        assert!(notas(&p.vista(0).unwrap()).iter().any(|n| n.contains("No se pudo medir: proyecto desconocido")));
        assert!(!p.caducar(2), "ya hay datos");
        assert!(!p.caducar(77));
    }

    #[test]
    fn pedir_revision_exige_confirmacion_con_texto_fijo_y_enter_mantenido_no_acepta() {
        let mut p = abierto();
        p.elegir(2);
        p.recibir_pesos(&pesos(2));
        p.tecla("down", false);
        assert_eq!(p.tecla("enter", false), Efecto::Nada, "abre la confirmacion");
        let v = p.vista(0).unwrap();
        assert_eq!(v.titulo, "Pedir a Aurora que lo revise");
        let n = notas(&v).join(" ");
        assert!(n.contains("\u{ab}Revisar qu\u{e9} archivos grandes se pueden borrar (5,0 GB)\u{bb}") && n.contains("No se borra nada"), "{n}");
        assert_eq!(v.teclas, [("Enter", "pedir"), ("Esc", "cancelar")]);
        assert_eq!(p.tecla("enter", true), Efecto::Nada);
        assert_eq!(p.tecla("space", false), Efecto::Nada);
        let Efecto::PedirRevision { solicitud, slug } = p.tecla("enter", false) else { panic!() };
        assert_eq!(slug, "aurora");
        assert!(notas(&p.vista(0).unwrap()).iter().any(|n| n.starts_with("creando")));
        assert_eq!(p.tecla("enter", false), Efecto::Nada, "no se sale mientras crea");
        assert!(!p.recibir_revision(&RespuestaRevision { solicitud: solicitud + 1, ..Default::default() }));
        assert!(p.recibir_revision(&RespuestaRevision { solicitud, slug: "aurora".into(), tarjeta: Some("TK-0042".into()), aviso: Some("la nota no pudo".into()), error: None }));
        let n = notas(&p.vista(0).unwrap());
        assert!(n[0] == "Tarjeta TK-0042 creada en Aurora." && n[1] == "la nota no pudo", "{n:?}");
        assert!(matches!(p.tecla("escape", false), Efecto::PedirPesos { slug, .. } if slug == "aurora"));
    }

    #[test]
    fn cancelar_la_revision_vuelve_a_los_pesos_sin_pedir_nada() {
        let mut p = abierto();
        p.elegir(2);
        p.recibir_pesos(&pesos(2));
        p.tecla("down", false);
        p.tecla("enter", false);
        assert!(matches!(p.tecla("escape", false), Efecto::PedirPesos { .. }));
        assert_eq!(p.vista(0).unwrap().titulo, "Qu\u{e9} pesa en Aurora");
    }

    #[test]
    fn error_al_crear_la_tarjeta_se_ve_y_sin_respuesta_a_tiempo_tambien() {
        let mut p = abierto();
        p.elegir(2);
        p.recibir_pesos(&pesos(2));
        p.tecla("down", false);
        p.tecla("enter", false);
        let Efecto::PedirRevision { solicitud, .. } = p.tecla("enter", false) else { panic!() };
        assert!(p.caducar(solicitud));
        assert!(notas(&p.vista(0).unwrap()).iter().any(|n| n.contains("No disponible ahora")));
        p.recibir_revision(&RespuestaRevision { solicitud, error: Some("gestor no est\u{e1} instalado".into()), ..Default::default() });
        assert!(notas(&p.vista(0).unwrap())[0].contains("No se pudo crear la tarjeta: gestor no est\u{e1} instalado"));
    }

    #[test]
    fn textos_de_dakd_se_sanean_antes_de_dibujarse() {
        let mut p = abierto();
        p.elegir(2);
        p.recibir_pesos(&RespuestaPesos { solicitud: 2, total: 1, items: vec![PesoItem { ruta: "a\u{1b}[31m\u{202e}b".into(), bytes: 1, carpeta: false }], ..Default::default() });
        let f = filas(&p.vista(0).unwrap());
        assert!(!f[0].0.contains('\u{1b}') && !f[0].0.contains('\u{202e}'), "{:?}", f[0]);
    }

    #[test]
    fn errores_de_dakd_se_muestran_y_cerrado_no_consume() {
        let mut p = PanelEspacio::default();
        assert_eq!(p.tecla("enter", false), Efecto::Nada);
        assert!(!p.recibir_espacio(&RespuestaEspacio { error: Some("ocupado".into()), ..Default::default() }), "cerrado: nada que repintar");
        p.abrir();
        assert!(p.recibir_espacio(&RespuestaEspacio { error: Some("ocupado".into()), ..Default::default() }));
        assert!(notas(&p.vista(0).unwrap()).iter().any(|n| n.contains("No se pudo leer el espacio: ocupado")));
    }

    #[test]
    fn la_linea_activa_sigue_a_la_seleccion_para_que_nunca_quede_fuera_de_la_vista() {
        let mut p = abierto();
        let activa = |p: &PanelEspacio| {
            let v = p.vista(2_000).unwrap();
            let i = v.linea_activa.expect("hay una línea activa");
            match &v.lineas[i] {
                Linea::Boton { seleccionable, .. } => *seleccionable,
                Linea::Fila { seleccionable: Some(s), .. } => *s,
                otra => panic!("la línea activa no es seleccionable: {otra:?}"),
            }
        };
        assert_eq!(activa(&p), 0);
        // Recorre todos los seleccionables (medir, limpiar, Aurora, Brisa) y vuelve: siempre hay línea activa y es la elegida.
        for esperado in [1, 2, 3, 0] {
            p.tecla("down", false);
            assert_eq!(activa(&p), esperado);
        }
        p.tecla("up", false);
        assert_eq!(activa(&p), 3);
        // En «qué pesa» y en la confirmación de limpiar también.
        p.tecla("enter", false);
        p.recibir_pesos(&pesos(2));
        assert_eq!(activa(&p), 0);
        p.tecla("down", false);
        assert_eq!(activa(&p), 1);
    }

    #[test]
    fn pide_desplazarse_solo_cuando_cambia_la_seleccion_o_la_pantalla() {
        let mut p = abierto();
        assert!(p.tomar_desplazamiento(), "al abrir");
        assert!(!p.tomar_desplazamiento(), "una vez por cambio: la rueda del ratón no se pisa");
        p.tecla("down", false);
        assert!(p.tomar_desplazamiento());
        p.tecla("x", false);
        assert!(!p.tomar_desplazamiento(), "una tecla que no mueve nada no desplaza");
        p.elegir(1);
        assert!(p.tomar_desplazamiento());
        p.recibir_espacio(&respuesta());
        assert!(!p.tomar_desplazamiento(), "recibir datos tampoco desplaza");
    }

    #[test]
    fn todos_los_grupos_estan_en_la_lista_para_poder_verlos_con_scroll() {
        let mut r = respuesta();
        r.grupos.push(grupo("conversaciones", "Conversaciones de Claude", vec![item("c", "~/.claude/projects", GB, None, None)]));
        r.grupos.push(grupo("otros", "Otros", vec![item("o", "~/Descargas", 3 * GB, None, None)]));
        let mut p = PanelEspacio::default();
        p.abrir();
        p.recibir_espacio(&r);
        let v = p.vista(2_000).unwrap();
        let titulos: Vec<String> = v.lineas.iter().filter_map(|l| if let Linea::Titulo(t) = l { Some(t.clone()) } else { None }).collect();
        assert_eq!(titulos.len(), 5, "{titulos:?}");
        assert!(titulos.last().unwrap().starts_with("Otros"));
    }

    /// Una medición nueva con las mismas filas pero en otro orden y con otros tamaños (lo que pasa si algo cambió en el disco
    /// mientras la confirmación estaba abierta).
    fn respuesta_reordenada() -> RespuestaEspacio {
        let mut r = respuesta();
        r.medido_ts = Some(5_000);
        r.grupos[0].items.reverse();
        r.grupos[0].items[0].bytes = 99;
        r
    }

    #[test]
    fn las_casillas_son_por_id_no_por_posicion() {
        let mut p = abierto();
        p.elegir(1); // confirmar limpiar: [cargo (10 GB), npm (2 GB)]
        p.tecla("space", false); // quita el primero (cargo)
        // Enter limpia exactamente lo marcado, por su id: solo npm.
        assert_eq!(p.tecla("enter", false), Efecto::Limpiar { solicitud: 2, ids: vec!["npm".into()] });
        // Y con otro conjunto: desmarcar el segundo deja solo cargo (en el orden que se mostró).
        let mut p = abierto();
        p.elegir(1);
        p.tecla("down", false);
        p.tecla("space", false);
        assert_eq!(p.tecla("enter", false), Efecto::Limpiar { solicitud: 2, ids: vec!["cargo:/h/a/target".into()] });
    }

    #[test]
    fn una_medicion_nueva_cierra_la_confirmacion_en_vez_de_reasignar_casillas() {
        let mut p = abierto();
        p.elegir(1);
        p.tecla("space", false); // quita cargo; npm marcado
        assert_eq!(p.vista(0).unwrap().titulo, "Limpiar cach\u{e9}s");
        // Llega una medición con las filas reordenadas: con casillas por posición, «desmarcado» habría pasado a npm.
        assert!(p.recibir_espacio(&respuesta_reordenada()));
        let v = p.vista(0).unwrap();
        assert_eq!(v.titulo, "Espacio", "la confirmación se cerró");
        assert!(notas(&v).iter().any(|n| n.contains("vuelve a abrir")), "se explica por qué: {:?}", notas(&v));
        // Al volver a abrirla todo está marcado de nuevo y con los datos nuevos.
        p.tecla("down", false);
        p.tecla("enter", false);
        let v = p.vista(0).unwrap();
        assert_eq!(v.titulo, "Limpiar cach\u{e9}s");
        let marcadas: Vec<bool> = v.lineas.iter().filter_map(|l| if let Linea::Fila { caja: Some(m), .. } = l { Some(*m) } else { None }).collect();
        assert_eq!(marcadas, [true, true]);
        assert_eq!(filas(&v)[0].0, "npm", "ya con el orden nuevo");
        // El aviso no se queda para siempre.
        p.tecla("escape", false);
        assert!(!notas(&p.vista(0).unwrap()).iter().any(|n| n.contains("vuelve a abrir")));
    }

    #[test]
    fn lo_que_no_cambia_la_medicion_no_cierra_la_confirmacion() {
        let mut p = abierto();
        p.elegir(1);
        p.tecla("space", false);
        // Las cifras de disco del indicador (cada 60 s) y la misma medición repetida no la tocan.
        p.recibir_espacio(&RespuestaEspacio { solicitud: 9, disco: Some(disco(Some(7 * GB))), ..Default::default() });
        p.recibir_espacio(&respuesta());
        assert_eq!(p.vista(0).unwrap().titulo, "Limpiar cach\u{e9}s");
        let marcadas: Vec<bool> = p.vista(0).unwrap().lineas.iter().filter_map(|l| if let Linea::Fila { caja: Some(m), .. } = l { Some(*m) } else { None }).collect();
        assert_eq!(marcadas, [false, true], "la selección se conserva");
        // Pero si empieza a medirse otra vez, o cambian los tamaños, sí se cierra.
        let mut r = respuesta();
        r.grupos[0].items[1].bytes += 1;
        p.recibir_espacio(&r);
        assert_eq!(p.vista(0).unwrap().titulo, "Espacio");
    }

    #[test]
    fn los_nombres_y_comandos_de_dakd_se_sanean_tambien_en_la_ventana() {
        let mut r = respuesta();
        r.grupos[0].items[0].nombre = "tesis\u{202E}fdp\u{1b}[31m\u{200B}".into();
        r.grupos[0].items[0].comando = Some("cargo\u{202E} clean\u{1b}".into());
        r.grupos[1].items[0].nombre = "Au\u{2066}rora\u{7}".into();
        let mut p = PanelEspacio::default();
        p.abrir();
        p.recibir_espacio(&r);
        let ver = |v: &Vista| -> String { format!("{:?}", v.lineas) };
        let v = p.vista(0).unwrap();
        assert!(!ver(&v).contains("202E") && !ver(&v).contains("\\u{1b}") && !ver(&v).contains("2066"), "{}", ver(&v));
        p.elegir(1);
        let v = p.vista(0).unwrap();
        let t = ver(&v);
        assert!(t.contains("tesisfdp[31m") && t.contains("cargo clean") && !t.contains("202E") && !t.contains("\\u{1b}"), "{t}");
    }
}

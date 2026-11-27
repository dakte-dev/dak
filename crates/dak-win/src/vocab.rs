//! Vocabulario de la interfaz: cómo se llama el grupo de proyectos. Por defecto «Proyectos»; `[ui] nombre_grupo`
//! en `config.toml` lo cambia (por ejemplo a «Proyectos» o «Clientes»). Las frases se escriben sin artículos ni
//! concordancias para que valgan con cualquier etiqueta.

use std::sync::{OnceLock, RwLock};

use crate::saneado::sanear;

const POR_DEFECTO: &str = "Proyectos";
/// Largo máximo de la etiqueta (en caracteres).
const MAX: usize = 24;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vocabulario {
    pub plural: String,
    pub singular: String,
}

impl Vocabulario {
    /// A partir de la etiqueta (plural) de la configuración; vacía = «Proyectos».
    pub fn de(nombre_grupo: &str) -> Self {
        let limpio: String = sanear(nombre_grupo, None).trim().chars().take(MAX).collect();
        let plural = if limpio.is_empty() { POR_DEFECTO.to_string() } else { limpio };
        // Singular: sin la «s» final si queda una palabra de al menos tres letras («Proyectos» -> «Proyecto»).
        let singular = match plural.strip_suffix('s') {
            Some(s) if s.chars().count() >= 3 => s.to_string(),
            _ => plural.clone(),
        };
        Vocabulario { plural, singular }
    }

    pub fn plural_min(&self) -> String {
        self.plural.to_lowercase()
    }

    pub fn singular_min(&self) -> String {
        self.singular.to_lowercase()
    }
}

fn actual() -> &'static RwLock<Vocabulario> {
    static V: OnceLock<RwLock<Vocabulario>> = OnceLock::new();
    V.get_or_init(|| RwLock::new(Vocabulario::de("")))
}

/// Fija la etiqueta con la que se llama al grupo (la ventana la recibe en cada `Estado`).
pub fn fijar(nombre_grupo: &str) {
    let nuevo = Vocabulario::de(nombre_grupo);
    let mut g = actual().write().unwrap_or_else(|e| e.into_inner());
    if *g != nuevo {
        *g = nuevo;
    }
}

fn leer() -> Vocabulario {
    actual().read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// «Proyectos» (o la etiqueta configurada).
pub fn plural() -> String {
    leer().plural
}

pub fn plural_min() -> String {
    leer().plural_min()
}

pub fn singular_min() -> String {
    leer().singular_min()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn por_defecto_es_proyectos() {
        let v = Vocabulario::de("");
        assert_eq!((v.plural.as_str(), v.singular.as_str()), ("Proyectos", "Proyecto"));
        assert_eq!((v.plural_min(), v.singular_min()), ("proyectos".to_string(), "proyecto".to_string()));
        assert_eq!(Vocabulario::de("   ").plural, "Proyectos", "solo espacios no cuenta");
    }

    #[test]
    fn una_etiqueta_propia_se_usa_tal_cual_y_deduce_el_singular() {
        let v = Vocabulario::de("Obras");
        assert_eq!((v.plural.as_str(), v.singular.as_str()), ("Obras", "Obra"));
        assert_eq!(v.plural_min(), "obras");
        assert_eq!(Vocabulario::de("Clientes").singular, "Cliente");
        assert_eq!(Vocabulario::de("Estudio").singular, "Estudio", "sin s final no se toca");
        assert_eq!(Vocabulario::de("Gas").singular, "Gas", "muy corta: no se recorta");
    }

    #[test]
    fn la_etiqueta_se_acota_y_se_limpia() {
        let v = Vocabulario::de(&"x".repeat(80));
        assert_eq!(v.plural.chars().count(), 24);
        assert_eq!(Vocabulario::de("Ob\u{202e}ras\n").plural, "Obras", "sin controles ni caracteres bidireccionales");
    }

    #[test]
    fn fijar_cambia_lo_que_ven_los_demas_modulos() {
        // Solo se comprueba el valor por defecto: fijar otro afectaría a pruebas que corren en paralelo.
        fijar("");
        assert_eq!(plural(), "Proyectos");
        assert_eq!(singular_min(), "proyecto");
    }
}

//! Fuente de activos de GPUI: sirve los SVG embebidos de `iconos` por su ruta (`iconos/<nombre>.svg`).
//! Solo lo que está en la tabla; nada se lee del disco.

use crate::iconos::{activo, Icono};
use gpui::{AssetSource, Result, SharedString};
use std::borrow::Cow;

pub struct Activos;

impl AssetSource for Activos {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(activo(path).map(Cow::Borrowed))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(Icono::TODOS.iter().map(|i| i.ruta()).filter(|r| r.starts_with(path)).map(SharedString::from).collect())
    }
}

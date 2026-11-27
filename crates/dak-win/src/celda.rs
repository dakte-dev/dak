//! Geometría de la celda del terminal a partir de las métricas de la fuente.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Celda {
    pub ancho: f32,
    pub alto: f32,
}

/// `descent` puede llegar con signo negativo (GPUI/DirectWrite): la altura natural es
/// `ceil(ascent + |descent|)`. Si la interlínea pedida es mayor, manda ella (GPUI centra el texto
/// dentro de la altura de línea al pintar).
pub fn celda_desde_metricas(ascent: f32, descent: f32, avance: f32, interlinea: f32) -> Celda {
    let alto = (ascent + descent.abs()).ceil().max(interlinea);
    Celda { ancho: avance, alto }
}

/// Celdas (columnas, filas) que caben en un área en píxeles. Nunca menos de 1x1.
pub fn celdas(ancho: f32, alto: f32, celda: &Celda) -> (u16, u16) {
    if celda.ancho <= 0.0 || celda.alto <= 0.0 {
        return (1, 1);
    }
    let c = ((ancho / celda.ancho).floor() as i64).clamp(1, u16::MAX as i64);
    let f = ((alto / celda.alto).floor() as i64).clamp(1, u16::MAX as i64);
    (c as u16, f as u16)
}

/// ¿Hay que pintar el fondo de la rejilla? El panel ya pinta su fondo (opaco) debajo: repetirlo con el
/// mismo color es un cuadrilátero de toda el área de más (y, en un panel sin foco, translúcido), lo más
/// caro de cada cuadro con el renderizador por software de Windows. Solo hace falta si el programa
/// cambió el color de fondo (OSC 11).
pub fn fondo_distinto_del_panel(fondo: (u8, u8, u8), panel_hex: u32) -> bool {
    let (r, g, b) = fondo;
    // Se descarta el byte alto (alfa) del hex del tema desplazando.
    ((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)) != (panel_hex << 8) >> 8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_fondo_igual_al_del_panel_no_se_repinta() {
        assert!(!fondo_distinto_del_panel((0x0c, 0x0d, 0x10), 0x0c0d10));
        assert!(fondo_distinto_del_panel((0x0c, 0x0d, 0x11), 0x0c0d10));
        // Un hex con canal alfa en el byte alto no engaña a la comparación.
        assert!(!fondo_distinto_del_panel((1, 2, 3), 0xff01_0203));
    }

    #[test]
    fn celda_desde_metricas_usa_ceil_de_asc_mas_abs_desc() {
        // El descenso llega negativo: la altura natural es ceil(asc + |desc|), no asc - desc mal signado.
        let c = celda_desde_metricas(13.4, -3.9, 7.8, 0.0);
        assert_eq!(c.alto, 18.0); // ceil(17.3)
        assert_eq!(c.ancho, 7.8);
        // Con descenso positivo da lo mismo.
        assert_eq!(celda_desde_metricas(13.4, 3.9, 7.8, 0.0).alto, 18.0);
    }

    #[test]
    fn la_interlinea_del_diseno_manda_si_es_mayor() {
        let c = celda_desde_metricas(13.4, -3.9, 7.8, 20.0);
        assert_eq!(c.alto, 20.0);
        // Una interlínea menor que la altura natural no recorta la fuente.
        assert_eq!(celda_desde_metricas(13.4, -3.9, 7.8, 12.0).alto, 18.0);
    }

    #[test]
    fn celdas_redondea_hacia_abajo_y_no_baja_de_uno() {
        let c = Celda { ancho: 7.8, alto: 20.0 };
        assert_eq!(celdas(1564.0, 968.0, &c), (200, 48)); // 1564/7.8 = 200.5
        assert_eq!(celdas(3.0, 3.0, &c), (1, 1));
        assert_eq!(celdas(100.0, 100.0, &Celda { ancho: 0.0, alto: 0.0 }), (1, 1));
    }
}

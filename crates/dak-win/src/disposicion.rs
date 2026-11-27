//! Árbol de divisiones de una pestaña (lógica pura, sin GPUI): qué panel ocupa qué rectángulo.
//!
//! `Dir::Vertical` es un divisor vertical (los dos paneles quedan lado a lado: `a` a la izquierda);
//! `Dir::Horizontal` es un divisor horizontal (`a` arriba, `b` abajo).

/// Grosor del divisor entre dos paneles, en píxeles.
pub const DIVISOR: f32 = 1.0;
/// Proporción mínima (y máxima, por simetría: 1 - mínima) de cada mitad de una división.
pub const PROPORCION_MIN: f32 = 0.15;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lado {
    Izquierda,
    Derecha,
    Arriba,
    Abajo,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Nodo {
    Panel(u32),
    Division { dir: Dir, proporcion: f32, a: Box<Nodo>, b: Box<Nodo> },
}

/// Un divisor arrastrable: su camino en el árbol (`false` = hijo `a`, `true` = hijo `b`), su
/// dirección y el rectángulo que ocupa.
#[derive(Debug, Clone, PartialEq)]
pub struct Divisor {
    pub ruta: Vec<bool>,
    pub dir: Dir,
    pub rect: Rect,
    /// Área de la división que contiene al divisor (para convertir el ratón en proporción).
    pub area: Rect,
}

fn acotar(p: f32) -> f32 {
    p.clamp(PROPORCION_MIN, 1.0 - PROPORCION_MIN)
}

/// Reparte `area` entre los dos hijos de una división: (rect de a, rect del divisor, rect de b).
fn partir(dir: Dir, proporcion: f32, area: Rect, grosor: f32) -> (Rect, Rect, Rect) {
    let p = acotar(proporcion);
    match dir {
        Dir::Vertical => {
            let util = (area.w - grosor).max(0.0);
            let aw = util * p;
            (
                Rect { w: aw, ..area },
                Rect { x: area.x + aw, w: grosor, ..area },
                Rect { x: area.x + aw + grosor, w: util - aw, ..area },
            )
        }
        Dir::Horizontal => {
            let util = (area.h - grosor).max(0.0);
            let ah = util * p;
            (
                Rect { h: ah, ..area },
                Rect { y: area.y + ah, h: grosor, ..area },
                Rect { y: area.y + ah + grosor, h: util - ah, ..area },
            )
        }
    }
}

impl Nodo {
    /// Sustituye el panel `panel` por una división con él y el `nuevo` (a la derecha o abajo).
    pub fn dividir(&mut self, panel: u32, dir: Dir, nuevo: u32) {
        match self {
            Nodo::Panel(p) if *p == panel => {
                *self = Nodo::Division {
                    dir,
                    proporcion: 0.5,
                    a: Box::new(Nodo::Panel(panel)),
                    b: Box::new(Nodo::Panel(nuevo)),
                };
            }
            Nodo::Panel(_) => {}
            Nodo::Division { a, b, .. } => {
                a.dividir(panel, dir, nuevo);
                b.dividir(panel, dir, nuevo);
            }
        }
    }

    /// Quita `panel`; su hermano ocupa su lugar. Devuelve `true` si el árbol queda vacío.
    pub fn quitar(&mut self, panel: u32) -> bool {
        match self {
            Nodo::Panel(p) => *p == panel,
            Nodo::Division { a, b, .. } => {
                if matches!(**a, Nodo::Panel(p) if p == panel) {
                    *self = std::mem::replace(&mut **b, Nodo::Panel(0));
                } else if matches!(**b, Nodo::Panel(p) if p == panel) {
                    *self = std::mem::replace(&mut **a, Nodo::Panel(0));
                } else if !a.quitar(panel) {
                    b.quitar(panel);
                }
                false
            }
        }
    }

    fn rects_con(&self, area: Rect, grosor: f32, fuera: &mut Vec<(u32, Rect)>) {
        match self {
            Nodo::Panel(p) => fuera.push((*p, area)),
            Nodo::Division { dir, proporcion, a, b } => {
                let (ra, _, rb) = partir(*dir, *proporcion, area, grosor);
                a.rects_con(ra, grosor, fuera);
                b.rects_con(rb, grosor, fuera);
            }
        }
    }

    /// Rectángulo de cada panel dentro de `area`, con divisores de `DIVISOR` píxeles.
    pub fn rects(&self, area: Rect) -> Vec<(u32, Rect)> {
        let mut v = Vec::new();
        self.rects_con(area, DIVISOR, &mut v);
        v
    }

    fn divisores_en(&self, area: Rect, ruta: &mut Vec<bool>, fuera: &mut Vec<Divisor>) {
        if let Nodo::Division { dir, proporcion, a, b } = self {
            let (ra, rd, rb) = partir(*dir, *proporcion, area, DIVISOR);
            fuera.push(Divisor { ruta: ruta.clone(), dir: *dir, rect: rd, area });
            ruta.push(false);
            a.divisores_en(ra, ruta, fuera);
            ruta.pop();
            ruta.push(true);
            b.divisores_en(rb, ruta, fuera);
            ruta.pop();
        }
    }

    /// Divisores con su ruta, para pintarlos y arrastrarlos.
    pub fn divisores(&self, area: Rect) -> Vec<Divisor> {
        let mut v = Vec::new();
        self.divisores_en(area, &mut Vec::new(), &mut v);
        v
    }

    /// Fija la proporción de la división en `ruta` (acotada a `PROPORCION_MIN`).
    pub fn fijar_proporcion(&mut self, ruta: &[bool], p: f32) {
        if let Nodo::Division { proporcion, a, b, .. } = self {
            match ruta.split_first() {
                None => *proporcion = acotar(p),
                Some((false, resto)) => a.fijar_proporcion(resto, p),
                Some((true, resto)) => b.fijar_proporcion(resto, p),
            }
        }
    }

    /// Panel vecino de `panel` hacia un lado (el más cercano; a igualdad, el que más se solapa).
    pub fn vecino(&self, panel: u32, hacia: Lado) -> Option<u32> {
        let mut v = Vec::new();
        // Área unitaria sin divisores: solo importa la geometría relativa.
        self.rects_con(Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, 0.0, &mut v);
        let (_, r) = *v.iter().find(|(p, _)| *p == panel)?;
        let eps = 1e-4;
        let solape = |a0: f32, a1: f32, b0: f32, b1: f32| (a1.min(b1) - a0.max(b0)).max(0.0);
        let mut mejor: Option<(u32, f32, f32)> = None; // (id, distancia, solape)
        for (id, o) in v.iter().filter(|(p, _)| *p != panel) {
            let (dist, sol) = match hacia {
                Lado::Derecha => (o.x - (r.x + r.w), solape(r.y, r.y + r.h, o.y, o.y + o.h)),
                Lado::Izquierda => (r.x - (o.x + o.w), solape(r.y, r.y + r.h, o.y, o.y + o.h)),
                Lado::Abajo => (o.y - (r.y + r.h), solape(r.x, r.x + r.w, o.x, o.x + o.w)),
                Lado::Arriba => (r.y - (o.y + o.h), solape(r.x, r.x + r.w, o.x, o.x + o.w)),
            };
            if dist < -eps || sol <= eps {
                continue;
            }
            let mejora = match mejor {
                None => true,
                Some((_, d, s)) => dist < d - eps || ((dist - d).abs() <= eps && sol > s + eps),
            };
            if mejora {
                mejor = Some((*id, dist, sol));
            }
        }
        mejor.map(|(id, _, _)| id)
    }

    /// Ids de los paneles, de izquierda a derecha / de arriba abajo.
    pub fn paneles(&self) -> Vec<u32> {
        match self {
            Nodo::Panel(p) => vec![*p],
            Nodo::Division { a, b, .. } => {
                let mut v = a.paneles();
                v.extend(b.paneles());
                v
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect { x: 0.0, y: 0.0, w: 1001.0, h: 600.0 };

    fn cerca(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    /// 1 | (2 sobre 3)
    fn arbol() -> Nodo {
        let mut n = Nodo::Panel(1);
        n.dividir(1, Dir::Vertical, 2);
        n.dividir(2, Dir::Horizontal, 3);
        n
    }

    #[test]
    fn dividir_y_rects() {
        let mut n = Nodo::Panel(1);
        n.dividir(1, Dir::Vertical, 2);
        let r = n.rects(AREA);
        assert_eq!(r.len(), 2);
        let (i1, a) = r[0];
        let (i2, b) = r[1];
        assert_eq!((i1, i2), (1, 2));
        // Lado a lado, sin solaparse, y con el divisor de 1 px entre los dos.
        assert!(cerca(a.x, 0.0) && cerca(a.h, 600.0) && cerca(b.h, 600.0));
        assert!(cerca(a.x + a.w + DIVISOR, b.x), "{a:?} {b:?}");
        assert!(cerca(b.x + b.w, AREA.w));
        assert!(cerca(a.w + DIVISOR + b.w, AREA.w));
        assert!(cerca(a.w, b.w), "mitad y mitad");
        // En horizontal: uno sobre otro.
        let mut n = Nodo::Panel(1);
        n.dividir(1, Dir::Horizontal, 2);
        let r = n.rects(AREA);
        let (a, b) = (r[0].1, r[1].1);
        assert!(cerca(a.y + a.h + DIVISOR, b.y) && cerca(b.y + b.h, AREA.h));
        assert!(cerca(a.w, AREA.w) && cerca(b.w, AREA.w));
    }

    #[test]
    fn dividir_un_panel_que_no_esta_no_hace_nada() {
        let mut n = arbol();
        let antes = n.clone();
        n.dividir(99, Dir::Vertical, 4);
        assert_eq!(n, antes);
        assert_eq!(n.paneles(), vec![1, 2, 3]);
    }

    #[test]
    fn quitar_colapsa() {
        let mut n = arbol();
        assert!(!n.quitar(2));
        // 3 ocupa el sitio de 2: queda 1 | 3 a mitad y mitad.
        assert_eq!(n.paneles(), vec![1, 3]);
        let r = n.rects(AREA);
        assert!(cerca(r[1].1.h, AREA.h));
        assert!(!n.quitar(1));
        assert_eq!(n, Nodo::Panel(3));
        assert!(!n.quitar(99), "un panel que no está no vacía el árbol");
        assert!(n.quitar(3), "el último panel deja el árbol vacío");
    }

    #[test]
    fn vecino_por_lado() {
        let n = arbol();
        assert_eq!(n.vecino(1, Lado::Derecha), Some(2));
        assert_eq!(n.vecino(3, Lado::Izquierda), Some(1));
        assert_eq!(n.vecino(3, Lado::Arriba), Some(2));
        assert_eq!(n.vecino(2, Lado::Abajo), Some(3));
        assert_eq!(n.vecino(1, Lado::Izquierda), None);
        assert_eq!(n.vecino(1, Lado::Arriba), None);
        assert_eq!(n.vecino(2, Lado::Arriba), None);
        assert_eq!(n.vecino(3, Lado::Abajo), None);
        assert_eq!(n.vecino(2, Lado::Derecha), None);
        assert_eq!(n.vecino(99, Lado::Derecha), None);
    }

    #[test]
    fn proporcion_minima() {
        let mut n = Nodo::Panel(1);
        n.dividir(1, Dir::Vertical, 2);
        n.fijar_proporcion(&[], 0.01);
        let r = n.rects(AREA);
        assert!(r[0].1.w >= (AREA.w - DIVISOR) * PROPORCION_MIN - 0.01, "{:?}", r[0]);
        n.fijar_proporcion(&[], 0.99);
        let r = n.rects(AREA);
        assert!(r[1].1.w >= (AREA.w - DIVISOR) * PROPORCION_MIN - 0.01, "{:?}", r[1]);
        // Un valor intermedio se respeta.
        n.fijar_proporcion(&[], 0.3);
        assert!(cerca(n.rects(AREA)[0].1.w, (AREA.w - DIVISOR) * 0.3));
    }

    #[test]
    fn divisores_con_ruta_y_arrastre_anidado() {
        let mut n = arbol();
        let d = n.divisores(AREA);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].ruta, Vec::<bool>::new());
        assert_eq!(d[0].dir, Dir::Vertical);
        assert!(cerca(d[0].rect.w, DIVISOR) && cerca(d[0].rect.h, AREA.h));
        assert_eq!(d[1].ruta, vec![true]);
        assert_eq!(d[1].dir, Dir::Horizontal);
        assert!(cerca(d[1].rect.h, DIVISOR) && cerca(d[1].rect.x, d[0].rect.x + DIVISOR));
        // Mover el divisor interior no cambia el ancho de 1.
        let ancho1 = n.rects(AREA)[0].1.w;
        n.fijar_proporcion(&[true], 0.25);
        let r = n.rects(AREA);
        assert!(cerca(r[0].1.w, ancho1));
        assert!(cerca(r[1].1.h, (AREA.h - DIVISOR) * 0.25));
    }
}

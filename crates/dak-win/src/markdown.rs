//! Markdown mínimo para la vista previa de un `.md`: las primeras líneas con títulos, negrita, cursiva,
//! listas y código en línea, convertidas en tramos de texto con su estilo. Puro: no pinta nada.
//! No pretende ser CommonMark; lo que no reconoce se ve como texto.

use crate::saneado::sanear;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Estilo {
    pub negrita: bool,
    pub cursiva: bool,
    pub codigo: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tramo {
    pub texto: String,
    pub estilo: Estilo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tipo {
    /// `#`..`######` (nivel 1 a 6).
    Titulo(u8),
    Parrafo,
    /// Elemento de lista; el primer tramo es el viñetado.
    Lista,
    Cita,
    /// Dentro de un bloque ``` ```.
    Codigo,
    Vacia,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Linea {
    pub tipo: Tipo,
    pub tramos: Vec<Tramo>,
}

/// Recorta a `max` bytes sin partir un carácter.
fn recortar(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut n = max;
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    &s[..n]
}

/// Une los tramos contiguos del mismo estilo.
fn juntar(v: Vec<Tramo>) -> Vec<Tramo> {
    let mut out: Vec<Tramo> = Vec::new();
    for t in v {
        if t.texto.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(u) if u.estilo == t.estilo => u.texto.push_str(&t.texto),
            _ => out.push(t),
        }
    }
    out
}

/// Busca el cierre `delim` desde `desde` (en caracteres); `None` si no hay o el contenido queda vacío.
fn cierre(cs: &[char], desde: usize, delim: &[char]) -> Option<usize> {
    let mut i = desde;
    while i + delim.len() <= cs.len() {
        if cs[i..i + delim.len()] == *delim && i > desde {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn alfanumerico(c: Option<&char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric())
}

/// Tramos de un texto en línea: `**negrita**`, `*cursiva*`, `_cursiva_`, `` `código` ``, `[texto](url)`.
fn en_linea(s: &str, base: Estilo) -> Vec<Tramo> {
    let cs: Vec<char> = s.chars().collect();
    let mut out: Vec<Tramo> = Vec::new();
    let mut plano = String::new();
    let mut i = 0;
    let vaciar = |plano: &mut String, out: &mut Vec<Tramo>| {
        if !plano.is_empty() {
            out.push(Tramo { texto: std::mem::take(plano), estilo: base });
        }
    };
    while i < cs.len() {
        let c = cs[i];
        // Negrita.
        if (c == '*' || c == '_') && cs.get(i + 1) == Some(&c) && !base.negrita && !(c == '_' && alfanumerico(i.checked_sub(1).and_then(|k| cs.get(k)))) {
            if let Some(f) = cierre(&cs, i + 2, &[c, c]) {
                vaciar(&mut plano, &mut out);
                let dentro: String = cs[i + 2..f].iter().collect();
                out.extend(en_linea(&dentro, Estilo { negrita: true, ..base }));
                i = f + 2;
                continue;
            }
        }
        // Cursiva (el `_` pegado a una letra, como en `snake_case`, no cuenta).
        if (c == '*' || c == '_') && !base.cursiva && cs.get(i + 1).is_some_and(|x| !x.is_whitespace() && *x != c) && !(c == '_' && alfanumerico(i.checked_sub(1).and_then(|k| cs.get(k)))) {
            if let Some(f) = cierre(&cs, i + 1, &[c]) {
                if !(c == '_' && alfanumerico(cs.get(f + 1))) && !cs[f - 1].is_whitespace() {
                    vaciar(&mut plano, &mut out);
                    let dentro: String = cs[i + 1..f].iter().collect();
                    out.extend(en_linea(&dentro, Estilo { cursiva: true, ..base }));
                    i = f + 1;
                    continue;
                }
            }
        }
        // Código en línea.
        if c == '`' && !base.codigo {
            if let Some(f) = cierre(&cs, i + 1, &['`']) {
                vaciar(&mut plano, &mut out);
                out.push(Tramo { texto: cs[i + 1..f].iter().collect(), estilo: Estilo { codigo: true, ..base } });
                i = f + 1;
                continue;
            }
        }
        // Enlaces `[texto](url)` e imágenes `![alt](url)`: solo se ve el texto.
        if c == '[' || (c == '!' && cs.get(i + 1) == Some(&'[')) {
            let a = if c == '!' { i + 1 } else { i };
            if let Some(f) = cierre(&cs, a + 1, &[']']).filter(|&f| cs.get(f + 1) == Some(&'(')) {
                if let Some(p) = (f + 2..cs.len()).find(|&k| cs[k] == ')') {
                    vaciar(&mut plano, &mut out);
                    let dentro: String = cs[a + 1..f].iter().collect();
                    out.extend(en_linea(&dentro, base));
                    i = p + 1;
                    continue;
                }
            }
        }
        plano.push(c);
        i += 1;
    }
    vaciar(&mut plano, &mut out);
    juntar(out)
}

/// Las primeras `max_lineas` líneas de `texto` (tras recortarlo a `max_bytes`) como líneas con estilo.
pub fn lineas_md(texto: &str, max_lineas: usize, max_bytes: usize) -> Vec<Linea> {
    let mut out: Vec<Linea> = Vec::new();
    let mut en_bloque = false;
    for cruda in recortar(texto, max_bytes).lines() {
        if out.len() >= max_lineas {
            break;
        }
        // Texto ajeno: los tabuladores pasan a espacio y se quitan controles y caracteres invisibles.
        let linea = sanear(&cruda.replace('\t', " "), None);
        let linea = linea.trim_end();
        if linea.trim_start().starts_with("```") {
            en_bloque = !en_bloque;
            continue;
        }
        if en_bloque {
            let tramos = if linea.is_empty() { vec![] } else { vec![Tramo { texto: linea.to_string(), estilo: Estilo { codigo: true, ..Default::default() } }] };
            out.push(Linea { tipo: Tipo::Codigo, tramos });
            continue;
        }
        let sin_sangria = linea.trim_start();
        let base = Estilo::default();
        if sin_sangria.is_empty() {
            out.push(Linea { tipo: Tipo::Vacia, tramos: vec![] });
        } else if let Some((nivel, resto)) = titulo(sin_sangria) {
            out.push(Linea { tipo: Tipo::Titulo(nivel), tramos: en_linea(resto, base) });
        } else if let Some(resto) = sin_sangria.strip_prefix('>') {
            out.push(Linea { tipo: Tipo::Cita, tramos: en_linea(resto.trim_start(), base) });
        } else if let Some((signo, resto)) = elemento_de_lista(sin_sangria) {
            let mut tramos = vec![Tramo { texto: signo, estilo: base }];
            tramos.extend(en_linea(resto, base));
            out.push(Linea { tipo: Tipo::Lista, tramos: juntar(tramos) });
        } else {
            out.push(Linea { tipo: Tipo::Parrafo, tramos: en_linea(sin_sangria, base) });
        }
    }
    out
}

/// `# Título`: nivel (1 a 6) y el texto; siempre con un espacio tras las almohadillas.
fn titulo(l: &str) -> Option<(u8, &str)> {
    let n = l.chars().take_while(|&c| c == '#').count();
    if !(1..=6).contains(&n) {
        return None;
    }
    l[n..].strip_prefix(' ').map(|r| (n as u8, r.trim()))
}

/// `- x`, `* x`, `+ x` (viñeta) o `1. x` (numerada, conserva su número): el signo que se enseña y el resto.
fn elemento_de_lista(l: &str) -> Option<(String, &str)> {
    for v in ["- ", "* ", "+ "] {
        if let Some(r) = l.strip_prefix(v) {
            return Some(("\u{2022} ".to_string(), r.trim_start()));
        }
    }
    let digitos = l.chars().take_while(char::is_ascii_digit).count();
    if (1..=3).contains(&digitos) {
        if let Some(r) = l[digitos..].strip_prefix(". ") {
            return Some((format!("{}. ", &l[..digitos]), r.trim_start()));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(texto: &str) -> Vec<(Tipo, Vec<(String, bool, bool, bool)>)> {
        lineas_md(texto, 12, 4096)
            .into_iter()
            .map(|l| (l.tipo, l.tramos.into_iter().map(|x| (x.texto, x.estilo.negrita, x.estilo.cursiva, x.estilo.codigo)).collect()))
            .collect()
    }

    fn plano(s: &str) -> (String, bool, bool, bool) {
        (s.to_string(), false, false, false)
    }

    #[test]
    fn titulos_de_nivel_1_a_6() {
        let v = t("# Contrato de uso\n## Seccion\n###### Fino");
        assert_eq!(v[0], (Tipo::Titulo(1), vec![plano("Contrato de uso")]));
        assert_eq!(v[1], (Tipo::Titulo(2), vec![plano("Seccion")]));
        assert_eq!(v[2], (Tipo::Titulo(6), vec![plano("Fino")]));
        // Sin espacio tras la almohadilla, o con siete, no es un titulo.
        assert_eq!(t("#sin espacio")[0].0, Tipo::Parrafo);
        assert_eq!(t("####### siete")[0].0, Tipo::Parrafo);
    }

    #[test]
    fn negrita_cursiva_y_codigo_en_linea() {
        let v = t("Hola **mundo** y *cursiva* y `code` fin");
        assert_eq!(v[0].0, Tipo::Parrafo);
        assert_eq!(
            v[0].1,
            vec![
                plano("Hola "),
                ("mundo".to_string(), true, false, false),
                plano(" y "),
                ("cursiva".to_string(), false, true, false),
                plano(" y "),
                ("code".to_string(), false, false, true),
                plano(" fin"),
            ]
        );
        let v = t("__negrita__ y _cursiva_");
        assert_eq!(v[0].1[0], ("negrita".to_string(), true, false, false));
        assert_eq!(v[0].1[2], ("cursiva".to_string(), false, true, false));
        // Cursiva dentro de negrita.
        let v = t("**mira *esto* ya**");
        assert_eq!(v[0].1, vec![("mira ".to_string(), true, false, false), ("esto".to_string(), true, true, false), (" ya".to_string(), true, false, false)]);
        // En el codigo no se interpreta nada.
        let v = t("`**no** es negrita`");
        assert_eq!(v[0].1, vec![("**no** es negrita".to_string(), false, false, true)]);
    }

    #[test]
    fn lo_que_no_cierra_se_ve_tal_cual() {
        assert_eq!(t("**sin cierre")[0].1, vec![plano("**sin cierre")]);
        assert_eq!(t("a * b * c")[0].1, vec![plano("a * b * c")], "los asteriscos con espacios no son cursiva");
        assert_eq!(t("un `abierto")[0].1, vec![plano("un `abierto")]);
        // Un guion bajo dentro de una palabra no abre cursiva.
        assert_eq!(t("usa snake_case_aqui ahora")[0].1, vec![plano("usa snake_case_aqui ahora")]);
        assert_eq!(t("2 * 3 * 4")[0].1, vec![plano("2 * 3 * 4")]);
    }

    #[test]
    fn listas_y_citas() {
        let v = t("- Logotipo: solo aprobadas\n* Paleta\n+ Mas\n1. Primero\n> cita **fuerte**");
        assert_eq!(v[0], (Tipo::Lista, vec![plano("\u{2022} Logotipo: solo aprobadas")]));
        assert_eq!(v[1].0, Tipo::Lista);
        assert_eq!(v[1].1[0].0, "\u{2022} Paleta");
        assert_eq!(v[2].1[0].0, "\u{2022} Mas");
        assert_eq!(v[3], (Tipo::Lista, vec![plano("1. Primero")]), "una lista numerada conserva su numero");
        assert_eq!(v[4].0, Tipo::Cita);
        assert_eq!(v[4].1, vec![plano("cita "), ("fuerte".to_string(), true, false, false)]);
        // El viñetado se junta con el texto plano que le sigue, pero no con la negrita.
        let v = t("- **Clave**: valor");
        assert_eq!(v[0].1, vec![plano("\u{2022} "), ("Clave".to_string(), true, false, false), plano(": valor")]);
    }

    #[test]
    fn bloques_de_codigo_se_ven_en_bruto() {
        let v = t("antes\n```rust\nlet x = **1**;\n```\ndespues");
        assert_eq!(v.len(), 3, "las vallas no se cuentan como lineas: {v:?}");
        assert_eq!(v[1], (Tipo::Codigo, vec![("let x = **1**;".to_string(), false, false, true)]));
        assert_eq!(v[2].0, Tipo::Parrafo);
    }

    #[test]
    fn enlaces_e_imagenes_dejan_solo_el_texto() {
        assert_eq!(t("ver [la guia](https://x.com/a) hoy")[0].1, vec![plano("ver la guia hoy")]);
        assert_eq!(t("![captura](img/a.png)")[0].1, vec![plano("captura")]);
        assert_eq!(t("[roto](sin cierre")[0].1, vec![plano("[roto](sin cierre")]);
    }

    #[test]
    fn solo_las_primeras_lineas_y_los_primeros_bytes() {
        let texto: String = (0..50).map(|i| format!("linea {i}\n")).collect();
        let v = lineas_md(&texto, 12, 4096);
        assert_eq!(v.len(), 12);
        assert_eq!(v[11].tramos[0].texto, "linea 11");
        // 4 KB como mucho, y sin partir un caracter.
        let largo = format!("{}\n{}", "a".repeat(5000), "segunda");
        let v = lineas_md(&largo, 12, 4096);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].tramos[0].texto.len(), 4096);
        let ene = "\u{f1}".repeat(3000);
        let v = lineas_md(&ene, 12, 4096);
        assert!(v[0].tramos[0].texto.len() <= 4096 && v[0].tramos[0].texto.chars().all(|c| c == '\u{f1}'));
        assert!(lineas_md("", 12, 4096).is_empty());
    }

    #[test]
    fn lineas_vacias_y_texto_ajeno_saneado() {
        let v = t("uno\n\ndos");
        assert_eq!(v.iter().map(|l| l.0).collect::<Vec<_>>(), [Tipo::Parrafo, Tipo::Vacia, Tipo::Parrafo]);
        // Escapes de terminal, caracteres bidireccionales y tabuladores no llegan a la vista.
        let v = t("a\u{1b}[31mb\u{202e}c\td\r");
        assert_eq!(v[0].1, vec![plano("a[31mbc d")]);
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! SVG a imagen, sin resvg: el subconjunto que arma el bot.
//!
//! Las tarjetas (#qc, #texto, el perfil, el mapa, el tweet con foto) usan
//! `rect` (con esquinas redondas), `circle`, `text`, `image` con un `data:`,
//! un `linearGradient` y un `clipPath` con un círculo. Eso es lo que se lee
//! acá; lo demás (`path`, filtros, transformaciones, CSS) se ignora sin
//! error. Hasta la 9.5 lo hacía resvg con 31 crates propios.
//!
//! Una `<image>` solo puede ser un `data:`: un SVG no lee archivos ni URLs.

use std::collections::HashMap;

use crate::media::font::{self, Tramo};
use crate::media::raster::{self, Lienzo, Mascara, Pintura, P};

/// Lo más grande que se dibuja: 4096×4096. Las tarjetas miden menos de 1000.
pub const MAX_PIXELES: u64 = 16 << 20;

// ── XML ──────────────────────────────────────────────────────────────────────

#[derive(Debug, Default)]
struct Nodo {
    nombre: String,
    attrs: Vec<(String, String)>,
    hijos: Vec<Nodo>,
    texto: String,
}

impl Nodo {
    fn attr(&self, n: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == n)
            .map(|(_, v)| v.as_str())
    }
}

fn entidades(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut resto = s;
    while let Some(i) = resto.find('&') {
        out.push_str(&resto[..i]);
        resto = &resto[i..];
        let Some(fin) = resto.find(';').filter(|&f| f < 12) else {
            out.push('&');
            resto = &resto[1..];
            continue;
        };
        let ent = &resto[1..fin];
        let c = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                u32::from_str_radix(&ent[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            _ if ent.starts_with('#') => ent[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match c {
            Some(c) => {
                out.push(c);
                resto = &resto[fin + 1..];
            }
            None => {
                out.push('&');
                resto = &resto[1..];
            }
        }
    }
    out.push_str(resto);
    out
}

/// El árbol del documento. Error si no hay un `<svg>` o está mal cerrado.
fn leer(xml: &str) -> Result<Nodo, String> {
    let mut pila: Vec<Nodo> = vec![Nodo::default()];
    let mut resto = xml;
    while !resto.is_empty() {
        let Some(i) = resto.find('<') else {
            if let Some(n) = pila.last_mut() {
                n.texto.push_str(&entidades(resto));
            }
            break;
        };
        if i > 0 {
            if let Some(n) = pila.last_mut() {
                n.texto.push_str(&entidades(&resto[..i]));
            }
        }
        resto = &resto[i..];
        if let Some(r) = resto.strip_prefix("<!--") {
            resto = r.find("-->").map_or("", |f| &r[f + 3..]);
            continue;
        }
        if resto.starts_with("<?") || resto.starts_with("<!") {
            resto = resto.find('>').map_or("", |f| &resto[f + 1..]);
            continue;
        }
        if let Some(r) = resto.strip_prefix("</") {
            let f = r.find('>').ok_or("etiqueta sin cerrar")?;
            resto = &r[f + 1..];
            if pila.len() < 2 {
                return Err("cierre de más".into());
            }
            let n = pila.pop().ok_or("cierre de más")?;
            // Lo que había dentro de un hijo de <text> (un <tspan>) es texto.
            let padre = pila.last_mut().ok_or("cierre de más")?;
            if padre.nombre == "text" {
                padre.texto.push_str(&n.texto);
            }
            padre.hijos.push(n);
            continue;
        }
        // Una etiqueta que abre: nombre, atributos, y quizás `/>`.
        let mut j = 1;
        let b = resto.as_bytes();
        while j < b.len() && !b[j].is_ascii_whitespace() && b[j] != b'>' && b[j] != b'/' {
            j += 1;
        }
        let nombre = resto[1..j].to_string();
        let mut attrs = Vec::new();
        loop {
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            if j >= b.len() {
                return Err("etiqueta sin cerrar".into());
            }
            if b[j] == b'>' {
                j += 1;
                pila.push(Nodo {
                    nombre,
                    attrs,
                    ..Default::default()
                });
                break;
            }
            if b[j] == b'/' {
                if b.get(j + 1) != Some(&b'>') {
                    return Err("etiqueta mal cerrada".into());
                }
                j += 2;
                let n = Nodo {
                    nombre,
                    attrs,
                    ..Default::default()
                };
                pila.last_mut().ok_or("sin raíz")?.hijos.push(n);
                break;
            }
            let k0 = j;
            while j < b.len()
                && b[j] != b'='
                && !b[j].is_ascii_whitespace()
                && b[j] != b'>'
                && b[j] != b'/'
            {
                j += 1;
            }
            let clave = resto[k0..j].to_string();
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            if b.get(j) != Some(&b'=') {
                attrs.push((clave, String::new()));
                continue;
            }
            j += 1;
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            let comilla = *b.get(j).ok_or("atributo sin valor")?;
            if comilla != b'"' && comilla != b'\'' {
                return Err("atributo sin comillas".into());
            }
            let v0 = j + 1;
            let fin = resto[v0..]
                .find(comilla as char)
                .ok_or("atributo sin cerrar")?
                + v0;
            attrs.push((clave, entidades(&resto[v0..fin])));
            j = fin + 1;
        }
        resto = &resto[j..];
    }
    if pila.len() != 1 {
        return Err("etiqueta sin cerrar".into());
    }
    let raiz = pila.pop().ok_or("vacío")?;
    raiz.hijos
        .into_iter()
        .find(|n| n.nombre == "svg")
        .ok_or_else(|| "SVG inválido: no hay <svg>".into())
}

// ── Valores ──────────────────────────────────────────────────────────────────

/// Un número de SVG (con `px` o `%` de `base`).
fn numero(v: Option<&str>, base: f32) -> Option<f32> {
    let v = v?.trim();
    if let Some(p) = v.strip_suffix('%') {
        return p.trim().parse::<f32>().ok().map(|x| x / 100.0 * base);
    }
    v.trim_end_matches("px")
        .trim()
        .parse()
        .ok()
        .filter(|x: &f32| x.is_finite())
}

/// Un color: `#rgb`, `#rrggbb`, `rgb(r,g,b)`, o un nombre de los comunes.
fn color(v: &str) -> Option<[f32; 4]> {
    let v = v.trim();
    let hex = |s: &str| u8::from_str_radix(s, 16).ok().map(|x| f32::from(x) / 255.0);
    if let Some(h) = v.strip_prefix('#') {
        return match h.len() {
            3 => {
                let c: Vec<f32> = h.chars().filter_map(|c| hex(&format!("{c}{c}"))).collect();
                (c.len() == 3).then(|| [c[0], c[1], c[2], 1.0])
            }
            6 | 8 => {
                let c: Vec<f32> = (0..h.len() / 2)
                    .filter_map(|i| h.get(i * 2..i * 2 + 2).and_then(hex))
                    .collect();
                (c.len() == h.len() / 2)
                    .then(|| [c[0], c[1], c[2], c.get(3).copied().unwrap_or(1.0)])
            }
            _ => None,
        };
    }
    if let Some(r) = v.strip_prefix("rgb(").or_else(|| v.strip_prefix("rgba(")) {
        let p: Vec<f32> = r
            .trim_end_matches(')')
            .split(',')
            .filter_map(|x| x.trim().parse().ok())
            .collect();
        if p.len() >= 3 {
            return Some([
                p[0] / 255.0,
                p[1] / 255.0,
                p[2] / 255.0,
                p.get(3).copied().unwrap_or(1.0),
            ]);
        }
        return None;
    }
    let (r, g, b): (u8, u8, u8) = match v.to_ascii_lowercase().as_str() {
        "black" => (0, 0, 0),
        "white" => (255, 255, 255),
        "red" => (255, 0, 0),
        "green" => (0, 128, 0),
        "blue" => (0, 0, 255),
        "yellow" => (255, 255, 0),
        "gray" | "grey" => (128, 128, 128),
        "orange" => (255, 165, 0),
        "purple" => (128, 0, 128),
        "transparent" => return Some([0.0; 4]),
        _ => return None,
    };
    Some([
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
        1.0,
    ])
}

/// Un relleno o borde: nada, un color o un degradado (`url(#id)`).
enum Tinta<'a> {
    Nada,
    Color([f32; 4]),
    Degradado(&'a Nodo),
}

struct Doc<'a> {
    defs: HashMap<&'a str, &'a Nodo>,
    /// viewBox → píxeles.
    escala: f32,
    ox: f32,
    oy: f32,
    ancho: f32,
    alto: f32,
}

impl<'a> Doc<'a> {
    fn tinta(&self, v: Option<&str>, por_defecto: Tinta<'a>) -> Tinta<'a> {
        let Some(v) = v.map(str::trim) else {
            return por_defecto;
        };
        if v == "none" {
            return Tinta::Nada;
        }
        if let Some(id) = v.strip_prefix("url(#").and_then(|r| r.split(')').next()) {
            return match self.defs.get(id.trim()) {
                Some(n) if n.nombre == "linearGradient" => Tinta::Degradado(n),
                _ => Tinta::Nada,
            };
        }
        color(v).map_or(por_defecto, Tinta::Color)
    }

    /// Un punto del viewBox, en píxeles.
    fn p(&self, x: f32, y: f32) -> P {
        ((x - self.ox) * self.escala, (y - self.oy) * self.escala)
    }

    fn pintura(
        &self,
        t: &Tinta,
        opacidad: f32,
        caja: (f32, f32, f32, f32),
    ) -> Option<Pintura<'static>> {
        match t {
            Tinta::Nada => None,
            Tinta::Color(c) => {
                let a = c[3] * opacidad;
                (a > 0.0).then(|| Pintura::Color([c[0] * a, c[1] * a, c[2] * a, a]))
            }
            Tinta::Degradado(n) => {
                let paradas: Vec<(f32, [f32; 4])> = n
                    .hijos
                    .iter()
                    .filter(|s| s.nombre == "stop")
                    .map(|s| {
                        let off = numero(s.attr("offset"), 1.0).unwrap_or(0.0).clamp(0.0, 1.0);
                        let mut c = s
                            .attr("stop-color")
                            .and_then(color)
                            .unwrap_or([0.0, 0.0, 0.0, 1.0]);
                        c[3] *= numero(s.attr("stop-opacity"), 1.0).unwrap_or(1.0) * opacidad;
                        (off, c)
                    })
                    .scan(0.0f32, |previo, (o, c)| {
                        // Una parada no puede ir antes que la anterior.
                        *previo = previo.max(o);
                        Some((*previo, c))
                    })
                    .collect();
                if paradas.is_empty() {
                    return None;
                }
                let n_ = |k: &str, d: f32| numero(n.attr(k), 1.0).unwrap_or(d);
                let (x1, y1, x2, y2) = (n_("x1", 0.0), n_("y1", 0.0), n_("x2", 1.0), n_("y2", 0.0));
                let (bx, by, bw, bh) = caja;
                let (gx, gy, x0, y0) = if n.attr("gradientUnits") == Some("userSpaceOnUse") {
                    let (a, b) = (self.p(x1, y1), self.p(x2, y2));
                    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                    let l2 = (dx * dx + dy * dy).max(1e-9);
                    (dx / l2, dy / l2, a.0, a.1)
                } else {
                    // En la caja del objeto: t se calcula en el cuadrado unidad.
                    let (dx, dy) = (x2 - x1, y2 - y1);
                    let l2 = (dx * dx + dy * dy).max(1e-9);
                    let (gx, gy) = (dx / l2 / bw.max(1e-6), dy / l2 / bh.max(1e-6));
                    (gx, gy, bx + x1 * bw, by + y1 * bh)
                };
                Some(Pintura::Degradado {
                    x0,
                    y0,
                    gx,
                    gy,
                    paradas,
                })
            }
        }
    }
}

/// Los atributos que se heredan (de `<svg>` o `<g>` a lo de adentro).
#[derive(Clone)]
struct Estilo {
    fill: Option<String>,
    stroke: Option<String>,
    stroke_width: Option<String>,
    font_family: Option<String>,
    font_size: Option<String>,
    font_weight: Option<String>,
    font_style: Option<String>,
    text_anchor: Option<String>,
    paint_order: Option<String>,
    opacidad: f32,
}

impl Estilo {
    fn de(&self, n: &Nodo) -> Estilo {
        let mut e = self.clone();
        let poner = |campo: &mut Option<String>, k: &str| {
            if let Some(v) = n.attr(k) {
                *campo = Some(v.to_string());
            }
        };
        poner(&mut e.fill, "fill");
        poner(&mut e.stroke, "stroke");
        poner(&mut e.stroke_width, "stroke-width");
        poner(&mut e.font_family, "font-family");
        poner(&mut e.font_size, "font-size");
        poner(&mut e.font_weight, "font-weight");
        poner(&mut e.font_style, "font-style");
        poner(&mut e.text_anchor, "text-anchor");
        poner(&mut e.paint_order, "paint-order");
        e
    }
}

// ── Dibujar ──────────────────────────────────────────────────────────────────

/// Un SVG a RGBA premultiplicado.
pub fn dibujar(svg: &[u8]) -> Result<(usize, usize, Vec<u8>), String> {
    let texto = std::str::from_utf8(svg).map_err(|_| "SVG inválido: no es UTF-8")?;
    let raiz = leer(texto).map_err(|e| {
        if e.starts_with("SVG") {
            e
        } else {
            format!("SVG inválido: {e}")
        }
    })?;

    let caja: Vec<f32> = raiz
        .attr("viewBox")
        .map(|v| {
            v.split(|c: char| c == ',' || c.is_whitespace())
                .filter_map(|x| x.parse().ok())
                .collect()
        })
        .unwrap_or_default();
    let ancho = numero(raiz.attr("width"), 0.0)
        .or_else(|| caja.get(2).copied())
        .unwrap_or(100.0);
    let alto = numero(raiz.attr("height"), 0.0)
        .or_else(|| caja.get(3).copied())
        .unwrap_or(100.0);
    let (w, h) = (ancho.ceil().max(1.0), alto.ceil().max(1.0));
    if (w as u64).saturating_mul(h as u64) > MAX_PIXELES || w > 1e6 || h > 1e6 {
        return Err(format!("demasiado grande: {w}x{h}"));
    }
    let (ox, oy, escala, vw, vh) = match caja.as_slice() {
        [x, y, vw, vh] if *vw > 0.0 && *vh > 0.0 => (*x, *y, (ancho / vw).min(alto / vh), *vw, *vh),
        _ => (0.0, 0.0, 1.0, ancho, alto),
    };

    let mut defs = HashMap::new();
    juntar_defs(&raiz, &mut defs);
    let doc = Doc {
        defs,
        escala,
        ox,
        oy,
        ancho: vw,
        alto: vh,
    };
    let mut lienzo = Lienzo::new(w as usize, h as usize);
    let estilo = Estilo {
        fill: None,
        stroke: None,
        stroke_width: None,
        font_family: None,
        font_size: None,
        font_weight: None,
        font_style: None,
        text_anchor: None,
        paint_order: None,
        opacidad: 1.0,
    }
    .de(&raiz);
    for hijo in &raiz.hijos {
        elemento(&doc, &mut lienzo, hijo, &estilo);
    }
    Ok((lienzo.ancho, lienzo.alto, lienzo.px))
}

fn juntar_defs<'a>(n: &'a Nodo, defs: &mut HashMap<&'a str, &'a Nodo>) {
    if let Some(id) = n.attr("id") {
        defs.insert(id, n);
    }
    for h in &n.hijos {
        juntar_defs(h, defs);
    }
}

/// Una figura en píxeles, su caja en el viewBox y si es cerrada.
type Figura = (Vec<P>, (f32, f32, f32, f32), bool);

/// Los polígonos de una figura (`rect`, `circle`, `ellipse`, `line`), en
/// píxeles, y su caja en el viewBox (para los degradados).
fn figura(doc: &Doc, n: &Nodo) -> Option<Figura> {
    let num = |k: &str, base: f32| numero(n.attr(k), base);
    let (pol, caja, cerrada) = match n.nombre.as_str() {
        "rect" => {
            let (x, y) = (
                num("x", doc.ancho).unwrap_or(0.0),
                num("y", doc.alto).unwrap_or(0.0),
            );
            let (w, h) = (num("width", doc.ancho)?, num("height", doc.alto)?);
            if w <= 0.0 || h <= 0.0 {
                return None;
            }
            let rx = num("rx", doc.ancho);
            let ry = num("ry", doc.alto).or(rx).unwrap_or(0.0);
            let rx = rx.unwrap_or(ry);
            (raster::rectangulo(x, y, w, h, rx, ry), (x, y, w, h), true)
        }
        "circle" | "ellipse" => {
            let (cx, cy) = (
                num("cx", doc.ancho).unwrap_or(0.0),
                num("cy", doc.alto).unwrap_or(0.0),
            );
            let (rx, ry) = if n.nombre == "circle" {
                let r = num("r", doc.ancho)?;
                (r, r)
            } else {
                (num("rx", doc.ancho)?, num("ry", doc.alto)?)
            };
            if rx <= 0.0 || ry <= 0.0 {
                return None;
            }
            let c = raster::circulo(0.0, 0.0, rx.max(ry) * doc.escala);
            let k = (rx / rx.max(ry), ry / rx.max(ry));
            let centro = doc.p(cx, cy);
            let pol = c
                .into_iter()
                .map(|(x, y)| (centro.0 + x * k.0, centro.1 + y * k.1))
                .collect();
            return Some((pol, (cx - rx, cy - ry, 2.0 * rx, 2.0 * ry), true));
        }
        "line" => {
            let a = (
                num("x1", doc.ancho).unwrap_or(0.0),
                num("y1", doc.alto).unwrap_or(0.0),
            );
            let b = (
                num("x2", doc.ancho).unwrap_or(0.0),
                num("y2", doc.alto).unwrap_or(0.0),
            );
            let caja = (
                a.0.min(b.0),
                a.1.min(b.1),
                (a.0 - b.0).abs(),
                (a.1 - b.1).abs(),
            );
            (vec![a, b], caja, false)
        }
        _ => return None,
    };
    let pol = pol.into_iter().map(|(x, y)| doc.p(x, y)).collect();
    Some((pol, caja, cerrada))
}

/// El `clip-path="url(#id)"` de un elemento, como máscara.
fn recorte(doc: &Doc, lienzo: &mut Lienzo, n: &Nodo) -> Option<Mascara> {
    let id = n
        .attr("clip-path")?
        .trim()
        .strip_prefix("url(#")?
        .split(')')
        .next()?;
    let clip = doc.defs.get(id.trim())?;
    let pols: Vec<Vec<P>> = clip
        .hijos
        .iter()
        .filter_map(|h| figura(doc, h))
        .filter(|f| f.2)
        .map(|f| f.0)
        .collect();
    Some(lienzo.mascara(&pols))
}

fn elemento(doc: &Doc, lienzo: &mut Lienzo, n: &Nodo, padre: &Estilo) {
    let mut e = padre.de(n);
    e.opacidad *= numero(n.attr("opacity"), 1.0)
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    match n.nombre.as_str() {
        "defs" | "linearGradient" | "radialGradient" | "clipPath" | "mask" | "style" | "title"
        | "desc" => {}
        "g" | "a" => {
            for h in &n.hijos {
                elemento(doc, lienzo, h, &e);
            }
        }
        "rect" | "circle" | "ellipse" | "line" => {
            let Some((pol, caja, cerrada)) = figura(doc, n) else {
                return;
            };
            let mascara = recorte(doc, lienzo, n);
            let fill_op = numero(n.attr("fill-opacity"), 1.0).unwrap_or(1.0) * e.opacidad;
            let stroke_op = numero(n.attr("stroke-opacity"), 1.0).unwrap_or(1.0) * e.opacidad;
            let relleno = doc.tinta(e.fill.as_deref(), Tinta::Color([0.0, 0.0, 0.0, 1.0]));
            if cerrada {
                if let Some(p) = doc.pintura(&relleno, fill_op, caja) {
                    lienzo.rellenar(std::slice::from_ref(&pol), &p, 1.0, mascara.as_ref());
                }
            }
            let borde = doc.tinta(e.stroke.as_deref(), Tinta::Nada);
            let ancho = numero(e.stroke_width.as_deref(), doc.ancho).unwrap_or(1.0) * doc.escala;
            if let Some(p) = doc.pintura(&borde, stroke_op, caja) {
                let mut piezas = Vec::new();
                raster::trazo(&pol, ancho, cerrada, &mut piezas);
                lienzo.rellenar(&piezas, &p, 1.0, mascara.as_ref());
            }
        }
        "image" => imagen(doc, lienzo, n, &e),
        "text" => texto(doc, lienzo, n, &e),
        _ => {}
    }
}

fn imagen(doc: &Doc, lienzo: &mut Lienzo, n: &Nodo, e: &Estilo) {
    let Some(href) = n.attr("href").or_else(|| n.attr("xlink:href")) else {
        return;
    };
    // Solo `data:…;base64,…`: nada de archivos ni URLs.
    let Some(datos) = href.trim().strip_prefix("data:") else {
        return;
    };
    let Some((_, b64)) = datos.split_once(";base64,") else {
        return;
    };
    let limpio: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
    let Ok(bytes) = crate::util::b64::B64.decode(&limpio) else {
        return;
    };
    let Ok(img) = crate::media::sticker::decodificar(&bytes) else {
        return;
    };
    let (iw, ih) = (img.width() as f32, img.height() as f32);
    if iw < 1.0 || ih < 1.0 {
        return;
    }
    let num = |k: &str, base: f32| numero(n.attr(k), base);
    let (x, y) = (
        num("x", doc.ancho).unwrap_or(0.0),
        num("y", doc.alto).unwrap_or(0.0),
    );
    let w = num("width", doc.ancho).unwrap_or(iw);
    let h = num("height", doc.alto).unwrap_or(ih);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    // preserveAspectRatio: `none`, o centrada que entre (meet, por defecto) o
    // que cubra (slice). Las otras alineaciones, centradas también.
    let par = n.attr("preserveAspectRatio").unwrap_or("xMidYMid meet");
    let (sx, sy) = if par.trim() == "none" {
        (w / iw, h / ih)
    } else {
        let s = if par.contains("slice") {
            (w / iw).max(h / ih)
        } else {
            (w / iw).min(h / ih)
        };
        (s, s)
    };
    let (dw, dh) = (iw * sx, ih * sy);
    let (dx, dy) = (x + (w - dw) / 2.0, y + (h - dh) / 2.0);
    // Lo que se ve: la imagen dentro de su caja (x, y, w, h).
    let (vx0, vy0) = (dx.max(x), dy.max(y));
    let (vx1, vy1) = ((dx + dw).min(x + w), (dy + dh).min(y + h));
    if vx1 <= vx0 || vy1 <= vy0 {
        return;
    }
    let mut rgba = img.into_raw();
    premultiplicar(&mut rgba);
    let origen = doc.p(dx, dy);
    let pintura = Pintura::Imagen {
        rgba: &rgba,
        ancho: iw as usize,
        alto: ih as usize,
        ox: origen.0,
        oy: origen.1,
        sx: 1.0 / (sx * doc.escala),
        sy: 1.0 / (sy * doc.escala),
    };
    let a = doc.p(vx0, vy0);
    let b = doc.p(vx1, vy1);
    let pol = vec![a, (b.0, a.1), b, (a.0, b.1)];
    let mascara = recorte(doc, lienzo, n);
    lienzo.rellenar(&[pol], &pintura, e.opacidad, mascara.as_ref());
}

fn premultiplicar(rgba: &mut [u8]) {
    for p in rgba.as_chunks_mut::<4>().0 {
        let a = u16::from(p[3]);
        if a < 255 {
            for c in &mut p[..3] {
                *c = ((u16::from(*c) * a + 127) / 255) as u8;
            }
        }
    }
}

fn peso(v: Option<&str>) -> u16 {
    match v.map(str::trim) {
        Some("bold" | "bolder") => 700,
        Some("lighter") => 300,
        Some(n) => n.parse().unwrap_or(400),
        None => 400,
    }
}

/// Las curvas cuadráticas de un glifo, en segmentos de menos de ⅒ de píxel
/// de error.
fn aplanar(tramos: &[Tramo], m: impl Fn(f32, f32) -> P, out: &mut Vec<Vec<P>>) {
    let mut actual: Vec<P> = Vec::new();
    let mut ultimo = (0.0, 0.0);
    for t in tramos {
        match *t {
            Tramo::Mover(x, y) => {
                if actual.len() > 2 {
                    out.push(std::mem::take(&mut actual));
                }
                actual.clear();
                ultimo = m(x, y);
                actual.push(ultimo);
            }
            Tramo::Linea(x, y) => {
                ultimo = m(x, y);
                actual.push(ultimo);
            }
            Tramo::Curva(cx, cy, x, y) => {
                let (c, p) = (m(cx, cy), m(x, y));
                let dd = ((ultimo.0 - 2.0 * c.0 + p.0).powi(2)
                    + (ultimo.1 - 2.0 * c.1 + p.1).powi(2))
                .sqrt();
                let n = ((dd / 0.8).sqrt().ceil() as usize).clamp(1, 64);
                for i in 1..=n {
                    let t = i as f32 / n as f32;
                    let u = 1.0 - t;
                    actual.push((
                        u * u * ultimo.0 + 2.0 * u * t * c.0 + t * t * p.0,
                        u * u * ultimo.1 + 2.0 * u * t * c.1 + t * t * p.1,
                    ));
                }
                ultimo = p;
            }
            Tramo::Cerrar => {
                if actual.len() > 2 {
                    out.push(std::mem::take(&mut actual));
                }
                actual.clear();
            }
        }
    }
    if actual.len() > 2 {
        out.push(actual);
    }
}

fn texto(doc: &Doc, lienzo: &mut Lienzo, n: &Nodo, e: &Estilo) {
    // xml:space por defecto: los blancos seguidos son uno, y sin los de los
    // bordes.
    let contenido: String = n.texto.split_whitespace().collect::<Vec<_>>().join(" ");
    if contenido.is_empty() {
        return;
    }
    let fuentes = font::sistema();
    let familia = e.font_family.as_deref().unwrap_or("sans-serif");
    let cursiva = matches!(
        e.font_style.as_deref().map(str::trim),
        Some("italic" | "oblique")
    );
    let Some(principal) = fuentes.elegir(familia, peso(e.font_weight.as_deref()), cursiva) else {
        return;
    };
    let tam = numero(e.font_size.as_deref(), 16.0).unwrap_or(16.0) * doc.escala;
    if tam <= 0.0 {
        return;
    }

    // Qué fuente y glifo para cada carácter, y dónde va.
    let mut glifos: Vec<(std::sync::Arc<font::Cara>, u16, f32)> = Vec::new();
    let mut x = 0.0f32;
    let mut previo: Option<(usize, u16)> = None;
    let cara_principal = fuentes.cara(principal);
    for c in contenido.chars() {
        let elegida = match &cara_principal {
            Some(f) if f.glifo(c) != 0 || c == ' ' => Some((principal, f.clone())),
            _ => fuentes
                .respaldo(c)
                .and_then(|i| fuentes.cara(i).map(|f| (i, f)))
                .or_else(|| cara_principal.clone().map(|f| (principal, f))),
        };
        let Some((i, cara)) = elegida else { continue };
        let g = cara.glifo(c);
        let k = tam / cara.unidades;
        if let Some((pi, pg)) = previo {
            if pi == i {
                x += cara.ajuste(pg, g) * k;
            }
        }
        glifos.push((cara.clone(), g, x));
        x += cara.avance(g) * k;
        previo = Some((i, g));
    }
    let total = x;
    let (x0, y0) = (
        numero(n.attr("x"), doc.ancho).unwrap_or(0.0),
        numero(n.attr("y"), doc.alto).unwrap_or(0.0),
    );
    let origen = doc.p(x0, y0);
    let corrimiento = match e.text_anchor.as_deref().map(str::trim) {
        Some("middle") => -total / 2.0,
        Some("end") => -total,
        _ => 0.0,
    };

    let mut pols = Vec::new();
    let mut tramos = Vec::new();
    for (cara, g, gx) in &glifos {
        tramos.clear();
        cara.contorno(*g, &mut tramos);
        let k = tam / cara.unidades;
        let bx = origen.0 + corrimiento + gx;
        aplanar(
            &tramos,
            |fx, fy| (bx + fx * k, origen.1 - fy * k),
            &mut pols,
        );
    }
    if pols.is_empty() {
        return;
    }
    let caja = (
        x0 + corrimiento / doc.escala,
        y0 - tam / doc.escala,
        total / doc.escala,
        tam / doc.escala,
    );
    let fill_op = numero(n.attr("fill-opacity"), 1.0).unwrap_or(1.0) * e.opacidad;
    let stroke_op = numero(n.attr("stroke-opacity"), 1.0).unwrap_or(1.0) * e.opacidad;
    let relleno = doc.pintura(
        &doc.tinta(e.fill.as_deref(), Tinta::Color([0.0, 0.0, 0.0, 1.0])),
        fill_op,
        caja,
    );
    let borde = doc.pintura(
        &doc.tinta(e.stroke.as_deref(), Tinta::Nada),
        stroke_op,
        caja,
    );
    let mascara = recorte(doc, lienzo, n);
    let dibujar_borde = |lienzo: &mut Lienzo| {
        if let Some(p) = &borde {
            let ancho = numero(e.stroke_width.as_deref(), doc.ancho).unwrap_or(1.0) * doc.escala;
            let mut piezas = Vec::new();
            for pol in &pols {
                raster::trazo(pol, ancho, true, &mut piezas);
            }
            lienzo.rellenar(&piezas, p, 1.0, mascara.as_ref());
        }
    };
    let borde_primero = e
        .paint_order
        .as_deref()
        .is_some_and(|v| v.trim_start().starts_with("stroke"));
    if borde_primero {
        dibujar_borde(lienzo);
    }
    if let Some(p) = &relleno {
        lienzo.rellenar(&pols, p, 1.0, mascara.as_ref());
    }
    if !borde_primero {
        dibujar_borde(lienzo);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lee_el_xml() {
        let r = leer(r#"<?xml version="1.0"?><!-- c --><svg width="10" a='b &amp; c'><g><rect x="1"/></g><text>a &lt; b &#233;<tspan>!</tspan></text></svg>"#).unwrap();
        assert_eq!(r.attr("a"), Some("b & c"));
        assert_eq!(r.hijos[0].hijos[0].attr("x"), Some("1"));
        assert_eq!(r.hijos[1].texto, "a < b é!");
        assert!(leer("hola").is_err());
        assert!(leer("<svg><g></svg>").is_err());
        assert!(leer(r#"<svg width="1"#).is_err());
    }

    #[test]
    fn colores_y_numeros() {
        assert_eq!(color("#fff"), Some([1.0, 1.0, 1.0, 1.0]));
        assert_eq!(color("#ff0000"), Some([1.0, 0.0, 0.0, 1.0]));
        assert_eq!(color("white"), Some([1.0; 4]));
        assert_eq!(color("#12"), None);
        assert_eq!(numero(Some("50%"), 200.0), Some(100.0));
        assert_eq!(numero(Some("12px"), 0.0), Some(12.0));
        assert_eq!(numero(Some("x"), 0.0), None);
    }

    #[test]
    fn rect_al_100_por_ciento_y_viewbox() {
        let (w, h, px) = dibujar(br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10" viewBox="0 0 10 5"><rect width="100%" height="100%" fill="#00ff00"/><rect x="5" width="5" height="5" fill="#f00"/></svg>"##).unwrap();
        assert_eq!((w, h), (20, 10));
        assert_eq!(&px[0..4], &[0, 255, 0, 255]);
        assert_eq!(
            &px[(5 * 20 + 15) * 4..(5 * 20 + 15) * 4 + 4],
            &[255, 0, 0, 255]
        );
    }
}

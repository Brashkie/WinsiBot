// SPDX-License-Identifier: GPL-3.0-or-later
//! Las fuentes del sistema, leídas sin crates: para el texto de las tarjetas
//! (ver svg.rs).
//!
//! Hasta la 9.5 lo hacían fontdb, ttf-parser, skrifa y rustybuzz, dentro de
//! resvg. Lo que de verdad hace falta para las tarjetas del bot es poco:
//!
//! - Un índice de las fuentes instaladas: familia, peso y si es cursiva. Se
//!   arma leyendo solo el directorio de tablas, `name` y `OS/2` de cada
//!   archivo.
//! - De una fuente elegida: qué glifo tiene cada carácter (`cmap`, formatos 4
//!   y 12), su contorno (`glyf`/`loca`, con glifos compuestos), cuánto avanza
//!   (`hmtx`) y el ajuste entre pares (`kern`).
//!
//! Los archivos se mapean a memoria con la llamada del sistema
//! (`MapViewOfFile`, `mmap`): de una fuente de 10 MB se cargan solo las
//! páginas de los glifos que se dibujan.
//!
//! Lo que no hace: fuentes CFF (`.otf` con contornos PostScript, que se saltan
//! al indexar), emojis en color (se dibuja el contorno monocromo, como antes:
//! ver `RESPALDOS`) ni formación de texto complejo (árabe, índico): cada
//! carácter es un glifo.

use crate::util::mapped::Mapa;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

// ── Lectura de bytes ─────────────────────────────────────────────────────────

fn u16_en(d: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*d.get(i)?, *d.get(i + 1)?]))
}
fn i16_en(d: &[u8], i: usize) -> Option<i16> {
    u16_en(d, i).map(|v| v as i16)
}
fn u32_en(d: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes([
        *d.get(i)?,
        *d.get(i + 1)?,
        *d.get(i + 2)?,
        *d.get(i + 3)?,
    ]))
}

/// Las tablas de una fuente: etiqueta → (desde, largo), en el archivo.
fn tablas(d: &[u8], inicio: usize) -> Option<HashMap<[u8; 4], (usize, usize)>> {
    let n = usize::from(u16_en(d, inicio + 4)?);
    let mut t = HashMap::with_capacity(n);
    for i in 0..n {
        let r = inicio + 12 + i * 16;
        let etiqueta: [u8; 4] = d.get(r..r + 4)?.try_into().ok()?;
        let desde = u32_en(d, r + 8)? as usize;
        let largo = u32_en(d, r + 12)? as usize;
        if desde.checked_add(largo)? <= d.len() {
            t.insert(etiqueta, (desde, largo));
        }
    }
    Some(t)
}

/// Dónde empieza cada fuente del archivo (más de una en un `.ttc`).
fn caras(d: &[u8]) -> Vec<usize> {
    if d.starts_with(b"ttcf") {
        let n = u32_en(d, 8).unwrap_or(0).min(256);
        (0..n)
            .filter_map(|i| u32_en(d, 12 + 4 * i as usize).map(|v| v as usize))
            .collect()
    } else {
        vec![0]
    }
}

// ── El índice ────────────────────────────────────────────────────────────────

/// Una fuente instalada.
#[derive(Debug, Clone)]
pub struct Info {
    pub ruta: PathBuf,
    /// Qué fuente del archivo (en un `.ttc`).
    pub indice: usize,
    /// En minúscula: la familia tipográfica (nameID 16) y la de siempre (1).
    pub familias: Vec<String>,
    /// 100-900.
    pub peso: u16,
    pub cursiva: bool,
}

/// El nombre `id` de la tabla `name`, preferido en inglés.
fn nombre(d: &[u8], name: (usize, usize), id: u16) -> Option<String> {
    let (base, _) = name;
    let n = usize::from(u16_en(d, base + 2)?);
    let textos = base + usize::from(u16_en(d, base + 4)?);
    let mut mejor: Option<(u8, String)> = None;
    for i in 0..n {
        let r = base + 6 + i * 12;
        if u16_en(d, r + 6)? != id {
            continue;
        }
        let (plat, idioma) = (u16_en(d, r)?, u16_en(d, r + 4)?);
        let largo = usize::from(u16_en(d, r + 8)?);
        let desde = textos + usize::from(u16_en(d, r + 10)?);
        let b = d.get(desde..desde + largo)?;
        let (texto, puntaje) = match plat {
            // Windows y Unicode: UTF-16 big endian.
            0 | 3 => {
                let u: Vec<u16> = b
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&c| u16::from_be_bytes(c))
                    .collect();
                (
                    String::from_utf16_lossy(&u),
                    if idioma == 0x409 { 3 } else { 2 },
                )
            }
            // Mac, en Roman: lo de ASCII alcanza para los nombres de familia.
            1 => (b.iter().map(|&c| c as char).collect(), 1),
            _ => continue,
        };
        if mejor.as_ref().is_none_or(|(p, _)| puntaje > *p) {
            mejor = Some((puntaje, texto));
        }
    }
    mejor.map(|(_, t)| t)
}

fn leer_info(d: &[u8], inicio: usize, ruta: &Path, indice: usize) -> Option<Info> {
    let t = tablas(d, inicio)?;
    // Solo contornos TrueType: sin `glyf` (CFF) no se sabe dibujar.
    if !t.contains_key(b"glyf") || !t.contains_key(b"loca") || !t.contains_key(b"cmap") {
        return None;
    }
    let name = *t.get(b"name")?;
    let mut familias = Vec::new();
    for id in [16, 1] {
        if let Some(f) = nombre(d, name, id) {
            let f = f.trim().to_lowercase();
            if !f.is_empty() && !familias.contains(&f) {
                familias.push(f);
            }
        }
    }
    if familias.is_empty() {
        return None;
    }
    let (mut peso, mut cursiva) = (400, false);
    if let Some(&(os2, _)) = t.get(b"OS/2") {
        peso = u16_en(d, os2 + 4).unwrap_or(400).clamp(1, 1000);
        cursiva = u16_en(d, os2 + 62).unwrap_or(0) & 1 != 0;
    } else if let Some(&(head, _)) = t.get(b"head") {
        let estilo = u16_en(d, head + 44).unwrap_or(0);
        peso = if estilo & 1 != 0 { 700 } else { 400 };
        cursiva = estilo & 2 != 0;
    }
    Some(Info {
        ruta: ruta.to_path_buf(),
        indice,
        familias,
        peso,
        cursiva,
    })
}

/// Las carpetas de fuentes del sistema, más WINSI_FUENTES.
fn carpetas() -> Vec<PathBuf> {
    let mut v = Vec::new();
    let var = |n: &str| std::env::var_os(n).map(PathBuf::from);
    if cfg!(windows) {
        v.push(
            var("WINDIR")
                .unwrap_or_else(|| "C:\\Windows".into())
                .join("Fonts"),
        );
        if let Some(l) = var("LOCALAPPDATA") {
            v.push(l.join("Microsoft\\Windows\\Fonts"));
        }
    } else if cfg!(target_os = "macos") {
        v.extend(["/System/Library/Fonts", "/Library/Fonts"].map(PathBuf::from));
        if let Some(h) = var("HOME") {
            v.push(h.join("Library/Fonts"));
        }
    } else {
        v.extend(
            [
                "/usr/share/fonts",
                "/usr/local/share/fonts",
                "/system/fonts",
            ]
            .map(PathBuf::from),
        );
        if let Some(h) = var("HOME") {
            v.push(h.join(".fonts"));
            v.push(h.join(".local/share/fonts"));
        }
        // Termux.
        if let Some(p) = var("PREFIX") {
            v.push(p.join("share/fonts"));
        }
    }
    if let Some(d) = var("WINSI_FUENTES") {
        v.push(d);
    }
    v
}

fn recorrer(dir: &Path, prof: u8, out: &mut Vec<Info>) {
    let Ok(entradas) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entradas.flatten() {
        let ruta = e.path();
        if ruta.is_dir() {
            if prof < 4 {
                recorrer(&ruta, prof + 1, out);
            }
            continue;
        }
        let ext = ruta
            .extension()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !matches!(ext.as_str(), "ttf" | "ttc" | "otf" | "otc") {
            continue;
        }
        let Some(m) = Mapa::abrir(&ruta) else {
            continue;
        };
        let d = m.bytes();
        for (i, inicio) in caras(d).into_iter().enumerate() {
            if let Some(info) = leer_info(d, inicio, &ruta, i) {
                out.push(info);
            }
        }
    }
}

/// Las fuentes y las ya abiertas.
pub struct Fuentes {
    pub caras: Vec<Info>,
    abiertas: Mutex<HashMap<usize, Option<Arc<Cara>>>>,
    respaldos: Mutex<HashMap<char, Option<usize>>>,
    sans: Option<String>,
}

/// Las fuentes del sistema, indexadas la primera vez que se piden.
pub fn sistema() -> &'static Fuentes {
    static F: OnceLock<Fuentes> = OnceLock::new();
    F.get_or_init(|| {
        let mut caras = Vec::new();
        for d in carpetas() {
            recorrer(&d, 0, &mut caras);
        }
        let f = Fuentes::con(caras);
        crate::info!("[render] {} fuentes cargadas", f.caras.len());
        f
    })
}

/// "sans-serif" a secas: la primera que haya de estas.
const SANS: [&str; 5] = [
    "arial",
    "roboto",
    "dejavu sans",
    "noto sans",
    "liberation sans",
];

/// Las fuentes de símbolos y emojis, sin serifa, en el orden en que se
/// prueban como respaldo: Windows, Linux y Android. Monocromas antes que en
/// color, como las dibujaba sharp.
const RESPALDOS: [&str; 8] = [
    "segoe ui symbol",
    "dejavu sans",
    "noto sans symbols 2",
    "noto sans symbols",
    "segoe ui emoji",
    "noto color emoji",
    "noto sans",
    "roboto",
];

impl Fuentes {
    pub fn con(caras: Vec<Info>) -> Fuentes {
        let sans = SANS
            .iter()
            .find(|s| caras.iter().any(|c| c.familias.iter().any(|f| f == *s)))
            .map(|s| s.to_string());
        Fuentes {
            caras,
            abiertas: Mutex::default(),
            respaldos: Mutex::default(),
            sans,
        }
    }

    /// La fuente `i`, abierta (y recordada).
    pub fn cara(&self, i: usize) -> Option<Arc<Cara>> {
        let mut a = self.abiertas.lock().unwrap_or_else(|e| e.into_inner());
        a.entry(i)
            .or_insert_with(|| {
                let info = self.caras.get(i)?;
                Cara::abrir(&info.ruta, info.indice).map(Arc::new)
            })
            .clone()
    }

    /// Las de una familia (o de "sans-serif").
    fn de_familia<'a>(&'a self, familia: &str) -> impl Iterator<Item = usize> + 'a {
        let f = familia
            .trim()
            .trim_matches(|c| c == '"' || c == '\'')
            .to_lowercase();
        let f = match f.as_str() {
            "sans-serif" | "system-ui" => self.sans.clone().unwrap_or(f),
            _ => f,
        };
        self.caras
            .iter()
            .enumerate()
            .filter(move |(_, c)| c.familias.contains(&f))
            .map(|(i, _)| i)
    }

    /// La fuente de una lista `font-family`, con el peso y estilo más cercanos
    /// (como CSS: para negrita, primero las más pesadas).
    pub fn elegir(&self, familias: &str, peso: u16, cursiva: bool) -> Option<usize> {
        for familia in familias.split(',').chain(["sans-serif"]) {
            let candidatas: Vec<usize> = self.de_familia(familia).collect();
            if candidatas.is_empty() {
                continue;
            }
            let distancia = |i: &usize| {
                let c = &self.caras[*i];
                let p = i32::from(c.peso);
                let q = i32::from(peso);
                // Más pesada que lo pedido, si se pidió negrita; más liviana, si no.
                let d = if peso >= 500 {
                    if p >= q {
                        p - q
                    } else {
                        1000 + q - p
                    }
                } else if p <= q {
                    q - p
                } else {
                    1000 + p - q
                };
                d + if c.cursiva == cursiva { 0 } else { 10_000 }
            };
            return candidatas.into_iter().min_by_key(distancia);
        }
        None
    }

    /// La fuente para un carácter que la del texto no tiene (un ⚔, un ♡).
    ///
    /// Primero [`RESPALDOS`], todas sin serifa, de peso normal antes que el
    /// resto; si ninguna, cualquiera sin letras latinas (que tapa solo el
    /// hueco); y si no, cualquiera que lo tenga. Se recuerda por carácter.
    pub fn respaldo(&self, c: char) -> Option<usize> {
        if let Some(&r) = self
            .respaldos
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&c)
        {
            return r;
        }
        let tiene = |i: usize, c: char| self.cara(i).is_some_and(|f| f.glifo(c) != 0);
        let r = RESPALDOS
            .iter()
            .find_map(|familia| {
                let mut v: Vec<usize> = self.de_familia(familia).collect();
                v.sort_by_key(|&i| (self.caras[i].peso != 400 || self.caras[i].cursiva) as u8);
                v.into_iter().find(|&i| tiene(i, c))
            })
            .or_else(|| (0..self.caras.len()).find(|&i| tiene(i, c) && !tiene(i, 'a')))
            .or_else(|| (0..self.caras.len()).find(|&i| tiene(i, c)));
        self.respaldos
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(c, r);
        r
    }
}

// ── Una fuente abierta ───────────────────────────────────────────────────────

/// Un tramo del contorno de un glifo, en unidades de la fuente (y hacia arriba).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tramo {
    Mover(f32, f32),
    Linea(f32, f32),
    Curva(f32, f32, f32, f32),
    Cerrar,
}

pub struct Cara {
    mapa: Mapa,
    pub unidades: f32,
    cmap: (usize, u16),
    glyf: usize,
    loca: usize,
    loca_larga: bool,
    glifos: u16,
    hmtx: usize,
    metricas: u16,
    /// Los pares del `kern` formato 0: (desde, cuántos).
    kern: Option<(usize, usize)>,
}

impl Cara {
    pub fn abrir(ruta: &Path, indice: usize) -> Option<Cara> {
        let mapa = Mapa::abrir(ruta)?;
        let d = mapa.bytes();
        let inicio = *caras(d).get(indice)?;
        let t = tablas(d, inicio)?;
        let head = t.get(b"head")?.0;
        let unidades = f32::from(u16_en(d, head + 18)?.max(1));
        let loca_larga = i16_en(d, head + 50)? != 0;
        let glifos = u16_en(d, t.get(b"maxp")?.0 + 4)?;
        let metricas = u16_en(d, t.get(b"hhea")?.0 + 34)?.max(1);
        let cmap = elegir_cmap(d, t.get(b"cmap")?.0)?;
        let kern = t.get(b"kern").and_then(|&(k, _)| {
            // Versión 0, la primera subtabla, formato 0, horizontal.
            if u16_en(d, k)? != 0 || u16_en(d, k + 2)? == 0 {
                return None;
            }
            let cobertura = u16_en(d, k + 4 + 4)?;
            if cobertura >> 8 != 0 || cobertura & 1 == 0 {
                return None;
            }
            Some((k + 4 + 14, usize::from(u16_en(d, k + 4 + 6)?)))
        });
        Some(Cara {
            unidades,
            cmap,
            glyf: t.get(b"glyf")?.0,
            loca: t.get(b"loca")?.0,
            loca_larga,
            glifos,
            hmtx: t.get(b"hmtx")?.0,
            metricas,
            kern,
            mapa,
        })
    }

    fn d(&self) -> &[u8] {
        self.mapa.bytes()
    }

    /// El glifo de un carácter; 0 si no lo tiene.
    pub fn glifo(&self, c: char) -> u16 {
        buscar_cmap(self.d(), self.cmap, c as u32).unwrap_or(0)
    }

    /// Cuánto avanza un glifo, en unidades.
    pub fn avance(&self, g: u16) -> f32 {
        let i = usize::from(g.min(self.metricas - 1));
        f32::from(u16_en(self.d(), self.hmtx + i * 4).unwrap_or(0))
    }

    /// El ajuste entre dos glifos seguidos, en unidades.
    pub fn ajuste(&self, a: u16, b: u16) -> f32 {
        let Some((desde, n)) = self.kern else {
            return 0.0;
        };
        let d = self.d();
        let clave = (u32::from(a) << 16) | u32::from(b);
        let (mut lo, mut hi) = (0usize, n);
        while lo < hi {
            let m = (lo + hi) / 2;
            let r = desde + m * 6;
            let Some(k) = u32_en(d, r) else { return 0.0 };
            match k.cmp(&clave) {
                std::cmp::Ordering::Less => lo = m + 1,
                std::cmp::Ordering::Greater => hi = m,
                std::cmp::Ordering::Equal => return f32::from(i16_en(d, r + 4).unwrap_or(0)),
            }
        }
        0.0
    }

    /// El contorno de un glifo, con `(a, b, c, d, e, f)` aplicado a cada punto.
    pub fn contorno(&self, g: u16, out: &mut Vec<Tramo>) {
        self.contorno_con(g, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], out, 0);
    }

    fn rango(&self, g: u16) -> Option<(usize, usize)> {
        if g >= self.glifos {
            return None;
        }
        let d = self.d();
        let i = usize::from(g);
        let (a, b) = if self.loca_larga {
            (
                u32_en(d, self.loca + i * 4)? as usize,
                u32_en(d, self.loca + i * 4 + 4)? as usize,
            )
        } else {
            (
                usize::from(u16_en(d, self.loca + i * 2)?) * 2,
                usize::from(u16_en(d, self.loca + i * 2 + 2)?) * 2,
            )
        };
        (b > a).then_some((self.glyf + a, self.glyf + b))
    }

    fn contorno_con(&self, g: u16, m: [f32; 6], out: &mut Vec<Tramo>, prof: u8) {
        let Some((ini, fin)) = self.rango(g) else {
            return;
        };
        let d = &self.d()[..fin.min(self.d().len())];
        let Some(n) = i16_en(d, ini) else { return };
        if n >= 0 {
            let _ = simple(d, ini, n as usize, m, out);
        } else if prof < 8 {
            let _ = self.compuesto(d, ini + 10, m, out, prof);
        }
    }

    fn compuesto(
        &self,
        d: &[u8],
        mut p: usize,
        m: [f32; 6],
        out: &mut Vec<Tramo>,
        prof: u8,
    ) -> Option<()> {
        loop {
            let flags = u16_en(d, p)?;
            let g = u16_en(d, p + 2)?;
            p += 4;
            let (dx, dy) = if flags & 1 != 0 {
                let v = (f32::from(i16_en(d, p)?), f32::from(i16_en(d, p + 2)?));
                p += 4;
                v
            } else {
                let v = (f32::from(*d.get(p)? as i8), f32::from(*d.get(p + 1)? as i8));
                p += 2;
                v
            };
            // Sin ARGS_ARE_XY_VALUES son puntos a hacer coincidir: casi nadie
            // lo usa; se dibuja sin mover.
            let (dx, dy) = if flags & 2 != 0 { (dx, dy) } else { (0.0, 0.0) };
            let f2 = |i: usize| i16_en(d, i).map(|v| f32::from(v) / 16384.0);
            let (a, b, c, e) = if flags & 0x08 != 0 {
                let s = f2(p)?;
                p += 2;
                (s, 0.0, 0.0, s)
            } else if flags & 0x40 != 0 {
                let v = (f2(p)?, 0.0, 0.0, f2(p + 2)?);
                p += 4;
                v
            } else if flags & 0x80 != 0 {
                let v = (f2(p)?, f2(p + 2)?, f2(p + 4)?, f2(p + 6)?);
                p += 8;
                v
            } else {
                (1.0, 0.0, 0.0, 1.0)
            };
            // El del componente, después el de afuera.
            let hijo = [
                m[0] * a + m[2] * b,
                m[1] * a + m[3] * b,
                m[0] * c + m[2] * e,
                m[1] * c + m[3] * e,
                m[0] * dx + m[2] * dy + m[4],
                m[1] * dx + m[3] * dy + m[5],
            ];
            self.contorno_con(g, hijo, out, prof + 1);
            if flags & 0x20 == 0 {
                return Some(());
            }
        }
    }
}

/// Un glifo simple: los contornos de puntos, con los "fuera de la curva" de
/// TrueType (curvas cuadráticas, y el punto medio implícito entre dos).
fn simple(d: &[u8], ini: usize, contornos: usize, m: [f32; 6], out: &mut Vec<Tramo>) -> Option<()> {
    let mut p = ini + 10;
    let mut finales = Vec::with_capacity(contornos);
    for _ in 0..contornos {
        finales.push(usize::from(u16_en(d, p)?));
        p += 2;
    }
    let puntos = finales.last().map_or(0, |&u| u + 1);
    p += 2 + usize::from(u16_en(d, p)?);
    let mut flags = Vec::with_capacity(puntos);
    while flags.len() < puntos {
        let f = *d.get(p)?;
        p += 1;
        flags.push(f);
        if f & 8 != 0 {
            let r = *d.get(p)?;
            p += 1;
            for _ in 0..r {
                flags.push(f);
            }
        }
    }
    flags.truncate(puntos);
    let mut coord = |corto: u8, igual: u8| -> Option<Vec<i32>> {
        let mut v = Vec::with_capacity(puntos);
        let mut acc = 0i32;
        for &f in &flags {
            if f & corto != 0 {
                let b = i32::from(*d.get(p)?);
                p += 1;
                acc += if f & igual != 0 { b } else { -b };
            } else if f & igual == 0 {
                acc += i32::from(i16_en(d, p)?);
                p += 2;
            }
            v.push(acc);
        }
        Some(v)
    };
    let xs = coord(0x02, 0x10)?;
    let ys = coord(0x04, 0x20)?;
    let t = |i: usize| {
        let (x, y) = (xs[i] as f32, ys[i] as f32);
        (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
    };
    let mut ini_c = 0;
    for &fin in &finales {
        if fin < ini_c || fin >= puntos {
            break;
        }
        let n = fin - ini_c + 1;
        let en = |k: usize| flags[ini_c + k % n] & 1 != 0;
        let pt = |k: usize| t(ini_c + k % n);
        let medio = |a: (f32, f32), b: (f32, f32)| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
        // Empezar en un punto sobre la curva (o en el medio de los dos primeros).
        let (arranque, primero) = match (0..n).find(|&k| en(k)) {
            Some(k) => (k, pt(k)),
            None => (0, medio(pt(0), pt(1))),
        };
        out.push(Tramo::Mover(primero.0, primero.1));
        let mut control: Option<(f32, f32)> = None;
        for k in 1..=n {
            let i = arranque + k;
            let q = pt(i);
            if en(i) {
                match control.take() {
                    Some(c) => out.push(Tramo::Curva(c.0, c.1, q.0, q.1)),
                    None => out.push(Tramo::Linea(q.0, q.1)),
                }
            } else if let Some(c) = control {
                let mm = medio(c, q);
                out.push(Tramo::Curva(c.0, c.1, mm.0, mm.1));
                control = Some(q);
            } else {
                control = Some(q);
            }
        }
        if let Some(c) = control {
            out.push(Tramo::Curva(c.0, c.1, primero.0, primero.1));
        }
        out.push(Tramo::Cerrar);
        ini_c = fin + 1;
    }
    Some(())
}

/// La mejor subtabla de `cmap`: Unicode completo (formato 12) o el plano
/// básico (formato 4).
fn elegir_cmap(d: &[u8], cmap: usize) -> Option<(usize, u16)> {
    let n = usize::from(u16_en(d, cmap + 2)?);
    let mut mejor: Option<(u8, usize, u16)> = None;
    for i in 0..n {
        let r = cmap + 4 + i * 8;
        let (plat, enc) = (u16_en(d, r)?, u16_en(d, r + 2)?);
        let sub = cmap + u32_en(d, r + 4)? as usize;
        let formato = u16_en(d, sub)?;
        let puntaje = match (plat, enc, formato) {
            (3, 10, 12) | (0, 4, 12) | (0, 6, 12) => 4,
            (0, _, 12) => 3,
            (3, 1, 4) | (0, 3, 4) => 2,
            (0, _, 4) | (3, 0, 4) => 1,
            _ => continue,
        };
        if mejor.is_none_or(|(p, _, _)| puntaje > p) {
            mejor = Some((puntaje, sub, formato));
        }
    }
    mejor.map(|(_, s, f)| (s, f))
}

fn buscar_cmap(d: &[u8], (sub, formato): (usize, u16), c: u32) -> Option<u16> {
    match formato {
        4 => {
            if c > 0xFFFF {
                return None;
            }
            let segs = usize::from(u16_en(d, sub + 6)? / 2);
            let finales = sub + 14;
            let inicios = finales + segs * 2 + 2;
            let deltas = inicios + segs * 2;
            let rangos = deltas + segs * 2;
            let (mut lo, mut hi) = (0, segs);
            while lo < hi {
                let m = (lo + hi) / 2;
                if u32::from(u16_en(d, finales + m * 2)?) < c {
                    lo = m + 1;
                } else {
                    hi = m;
                }
            }
            if lo >= segs || u32::from(u16_en(d, inicios + lo * 2)?) > c {
                return None;
            }
            let delta = u16_en(d, deltas + lo * 2)?;
            let rango = usize::from(u16_en(d, rangos + lo * 2)?);
            let g = if rango == 0 {
                (c as u16).wrapping_add(delta)
            } else {
                let i = rangos
                    + lo * 2
                    + rango
                    + (c - u32::from(u16_en(d, inicios + lo * 2)?)) as usize * 2;
                let g = u16_en(d, i)?;
                if g == 0 {
                    0
                } else {
                    g.wrapping_add(delta)
                }
            };
            Some(g)
        }
        12 => {
            let n = u32_en(d, sub + 12)? as usize;
            let (mut lo, mut hi) = (0, n);
            while lo < hi {
                let m = (lo + hi) / 2;
                let r = sub + 16 + m * 12;
                let (ini, fin) = (u32_en(d, r)?, u32_en(d, r + 4)?);
                if fin < c {
                    lo = m + 1;
                } else if ini > c {
                    hi = m;
                } else {
                    return u16::try_from(u32_en(d, r + 8)? + (c - ini)).ok();
                }
            }
            None
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arial() -> Option<Cara> {
        let p = Path::new("C:\\Windows\\Fonts\\arial.ttf");
        p.exists().then(|| Cara::abrir(p, 0).unwrap())
    }

    #[test]
    fn lee_arial_si_esta() {
        let Some(a) = arial() else { return };
        assert_eq!(a.unidades, 2048.0);
        let g = a.glifo('A');
        assert_ne!(g, 0);
        assert_eq!(a.glifo('\u{10FFFF}'), 0);
        // Ancho de la A de Arial: 1366 unidades.
        assert_eq!(a.avance(g), 1366.0);
        // "AV" se acerca en Arial.
        assert!(a.ajuste(g, a.glifo('V')) < 0.0);
        let mut t = Vec::new();
        a.contorno(a.glifo('o'), &mut t);
        // Dos contornos (por fuera y el hueco), cerrados, con curvas.
        assert_eq!(
            t.iter().filter(|x| matches!(x, Tramo::Mover(..))).count(),
            2
        );
        assert_eq!(t.iter().filter(|x| matches!(x, Tramo::Cerrar)).count(), 2);
        assert!(t.iter().any(|x| matches!(x, Tramo::Curva(..))));
        // La "é" es un glifo compuesto (e + acento): dos o más contornos.
        let mut t = Vec::new();
        a.contorno(a.glifo('é'), &mut t);
        assert!(t.iter().filter(|x| matches!(x, Tramo::Mover(..))).count() >= 2);
    }

    #[test]
    fn indexa_y_elige_como_css() {
        let f = sistema();
        if !f
            .caras
            .iter()
            .any(|c| c.familias.iter().any(|n| n == "arial"))
        {
            return;
        }
        let normal = f.elegir("Arial, sans-serif", 400, false).unwrap();
        let negrita = f.elegir("Arial, sans-serif", 700, false).unwrap();
        let negra = f.elegir("Arial", 900, false).unwrap();
        assert_eq!(f.caras[normal].peso, 400);
        assert_eq!(f.caras[negrita].peso, 700);
        assert!(f.caras[negra].peso >= 700);
        assert!(!f.caras[normal].cursiva);
        let cursiva = f.elegir("Arial", 400, true).unwrap();
        assert!(f.caras[cursiva].cursiva);
        // Una familia que no está cae en sans-serif.
        assert!(f.elegir("NoExisteEstaFuente", 400, false).is_some());
        // ⚔ no está en Arial: el respaldo lo tiene.
        let r = f.respaldo('⚔').unwrap();
        assert_ne!(f.cara(r).unwrap().glifo('⚔'), 0);
    }
}

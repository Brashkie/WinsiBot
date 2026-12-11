// SPDX-License-Identifier: GPL-3.0-or-later
//! PNG sin crates: leer cualquiera y escribir los de 8 bits.
//!
//! Leer: los cinco tipos de color, profundidades de 1 a 16 bits, paleta con
//! `tRNS`, y entrelazado Adam7. Sale como gris, RGB o RGBA de 8 bits (los de
//! 16 bits se bajan a 8 redondeando, y gris con alfa pasa a RGBA).
//!
//! Escribir: RGBA, RGB o gris de 8 bits, con el filtro de cada fila elegido
//! por la menor suma de diferencias (como el "adaptativo" de libpng), y zlib.rs.

use crate::media::imaging::{DynamicImage, GrayImage, RgbImage, RgbaImage};
use crate::media::zlib;

const FIRMA: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// Lo más grande que se lee: lo mismo que un sticker.
const MAX_PIXELES: u64 = crate::media::sticker::MAX_PIXELES;

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = i16::from(a) + i16::from(b) - i16::from(c);
    let (pa, pb, pc) = (
        (p - i16::from(a)).abs(),
        (p - i16::from(b)).abs(),
        (p - i16::from(c)).abs(),
    );
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// Paeth sin ramas: la que se vectoriza.
#[inline]
fn paeth_rapido(a: u8, b: u8, c: u8) -> u8 {
    let (ia, ib, ic) = (i16::from(a), i16::from(b), i16::from(c));
    let pa = (ib - ic).abs();
    let pb = (ia - ic).abs();
    let pc = (ia + ib - 2 * ic).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

#[cfg(feature = "native")]
unsafe extern "C" {
    fn winsi_png_unfilter(
        tipo: u32,
        fila: *mut u8,
        previa: *const u8,
        largo: usize,
        bpp: usize,
    ) -> u32;
    #[cfg(winsi_v3)]
    fn winsi_png_unfilter_v3(
        tipo: u32,
        fila: *mut u8,
        previa: *const u8,
        largo: usize,
        bpp: usize,
    ) -> u32;
}

/// Deshace el filtro de una fila, en su lugar. `bpp`: bytes por píxel (≥1).
fn desfiltrar(tipo: u8, fila: &mut [u8], previa: &[u8], bpp: usize) -> Result<(), String> {
    let previa = &previa[..fila.len()];
    #[cfg(feature = "native")]
    if fila.len().is_multiple_of(bpp) {
        // SAFETY: las dos filas miden lo mismo, un múltiplo de `bpp`.
        let hecho = unsafe {
            crate::zig!(
                winsi_png_unfilter,
                winsi_png_unfilter_v3,
                u32::from(tipo),
                fila.as_mut_ptr(),
                previa.as_ptr(),
                fila.len(),
                bpp,
            )
        };
        if hecho != 0 {
            return Ok(());
        }
    }
    match tipo {
        0 => {}
        1 => {
            for i in bpp..fila.len() {
                fila[i] = fila[i].wrapping_add(fila[i - bpp]);
            }
        }
        2 => {
            for (x, &p) in fila.iter_mut().zip(previa) {
                *x = x.wrapping_add(p);
            }
        }
        3 => {
            for i in 0..bpp.min(fila.len()) {
                fila[i] = fila[i].wrapping_add(previa[i] / 2);
            }
            for i in bpp..fila.len() {
                fila[i] = fila[i]
                    .wrapping_add(((u16::from(fila[i - bpp]) + u16::from(previa[i])) / 2) as u8);
            }
        }
        4 => {
            for i in 0..bpp.min(fila.len()) {
                fila[i] = fila[i].wrapping_add(previa[i]);
            }
            for i in bpp..fila.len() {
                fila[i] =
                    fila[i].wrapping_add(paeth_rapido(fila[i - bpp], previa[i], previa[i - bpp]));
            }
        }
        _ => return Err(format!("filtro PNG inválido: {tipo}")),
    }
    Ok(())
}

struct Cabecera {
    ancho: u32,
    alto: u32,
    bits: u8,
    color: u8,
    entrelazado: bool,
}

impl Cabecera {
    fn canales(&self) -> usize {
        match self.color {
            0 | 3 => 1,
            2 => 3,
            4 => 2,
            _ => 4,
        }
    }

    /// Bytes de una fila de `w` píxeles, sin el byte del filtro.
    fn bytes_fila(&self, w: u32) -> usize {
        (w as usize * self.canales() * usize::from(self.bits)).div_ceil(8)
    }
}

/// Un PNG a imagen.
pub fn decodificar(b: &[u8]) -> Result<DynamicImage, String> {
    if !b.starts_with(FIRMA) {
        return Err("no es PNG".into());
    }
    let mut i = 8;
    let mut cab: Option<Cabecera> = None;
    let mut paleta: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat: Vec<u8> = Vec::new();
    while i + 8 <= b.len() {
        let largo = u32::from_be_bytes(b[i..i + 4].try_into().expect("4")) as usize;
        let tipo = &b[i + 4..i + 8];
        let datos = b.get(i + 8..i + 8 + largo).ok_or("PNG cortado")?;
        match tipo {
            b"IHDR" => {
                if largo < 13 {
                    return Err("IHDR inválido".into());
                }
                let c = Cabecera {
                    ancho: u32::from_be_bytes(datos[0..4].try_into().expect("4")),
                    alto: u32::from_be_bytes(datos[4..8].try_into().expect("4")),
                    bits: datos[8],
                    color: datos[9],
                    entrelazado: datos[12] == 1,
                };
                let valido = match c.color {
                    0 => matches!(c.bits, 1 | 2 | 4 | 8 | 16),
                    3 => matches!(c.bits, 1 | 2 | 4 | 8),
                    2 | 4 | 6 => matches!(c.bits, 8 | 16),
                    _ => false,
                };
                if !valido || c.ancho == 0 || c.alto == 0 {
                    return Err("IHDR inválido".into());
                }
                if u64::from(c.ancho) * u64::from(c.alto) > MAX_PIXELES {
                    return Err(format!("demasiado grande: {}x{}", c.ancho, c.alto));
                }
                cab = Some(c);
            }
            b"PLTE" => {
                paleta = datos
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|c| [c[0], c[1], c[2]])
                    .collect()
            }
            b"tRNS" => trns = datos.to_vec(),
            b"IDAT" => idat.extend_from_slice(datos),
            b"IEND" => break,
            _ => {}
        }
        i += 12 + largo;
    }
    let cab = cab.ok_or("PNG sin IHDR")?;
    if cab.color == 3 && paleta.is_empty() {
        return Err("PNG con paleta y sin PLTE".into());
    }
    // Lo que ocupan las filas filtradas, con todas las pasadas.
    let pasadas: Vec<(u32, u32, u32, u32)> = if cab.entrelazado {
        vec![
            (0, 0, 8, 8),
            (4, 0, 8, 8),
            (0, 4, 4, 8),
            (2, 0, 4, 4),
            (0, 2, 2, 4),
            (1, 0, 2, 2),
            (0, 1, 1, 2),
        ]
    } else {
        vec![(0, 0, 1, 1)]
    };
    let tam_pasada = |&(x0, y0, dx, dy): &(u32, u32, u32, u32)| {
        let w = (cab.ancho.saturating_sub(x0)).div_ceil(dx);
        let h = (cab.alto.saturating_sub(y0)).div_ceil(dy);
        (w, h)
    };
    let total: usize = pasadas
        .iter()
        .map(|p| {
            let (w, h) = tam_pasada(p);
            if w == 0 || h == 0 {
                0
            } else {
                (cab.bytes_fila(w) + 1) * h as usize
            }
        })
        .sum();
    let crudo = zlib::inflar(&idat, total)?;
    if crudo.len() < total {
        return Err("PNG cortado".into());
    }

    if !cab.entrelazado && cab.bits == 8 {
        return directo(cab, crudo, &paleta, &trns);
    }

    // Cada píxel a RGBA de 16 bits por canal (así se tratan juntos 8 y 16).
    let (w, h) = (cab.ancho as usize, cab.alto as usize);
    let n = cab.canales();
    let bpp = (n * usize::from(cab.bits)).div_ceil(8).max(1);
    let mut rgba = vec![0u16; w * h * 4];
    let max = (1u32 << cab.bits) - 1;
    let escala = |v: u32| -> u16 { (v * 65535 / max) as u16 };
    let mut pos = 0;
    for p in &pasadas {
        let (pw, ph) = tam_pasada(p);
        if pw == 0 || ph == 0 {
            continue;
        }
        let bf = cab.bytes_fila(pw);
        let mut previa = vec![0u8; bf];
        let mut fila = vec![0u8; bf];
        for fy in 0..ph {
            let tipo = crudo[pos];
            fila.copy_from_slice(&crudo[pos + 1..pos + 1 + bf]);
            pos += bf + 1;
            desfiltrar(tipo, &mut fila, &previa, bpp)?;
            let y = (p.1 + fy * p.3) as usize;
            for fx in 0..pw as usize {
                let x = p.0 as usize + fx * p.2 as usize;
                // Las muestras del píxel.
                let muestra = |c: usize| -> u32 {
                    let k = fx * n + c;
                    match cab.bits {
                        16 => u32::from(u16::from_be_bytes([fila[k * 2], fila[k * 2 + 1]])),
                        8 => u32::from(fila[k]),
                        bits => {
                            let bit = k * usize::from(bits);
                            let byte = fila[bit / 8];
                            let corrimiento = 8 - usize::from(bits) - bit % 8;
                            u32::from(byte >> corrimiento) & max
                        }
                    }
                };
                let px: [u16; 4] = match cab.color {
                    0 => {
                        let g = muestra(0);
                        let transparente = trns.len() >= 2
                            && u32::from(u16::from_be_bytes([trns[0], trns[1]])) == g;
                        let g = escala(g);
                        [g, g, g, if transparente { 0 } else { 65535 }]
                    }
                    2 => {
                        let (r, g, bb) = (muestra(0), muestra(1), muestra(2));
                        let transparente = trns.len() >= 6
                            && [r, g, bb]
                                == [0, 2, 4]
                                    .map(|k| u32::from(u16::from_be_bytes([trns[k], trns[k + 1]])));
                        [
                            escala(r),
                            escala(g),
                            escala(bb),
                            if transparente { 0 } else { 65535 },
                        ]
                    }
                    3 => {
                        let k = muestra(0) as usize;
                        let c = paleta.get(k).copied().unwrap_or([0, 0, 0]);
                        let a = trns.get(k).copied().unwrap_or(255);
                        [c[0], c[1], c[2], a].map(|v| u16::from(v) * 257)
                    }
                    4 => {
                        let g = escala(muestra(0));
                        [g, g, g, escala(muestra(1))]
                    }
                    _ => [
                        escala(muestra(0)),
                        escala(muestra(1)),
                        escala(muestra(2)),
                        escala(muestra(3)),
                    ],
                };
                rgba[(y * w + x) * 4..][..4].copy_from_slice(&px);
            }
            std::mem::swap(&mut previa, &mut fila);
        }
    }

    // A 8 bits, en el formato más chico que lo represente.
    let a8 = |v: u16| -> u8 { ((u32::from(v) + 128) / 257) as u8 };
    let con_alfa = cab.color == 4 || cab.color == 6 || !trns.is_empty();
    let (w32, h32) = (cab.ancho, cab.alto);
    Ok(if con_alfa {
        DynamicImage::ImageRgba8(
            RgbaImage::from_raw(w32, h32, rgba.iter().map(|&v| a8(v)).collect()).ok_or("tamaño")?,
        )
    } else if cab.color == 0 {
        DynamicImage::ImageLuma8(
            GrayImage::from_raw(
                w32,
                h32,
                rgba.as_chunks::<4>().0.iter().map(|p| a8(p[0])).collect(),
            )
            .ok_or("tamaño")?,
        )
    } else {
        DynamicImage::ImageRgb8(
            RgbImage::from_raw(
                w32,
                h32,
                rgba.as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|p| [a8(p[0]), a8(p[1]), a8(p[2])])
                    .collect(),
            )
            .ok_or("tamaño")?,
        )
    })
}

/// Lo común —8 bits, sin entrelazar—: el filtro se deshace en el mismo búfer
/// que dejó zlib, y las filas se copian tal cual (o por la paleta).
fn directo(
    cab: Cabecera,
    mut crudo: Vec<u8>,
    paleta: &[[u8; 3]],
    trns: &[u8],
) -> Result<DynamicImage, String> {
    let (w, h) = (cab.ancho as usize, cab.alto as usize);
    let n = cab.canales();
    let bf = w * n;
    // Cada fila se corre a su lugar, sin el byte del filtro, y se deshace ahí:
    // la de arriba ya está pegada a ella.
    let cero = vec![0u8; bf];
    for y in 0..h {
        let i = y * (bf + 1);
        let tipo = crudo[i];
        crudo.copy_within(i + 1..i + 1 + bf, y * bf);
        let (antes, fila) = crudo.split_at_mut(y * bf);
        let previa = if y == 0 {
            &cero
        } else {
            &antes[(y - 1) * bf..]
        };
        desfiltrar(tipo, &mut fila[..bf], previa, n)?;
    }
    crudo.truncate(h * bf);
    let (w32, h32) = (cab.ancho, cab.alto);
    let rgba = |v: Vec<u8>| {
        RgbaImage::from_raw(w32, h32, v)
            .map(DynamicImage::ImageRgba8)
            .ok_or_else(|| "tamaño".to_string())
    };
    let rgb = |v: Vec<u8>| {
        RgbImage::from_raw(w32, h32, v)
            .map(DynamicImage::ImageRgb8)
            .ok_or_else(|| "tamaño".to_string())
    };
    match cab.color {
        6 => rgba(crudo),
        2 if trns.len() < 6 => rgb(crudo),
        2 => {
            let t = [trns[1], trns[3], trns[5]];
            let px = crudo.as_chunks::<3>().0.iter();
            rgba(
                px.flat_map(|p| [p[0], p[1], p[2], if *p == t { 0 } else { 255 }])
                    .collect(),
            )
        }
        0 if trns.len() < 2 => GrayImage::from_raw(w32, h32, crudo)
            .map(DynamicImage::ImageLuma8)
            .ok_or_else(|| "tamaño".into()),
        0 => {
            let alfa = |g: u8| if g == trns[1] { 0 } else { 255 };
            rgba(crudo.iter().flat_map(|&g| [g, g, g, alfa(g)]).collect())
        }
        4 => {
            let px = crudo.as_chunks::<2>().0.iter();
            rgba(px.flat_map(|p| [p[0], p[0], p[0], p[1]]).collect())
        }
        _ => {
            // Paleta: a RGBA si hay transparencia, a RGB si no.
            let mut tabla = [[0u8, 0, 0, 255]; 256];
            for (k, c) in paleta.iter().enumerate().take(256) {
                tabla[k] = [c[0], c[1], c[2], trns.get(k).copied().unwrap_or(255)];
            }
            let px = crudo.iter().map(|&k| tabla[usize::from(k)]);
            if trns.is_empty() {
                rgb(px.flat_map(|[r, g, b, _]| [r, g, b]).collect())
            } else {
                rgba(px.flatten().collect())
            }
        }
    }
}

/// Cuánto se comprime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compresion {
    /// Para lo que se recomprime después (un sticker, lo que va a WhatsApp).
    Rapida,
    Normal,
}

fn chunk(out: &mut Vec<u8>, tipo: &[u8; 4], datos: &[u8]) {
    out.extend_from_slice(&(datos.len() as u32).to_be_bytes());
    out.extend_from_slice(tipo);
    out.extend_from_slice(datos);
    out.extend_from_slice(&zlib::crc32(&[tipo, datos]).to_be_bytes());
}

/// Los cinco filtros de una fila, cada uno en su bucle (así se vectorizan).
fn filtrar(fila: &[u8], previa: &[u8], n: usize, c: &mut [Vec<u8>; 5]) {
    let bf = fila.len();
    c[0].copy_from_slice(fila);
    c[1][..n].copy_from_slice(&fila[..n]);
    for i in n..bf {
        c[1][i] = fila[i].wrapping_sub(fila[i - n]);
    }
    for i in 0..bf {
        c[2][i] = fila[i].wrapping_sub(previa[i]);
    }
    for i in 0..n {
        c[3][i] = fila[i].wrapping_sub(previa[i] / 2);
        c[4][i] = fila[i].wrapping_sub(previa[i]);
    }
    for i in n..bf {
        c[3][i] = fila[i].wrapping_sub(((u16::from(fila[i - n]) + u16::from(previa[i])) / 2) as u8);
    }
    for i in n..bf {
        c[4][i] = fila[i].wrapping_sub(paeth(fila[i - n], previa[i], previa[i - n]));
    }
}

/// Píxeles de 8 bits (`canales`: 1 gris, 3 RGB, 4 RGBA) a PNG.
pub fn codificar(
    px: &[u8],
    ancho: u32,
    alto: u32,
    canales: u8,
    c: Compresion,
) -> Result<Vec<u8>, String> {
    let n = usize::from(canales);
    let color = match canales {
        1 => 0,
        2 => 4,
        3 => 2,
        4 => 6,
        _ => return Err("canales inválidos".into()),
    };
    let bf = ancho as usize * n;
    if px.len() != bf * alto as usize || ancho == 0 || alto == 0 {
        return Err("tamaño inválido".into());
    }
    let mut filtrado = Vec::with_capacity((bf + 1) * alto as usize);
    let cero = vec![0u8; bf];
    let mut cand: [Vec<u8>; 5] = std::array::from_fn(|_| vec![0u8; bf]);
    for y in 0..alto as usize {
        let fila = &px[y * bf..(y + 1) * bf];
        let previa = if y == 0 {
            &cero[..]
        } else {
            &px[(y - 1) * bf..y * bf]
        };
        filtrar(fila, previa, n, &mut cand);
        // El filtro con la menor suma de valores absolutos (como bytes con
        // signo): la heurística de libpng.
        let suma =
            |v: &[u8]| -> u64 { v.iter().map(|&x| u64::from((x as i8).unsigned_abs())).sum() };
        let (tipo, _) = cand
            .iter()
            .enumerate()
            .map(|(t, v)| (t, suma(v)))
            .min_by_key(|&(t, s)| (s, t))
            .unwrap_or((0, 0));
        filtrado.push(tipo as u8);
        filtrado.extend_from_slice(&cand[tipo]);
    }
    let esfuerzo = match c {
        Compresion::Rapida => 1,
        Compresion::Normal => 32,
    };
    let z = zlib::desinflar(&filtrado, esfuerzo);
    let mut out = Vec::with_capacity(z.len() + 64);
    out.extend_from_slice(FIRMA);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&ancho.to_be_bytes());
    ihdr.extend_from_slice(&alto.to_be_bytes());
    ihdr.extend_from_slice(&[8, color, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn azar(n: usize, semilla: u32) -> Vec<u8> {
        let mut s = semilla | 1;
        (0..n)
            .map(|i| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                // Mitad suave, mitad ruido: que los filtros tengan qué elegir.
                if i % 7 < 4 {
                    (i / 13) as u8
                } else {
                    s as u8
                }
            })
            .collect()
    }

    #[test]
    fn ida_y_vuelta_y_lo_lee_el_crate() {
        for (w, h, n) in [
            (1, 1, 4),
            (37, 23, 4),
            (64, 9, 3),
            (5, 70, 1),
            (300, 200, 4),
        ] {
            let px = azar(w * h * n, (w * h) as u32);
            let png = codificar(&px, w as u32, h as u32, n as u8, Compresion::Normal).unwrap();
            let nuestro = decodificar(&png).unwrap();
            let raw = match &nuestro {
                DynamicImage::ImageRgba8(i) => i.as_raw().clone(),
                DynamicImage::ImageRgb8(i) => i.as_raw().clone(),
                DynamicImage::ImageLuma8(i) => i.as_raw().clone(),
            };
            assert_eq!(raw, px);
            let suyo = ::image_ref::load_from_memory(&png).unwrap();
            assert_eq!(suyo.as_bytes(), &px[..]);
        }
    }

    /// Los PNG que escribe el crate en todos sus formatos: los leemos igual que él.
    #[test]
    fn lee_los_del_crate() {
        use ::image_ref::{DynamicImage as D, ImageFormat};
        let w = 33;
        let h = 21;
        let px = azar(w * h * 4, 9);
        let rgba = ::image_ref::RgbaImage::from_raw(w as u32, h as u32, px).unwrap();
        let base = D::ImageRgba8(rgba);
        for img in [
            base.clone(),
            D::ImageRgb8(base.to_rgb8()),
            D::ImageLuma8(base.to_luma8()),
            D::ImageLumaA8(base.to_luma_alpha8()),
            D::ImageRgba16(base.to_rgba16()),
            D::ImageRgb16(base.to_rgb16()),
            D::ImageLuma16(base.to_luma16()),
        ] {
            let mut png = Vec::new();
            img.write_to(&mut std::io::Cursor::new(&mut png), ImageFormat::Png)
                .unwrap();
            let nuestro = decodificar(&png).unwrap().to_rgba8();
            let suyo = ::image_ref::load_from_memory(&png).unwrap().to_rgba8();
            assert!(nuestro.as_raw() == suyo.as_raw(), "{:?}", img.color());
        }
    }

    /// Cada filtro, deshecho, devuelve la fila: con 1, 3 y 4 canales (en Zig
    /// con la feature `native`), y con valores al azar, que Paeth desempata.
    #[test]
    fn deshace_los_cinco_filtros() {
        for n in [1usize, 3, 4] {
            for w in [1usize, 2, 11, 40] {
                let (fila, previa) = (azar(w * n, 77), azar(w * n, 5));
                let mut c: [Vec<u8>; 5] = std::array::from_fn(|_| vec![0; w * n]);
                filtrar(&fila, &previa, n, &mut c);
                for (tipo, c) in c.iter_mut().enumerate() {
                    desfiltrar(tipo as u8, c, &previa, n).unwrap();
                    assert!(*c == fila, "filtro {tipo}, {n} canales, {w} de ancho");
                }
            }
        }
        assert!(desfiltrar(5, &mut [0; 4], &[0; 4], 4).is_err());
    }

    #[test]
    fn paleta_bits_chicos_y_entrelazado() {
        // Hechos a mano: un 4x4 con paleta de 2 bits, transparente el 0.
        let filas: Vec<u8> = (0..4u8)
            .flat_map(|y| [0u8, (y << 6) | (1 << 4) | (2 << 2) | 3])
            .collect();
        let mut png = FIRMA.to_vec();
        chunk(&mut png, b"IHDR", &[0, 0, 0, 4, 0, 0, 0, 4, 2, 3, 0, 0, 0]);
        chunk(
            &mut png,
            b"PLTE",
            &[0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255],
        );
        chunk(&mut png, b"tRNS", &[0]);
        chunk(&mut png, b"IDAT", &zlib::desinflar(&filas, 4));
        chunk(&mut png, b"IEND", &[]);
        let img = decodificar(&png).unwrap().to_rgba8();
        assert_eq!(img.get_pixel(0, 0).0, [0, 0, 0, 0]);
        assert_eq!(img.get_pixel(1, 0).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(3, 2).0, [0, 0, 255, 255]);
        assert_eq!(img.get_pixel(0, 3).0, [0, 0, 255, 255]);
        let suyo = ::image_ref::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(img.as_raw(), suyo.as_raw());
        assert!(decodificar(b"\x89PNG\r\n\x1a\nbasura").is_err());
        assert!(decodificar(&png[..png.len() - 30]).is_err());
    }
}

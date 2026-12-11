// SPDX-License-Identifier: GPL-3.0-or-later
//! GIF sin crates: los cuadros de un GIF animado, ya compuestos sobre el
//! lienzo entero (ver animation.rs). Hasta la 9.5 lo hacían `gif` y `weezl`
//! dentro de `image`.
//!
//! Paleta global y local, transparencia, entrelazado, la demora de cada
//! cuadro, y cómo se descarta (dejarlo, borrarlo a transparente o volver a lo
//! de antes), como lo hacía el crate.

use crate::media::imaging::RgbaImage;

/// Lo más grande que se acepta: lo mismo que un sticker.
const MAX_PIXELES: u64 = 16 << 20;

struct Lector<'a> {
    d: &'a [u8],
    i: usize,
}

impl Lector<'_> {
    fn u8(&mut self) -> Result<u8, String> {
        let v = *self.d.get(self.i).ok_or("GIF cortado")?;
        self.i += 1;
        Ok(v)
    }

    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from(self.u8()?) | u16::from(self.u8()?) << 8)
    }

    fn bytes(&mut self, n: usize) -> Result<&[u8], String> {
        let v = self.d.get(self.i..self.i + n).ok_or("GIF cortado")?;
        self.i += n;
        Ok(v)
    }

    /// Los sub-bloques de datos seguidos, juntos.
    fn subbloques(&mut self) -> Result<Vec<u8>, String> {
        let mut v = Vec::new();
        loop {
            let n = usize::from(self.u8()?);
            if n == 0 {
                return Ok(v);
            }
            v.extend_from_slice(self.bytes(n)?);
        }
    }

    fn saltar_subbloques(&mut self) -> Result<(), String> {
        loop {
            let n = usize::from(self.u8()?);
            if n == 0 {
                return Ok(());
            }
            self.bytes(n)?;
        }
    }
}

/// LZW de GIF: códigos de largo variable, desde el bit bajo.
fn lzw(d: &[u8], minimo: u8, salida: usize) -> Result<Vec<u8>, String> {
    if !(1..=11).contains(&minimo) {
        return Err("LZW inválido".into());
    }
    let limpiar = 1u16 << minimo;
    let fin = limpiar + 1;
    // Cada código: (el previo, su primer byte, el último byte, largo).
    let mut previo = vec![0u16; 4096];
    let mut ultimo = vec![0u8; 4096];
    let mut primero = vec![0u8; 4096];
    let mut largo = vec![0u16; 4096];
    for c in 0..limpiar {
        ultimo[usize::from(c)] = c as u8;
        primero[usize::from(c)] = c as u8;
        largo[usize::from(c)] = 1;
    }
    let mut out = Vec::with_capacity(salida);
    let mut tam = u32::from(minimo) + 1;
    let mut siguiente = fin + 1;
    let mut anterior: Option<u16> = None;
    let (mut buf, mut n, mut pos) = (0u32, 0u32, 0usize);
    let mut tmp = Vec::with_capacity(4096);
    loop {
        while n < tam {
            let Some(&b) = d.get(pos) else { return Ok(out) };
            buf |= u32::from(b) << n;
            n += 8;
            pos += 1;
        }
        let c = (buf & ((1 << tam) - 1)) as u16;
        buf >>= tam;
        n -= tam;
        if c == limpiar {
            tam = u32::from(minimo) + 1;
            siguiente = fin + 1;
            anterior = None;
            continue;
        }
        if c == fin {
            return Ok(out);
        }
        let Some(a) = anterior else {
            if c >= limpiar {
                return Err("LZW inválido".into());
            }
            out.push(c as u8);
            anterior = Some(c);
            continue;
        };
        // El código nuevo es lo de `a` más el primer byte de `c` (o de `a`,
        // si `c` es justo el que se está por definir).
        let k = if c < siguiente {
            primero[usize::from(c)]
        } else if c == siguiente {
            primero[usize::from(a)]
        } else {
            return Err("LZW inválido".into());
        };
        if siguiente < 4096 {
            let s = usize::from(siguiente);
            previo[s] = a;
            ultimo[s] = k;
            primero[s] = primero[usize::from(a)];
            largo[s] = largo[usize::from(a)] + 1;
            siguiente += 1;
            if u32::from(siguiente) == 1 << tam && tam < 12 {
                tam += 1;
            }
        }
        // Los bytes del código (si era el que se estaba por definir, ya está
        // definido), de atrás para adelante.
        tmp.clear();
        let mut x = c;
        loop {
            tmp.push(ultimo[usize::from(x)]);
            if largo[usize::from(x)] <= 1 {
                break;
            }
            x = previo[usize::from(x)];
        }
        out.extend(tmp.iter().rev());
        if out.len() > salida {
            out.truncate(salida);
            return Ok(out);
        }
        anterior = Some(c);
    }
}

/// Recorre los cuadros: `f(cuadro, demora en ms)`; si devuelve `false`, para.
pub fn cuadros(
    b: &[u8],
    mut f: impl FnMut(&RgbaImage, u32) -> Result<bool, String>,
) -> Result<(), String> {
    if !b.starts_with(b"GIF87a") && !b.starts_with(b"GIF89a") {
        return Err("no es GIF".into());
    }
    let mut r = Lector { d: b, i: 6 };
    let (w, h) = (r.u16()?, r.u16()?);
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PIXELES {
        return Err(format!("tamaño inválido: {w}x{h}"));
    }
    let banderas = r.u8()?;
    let _fondo = r.u8()?;
    let _aspecto = r.u8()?;
    let global: Vec<[u8; 3]> = if banderas & 0x80 != 0 {
        r.bytes(3 << ((banderas & 7) + 1))?
            .as_chunks::<3>()
            .0
            .iter()
            .map(|c| [c[0], c[1], c[2]])
            .collect()
    } else {
        Vec::new()
    };
    let mut lienzo = RgbaImage::new(u32::from(w), u32::from(h));
    let (mut demora, mut transparente, mut descarte) = (0u16, None::<u8>, 0u8);
    loop {
        match r.u8()? {
            0x3B => return Ok(()),
            0x21 => {
                let etiqueta = r.u8()?;
                if etiqueta == 0xF9 {
                    let d = r.subbloques()?;
                    if d.len() >= 4 {
                        descarte = (d[0] >> 2) & 7;
                        demora = u16::from_le_bytes([d[1], d[2]]);
                        transparente = (d[0] & 1 != 0).then_some(d[3]);
                    }
                } else {
                    r.saltar_subbloques()?;
                }
            }
            0x2C => {
                let (x0, y0, fw, fh) = (r.u16()?, r.u16()?, r.u16()?, r.u16()?);
                let b2 = r.u8()?;
                let local: Vec<[u8; 3]> = if b2 & 0x80 != 0 {
                    r.bytes(3 << ((b2 & 7) + 1))?
                        .as_chunks::<3>()
                        .0
                        .iter()
                        .map(|c| [c[0], c[1], c[2]])
                        .collect()
                } else {
                    Vec::new()
                };
                let paleta = if local.is_empty() { &global } else { &local };
                let minimo = r.u8()?;
                let datos = r.subbloques()?;
                let n = usize::from(fw) * usize::from(fh);
                let indices = lzw(&datos, minimo, n)?;
                // Lo de antes, por si hay que volver a él (descarte 3).
                let antes = (descarte == 3).then(|| lienzo.clone());
                // Las filas entrelazadas, en su orden.
                let filas: Vec<u16> = if b2 & 0x40 != 0 {
                    [(0, 8), (4, 8), (2, 4), (1, 2)]
                        .iter()
                        .flat_map(|&(a, p)| (a..fh).step_by(p))
                        .collect()
                } else {
                    (0..fh).collect()
                };
                for (k, &fy) in filas.iter().enumerate() {
                    let y = u32::from(y0) + u32::from(fy);
                    if y >= u32::from(h) {
                        continue;
                    }
                    for fx in 0..fw {
                        let x = u32::from(x0) + u32::from(fx);
                        let Some(&ix) = indices.get(k * usize::from(fw) + usize::from(fx)) else {
                            continue;
                        };
                        if x >= u32::from(w) || Some(ix) == transparente {
                            continue;
                        }
                        let c = paleta.get(usize::from(ix)).copied().unwrap_or([0, 0, 0]);
                        lienzo.put_pixel(
                            x,
                            y,
                            crate::media::imaging::Rgba([c[0], c[1], c[2], 255]),
                        );
                    }
                }
                let ms = u32::from(demora) * 10;
                if !f(&lienzo, ms)? {
                    return Ok(());
                }
                // Cómo queda el lienzo para el próximo cuadro.
                match descarte {
                    2 => {
                        for fy in 0..fh {
                            for fx in 0..fw {
                                let (x, y) =
                                    (u32::from(x0) + u32::from(fx), u32::from(y0) + u32::from(fy));
                                if x < u32::from(w) && y < u32::from(h) {
                                    lienzo.put_pixel(
                                        x,
                                        y,
                                        crate::media::imaging::Rgba([0, 0, 0, 0]),
                                    );
                                }
                            }
                        }
                    }
                    3 => {
                        if let Some(a) = antes {
                            lienzo = a;
                        }
                    }
                    _ => {}
                }
                (demora, transparente, descarte) = (0, None, 0);
            }
            otro => return Err(format!("GIF inválido: bloque {otro:#x}")),
        }
    }
}

/// El primer cuadro.
pub fn primer_cuadro(b: &[u8]) -> Result<RgbaImage, String> {
    let mut primero = None;
    cuadros(b, |c, _| {
        primero = Some(c.clone());
        Ok(false)
    })?;
    primero.ok_or_else(|| "el GIF no tiene cuadros".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Un GIF animado hecho con el crate: los mismos cuadros y demoras.
    #[test]
    fn da_los_mismos_cuadros_que_el_crate() {
        use ::image_ref::codecs::gif::{GifDecoder, GifEncoder, Repeat};
        use ::image_ref::{AnimationDecoder, Delay, Frame, RgbaImage as R};
        let mut s = 7u32;
        let mut azar = || {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            s
        };
        let mut gif = Vec::new();
        {
            let mut enc = GifEncoder::new(&mut gif);
            enc.set_repeat(Repeat::Infinite).unwrap();
            for k in 0..5u32 {
                let img = R::from_fn(40, 30, |x, y| {
                    let v = azar();
                    if (x + y + k) % 9 == 0 {
                        ::image_ref::Rgba([0, 0, 0, 0])
                    } else {
                        ::image_ref::Rgba([(x * 6) as u8, (y * 8) as u8, (v % 4 * 60) as u8, 255])
                    }
                });
                enc.encode_frame(Frame::from_parts(
                    img,
                    0,
                    0,
                    Delay::from_numer_denom_ms(30 + k * 10, 1),
                ))
                .unwrap();
            }
        }
        let suyos: Vec<_> = GifDecoder::new(std::io::Cursor::new(&gif))
            .unwrap()
            .into_frames()
            .collect_frames()
            .unwrap();
        let mut nuestros = Vec::new();
        cuadros(&gif, |c, ms| {
            nuestros.push((c.clone(), ms));
            Ok(true)
        })
        .unwrap();
        assert_eq!(nuestros.len(), suyos.len());
        for ((c, ms), s) in nuestros.iter().zip(&suyos) {
            assert!(c.as_raw() == s.buffer().as_raw(), "cuadro distinto");
            let (n, d) = s.delay().numer_denom_ms();
            assert_eq!(*ms, n / d);
        }
        assert_eq!(
            primer_cuadro(&gif).unwrap().as_raw(),
            suyos[0].buffer().as_raw()
        );
    }

    #[test]
    fn no_revienta_con_basura() {
        assert!(cuadros(b"GIF89a", |_, _| Ok(true)).is_err());
        assert!(cuadros(b"hola", |_, _| Ok(true)).is_err());
        let mut g = b"GIF89a\x02\x00\x02\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff,\x00\x00\x00\x00\x02\x00\x02\x00\x00\x02\x02\x44\x01\x00;".to_vec();
        assert!(primer_cuadro(&g).is_ok());
        g.truncate(20);
        assert!(primer_cuadro(&g).is_err());
    }
}

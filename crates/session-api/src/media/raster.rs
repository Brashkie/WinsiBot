// SPDX-License-Identifier: GPL-3.0-or-later
//! Rasterizador propio: rellena polígonos con antialiasing exacto por área y
//! los compone sobre un lienzo RGBA premultiplicado. Lo que usa svg.rs para
//! dibujar las tarjetas; hasta la 9.5 lo hacía tiny-skia, dentro de resvg.
//!
//! Cómo cubre: cada borde suma, en un acumulador por fila, el área con signo
//! que deja a su derecha en cada píxel que cruza; la suma corrida de la fila
//! da cuánto de cada píxel está adentro. Es exacto (no muestrea), no depende
//! del orden de los bordes y los huecos salen solos por el signo. La regla es
//! "distinto de cero" saturada: dos figuras del mismo sentido que se pisan
//! dan 1, no 2, así que un trazo armado con piezas que se superponen sale
//! entero (ver [`trazo`]).
//!
//! Las curvas llegan ya hechas segmentos (ver svg.rs y font.rs): acá solo hay
//! líneas.

/// Un punto, en píxeles del lienzo.
pub type P = (f32, f32);

/// Lo que pinta un relleno.
pub enum Pintura<'a> {
    /// RGBA premultiplicado, de 0 a 1.
    Color([f32; 4]),
    /// Degradado lineal: `t = (x - x0) * gx + (y - y0) * gy`, y las paradas
    /// (posición, RGBA sin premultiplicar) ordenadas.
    Degradado {
        x0: f32,
        y0: f32,
        gx: f32,
        gy: f32,
        paradas: Vec<(f32, [f32; 4])>,
    },
    /// Una imagen RGBA premultiplicada, `ancho`×`alto`: el píxel del lienzo
    /// (x, y) toma la de `((x - ox) * sx, (y - oy) * sy)`, bilineal.
    Imagen {
        rgba: &'a [u8],
        ancho: usize,
        alto: usize,
        ox: f32,
        oy: f32,
        sx: f32,
        sy: f32,
    },
}

/// El lienzo: RGBA premultiplicado, 8 bits.
pub struct Lienzo {
    pub ancho: usize,
    pub alto: usize,
    pub px: Vec<u8>,
    acc: Vec<f32>,
}

/// Una máscara de cobertura del tamaño del lienzo (el `clip-path`).
pub struct Mascara {
    pub cob: Vec<f32>,
}

impl Lienzo {
    pub fn new(ancho: usize, alto: usize) -> Lienzo {
        Lienzo {
            ancho,
            alto,
            px: vec![0; ancho * alto * 4],
            acc: Vec::new(),
        }
    }

    /// Rellena los polígonos (cada uno cerrado) con `pintura`, por `opacidad`
    /// y por la máscara si hay.
    pub fn rellenar(
        &mut self,
        poligonos: &[Vec<P>],
        pintura: &Pintura,
        opacidad: f32,
        mascara: Option<&Mascara>,
    ) {
        let Some(caja) = caja(poligonos, self.ancho, self.alto) else {
            return;
        };
        cubrir(&mut self.acc, poligonos, caja);
        let (x0, y0, w, h) = caja;
        // Un degradado, a una tabla de 256 colores premultiplicados.
        let lut: Option<Vec<[f32; 4]>> = match pintura {
            Pintura::Degradado { paradas, .. } => Some(
                (0..256)
                    .map(|i| {
                        let c = interpolar(paradas, i as f32 / 255.0);
                        [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]]
                    })
                    .collect(),
            ),
            _ => None,
        };
        let motor = motor();
        let mut fila = vec![0f32; w];
        for f in 0..h {
            let y = y0 + f;
            // La suma corrida: cuánto de cada píxel queda adentro. En Rust y
            // en orden, para las tres versiones: así dan lo mismo bit a bit.
            let a = &self.acc[f * (w + 2)..f * (w + 2) + w + 2];
            let mut s = 0.0f32;
            let mut alguno = false;
            for (i, c) in fila.iter_mut().enumerate() {
                s += a[i];
                let v = s.abs().min(1.0) * opacidad;
                *c = v;
                alguno |= v > 0.0;
            }
            if !alguno {
                continue;
            }
            if let Some(m) = mascara {
                let mf = &m.cob[y * self.ancho + x0..y * self.ancho + x0 + w];
                for (c, k) in fila.iter_mut().zip(mf) {
                    *c *= k;
                }
            }
            let destino = &mut self.px[(y * self.ancho + x0) * 4..(y * self.ancho + x0 + w) * 4];
            match (pintura, &lut) {
                (Pintura::Color(c), _) => componer_solido(motor, &fila, destino, c),
                (
                    Pintura::Degradado {
                        x0: gx0,
                        y0: gy0,
                        gx,
                        gy,
                        ..
                    },
                    Some(lut),
                ) => {
                    let t0 = (x0 as f32 + 0.5 - gx0) * gx + (y as f32 + 0.5 - gy0) * gy;
                    componer_lut(motor, &fila, destino, lut, t0, *gx);
                }
                _ => componer_fila(destino, &fila, pintura, x0, y),
            }
        }
    }

    /// La cobertura de los polígonos, como máscara.
    pub fn mascara(&mut self, poligonos: &[Vec<P>]) -> Mascara {
        let mut cob = vec![0f32; self.ancho * self.alto];
        if let Some(caja) = caja(poligonos, self.ancho, self.alto) {
            cubrir(&mut self.acc, poligonos, caja);
            let (x0, y0, w, h) = caja;
            for f in 0..h {
                let a = &self.acc[f * (w + 2)..f * (w + 2) + w + 2];
                let destino = &mut cob[(y0 + f) * self.ancho + x0..(y0 + f) * self.ancho + x0 + w];
                let mut s = 0.0f32;
                for (i, c) in destino.iter_mut().enumerate() {
                    s += a[i];
                    *c = s.abs().min(1.0);
                }
            }
        }
        Mascara { cob }
    }
}

/// La caja de los polígonos recortada al lienzo: (x0, y0, ancho, alto).
fn caja(poligonos: &[Vec<P>], ancho: usize, alto: usize) -> Option<(usize, usize, usize, usize)> {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in poligonos.iter().flatten() {
        if !(p.0.is_finite() && p.1.is_finite()) {
            return None;
        }
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0);
        y1 = y1.max(p.1);
    }
    let x0 = x0.floor().max(0.0) as usize;
    let y0 = y0.floor().max(0.0) as usize;
    let x1 = (x1.ceil().max(0.0) as usize).min(ancho);
    let y1 = (y1.ceil().max(0.0) as usize).min(alto);
    (x1 > x0 && y1 > y0).then(|| (x0, y0, x1 - x0, y1 - y0))
}

/// Llena el acumulador con los bordes de los polígonos, dentro de `caja`.
fn cubrir(acc: &mut Vec<f32>, poligonos: &[Vec<P>], (x0, y0, w, h): (usize, usize, usize, usize)) {
    let ancho_fila = w + 2;
    acc.clear();
    acc.resize(ancho_fila * h, 0.0);
    let (dx, dy) = (x0 as f32, y0 as f32);
    for pol in poligonos {
        if pol.len() < 2 {
            continue;
        }
        for i in 0..pol.len() {
            let a = pol[i];
            let b = pol[(i + 1) % pol.len()];
            borde(
                acc,
                ancho_fila,
                w as f32,
                h,
                (a.0 - dx, a.1 - dy),
                (b.0 - dx, b.1 - dy),
            );
        }
    }
}

/// Un borde, recortado en x a [0, w]: lo que queda a la izquierda del lienzo
/// se vuelve vertical en x = 0 (aporta lo mismo a la suma de la fila).
fn borde(acc: &mut [f32], ancho_fila: usize, w: f32, h: usize, a: P, b: P) {
    if a.1 == b.1 {
        return;
    }
    let corte = |a: P, b: P, x: f32| (x, a.1 + (b.1 - a.1) * (x - a.0) / (b.0 - a.0));
    // Lo que está a la izquierda de x = 0, vertical en x = 0.
    let (a, b) = match (a.0 < 0.0, b.0 < 0.0) {
        (true, true) => return linea(acc, ancho_fila, h, (0.0, a.1), (0.0, b.1)),
        (true, false) => {
            let m = corte(a, b, 0.0);
            linea(acc, ancho_fila, h, (0.0, a.1), (0.0, m.1));
            (m, b)
        }
        (false, true) => {
            let m = corte(a, b, 0.0);
            linea(acc, ancho_fila, h, (0.0, m.1), (0.0, b.1));
            (a, m)
        }
        (false, false) => (a, b),
    };
    // Lo de más allá de x = w no cambia la suma de ninguna columna visible.
    let (a, b) = match (a.0 > w, b.0 > w) {
        (true, true) => return,
        (true, false) => (corte(a, b, w), b),
        (false, true) => (a, corte(a, b, w)),
        (false, false) => (a, b),
    };
    linea(acc, ancho_fila, h, a, b);
}

/// El área con signo de una línea dentro del lienzo (0 ≤ x ≤ w).
fn linea(acc: &mut [f32], ancho_fila: usize, h: usize, p0: P, p1: P) {
    if (p0.1 - p1.1).abs() <= f32::EPSILON {
        return;
    }
    let (dir, p0, p1) = if p0.1 < p1.1 {
        (1.0, p0, p1)
    } else {
        (-1.0, p1, p0)
    };
    let dxdy = (p1.0 - p0.0) / (p1.1 - p0.1);
    let mut x = p0.0;
    let y_ini = if p0.1 < 0.0 {
        x -= p0.1 * dxdy;
        0
    } else {
        p0.1 as usize
    };
    let y_fin = (p1.1.ceil().max(0.0) as usize).min(h);
    for y in y_ini..y_fin {
        let fila = y * ancho_fila;
        let dy = ((y + 1) as f32).min(p1.1) - (y as f32).max(p0.1);
        let xsig = x + dxdy * dy;
        let d = dy * dir;
        let (xa, xb) = if x < xsig { (x, xsig) } else { (xsig, x) };
        let xa_piso = xa.floor();
        let xai = xa_piso as usize;
        let xb_techo = xb.ceil();
        let xbi = xb_techo as usize;
        if xbi <= xai + 1 {
            // Todo dentro de un píxel.
            let xm = 0.5 * (x + xsig) - xa_piso;
            acc[fila + xai] += d - d * xm;
            acc[fila + xai + 1] += d * xm;
        } else {
            let s = (xb - xa).recip();
            let xaf = xa - xa_piso;
            let a0 = 0.5 * s * (1.0 - xaf) * (1.0 - xaf);
            let xbf = xb - xb_techo + 1.0;
            let am = 0.5 * s * xbf * xbf;
            acc[fila + xai] += d * a0;
            if xbi == xai + 2 {
                acc[fila + xai + 1] += d * (1.0 - a0 - am);
            } else {
                let a1 = s * (1.5 - xaf);
                acc[fila + xai + 1] += d * (a1 - a0);
                for xi in xai + 2..xbi - 1 {
                    acc[fila + xi] += d * s;
                }
                let a2 = a1 + (xbi - xai - 3) as f32 * s;
                acc[fila + xbi - 1] += d * (1.0 - a2 - am);
            }
            acc[fila + xbi] += d * am;
        }
        x = xsig;
    }
}

/// El color de la pintura en el centro del píxel (x, y), premultiplicado.
#[inline]
fn color_en(p: &Pintura, x: usize, y: usize) -> [f32; 4] {
    match p {
        Pintura::Color(c) => *c,
        Pintura::Degradado {
            x0,
            y0,
            gx,
            gy,
            paradas,
        } => {
            let t = ((x as f32 + 0.5 - x0) * gx + (y as f32 + 0.5 - y0) * gy).clamp(0.0, 1.0);
            let c = interpolar(paradas, t);
            [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]]
        }
        Pintura::Imagen {
            rgba,
            ancho,
            alto,
            ox,
            oy,
            sx,
            sy,
        } => {
            let u = (x as f32 + 0.5 - ox) * sx - 0.5;
            let v = (y as f32 + 0.5 - oy) * sy - 0.5;
            bilineal(rgba, *ancho, *alto, u, v)
        }
    }
}

fn interpolar(paradas: &[(f32, [f32; 4])], t: f32) -> [f32; 4] {
    let Some(primera) = paradas.first() else {
        return [0.0; 4];
    };
    if t <= primera.0 {
        return primera.1;
    }
    for par in paradas.windows(2) {
        let ((a, ca), (b, cb)) = (par[0], par[1]);
        if t <= b {
            let k = if b > a { (t - a) / (b - a) } else { 1.0 };
            return std::array::from_fn(|i| ca[i] + (cb[i] - ca[i]) * k);
        }
    }
    paradas.last().map_or([0.0; 4], |p| p.1)
}

fn bilineal(rgba: &[u8], w: usize, h: usize, u: f32, v: f32) -> [f32; 4] {
    let u = u.clamp(0.0, (w - 1) as f32);
    let v = v.clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (u as usize, v as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (u - x0 as f32, v - y0 as f32);
    let px = |x: usize, y: usize, c: usize| f32::from(rgba[(y * w + x) * 4 + c]) / 255.0;
    std::array::from_fn(|c| {
        let arriba = px(x0, y0, c) + (px(x1, y0, c) - px(x0, y0, c)) * fx;
        let abajo = px(x0, y1, c) + (px(x1, y1, c) - px(x0, y1, c)) * fx;
        arriba + (abajo - arriba) * fy
    })
}

/// Compone una fila con una pintura cualquiera (la imagen): `fuente sobre
/// destino`, con la cobertura de cada píxel.
fn componer_fila(destino: &mut [u8], cobertura: &[f32], pintura: &Pintura, x0: usize, y: usize) {
    for (i, (px, &k)) in destino
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(cobertura)
        .enumerate()
    {
        if k <= 0.0 {
            continue;
        }
        let c = color_en(pintura, x0 + i, y);
        mezclar(px, &c, k);
    }
}

#[inline]
fn mezclar(px: &mut [u8; 4], c: &[f32; 4], k: f32) {
    let a = c[3] * k;
    let resto = 1.0 - a;
    for i in 0..4 {
        let v = c[i] * k * 255.0 + f32::from(px[i]) * resto;
        px[i] = (v + 0.5).clamp(0.0, 255.0) as u8;
    }
}

// ── Los kernels de composición: Rust, C y Zig ────────────────────────────────
//
// Componer es el 85 % de dibujar una tarjeta (medido: 14,5 de 17 ms en la del
// perfil). Las tres versiones dan lo mismo bit a bit —un test lo verifica—;
// cuál se usa lo decide `motor()`.

/// Qué versión de los kernels de composición se usa.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motor {
    Rust,
    C,
    Zig,
}

/// Con la feature `native`, Zig; si no, Rust. `WINSI_RASTER=rust|c|zig`
/// elige otra, para medir.
///
/// Medido en la 9.6 (x86-64 con AVX2, 3 rondas intercaladas, la máquina
/// libre), la tarjeta del perfil entera: Rust 15,4 ms, C 9,9, Zig 8,9 (10,2
/// en baseline, sin AVX2). resvg tardaba 950.
pub fn motor() -> Motor {
    use std::sync::OnceLock;
    static M: OnceLock<Motor> = OnceLock::new();
    *M.get_or_init(|| match std::env::var("WINSI_RASTER").as_deref() {
        Ok("rust") => Motor::Rust,
        Ok("c") if cfg!(feature = "native") => Motor::C,
        _ if cfg!(feature = "native") => Motor::Zig,
        _ => Motor::Rust,
    })
}

#[cfg(feature = "native")]
mod ffi {
    unsafe extern "C" {
        pub fn winsi_raster_solido_c(cob: *const f32, n: usize, dst: *mut u8, color: *const f32);
        pub fn winsi_raster_lut_c(
            cob: *const f32,
            n: usize,
            dst: *mut u8,
            lut: *const f32,
            t0: f32,
            dt: f32,
        );
        pub fn winsi_raster_solido_zig(cob: *const f32, n: usize, dst: *mut u8, color: *const f32);
        pub fn winsi_raster_lut_zig(
            cob: *const f32,
            n: usize,
            dst: *mut u8,
            lut: *const f32,
            t0: f32,
            dt: f32,
        );
        #[cfg(winsi_v3)]
        pub fn winsi_raster_solido_zig_v3(
            cob: *const f32,
            n: usize,
            dst: *mut u8,
            color: *const f32,
        );
        #[cfg(winsi_v3)]
        pub fn winsi_raster_lut_zig_v3(
            cob: *const f32,
            n: usize,
            dst: *mut u8,
            lut: *const f32,
            t0: f32,
            dt: f32,
        );
    }
}

/// Un color premultiplicado sobre la fila.
pub fn componer_solido(motor: Motor, cob: &[f32], dst: &mut [u8], c: &[f32; 4]) {
    let n = cob.len().min(dst.len() / 4);
    match motor {
        #[cfg(feature = "native")]
        // SAFETY: `n` píxeles de `dst` y `n` valores de `cob`; 4 de `c`.
        Motor::C => unsafe {
            ffi::winsi_raster_solido_c(cob.as_ptr(), n, dst.as_mut_ptr(), c.as_ptr())
        },
        #[cfg(feature = "native")]
        // SAFETY: lo mismo.
        Motor::Zig => unsafe {
            crate::zig!(
                ffi::winsi_raster_solido_zig,
                ffi::winsi_raster_solido_zig_v3,
                cob.as_ptr(),
                n,
                dst.as_mut_ptr(),
                c.as_ptr()
            )
        },
        _ => {
            for (px, &k) in dst.as_chunks_mut::<4>().0.iter_mut().zip(&cob[..n]) {
                if k <= 0.0 {
                    continue;
                }
                mezclar(px, c, k);
            }
        }
    }
}

/// Un degradado sobre la fila: el píxel i toma `lut[t·255 + ½]`, con
/// t = t0 + i·dt acotado a [0, 1].
pub fn componer_lut(motor: Motor, cob: &[f32], dst: &mut [u8], lut: &[[f32; 4]], t0: f32, dt: f32) {
    let n = cob.len().min(dst.len() / 4);
    assert!(lut.len() >= 256);
    match motor {
        #[cfg(feature = "native")]
        // SAFETY: `n` píxeles, `n` coberturas y 256×4 flotantes de tabla.
        Motor::C => unsafe {
            ffi::winsi_raster_lut_c(
                cob.as_ptr(),
                n,
                dst.as_mut_ptr(),
                lut.as_ptr().cast(),
                t0,
                dt,
            )
        },
        #[cfg(feature = "native")]
        // SAFETY: lo mismo.
        Motor::Zig => unsafe {
            crate::zig!(
                ffi::winsi_raster_lut_zig,
                ffi::winsi_raster_lut_zig_v3,
                cob.as_ptr(),
                n,
                dst.as_mut_ptr(),
                lut.as_ptr().cast(),
                t0,
                dt
            )
        },
        _ => {
            for (i, (px, &k)) in dst
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(&cob[..n])
                .enumerate()
            {
                if k <= 0.0 {
                    continue;
                }
                let t = (t0 + i as f32 * dt).clamp(0.0, 1.0);
                mezclar(px, &lut[(t * 255.0 + 0.5) as usize], k);
            }
        }
    }
}

// ── Figuras ──────────────────────────────────────────────────────────────────

/// Cuántos lados para un arco de radio `r` con error menor que ¼ de píxel.
pub fn lados(r: f32, angulo: f32) -> usize {
    let r = r.abs().max(0.01);
    let paso = (2.0 * (1.0 - 0.25 / r).clamp(-1.0, 1.0).acos()).max(0.05);
    ((angulo / paso).ceil() as usize).clamp(2, 512)
}

/// Un círculo, como polígono (en el sentido de las agujas del reloj, con y
/// hacia abajo).
pub fn circulo(cx: f32, cy: f32, r: f32) -> Vec<P> {
    let n = lados(r, std::f32::consts::TAU).max(8);
    let r = r * radio_medio(n);
    (0..n)
        .map(|i| {
            let t = i as f32 / n as f32 * std::f32::consts::TAU;
            (cx + r * t.cos(), cy + r * t.sin())
        })
        .collect()
}

/// Un rectángulo, con las esquinas redondeadas si `rx`/`ry` > 0.
pub fn rectangulo(x: f32, y: f32, w: f32, h: f32, rx: f32, ry: f32) -> Vec<P> {
    let (rx, ry) = (rx.min(w / 2.0).max(0.0), ry.min(h / 2.0).max(0.0));
    if rx <= 0.0 || ry <= 0.0 {
        return vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)];
    }
    use std::f32::consts::FRAC_PI_2;
    let n = lados(rx.max(ry), FRAC_PI_2);
    let k = radio_medio(4 * n);
    let (rx, ry) = (rx * k, ry * k);
    let mut v = Vec::with_capacity(4 * (n + 1));
    // Las cuatro esquinas, desde arriba a la derecha y en sentido horario.
    for (cx, cy, inicio) in [
        (x + w - rx, y + ry, -FRAC_PI_2),
        (x + w - rx, y + h - ry, 0.0),
        (x + rx, y + h - ry, FRAC_PI_2),
        (x + rx, y + ry, 2.0 * FRAC_PI_2),
    ] {
        for i in 0..=n {
            let t = inicio + FRAC_PI_2 * i as f32 / n as f32;
            v.push((cx + rx * t.cos(), cy + ry * t.sin()));
        }
    }
    v
}

/// Cuánto agrandar el radio de un polígono de `n` lados para que quede tan
/// afuera del círculo en las puntas como adentro en el medio de cada lado (si
/// no, inscrito, cubre de menos: 1,6 % en un círculo de 20 px).
fn radio_medio(n: usize) -> f32 {
    2.0 / (1.0 + (std::f32::consts::PI / n as f32).cos())
}

fn area(p: &[P]) -> f32 {
    let mut s = 0.0;
    for i in 0..p.len() {
        let (a, b) = (p[i], p[(i + 1) % p.len()]);
        s += a.0 * b.1 - b.0 * a.1;
    }
    s / 2.0
}

/// El trazo de ancho `w` de una línea quebrada (cerrada o no), como piezas
/// que se pisan: un cuadrilátero por segmento y un círculo en cada vértice
/// (uniones y puntas redondas). Todas en el mismo sentido: con la regla
/// saturada de [`Lienzo::rellenar`], se pisan sin restarse.
pub fn trazo(linea: &[P], w: f32, cerrada: bool, out: &mut Vec<Vec<P>>) {
    let r = w / 2.0;
    if linea.is_empty() || r <= 0.0 {
        return;
    }
    let n = linea.len();
    let segmentos = if cerrada { n } else { n - 1 };
    let mut orientar = |mut p: Vec<P>| {
        if area(&p) < 0.0 {
            p.reverse();
        }
        out.push(p);
    };
    for i in 0..segmentos {
        let (a, b) = (linea[i], linea[(i + 1) % n]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let largo = (dx * dx + dy * dy).sqrt();
        if largo < 1e-6 {
            continue;
        }
        let (nx, ny) = (-dy / largo * r, dx / largo * r);
        orientar(vec![
            (a.0 + nx, a.1 + ny),
            (b.0 + nx, b.1 + ny),
            (b.0 - nx, b.1 - ny),
            (a.0 - nx, a.1 - ny),
        ]);
    }
    // Las uniones. En una vuelta suave (menos de 30°), un bisel —dos
    // triángulos que tapan la cuña entre los dos segmentos— es casi igual a
    // la redonda y no sobresale: con círculos, el trazo de un círculo de 20 px
    // salía un 3 % más grueso. En una vuelta cerrada, y en las puntas, un
    // círculo.
    let lados_union = lados(r, std::f32::consts::TAU).clamp(8, 64);
    let normal = |a: P, b: P| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let l = dx.hypot(dy);
        (l > 1e-6).then(|| (-dy / l * r, dx / l * r))
    };
    for i in 0..n {
        let c = linea[i];
        let punta = !cerrada && (i == 0 || i == n - 1);
        if !punta {
            let (p, q) = (linea[(i + n - 1) % n], linea[(i + 1) % n]);
            if let (Some(n1), Some(n2)) = (normal(p, c), normal(c, q)) {
                let coseno = (n1.0 * n2.0 + n1.1 * n2.1) / (r * r);
                if coseno > 0.999_99 {
                    continue;
                }
                if coseno > 0.866 {
                    orientar(vec![c, (c.0 + n1.0, c.1 + n1.1), (c.0 + n2.0, c.1 + n2.1)]);
                    orientar(vec![c, (c.0 - n1.0, c.1 - n1.1), (c.0 - n2.0, c.1 - n2.1)]);
                    continue;
                }
            }
        }
        let r = r * radio_medio(lados_union);
        let poligono = (0..lados_union)
            .map(|k| {
                let t = k as f32 / lados_union as f32 * std::f32::consts::TAU;
                (c.0 + r * t.cos(), c.1 + r * t.sin())
            })
            .collect();
        orientar(poligono);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alfa_total(l: &Lienzo) -> f32 {
        l.px.as_chunks::<4>()
            .0
            .iter()
            .map(|p| f32::from(p[3]) / 255.0)
            .sum()
    }

    #[test]
    fn un_rectangulo_cubre_su_area_exacta() {
        let mut l = Lienzo::new(20, 20);
        l.rellenar(
            &[rectangulo(2.25, 3.5, 10.5, 7.0, 0.0, 0.0)],
            &Pintura::Color([1.0, 0.0, 0.0, 1.0]),
            1.0,
            None,
        );
        assert!(
            (alfa_total(&l) - 10.5 * 7.0).abs() < 0.3,
            "{}",
            alfa_total(&l)
        );
        // Adentro, lleno; el borde de 1/4, a un cuarto.
        assert_eq!(
            &l.px[(5 * 20 + 5) * 4..(5 * 20 + 5) * 4 + 4],
            &[255, 0, 0, 255]
        );
        assert_eq!(l.px[(5 * 20 + 2) * 4 + 3], 191);
    }

    #[test]
    fn un_circulo_cubre_pi_r_cuadrado() {
        let mut l = Lienzo::new(64, 64);
        l.rellenar(
            &[circulo(32.0, 32.0, 20.0)],
            &Pintura::Color([0.0, 0.0, 0.0, 1.0]),
            1.0,
            None,
        );
        let esperado = std::f32::consts::PI * 400.0;
        assert!(
            (alfa_total(&l) - esperado).abs() / esperado < 0.005,
            "{}",
            alfa_total(&l)
        );
    }

    #[test]
    fn el_hueco_resta_y_lo_que_se_pisa_satura() {
        let mut l = Lienzo::new(40, 40);
        let afuera = rectangulo(0.0, 0.0, 40.0, 40.0, 0.0, 0.0);
        let mut adentro = rectangulo(10.0, 10.0, 20.0, 20.0, 0.0, 0.0);
        adentro.reverse();
        l.rellenar(
            &[afuera.clone(), adentro],
            &Pintura::Color([0.0, 0.0, 0.0, 1.0]),
            1.0,
            None,
        );
        assert!((alfa_total(&l) - (1600.0 - 400.0)).abs() < 0.5);
        let mut l = Lienzo::new(40, 40);
        l.rellenar(
            &[afuera.clone(), afuera],
            &Pintura::Color([0.0, 0.0, 0.0, 1.0]),
            1.0,
            None,
        );
        assert!((alfa_total(&l) - 1600.0).abs() < 0.5);
    }

    #[test]
    fn lo_que_sale_del_lienzo_no_rompe_nada() {
        let mut l = Lienzo::new(10, 10);
        l.rellenar(
            &[rectangulo(-50.0, -5.0, 200.0, 8.0, 0.0, 0.0)],
            &Pintura::Color([0.0, 0.0, 0.0, 1.0]),
            1.0,
            None,
        );
        assert!((alfa_total(&l) - 30.0).abs() < 0.3, "{}", alfa_total(&l));
        l.rellenar(
            &[vec![(-5.0, -5.0), (15.0, 2.0), (-3.0, 15.0)]],
            &Pintura::Color([0.0, 0.0, 0.0, 1.0]),
            1.0,
            None,
        );
        l.rellenar(
            &[vec![(f32::NAN, 0.0), (1.0, 1.0), (0.0, 1.0)]],
            &Pintura::Color([0.0, 0.0, 0.0, 1.0]),
            1.0,
            None,
        );
    }

    #[test]
    fn el_trazo_de_un_circulo_es_un_anillo() {
        let mut l = Lienzo::new(64, 64);
        let mut piezas = Vec::new();
        trazo(&circulo(32.0, 32.0, 20.0), 4.0, true, &mut piezas);
        l.rellenar(&piezas, &Pintura::Color([0.0, 0.0, 0.0, 1.0]), 1.0, None);
        let esperado = std::f32::consts::PI * (22.0f32.powi(2) - 18.0f32.powi(2));
        assert!(
            (alfa_total(&l) - esperado).abs() / esperado < 0.03,
            "{} vs {esperado}",
            alfa_total(&l)
        );
        assert_eq!(l.px[(32 * 64 + 32) * 4 + 3], 0, "el centro quedó pintado");
    }

    /// Las tres versiones de los kernels dan lo mismo, byte a byte.
    #[cfg(feature = "native")]
    #[test]
    fn rust_c_y_zig_dan_lo_mismo() {
        let mut s = 0x2545_F491u32;
        let mut azar = || {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            s
        };
        for _ in 0..200 {
            let n = (azar() % 300) as usize;
            let cob: Vec<f32> = (0..n)
                .map(|_| match azar() % 4 {
                    0 => 0.0,
                    1 => 1.0,
                    _ => (azar() % 10_000) as f32 / 10_000.0,
                })
                .collect();
            let fondo: Vec<u8> = (0..n * 4).map(|_| azar() as u8).collect();
            let a = (azar() % 256) as f32 / 255.0;
            let color = [
                a * (azar() % 256) as f32 / 255.0,
                a * 0.5,
                a * (azar() % 256) as f32 / 255.0,
                a,
            ];
            let lut: Vec<[f32; 4]> = (0..256)
                .map(|i| [i as f32 / 255.0 * 0.7, 0.2, 0.9 - i as f32 / 400.0, 0.95])
                .collect();
            let (t0, dt) = (
                (azar() % 1000) as f32 / 500.0 - 0.5,
                (azar() % 1000) as f32 / 100_000.0,
            );
            let mut salida = Vec::new();
            for m in [Motor::Rust, Motor::C, Motor::Zig] {
                let mut d1 = fondo.clone();
                componer_solido(m, &cob, &mut d1, &color);
                let mut d2 = fondo.clone();
                componer_lut(m, &cob, &mut d2, &lut, t0, dt);
                salida.push((d1, d2));
            }
            assert!(salida[0] == salida[1], "C distinto de Rust");
            assert!(salida[0] == salida[2], "Zig distinto de Rust");
        }
    }

    #[test]
    fn degradado_imagen_y_mascara() {
        let mut l = Lienzo::new(10, 1);
        let p = Pintura::Degradado {
            x0: 0.0,
            y0: 0.0,
            gx: 0.1,
            gy: 0.0,
            paradas: vec![(0.0, [0.0, 0.0, 0.0, 1.0]), (1.0, [1.0, 1.0, 1.0, 1.0])],
        };
        l.rellenar(&[rectangulo(0.0, 0.0, 10.0, 1.0, 0.0, 0.0)], &p, 1.0, None);
        assert!(l.px[0] < 20 && l.px[9 * 4] > 235);

        let img = [255u8, 0, 0, 255, 0, 0, 255, 255];
        let mut l = Lienzo::new(4, 1);
        let m = l.mascara(&[rectangulo(0.0, 0.0, 3.0, 1.0, 0.0, 0.0)]);
        let p = Pintura::Imagen {
            rgba: &img,
            ancho: 2,
            alto: 1,
            ox: 0.0,
            oy: 0.0,
            sx: 0.5,
            sy: 1.0,
        };
        l.rellenar(
            &[rectangulo(0.0, 0.0, 4.0, 1.0, 0.0, 0.0)],
            &p,
            1.0,
            Some(&m),
        );
        assert_eq!(&l.px[0..4], &[255, 0, 0, 255]);
        assert_eq!(l.px[3 * 4 + 3], 0, "la máscara no recortó");
    }
}

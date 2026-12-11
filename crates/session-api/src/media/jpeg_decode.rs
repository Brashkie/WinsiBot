// SPDX-License-Identifier: GPL-3.0-or-later
//! Leer un JPEG, sin crates: lo que hacía zune-jpeg hasta la 9.5.
//!
//! Los de base y los progresivos de 8 bits, en gris, YCbCr, RGB y CMYK, con
//! cualquier submuestreo y con intervalos de reinicio. El croma se agranda
//! suavizando (3 a 1 con la muestra vecina), como libjpeg.
//!
//! El reparto es el de escribirlo (ver jpeg.rs): el Huffman es decidir bit a
//! bit y queda en Rust; la DCT inversa, agrandar el croma y pasar a RGB son
//! aritmética pareja, y con la feature `native` van en Zig
//! (native/jpeg_decode.zig). Todo en enteros: dan los mismos bytes.
//!
//! Una foto cortada —una descarga a medias— sale con lo que llegó, como en
//! cualquier visor.

/// Del orden en zigzag del archivo al natural. Con 16 lugares de más: una
/// racha de ceros inválida cae ahí y no fuera de la tabla.
const ZZ: [u8; 80] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63, 63, 63, 63, 63, 63, 63, 63, 63, 63, 63,
    63, 63, 63, 63, 63, 63,
];

// ── Bits y Huffman ───────────────────────────────────────────────────────────

struct Bits<'a> {
    d: &'a [u8],
    pos: usize,
    /// Los bits que siguen, desde el más alto.
    buf: u64,
    n: u32,
    /// Se llegó a un marcador o al final: lo que sigue son ceros inventados.
    fin: bool,
}

impl<'a> Bits<'a> {
    fn new(d: &'a [u8], pos: usize) -> Self {
        Bits {
            d,
            pos,
            buf: 0,
            n: 0,
            fin: false,
        }
    }

    /// Deja al menos 32 bits.
    #[inline(always)]
    fn llenar(&mut self) {
        if self.n >= 32 {
            return;
        }
        if let Some(b) = self.d.get(self.pos..self.pos + 4) {
            let x = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
            // Sin ningún 0xFF: van los cuatro juntos.
            if (!x).wrapping_sub(0x0101_0101) & x & 0x8080_8080 == 0 {
                self.buf |= u64::from(x) << (32 - self.n);
                self.n += 32;
                self.pos += 4;
                return;
            }
        }
        self.llenar_de_a_uno();
    }

    #[cold]
    fn llenar_de_a_uno(&mut self) {
        while self.n <= 56 {
            let b = match (self.d.get(self.pos), self.d.get(self.pos + 1)) {
                (Some(0xFF), Some(0)) => {
                    self.pos += 2;
                    0xFF
                }
                (Some(b), _) if *b != 0xFF && !self.fin => {
                    self.pos += 1;
                    *b
                }
                _ => {
                    self.fin = true;
                    0
                }
            };
            self.buf |= u64::from(b) << (56 - self.n);
            self.n += 8;
        }
    }

    #[inline(always)]
    fn ver(&self, k: u32) -> usize {
        (self.buf >> (64 - k)) as usize
    }

    #[inline(always)]
    fn saltar(&mut self, k: u32) {
        self.buf <<= k;
        self.n -= k;
    }

    /// `k` bits (de 0 a 16), con los que ya hay en el búfer.
    #[inline(always)]
    fn tomar(&mut self, k: u32) -> i32 {
        let v = (self.buf >> 1 >> (63 - k)) as i32;
        self.saltar(k);
        v
    }

    /// Un número con signo de `k` bits, como los guarda JPEG.
    #[inline(always)]
    fn con_signo(&mut self, k: u32) -> i32 {
        if k == 0 {
            return 0;
        }
        let v = self.tomar(k);
        if v < 1 << (k - 1) {
            v - (1 << k) + 1
        } else {
            v
        }
    }

    fn bit(&mut self) -> bool {
        self.llenar();
        self.tomar(1) != 0
    }
}

const RAPIDA: u32 = 9;

#[derive(Clone)]
struct Huffman {
    /// Por los primeros 9 bits: largo << 8 | símbolo; 0, si es más largo.
    rapida: [u16; 512],
    /// Por los primeros 9 bits, si entran el código y su valor:
    /// valor << 8 | ceros << 4 | bits en total.
    directa: [i16; 512],
    /// Para los largos: el primer código que ya no es de ese largo (alineado a
    /// 16 bits), y cuánto sumarle para llegar al símbolo.
    tope: [u32; 18],
    suma: [i32; 17],
    simbolos: Vec<u8>,
}

impl Huffman {
    fn new(cuantos: &[u8; 16], simbolos: &[u8]) -> Result<Huffman, String> {
        let mut h = Huffman {
            rapida: [0; 512],
            directa: [0; 512],
            tope: [0; 18],
            suma: [0; 17],
            simbolos: simbolos.to_vec(),
        };
        let (mut codigo, mut k) = (0u32, 0usize);
        for l in 1..=16u32 {
            h.suma[l as usize] = k as i32 - codigo as i32;
            for _ in 0..cuantos[l as usize - 1] {
                if codigo >= 1 << l {
                    return Err("JPEG con una tabla de Huffman inválida".into());
                }
                if l <= RAPIDA {
                    let desde = (codigo << (RAPIDA - l)) as usize;
                    let v = (l as u16) << 8 | u16::from(simbolos[k]);
                    h.rapida[desde..desde + (1 << (RAPIDA - l))].fill(v);
                }
                codigo += 1;
                k += 1;
            }
            h.tope[l as usize] = codigo << (16 - l);
            codigo <<= 1;
        }
        h.tope[17] = u32::MAX;
        for i in 0..512usize {
            let (l, s) = (u32::from(h.rapida[i] >> 8), h.rapida[i] & 0xFF);
            let (ceros, bits) = (s >> 4, u32::from(s & 15));
            if l == 0 || bits == 0 || l + bits > RAPIDA {
                continue;
            }
            let v = (i << l & 511) >> (RAPIDA - bits);
            let v = v as i32;
            let v = if v < 1 << (bits - 1) {
                v - (1 << bits) + 1
            } else {
                v
            };
            if (-128..128).contains(&v) {
                h.directa[i] = (v * 256 + i32::from(ceros) * 16 + (l + bits) as i32) as i16;
            }
        }
        Ok(h)
    }

    /// El próximo símbolo. Pide 16 bits en el búfer.
    #[inline(always)]
    fn leer(&self, b: &mut Bits) -> u8 {
        let r = self.rapida[b.ver(RAPIDA)];
        if r != 0 {
            b.saltar(u32::from(r >> 8));
            return r as u8;
        }
        self.largo(b)
    }

    #[cold]
    fn largo(&self, b: &mut Bits) -> u8 {
        let x = b.ver(16) as u32;
        let l = (RAPIDA as usize + 1..17).find(|&l| x < self.tope[l]);
        let l = l.unwrap_or(16);
        b.saltar(l as u32);
        let i = (x >> (16 - l)) as i32 + self.suma[l];
        // Un código que no existe: se lee como un cero.
        usize::try_from(i)
            .ok()
            .and_then(|i| self.simbolos.get(i))
            .copied()
            .unwrap_or(0)
    }
}

// ── Los bloques ──────────────────────────────────────────────────────────────

/// Un bloque de un JPEG de base. Devuelve si tiene algo más que el promedio.
#[inline(always)]
fn bloque(b: &mut Bits, dc: &Huffman, ac: &Huffman, previo: &mut i32, c: &mut [i16; 64]) -> bool {
    b.llenar();
    let t = u32::from(dc.leer(b) & 15);
    *previo = previo.wrapping_add(b.con_signo(t));
    c[0] = *previo as i16;
    let mut k = 1usize;
    while k < 64 {
        b.llenar();
        let r = i32::from(ac.directa[b.ver(RAPIDA)]);
        if r != 0 {
            b.saltar((r & 15) as u32);
            k += (r >> 4 & 15) as usize;
            c[usize::from(ZZ[k])] = (r >> 8) as i16;
            k += 1;
            continue;
        }
        let rs = ac.leer(b);
        let (ceros, s) = (usize::from(rs >> 4), u32::from(rs & 15));
        if s == 0 {
            if ceros != 15 {
                break;
            }
            k += 16;
            continue;
        }
        k += ceros;
        c[usize::from(ZZ[k])] = b.con_signo(s) as i16;
        k += 1;
    }
    k > 1
}

/// Una pasada de un JPEG progresivo.
#[derive(Clone, Copy)]
struct Pasada {
    desde: usize,
    hasta: usize,
    alto: u32,
    bajo: u32,
}

fn ac_primera(b: &mut Bits, h: &Huffman, c: &mut [i16], p: Pasada, eob: &mut u32) {
    if *eob > 0 {
        *eob -= 1;
        return;
    }
    let mut k = p.desde;
    while k <= p.hasta {
        b.llenar();
        let rs = h.leer(b);
        let (r, s) = (u32::from(rs >> 4), u32::from(rs & 15));
        if s == 0 {
            if r < 15 {
                *eob = (1 << r) - 1 + b.tomar(r) as u32;
                return;
            }
            k += 16;
            continue;
        }
        k += r as usize;
        c[usize::from(ZZ[k])] = (b.con_signo(s) << p.bajo) as i16;
        k += 1;
    }
}

/// Un bit más para los que ya no son cero, y los que dejan de serlo.
fn ac_refinar(b: &mut Bits, h: &Huffman, c: &mut [i16], p: Pasada, eob: &mut u32) {
    let uno = 1i16 << p.bajo;
    let afinar = |b: &mut Bits, v: &mut i16| {
        if b.bit() && *v & uno == 0 {
            *v = v.wrapping_add(if *v > 0 { uno } else { -uno });
        }
    };
    let mut k = p.desde;
    if *eob == 0 {
        while k <= p.hasta {
            b.llenar();
            let rs = h.leer(b);
            let (mut r, s) = (u32::from(rs >> 4), rs & 15);
            let mut nuevo = 0;
            if s != 0 {
                nuevo = if b.tomar(1) != 0 { uno } else { -uno };
            } else if r < 15 {
                *eob = (1 << r) + b.tomar(r) as u32;
                break;
            }
            while k <= p.hasta {
                let v = &mut c[usize::from(ZZ[k])];
                k += 1;
                if *v != 0 {
                    afinar(b, v);
                } else if r == 0 {
                    *v = nuevo;
                    break;
                } else {
                    r -= 1;
                }
            }
        }
    }
    if *eob > 0 {
        while k <= p.hasta {
            let v = &mut c[usize::from(ZZ[k])];
            if *v != 0 {
                afinar(b, v);
            }
            k += 1;
        }
        *eob -= 1;
    }
}

// ── Kernels ──────────────────────────────────────────────────────────────────

type Idct = unsafe extern "C" fn(*const i16, *const u16, *mut u8, usize);
type Color = unsafe extern "C" fn(*const u8, *const u8, *const u8, *mut u8, usize, usize);
type Doble = unsafe extern "C" fn(*const u8, *const u8, *mut u8, usize);

#[derive(Clone, Copy)]
struct Kernels {
    /// 64 coeficientes y 64 pasos de cuantización → 8×8 píxeles, cada fila a
    /// `paso` bytes de la anterior.
    idct: Idct,
    /// Tres filas de `w` muestras → `w` píxeles de 3 o 4 canales.
    color: Color,
    /// Dos filas de `w` muestras de croma → `2w`.
    doble: Doble,
}

#[cfg(feature = "native")]
mod ffi {
    macro_rules! declarar {
        ($i:ident $c:ident $d:ident) => {
            unsafe extern "C" {
                pub fn $i(coef: *const i16, q: *const u16, dst: *mut u8, paso: usize);
                pub fn $c(
                    y: *const u8,
                    cb: *const u8,
                    cr: *const u8,
                    dst: *mut u8,
                    w: usize,
                    canales: usize,
                );
                pub fn $d(cerca: *const u8, lejos: *const u8, dst: *mut u8, w: usize);
            }
        };
    }
    declarar!(winsi_jpegd_idct winsi_jpegd_color winsi_jpegd_doble);
    #[cfg(winsi_v3)]
    declarar!(winsi_jpegd_idct_v3 winsi_jpegd_color_v3 winsi_jpegd_doble_v3);
}

#[cfg(any(test, not(feature = "native")))]
mod rust {
    type V = [i32; 8];

    /// La DCT inversa de 8 puntos de libjpeg (`jidctint`), en 8 columnas.
    #[inline(always)]
    fn pasada(c: &[V; 8], corrimiento: u32) -> [V; 8] {
        let mut r = [[0i32; 8]; 8];
        let redondeo = 1i32 << (corrimiento - 1);
        for i in 0..8 {
            let c = |k: usize| c[k][i];
            let m = i32::wrapping_mul;
            let s = i32::wrapping_add;
            let z1 = m(s(c(2), c(6)), 4433);
            let t2 = z1.wrapping_sub(m(c(6), 15137));
            let t3 = s(z1, m(c(2), 6270));
            let t0 = s(s(c(0), c(4)) << 13, redondeo);
            let t1 = s(c(0).wrapping_sub(c(4)) << 13, redondeo);
            let a = [
                s(t0, t3),
                s(t1, t2),
                t1.wrapping_sub(t2),
                t0.wrapping_sub(t3),
            ];
            let p1 = m(s(c(7), c(1)), -7373);
            let p2 = m(s(c(5), c(3)), -20995);
            let q5 = m(s(s(c(7), c(3)), s(c(5), c(1))), 9633);
            let p3 = s(m(s(c(7), c(3)), -16069), q5);
            let p4 = s(m(s(c(5), c(1)), -3196), q5);
            let b = [
                s(m(c(1), 12299), s(p1, p4)),
                s(m(c(3), 25172), s(p2, p3)),
                s(m(c(5), 16819), s(p2, p4)),
                s(m(c(7), 2446), s(p1, p3)),
            ];
            for k in 0..4 {
                r[k][i] = s(a[k], b[k]) >> corrimiento;
                r[7 - k][i] = a[k].wrapping_sub(b[k]) >> corrimiento;
            }
        }
        r
    }

    fn trasponer(m: &[V; 8]) -> [V; 8] {
        std::array::from_fn(|y| std::array::from_fn(|x| m[x][y]))
    }

    /// SAFETY: 64 coeficientes, 64 pasos, y 8 filas de 8 bytes en `dst`.
    pub unsafe extern "C" fn idct(coef: *const i16, q: *const u16, dst: *mut u8, paso: usize) {
        // SAFETY: lo de arriba.
        let (coef, q) = unsafe { (&*coef.cast::<[i16; 64]>(), &*q.cast::<[u16; 64]>()) };
        let c = std::array::from_fn(|y| {
            std::array::from_fn(|x| i32::from(coef[y * 8 + x]) * i32::from(q[y * 8 + x]))
        });
        let f = trasponer(&pasada(&trasponer(&pasada(&c, 11)), 18));
        for (y, f) in f.iter().enumerate() {
            let f = f.map(|v| v.wrapping_add(128).clamp(0, 255) as u8);
            // SAFETY: lo de arriba.
            unsafe { dst.add(y * paso).cast::<[u8; 8]>().write(f) };
        }
    }

    /// SAFETY: `w` bytes en cada entrada y `w·canales` en `dst`.
    pub unsafe extern "C" fn color(
        y: *const u8,
        cb: *const u8,
        cr: *const u8,
        dst: *mut u8,
        w: usize,
        canales: usize,
    ) {
        // SAFETY: lo de arriba.
        let (y, cb, cr, dst) = unsafe {
            (
                std::slice::from_raw_parts(y, w),
                std::slice::from_raw_parts(cb, w),
                std::slice::from_raw_parts(cr, w),
                std::slice::from_raw_parts_mut(dst, w * canales),
            )
        };
        for (i, d) in dst.chunks_exact_mut(canales).enumerate() {
            // En 16 bits con 4 de fracción, como la de Zig: los coeficientes
            // van por 4096 y el croma por 256.
            let yy = (i32::from(y[i]) << 4) + 8;
            let (b, r) = (i32::from(cb[i]) - 128, i32::from(cr[i]) - 128);
            let alta = |c: i32, k: i32| ((c << 8) * k) >> 16;
            let c = [
                yy + alta(r, 5743),
                yy - alta(b, 1410) - alta(r, 2925),
                yy + alta(b, 7258),
            ];
            for (d, c) in d.iter_mut().zip(c) {
                *d = (c >> 4).clamp(0, 255) as u8;
            }
            if canales == 4 {
                d[3] = 255;
            }
        }
    }

    /// SAFETY: `w` bytes (w > 0) en cada fila y `2w` en `dst`.
    pub unsafe extern "C" fn doble(cerca: *const u8, lejos: *const u8, dst: *mut u8, w: usize) {
        // SAFETY: lo de arriba.
        let (cerca, lejos, dst) = unsafe {
            (
                std::slice::from_raw_parts(cerca, w),
                std::slice::from_raw_parts(lejos, w),
                std::slice::from_raw_parts_mut(dst, w * 2),
            )
        };
        let t = |i: usize| 3 * u16::from(cerca[i]) + u16::from(lejos[i]);
        for (i, d) in dst.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let c = t(i) * 3;
            d[0] = ((c + t(i.saturating_sub(1)) + 8) >> 4) as u8;
            d[1] = ((c + t((i + 1).min(w - 1)) + 7) >> 4) as u8;
        }
    }
}

#[cfg(any(test, not(feature = "native")))]
const RUST: Kernels = Kernels {
    idct: rust::idct,
    color: rust::color,
    doble: rust::doble,
};

fn kernels() -> Kernels {
    #[cfg(feature = "native")]
    {
        #[cfg(winsi_v3)]
        if crate::util::simd::v3() {
            return Kernels {
                idct: ffi::winsi_jpegd_idct_v3,
                color: ffi::winsi_jpegd_color_v3,
                doble: ffi::winsi_jpegd_doble_v3,
            };
        }
        Kernels {
            idct: ffi::winsi_jpegd_idct,
            color: ffi::winsi_jpegd_color,
            doble: ffi::winsi_jpegd_doble,
        }
    }
    #[cfg(not(feature = "native"))]
    RUST
}

// ── El archivo ───────────────────────────────────────────────────────────────

struct Componente {
    id: u8,
    h: usize,
    v: usize,
    q: usize,
    /// El tamaño de verdad, en muestras.
    w: usize,
    alto: usize,
    /// Bloques por fila y filas de bloques, con los de relleno.
    bw: usize,
    bh: usize,
    /// Las muestras, `bw·8` por fila.
    plano: Vec<u8>,
    /// Los coeficientes: solo en los progresivos.
    coefs: Vec<i16>,
}

/// Una imagen leída: `canales` bytes por píxel.
pub struct Imagen {
    pub ancho: u32,
    pub alto: u32,
    pub datos: Vec<u8>,
}

/// Lee un JPEG a RGB (`canales` = 3) o RGBA (4), de hasta `max_pixeles`.
pub fn leer(b: &[u8], canales: usize, max_pixeles: u64) -> Result<Imagen, String> {
    leer_con(b, canales, max_pixeles, kernels())
}

fn u16_en(b: &[u8], i: usize) -> Option<usize> {
    Some(usize::from(u16::from_be_bytes([
        *b.get(i)?,
        *b.get(i + 1)?,
    ])))
}

#[derive(Default)]
struct Lector {
    w: usize,
    h: usize,
    progresivo: bool,
    comps: Vec<Componente>,
    q: [Option<[u16; 64]>; 4],
    dc: [Option<Huffman>; 4],
    ac: [Option<Huffman>; 4],
    reinicio: usize,
    /// El marcador de Adobe: qué transformación de color trae.
    adobe: Option<u8>,
}

fn leer_con(b: &[u8], canales: usize, max: u64, k: Kernels) -> Result<Imagen, String> {
    assert!(canales == 3 || canales == 4);
    if !b.starts_with(&[0xFF, 0xD8]) {
        return Err("no es un JPEG".into());
    }
    let mut l = Lector::default();
    let mut i = 2;
    let mut leido = false;
    // Hasta el final o hasta que se corte: si ya hay imagen, se usa.
    while let Some(m) = marcador(b, &mut i) {
        if m == 0xD9 {
            break;
        }
        let Some(cuerpo) = u16_en(b, i).and_then(|n| b.get(i + 2..i + n)) else {
            break;
        };
        i += cuerpo.len() + 2;
        match m {
            0xC0..=0xC2 => {
                if !l.comps.is_empty() {
                    return Err("JPEG con dos imágenes".into());
                }
                l.progresivo = m == 0xC2;
                l.cuadro(cuerpo, max)?;
            }
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                return Err("JPEG de un tipo que no se usa (aritmético o sin pérdida)".into());
            }
            0xC4 => l.huffman(cuerpo)?,
            0xDB => l.cuantizacion(cuerpo)?,
            0xDD => l.reinicio = u16_en(cuerpo, 0).unwrap_or(0),
            0xEE if cuerpo.starts_with(b"Adobe") => l.adobe = cuerpo.get(11).copied(),
            0xDA => {
                i = l.pasada(b, i, cuerpo, k)?;
                leido = true;
            }
            _ => {}
        }
    }
    if !leido {
        return Err("JPEG sin imagen".into());
    }
    if l.progresivo {
        l.progresivo_a_planos(k);
    }
    Ok(l.a_color(canales, k))
}

/// El próximo marcador, y `i` justo después.
fn marcador(b: &[u8], i: &mut usize) -> Option<u8> {
    loop {
        while *b.get(*i)? != 0xFF {
            *i += 1;
        }
        while *b.get(*i)? == 0xFF {
            *i += 1;
        }
        let m = b[*i];
        *i += 1;
        // 0: no era un marcador. RSTn sueltos: se saltan.
        if m != 0 && !(0xD0..=0xD8).contains(&m) && m != 1 {
            return Some(m);
        }
    }
}

impl Lector {
    fn cuadro(&mut self, c: &[u8], max: u64) -> Result<(), String> {
        let corto = "JPEG con una cabecera cortada";
        if c.len() < 6 {
            return Err(corto.into());
        }
        if c[0] != 8 {
            return Err(format!("JPEG de {} bits", c[0]));
        }
        (self.h, self.w) = (u16_en(c, 1).unwrap_or(0), u16_en(c, 3).unwrap_or(0));
        let n = usize::from(c[5]);
        if self.w == 0 || self.h == 0 || !matches!(n, 1 | 3 | 4) {
            return Err(format!("JPEG de {}x{} y {n} componentes", self.w, self.h));
        }
        if self.w as u64 * self.h as u64 > max {
            return Err(format!("demasiado grande: {}x{}", self.w, self.h));
        }
        let cs = c.get(6..6 + n * 3).ok_or(corto)?.as_chunks::<3>().0;
        let lados: Vec<(usize, usize)> = cs
            .iter()
            .map(|c| (usize::from(c[1] >> 4), usize::from(c[1] & 15)))
            .collect();
        if lados
            .iter()
            .any(|(h, v)| !(1..=4).contains(h) || !(1..=4).contains(v))
        {
            return Err("JPEG con un submuestreo inválido".into());
        }
        let hm = lados.iter().map(|l| l.0).max().unwrap_or(1);
        let vm = lados.iter().map(|l| l.1).max().unwrap_or(1);
        let (mw, mh) = (self.w.div_ceil(8 * hm), self.h.div_ceil(8 * vm));
        for (c, (h, v)) in cs.iter().zip(lados) {
            // Uno solo: un bloque por vez, diga lo que diga su submuestreo.
            let (bw, bh) = (mw * h, mh * v);
            let coefs = if self.progresivo { bw * bh * 64 } else { 0 };
            self.comps.push(Componente {
                id: c[0],
                h,
                v,
                q: usize::from(c[2] & 3),
                w: (self.w * h).div_ceil(hm),
                alto: (self.h * v).div_ceil(vm),
                bw,
                bh,
                plano: vec![0; bw * bh * 64],
                coefs: vec![0; coefs],
            });
        }
        Ok(())
    }

    fn huffman(&mut self, mut c: &[u8]) -> Result<(), String> {
        while let Some((cab, resto)) = c.split_at_checked(17) {
            let cuantos: [u8; 16] = cab[1..].try_into().map_err(|_| "JPEG cortado")?;
            let n = cuantos.iter().map(|n| usize::from(*n)).sum();
            let (simbolos, resto) = resto
                .split_at_checked(n)
                .filter(|_| n <= 256)
                .ok_or("JPEG con una tabla de Huffman cortada")?;
            let h = Some(Huffman::new(&cuantos, simbolos)?);
            let i = usize::from(cab[0] & 3);
            if cab[0] >> 4 == 0 {
                self.dc[i] = h;
            } else {
                self.ac[i] = h;
            }
            c = resto;
        }
        Ok(())
    }

    fn cuantizacion(&mut self, mut c: &[u8]) -> Result<(), String> {
        while let Some((&cab, resto)) = c.split_first() {
            let de_16 = cab >> 4 != 0;
            let n = if de_16 { 128 } else { 64 };
            let (v, resto) = resto
                .split_at_checked(n)
                .ok_or("JPEG con una tabla de cuantización cortada")?;
            let mut q = [0u16; 64];
            for k in 0..64 {
                q[usize::from(ZZ[k])] = if de_16 {
                    u16::from_be_bytes([v[k * 2], v[k * 2 + 1]])
                } else {
                    u16::from(v[k])
                };
            }
            self.q[usize::from(cab & 3)] = Some(q);
            c = resto;
        }
        Ok(())
    }

    /// Los datos de una pasada, desde `i`. Devuelve dónde sigue el archivo.
    fn pasada(&mut self, b: &[u8], i: usize, c: &[u8], k: Kernels) -> Result<usize, String> {
        let corto = "JPEG con una pasada cortada";
        let n = usize::from(*c.first().ok_or(corto)?);
        let cs = c.get(1..1 + n * 2).ok_or(corto)?.as_chunks::<2>().0;
        let fin = c.get(1 + n * 2..4 + n * 2).ok_or(corto)?;
        // Qué componente, y con qué tablas.
        let mut que = Vec::new();
        for c in cs {
            let j = self
                .comps
                .iter()
                .position(|x| x.id == c[0])
                .ok_or("JPEG con una pasada de un componente que no existe")?;
            que.push((j, usize::from(c[1] >> 4 & 3), usize::from(c[1] & 3)));
        }
        let p = Pasada {
            desde: usize::from(fin[0]),
            hasta: usize::from(fin[1]),
            alto: u32::from(fin[2] >> 4),
            bajo: u32::from(fin[2] & 15),
        };
        let p = if self.progresivo {
            let bien = p.desde <= p.hasta && p.hasta < 64 && p.bajo < 14;
            if !bien || (p.desde == 0) != (p.hasta == 0) || (p.desde > 0 && n != 1) {
                return Err("JPEG con una pasada inválida".into());
            }
            p
        } else {
            Pasada {
                desde: 0,
                hasta: 63,
                alto: 0,
                bajo: 0,
            }
        };
        if que.is_empty() {
            return Err(corto.into());
        }
        // Las tablas que hacen falta tienen que estar: las toma prestadas
        // aparte de los componentes, que se modifican.
        let (dc, ac, qs) = (&self.dc, &self.ac, &self.q);
        let tabla = |t: &'_ [Option<Huffman>; 4], i: usize| -> Result<(), String> {
            t[i].is_some()
                .then_some(())
                .ok_or_else(|| "JPEG sin una tabla de Huffman".into())
        };
        for &(j, d, a) in &que {
            if p.desde == 0 && p.alto == 0 {
                tabla(dc, d)?;
            }
            if p.hasta > 0 {
                tabla(ac, a)?;
            }
            if !self.progresivo && qs[self.comps[j].q].is_none() {
                return Err("JPEG sin una tabla de cuantización".into());
            }
        }

        // Con un solo componente van sus bloques de verdad, de a uno; con
        // varios, los de cada unidad (MCU), juntos.
        let solo = n == 1;
        let (cols, filas) = if solo {
            let c = &self.comps[que[0].0];
            (c.w.div_ceil(8), c.alto.div_ceil(8))
        } else {
            let c = &self.comps[0];
            (c.bw / c.h, c.bh / c.v)
        };
        let progresivo = self.progresivo;
        let mut bits = Bits::new(b, i);
        let mut previos = [0i32; 4];
        let mut eob = 0u32;
        let mut coef = [0i16; 64];
        let mut hechas = cols * filas;
        'todo: for u in 0..cols * filas {
            if self.reinicio > 0 && u > 0 && u % self.reinicio == 0 {
                if !siguiente_tramo(&mut bits) {
                    hechas = u;
                    break 'todo;
                }
                (previos, eob) = ([0; 4], 0);
            }
            // Pasado el final, no hay más que leer.
            if bits.fin && bits.buf == 0 && self.reinicio == 0 {
                hechas = u;
                break 'todo;
            }
            let (ux, uy) = (u % cols, u / cols);
            for (s, &(j, d, a)) in que.iter().enumerate() {
                let c = &mut self.comps[j];
                let (ch, cv) = if solo { (1, 1) } else { (c.h, c.v) };
                for by in 0..cv {
                    for bx in 0..ch {
                        let (x, y) = (ux * ch + bx, uy * cv + by);
                        if !progresivo {
                            let (Some(d), Some(a), Some(q)) = (&dc[d], &ac[a], &qs[c.q]) else {
                                continue;
                            };
                            let lleno = bloque(&mut bits, d, a, &mut previos[s], &mut coef);
                            let paso = c.bw * 8;
                            let dst = &mut c.plano[y * 8 * paso + x * 8..];
                            pintar(k, lleno, &coef, q, dst, paso);
                            if lleno {
                                coef = [0; 64];
                            }
                            continue;
                        }
                        let v = &mut c.coefs[(y * c.bw + x) * 64..][..64];
                        match (p.desde, p.alto) {
                            (0, 0) => {
                                let Some(d) = &dc[d] else { continue };
                                bits.llenar();
                                let t = u32::from(d.leer(&mut bits) & 15);
                                previos[s] = previos[s].wrapping_add(bits.con_signo(t));
                                v[0] = (previos[s] << p.bajo) as i16;
                            }
                            (0, _) => {
                                if bits.bit() {
                                    v[0] |= 1 << p.bajo;
                                }
                            }
                            (_, alto) => {
                                let Some(a) = &ac[a] else { continue };
                                if alto == 0 {
                                    ac_primera(&mut bits, a, v, p, &mut eob);
                                } else {
                                    ac_refinar(&mut bits, a, v, p, &mut eob);
                                }
                            }
                        }
                    }
                }
            }
        }
        // Lo que no llegó, gris.
        if !progresivo && hechas < cols * filas {
            for &(j, ..) in &que {
                let c = &mut self.comps[j];
                let alto = if solo { 1 } else { c.v };
                let desde = hechas.div_ceil(cols) * alto * 8 * c.bw * 8;
                c.plano[desde..].fill(128);
            }
        }
        // El búfer pudo adelantarse, pero nunca pasa de un marcador.
        Ok(bits.pos)
    }

    fn progresivo_a_planos(&mut self, k: Kernels) {
        for c in &mut self.comps {
            let Some(q) = &self.q[c.q] else { continue };
            let paso = c.bw * 8;
            for (i, v) in c.coefs.as_chunks::<64>().0.iter().enumerate() {
                let (x, y) = (i % c.bw, i / c.bw);
                let lleno = v[1..].iter().any(|v| *v != 0);
                pintar(k, lleno, v, q, &mut c.plano[y * 8 * paso + x * 8..], paso);
            }
            c.coefs = Vec::new();
        }
    }

    fn a_color(&self, canales: usize, k: Kernels) -> Imagen {
        let (w, h) = (self.w, self.h);
        let mut datos = vec![0u8; w * h * canales];
        let n = self.comps.len();
        // Las filas agrandadas; un poco más anchas, por el redondeo.
        let mut filas: Vec<Vec<u8>> = vec![vec![0; w + 16]; n];
        let hm = self.comps.iter().map(|c| c.h).max().unwrap_or(1);
        let vm = self.comps.iter().map(|c| c.v).max().unwrap_or(1);
        // Sin transformar: RGB (y CMYK) tal cual.
        let ids: Vec<u8> = self.comps.iter().map(|c| c.id).collect();
        let directo = match self.adobe {
            Some(t) => t == 0,
            None => n == 4 || ids == *b"RGB",
        };
        for (y, d) in datos.chunks_exact_mut(w * canales).enumerate() {
            for (c, f) in self.comps.iter().zip(&mut filas) {
                fila_entera(c, y, hm / c.h, vm / c.v, (hm % c.h, vm % c.v), hm, vm, k, f);
            }
            let f = &filas;
            if n == 1 {
                for (d, y) in d.chunks_exact_mut(canales).zip(&f[0]) {
                    d[..3].fill(*y);
                    if canales == 4 {
                        d[3] = 255;
                    }
                }
                continue;
            }
            if directo {
                for (x, d) in d.chunks_exact_mut(canales).enumerate() {
                    d[..3].copy_from_slice(&[f[0][x], f[1][x], f[2][x]]);
                    if canales == 4 {
                        d[3] = 255;
                    }
                }
            } else {
                // SAFETY: las tres filas tienen `w` bytes y `d`, `w·canales`.
                unsafe {
                    (k.color)(
                        f[0].as_ptr(),
                        f[1].as_ptr(),
                        f[2].as_ptr(),
                        d.as_mut_ptr(),
                        w,
                        canales,
                    );
                }
            }
            if n == 4 {
                // CMYK: Adobe lo guarda al revés (255 = sin tinta). Con la
                // transformación, lo que sale de YCbCr son los CMY.
                let al_reves = self.adobe.is_some();
                for (d, t) in d.chunks_exact_mut(canales).zip(&f[3]) {
                    for d in &mut d[..3] {
                        let (c, k) = if al_reves {
                            (*d, *t)
                        } else {
                            (255 - *d, 255 - *t)
                        };
                        *d = ((u32::from(c) * u32::from(k) + 127) / 255) as u8;
                    }
                }
            }
        }
        Imagen {
            ancho: w as u32,
            alto: h as u32,
            datos,
        }
    }
}

/// Un bloque a sus 8×8 píxeles.
#[inline(always)]
fn pintar(k: Kernels, lleno: bool, c: &[i16; 64], q: &[u16; 64], dst: &mut [u8], paso: usize) {
    if lleno {
        assert!(dst.len() >= paso * 7 + 8);
        // SAFETY: se acaba de comprobar que entran las 8 filas.
        unsafe { (k.idct)(c.as_ptr(), q.as_ptr(), dst.as_mut_ptr(), paso) };
        return;
    }
    // Solo el promedio: un color, el mismo que daría la cuenta entera.
    let v = i32::from(c[0]) * i32::from(q[0]);
    let v = ((((v << 13) + 1024) >> 11 << 13) + (1 << 17)) >> 18;
    let v = (v + 128).clamp(0, 255) as u8;
    for f in dst.chunks_mut(paso).take(8) {
        f[..8].fill(v);
    }
}

/// Después de un intervalo: salta al marcador RSTn y sigue desde ahí.
fn siguiente_tramo(b: &mut Bits) -> bool {
    let mut i = b.pos;
    // El búfer pudo no haber llegado al marcador: se busca desde donde quedó.
    while i + 1 < b.d.len() {
        if b.d[i] == 0xFF && (0xD0..=0xD7).contains(&b.d[i + 1]) {
            *b = Bits::new(b.d, i + 2);
            return true;
        }
        if b.d[i] == 0xFF && b.d[i + 1] != 0 && b.d[i + 1] != 0xFF {
            return false;
        }
        i += 1;
    }
    false
}

/// La fila `y` de un componente, agrandada al ancho de la imagen.
#[allow(clippy::too_many_arguments)]
fn fila_entera(
    c: &Componente,
    y: usize,
    rh: usize,
    rv: usize,
    resto: (usize, usize),
    hm: usize,
    vm: usize,
    k: Kernels,
    out: &mut Vec<u8>,
) {
    let paso = c.bw * 8;
    let fila = |y: usize| &c.plano[y.min(c.alto - 1) * paso..][..c.w];
    if (rh, rv) == (1, 1) && resto == (0, 0) {
        out[..c.w].copy_from_slice(fila(y));
        return;
    }
    if rh == 2 && rv <= 2 && resto == (0, 0) {
        let (cerca, lejos) = if rv == 1 {
            (fila(y), fila(y))
        } else {
            let otra = if y.is_multiple_of(2) {
                (y / 2).saturating_sub(1)
            } else {
                y / 2 + 1
            };
            (fila(y / 2), fila(otra))
        };
        if out.len() < c.w * 2 {
            out.resize(c.w * 2, 0);
        }
        // SAFETY: las dos filas tienen `c.w` bytes y `out`, al menos el doble.
        unsafe { (k.doble)(cerca.as_ptr(), lejos.as_ptr(), out.as_mut_ptr(), c.w) };
        return;
    }
    // Los demás, por el más cercano.
    let f = fila(y * c.v / vm);
    for (x, o) in out.iter_mut().enumerate() {
        *o = f[(x * c.h / hm).min(c.w - 1)];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX: u64 = 1 << 26;

    fn foto(w: u32, h: u32) -> Vec<u8> {
        let mut s = 99u32;
        (0..w * h)
            .flat_map(|i| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                let (x, y) = (i % w, i / w);
                let onda = ((x as f32 / 9.0).sin() * (y as f32 / 13.0).cos() * 90.0 + 120.0) as u8;
                let borde = if (x / 17 + y / 11) % 5 == 0 { 70 } else { 0 };
                [onda, (x * 255 / w) as u8 ^ borde, onda / 2 + (s % 40) as u8]
            })
            .collect()
    }

    /// (máxima, media) de la diferencia entre dos imágenes.
    fn diferencia(a: &[u8], b: &[u8]) -> (u8, f64) {
        assert_eq!(a.len(), b.len());
        let d = || a.iter().zip(b).map(|(a, b)| a.abs_diff(*b));
        let suma: u64 = d().map(u64::from).sum();
        (d().max().unwrap_or(0), suma as f64 / a.len() as f64)
    }

    #[test]
    fn lee_lo_mismo_que_el_crate() {
        use ::image_ref::{codecs::jpeg::JpegEncoder, ImageEncoder};
        for (w, h) in [(1u32, 1u32), (7, 5), (16, 16), (333, 211), (64, 9)] {
            let px = foto(w, h);
            for q in [30u8, 75, 95] {
                // El nuestro es 4:2:0 y el del crate, 4:4:4.
                let mut otro = Vec::new();
                JpegEncoder::new_with_quality(&mut otro, q)
                    .write_image(&px, w, h, ::image_ref::ExtendedColorType::Rgb8)
                    .unwrap();
                for j in [crate::media::jpeg::codificar_rust(&px, 3, w, h, q), otro] {
                    let r = leer(&j, 3, MAX).unwrap();
                    assert_eq!((r.ancho, r.alto), (w, h));
                    let suyo = ::image_ref::load_from_memory(&j).unwrap().to_rgb8();
                    let (max, media) = diferencia(&r.datos, suyo.as_raw());
                    assert!(max <= 6 && media < 0.6, "{w}x{h} q{q}: {max} {media}");
                    let rgba = leer(&j, 4, MAX).unwrap().datos;
                    for (a, b) in rgba
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .zip(r.datos.as_chunks::<3>().0)
                    {
                        assert!(a[..3] == *b && a[3] == 255);
                    }
                }
            }
        }
    }

    /// Progresivos, 4:2:2, con reinicios, en gris y CMYK: hechos con libjpeg.
    #[test]
    fn lee_los_de_libjpeg_de_todos_los_tipos() {
        for (n, j) in [
            (
                "444",
                &include_bytes!("../../tests/fixtures/jpeg/progressive_444.jpg")[..],
            ),
            (
                "422",
                include_bytes!("../../tests/fixtures/jpeg/progressive_422.jpg"),
            ),
            (
                "420",
                include_bytes!("../../tests/fixtures/jpeg/progressive_420.jpg"),
            ),
            (
                "gris",
                include_bytes!("../../tests/fixtures/jpeg/progressive_gray.jpg"),
            ),
            (
                "rst",
                include_bytes!("../../tests/fixtures/jpeg/baseline_422_restart.jpg"),
            ),
            ("cmyk", include_bytes!("../../tests/fixtures/jpeg/cmyk.jpg")),
            (
                "cmyk p",
                include_bytes!("../../tests/fixtures/jpeg/progressive_cmyk.jpg"),
            ),
        ] {
            let r = leer(j, 3, MAX).unwrap();
            assert_eq!((r.ancho, r.alto), (131, 101));
            let suyo = ::image_ref::load_from_memory(j).unwrap().to_rgb8();
            let (max, media) = diferencia(&r.datos, suyo.as_raw());
            assert!(max <= 8 && media < 0.7, "{n}: máxima {max}, media {media}");
        }
    }

    #[cfg(feature = "native")]
    #[test]
    fn zig_y_rust_dan_los_mismos_bytes() {
        for (w, h) in [(333u32, 211u32), (31, 64), (1, 3), (34, 2)] {
            let j = crate::media::jpeg::codificar_rust(&foto(w, h), 3, w, h, 88);
            let base = Kernels {
                idct: ffi::winsi_jpegd_idct,
                color: ffi::winsi_jpegd_color,
                doble: ffi::winsi_jpegd_doble,
            };
            for canales in [3, 4] {
                let r = leer_con(&j, canales, MAX, RUST).unwrap().datos;
                assert!(r == leer_con(&j, canales, MAX, base).unwrap().datos);
                assert!(r == leer_con(&j, canales, MAX, kernels()).unwrap().datos);
            }
        }
    }

    #[test]
    fn con_reinicios_da_lo_mismo() {
        // El codificador nativo mete un marcador RST entre los tramos que
        // reparte a cada hilo.
        #[cfg(feature = "native")]
        {
            let (w, h) = (320, 256);
            let px = foto(w, h);
            let img = crate::media::imaging::RgbImage::from_raw(w, h, px).unwrap();
            let uno = crate::media::jpeg::codificar_nativo_con(&img, 80, 1);
            let varios = crate::media::jpeg::codificar_nativo_con(&img, 80, 5);
            assert!(varios.windows(2).any(|v| v == [0xFF, 0xD0]));
            let a = leer(&uno, 3, MAX).unwrap().datos;
            assert!(a == leer(&varios, 3, MAX).unwrap().datos);
        }
    }

    #[test]
    fn la_basura_y_lo_cortado_no_rompen_nada() {
        let j = crate::media::jpeg::codificar_rust(&foto(120, 90), 3, 120, 90, 80);
        // Cortado por la mitad: sale con lo que hay, la parte de arriba igual.
        let entera = leer(&j, 3, MAX).unwrap().datos;
        let media = leer(&j[..j.len() / 2], 3, MAX).unwrap().datos;
        assert_eq!(entera[..120 * 3 * 16], media[..120 * 3 * 16]);
        assert!(leer(&j, 3, 100).is_err(), "pasó el tope");
        assert!(leer(b"\xFF\xD8\xFF", 3, MAX).is_err());
        assert!(leer(b"hola", 3, MAX).is_err());
        // Con cualquier byte cambiado: un error o una imagen, nunca un pánico.
        let mut s = 7u32;
        for _ in 0..3_000 {
            let mut k = j.clone();
            for _ in 0..3 {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                let i = s as usize % k.len();
                k[i] = (s >> 24) as u8;
            }
            let _ = leer(&k, 4, 1 << 18);
        }
    }
}

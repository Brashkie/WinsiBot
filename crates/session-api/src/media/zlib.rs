// SPDX-License-Identifier: GPL-3.0-or-later
//! zlib (RFC 1950) y deflate (RFC 1951), sin crates: lo que piden los PNG.
//!
//! Hasta la 9.5 lo hacían flate2, miniz_oxide y fdeflate, dentro de `image`.
//!
//! - `inflar`: bloques guardados, con Huffman fijo y dinámico. Los códigos se
//!   decodifican con una tabla de 10 bits (casi todos los símbolos caben) y,
//!   los más largos, contando bit a bit.
//! - `desinflar`: LZ77 con cadenas de hash (ventana de 32 KB) y Huffman
//!   dinámico por bloque, con largos limitados a 15 bits y códigos completos
//!   (zlib rechaza los incompletos).

// ── Sumas ────────────────────────────────────────────────────────────────────

pub fn adler32(datos: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    // 5552: lo más que se puede sumar sin pasarse de u32 antes del módulo.
    for trozo in datos.chunks(5552) {
        for &x in trozo {
            a += u32::from(x);
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    (b << 16) | a
}

fn tabla_crc() -> &'static [u32; 256] {
    static T: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut t = [0u32; 256];
        for (n, e) in t.iter_mut().enumerate() {
            let mut c = n as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
            *e = c;
        }
        t
    })
}

/// El CRC-32 de PNG (y de gzip), sobre varios trozos seguidos.
pub fn crc32(trozos: &[&[u8]]) -> u32 {
    let t = tabla_crc();
    let mut c = !0u32;
    for trozo in trozos {
        for &x in *trozo {
            c = t[((c ^ u32::from(x)) & 0xFF) as usize] ^ (c >> 8);
        }
    }
    !c
}

// ── Tablas de deflate ────────────────────────────────────────────────────────

const BASE_LARGO: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const EXTRA_LARGO: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const BASE_DIST: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const EXTRA_DIST: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
/// El orden en que van los largos del código de largos.
const ORDEN: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

// ── Inflar ───────────────────────────────────────────────────────────────────

struct Bits<'a> {
    d: &'a [u8],
    pos: usize,
    buf: u64,
    n: u32,
}

impl<'a> Bits<'a> {
    fn new(d: &'a [u8]) -> Self {
        Bits {
            d,
            pos: 0,
            buf: 0,
            n: 0,
        }
    }

    #[inline]
    fn llenar(&mut self) {
        // De a 8 bytes mientras haya: los que entren en el búfer.
        if let Some(b) = self.d.get(self.pos..self.pos + 8) {
            let v = u64::from_le_bytes(b.try_into().expect("8"));
            self.buf |= v << self.n;
            let k = (63 - self.n) / 8;
            self.pos += k as usize;
            self.n += k * 8;
            // Sin los bits del byte que no entró entero.
            self.buf &= (1u64 << self.n) - 1;
            return;
        }
        while self.n <= 56 {
            let b = self.d.get(self.pos).copied().unwrap_or(0);
            // Pasado el final se leen ceros; `pasado` lo detecta.
            self.pos += 1;
            self.buf |= u64::from(b) << self.n;
            self.n += 8;
        }
    }

    fn pasado(&self) -> bool {
        // Se consumieron más bits de los que hay.
        self.pos * 8 - self.n as usize > self.d.len() * 8
    }

    #[inline]
    fn ver(&mut self, k: u32) -> u32 {
        if self.n < k {
            self.llenar();
        }
        (self.buf & ((1u64 << k) - 1)) as u32
    }

    #[inline]
    fn tomar(&mut self, k: u32) -> u32 {
        let v = self.ver(k);
        self.buf >>= k;
        self.n -= k;
        v
    }

    fn alinear(&mut self) {
        let r = self.n % 8;
        self.tomar(r);
    }
}

const RAPIDA: u32 = 10;

/// Un código de Huffman canónico para decodificar.
struct Codigo {
    /// (símbolo, largo) por los primeros RAPIDA bits; largo 0: más largo.
    rapida: Vec<(u16, u8)>,
    cuantos: [u16; 16],
    simbolos: Vec<u16>,
    /// La tabla como la lee el bucle en C (ver native/inflate.c); vacía sin él.
    #[cfg(feature = "native")]
    entradas: Vec<u32>,
}

/// El bucle de símbolos en C.
#[cfg(feature = "native")]
mod ffi {
    unsafe extern "C" {
        pub fn winsi_inflate_bloque(
            d: *const u8,
            largo: usize,
            pos: *mut usize,
            buf: *mut u64,
            n: *mut u32,
            lit: *const u32,
            dist: *const u32,
            out: *mut u8,
            o: *mut usize,
            cap: usize,
        ) -> u32;
    }
    /// Bits de las tablas de literales y de distancias.
    pub const BITS: [u32; 2] = [12, 10];
}

impl Codigo {
    /// Con la tabla para C: de literales y largos (`cual` = 0) o de distancias.
    #[cfg_attr(not(feature = "native"), allow(unused_variables, unused_mut))]
    fn para(largos: &[u8], cual: usize) -> Result<Codigo, String> {
        let mut c = Codigo::armar(largos, cfg!(not(feature = "native")))?;
        #[cfg(feature = "native")]
        {
            let bits = ffi::BITS[cual];
            let mut t = vec![0u32; 1 << bits];
            let (mut codigo, mut k) = (0u32, 0usize);
            for (l, &n) in c.cuantos.iter().enumerate().take(bits as usize + 1).skip(1) {
                for s in &c.simbolos[k..k + usize::from(n)] {
                    let s = usize::from(*s);
                    let (base, extra, tipo) = match (cual, s) {
                        (0, 0..=255) => (s as u32, 0, 1 << 9),
                        (0, 256) => (0, 0, 1 << 10),
                        (0, 257..=285) => (u32::from(BASE_LARGO[s - 257]), EXTRA_LARGO[s - 257], 0),
                        (1, 0..=29) => (u32::from(BASE_DIST[s]), EXTRA_DIST[s], 0),
                        // Los que no existen quedan en 0: el error lo da Rust.
                        _ => {
                            codigo += 1;
                            continue;
                        }
                    };
                    let e = base << 16 | tipo | u32::from(extra) << 5 | l as u32;
                    let desde = (codigo.reverse_bits() >> (32 - l)) as usize;
                    for e_ in t[desde..].iter_mut().step_by(1 << l) {
                        *e_ = e;
                    }
                    codigo += 1;
                }
                k += usize::from(n);
                codigo <<= 1;
            }
            c.entradas = t;
        }
        Ok(c)
    }

    fn new(largos: &[u8]) -> Result<Codigo, String> {
        Codigo::armar(largos, true)
    }

    /// Sin la tabla de acá (con la de C alcanza), los pocos símbolos que
    /// quedan se leen bit a bit.
    fn armar(largos: &[u8], con_tabla: bool) -> Result<Codigo, String> {
        let mut cuantos = [0u16; 16];
        for &l in largos {
            cuantos[usize::from(l)] += 1;
        }
        cuantos[0] = 0;
        // Que no sobren códigos.
        let mut libres = 1i32;
        for &c in &cuantos[1..] {
            libres = libres * 2 - i32::from(c);
            if libres < 0 {
                return Err("código de Huffman inválido".into());
            }
        }
        let mut desde = [0u16; 16];
        for l in 1..16 {
            desde[l] = desde[l - 1] + cuantos[l - 1];
        }
        let mut simbolos = vec![0u16; largos.len()];
        let mut d = desde;
        for (s, &l) in largos.iter().enumerate() {
            if l != 0 {
                simbolos[usize::from(d[usize::from(l)])] = s as u16;
                d[usize::from(l)] += 1;
            }
        }
        let mut rapida = vec![(0u16, 0u8); if con_tabla { 1 << RAPIDA } else { 0 }];
        let mut codigo = 0u32;
        let mut k = 0usize;
        for (l, &cuantos_l) in cuantos.iter().enumerate().take(RAPIDA as usize + 1).skip(1) {
            for _ in 0..cuantos_l {
                let s = simbolos[k];
                k += 1;
                // Al revés: deflate manda los códigos desde el bit alto.
                let rev = codigo.reverse_bits() >> (32 - l);
                let mut i = rev as usize;
                while i < rapida.len() {
                    rapida[i] = (s, l as u8);
                    i += 1 << l;
                }
                codigo += 1;
            }
            codigo <<= 1;
        }
        Ok(Codigo {
            rapida,
            cuantos,
            simbolos,
            #[cfg(feature = "native")]
            entradas: Vec::new(),
        })
    }

    #[inline]
    fn leer(&self, b: &mut Bits) -> Result<u16, String> {
        let i = b.ver(RAPIDA) as usize;
        let (s, l) = self.rapida.get(i).copied().unwrap_or((0, 0));
        if l != 0 {
            b.tomar(u32::from(l));
            return Ok(s);
        }
        // Más largo que la tabla: bit a bit, como puff.c.
        let (mut codigo, mut primero, mut indice) = (0i32, 0i32, 0i32);
        for l in 1..16 {
            codigo |= b.tomar(1) as i32;
            let c = i32::from(self.cuantos[l]);
            if codigo - c < primero {
                return Ok(self.simbolos[(indice + (codigo - primero)) as usize]);
            }
            indice += c;
            primero += c;
            primero <<= 1;
            codigo <<= 1;
        }
        Err("código de Huffman inválido".into())
    }
}

fn fijos() -> &'static (Codigo, Codigo) {
    static F: std::sync::OnceLock<(Codigo, Codigo)> = std::sync::OnceLock::new();
    F.get_or_init(|| {
        let mut l = [0u8; 288];
        l[..144].fill(8);
        l[144..256].fill(9);
        l[256..280].fill(7);
        l[280..].fill(8);
        (
            Codigo::para(&l, 0).expect("fijo"),
            Codigo::para(&[5u8; 30], 1).expect("fijo"),
        )
    })
}

/// Deflate crudo, sin pasar de `tope` bytes de salida.
pub fn inflar_crudo(d: &[u8], tope: usize) -> Result<Vec<u8>, String> {
    // Si se sabe cuánto sale (un PNG lo sabe), se reserva justo.
    let mut out = Vec::with_capacity(if tope < usize::MAX { tope } else { d.len() * 3 });
    let mut b = Bits::new(d);
    loop {
        let ultimo = b.tomar(1) == 1;
        match b.tomar(2) {
            0 => {
                b.alinear();
                let largo = b.tomar(16) as usize;
                let nlargo = b.tomar(16) as usize;
                if largo != !nlargo & 0xFFFF {
                    return Err("bloque guardado inválido".into());
                }
                // Lo que quedó en el búfer de bits va primero.
                for _ in 0..largo {
                    out.push(b.tomar(8) as u8);
                }
                if out.len() > tope {
                    return Err("demasiado grande".into());
                }
            }
            1 => {
                let (lit, dist) = fijos();
                bloque(&mut b, &mut out, lit, dist, tope)?;
            }
            2 => {
                let nlit = b.tomar(5) as usize + 257;
                let ndist = b.tomar(5) as usize + 1;
                let nlargos = b.tomar(4) as usize + 4;
                let mut ll = [0u8; 19];
                for &i in &ORDEN[..nlargos] {
                    ll[i] = b.tomar(3) as u8;
                }
                let cl = Codigo::new(&ll)?;
                let mut largos = Vec::with_capacity(nlit + ndist);
                while largos.len() < nlit + ndist {
                    match cl.leer(&mut b)? {
                        s @ 0..=15 => largos.push(s as u8),
                        16 => {
                            let previo = *largos.last().ok_or("repetición sin previo")?;
                            for _ in 0..3 + b.tomar(2) {
                                largos.push(previo);
                            }
                        }
                        17 => largos.extend(std::iter::repeat_n(0, 3 + b.tomar(3) as usize)),
                        _ => largos.extend(std::iter::repeat_n(0, 11 + b.tomar(7) as usize)),
                    }
                }
                if largos.len() != nlit + ndist || largos[256] == 0 {
                    return Err("largos inválidos".into());
                }
                let lit = Codigo::para(&largos[..nlit], 0)?;
                let dist = Codigo::para(&largos[nlit..], 1)?;
                bloque(&mut b, &mut out, &lit, &dist, tope)?;
            }
            _ => return Err("tipo de bloque inválido".into()),
        }
        if b.pasado() {
            return Err("deflate cortado".into());
        }
        if ultimo {
            return Ok(out);
        }
    }
}

/// El camino caliente: los símbolos de un bloque, con el búfer de bits en
/// variables locales (en el struct, detrás de `&mut`, cada operación iba a
/// memoria) y sin `Result` por símbolo.
fn bloque(
    b: &mut Bits,
    out: &mut Vec<u8>,
    lit: &Codigo,
    dist: &Codigo,
    tope: usize,
) -> Result<(), String> {
    let d = b.d;
    let (mut buf, mut n, mut pos) = (b.buf, b.n, b.pos);
    macro_rules! llenar {
        () => {
            if n < 32 {
                if let Some(x) = d.get(pos..pos + 8) {
                    buf |= u64::from_le_bytes(x.try_into().expect("8")) << n;
                    let k = (63 - n) / 8;
                    pos += k as usize;
                    n += k * 8;
                    buf &= (1u64 << n) - 1;
                } else {
                    // Cerca del final: de a uno, con ceros pasado el final.
                    // Si ya se consumieron bits que no existen, está cortado
                    // (sin esto, los ceros se leerían como literales sin fin).
                    if pos * 8 - n as usize > d.len() * 8 {
                        break Err("deflate cortado".to_string());
                    }
                    while n <= 56 {
                        buf |= u64::from(d.get(pos).copied().unwrap_or(0)) << n;
                        pos += 1;
                        n += 8;
                    }
                }
            }
        };
    }
    macro_rules! tomar {
        ($k:expr) => {{
            let k = $k;
            let v = (buf & ((1u64 << k) - 1)) as u32;
            buf >>= k;
            n -= k;
            v
        }};
    }
    // Un símbolo: por la tabla si cabe; si no, bit a bit.
    macro_rules! simbolo {
        ($c:expr) => {{
            let c = $c;
            let i = (buf & ((1 << RAPIDA) - 1)) as usize;
            let (s, l) = c.rapida.get(i).copied().unwrap_or((0, 0));
            if l != 0 {
                tomar!(u32::from(l));
                s
            } else {
                let mut tmp = Bits {
                    d: &[],
                    pos: 0,
                    buf,
                    n,
                };
                let r = c.leer(&mut tmp)?;
                buf = tmp.buf;
                n = tmp.n;
                r
            }
        }};
    }
    let resultado = loop {
        // Lo que se pueda, en C; vuelve ante cualquier cosa rara, y ese
        // símbolo se resuelve acá abajo.
        #[cfg(feature = "native")]
        {
            let libre = tope.saturating_sub(out.len());
            if out.capacity() - out.len() < libre.min(1 << 16) {
                out.reserve(libre.min(1 << 18));
            }
            let mut o = out.len();
            // SAFETY: las tablas tienen 2^12 y 2^10 entradas; C escribe solo
            // dentro de `cap`, que ya está reservado, y `o` bytes quedan
            // escritos.
            let fin = unsafe {
                let cap = out.capacity().min(tope);
                let fin = ffi::winsi_inflate_bloque(
                    d.as_ptr(),
                    d.len(),
                    &mut pos,
                    &mut buf,
                    &mut n,
                    lit.entradas.as_ptr(),
                    dist.entradas.as_ptr(),
                    out.as_mut_ptr(),
                    &mut o,
                    cap,
                );
                out.set_len(o);
                fin
            };
            if fin != 0 {
                break Ok(());
            }
        }
        llenar!();
        let s = simbolo!(lit);
        if s < 256 {
            if out.len() >= tope {
                break Err("demasiado grande".to_string());
            }
            out.push(s as u8);
            continue;
        }
        if s == 256 {
            break Ok(());
        }
        let i = usize::from(s - 257);
        if i >= 29 {
            break Err("largo inválido".to_string());
        }
        let largo = usize::from(BASE_LARGO[i]) + tomar!(u32::from(EXTRA_LARGO[i])) as usize;
        llenar!();
        let j = usize::from(simbolo!(dist));
        if j >= 30 {
            break Err("distancia inválida".to_string());
        }
        llenar!();
        let dd = usize::from(BASE_DIST[j]) + tomar!(u32::from(EXTRA_DIST[j])) as usize;
        if dd > out.len() {
            break Err("distancia más allá del principio".to_string());
        }
        if out.len() + largo > tope {
            break Err("demasiado grande".to_string());
        }
        let desde = out.len() - dd;
        // Si se pisa (d < largo), el patrón de d bytes se repite: se copia lo
        // que ya hay, que se duplica en cada vuelta.
        let mut falta = largo;
        while falta > 0 {
            let k = falta.min(out.len() - desde);
            out.extend_from_within(desde..desde + k);
            falta -= k;
        }
        if pos * 8 - n as usize > d.len() * 8 {
            break Err("deflate cortado".to_string());
        }
    };
    (b.buf, b.n, b.pos) = (buf, n, pos);
    resultado
}

/// Un flujo zlib.
pub fn inflar(d: &[u8], tope: usize) -> Result<Vec<u8>, String> {
    if d.len() < 6 || d[0] & 0x0F != 8 || (u16::from(d[0]) << 8 | u16::from(d[1])) % 31 != 0 {
        return Err("no es zlib".into());
    }
    if d[1] & 0x20 != 0 {
        return Err("zlib con diccionario".into());
    }
    // La suma del final no se mira: algunos PNG la traen mal o cortada, y
    // cualquier visor los abre igual.
    inflar_crudo(&d[2..], tope)
}

// ── Desinflar ────────────────────────────────────────────────────────────────

struct Escritor {
    out: Vec<u8>,
    buf: u64,
    n: u32,
}

impl Escritor {
    #[inline]
    fn poner(&mut self, v: u32, k: u32) {
        self.buf |= u64::from(v) << self.n;
        self.n += k;
        while self.n >= 8 {
            self.out.push(self.buf as u8);
            self.buf >>= 8;
            self.n -= 8;
        }
    }

    fn alinear(&mut self) {
        if self.n > 0 {
            self.out.push(self.buf as u8);
            self.buf = 0;
            self.n = 0;
        }
    }
}

/// Largos de un código de Huffman para `frec`, de hasta `max` bits, completo.
fn largos(frec: &[u32], max: u8) -> Vec<u8> {
    let mut l = vec![0u8; frec.len()];
    let usados: Vec<usize> = (0..frec.len()).filter(|&i| frec[i] > 0).collect();
    match usados.len() {
        0 => {
            l[0] = 1;
            l[1] = 1;
            return l;
        }
        1 => {
            // Uno solo: con otro de relleno, para que el código sea completo.
            let s = usados[0];
            l[s] = 1;
            l[if s == 0 { 1 } else { 0 }] = 1;
            return l;
        }
        _ => {}
    }
    // Huffman con un montículo: (frecuencia, nodo).
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;
    let mut padre = vec![usize::MAX; usados.len() * 2];
    let mut m: BinaryHeap<Reverse<(u64, usize)>> = usados
        .iter()
        .enumerate()
        .map(|(k, &s)| Reverse((u64::from(frec[s]), k)))
        .collect();
    let mut siguiente = usados.len();
    while m.len() > 1 {
        let Reverse((fa, a)) = m.pop().expect("dos");
        let Reverse((fb, b)) = m.pop().expect("dos");
        padre[a] = siguiente;
        padre[b] = siguiente;
        m.push(Reverse((fa + fb, siguiente)));
        siguiente += 1;
    }
    for (k, &s) in usados.iter().enumerate() {
        let mut d = 0u32;
        let mut n = k;
        while padre[n] != usize::MAX {
            n = padre[n];
            d += 1;
        }
        l[s] = d.min(u32::from(max)) as u8;
    }
    // Recortados a `max`, el código puede sobrar: alargar los más cortos que
    // se puedan hasta que entre (Kraft ≤ 1), y después acortar lo que se
    // pueda hasta que sea completo (Kraft = 1).
    let total = 1u64 << max;
    let kraft = |l: &[u8]| -> u64 {
        l.iter()
            .filter(|&&x| x > 0)
            .map(|&x| 1u64 << (max - x))
            .sum()
    };
    let mut k = kraft(&l);
    while k > total {
        // El más largo que todavía puede crecer (cuesta menos).
        let s = usados
            .iter()
            .copied()
            .filter(|&s| l[s] < max)
            .max_by_key(|&s| (l[s], std::cmp::Reverse(frec[s])))
            .expect("hay");
        k -= 1u64 << (max - l[s] - 1);
        l[s] += 1;
    }
    while k < total {
        // El más largo que se pueda acortar sin pasarse.
        let s = usados
            .iter()
            .copied()
            .filter(|&s| l[s] > 1 && k + (1u64 << (max - l[s])) <= total)
            .max_by_key(|&s| (l[s], frec[s]));
        let Some(s) = s else { break };
        k += 1u64 << (max - l[s]);
        l[s] -= 1;
    }
    l
}

/// Los códigos canónicos de unos largos, ya dados vuelta para escribir.
fn codigos(largos: &[u8]) -> Vec<u32> {
    let mut cuantos = [0u32; 16];
    for &l in largos {
        cuantos[usize::from(l)] += 1;
    }
    cuantos[0] = 0;
    let mut proximo = [0u32; 16];
    let mut c = 0;
    for b in 1..16 {
        c = (c + cuantos[b - 1]) << 1;
        proximo[b] = c;
    }
    largos
        .iter()
        .map(|&l| {
            if l == 0 {
                return 0;
            }
            let v = proximo[usize::from(l)];
            proximo[usize::from(l)] += 1;
            v.reverse_bits() >> (32 - u32::from(l))
        })
        .collect()
}

#[derive(Clone, Copy)]
enum Simbolo {
    Lit(u8),
    /// (largo, distancia).
    Copia(u16, u16),
}

/// El código de cada largo (3 a 258) y de cada distancia, por tabla: como
/// `_length_code` y `_dist_code` de zlib.
fn tablas_codigos() -> &'static ([u8; 259], [u8; 512]) {
    static T: std::sync::OnceLock<([u8; 259], [u8; 512])> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut l = [0u8; 259];
        for (v, x) in l.iter_mut().enumerate().skip(3) {
            *x = BASE_LARGO
                .iter()
                .rposition(|&b| usize::from(b) <= v)
                .unwrap_or(0) as u8;
        }
        // Las distancias hasta 256, directo; las demás, por (d - 1) >> 7.
        let mut d = [0u8; 512];
        for (k, x) in d.iter_mut().enumerate() {
            let dist = if k < 256 { k + 1 } else { ((k - 256) << 7) + 1 };
            *x = BASE_DIST
                .iter()
                .rposition(|&b| usize::from(b) <= dist)
                .unwrap_or(0) as u8;
        }
        (l, d)
    })
}

#[inline]
fn indice_largo(l: u16) -> usize {
    usize::from(tablas_codigos().0[usize::from(l)])
}

#[inline]
fn indice_dist(d: u16) -> usize {
    let t = &tablas_codigos().1;
    let d = usize::from(d) - 1;
    usize::from(if d < 256 { t[d] } else { t[256 + (d >> 7)] })
}

/// Los largos de un código en el formato de deflate (con 16, 17 y 18).
fn rle(largos: &[u8]) -> Vec<(u8, u8)> {
    let mut v = Vec::new();
    let mut i = 0;
    while i < largos.len() {
        let x = largos[i];
        let mut n = 1;
        while i + n < largos.len() && largos[i + n] == x {
            n += 1;
        }
        let mut resto = n;
        if x == 0 {
            while resto >= 11 {
                let k = resto.min(138);
                v.push((18, (k - 11) as u8));
                resto -= k;
            }
            if resto >= 3 {
                v.push((17, (resto - 3) as u8));
                resto = 0;
            }
        } else {
            v.push((x, 0));
            resto -= 1;
            while resto >= 3 {
                let k = resto.min(6);
                v.push((16, (k - 3) as u8));
                resto -= k;
            }
        }
        for _ in 0..resto {
            v.push((x, 0));
        }
        i += n;
    }
    v
}

fn escribir_bloque(w: &mut Escritor, simbolos: &[Simbolo], ultimo: bool) {
    let mut fl = [0u32; 286];
    let mut fd = [0u32; 30];
    for s in simbolos {
        match *s {
            Simbolo::Lit(b) => fl[usize::from(b)] += 1,
            Simbolo::Copia(l, d) => {
                fl[257 + indice_largo(l)] += 1;
                fd[indice_dist(d)] += 1;
            }
        }
    }
    fl[256] = 1;
    let ll = largos(&fl, 15);
    let ld = largos(&fd, 15);
    let nlit = (257..=286)
        .rev()
        .find(|&n| ll[n - 1] != 0)
        .unwrap_or(257)
        .max(257);
    let ndist = (1..=30).rev().find(|&n| ld[n - 1] != 0).unwrap_or(1).max(1);
    let mut todos = ll[..nlit].to_vec();
    todos.extend_from_slice(&ld[..ndist]);
    let r = rle(&todos);
    let mut fc = [0u32; 19];
    for &(s, _) in &r {
        fc[usize::from(s)] += 1;
    }
    let lc = largos(&fc, 7);
    let cc = codigos(&lc);
    let nlargos = (4..=19).rev().find(|&n| lc[ORDEN[n - 1]] != 0).unwrap_or(4);

    w.poner(u32::from(ultimo), 1);
    w.poner(2, 2);
    w.poner((nlit - 257) as u32, 5);
    w.poner((ndist - 1) as u32, 5);
    w.poner((nlargos - 4) as u32, 4);
    for &i in &ORDEN[..nlargos] {
        w.poner(u32::from(lc[i]), 3);
    }
    for &(s, extra) in &r {
        w.poner(cc[usize::from(s)], u32::from(lc[usize::from(s)]));
        match s {
            16 => w.poner(u32::from(extra), 2),
            17 => w.poner(u32::from(extra), 3),
            18 => w.poner(u32::from(extra), 7),
            _ => {}
        }
    }
    let cl = codigos(&ll);
    let cd = codigos(&ld);
    for s in simbolos {
        match *s {
            Simbolo::Lit(b) => w.poner(cl[usize::from(b)], u32::from(ll[usize::from(b)])),
            Simbolo::Copia(l, d) => {
                let i = indice_largo(l);
                w.poner(cl[257 + i], u32::from(ll[257 + i]));
                w.poner(u32::from(l - BASE_LARGO[i]), u32::from(EXTRA_LARGO[i]));
                let j = indice_dist(d);
                w.poner(cd[j], u32::from(ld[j]));
                w.poner(u32::from(d - BASE_DIST[j]), u32::from(EXTRA_DIST[j]));
            }
        }
    }
    w.poner(cl[256], u32::from(ll[256]));
}

/// Cuántos bytes iguales hay al principio de `a` y `b`, hasta `max`: de a 8.
#[inline]
fn coinciden(a: &[u8], b: &[u8], max: usize) -> usize {
    let mut l = 0;
    while l + 8 <= max {
        let x = u64::from_le_bytes(a[l..l + 8].try_into().expect("8"))
            ^ u64::from_le_bytes(b[l..l + 8].try_into().expect("8"));
        if x != 0 {
            return l + (x.trailing_zeros() / 8) as usize;
        }
        l += 8;
    }
    while l < max && a[l] == b[l] {
        l += 1;
    }
    l
}

/// Deflate crudo. `esfuerzo`: cuántos candidatos mira LZ77 por posición
/// (4 rápido, 32 normal, 256 máximo).
pub fn desinflar_crudo(d: &[u8], esfuerzo: usize) -> Vec<u8> {
    const VENTANA: usize = 1 << 15;
    const HASH: usize = 1 << 15;
    let mut w = Escritor {
        out: Vec::with_capacity(d.len() / 2 + 64),
        buf: 0,
        n: 0,
    };
    if d.is_empty() {
        // Un bloque fijo vacío.
        w.poner(1, 1);
        w.poner(1, 2);
        w.poner(0, 7);
        w.alinear();
        return w.out;
    }
    let hash = |i: usize| -> usize {
        ((u32::from(d[i]) << 10 ^ u32::from(d[i + 1]) << 5 ^ u32::from(d[i + 2]))
            .wrapping_mul(0x9E37_79B1)
            >> 17) as usize
            & (HASH - 1)
    };
    let mut cabeza = vec![usize::MAX; HASH];
    let mut previo = vec![usize::MAX; VENTANA];
    let mut simbolos: Vec<Simbolo> = Vec::with_capacity(1 << 16);
    let insertar = |i: usize, cabeza: &mut Vec<usize>, previo: &mut Vec<usize>| {
        if i + 2 < d.len() {
            let h = hash(i);
            previo[i & (VENTANA - 1)] = cabeza[h];
            cabeza[h] = i;
        }
    };
    let mut i = 0;
    while i < d.len() {
        let mut mejor = (0usize, 0usize);
        if i + 2 < d.len() {
            let h = hash(i);
            let mut c = cabeza[h];
            let max = (d.len() - i).min(258);
            let mut vueltas = esfuerzo;
            while c != usize::MAX && i - c < VENTANA && vueltas > 0 {
                if d[c + mejor.0.min(max - 1)] == d[i + mejor.0.min(max - 1)] {
                    let l = coinciden(&d[c..], &d[i..], max);
                    if l > mejor.0 {
                        mejor = (l, i - c);
                        if l == max {
                            break;
                        }
                    }
                }
                let p = previo[c & (VENTANA - 1)];
                if p == usize::MAX || p >= c {
                    break;
                }
                c = p;
                vueltas -= 1;
            }
        }
        if mejor.0 >= 3 {
            simbolos.push(Simbolo::Copia(mejor.0 as u16, mejor.1 as u16));
            // En el modo rápido, de una coincidencia larga se indexan solo
            // las primeras posiciones (como el `max_insert_length` de zlib).
            let indexar = if esfuerzo <= 4 {
                mejor.0.min(16)
            } else {
                mejor.0
            };
            for k in 0..indexar {
                insertar(i + k, &mut cabeza, &mut previo);
            }
            i += mejor.0;
        } else {
            simbolos.push(Simbolo::Lit(d[i]));
            insertar(i, &mut cabeza, &mut previo);
            i += 1;
        }
        if simbolos.len() >= 1 << 15 {
            escribir_bloque(&mut w, &simbolos, false);
            simbolos.clear();
        }
    }
    escribir_bloque(&mut w, &simbolos, true);
    w.alinear();
    w.out
}

/// Un flujo zlib.
pub fn desinflar(d: &[u8], esfuerzo: usize) -> Vec<u8> {
    let mut out = vec![0x78, 0x9C];
    out.extend(desinflar_crudo(d, esfuerzo));
    out.extend_from_slice(&adler32(d).to_be_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn datos() -> Vec<Vec<u8>> {
        let mut s = 0x1234_5678u32;
        let mut azar = || {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            s
        };
        let texto = "el bot de WinsiBot dibuja tarjetas y stickers; "
            .repeat(500)
            .into_bytes();
        let ruido: Vec<u8> = (0..70_000).map(|_| azar() as u8).collect();
        let poco: Vec<u8> = (0..100_000).map(|_| (azar() % 4) as u8).collect();
        vec![
            Vec::new(),
            vec![7],
            vec![0; 100_000],
            texto,
            ruido,
            poco,
            b"abcabcabcabcabcX".to_vec(),
        ]
    }

    #[test]
    fn ida_y_vuelta() {
        for d in datos() {
            for esfuerzo in [4, 32] {
                let z = desinflar(&d, esfuerzo);
                assert_eq!(inflar(&z, usize::MAX).unwrap(), d, "{} bytes", d.len());
            }
        }
    }

    #[test]
    fn lee_lo_que_escribe_otro_y_al_reves() {
        use std::io::{Read, Write};
        for d in datos() {
            // De flate2 (miniz_oxide) a lo nuestro.
            let mut e = flate2_like(&d);
            assert_eq!(inflar(&e, usize::MAX).unwrap(), d);
            // De lo nuestro a flate2.
            let z = desinflar(&d, 32);
            let mut r = Vec::new();
            ::flate2::read::ZlibDecoder::new(&z[..])
                .read_to_end(&mut r)
                .unwrap();
            assert_eq!(r, d);
            let _ = e.flush();
            e.clear();
        }
        fn flate2_like(d: &[u8]) -> Vec<u8> {
            let mut e =
                ::flate2::write::ZlibEncoder::new(Vec::new(), ::flate2::Compression::best());
            e.write_all(d).unwrap();
            e.finish().unwrap()
        }
    }

    #[test]
    fn comprime_lo_que_se_repite() {
        let texto = "una línea que se repite\n".repeat(2000).into_bytes();
        assert!(desinflar(&texto, 32).len() < texto.len() / 50);
    }

    #[test]
    fn no_revienta_con_basura() {
        assert!(inflar(b"hola", 100).is_err());
        assert!(inflar(&[0x78, 0x9C, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0], 100).is_err());
        let z = desinflar(&vec![1u8; 10_000], 32);
        assert!(inflar(&z, 100).is_err(), "pasó el tope");
        assert!(inflar(&z[..z.len() / 2], usize::MAX).is_err(), "cortado");
        // Ruido (casi todo literales) cortado a la mitad, sin tope de salida.
        let mut s = 5u32;
        let ruido: Vec<u8> = (0..50_000)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                s as u8
            })
            .collect();
        let z = desinflar(&ruido, 4);
        assert!(
            inflar(&z[..z.len() / 2], usize::MAX).is_err(),
            "literales cortados"
        );
    }

    #[test]
    fn sumas_conocidas() {
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
        assert_eq!(crc32(&[b"123456789"]), 0xCBF4_3926);
        assert_eq!(crc32(&[b"1234", b"56789"]), 0xCBF4_3926);
    }
}

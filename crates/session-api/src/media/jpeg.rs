//! jpeg.rs — codificar la salida de los comandos de imagen en JPEG.
//!
//! Lo que el bot manda, WhatsApp lo recomprime a JPEG. Mandar PNG es pagar dos
//! veces: CPU para comprimir algo que después se tira, y una subida 6 veces
//! más grande (1668 contra 263 KB en una imagen de 1536x1024, medido con
//! `profile_image`), que en un teléfono es batería y datos.
//!
//! El codificador JPEG del crate `image` es lento —el doble que su PNG—, así
//! que con la feature `native` se usa uno propio, partido por la forma del
//! trabajo:
//!
//! - **Zig** (`native/jpeg.zig`): color, submuestreo 4:2:0 y DCT con vectores
//!   de 8 lanes; aritmética uniforme sobre cada bloque de 8x8.
//! - **C** (`native/jpeg.c`): tablas, cabeceras y Huffman; decisiones bit a
//!   bit, sin nada que vectorizar.
//!
//! Sin la feature, uno en Rust con lo mismo, sin vectores (hasta la 9.5, el
//! del crate `image`). Todos producen JPEG de base estándar.

use crate::media::imaging as image;
use image::RgbImage;

/// La calidad por defecto: la misma escala que libjpeg. 90 deja la imagen
/// visualmente igual y WhatsApp igual la recomprime después.
pub const CALIDAD: u8 = 90;

#[cfg(feature = "native")]
mod ffi {
    unsafe extern "C" {
        pub fn winsi_jpeg_tables(calidad: i32, qy: *mut u8, qc: *mut u8);
        pub fn winsi_jpeg_scratch_len(w: u32) -> usize;
        #[cfg(winsi_v3)]
        pub fn winsi_jpeg_scratch_len_v3(w: u32) -> usize;
        pub fn winsi_jpeg_coefs(
            rgb: *const u8,
            w: u32,
            h: u32,
            qy: *const u8,
            qc: *const u8,
            out: *mut i16,
            scratch: *mut f32,
            my0: u32,
            my1: u32,
            canales: u32,
        );
        #[cfg(winsi_v3)]
        pub fn winsi_jpeg_coefs_v3(
            rgb: *const u8,
            w: u32,
            h: u32,
            qy: *const u8,
            qc: *const u8,
            out: *mut i16,
            scratch: *mut f32,
            my0: u32,
            my1: u32,
            canales: u32,
        );
        pub fn winsi_jpeg_init();
        pub fn winsi_jpeg_cabecera(
            w: u32,
            h: u32,
            qy: *const u8,
            qc: *const u8,
            reinicio: u32,
            out: *mut u8,
            cap: usize,
        ) -> usize;
        pub fn winsi_jpeg_franja(
            coefs: *const i16,
            m0: u32,
            m1: u32,
            out: *mut u8,
            cap: usize,
        ) -> usize;
        /// Lo mismo, coeficiente por coeficiente: la referencia de los tests.
        #[cfg(test)]
        pub fn winsi_jpeg_franja_ref(
            coefs: *const i16,
            m0: u32,
            m1: u32,
            out: *mut u8,
            cap: usize,
        ) -> usize;
    }
}

/// Las tablas de Huffman, una vez por proceso y antes de cualquier franja (ver
/// winsi_jpeg_init en native/jpeg.c).
#[cfg(feature = "native")]
fn iniciar() {
    static UNA: std::sync::Once = std::sync::Once::new();
    // SAFETY: arma tablas estáticas; Once garantiza que corre una sola vez y
    // que termina antes de que cualquier otro hilo pase de acá.
    UNA.call_once(|| unsafe { ffi::winsi_jpeg_init() });
}

/// Los bytes de un tramo de MCU [m0, m1), reintentando con más espacio si el
/// primero no alcanza (ruido puro a calidad 100 puede pasar del tamaño crudo).
#[cfg(feature = "native")]
fn franja(coefs: &[i16], m0: u32, m1: u32, cap_inicial: usize) -> Option<Vec<u8>> {
    let mut cap = cap_inicial;
    for _ in 0..3 {
        let mut out = vec![0u8; cap];
        // SAFETY: `coefs` tiene 6·64 por MCU y m1 no pasa del total; `out`
        // mide `cap` y el escritor no pasa de ahí (devuelve 0 si no alcanza).
        let n = unsafe { ffi::winsi_jpeg_franja(coefs.as_ptr(), m0, m1, out.as_mut_ptr(), cap) };
        if n > 0 {
            out.truncate(n);
            return Some(out);
        }
        cap *= 2;
    }
    None
}

/// Los datos comprimidos de la imagen entera, en tramos de filas de MCU
/// codificados en paralelo y unidos con marcadores RSTn. Devuelve el intervalo
/// de reinicio que hay que anotar en la cabecera (0: un solo tramo) y los bytes.
#[cfg(feature = "native")]
fn entropia(coefs: &[i16], w: u32, h: u32, hilos: usize) -> Option<(u32, Vec<u8>)> {
    let (cols, filas) = (w.div_ceil(16), h.div_ceil(16));
    let n = (hilos as u32).min(filas).max(1);
    // Filas de MCU por tramo. El intervalo de reinicio va en 16 bits.
    let mut k = filas.div_ceil(n);
    if k * cols > 65_535 {
        k = (65_535 / cols).max(1);
    }
    let tramos = filas.div_ceil(k);
    let cap = |filas_tramo: u32| (filas_tramo as usize * 16 * w as usize * 3) / 2 + 1024;
    if tramos <= 1 {
        return franja(coefs, 0, cols * filas, cap(filas)).map(|d| (0, d));
    }
    let partes: Vec<Option<Vec<u8>>> = std::thread::scope(|s| {
        let hilos: Vec<_> = (0..tramos)
            .map(|t| {
                let (f0, f1) = (t * k, ((t + 1) * k).min(filas));
                s.spawn(move || franja(coefs, f0 * cols, f1 * cols, cap(f1 - f0)))
            })
            .collect();
        hilos
            .into_iter()
            .map(|h| h.join().unwrap_or(None))
            .collect()
    });
    let mut datos = Vec::with_capacity(
        partes.iter().flatten().map(Vec::len).sum::<usize>() + 2 * tramos as usize,
    );
    for (i, p) in partes.into_iter().enumerate() {
        if i > 0 {
            // RST0..RST7, en rueda: entre un tramo y el siguiente.
            datos.extend_from_slice(&[0xFF, 0xD0 + ((i - 1) % 8) as u8]);
        }
        datos.extend_from_slice(&p?);
    }
    Some((k * cols, datos))
}

/// JPEG con el códec propio en C y Zig.
#[cfg(feature = "native")]
pub fn codificar_nativo(img: &RgbImage, calidad: u8) -> Vec<u8> {
    codificar_nativo_con(img, calidad, tramos_huffman(img.width(), img.height()))
}

/// En cuántos tramos va el Huffman: ~1,3 ns por píxel en un hilo, y un tramo
/// por hilo que valga la pena crear (ver `anime4k::hilos_para`). La miniatura
/// de 32 px de cada foto que sale era un JPEG de 3 filas de bloques en 12
/// hilos.
#[cfg(feature = "native")]
fn tramos_huffman(w: u32, h: u32) -> usize {
    crate::media::anime4k::hilos_para(u64::from(w) * u64::from(h) * 13 / 10) as usize
}

/// Como [`codificar_nativo`], con el Huffman repartido en `hilos` tramos.
#[cfg(feature = "native")]
pub fn codificar_nativo_con(img: &RgbImage, calidad: u8, hilos: usize) -> Vec<u8> {
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 || w > 65_535 || h > 65_535 {
        // JPEG guarda las dimensiones en 16 bits; lo raro va por el otro.
        return codificar_image(img, calidad);
    }
    coefs_y_armar(img.as_raw(), 3, w, h, calidad, hilos)
        .unwrap_or_else(|| codificar_image(img, calidad))
}

/// Un JPEG de una imagen RGBA, ignorando el alfa, sin copiarla antes a RGB.
///
/// Es lo que hace el #upscale: Anime4K trabaja en RGBA (usa el alfa de
/// borrador) y antes la imagen se pasaba entera a RGB —8 ms y 19 MB más sobre
/// 3072x2048— solo para que el codificador la leyera. El kernel de color lee
/// de a 4 bytes y salta el alfa; el resultado es el mismo bit a bit.
pub fn codificar_rgba(img: &image::RgbaImage, calidad: u8) -> Vec<u8> {
    #[cfg(feature = "native")]
    {
        let (w, h) = (img.width(), img.height());
        if std::env::var("WINSI_JPEG").as_deref() != Ok("image")
            && w > 0
            && h > 0
            && w <= 65_535
            && h <= 65_535
        {
            if let Some(jpg) = coefs_y_armar(img.as_raw(), 4, w, h, calidad, tramos_huffman(w, h)) {
                return jpg;
            }
        }
    }
    codificar(&crate::media::anime4k::sin_alfa(img), calidad)
}

/// Color, DCT y Huffman de `px` (`canales` bytes por píxel). None si el
/// escritor se quedó sin lugar, cosa que no debería pasar.
#[cfg(feature = "native")]
fn coefs_y_armar(
    px: &[u8],
    canales: u32,
    w: u32,
    h: u32,
    calidad: u8,
    hilos: usize,
) -> Option<Vec<u8>> {
    let (coefs, qy, qc) = calcular_coefs(px, canales, w, h, calidad);
    armar(&coefs, w, h, &qy, &qc, hilos)
}

/// Cuánto tarda cada mitad del códec, en ms: (color y DCT en Zig, Huffman y
/// armado en C). El mismo código que [`codificar_rgba`], partido para medir
/// (ver `examples/profile_stages.rs`).
#[cfg(feature = "native")]
#[doc(hidden)]
pub fn medir_etapas(img: &image::RgbaImage, calidad: u8, hilos: usize) -> (f64, f64) {
    let (w, h) = img.dimensions();
    let t0 = std::time::Instant::now();
    let (coefs, qy, qc) = calcular_coefs(img.as_raw(), 4, w, h, calidad);
    let t1 = std::time::Instant::now();
    std::hint::black_box(armar(&coefs, w, h, &qy, &qc, hilos));
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
    (ms(t1 - t0), ms(t1.elapsed()))
}

/// Color, submuestreo y DCT (Zig), en franjas de filas de MCU sobre todos los
/// núcleos. Devuelve los coeficientes y las tablas de cuantización.
#[cfg(feature = "native")]
fn calcular_coefs(
    px: &[u8],
    canales: u32,
    w: u32,
    h: u32,
    calidad: u8,
) -> (Vec<i16>, [u8; 64], [u8; 64]) {
    debug_assert_eq!(px.len(), w as usize * h as usize * canales as usize);
    let mut qy = [0u8; 64];
    let mut qc = [0u8; 64];
    let mcus = w.div_ceil(16) as usize * h.div_ceil(16) as usize;
    let mut coefs = vec![0i16; mcus * 6 * 64];
    // SAFETY: las tablas miden 64.
    unsafe { ffi::winsi_jpeg_tables(i32::from(calidad), qy.as_mut_ptr(), qc.as_mut_ptr()) };

    iniciar();
    // Color y DCT en franjas de filas de MCU sobre todos los núcleos: cada
    // MCU es independiente. El Huffman también va en franjas desde la 8.17.0,
    // con marcadores de reinicio (ver `entropia`).
    let filas_mcu = h.div_ceil(16);
    let (src, dst) = (px.as_ptr() as usize, coefs.as_mut_ptr() as usize);
    let (qyp, qcp) = (qy.as_ptr() as usize, qc.as_ptr() as usize);
    // En tandas de filas de MCU que los hilos van tomando (ver
    // anime4k::repartir): la posición de cada MCU en `coefs` es fija.
    // SAFETY (del kernel): `px` mide w·h·canales; `coefs` mide 6·64 por MCU y
    // cada tanda escribe solo los de sus filas de MCU; el `scratch` es de este
    // hilo y mide lo que pide el propio kernel.
    let largo = unsafe {
        crate::zig!(
            ffi::winsi_jpeg_scratch_len,
            ffi::winsi_jpeg_scratch_len_v3,
            w
        )
    };
    // ~2,3 ns por píxel en un hilo (color y DCT).
    crate::media::anime4k::repartir_para(
        filas_mcu,
        u64::from(w) * u64::from(h) * 23 / 10,
        || vec![0f32; largo],
        |scratch, my0, my1| unsafe {
            crate::zig!(
                ffi::winsi_jpeg_coefs,
                ffi::winsi_jpeg_coefs_v3,
                src as *const u8,
                w,
                h,
                qyp as *const u8,
                qcp as *const u8,
                dst as *mut i16,
                scratch.as_mut_ptr(),
                my0,
                my1,
                canales
            );
        },
    );
    (coefs, qy, qc)
}

/// Cabecera + datos + EOI. `hilos` = 1 da un solo tramo, sin marcadores.
#[cfg(feature = "native")]
fn armar(
    coefs: &[i16],
    w: u32,
    h: u32,
    qy: &[u8; 64],
    qc: &[u8; 64],
    hilos: usize,
) -> Option<Vec<u8>> {
    let (reinicio, datos) = entropia(coefs, w, h, hilos)?;
    let mut jpg = vec![0u8; 1024];
    // SAFETY: las tablas miden 64; `jpg` mide 1024, de sobra para la cabecera
    // (~620 bytes), y el escritor no pasa de ahí.
    let n = unsafe {
        ffi::winsi_jpeg_cabecera(
            w,
            h,
            qy.as_ptr(),
            qc.as_ptr(),
            reinicio,
            jpg.as_mut_ptr(),
            jpg.len(),
        )
    };
    if n == 0 {
        return None;
    }
    jpg.truncate(n);
    jpg.reserve_exact(datos.len() + 2);
    jpg.extend_from_slice(&datos);
    jpg.extend_from_slice(&[0xFF, 0xD9]); // EOI
    Some(jpg)
}

// ── El codificador en Rust ───────────────────────────────────────────────────
//
// Lo mismo que hacen jpeg.c y jpeg.zig —JPEG de base, 4:2:0, las tablas del
// Anexo K y la escala de calidad de libjpeg— sin vectores: lo que usa un
// binario sin la feature `native`. Hasta la 9.5 ahí estaba el del crate
// `image`.

const QL: [u8; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56,
    14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113,
    92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];
const QC: [u8; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];
const ZZ: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];
const DC_L_BITS: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
const DC_C_BITS: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
const DC_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const AC_L_BITS: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7d];
const AC_L_VALS: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07,
    0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0,
    0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28,
    0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
    0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
    0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
    0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7,
    0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5,
    0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2,
    0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];
const AC_C_BITS: [u8; 16] = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77];
const AC_C_VALS: [u8; 162] = [
    0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71,
    0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0,
    0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17, 0x18, 0x19, 0x1a, 0x26,
    0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
    0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
    0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
    0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5,
    0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3,
    0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda,
    0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];

/// La tabla de cuantización a una calidad, con la escala de libjpeg.
fn escalar(base: &[u8; 64], calidad: u8) -> [u8; 64] {
    let q = u32::from(calidad.clamp(1, 100));
    let s = if q < 50 { 5000 / q } else { 200 - 2 * q };
    base.map(|b| ((u32::from(b) * s + 50) / 100).clamp(1, 255) as u8)
}

/// (código, largo) por símbolo, de los conteos por largo y los valores.
fn huffman(bits: &[u8; 16], vals: &[u8]) -> [(u16, u8); 256] {
    let mut t = [(0u16, 0u8); 256];
    let (mut codigo, mut k) = (0u16, 0usize);
    for (l, &n) in bits.iter().enumerate() {
        for _ in 0..n {
            t[usize::from(vals[k])] = (codigo, l as u8 + 1);
            codigo += 1;
            k += 1;
        }
        codigo <<= 1;
    }
    t
}

struct Bits {
    out: Vec<u8>,
    buf: u32,
    n: u32,
}

impl Bits {
    fn poner(&mut self, v: u16, k: u8) {
        self.buf = (self.buf << k) | u32::from(v & ((1u32 << k) - 1) as u16);
        self.n += u32::from(k);
        while self.n >= 8 {
            let b = (self.buf >> (self.n - 8)) as u8;
            self.out.push(b);
            if b == 0xFF {
                self.out.push(0);
            }
            self.n -= 8;
        }
    }

    fn cerrar(&mut self) {
        if self.n > 0 {
            let k = 8 - self.n as u8;
            self.poner((1 << k) - 1, k);
        }
    }
}

/// Un número con su categoría (cuántos bits) y sus bits, como los pide JPEG.
fn categoria(v: i32) -> (u8, u16) {
    let a = v.unsigned_abs();
    let c = 32 - a.leading_zeros() as u8;
    let bits = if v < 0 { (v - 1) as u16 } else { v as u16 };
    (c, bits)
}

fn bloque(
    b: &mut Bits,
    coef: &[i32; 64],
    previo: &mut i32,
    dc: &[(u16, u8); 256],
    ac: &[(u16, u8); 256],
) {
    let d = coef[0] - *previo;
    *previo = coef[0];
    let (c, bits) = categoria(d);
    b.poner(dc[usize::from(c)].0, dc[usize::from(c)].1);
    if c > 0 {
        b.poner(bits, c);
    }
    let mut ceros = 0;
    for &z in &ZZ[1..] {
        let v = coef[z];
        if v == 0 {
            ceros += 1;
            continue;
        }
        while ceros >= 16 {
            b.poner(ac[0xF0].0, ac[0xF0].1);
            ceros -= 16;
        }
        let (c, bits) = categoria(v);
        let s = (ceros << 4) | usize::from(c);
        b.poner(ac[s].0, ac[s].1);
        b.poner(bits, c);
        ceros = 0;
    }
    if ceros > 0 {
        b.poner(ac[0].0, ac[0].1);
    }
}

/// La DCT de un bloque de 8×8 (centrado en 0), cuantizada.
fn dct(m: &[f32; 64], q: &[u8; 64], cos: &[[f32; 8]; 8]) -> [i32; 64] {
    let mut tmp = [0f32; 64];
    for y in 0..8 {
        for u in 0..8 {
            tmp[y * 8 + u] = (0..8).map(|x| m[y * 8 + x] * cos[u][x]).sum();
        }
    }
    let mut out = [0i32; 64];
    for v in 0..8 {
        for u in 0..8 {
            let s: f32 = (0..8).map(|y| tmp[y * 8 + u] * cos[v][y]).sum();
            let cu = if u == 0 {
                std::f32::consts::FRAC_1_SQRT_2
            } else {
                1.0
            };
            let cv = if v == 0 {
                std::f32::consts::FRAC_1_SQRT_2
            } else {
                1.0
            };
            out[v * 8 + u] = (0.25 * cu * cv * s / f32::from(q[v * 8 + u])).round() as i32;
        }
    }
    out
}

/// JPEG de base en Rust: `px` con `canales` (3 o 4, el alfa se ignora).
pub fn codificar_rust(px: &[u8], canales: usize, w: u32, h: u32, calidad: u8) -> Vec<u8> {
    let (ql, qc) = (escalar(&QL, calidad), escalar(&QC, calidad));
    let mut cos = [[0f32; 8]; 8];
    for (u, fila) in cos.iter_mut().enumerate() {
        for (x, c) in fila.iter_mut().enumerate() {
            *c = (((2 * x + 1) * u) as f32 * std::f32::consts::PI / 16.0).cos();
        }
    }
    let (dcl, dcc) = (huffman(&DC_L_BITS, &DC_VALS), huffman(&DC_C_BITS, &DC_VALS));
    let (acl, acc) = (
        huffman(&AC_L_BITS, &AC_L_VALS),
        huffman(&AC_C_BITS, &AC_C_VALS),
    );
    let (wu, hu) = (w as usize, h as usize);
    let ycc = |x: usize, y: usize| -> [f32; 3] {
        let i = (y.min(hu - 1) * wu + x.min(wu - 1)) * canales;
        let (r, g, b) = (f32::from(px[i]), f32::from(px[i + 1]), f32::from(px[i + 2]));
        [
            0.299 * r + 0.587 * g + 0.114 * b - 128.0,
            -0.168_736 * r - 0.331_264 * g + 0.5 * b,
            0.5 * r - 0.418_688 * g - 0.081_312 * b,
        ]
    };
    let mut b = Bits {
        out: Vec::with_capacity(wu * hu / 4 + 1024),
        buf: 0,
        n: 0,
    };
    let (mut py, mut pcb, mut pcr) = (0, 0, 0);
    for my in (0..hu).step_by(16) {
        for mx in (0..wu).step_by(16) {
            let mut cb = [0f32; 64];
            let mut cr = [0f32; 64];
            for k in 0..4 {
                let (bx, by) = (mx + (k % 2) * 8, my + (k / 2) * 8);
                let mut y = [0f32; 64];
                for j in 0..8 {
                    for i in 0..8 {
                        let c = ycc(bx + i, by + j);
                        y[j * 8 + i] = c[0];
                        // El croma, promediado de a 2×2.
                        let ci = ((k / 2) * 4 + j / 2) * 8 + (k % 2) * 4 + i / 2;
                        cb[ci] += c[1] / 4.0;
                        cr[ci] += c[2] / 4.0;
                    }
                }
                bloque(&mut b, &dct(&y, &ql, &cos), &mut py, &dcl, &acl);
            }
            bloque(&mut b, &dct(&cb, &qc, &cos), &mut pcb, &dcc, &acc);
            bloque(&mut b, &dct(&cr, &qc, &cos), &mut pcr, &dcc, &acc);
        }
    }
    b.cerrar();

    let mut out = Vec::with_capacity(b.out.len() + 700);
    out.extend_from_slice(&[
        0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0,
    ]);
    for (id, q) in [(0u8, &ql), (1, &qc)] {
        out.extend_from_slice(&[0xFF, 0xDB, 0, 67, id]);
        out.extend(ZZ.iter().map(|&z| q[z]));
    }
    out.extend_from_slice(&[0xFF, 0xC0, 0, 17, 8]);
    out.extend_from_slice(&(h as u16).to_be_bytes());
    out.extend_from_slice(&(w as u16).to_be_bytes());
    out.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    for (clase, bits, vals) in [
        (0x00u8, &DC_L_BITS, &DC_VALS[..]),
        (0x10, &AC_L_BITS, &AC_L_VALS[..]),
        (0x01, &DC_C_BITS, &DC_VALS[..]),
        (0x11, &AC_C_BITS, &AC_C_VALS[..]),
    ] {
        let largo = 3 + 16 + vals.len();
        out.extend_from_slice(&[0xFF, 0xC4]);
        out.extend_from_slice(&(largo as u16).to_be_bytes());
        out.push(clase);
        out.extend_from_slice(bits);
        out.extend_from_slice(vals);
    }
    out.extend_from_slice(&[0xFF, 0xDA, 0, 12, 3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]);
    out.extend_from_slice(&b.out);
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

/// JPEG con el codificador en Rust (sin la feature `native`, o para lo que el
/// propio en C y Zig no cubre).
pub fn codificar_image(img: &RgbImage, calidad: u8) -> Vec<u8> {
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 || w > 65_535 || h > 65_535 {
        return Vec::new();
    }
    codificar_rust(img.as_raw(), 3, w, h, calidad)
}

/// JPEG con el mejor codificador disponible.
pub fn codificar(img: &RgbImage, calidad: u8) -> Vec<u8> {
    #[cfg(feature = "native")]
    {
        if std::env::var("WINSI_JPEG").as_deref() != Ok("image") {
            return codificar_nativo(img, calidad);
        }
    }
    codificar_image(img, calidad)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// El Huffman salta de un coeficiente no-cero al siguiente con una máscara
    /// armada con SIMD (jpeg.c, `bloque`): tiene que dar el mismo flujo, byte a
    /// byte, que la referencia coeficiente por coeficiente. Con lo que lo pone
    /// a prueba: casi todo cero, rachas de más de 16 ceros, el último distinto
    /// de cero, negativos y valores grandes.
    #[cfg(feature = "native")]
    #[test]
    fn el_huffman_con_mascara_da_los_mismos_bytes() {
        iniciar();
        let mut s = 0x9E37_79B9_7F4A_7C15u64;
        let mut azar = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        for ronda in 0..40 {
            let mcus = 1 + (azar() % 300) as usize;
            let mut coefs = vec![0i16; mcus * 6 * 64];
            for (i, c) in coefs.iter_mut().enumerate() {
                let r = azar();
                // Más denso en algunas rondas, casi vacío en otras.
                let densidad = 2 + ronda % 9;
                *c = if i % 64 == 0 || r % densidad as u64 == 0 {
                    let v = (r >> 8) % 2048;
                    let v = if (r >> 20) % 7 == 0 { v } else { v % 40 };
                    if (r >> 30) % 2 == 0 {
                        v as i16
                    } else {
                        -(v as i16)
                    }
                } else {
                    0
                };
            }
            // Bloques extremos: solo el último AC, todo cero, todo lleno.
            coefs[63] = 5;
            coefs[64..128].fill(0);
            for (k, c) in coefs[128..192].iter_mut().enumerate() {
                *c = (k as i16 % 7) - 3 + if k % 3 == 0 { 1 } else { 0 };
            }
            let cap = mcus * 6 * 64 * 4 + 1024;
            let (mut a, mut b) = (vec![0u8; cap], vec![0u8; cap]);
            // SAFETY: `coefs` tiene 6·64 por MCU y m1 = mcus; `a` y `b` miden
            // `cap`, de sobra, y el escritor no pasa de ahí.
            let (na, nb) = unsafe {
                (
                    ffi::winsi_jpeg_franja(coefs.as_ptr(), 0, mcus as u32, a.as_mut_ptr(), cap),
                    ffi::winsi_jpeg_franja_ref(coefs.as_ptr(), 0, mcus as u32, b.as_mut_ptr(), cap),
                )
            };
            assert!(na > 0 && nb > 0);
            assert_eq!(a[..na], b[..nb], "ronda {ronda}: los flujos difieren");
        }
    }

    #[cfg(feature = "native")]
    #[test]
    fn desde_rgba_sale_el_mismo_jpeg_que_desde_rgb() {
        // Anchos que no son múltiplo de 8 ni de 16, para pasar por la cola y
        // el relleno del kernel de color.
        for &(w, h) in &[(1, 1), (7, 3), (16, 16), (37, 21), (130, 70), (301, 155)] {
            let rgb = imagen(w, h);
            // El alfa con basura a propósito: el JPEG no tiene que mirarlo.
            let rgba = image::RgbaImage::from_fn(w, h, |x, y| {
                let p = rgb.get_pixel(x, y);
                image::Rgba([p[0], p[1], p[2], (x * 7 + y * 13) as u8])
            });
            assert_eq!(
                codificar_rgba(&rgba, CALIDAD),
                codificar(&rgb, CALIDAD),
                "{w}x{h}"
            );
        }
    }

    /// Una imagen con de todo: degradados suaves, un borde duro y ruido.
    fn imagen(w: u32, h: u32) -> RgbImage {
        let mut s: u32 = 0x1234_5678;
        RgbImage::from_fn(w, h, |x, y| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            let ruido = (s & 15) as u8;
            if x > w / 2 && y > h / 3 {
                image::Rgb([200, 30u8.wrapping_add(ruido), 40])
            } else {
                image::Rgb([
                    (x * 255 / w.max(1)) as u8,
                    (y * 255 / h.max(1)) as u8,
                    128 + ruido,
                ])
            }
        })
    }

    /// PSNR en dB entre dos imágenes del mismo tamaño: la medida estándar de
    /// cuánto se parece una compresión al original. Arriba de 30 dB es
    /// "visualmente bueno"; los JPEG de calidad 90 suelen dar 35-45.
    fn psnr(a: &RgbImage, b: &RgbImage) -> f64 {
        let mse: f64 = a
            .as_raw()
            .iter()
            .zip(b.as_raw())
            .map(|(&x, &y)| (f64::from(x) - f64::from(y)).powi(2))
            .sum::<f64>()
            / a.as_raw().len() as f64;
        if mse == 0.0 {
            return f64::INFINITY;
        }
        10.0 * (255.0f64 * 255.0 / mse).log10()
    }

    fn decodificar(jpeg: &[u8]) -> RgbImage {
        image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)
            .expect("el JPEG tiene que poder decodificarse")
            .to_rgb8()
    }

    #[test]
    fn el_del_crate_image_sirve_de_referencia() {
        let img = imagen(64, 48);
        let dec = decodificar(&codificar_image(&img, 90));
        assert!(psnr(&img, &dec) > 30.0);
    }

    /// PSNR de la luma sola: lo único comparable con el crate `image`, que
    /// no submuestrea el color (4:4:4 —su doc dice 4:2:2, el código pone 1x1
    /// en los tres componentes—) mientras que este usa 4:2:0, como libjpeg por
    /// defecto y como WhatsApp al recomprimir.
    #[cfg(feature = "native")]
    fn psnr_luma(a: &RgbImage, b: &RgbImage) -> f64 {
        // Con los pesos BT.601, los de JPEG. `to_luma8()` usa BT.709, y con
        // pesos distintos el error del color submuestreado se cuela en la luma
        // calculada: se estaría comparando color, no luma.
        let l = |i: &RgbImage| -> Vec<f64> {
            i.pixels()
                .map(|p| {
                    0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2])
                })
                .collect()
        };
        let (la, lb) = (l(a), l(b));
        let mse: f64 = la
            .iter()
            .zip(&lb)
            .map(|(&x, &y)| (x - y).powi(2))
            .sum::<f64>()
            / la.len() as f64;
        if mse == 0.0 {
            return f64::INFINITY;
        }
        10.0 * (255.0f64 * 255.0 / mse).log10()
    }

    #[cfg(feature = "native")]
    #[test]
    fn el_nativo_produce_un_jpeg_valido_y_fiel() {
        // Tamaños que no son múltiplos de 16: el relleno de bordes, las MCU
        // incompletas y el caso de un solo píxel.
        for &(w, h) in &[
            (1, 1),
            (7, 5),
            (16, 16),
            (17, 9),
            (33, 65),
            (200, 131),
            (640, 480),
        ] {
            let img = imagen(w, h);
            let jpg = codificar_nativo(&img, 90);
            assert_eq!(&jpg[..2], &[0xFF, 0xD8], "{w}x{h}: falta SOI");
            assert_eq!(&jpg[jpg.len() - 2..], &[0xFF, 0xD9], "{w}x{h}: falta EOI");
            let dec = decodificar(&jpg);
            assert_eq!((dec.width(), dec.height()), (w, h), "{w}x{h}: dimensiones");
            // La luma, igual de fiel que la del crate `image` (medido: entre
            // -0,1 y +0,3 dB en todos estos tamaños).
            let p = psnr_luma(&img, &dec);
            let p_ref = psnr_luma(&img, &decodificar(&codificar_image(&img, 90)));
            assert!(
                p.is_infinite() || p > p_ref - 0.5,
                "{w}x{h}: luma {p:.1} dB contra {p_ref:.1} del crate image"
            );
            // Y la imagen entera, buena en tamaños de verdad.
            if w * h >= 200 * 131 {
                let total = psnr(&img, &dec);
                assert!(total > 33.0, "{w}x{h}: PSNR {total:.1} dB");
            }
        }
    }

    #[cfg(feature = "native")]
    #[test]
    fn los_tramos_en_paralelo_dan_exactamente_los_mismos_pixeles() {
        // Los marcadores de reinicio cambian cómo se empaquetan los bits, no
        // la imagen: decodificada, tiene que dar lo mismo que en un solo tramo.
        for &(w, h) in &[
            (16, 16),
            (17, 33),
            (200, 131),
            (640, 480),
            (1000, 70),
            (33, 1000),
        ] {
            let img = imagen(w, h);
            let uno = codificar_nativo_con(&img, 90, 1);
            assert!(
                !uno.windows(2).any(|v| v == [0xFF, 0xDD]),
                "{w}x{h}: un tramo no lleva DRI"
            );
            let ref_px = decodificar(&uno);
            for hilos in [2, 3, 8, 13] {
                let jpg = codificar_nativo_con(&img, 90, hilos);
                assert_eq!(decodificar(&jpg), ref_px, "{w}x{h} con {hilos} tramos");
                assert_eq!(&jpg[jpg.len() - 2..], &[0xFF, 0xD9], "{w}x{h}: falta EOI");
                // Lo que cuestan los marcadores: unos pocos bytes por tramo.
                assert!(
                    jpg.len() <= uno.len() + 64 * hilos,
                    "{w}x{h}: {} contra {}",
                    jpg.len(),
                    uno.len()
                );
            }
        }
    }

    #[cfg(feature = "native")]
    #[test]
    fn el_reinicio_cabe_en_16_bits_con_imagenes_anchas() {
        // 4096 MCU por fila: el tramo no puede pasar de 65535 MCU.
        let img = imagen(65_535, 20);
        let jpg = codificar_nativo_con(&img, 50, 8);
        assert_eq!(decodificar(&jpg).dimensions(), (65_535, 20));
    }

    #[cfg(feature = "native")]
    #[test]
    fn la_calidad_cambia_el_tamano_en_el_sentido_correcto() {
        let img = imagen(320, 240);
        let bajo = codificar_nativo(&img, 30).len();
        let alto = codificar_nativo(&img, 95).len();
        assert!(bajo < alto, "calidad 30 dio {bajo} bytes y 95 dio {alto}");
        let p30 = psnr(&img, &decodificar(&codificar_nativo(&img, 30)));
        let p95 = psnr(&img, &decodificar(&codificar_nativo(&img, 95)));
        assert!(p30 < p95);
    }

    #[cfg(feature = "native")]
    #[test]
    fn el_ruido_puro_a_calidad_100_no_rompe_el_tamano_del_bufer() {
        let mut s: u32 = 7;
        let img = RgbImage::from_fn(97, 61, |_, _| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            image::Rgb([s as u8, (s >> 8) as u8, (s >> 16) as u8])
        });
        let dec = decodificar(&codificar_nativo(&img, 100));
        assert_eq!((dec.width(), dec.height()), (97, 61));
    }
}

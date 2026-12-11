// SPDX-License-Identifier: GPL-3.0-or-later
//! Imágenes en memoria y lo que se hace con ellas, sin el crate `image`.
//!
//! Hasta la 9.5 era `image` con 15 crates propios (png, gif, flate2,
//! miniz_oxide, fdeflate, crc32fast, moxcms…). Lo que se usaba:
//!
//! - Los tipos: `RgbaImage`, `RgbImage`, `GrayImage`, `DynamicImage`, y los
//!   píxeles `Rgba`, `Rgb`, `Luma`. Mismos nombres y métodos, así que quien los
//!   usa solo cambió el `use` (`use crate::media::imaging as image`).
//! - Leer PNG (png.rs), JPEG (jpeg_decode.rs), GIF (gif.rs) y WebP (libwebp), y
//!   escribir PNG.
//! - `imageops::resize` con Triangle, CatmullRom y Lanczos3, **con las mismas
//!   cuentas en el mismo orden que el crate**: da lo mismo bit a bit (un test
//!   lo compara contra `image`, que quedó solo para los tests), y así el
//!   redimensionado de Zig (native/resize.zig), que se escribió para dar lo
//!   mismo que el crate, sigue dando lo mismo.
//! - Recortar, superponer y reemplazar.

use std::marker::PhantomData;
use std::ops::{Deref, DerefMut, Index, IndexMut};

// ── Píxeles ──────────────────────────────────────────────────────────────────

/// Un píxel: N canales de 8 bits, del mismo tamaño que `[u8; N]`.
pub trait Pixel: Copy + Clone + 'static {
    const CANALES: usize;
    fn de(s: &[u8]) -> &Self;
    fn de_mut(s: &mut [u8]) -> &mut Self;
    fn canales(&self) -> &[u8];
}

macro_rules! pixel {
    ($nombre:ident, $n:literal) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
        #[repr(transparent)]
        pub struct $nombre<T = u8>(pub [T; $n]);

        impl Pixel for $nombre<u8> {
            const CANALES: usize = $n;
            fn de(s: &[u8]) -> &Self {
                let a: &[u8; $n] = s[..$n].try_into().expect("píxel");
                // SAFETY: repr(transparent) sobre [u8; N].
                unsafe { &*(a as *const [u8; $n] as *const Self) }
            }
            fn de_mut(s: &mut [u8]) -> &mut Self {
                let a: &mut [u8; $n] = (&mut s[..$n]).try_into().expect("píxel");
                // SAFETY: repr(transparent) sobre [u8; N].
                unsafe { &mut *(a as *mut [u8; $n] as *mut Self) }
            }
            fn canales(&self) -> &[u8] {
                &self.0
            }
        }

        impl<T> Index<usize> for $nombre<T> {
            type Output = T;
            fn index(&self, i: usize) -> &T {
                &self.0[i]
            }
        }

        impl<T> IndexMut<usize> for $nombre<T> {
            fn index_mut(&mut self, i: usize) -> &mut T {
                &mut self.0[i]
            }
        }
    };
}

pixel!(Rgba, 4);
pixel!(Rgb, 3);
pixel!(Luma, 1);

// ── Imágenes ─────────────────────────────────────────────────────────────────

/// Una imagen de píxeles `P`, fila por fila, sin relleno.
#[derive(Clone, PartialEq, Eq)]
pub struct ImageBuffer<P: Pixel> {
    ancho: u32,
    alto: u32,
    datos: Vec<u8>,
    _p: PhantomData<P>,
}

pub type RgbaImage = ImageBuffer<Rgba<u8>>;
pub type RgbImage = ImageBuffer<Rgb<u8>>;
pub type GrayImage = ImageBuffer<Luma<u8>>;

impl<P: Pixel> std::fmt::Debug for ImageBuffer<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "ImageBuffer({}x{}, {} canales)",
            self.ancho,
            self.alto,
            P::CANALES
        )
    }
}

impl<P: Pixel> ImageBuffer<P> {
    pub fn new(ancho: u32, alto: u32) -> Self {
        let n = ancho as usize * alto as usize * P::CANALES;
        Self {
            ancho,
            alto,
            datos: vec![0; n],
            _p: PhantomData,
        }
    }

    /// `None` si `datos` no tiene el largo justo.
    pub fn from_raw(ancho: u32, alto: u32, datos: Vec<u8>) -> Option<Self> {
        (datos.len() == ancho as usize * alto as usize * P::CANALES).then_some(Self {
            ancho,
            alto,
            datos,
            _p: PhantomData,
        })
    }

    pub fn from_pixel(ancho: u32, alto: u32, p: P) -> Self {
        let mut img = Self::new(ancho, alto);
        for c in img.datos.chunks_exact_mut(P::CANALES) {
            c.copy_from_slice(p.canales());
        }
        img
    }

    pub fn from_fn(ancho: u32, alto: u32, mut f: impl FnMut(u32, u32) -> P) -> Self {
        let mut img = Self::new(ancho, alto);
        for y in 0..alto {
            for x in 0..ancho {
                let p = f(x, y);
                img.put_pixel(x, y, p);
            }
        }
        img
    }

    pub fn width(&self) -> u32 {
        self.ancho
    }

    pub fn height(&self) -> u32 {
        self.alto
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.ancho, self.alto)
    }

    fn i(&self, x: u32, y: u32) -> usize {
        assert!(
            x < self.ancho && y < self.alto,
            "píxel ({x}, {y}) fuera de {}x{}",
            self.ancho,
            self.alto
        );
        (y as usize * self.ancho as usize + x as usize) * P::CANALES
    }

    pub fn get_pixel(&self, x: u32, y: u32) -> &P {
        let i = self.i(x, y);
        P::de(&self.datos[i..])
    }

    pub fn get_pixel_mut(&mut self, x: u32, y: u32) -> &mut P {
        let i = self.i(x, y);
        P::de_mut(&mut self.datos[i..])
    }

    pub fn put_pixel(&mut self, x: u32, y: u32, p: P) {
        *self.get_pixel_mut(x, y) = p;
    }

    pub fn pixels(&self) -> impl ExactSizeIterator<Item = &P> + '_ {
        self.datos.chunks_exact(P::CANALES).map(P::de)
    }

    pub fn pixels_mut(&mut self) -> impl ExactSizeIterator<Item = &mut P> + '_ {
        self.datos.chunks_exact_mut(P::CANALES).map(P::de_mut)
    }

    pub fn enumerate_pixels(&self) -> impl Iterator<Item = (u32, u32, &P)> + '_ {
        let w = self.ancho.max(1);
        self.pixels()
            .enumerate()
            .map(move |(i, p)| (i as u32 % w, i as u32 / w, p))
    }

    pub fn enumerate_pixels_mut(&mut self) -> impl Iterator<Item = (u32, u32, &mut P)> + '_ {
        let w = self.ancho.max(1);
        self.pixels_mut()
            .enumerate()
            .map(move |(i, p)| (i as u32 % w, i as u32 / w, p))
    }

    pub fn as_raw(&self) -> &Vec<u8> {
        &self.datos
    }

    pub fn into_raw(self) -> Vec<u8> {
        self.datos
    }

    /// En PNG.
    pub fn write_to<W: std::io::Write>(
        &self,
        w: &mut W,
        formato: ImageFormat,
    ) -> Result<(), ImageError> {
        if formato != ImageFormat::Png {
            return Err(ImageError(format!("solo se escribe PNG, no {formato:?}")));
        }
        let png = crate::media::png::codificar(
            self.as_raw(),
            self.ancho,
            self.alto,
            P::CANALES as u8,
            crate::media::png::Compresion::Normal,
        )
        .map_err(ImageError)?;
        w.write_all(&png).map_err(|e| ImageError(e.to_string()))
    }

    /// A un archivo PNG.
    pub fn save(&self, ruta: impl AsRef<std::path::Path>) -> Result<(), ImageError> {
        let mut v = Vec::new();
        self.write_to(&mut v, ImageFormat::Png)?;
        std::fs::write(ruta, v).map_err(|e| ImageError(e.to_string()))
    }
}

impl<P: Pixel> Deref for ImageBuffer<P> {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.datos
    }
}

impl<P: Pixel> DerefMut for ImageBuffer<P> {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.datos
    }
}

impl<P: Pixel> AsMut<[u8]> for ImageBuffer<P> {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.datos
    }
}

// ── Conversiones ─────────────────────────────────────────────────────────────

/// Una imagen leída, en el formato que tenía.
#[derive(Clone, Debug, PartialEq)]
pub enum DynamicImage {
    ImageLuma8(GrayImage),
    ImageRgb8(RgbImage),
    ImageRgba8(RgbaImage),
}

/// Los canales de una imagen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorType {
    L8,
    Rgb8,
    Rgba8,
}

impl ColorType {
    pub fn has_alpha(self) -> bool {
        self == ColorType::Rgba8
    }
}

impl DynamicImage {
    pub fn dimensions(&self) -> (u32, u32) {
        match self {
            DynamicImage::ImageLuma8(i) => i.dimensions(),
            DynamicImage::ImageRgb8(i) => i.dimensions(),
            DynamicImage::ImageRgba8(i) => i.dimensions(),
        }
    }

    pub fn width(&self) -> u32 {
        self.dimensions().0
    }

    pub fn height(&self) -> u32 {
        self.dimensions().1
    }

    pub fn color(&self) -> ColorType {
        match self {
            DynamicImage::ImageLuma8(_) => ColorType::L8,
            DynamicImage::ImageRgb8(_) => ColorType::Rgb8,
            DynamicImage::ImageRgba8(_) => ColorType::Rgba8,
        }
    }

    pub fn to_rgba8(&self) -> RgbaImage {
        self.clone().into_rgba8()
    }

    /// En PNG, con sus canales.
    pub fn write_to<W: std::io::Write>(
        &self,
        w: &mut W,
        formato: ImageFormat,
    ) -> Result<(), ImageError> {
        match self {
            DynamicImage::ImageLuma8(i) => i.write_to(w, formato),
            DynamicImage::ImageRgb8(i) => i.write_to(w, formato),
            DynamicImage::ImageRgba8(i) => i.write_to(w, formato),
        }
    }

    pub fn to_rgb8(&self) -> RgbImage {
        self.clone().into_rgb8()
    }

    pub fn into_rgba8(self) -> RgbaImage {
        let (w, h) = self.dimensions();
        let v: Vec<u8> = match self {
            DynamicImage::ImageRgba8(i) => return i,
            DynamicImage::ImageRgb8(i) => i
                .as_raw()
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
            DynamicImage::ImageLuma8(i) => {
                i.as_raw().iter().flat_map(|&l| [l, l, l, 255]).collect()
            }
        };
        RgbaImage::from_raw(w, h, v).expect("tamaño")
    }

    pub fn into_rgb8(self) -> RgbImage {
        let (w, h) = self.dimensions();
        let v: Vec<u8> = match self {
            DynamicImage::ImageRgb8(i) => return i,
            // Como el crate: el alfa se descarta, sin componer sobre nada.
            DynamicImage::ImageRgba8(i) => i
                .as_raw()
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect(),
            DynamicImage::ImageLuma8(i) => i.as_raw().iter().flat_map(|&l| [l, l, l]).collect(),
        };
        RgbImage::from_raw(w, h, v).expect("tamaño")
    }
}

// ── Leer ─────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Gif,
    WebP,
}

/// Un error al leer o escribir una imagen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageError(pub String);

impl std::fmt::Display for ImageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ImageError {}

/// El formato por los primeros bytes.
pub fn formato(b: &[u8]) -> Option<ImageFormat> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(ImageFormat::Png)
    } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(ImageFormat::Jpeg)
    } else if b.starts_with(b"GIF8") {
        Some(ImageFormat::Gif)
    } else if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some(ImageFormat::WebP)
    } else {
        None
    }
}

/// El ancho y el alto, leyendo solo la cabecera.
pub fn dimensiones(b: &[u8]) -> Option<(u32, u32)> {
    match formato(b)? {
        ImageFormat::Png => {
            let w = u32::from_be_bytes(b.get(16..20)?.try_into().ok()?);
            let h = u32::from_be_bytes(b.get(20..24)?.try_into().ok()?);
            Some((w, h))
        }
        ImageFormat::Gif => {
            let w = u16::from_le_bytes(b.get(6..8)?.try_into().ok()?);
            let h = u16::from_le_bytes(b.get(8..10)?.try_into().ok()?);
            Some((u32::from(w), u32::from(h)))
        }
        ImageFormat::Jpeg => {
            // El primer SOFn.
            let mut i = 2;
            while i + 9 < b.len() {
                if b[i] != 0xFF {
                    return None;
                }
                let m = b[i + 1];
                let largo = usize::from(u16::from_be_bytes([b[i + 2], b[i + 3]]));
                if matches!(m, 0xC0..=0xCF) && !matches!(m, 0xC4 | 0xC8 | 0xCC) {
                    let h = u16::from_be_bytes([b[i + 5], b[i + 6]]);
                    let w = u16::from_be_bytes([b[i + 7], b[i + 8]]);
                    return Some((u32::from(w), u32::from(h)));
                }
                i += 2 + largo;
            }
            None
        }
        ImageFormat::WebP => crate::media::sticker::webp_dimensiones(b),
    }
}

/// Lee una imagen (PNG, JPEG, GIF —el primer cuadro— o WebP estático) sin
/// pasar de `max_pixeles`.
pub fn cargar(b: &[u8], max_pixeles: u64) -> Result<DynamicImage, ImageError> {
    let f = formato(b).ok_or_else(|| ImageError("formato desconocido".into()))?;
    if let Some((w, h)) = dimensiones(b) {
        if u64::from(w) * u64::from(h) > max_pixeles {
            return Err(ImageError(format!("demasiado grande: {w}x{h}")));
        }
    }
    match f {
        ImageFormat::Png => crate::media::png::decodificar(b).map_err(ImageError),
        ImageFormat::Jpeg => {
            let i = crate::media::jpeg_decode::leer(b, 3, max_pixeles).map_err(ImageError)?;
            RgbImage::from_raw(i.ancho, i.alto, i.datos)
                .map(DynamicImage::ImageRgb8)
                .ok_or_else(|| ImageError("JPEG inválido".into()))
        }
        ImageFormat::Gif => crate::media::gif::primer_cuadro(b)
            .map(DynamicImage::ImageRgba8)
            .map_err(ImageError),
        ImageFormat::WebP => crate::media::sticker::decodificar(b)
            .map(DynamicImage::ImageRgba8)
            .map_err(ImageError),
    }
}

/// Lee una imagen, hasta 16 megapíxeles (lo que acepta un sticker).
pub fn load_from_memory(b: &[u8]) -> Result<DynamicImage, ImageError> {
    cargar(b, crate::media::sticker::MAX_PIXELES)
}

/// Como `load_from_memory`, pero exige el formato.
pub fn load_from_memory_with_format(b: &[u8], f: ImageFormat) -> Result<DynamicImage, ImageError> {
    if formato(b) != Some(f) {
        return Err(ImageError(format!("no es {f:?}")));
    }
    load_from_memory(b)
}

/// Lee un archivo.
pub fn open(ruta: impl AsRef<std::path::Path>) -> Result<DynamicImage, ImageError> {
    load_from_memory(&std::fs::read(ruta).map_err(|e| ImageError(e.to_string()))?)
}

// ── Operaciones ──────────────────────────────────────────────────────────────

pub mod imageops {
    use super::{ImageBuffer, Pixel};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum FilterType {
        Nearest,
        Triangle,
        CatmullRom,
        Lanczos3,
    }

    fn sinc(t: f32) -> f32 {
        let a = t * std::f32::consts::PI;
        if t == 0.0 {
            1.0
        } else {
            a.sin() / a
        }
    }

    fn nucleo(f: FilterType, x: f32) -> f32 {
        match f {
            FilterType::Nearest => 1.0,
            FilterType::Triangle => {
                if x.abs() < 1.0 {
                    1.0 - x.abs()
                } else {
                    0.0
                }
            }
            FilterType::CatmullRom => {
                // Mitchell-Netravali con b = 0, c = ½, con sus `powi`.
                let (b, c) = (0.0f32, 0.5f32);
                let a = x.abs();
                let k = if a < 1.0 {
                    (12.0 - 9.0 * b - 6.0 * c) * a.powi(3)
                        + (-18.0 + 12.0 * b + 6.0 * c) * a.powi(2)
                        + (6.0 - 2.0 * b)
                } else if a < 2.0 {
                    (-b - 6.0 * c) * a.powi(3)
                        + (6.0 * b + 30.0 * c) * a.powi(2)
                        + (-12.0 * b - 48.0 * c) * a
                        + (8.0 * b + 24.0 * c)
                } else {
                    0.0
                };
                k / 6.0
            }
            FilterType::Lanczos3 => {
                if x.abs() < 3.0 {
                    sinc(x) * sinc(x / 3.0)
                } else {
                    0.0
                }
            }
        }
    }

    fn soporte(f: FilterType) -> f32 {
        match f {
            FilterType::Nearest => 0.0,
            FilterType::Triangle => 1.0,
            FilterType::CatmullRom => 2.0,
            FilterType::Lanczos3 => 3.0,
        }
    }

    /// Los pesos de un eje: por cada coordenada de salida, la primera de
    /// entrada y sus pesos normalizados.
    fn pesos(n_in: u32, n_out: u32, f: FilterType) -> Vec<(u32, Vec<f32>)> {
        let ratio = n_in as f32 / n_out as f32;
        let sratio = if ratio < 1.0 { 1.0 } else { ratio };
        let src_support = soporte(f) * sratio;
        (0..n_out)
            .map(|o| {
                let input = (o as f32 + 0.5) * ratio;
                let left =
                    ((input - src_support).floor() as i64).clamp(0, i64::from(n_in) - 1) as u32;
                let right = ((input + src_support).ceil() as i64)
                    .clamp(i64::from(left) + 1, i64::from(n_in)) as u32;
                let input = input - 0.5;
                let mut ws: Vec<f32> = (left..right)
                    .map(|i| nucleo(f, (i as f32 - input) / sratio))
                    .collect();
                let sum: f32 = ws.iter().fold(0.0, |s, w| s + w);
                for w in ws.iter_mut() {
                    *w /= sum;
                }
                (left, ws)
            })
            .collect()
    }

    /// Redimensiona: primero las columnas (a flotantes), después las filas,
    /// como el crate `image`, con las mismas operaciones en el mismo orden.
    pub fn resize<P: Pixel>(img: &ImageBuffer<P>, w: u32, h: u32, f: FilterType) -> ImageBuffer<P> {
        let (w0, h0) = img.dimensions();
        if w0 == 0 || h0 == 0 {
            return ImageBuffer::new(w, h);
        }
        if (w, h) == (w0, h0) {
            return img.clone();
        }
        let n = P::CANALES;
        let src = img.as_raw();
        // Vertical: w0 × h, 4 flotantes por píxel (los canales que no hay, 255
        // como en el crate; no se usan).
        let pv = pesos(h0, h, f);
        let mut tmp = vec![0f32; w0 as usize * h as usize * 4];
        for (oy, (left, ws)) in pv.iter().enumerate() {
            for x in 0..w0 as usize {
                let mut t = [0f32; 4];
                for (i, w) in ws.iter().enumerate() {
                    let p = &src[((*left as usize + i) * w0 as usize + x) * n..][..n];
                    for c in 0..4 {
                        let v = if c < n { f32::from(p[c]) } else { 255.0 };
                        t[c] += v * w;
                    }
                }
                tmp[(oy * w0 as usize + x) * 4..][..4].copy_from_slice(&t);
            }
        }
        // Horizontal, con acotar y redondear al final.
        let ph = pesos(w0, w, f);
        let mut out = ImageBuffer::<P>::new(w, h);
        let dst = out.as_mut();
        for y in 0..h as usize {
            for (ox, (left, ws)) in ph.iter().enumerate() {
                let mut t = [0f32; 4];
                for (i, w) in ws.iter().enumerate() {
                    let p = &tmp[(y * w0 as usize + *left as usize + i) * 4..][..4];
                    for c in 0..4 {
                        t[c] += p[c] * w;
                    }
                }
                let d = &mut dst[(y * w as usize + ox) * n..][..n];
                for c in 0..n {
                    d[c] = t[c].clamp(0.0, 255.0).round() as u8;
                }
            }
        }
        out
    }

    /// Un recorte, para `.to_image()`.
    pub struct Recorte<P: Pixel>(ImageBuffer<P>);

    impl<P: Pixel> Recorte<P> {
        pub fn to_image(self) -> ImageBuffer<P> {
            self.0
        }
    }

    /// El rectángulo (x, y, w, h), recortado a la imagen.
    pub fn crop_imm<P: Pixel>(img: &ImageBuffer<P>, x: u32, y: u32, w: u32, h: u32) -> Recorte<P> {
        let x = x.min(img.width());
        let y = y.min(img.height());
        let w = w.min(img.width() - x);
        let h = h.min(img.height() - y);
        let n = P::CANALES;
        let mut v = Vec::with_capacity(w as usize * h as usize * n);
        for fila in y..y + h {
            let i = (fila as usize * img.width() as usize + x as usize) * n;
            v.extend_from_slice(&img.as_raw()[i..i + w as usize * n]);
        }
        Recorte(ImageBuffer::from_raw(w, h, v).expect("tamaño"))
    }

    /// Copia `arriba` sobre `abajo` en (x, y), sin mezclar; lo que sale del
    /// borde se descarta.
    pub fn replace<P: Pixel>(abajo: &mut ImageBuffer<P>, arriba: &ImageBuffer<P>, x: i64, y: i64) {
        recorrer(abajo, arriba, x, y, |d, s| d.copy_from_slice(s));
    }

    /// `arriba` sobre `abajo` en (x, y), mezclando por el alfa (RGBA sin
    /// premultiplicar), con la cuenta del crate.
    pub fn overlay<P: Pixel>(abajo: &mut ImageBuffer<P>, arriba: &ImageBuffer<P>, x: i64, y: i64) {
        recorrer(abajo, arriba, x, y, |d, s| {
            if s.len() < 4 {
                d.copy_from_slice(s);
            } else {
                mezclar(d, s);
            }
        });
    }

    /// `Rgba::blend` del crate: "fuente sobre destino" en flotantes, sin
    /// premultiplicar.
    fn mezclar(d: &mut [u8], s: &[u8]) {
        if s[3] == 0 {
            return;
        }
        if s[3] == 255 {
            d.copy_from_slice(&s[..4]);
            return;
        }
        let max = 255.0f32;
        let (bg_a, fg_a) = (f32::from(d[3]) / max, f32::from(s[3]) / max);
        let alpha_final = bg_a + fg_a - bg_a * fg_a;
        if alpha_final == 0.0 {
            return;
        }
        let c = |b: u8, f: u8| {
            let (b, f) = (f32::from(b) / max * bg_a, f32::from(f) / max * fg_a);
            let out = f + b * (1.0 - fg_a);
            out / alpha_final
        };
        let (r, g, b) = (c(d[0], s[0]), c(d[1], s[1]), c(d[2], s[2]));
        d[0] = (max * r) as u8;
        d[1] = (max * g) as u8;
        d[2] = (max * b) as u8;
        d[3] = (max * alpha_final) as u8;
    }

    fn recorrer<P: Pixel>(
        abajo: &mut ImageBuffer<P>,
        arriba: &ImageBuffer<P>,
        x: i64,
        y: i64,
        mut f: impl FnMut(&mut [u8], &[u8]),
    ) {
        let n = P::CANALES;
        let (aw, ah) = (i64::from(abajo.width()), i64::from(abajo.height()));
        let (sw, sh) = (i64::from(arriba.width()), i64::from(arriba.height()));
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + sw).min(aw);
        let y1 = (y + sh).min(ah);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let src = arriba.as_raw().clone();
        let dst = abajo.as_mut();
        for fy in y0..y1 {
            for fx in x0..x1 {
                let di = ((fy * aw + fx) as usize) * n;
                let si = (((fy - y) * sw + (fx - x)) as usize) * n;
                f(&mut dst[di..di + n], &src[si..si + n]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::imageops::FilterType;
    use super::*;

    fn azar(w: u32, h: u32, semilla: u32) -> RgbaImage {
        let mut s = semilla | 1;
        RgbaImage::from_fn(w, h, |_, _| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            Rgba(s.to_le_bytes())
        })
    }

    #[test]
    fn resize_da_lo_mismo_que_el_crate() {
        for (w, h, nw, nh) in [
            (37, 23, 80, 50),
            (200, 130, 61, 47),
            (64, 64, 64, 32),
            (5, 9, 1, 1),
        ] {
            let img = azar(w, h, w * 7 + h);
            let suyo = ::image_ref::RgbaImage::from_raw(w, h, img.as_raw().clone()).unwrap();
            for (f, g) in [
                (
                    FilterType::Triangle,
                    ::image_ref::imageops::FilterType::Triangle,
                ),
                (
                    FilterType::CatmullRom,
                    ::image_ref::imageops::FilterType::CatmullRom,
                ),
                (
                    FilterType::Lanczos3,
                    ::image_ref::imageops::FilterType::Lanczos3,
                ),
            ] {
                let a = imageops::resize(&img, nw, nh, f);
                let b = ::image_ref::imageops::resize(&suyo, nw, nh, g);
                assert!(a.as_raw() == b.as_raw(), "{f:?} {w}x{h} → {nw}x{nh}");
            }
            // También en RGB, que tiene 3 canales.
            let rgb = DynamicImage::ImageRgba8(img).to_rgb8();
            let suyo = ::image_ref::RgbImage::from_raw(w, h, rgb.as_raw().clone()).unwrap();
            let a = imageops::resize(&rgb, nw, nh, FilterType::Triangle);
            let b = ::image_ref::imageops::resize(
                &suyo,
                nw,
                nh,
                ::image_ref::imageops::FilterType::Triangle,
            );
            assert!(a.as_raw() == b.as_raw());
        }
    }

    #[test]
    fn overlay_da_lo_mismo_que_el_crate() {
        let mut a = azar(30, 20, 3);
        let b = azar(12, 9, 5);
        let mut sa = ::image_ref::RgbaImage::from_raw(30, 20, a.as_raw().clone()).unwrap();
        let sb = ::image_ref::RgbaImage::from_raw(12, 9, b.as_raw().clone()).unwrap();
        imageops::overlay(&mut a, &b, 22, -3);
        ::image_ref::imageops::overlay(&mut sa, &sb, 22, -3);
        assert!(a.as_raw() == sa.as_raw());
    }

    #[test]
    fn pixeles_y_recortes() {
        let mut img = RgbaImage::new(4, 3);
        img.put_pixel(2, 1, Rgba([1, 2, 3, 4]));
        assert_eq!(img.get_pixel(2, 1)[2], 3);
        assert_eq!(
            img.enumerate_pixels()
                .find(|(_, _, p)| p[0] == 1)
                .map(|(x, y, _)| (x, y)),
            Some((2, 1))
        );
        let r = imageops::crop_imm(&img, 1, 1, 10, 10).to_image();
        assert_eq!(r.dimensions(), (3, 2));
        assert_eq!(r.get_pixel(1, 0).0, [1, 2, 3, 4]);
        assert_eq!(
            DynamicImage::ImageRgba8(img).to_rgb8().get_pixel(2, 1).0,
            [1, 2, 3]
        );
    }
}

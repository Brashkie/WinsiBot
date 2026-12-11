//! vision.rs — los modelos de imagen: quitar el fondo y estilo anime.
//!
//! Routes: POST /vision/removebg, POST /vision/toanime, POST /vision/upscale
//!
//! Portado de python/ml/anime.py en la 8.11.0 (torch, opencv y onnxruntime:
//! 4 GB) a ONNX Runtime; desde la 9.6 los corre el motor propio de `nn`, sin
//! ninguna librería nativa, así que anda igual en Termux y en cualquier
//! procesador al que llegue Rust.
//!
//! Los modelos NO se incrustan en el binario, a diferencia de las tablas de
//! personalidad: son 8 MB y 168 MB, y quien no use estos comandos no tiene por
//! qué cargarlos. Se bajan la primera vez y quedan en disco.

use crate::http::server::{extract::State, response::Json};
use crate::media::imaging as image;
use crate::util::b64::B64;
use image::{imageops::FilterType, DynamicImage, RgbImage, RgbaImage};
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::Mutex;

use crate::media::anime4k::{
    self, A4K_FUERZA_COLOR, A4K_FUERZA_GRADIENTE, A4K_MAX_PIXELES_SALIDA, A4K_PASADAS,
};
use crate::nn::onnx::Modelo;
use crate::routes::AppState;

// ── Modelos ──────────────────────────────────────────────────────────────────

/// Lado al que isnetis espera la entrada, con relleno para que quede cuadrada.
/// El valor viene del espacio original del modelo (skytnt/anime-remove-background).
const ISNETIS_LADO: u32 = 1024;
/// AnimeGANv2 se exportó a ONNX con forma FIJA de 512x512 — el modelo original
/// en PyTorch es totalmente convolucional y aceptaba cualquier tamaño, pero el
/// export no. Se redimensiona a 512, se infiere y se vuelve al tamaño original.
const ANIMEGAN_LADO: u32 = 512;

struct Descarga {
    archivo: &'static str,
    url: &'static str,
    /// Para avisar en el log antes de empezar una descarga larga.
    mb: u32,
}

const ISNETIS: Descarga = Descarga {
    archivo: "isnetis.onnx",
    url: "https://huggingface.co/skytnt/anime-seg/resolve/main/isnetis.onnx",
    mb: 168,
};

const ANIMEGAN: Descarga = Descarga {
    archivo: "face_paint_512_v2.onnx",
    url: "https://huggingface.co/akhaliq/AnimeGANv2-ONNX/resolve/main/face_paint_512_v2_0.onnx",
    mb: 8,
};

fn dir_modelos() -> PathBuf {
    PathBuf::from(std::env::var("MODELS_DIR").unwrap_or_else(|_| "data/models".into()))
}

/// Baja el modelo si no está, y devuelve su ruta.
///
/// Se escribe a un `.tmp` y se renombra al final: una descarga cortada a la
/// mitad dejaría un ONNX truncado que después falla al cargar con un error que
/// no dice nada, y el usuario no tendría forma de saber que basta con borrarlo.
fn asegurar_modelo(m: &Descarga) -> Result<PathBuf, String> {
    let dir = dir_modelos();
    let destino = dir.join(m.archivo);
    if destino.exists() {
        return Ok(destino);
    }

    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("no se pudo crear {}: {e}", dir.display()))?;
    crate::info!(
        "descargando modelo {} ({} MB), solo la primera vez",
        m.archivo,
        m.mb
    );

    // La baja el bot, directo al .tmp y por partes (ver red::descargar): 168
    // MB no pasan por la memoria de este proceso.
    let tmp = destino.with_extension("tmp");
    let bytes =
        crate::http::net::descargar(m.url, &tmp).map_err(|e| format!("descarga fallida: {e}"))?;
    std::fs::rename(&tmp, &destino).map_err(|e| e.to_string())?;
    crate::info!("modelo {} listo ({} bytes)", m.archivo, bytes);
    Ok(destino)
}

/// Corre un modelo sobre `x` (canal, fila, columna).
///
/// De a uno por vez: son comandos esporádicos, y dos juntos duplicarían el
/// pico de memoria (660 MB en isnetis). El modelo no queda cargado: abrirlo es
/// mapear el archivo y tarda milisegundos, así que entre un uso y otro no
/// ocupa nada. Hasta la 9.5 la sesión de ONNX Runtime quedaba para siempre.
///
/// Un hilo por núcleo físico (la mitad de los lógicos): con todos, medido en
/// un i5-10400, tarda lo mismo y gasta el doble de CPU.
fn inferir(d: &Descarga, x: &[f32], lado: u32, canales: usize) -> Result<Vec<f32>, String> {
    static TURNO: Mutex<()> = Mutex::new(());
    let _turno = TURNO.lock().unwrap_or_else(|e| e.into_inner());
    let hilos = std::thread::available_parallelism().map_or(1, |n| n.get());
    let hilos = if hilos > 2 { hilos.div_ceil(2) } else { hilos };
    let m = Modelo::abrir(&dir_modelos().join(d.archivo), hilos)
        .map_err(|e| format!("modelo {}: {e}", d.archivo))?;
    let (forma, y) = m.correr(x)?;
    if forma != [canales, lado as usize, lado as usize] {
        return Err(format!("modelo {}: salida de {forma:?}", d.archivo));
    }
    Ok(y)
}

// ── Utilidades de tensores ───────────────────────────────────────────────────

/// Imagen RGB a valores en [0, 1], un canal entero después del otro.
fn a_tensor(img: &RgbImage) -> Vec<f32> {
    let n = (img.width() * img.height()) as usize;
    let mut t = vec![0f32; 3 * n];
    for (i, p) in img.pixels().enumerate() {
        for c in 0..3 {
            t[c * n + i] = f32::from(p[c]) / 255.0;
        }
    }
    t
}

fn u8_desde(v: f32) -> u8 {
    (v * 255.0).clamp(0.0, 255.0) as u8
}

// ── Quitar el fondo (isnetis) ────────────────────────────────────────────────

/// Recorte y relleno que aplica isnetis, para poder deshacerlo sobre la máscara.
struct Encuadre {
    w: u32,
    h: u32,
    off_x: u32,
    off_y: u32,
}

/// Escala la imagen para que entre en un cuadrado de `lado` conservando la
/// proporción, y la centra con relleno negro.
///
/// Es lo que hace `get_isnetis_mask` en imgutils, y la posición importa: la
/// máscara sale en coordenadas de ESTE encuadre, así que para devolverla al
/// tamaño original hay que recortar exactamente la misma región.
fn encuadrar(img: &RgbImage, lado: u32) -> (RgbImage, Encuadre) {
    let (w0, h0) = (img.width(), img.height());
    let (w, h) = if h0 > w0 {
        ((lado * w0 / h0).max(1), lado)
    } else {
        (lado, (lado * h0 / w0).max(1))
    };

    let escalada = image::imageops::resize(img, w, h, FilterType::Triangle);
    let mut lienzo = RgbImage::new(lado, lado);
    let (off_x, off_y) = ((lado - w) / 2, (lado - h) / 2);
    image::imageops::overlay(&mut lienzo, &escalada, i64::from(off_x), i64::from(off_y));

    (lienzo, Encuadre { w, h, off_x, off_y })
}

pub fn quitar_fondo(
    png_o_jpeg: &[u8],
    fondo_blanco: bool,
) -> Result<(Vec<u8>, &'static str), String> {
    let img =
        image::load_from_memory(png_o_jpeg).map_err(|e| format!("no se pudo decodificar: {e}"))?;
    let (w0, h0) = (img.width(), img.height());
    let rgb = img.to_rgb8();

    let (entrada, enc) = encuadrar(&rgb, ISNETIS_LADO);
    let tensor = a_tensor(&entrada);

    let salida = inferir(&ISNETIS, &tensor, ISNETIS_LADO, 1)?;

    // Deshacer el encuadre: recortar la región útil y volver al tamaño original.
    let mut mascara = image::GrayImage::new(enc.w, enc.h);
    for y in 0..enc.h {
        for x in 0..enc.w {
            let v = salida[((y + enc.off_y) * ISNETIS_LADO + x + enc.off_x) as usize];
            mascara.put_pixel(x, y, image::Luma([u8_desde(v)]));
        }
    }
    let mascara = image::imageops::resize(&mascara, w0, h0, FilterType::Triangle);

    // Con fondo blanco se mezcla y sale JPEG; transparente sale PNG, que es el
    // único de los dos que guarda canal alfa.
    if fondo_blanco {
        let mut out = RgbImage::new(w0, h0);
        for (x, y, p) in out.enumerate_pixels_mut() {
            let a = f32::from(mascara.get_pixel(x, y)[0]) / 255.0;
            let o = rgb.get_pixel(x, y).0;
            *p = image::Rgb([
                u8_desde(f32::from(o[0]) / 255.0 * a + (1.0 - a)),
                u8_desde(f32::from(o[1]) / 255.0 * a + (1.0 - a)),
                u8_desde(f32::from(o[2]) / 255.0 * a + (1.0 - a)),
            ]);
        }
        // El códec propio en C y Zig (jpeg.rs), 3,35x más rápido que el
        // del crate `image` que se usaba acá.
        Ok((
            crate::media::jpeg::codificar(&out, crate::media::jpeg::CALIDAD),
            "jpeg",
        ))
    } else {
        let mut out = RgbaImage::new(w0, h0);
        for (x, y, p) in out.enumerate_pixels_mut() {
            let o = rgb.get_pixel(x, y).0;
            *p = image::Rgba([o[0], o[1], o[2], mascara.get_pixel(x, y)[0]]);
        }
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(out)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .map_err(|e| e.to_string())?;
        Ok((png, "png"))
    }
}

// ── Estilo anime (AnimeGANv2) ────────────────────────────────────────────────

pub fn a_estilo_anime(png_o_jpeg: &[u8]) -> Result<Vec<u8>, String> {
    let img =
        image::load_from_memory(png_o_jpeg).map_err(|e| format!("no se pudo decodificar: {e}"))?;
    let (w0, h0) = (img.width(), img.height());

    // El export ONNX tiene forma fija, así que se deforma a 512x512 y al final
    // se vuelve a la proporción original. El modelo es de retratos y se entrenó
    // a ese tamaño, con lo cual no se pierde nada frente a la versión PyTorch.
    let entrada = image::imageops::resize(
        &img.to_rgb8(),
        ANIMEGAN_LADO,
        ANIMEGAN_LADO,
        FilterType::Lanczos3,
    );

    // El modelo espera [-1, 1], no [0, 1]: es el `* 2 - 1` del código original.
    let mut tensor = a_tensor(&entrada);
    for v in &mut tensor {
        *v = *v * 2.0 - 1.0;
    }

    let salida = inferir(&ANIMEGAN, &tensor, ANIMEGAN_LADO, 3)?;

    // Y vuelve de [-1, 1] a [0, 1]: el `out * 0.5 + 0.5` del original.
    let mut out = RgbImage::new(ANIMEGAN_LADO, ANIMEGAN_LADO);
    let n = (ANIMEGAN_LADO * ANIMEGAN_LADO) as usize;
    for (i, p) in out.pixels_mut().enumerate() {
        *p = image::Rgb(std::array::from_fn(|c| {
            u8_desde(salida[c * n + i] * 0.5 + 0.5)
        }));
    }
    let out = image::imageops::resize(&out, w0, h0, FilterType::Lanczos3);

    // JPEG y no PNG: WhatsApp recomprime a JPEG lo que se le manda (ver jpeg.rs).
    Ok(crate::media::jpeg::codificar(
        &out,
        crate::media::jpeg::CALIDAD,
    ))
}

// ── Anime4K ──────────────────────────────────────────────────────────────────
//
// Los kernels viven en `anime4k.rs`, con sus versiones en C y en Zig.

/// La imagen, el tamaño de entrada y el de salida; o por qué no se pudo.
pub type Upscale<I> = Result<(I, (u32, u32), (u32, u32)), String>;

/// Anime4K. Devuelve la imagen en crudo, sin codificar: el handler la pasa a
/// JPEG, y los tests miran píxeles exactos, que con JPEG no podrían.
pub fn upscale(png_o_jpeg: &[u8], escala: u32) -> Upscale<RgbImage> {
    // El alfa se usó de borrador todo el tiempo; sin esto la imagen saldría con
    // transparencias donde quedaron los bordes.
    upscale_rgba(png_o_jpeg, escala).map(|(img, o, r)| (anime4k::sin_alfa(&img), o, r))
}

/// El upscale, todavía en RGBA con el alfa de borrador. El handler la codifica
/// así, directo (ver jpeg::codificar_rgba), sin la copia a RGB del final.
pub fn upscale_rgba(png_o_jpeg: &[u8], escala: u32) -> Upscale<image::RgbaImage> {
    let escala = escala.clamp(2, 4);
    let img =
        image::load_from_memory(png_o_jpeg).map_err(|e| format!("no se pudo decodificar: {e}"))?;
    let (w0, h0) = (img.width(), img.height());
    // Con `checked_mul`: en release `*` da la vuelta en silencio, y un ancho
    // enorme multiplicado por la escala quedaría chico y pasaría el tope. Hoy
    // el decodificador ya rechaza esas imágenes (no reserva más de 512 MB),
    // pero esto no depende de un límite de otra librería.
    let (Some(w), Some(h)) = (w0.checked_mul(escala), h0.checked_mul(escala)) else {
        return Err(format!("la imagen es de {w0}x{h0}, demasiado grande"));
    };

    if u64::from(w) * u64::from(h) > A4K_MAX_PIXELES_SALIDA {
        return Err(format!(
            "la salida sería de {w}x{h}, demasiado grande; probá con una imagen menor o escala 2",
        ));
    }

    // CatmullRom es la bicúbica del crate `image`, que es lo que pide el
    // algoritmo (cv2.INTER_CUBIC en la referencia).
    // Con la feature `native`, en Zig: pasadas fusionadas, SIMD y todos los
    // núcleos, idéntico bit a bit al crate (ver resize.rs).
    //
    // Cada pasada empieza con la luminancia en el alfa. La de la primera la
    // deja el redimensionado al escribir la salida (resize::para_anime4k, que
    // además lee la imagen tal como salió del decodificador, sin pasarla antes
    // a RGBA); la de las siguientes, el final de la anterior.
    let mut buf = crate::media::resize::para_anime4k(&img, w, h);
    // Dos búferes que se turnan: desde la segunda pasada, cada una escribe
    // sobre la entrada de la anterior en vez de pedir otra imagen.
    let mut libre: Option<RgbaImage> = None;
    for i in 0..A4K_PASADAS {
        // La pasada entera en un recorrido cuando los kernels están en Zig.
        let mut salida = libre.take().unwrap_or_else(|| RgbaImage::new(w, h));
        anime4k::pasada_en(
            &buf,
            &mut salida,
            A4K_FUERZA_COLOR,
            A4K_FUERZA_GRADIENTE,
            i + 1 < A4K_PASADAS,
        );
        libre = Some(std::mem::replace(&mut buf, salida));
    }

    Ok((buf, (w0, h0), (w, h)))
}

// ── Handlers ─────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
pub struct ImagenRequest {
    pub image: String,
    /// Solo para removebg: "white" pega sobre blanco, cualquier otra cosa deja
    /// el fondo transparente.
    #[serde(default)]
    pub bg: Option<String>,
    /// Solo para upscale: 2 o 4.
    #[serde(default)]
    pub scale: Option<u32>,
}

fn decodificar(b64: &str) -> Result<Vec<u8>, String> {
    B64.decode(b64.as_bytes())
        .map_err(|e| format!("base64 inválido: {e}"))
}

/// POST /vision/removebg
pub fn removebg(
    State(_state): State<AppState>,
    Json(req): Json<ImagenRequest>,
) -> Json<serde_json::Value> {
    let bytes = match decodificar(&req.image) {
        Ok(b) => b,
        Err(e) => return Json(serde_json::json!({ "success": false, "error": e })),
    };
    if let Err(e) = asegurar_modelo(&ISNETIS) {
        return Json(serde_json::json!({ "success": false, "error": e }));
    }
    let blanco = req.bg.as_deref() == Some("white");

    match crate::util::background::protegido(move || quitar_fondo(&bytes, blanco)) {
        Ok(Ok((datos, fmt))) => Json(serde_json::json!({
            "success": true, "image": B64.encode(&datos), "format": fmt,
        })),
        Ok(Err(e)) => Json(serde_json::json!({ "success": false, "error": e })),
        Err(e) => Json(serde_json::json!({ "success": false, "error": e.to_string() })),
    }
}

/// POST /vision/toanime
pub fn toanime(
    State(_state): State<AppState>,
    Json(req): Json<ImagenRequest>,
) -> Json<serde_json::Value> {
    let bytes = match decodificar(&req.image) {
        Ok(b) => b,
        Err(e) => return Json(serde_json::json!({ "success": false, "error": e })),
    };
    if let Err(e) = asegurar_modelo(&ANIMEGAN) {
        return Json(serde_json::json!({ "success": false, "error": e }));
    }

    match crate::util::background::protegido(move || a_estilo_anime(&bytes)) {
        Ok(Ok(png)) => Json(serde_json::json!({
            "success": true, "image": B64.encode(&png), "format": "jpeg",
        })),
        Ok(Err(e)) => Json(serde_json::json!({ "success": false, "error": e })),
        Err(e) => Json(serde_json::json!({ "success": false, "error": e.to_string() })),
    }
}

/// POST /vision/upscale
///
/// A diferencia de los otros dos no baja ningún modelo: Anime4K es un
/// algoritmo, no una red.
pub fn upscale_handler(
    State(_state): State<AppState>,
    Json(req): Json<ImagenRequest>,
) -> Json<serde_json::Value> {
    let bytes = match decodificar(&req.image) {
        Ok(b) => b,
        Err(e) => return Json(serde_json::json!({ "success": false, "error": e })),
    };
    let escala = req.scale.unwrap_or(2);

    // JPEG y no PNG: WhatsApp recomprime a JPEG lo que se le manda, y el
    // códec propio en C y Zig es además más rápido que el PNG (ver jpeg.rs).
    let codificado = move || {
        upscale_rgba(&bytes, escala).map(|(img, o, r)| {
            (
                crate::media::jpeg::codificar_rgba(&img, crate::media::jpeg::CALIDAD),
                o,
                r,
            )
        })
    };
    match crate::util::background::protegido(codificado) {
        Ok(Ok((jpeg, orig, res))) => Json(serde_json::json!({
            "success":  true,
            "image":    B64.encode(&jpeg),
            "format":   "jpeg",
            "scale":    escala,
            "original": { "w": orig.0, "h": orig.1 },
            "result":   { "w": res.0,  "h": res.1 },
        })),
        Ok(Err(e)) => Json(serde_json::json!({ "success": false, "error": e })),
        Err(e) => Json(serde_json::json!({ "success": false, "error": e.to_string() })),
    }
}

// ── Tests ────────────────────────────────────────────────────────────────────
//
// Los modelos de verdad no se prueban aca: necesitarian bajar 168 MB. El motor
// que los corre si, operacion por operacion, en nn/. Aca va todo lo que los
// rodea —el encuadre, la conversion a tensor, los limites— y Anime4K entero,
// que es un algoritmo cerrado y deterministico.

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::anime4k::{luminancia, redondear};

    fn png_plano(w: u32, h: u32, color: [u8; 3]) -> Vec<u8> {
        let mut img = RgbImage::new(w, h);
        for p in img.pixels_mut() {
            *p = image::Rgb(color);
        }
        let mut buf = Vec::new();
        DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        buf
    }

    /// Una linea negra vertical sobre fondo claro: el caso que Anime4K esta
    /// hecho para mejorar.
    #[test]
    fn el_upscale_fusionado_da_lo_mismo_que_paso_por_paso() {
        // La luminancia de la segunda pasada sale del kernel fusionado y el
        // JPEG lee RGBA: tiene que dar lo mismo que hacerlo todo por separado.
        let fuente = png_con_linea(97, 61);
        let (img, _, _) = upscale(&fuente, 2).unwrap();

        let dec = image::load_from_memory(&fuente).unwrap();
        let mut buf = crate::media::resize::catmullrom_rgba(&dec.to_rgba8(), 194, 122);
        for _ in 0..A4K_PASADAS {
            anime4k::luminancia_en_alfa(&mut buf);
            buf = anime4k::push_color(&buf, A4K_FUERZA_COLOR);
            buf = anime4k::push_gradient(&anime4k::gradiente(&buf), A4K_FUERZA_GRADIENTE);
        }
        assert_eq!(img, anime4k::sin_alfa(&buf));

        let (rgba, _, _) = upscale_rgba(&fuente, 2).unwrap();
        assert_eq!(
            crate::media::jpeg::codificar_rgba(&rgba, crate::media::jpeg::CALIDAD),
            crate::media::jpeg::codificar(&img, crate::media::jpeg::CALIDAD)
        );
    }

    fn png_con_linea(w: u32, h: u32) -> Vec<u8> {
        let mut img = RgbImage::new(w, h);
        for (x, _y, p) in img.enumerate_pixels_mut() {
            *p = if x == w / 2 {
                image::Rgb([20, 20, 20])
            } else {
                image::Rgb([230, 230, 230])
            };
        }
        let mut buf = Vec::new();
        DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        buf
    }

    // ── Encuadre de isnetis ─────────────────────────────────────────────────

    #[test]
    fn el_encuadre_conserva_la_proporcion_y_centra() {
        // Apaisada: el ancho llega al lado y la altura queda proporcional.
        let (lienzo, enc) = encuadrar(&RgbImage::new(200, 100), 1024);
        assert_eq!(
            (lienzo.width(), lienzo.height()),
            (1024, 1024),
            "siempre cuadrado"
        );
        assert_eq!(enc.w, 1024);
        assert_eq!(enc.h, 512, "la mitad de ancho, la mitad de alto");
        assert_eq!(enc.off_x, 0);
        assert_eq!(enc.off_y, 256, "centrada verticalmente");
    }

    #[test]
    fn el_encuadre_funciona_igual_en_vertical() {
        let (_, enc) = encuadrar(&RgbImage::new(100, 200), 1024);
        assert_eq!(enc.h, 1024);
        assert_eq!(enc.w, 512);
        assert_eq!(enc.off_x, 256);
        assert_eq!(enc.off_y, 0);
    }

    #[test]
    fn el_encuadre_de_una_imagen_cuadrada_no_deja_relleno() {
        let (_, enc) = encuadrar(&RgbImage::new(300, 300), 1024);
        assert_eq!((enc.w, enc.h), (1024, 1024));
        assert_eq!((enc.off_x, enc.off_y), (0, 0));
    }

    #[test]
    fn el_encuadre_no_colapsa_una_imagen_muy_alargada() {
        // 2000x1 escalado a 1024 daria altura 0 por division entera, y un
        // resize a 0 px entra en panico.
        let (_, enc) = encuadrar(&RgbImage::new(2000, 1), 1024);
        assert!(enc.h >= 1, "la altura no puede quedar en 0");
        assert!(enc.w >= 1);
    }

    // ── Conversion a tensor ─────────────────────────────────────────────────

    #[test]
    fn el_tensor_normaliza_y_ordena_por_canal() {
        let mut img = RgbImage::new(2, 1);
        img.put_pixel(0, 0, image::Rgb([255, 0, 0]));
        img.put_pixel(1, 0, image::Rgb([0, 128, 255]));

        let t = a_tensor(&img);
        // Los dos rojos, los dos verdes y los dos azules.
        assert_eq!(t, [1.0, 0.0, 0.0, 128.0 / 255.0, 0.0, 1.0]);
    }

    #[test]
    fn u8_desde_acota_en_los_dos_extremos() {
        assert_eq!(u8_desde(0.0), 0);
        assert_eq!(u8_desde(1.0), 255);
        assert_eq!(u8_desde(-5.0), 0, "no debe desbordar por abajo");
        assert_eq!(u8_desde(5.0), 255, "ni por arriba");
    }

    // ── Anime4K ─────────────────────────────────────────────────────────────

    #[test]
    fn redondear_se_comporta_como_el_unfloat_original() {
        assert_eq!(redondear(0.0), 0);
        assert_eq!(redondear(0.4), 0);
        assert_eq!(redondear(0.5), 1, "0.5 redondea hacia arriba");
        assert_eq!(redondear(254.6), 255);
        assert_eq!(redondear(-10.0), 0);
        assert_eq!(redondear(300.0), 255);
    }

    #[test]
    fn la_luminancia_usa_los_coeficientes_bt601() {
        assert_eq!(luminancia(&image::Rgba([0, 0, 0, 0])), 0);
        assert_eq!(luminancia(&image::Rgba([255, 255, 255, 0])), 255);
        // El verde pesa mas que el rojo, y el rojo mas que el azul.
        let r = luminancia(&image::Rgba([255, 0, 0, 0]));
        let g = luminancia(&image::Rgba([0, 255, 0, 0]));
        let b = luminancia(&image::Rgba([0, 0, 255, 0]));
        assert!(g > r && r > b, "r={r} g={g} b={b}");
    }

    #[test]
    fn el_upscale_multiplica_el_tamano() {
        let (_, orig, res) = upscale(&png_plano(50, 30, [200, 100, 50]), 2).unwrap();
        assert_eq!(orig, (50, 30));
        assert_eq!(res, (100, 60));

        let (_, _, res4) = upscale(&png_plano(50, 30, [200, 100, 50]), 4).unwrap();
        assert_eq!(res4, (200, 120));
    }

    #[test]
    fn la_escala_se_acota_a_2_o_4() {
        // Fuera de rango no deberia fallar, sino quedarse en el limite.
        let (_, _, res) = upscale(&png_plano(10, 10, [1, 2, 3]), 99).unwrap();
        assert_eq!(res, (40, 40), "por arriba se acota a 4");
        let (_, _, res) = upscale(&png_plano(10, 10, [1, 2, 3]), 1).unwrap();
        assert_eq!(res, (20, 20), "por abajo, a 2");
    }

    #[test]
    fn la_salida_no_queda_transparente() {
        // El alfa se usa de borrador durante todo el algoritmo; si no se
        // descartara al final, la imagen saldria con transparencias justo en
        // los bordes, que es donde mas se nota.
        // Lo que se manda es JPEG, que no tiene alfa; se comprueba de punta a
        // punta, decodificando lo que se mandaría.
        let (img, _, _) = upscale(&png_con_linea(40, 40), 2).unwrap();
        let jpeg = crate::media::jpeg::codificar(&img, crate::media::jpeg::CALIDAD);
        let dec = image::load_from_memory(&jpeg).unwrap();
        assert!(
            !dec.color().has_alpha(),
            "la salida debe ser RGB, sin canal alfa"
        );
    }

    #[test]
    fn un_color_plano_sigue_plano_despues_del_upscale() {
        // Sin bordes que empujar, el algoritmo no deberia inventar nada.
        let (img, _, _) = upscale(&png_plano(40, 40, [120, 60, 30]), 2).unwrap();
        for p in img.pixels() {
            let d = |a: u8, b: u8| (i32::from(a) - i32::from(b)).abs();
            assert!(
                d(p[0], 120) <= 2 && d(p[1], 60) <= 2 && d(p[2], 30) <= 2,
                "aparecio color donde no habia nada: {:?}",
                p.0,
            );
        }
    }

    #[test]
    fn el_upscale_marca_el_borde_mas_que_una_interpolacion() {
        // Es lo que distingue a Anime4K de un simple redimensionado: en el
        // borde, el contraste entre pixeles vecinos tiene que ser al menos tan
        // marcado como el que deja una bicubica sola.
        let fuente = png_con_linea(40, 40);
        let (a4k, _, _) = upscale(&fuente, 2).unwrap();

        let base = image::imageops::resize(
            &image::load_from_memory(&fuente).unwrap().to_rgb8(),
            80,
            80,
            FilterType::CatmullRom,
        );

        // Maximo salto horizontal entre pixeles contiguos, en la fila del medio.
        let salto = |img: &RgbImage| {
            (1..img.width())
                .map(|x| {
                    let a = i32::from(img.get_pixel(x, 20)[0]);
                    let b = i32::from(img.get_pixel(x - 1, 20)[0]);
                    (a - b).abs()
                })
                .max()
                .unwrap_or(0)
        };
        assert!(
            salto(&a4k) >= salto(&base),
            "Anime4K deberia dejar el borde al menos tan marcado como la bicubica: {} vs {}",
            salto(&a4k),
            salto(&base),
        );
    }

    #[test]
    fn una_salida_demasiado_grande_se_rechaza_con_un_mensaje_util() {
        // 4000x4000 a x4 son 256 millones de pixeles: hay que cortarlo ANTES de
        // reservar, no cuando ya se agoto la memoria.
        let e = upscale(&png_plano(4000, 4000, [0, 0, 0]), 4).unwrap_err();
        assert!(e.contains("demasiado grande"), "mensaje poco claro: {e}");
        assert!(e.contains("escala 2"), "deberia sugerir la salida: {e}");
    }

    #[test]
    fn una_entrada_que_no_es_imagen_da_error_y_no_panic() {
        assert!(upscale(b"esto no es una imagen", 2).is_err());
        assert!(upscale(&[], 2).is_err());
        assert!(a_estilo_anime(b"tampoco").is_err());
        assert!(quitar_fondo(b"ni esto", false).is_err());
    }
}

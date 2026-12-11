//! Dónde se van los milisegundos de los comandos de imagen, por etapa.
//!
//!   cargo run --release -p winsibot-session-api --example profile_image -- <imagen>
//!
//! Antes de escribir un kernel en C o en Zig hay que saber qué fracción del
//! tiempo es cálculo propio y qué fracción es decodificar y codificar la
//! imagen (imaging.rs, png.rs, jpeg.rs; hasta la 9.5, el crate `image`). Si el cálculo propio es el 10%, hacerlo
//! infinitamente rápido da como mucho 1,1x.

use std::time::Instant;

fn medir<T>(vueltas: u32, mut f: impl FnMut() -> T) -> f64 {
    let mut t = Vec::new();
    for _ in 0..vueltas {
        let t0 = Instant::now();
        std::hint::black_box(f());
        t.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    t.sort_by(|a, b| a.partial_cmp(b).unwrap());
    t[t.len() / 2]
}

use winsibot_session_api::media::imaging as image;
use winsibot_session_api::media::jpeg;
use winsibot_session_api::media::png;

fn main() {
    let ruta = std::env::args()
        .nth(1)
        .expect("uso: profile_image <imagen>");
    let bytes = std::fs::read(&ruta).expect("no pude leer la imagen");
    let img = image::load_from_memory(&bytes).expect("imagen inválida");
    println!(
        "  {ruta}: {}x{}, {} KB\n",
        img.width(),
        img.height(),
        bytes.len() / 1024
    );

    // Lo propio (imaging.rs, png.rs, jpeg.rs) y, al lado, el crate `image`.
    let decodificar = medir(15, || image::load_from_memory(&bytes).unwrap());
    let decodificar_crate = medir(15, || image_ref::load_from_memory(&bytes).unwrap());
    let rgb = img.to_rgb8();
    let rgb_crate =
        image_ref::RgbImage::from_raw(rgb.width(), rgb.height(), rgb.as_raw().clone()).unwrap();
    let nuestro = |c| png::codificar(rgb.as_raw(), rgb.width(), rgb.height(), 3, c).unwrap();
    let del_crate = |c| {
        use image_ref::ImageEncoder;
        let mut v = Vec::new();
        image_ref::codecs::png::PngEncoder::new_with_quality(
            &mut v,
            c,
            image_ref::codecs::png::FilterType::Adaptive,
        )
        .write_image(
            rgb_crate.as_raw(),
            rgb.width(),
            rgb.height(),
            image_ref::ExtendedColorType::Rgb8,
        )
        .unwrap();
        v
    };
    let (png_n, png_r) = (
        medir(15, || nuestro(png::Compresion::Normal)),
        medir(15, || nuestro(png::Compresion::Rapida)),
    );
    let (kb_n, kb_r) = (
        nuestro(png::Compresion::Normal).len() / 1024,
        nuestro(png::Compresion::Rapida).len() / 1024,
    );
    use image_ref::codecs::png::CompressionType as C;
    let (cpng_d, cpng_f) = (
        medir(15, || del_crate(C::Default)),
        medir(15, || del_crate(C::Fast)),
    );
    let (ckb_d, ckb_f) = (
        del_crate(C::Default).len() / 1024,
        del_crate(C::Fast).len() / 1024,
    );
    let jpeg90 = medir(15, || jpeg::codificar(&rgb, 90));
    let kb_jpg = jpeg::codificar(&rgb, 90).len() / 1024;
    let jpeg_rust = medir(15, || jpeg::codificar_image(&rgb, 90));
    let kb_jpg_rust = jpeg::codificar_image(&rgb, 90).len() / 1024;
    // La entrada real: las fotos llegan de WhatsApp como JPEG.
    let entrada_jpeg = jpeg::codificar(&rgb, 85);
    let decodificar_jpeg = medir(15, || image::load_from_memory(&entrada_jpeg).unwrap());
    let lego = medir(15, || {
        winsibot_session_api::media::imagefx::legofy(&bytes, 20)
            .unwrap()
            .codificar()
    });

    println!("  etapa                              ms    (el crate image)");
    println!("  decodificar la entrada         {decodificar:8.2}   {decodificar_crate:8.2}");
    println!(
        "  decodificar la misma como JPEG {decodificar_jpeg:8.2}   (lo que llega de WhatsApp)"
    );
    println!("  #lego completo (ficha 20)      {lego:8.2}");
    println!();
    println!("  salida del tamaño entero       ms      KB");
    println!("  PNG normal                 {png_n:8.2} {kb_n:7}   crate por defecto {cpng_d:8.2} {ckb_d:7}");
    println!("  PNG rápido                 {png_r:8.2} {kb_r:7}   crate rápido      {cpng_f:8.2} {ckb_f:7}");
    println!("  JPEG calidad 90            {jpeg90:8.2} {kb_jpg:7}");
    println!("  JPEG 90 en Rust            {jpeg_rust:8.2} {kb_jpg_rust:7}");
}

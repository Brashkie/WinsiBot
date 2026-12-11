//! render.rs — SVG a imagen, y convertir o redimensionar una imagen, sin sharp.
//!
//! Las tarjetas del bot —la cita de #qc, el texto de #texto, el perfil, el
//! mapa de #explorar, el tweet con foto— se arman como SVG en TypeScript.
//! Hasta la 9.3.5 sharp (libvips + librsvg, un addon .node) las pasaba a PNG o
//! JPEG; de la 9.3.5 a la 9.5, resvg; desde la 9.6, un dibujante propio
//! (svg.rs, font.rs y raster.rs), con las fuentes del sistema.
//!
//! Lo que viene del chat ya llega escapado al SVG (textImage.ts). Igual, acá
//! una `<image>` solo puede ser un `data:` —nunca un archivo del disco ni una
//! URL—: así un SVG no puede leer nada de la máquina.
//!
//! `/image/convert` es lo otro que hacía sharp: leer una imagen (PNG, JPEG,
//! WebP estático), achicarla o recortarla a un tamaño, y codificarla.

use crate::media::imaging as image;
use image::RgbaImage;

pub use crate::media::svg::MAX_PIXELES;

/// Cuántas fuentes hay (las indexa la primera vez: main.rs lo llama al
/// arrancar, en un hilo aparte, para que la primera tarjeta no espere).
pub fn cuantas_fuentes() -> usize {
    crate::media::font::sistema().caras.len()
}

/// Un SVG a RGBA (sin premultiplicar).
pub fn svg_a_rgba(svg: &[u8]) -> Result<RgbaImage, String> {
    let (w, h, px) = crate::media::svg::dibujar(svg)?;
    let mut img = RgbaImage::from_raw(w as u32, h as u32, px).ok_or("tamaño inválido")?;
    crate::media::sticker::despremultiplicar(&mut img);
    Ok(img)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Formato {
    Png,
    Jpeg,
    Webp,
}

impl Formato {
    fn mime(self) -> &'static str {
        match self {
            Formato::Png => "image/png",
            Formato::Jpeg => "image/jpeg",
            Formato::Webp => "image/webp",
        }
    }
}

/// RGBA a PNG, JPEG (el códec propio, ver jpeg.rs; sin alfa) o WebP.
pub fn codificar(img: &RgbaImage, formato: Formato, calidad: u8) -> Result<Vec<u8>, String> {
    match formato {
        Formato::Jpeg => Ok(crate::media::jpeg::codificar_rgba(
            img,
            calidad.clamp(1, 100),
        )),
        Formato::Webp => crate::media::sticker::codificar_webp(img, f32::from(calidad)),
        // Rápida: WhatsApp recomprime lo que recibe, y un sticker se pasa a
        // WebP después.
        Formato::Png => crate::media::png::codificar(
            img.as_raw(),
            img.width(),
            img.height(),
            4,
            crate::media::png::Compresion::Rapida,
        ),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Ajuste {
    /// Entra entera, con su proporción, sin agrandar.
    Inside,
    /// Cubre todo el tamaño pedido, recortando lo que sobra al centro.
    Cover,
}

/// La imagen a `ancho`×`alto` según `ajuste`.
pub fn ajustar(img: RgbaImage, ancho: u32, alto: u32, ajuste: Ajuste) -> RgbaImage {
    let (w, h) = img.dimensions();
    if ancho == 0 || alto == 0 || w == 0 || h == 0 {
        return img;
    }
    match ajuste {
        Ajuste::Inside => {
            if w <= ancho && h <= alto {
                return img;
            }
            let s = (f64::from(ancho) / f64::from(w)).min(f64::from(alto) / f64::from(h));
            let nw = ((f64::from(w) * s).round() as u32).clamp(1, ancho);
            let nh = ((f64::from(h) * s).round() as u32).clamp(1, alto);
            crate::media::sticker::redimensionar(img, nw, nh)
        }
        Ajuste::Cover => {
            let s = (f64::from(ancho) / f64::from(w)).max(f64::from(alto) / f64::from(h));
            let nw = ((f64::from(w) * s).round() as u32).max(ancho);
            let nh = ((f64::from(h) * s).round() as u32).max(alto);
            let r = crate::media::sticker::redimensionar(img, nw, nh);
            if (nw, nh) == (ancho, alto) {
                return r;
            }
            image::imageops::crop_imm(&r, (nw - ancho) / 2, (nh - alto) / 2, ancho, alto).to_image()
        }
    }
}

// ── Endpoints ────────────────────────────────────────────────────────────────

use crate::http::server::{
    body::Bytes,
    extract::{DefaultBodyLimit, Query},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{post, MethodRouter},
};
use serde::Deserialize;

#[derive(Deserialize)]
pub struct Salida {
    formato: Option<Formato>,
    calidad: Option<u8>,
    ancho: Option<u32>,
    alto: Option<u32>,
    ajuste: Option<Ajuste>,
}

fn responder(f: impl FnOnce() -> Result<(Vec<u8>, Formato), String> + Send + 'static) -> Response {
    match crate::util::background::protegido(f) {
        Ok(Ok((datos, formato))) => {
            ([(header::CONTENT_TYPE, formato.mime())], datos).into_response()
        }
        Ok(Err(e)) => (StatusCode::UNPROCESSABLE_ENTITY, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// POST /image/svg?formato=png|jpeg|webp&calidad=88 — el SVG en el cuerpo.
pub fn svg_handler(Query(q): Query<Salida>, cuerpo: Bytes) -> Response {
    let formato = q.formato.unwrap_or(Formato::Png);
    let calidad = q.calidad.unwrap_or(88);
    responder(move || {
        let img = svg_a_rgba(&cuerpo)?;
        Ok((codificar(&img, formato, calidad)?, formato))
    })
}

/// POST /image/convert?formato=&calidad=&ancho=&alto=&ajuste=inside|cover —
/// la imagen (PNG, JPEG o WebP estático) en el cuerpo.
pub fn convert_handler(Query(q): Query<Salida>, cuerpo: Bytes) -> Response {
    let formato = q.formato.unwrap_or(Formato::Png);
    let calidad = q.calidad.unwrap_or(88);
    responder(move || {
        let mut img = crate::media::sticker::decodificar(&cuerpo)?;
        if let (Some(w), Some(h)) = (q.ancho, q.alto) {
            img = ajustar(img, w, h, q.ajuste.unwrap_or(Ajuste::Inside));
        }
        Ok((codificar(&img, formato, calidad)?, formato))
    })
}

pub fn ruta_svg<S: Clone + Send + Sync + 'static>() -> MethodRouter<S> {
    post(svg_handler).layer(DefaultBodyLimit::max(crate::media::sticker::MAX_ENTRADA))
}

pub fn ruta_convert<S: Clone + Send + Sync + 'static>() -> MethodRouter<S> {
    post(convert_handler).layer(DefaultBodyLimit::max(crate::media::sticker::MAX_ENTRADA))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dibuja_formas_y_colores() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50">
            <rect width="100" height="50" fill="#123456"/>
            <circle cx="75" cy="25" r="20" fill="#ff0000"/></svg>"##;
        let img = svg_a_rgba(svg).unwrap();
        assert_eq!(img.dimensions(), (100, 50));
        assert_eq!(img.get_pixel(5, 5).0, [0x12, 0x34, 0x56, 255]);
        assert_eq!(img.get_pixel(75, 25).0, [255, 0, 0, 255]);
    }

    #[test]
    fn el_texto_se_dibuja_con_las_fuentes_del_sistema() {
        if cuantas_fuentes() == 0 {
            eprintln!("sin fuentes en este sistema: no se prueba el texto");
            return;
        }
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="80">
            <text x="10" y="60" font-size="48" font-family="Arial, sans-serif" fill="#000">Hola 123</text></svg>"##;
        let img = svg_a_rgba(svg).unwrap();
        let tinta = img.pixels().filter(|p| p[3] > 128).count();
        assert!(tinta > 500, "el texto no se dibujó ({tinta} píxeles)");
    }

    #[test]
    fn el_respaldo_de_un_simbolo_es_sin_serifa() {
        // Con la elección de usvg, en Windows "♡ Pareja: Leo" salía entero con
        // serifa: la primera fuente con ♡ tenía también las letras. Ahora, si
        // hay una de las de respaldo (sin serifa) con el símbolo, es esa.
        let f = crate::media::font::sistema();
        for c in ['♡', '⚔'] {
            let Some(i) = f.respaldo(c) else { continue };
            assert_ne!(f.cara(i).unwrap().glifo(c), 0);
            let familia = &f.caras[i].familias;
            assert!(
                !familia
                    .iter()
                    .any(|n| n.contains("serif") && !n.contains("sans")),
                "{familia:?}"
            );
        }
    }

    #[test]
    fn una_imagen_solo_puede_ser_data() {
        // Un archivo del disco no se lee; un data: sí.
        let mut png = Vec::new();
        RgbaImage::from_pixel(4, 4, image::Rgba([0, 255, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let b64 = crate::util::b64::B64.encode(&png);
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10">
            <image x="0" y="0" width="10" height="10" href="Cargo.toml"/>
            <image x="10" y="0" width="10" height="10" href="data:image/png;base64,{b64}"/></svg>"#
        );
        let img = svg_a_rgba(svg.as_bytes()).unwrap();
        assert_eq!(img.get_pixel(5, 5)[3], 0, "leyó un archivo");
        assert_eq!(img.get_pixel(15, 5).0, [0, 255, 0, 255]);
    }

    #[test]
    fn rechaza_lo_que_no_es_svg_y_lo_enorme() {
        assert!(svg_a_rgba(b"hola").is_err());
        let enorme = br#"<svg xmlns="http://www.w3.org/2000/svg" width="20000" height="20000"/>"#;
        assert!(svg_a_rgba(enorme).is_err());
    }

    #[test]
    fn cover_recorta_al_centro_e_inside_no_agranda() {
        // Mitad izquierda roja, mitad derecha azul, 200x100.
        let img = RgbaImage::from_fn(200, 100, |x, _| {
            if x < 100 {
                image::Rgba([255, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 255, 255])
            }
        });
        let c = ajustar(img.clone(), 50, 50, Ajuste::Cover);
        assert_eq!(c.dimensions(), (50, 50));
        assert!(c.get_pixel(2, 25)[0] > 200 && c.get_pixel(47, 25)[2] > 200);
        assert_eq!(
            ajustar(img.clone(), 100, 100, Ajuste::Inside).dimensions(),
            (100, 50)
        );
        assert_eq!(
            ajustar(img, 500, 500, Ajuste::Inside).dimensions(),
            (200, 100)
        );
    }

    #[test]
    fn codifica_los_tres_formatos() {
        let img = RgbaImage::from_pixel(32, 16, image::Rgba([10, 200, 30, 255]));
        let png = codificar(&img, Formato::Png, 0).unwrap();
        assert_eq!(image::load_from_memory(&png).unwrap().to_rgba8(), img);
        let jpg = codificar(&img, Formato::Jpeg, 90).unwrap();
        assert!(crate::media::sticker::es_jpeg(&jpg));
        let webp = codificar(&img, Formato::Webp, 90).unwrap();
        assert!(crate::media::sticker::es_webp(&webp));
    }
}

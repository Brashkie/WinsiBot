// SPDX-License-Identifier: GPL-3.0-or-later
//! Pasa SVG a PNG con el mismo código que `/image/svg`, y dice cuánto tardó.
//!
//! ```text
//! cargo run --release --example render_svg -- salida/ a.svg b.svg …
//! ```
//!
//! Con `--comparar dir/`, además compara cada PNG con el del mismo nombre en
//! `dir/` y da la diferencia media y máxima por canal (0-255).

use std::path::{Path, PathBuf};
use std::time::Instant;
use winsibot_session_api::media::imaging as image;

use winsibot_session_api::media::render;

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let comparar = args.iter().position(|a| a == "--comparar").map(|i| {
        let d = PathBuf::from(args.remove(i + 1));
        args.remove(i);
        d
    });
    let (salida, svgs) = args
        .split_first()
        .expect("uso: render_svg <salida/> <a.svg>…");
    std::fs::create_dir_all(salida).unwrap();
    for svg in svgs {
        let datos = std::fs::read(svg).unwrap();
        // La primera vez carga las fuentes: se mide aparte.
        let _ = render::svg_a_rgba(&datos);
        let t = Instant::now();
        let n = 20;
        let mut img = None;
        for _ in 0..n {
            img = Some(render::svg_a_rgba(&datos).unwrap());
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0 / f64::from(n);
        let img = img.unwrap();
        let nombre = Path::new(svg).with_extension("png");
        let nombre = nombre.file_name().unwrap();
        let destino = Path::new(salida).join(nombre);
        img.save(&destino).unwrap();
        let mut linea = format!(
            "{:<24} {}x{}  {ms:.2} ms",
            nombre.to_string_lossy(),
            img.width(),
            img.height()
        );
        if let Some(dir) = &comparar {
            let otra = image::open(dir.join(nombre)).unwrap().to_rgba8();
            let (mut suma, mut max, mut n) = (0u64, 0u8, 0u64);
            for (a, b) in img.as_raw().iter().zip(otra.as_raw()) {
                let d = a.abs_diff(*b);
                suma += u64::from(d);
                max = max.max(d);
                n += 1;
            }
            linea += &format!(
                "  diferencia media {:.3}, máxima {max}",
                suma as f64 / n as f64
            );
        }
        println!("{linea}");
    }
}

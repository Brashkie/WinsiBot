// SPDX-License-Identifier: GPL-3.0-or-later
//! Cuánto tarda una red (ver src/nn/) con cada versión de los kernels.
//!
//! ```text
//! cargo run --release --features native --example profile_nn -- modelo.onnx [entrada.f32 esperado.f32]
//! ```
//!
//! Con los dos archivos (flotantes crudos, en orden canal-fila-columna),
//! compara además la salida con la esperada. `HILOS=n` y `KERNELS=Zig` para
//! medir una sola cosa.

use std::path::Path;
use std::time::Instant;
use winsibot_session_api::nn::{kernels, onnx::Modelo};

fn leer(p: &str) -> Vec<f32> {
    let b = std::fs::read(p).expect("no pude leer el archivo");
    b.as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect()
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let ruta = Path::new(a.first().expect("uso: profile_nn modelo.onnx"));
    let hilos = std::env::var("HILOS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get()));
    let solo = std::env::var("KERNELS").unwrap_or_default();
    for k in kernels::disponibles() {
        if !k.nombre.contains(&solo) {
            continue;
        }
        let t = Instant::now();
        let m = Modelo::abrir(ruta, hilos)
            .expect("no pude abrir el modelo")
            .con_kernels(k);
        let abrir = t.elapsed();
        let [c, h, w] = m.entrada();
        let x = match a.get(1) {
            Some(p) => leer(p),
            None => (0..c * h * w).map(|i| (i % 255) as f32 / 255.0).collect(),
        };
        let mut v = Vec::new();
        let mut salida = Vec::new();
        for _ in 0..5 {
            let t = Instant::now();
            salida = m.correr(&x).expect("falló la red").1;
            v.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        v.sort_by(f64::total_cmp);
        print!(
            "{:<12} {hilos} hilos  abrir {abrir:.1?}  mejor {:.0} ms  mediana {:.0} ms",
            k.nombre, v[0], v[2]
        );
        if let Some(p) = a.get(2) {
            let d = leer(p);
            assert_eq!(d.len(), salida.len());
            let (mut max, mut suma) = (0f32, 0f64);
            for (a, b) in salida.iter().zip(&d) {
                max = max.max((a - b).abs());
                suma += f64::from((a - b).abs());
            }
            let media = suma / d.len() as f64;
            print!("  diferencia máxima {max:.2e}, media {media:.2e}");
        }
        println!();
    }
}

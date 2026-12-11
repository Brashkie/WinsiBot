// SPDX-License-Identifier: GPL-3.0-or-later
//! Redes neuronales sin ONNX Runtime: lo que piden #removebg y #toanime.
//!
//! Hasta la 9.5 eran `ort` y `ndarray` (10 crates) más la librería nativa de
//! ONNX Runtime, metida en el binario. Los dos modelos usan entre ellos 17
//! operaciones, y casi todo su tiempo son convoluciones de 3×3:
//!
//! - [`onnx`] lee el archivo `.onnx` (protobuf) mapeado a memoria, resuelve
//!   las formas y arma un plan: qué operación, sobre qué tensores, y cuándo se
//!   puede soltar cada uno.
//! - [`conv`] hace las cuentas: Winograd para las de 3×3 y producto de
//!   matrices para el resto, con los [`kernels`] en Zig y en Rust.
//! - [`pool`] reparte cada operación entre los núcleos.

pub mod conv;
pub mod kernels;
pub mod onnx;
pub mod pool;

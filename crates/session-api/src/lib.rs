//! Biblioteca del Session API — mismo código que usa el binario.
//!
//! El crate se parte en lib + bin para que los benchmarks de Criterion (y
//! cualquier test de integración) puedan importar los módulos. Un crate que
//! es solo `[[bin]]` no se puede importar desde `benches/`.
//!
//! Por tema: [`http`] atiende y sale a pedir; [`session`] guarda la sesión de
//! WhatsApp; [`guard`] pone los límites; [`ai`] clasifica, recuerda y
//! contesta; [`media`] y [`nn`] son las imágenes; [`games`], la economía; y
//! [`util`], lo que usan todos. En la raíz queda lo que los une.

pub mod ai;
pub mod alerts;
pub mod analytics;
pub mod config;
pub mod games;
pub mod guard;
pub mod http;
pub mod media;
pub mod metrics;
pub mod nn;
pub mod routes;
pub mod session;
pub mod tasks;
pub mod util;
pub mod watchdog;

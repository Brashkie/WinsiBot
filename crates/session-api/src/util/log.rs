// SPDX-License-Identifier: GPL-3.0-or-later
//! Los registros de la Session API, sin tracing.
//!
//! Reemplaza a `tracing`, `tracing-subscriber` y `tracing-appender` (con lo
//! que arrastraban: sharded-slab, matchers, regex-automata, thread_local,
//! crossbeam-channel…), de los que se usaban cuatro macros y dos destinos.
//! Hace lo mismo que hacían:
//!
//! - cada línea a la salida estándar y a `logs/winsibot.AAAA-MM-DD.log`, un
//!   archivo por día (UTC) y 14 días de historia, que se borran solos;
//! - el disco lo escribe un hilo aparte, así un pedido no espera al disco;
//! - el nivel sale de `RUST_LOG` (`warn`, `debug`, o
//!   `winsibot_session_api=debug,...`), `info` si no dice nada.
//!
//! Las macros aceptan la sintaxis de campos de tracing —`clave = %valor`
//! (Display), `clave = ?valor` (Debug) y `clave = valor`— antes del mensaje,
//! y los escriben como `clave=valor` después de él.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::OnceLock;

use crate::util::clock::Utc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Nivel {
    Error = 0,
    Warn = 1,
    Info = 2,
    Debug = 3,
}

impl Nivel {
    fn nombre(self) -> &'static str {
        match self {
            Nivel::Error => "ERROR",
            Nivel::Warn => " WARN",
            Nivel::Info => " INFO",
            Nivel::Debug => "DEBUG",
        }
    }
}

static NIVEL: AtomicU8 = AtomicU8::new(Nivel::Info as u8);
static INICIADO: AtomicBool = AtomicBool::new(false);
static DISCO: OnceLock<Sender<String>> = OnceLock::new();

/// Si una línea de este nivel se escribe. Sin `iniciar` (los tests), nada.
pub fn activo(n: Nivel) -> bool {
    INICIADO.load(Ordering::Relaxed) && (n as u8) <= NIVEL.load(Ordering::Relaxed)
}

/// El nivel que pide `RUST_LOG`: el de este crate si lo nombra, si no el
/// suelto, si no `info`.
pub fn nivel_de(texto: &str) -> Nivel {
    let de = |s: &str| match s.trim().to_ascii_lowercase().as_str() {
        "error" => Some(Nivel::Error),
        "warn" | "warning" => Some(Nivel::Warn),
        "info" => Some(Nivel::Info),
        "debug" | "trace" => Some(Nivel::Debug),
        "off" => Some(Nivel::Error),
        _ => None,
    };
    let mut suelto = None;
    for parte in texto.split(',') {
        match parte.split_once('=') {
            Some((crate_, nivel)) if crate_.trim() == "winsibot_session_api" => {
                if let Some(n) = de(nivel) {
                    return n;
                }
            }
            Some(_) => {}
            None => suelto = suelto.or_else(|| de(parte)),
        }
    }
    suelto.unwrap_or(Nivel::Info)
}

/// Arranca los registros: el nivel de `RUST_LOG` y el hilo que escribe en
/// `dir/prefijo.AAAA-MM-DD.log`, guardando `dias` archivos.
pub fn iniciar(dir: &str, prefijo: &'static str, dias: usize) {
    NIVEL.store(
        nivel_de(&std::env::var("RUST_LOG").unwrap_or_default()) as u8,
        Ordering::Relaxed,
    );
    let dir = PathBuf::from(dir);
    let _ = fs::create_dir_all(&dir);
    let (tx, rx) = mpsc::channel::<String>();
    if DISCO.set(tx).is_ok() {
        std::thread::Builder::new()
            .name("registros".into())
            .spawn(move || {
                let mut abierto: Option<(String, File)> = None;
                for linea in rx {
                    let dia = Utc::now().dia();
                    if abierto.as_ref().map(|(d, _)| d != &dia).unwrap_or(true) {
                        let ruta = dir.join(format!("{prefijo}.{dia}.log"));
                        abierto = OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(ruta)
                            .ok()
                            .map(|f| (dia, f));
                        limpiar(&dir, prefijo, dias);
                    }
                    if let Some((_, f)) = abierto.as_mut() {
                        let _ = f.write_all(linea.as_bytes());
                    }
                }
            })
            .expect("no se pudo arrancar el hilo de los registros");
    }
    INICIADO.store(true, Ordering::Relaxed);
}

/// Deja los `dias` archivos más nuevos: el nombre lleva la fecha, así que
/// ordenarlos por nombre es ordenarlos por día.
fn limpiar(dir: &PathBuf, prefijo: &str, dias: usize) {
    let Ok(leidos) = fs::read_dir(dir) else {
        return;
    };
    let inicio = format!("{prefijo}.");
    let mut archivos: Vec<_> = leidos
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(&inicio) && n.ends_with(".log"))
        .collect();
    archivos.sort();
    let sobran = archivos.len().saturating_sub(dias);
    for viejo in &archivos[..sobran] {
        let _ = fs::remove_file(dir.join(viejo));
    }
}

/// Una línea: a la salida estándar ahora, y al disco por el hilo.
pub fn escribir(n: Nivel, mensaje: String) {
    let linea = format!("{} {} {}\n", Utc::now().rfc3339(), n.nombre(), mensaje);
    let _ = std::io::stdout().lock().write_all(linea.as_bytes());
    if let Some(tx) = DISCO.get() {
        let _ = tx.send(linea);
    }
}

#[doc(hidden)]
#[macro_export]
macro_rules! __campos {
    ($s:ident;) => {};
    ($s:ident; (d $k:ident $v:expr) $($r:tt)*) => {
        {
            use ::std::fmt::Write as _;
            let _ = ::std::write!($s, " {}={}", ::std::stringify!($k), $v);
        }
        $crate::__campos!($s; $($r)*)
    };
    ($s:ident; (g $k:ident $v:expr) $($r:tt)*) => {
        {
            use ::std::fmt::Write as _;
            let _ = ::std::write!($s, " {}={:?}", ::std::stringify!($k), $v);
        }
        $crate::__campos!($s; $($r)*)
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __registro {
    ($n:expr, [$($c:tt)*] $k:ident = % $v:expr, $($r:tt)*) => {
        $crate::__registro!($n, [$($c)* (d $k $v)] $($r)*)
    };
    ($n:expr, [$($c:tt)*] $k:ident = ? $v:expr, $($r:tt)*) => {
        $crate::__registro!($n, [$($c)* (g $k $v)] $($r)*)
    };
    ($n:expr, [$($c:tt)*] $k:ident = $v:expr, $($r:tt)*) => {
        $crate::__registro!($n, [$($c)* (d $k $v)] $($r)*)
    };
    // Las formas cortas de tracing: `campo,`, `%campo,` y `?campo,` son la
    // variable del mismo nombre.
    ($n:expr, [$($c:tt)*] $k:ident, $($r:tt)*) => {
        $crate::__registro!($n, [$($c)* (d $k $k)] $($r)*)
    };
    ($n:expr, [$($c:tt)*] % $k:ident, $($r:tt)*) => {
        $crate::__registro!($n, [$($c)* (d $k $k)] $($r)*)
    };
    ($n:expr, [$($c:tt)*] ? $k:ident, $($r:tt)*) => {
        $crate::__registro!($n, [$($c)* (g $k $k)] $($r)*)
    };
    ($n:expr, [$($c:tt)*] $fmt:literal $(, $a:expr)* $(,)?) => {
        if $crate::util::log::activo($n) {
            #[allow(unused_mut)]
            let mut __linea = ::std::format!($fmt $(, $a)*);
            $crate::__campos!(__linea; $($c)*);
            $crate::util::log::escribir($n, __linea);
        }
    };
}

#[macro_export]
macro_rules! error {
    ($($t:tt)*) => { $crate::__registro!($crate::util::log::Nivel::Error, [] $($t)*) };
}

#[macro_export]
macro_rules! warn {
    ($($t:tt)*) => { $crate::__registro!($crate::util::log::Nivel::Warn, [] $($t)*) };
}

#[macro_export]
macro_rules! info {
    ($($t:tt)*) => { $crate::__registro!($crate::util::log::Nivel::Info, [] $($t)*) };
}

#[macro_export]
macro_rules! debug {
    ($($t:tt)*) => { $crate::__registro!($crate::util::log::Nivel::Debug, [] $($t)*) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_nivel_de_rust_log() {
        assert_eq!(nivel_de(""), Nivel::Info);
        assert_eq!(nivel_de("warn"), Nivel::Warn);
        assert_eq!(
            nivel_de("winsibot_session_api=debug,tower_http=info"),
            Nivel::Debug
        );
        assert_eq!(nivel_de("tower_http=debug"), Nivel::Info);
        assert_eq!(nivel_de("error,winsibot_session_api=warn"), Nivel::Warn);
        assert_eq!(nivel_de("cualquier cosa"), Nivel::Info);
    }

    #[test]
    fn las_macros_compilan_con_campos_de_tracing() {
        // Sin iniciar no escribe nada; lo que se prueba es que todas las formas
        // que usaba el crate compilen y evalúen sus argumentos.
        let e = "falló";
        let n = 3;
        crate::info!("solo mensaje");
        crate::info!("con formato {} y {n}", 1);
        crate::warn!(error = %e, "con un campo Display");
        crate::warn!(cuenta = n, lista = ?vec![1, 2], "dos campos {}", "y formato");
        crate::error!(a = %e, b = ?Some(1), c = n, "tres campos",);
        crate::info!(n, ?e, %e, "las formas cortas");
        crate::debug!(
            larga = %format!("{e}-{n}"),
            "en varias líneas: {}",
            n * 2
        );
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Fechas y horas sin chrono.
//!
//! La Session API usaba de chrono cuatro cosas: el instante actual en segundos
//! y milisegundos, la fecha del día (`AAAA-MM-DD`), el instante en RFC 3339
//! dentro de los JSON (`"ts"`) y la hora local en `personality`. Todo eso son
//! unas cuentas con el reloj del sistema: la fecha civil sale del algoritmo de
//! Howard Hinnant (días desde 1970 → año, mes, día), el mismo que usa
//! Cosxamix en sus registros, y la hora local se le pide al sistema operativo.
//!
//! `Utc::now()` tiene la forma de la de chrono para que los llamadores no
//! cambien: `.timestamp()`, `.timestamp_millis()` y, en un JSON, el RFC 3339.

use serde::{Serialize, Serializer};
use std::time::{SystemTime, UNIX_EPOCH};

/// Un instante, en milisegundos desde 1970 (UTC).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Fecha {
    ms: i64,
}

/// El reloj, con el nombre que tenía en chrono.
pub struct Utc;

impl Utc {
    pub fn now() -> Fecha {
        Fecha::from(SystemTime::now())
    }
}

impl From<SystemTime> for Fecha {
    fn from(t: SystemTime) -> Self {
        let ms = match t.duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_millis() as i64,
            Err(e) => -(e.duration().as_millis() as i64),
        };
        Fecha { ms }
    }
}

/// Año, mes y día de un número de días desde 1970-01-01 (Hinnant, `civil_from_days`).
pub fn civil(dias: i64) -> (i64, u32, u32) {
    let z = dias + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

impl Fecha {
    pub fn timestamp(&self) -> i64 {
        self.ms.div_euclid(1000)
    }

    pub fn timestamp_millis(&self) -> i64 {
        self.ms
    }

    /// `AAAA-MM-DD`, en UTC.
    pub fn dia(&self) -> String {
        let (y, m, d) = civil(self.ms.div_euclid(86_400_000));
        format!("{y:04}-{m:02}-{d:02}")
    }

    /// RFC 3339 con milisegundos, en UTC: `2026-12-08T15:56:50.604Z`.
    pub fn rfc3339(&self) -> String {
        let dias = self.ms.div_euclid(86_400_000);
        let resto = self.ms.rem_euclid(86_400_000);
        let (y, m, d) = civil(dias);
        let (h, mi, s, ms) = (
            resto / 3_600_000,
            resto / 60_000 % 60,
            resto / 1000 % 60,
            resto % 1000,
        );
        format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{ms:03}Z")
    }
}

impl Serialize for Fecha {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.rfc3339())
    }
}

/// La hora local (0-23), como la tiene configurada el sistema.
pub fn hora_local() -> u32 {
    hora_local_os().unwrap_or_else(|| (Utc::now().timestamp().rem_euclid(86_400) / 3600) as u32)
}

#[cfg(windows)]
fn hora_local_os() -> Option<u32> {
    #[repr(C)]
    #[derive(Default)]
    struct SystemTime16 {
        anio: u16,
        mes: u16,
        dia_semana: u16,
        dia: u16,
        hora: u16,
        minuto: u16,
        segundo: u16,
        ms: u16,
    }
    extern "system" {
        fn GetLocalTime(t: *mut SystemTime16);
    }
    let mut t = SystemTime16::default();
    // SAFETY: GetLocalTime llena una SYSTEMTIME, que es este struct.
    unsafe { GetLocalTime(&mut t) };
    Some(u32::from(t.hora))
}

#[cfg(unix)]
fn hora_local_os() -> Option<u32> {
    extern "C" {
        fn localtime_r(t: *const std::os::raw::c_long, resultado: *mut i32) -> *mut i32;
    }
    // `struct tm` empieza igual en todas las libc: tm_sec, tm_min, tm_hour…
    // como int; después cada una agrega lo suyo. 16 enteros de 8 bytes
    // alcanzan para cualquiera.
    let mut tm = [0i64; 16];
    let ahora = Utc::now().timestamp() as std::os::raw::c_long;
    // SAFETY: time_t es un `long` en Linux, Android y macOS, y el búfer es
    // mayor que cualquier struct tm.
    let r = unsafe { localtime_r(&ahora, tm.as_mut_ptr().cast()) };
    if r.is_null() {
        return None;
    }
    // SAFETY: tm_hour es el tercer int del struct.
    let hora = unsafe { *tm.as_ptr().cast::<i32>().add(2) };
    u32::try_from(hora).ok().filter(|h| *h < 24)
}

#[cfg(not(any(windows, unix)))]
fn hora_local_os() -> Option<u32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fechas_conocidas() {
        assert_eq!(Fecha { ms: 0 }.rfc3339(), "1970-01-01T00:00:00.000Z");
        // 2000-02-29T12:34:56.789Z: bisiesto por 400.
        assert_eq!(
            Fecha {
                ms: 951_827_696_789
            }
            .rfc3339(),
            "2000-02-29T12:34:56.789Z"
        );
        assert_eq!(
            Fecha {
                ms: 1_798_761_599_999
            }
            .rfc3339(),
            "2026-12-31T23:59:59.999Z"
        );
        assert_eq!(
            Fecha {
                ms: 1_798_761_599_999
            }
            .dia(),
            "2026-12-31"
        );
        // Antes de 1970.
        assert_eq!(Fecha { ms: -1 }.rfc3339(), "1969-12-31T23:59:59.999Z");
        assert_eq!(Fecha { ms: -1 }.timestamp(), -1);
    }

    #[test]
    fn todos_los_dias_de_400_anios_seguidos() {
        // Un ciclo gregoriano entero: cada día es el siguiente del anterior.
        let (mut y, mut m, mut d) = civil(-1);
        for dias in 0..146_097 {
            let (y2, m2, d2) = civil(dias);
            let largo = match m {
                2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
                2 => 28,
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            };
            let esperado = if d < largo {
                (y, m, d + 1)
            } else if m < 12 {
                (y, m + 1, 1)
            } else {
                (y + 1, 1, 1)
            };
            assert_eq!((y2, m2, d2), esperado, "día {dias}");
            (y, m, d) = (y2, m2, d2);
        }
    }

    #[test]
    fn en_json_va_como_texto() {
        let v = serde_json::json!({ "ts": Fecha { ms: 1000 } });
        assert_eq!(v["ts"], "1970-01-01T00:00:01.000Z");
    }

    #[test]
    fn la_hora_local_es_una_hora() {
        assert!(hora_local() < 24);
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Base64 estándar (RFC 4648 §4), sin el crate `base64`.
//!
//! Las imágenes que van y vienen en JSON con el bot, y la clave de `auth/`.
//! `B64.encode` y `B64.decode` tienen el nombre y la forma que tenían con
//! `base64::engine::general_purpose::STANDARD`, así que los llamadores no
//! cambiaron. Al decodificar acepta el relleno `=` o su falta (Node siempre
//! lo pone) y rechaza cualquier otro carácter, también espacios.

use std::fmt;

const ALFABETO: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const NO: u8 = 0xff;

const fn tabla_inversa() -> [u8; 256] {
    let mut t = [NO; 256];
    let mut i = 0;
    while i < 64 {
        t[ALFABETO[i] as usize] = i as u8;
        i += 1;
    }
    t
}
const INVERSA: [u8; 256] = tabla_inversa();

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErrorB64 {
    /// Un carácter que no es del alfabeto, en esa posición.
    Caracter(usize),
    /// Un largo que no puede ser base64 (un solo carácter suelto al final).
    Largo,
    /// Relleno donde no va, o bits de más en el último carácter.
    Relleno,
}

impl fmt::Display for ErrorB64 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErrorB64::Caracter(i) => write!(f, "carácter inválido en la posición {i}"),
            ErrorB64::Largo => f.write_str("largo inválido"),
            ErrorB64::Relleno => f.write_str("relleno inválido"),
        }
    }
}

impl std::error::Error for ErrorB64 {}

pub struct Estandar;

/// Con el nombre que tenía en los llamadores (`B64.encode`, `B64.decode`).
pub const B64: Estandar = Estandar;

impl Estandar {
    pub fn encode<T: AsRef<[u8]>>(&self, datos: T) -> String {
        let d = datos.as_ref();
        let mut s = Vec::with_capacity(d.len().div_ceil(3) * 4);
        let (trozos, resto) = d.as_chunks::<3>();
        for t in trozos {
            let n = (u32::from(t[0]) << 16) | (u32::from(t[1]) << 8) | u32::from(t[2]);
            s.extend_from_slice(&[
                ALFABETO[(n >> 18) as usize & 63],
                ALFABETO[(n >> 12) as usize & 63],
                ALFABETO[(n >> 6) as usize & 63],
                ALFABETO[n as usize & 63],
            ]);
        }
        match *resto {
            [a] => {
                let n = u32::from(a) << 16;
                s.extend_from_slice(&[
                    ALFABETO[(n >> 18) as usize & 63],
                    ALFABETO[(n >> 12) as usize & 63],
                    b'=',
                    b'=',
                ]);
            }
            [a, b] => {
                let n = (u32::from(a) << 16) | (u32::from(b) << 8);
                s.extend_from_slice(&[
                    ALFABETO[(n >> 18) as usize & 63],
                    ALFABETO[(n >> 12) as usize & 63],
                    ALFABETO[(n >> 6) as usize & 63],
                    b'=',
                ]);
            }
            _ => {}
        }
        // SAFETY: solo hay bytes del alfabeto y '=', todos ASCII.
        unsafe { String::from_utf8_unchecked(s) }
    }

    pub fn decode<T: AsRef<[u8]>>(&self, texto: T) -> Result<Vec<u8>, ErrorB64> {
        let mut t = texto.as_ref();
        // El relleno: hasta dos '=' al final, y solo si completan un bloque de 4.
        let rellenos = t.iter().rev().take_while(|&&c| c == b'=').count();
        if rellenos > 0 {
            if rellenos > 2 || t.len() % 4 != 0 {
                return Err(ErrorB64::Relleno);
            }
            t = &t[..t.len() - rellenos];
        }
        if t.len() % 4 == 1 {
            return Err(ErrorB64::Largo);
        }
        let mut salida = Vec::with_capacity(t.len() / 4 * 3 + 2);
        let valor = |i: usize| -> Result<u32, ErrorB64> {
            match INVERSA[t[i] as usize] {
                NO => Err(ErrorB64::Caracter(i)),
                v => Ok(u32::from(v)),
            }
        };
        let completos = t.len() / 4 * 4;
        let mut i = 0;
        while i < completos {
            let n =
                (valor(i)? << 18) | (valor(i + 1)? << 12) | (valor(i + 2)? << 6) | valor(i + 3)?;
            salida.extend_from_slice(&[(n >> 16) as u8, (n >> 8) as u8, n as u8]);
            i += 4;
        }
        match t.len() - completos {
            2 => {
                let n = (valor(i)? << 18) | (valor(i + 1)? << 12);
                if n & 0xffff != 0 {
                    return Err(ErrorB64::Relleno);
                }
                salida.push((n >> 16) as u8);
            }
            3 => {
                let n = (valor(i)? << 18) | (valor(i + 1)? << 12) | (valor(i + 2)? << 6);
                if n & 0xff != 0 {
                    return Err(ErrorB64::Relleno);
                }
                salida.extend_from_slice(&[(n >> 16) as u8, (n >> 8) as u8]);
            }
            _ => {}
        }
        Ok(salida)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn los_vectores_del_rfc() {
        for (claro, codificado) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(B64.encode(claro), codificado);
            assert_eq!(B64.decode(codificado).unwrap(), claro.as_bytes());
            // Sin relleno también.
            assert_eq!(
                B64.decode(codificado.trim_end_matches('=')).unwrap(),
                claro.as_bytes()
            );
        }
    }

    #[test]
    fn ida_y_vuelta_con_todos_los_bytes() {
        let datos: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
        for largo in 0..300 {
            assert_eq!(
                B64.decode(B64.encode(&datos[..largo])).unwrap(),
                &datos[..largo]
            );
        }
    }

    #[test]
    fn rechaza_lo_que_no_es_base64() {
        assert_eq!(B64.decode("Zm9vYm F"), Err(ErrorB64::Caracter(6)));
        assert_eq!(B64.decode("Zm9-"), Err(ErrorB64::Caracter(3)));
        assert_eq!(B64.decode("Z"), Err(ErrorB64::Largo));
        assert_eq!(B64.decode("Zg==="), Err(ErrorB64::Relleno));
        assert_eq!(B64.decode("Zg="), Err(ErrorB64::Relleno));
        // Bits de más en el último carácter: "Zh==" no es canónico.
        assert_eq!(B64.decode("Zh=="), Err(ErrorB64::Relleno));
    }
}

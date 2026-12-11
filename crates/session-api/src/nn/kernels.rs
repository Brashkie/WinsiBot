// SPDX-License-Identifier: GPL-3.0-or-later
//! Los kernels de las convoluciones: el producto de matrices por paneles de 16
//! y las transformadas de Winograd. En Zig (native/conv.zig) y en Rust, cada
//! uno para el procesador base y para AVX2 + FMA; [`disponibles`] dice cuáles
//! hay en esta máquina.

type Gemm = unsafe extern "C" fn(*const f32, usize, *const f32, *mut f32, usize, usize, usize, u32);
type WinIn = unsafe extern "C" fn(*const f32, usize, usize, *mut f32, usize);
type WinOut = unsafe extern "C" fn(*const f32, usize, *const f32, f32, *mut f32, usize, usize);
type Panel = unsafe extern "C" fn(*const f32, usize, usize, usize, *mut f32, usize);

/// Los kernels elegidos para esta CPU. Zig y Rust hacen las mismas cuentas;
/// con FMA o sin ella el redondeo cambia en la última cifra.
#[derive(Clone, Copy)]
pub struct Kernels {
    pub nombre: &'static str,
    pub(super) gemm: Gemm,
    pub(super) win_in: WinIn,
    pub(super) win_out: WinOut,
    /// La transformada de los pesos: siempre en Rust (es menos del 1 %).
    pub(super) panel: Panel,
}

#[cfg(feature = "native")]
mod ffi {
    macro_rules! declarar {
        ($g:ident $i:ident $o:ident) => {
            unsafe extern "C" {
                pub fn $g(
                    u: *const f32,
                    ldu: usize,
                    v: *const f32,
                    w: *mut f32,
                    ldw: usize,
                    n: usize,
                    cin: usize,
                    ac: u32,
                );
                pub fn $i(src: *const f32, py: usize, px: usize, dst: *mut f32, pf: usize);
                pub fn $o(
                    src: *const f32,
                    pf: usize,
                    b: *const f32,
                    alfa: f32,
                    dst: *mut f32,
                    py: usize,
                    px: usize,
                );
            }
        };
    }
    declarar!(winsi_nn_gemm winsi_nn_win_in winsi_nn_win_out);
    #[cfg(winsi_v3)]
    declarar!(winsi_nn_gemm_v3 winsi_nn_win_in_v3 winsi_nn_win_out_v3);
}

/// Las versiones en Rust, genéricas en si hay FMA; `versiones!` las compila
/// para el procesador base y para AVX2 + FMA.
#[allow(clippy::needless_range_loop)] // Los bucles por carril: así se vectorizan.
mod rust {
    #[inline(always)]
    fn mas<const N: usize, const F: bool>(a: &[f32; N], b: &[f32; N], c: &mut [f32; N]) {
        for i in 0..N {
            c[i] = if F {
                a[i].mul_add(b[i], c[i])
            } else {
                a[i] * b[i] + c[i]
            };
        }
    }

    #[inline(always)]
    unsafe fn leer<const N: usize>(p: *const f32) -> [f32; N] {
        // SAFETY: quien llama garantiza N flotantes.
        unsafe { p.cast::<[f32; N]>().read_unaligned() }
    }

    #[inline(always)]
    unsafe fn filas<const R: usize, const A: usize, const F: bool>(
        u: *const f32,
        ldu: usize,
        v: *const f32,
        w: *mut f32,
        ldw: usize,
        cin: usize,
        ac: bool,
    ) {
        // SAFETY: lo que pide `gemm`.
        unsafe {
            for j in (0..16).step_by(A) {
                let mut acc = [[0f32; A]; R];
                if ac {
                    for (r, a) in acc.iter_mut().enumerate() {
                        *a = leer(w.add(r * ldw + j));
                    }
                }
                for c in 0..cin {
                    let b: [f32; A] = leer(v.add(c * 16 + j));
                    for (r, a) in acc.iter_mut().enumerate() {
                        mas::<A, F>(&[*u.add(r * ldu + c); A], &b, a);
                    }
                }
                for (r, a) in acc.iter().enumerate() {
                    w.add(r * ldw + j).cast::<[f32; A]>().write_unaligned(*a);
                }
            }
        }
    }

    /// SAFETY: `u` tiene `n` filas de `cin` cada `ldu`; `v`, `cin`×16; `w`,
    /// `n` filas de 16 cada `ldw`.
    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn gemm<const F: bool>(
        u: *const f32,
        ldu: usize,
        v: *const f32,
        w: *mut f32,
        ldw: usize,
        n: usize,
        cin: usize,
        ac: u32,
    ) {
        let ac = ac != 0;
        let mut t = 0;
        // SAFETY: lo de arriba.
        unsafe {
            while t < n {
                let (u, w) = (u.add(t * ldu), w.add(t * ldw));
                if F && n - t >= 6 {
                    filas::<6, 16, F>(u, ldu, v, w, ldw, cin, ac);
                    t += 6;
                } else if n - t >= 4 {
                    filas::<4, 8, F>(u, ldu, v, w, ldw, cin, ac);
                    t += 4;
                } else {
                    filas::<1, 16, F>(u, ldu, v, w, ldw, cin, ac);
                    t += 1;
                }
            }
        }
    }

    type V = [f32; 8];

    #[inline(always)]
    fn bt(d: &[V; 8]) -> [V; 8] {
        let mut r = [[0f32; 8]; 8];
        for i in 0..8 {
            let d = |k: usize| d[k][i];
            let t1 = d(2) + d(6) - d(4) * 4.25;
            let t2 = d(1) + d(5) - d(3) * 4.25;
            let t3 = d(6) + d(2) * 0.25 - d(4) * 1.25;
            let t4 = d(1) * 0.5 - d(3) * 2.5 + d(5) * 2.0;
            let t5 = d(6) + (d(2) - d(4) * 1.25) * 4.0;
            let t6 = d(1) * 2.0 - d(3) * 2.5 + d(5) * 0.5;
            r[0][i] = d(0) - d(6) + (d(4) - d(2)) * 5.25;
            r[1][i] = t1 + t2;
            r[2][i] = t1 - t2;
            r[3][i] = t3 + t4;
            r[4][i] = t3 - t4;
            r[5][i] = t5 + t6;
            r[6][i] = t5 - t6;
            r[7][i] = d(7) - d(1) + (d(3) - d(5)) * 5.25;
        }
        r
    }

    /// SAFETY: 8×8 vectores en `src` (cada `py`, `px`) y 64 en `dst` (cada `pf`).
    #[inline(always)]
    pub unsafe fn win_in<const F: bool>(
        src: *const f32,
        py: usize,
        px: usize,
        dst: *mut f32,
        pf: usize,
    ) {
        let mut t = [[[0f32; 8]; 8]; 8];
        // SAFETY: lo de arriba.
        unsafe {
            for (y, t) in t.iter_mut().enumerate() {
                *t = bt(&std::array::from_fn(|x| leer(src.add(y * py + x * px))));
            }
            for x in 0..8 {
                let r = bt(&std::array::from_fn(|y| t[y][x]));
                for (y, r) in r.iter().enumerate() {
                    dst.add((y * 8 + x) * pf).cast::<V>().write_unaligned(*r);
                }
            }
        }
    }

    #[inline(always)]
    fn at(d: &[V; 8]) -> [V; 6] {
        let mut r = [[0f32; 8]; 6];
        for i in 0..8 {
            let d = |k: usize| d[k][i];
            let (a, b) = (d(1) + d(2), d(1) - d(2));
            let (c, e) = (d(3) + d(4), d(3) - d(4));
            let (f, g) = (d(5) + d(6), d(5) - d(6));
            r[0][i] = d(0) + a + c + f * 32.0;
            r[1][i] = b + e * 2.0 + g * 16.0;
            r[2][i] = a + c * 4.0 + f * 8.0;
            r[3][i] = b + e * 8.0 + g * 4.0;
            r[4][i] = a + c * 16.0 + f * 2.0;
            r[5][i] = d(7) + b + g + e * 32.0;
        }
        r
    }

    /// SAFETY: 64 vectores en `src` (cada `pf`), 8 sesgos, y 6×6 en `dst`.
    #[inline(always)]
    pub unsafe fn win_out<const F: bool>(
        src: *const f32,
        pf: usize,
        sesgo: *const f32,
        alfa: f32,
        dst: *mut f32,
        py: usize,
        px: usize,
    ) {
        let mut t = [[[0f32; 8]; 6]; 8];
        // SAFETY: lo de arriba.
        unsafe {
            for (y, t) in t.iter_mut().enumerate() {
                *t = at(&std::array::from_fn(|x| leer(src.add((y * 8 + x) * pf))));
            }
            let s: V = leer(sesgo);
            for x in 0..6 {
                let r = at(&std::array::from_fn(|y| t[y][x]));
                for (y, mut r) in r.into_iter().enumerate() {
                    for i in 0..8 {
                        let v = r[i] + s[i];
                        r[i] = if v > v * alfa { v } else { v * alfa };
                    }
                    dst.add(y * py + x * px).cast::<V>().write_unaligned(r);
                }
            }
        }
    }

    #[inline(always)]
    fn g(a: &[f32; 16], b: &[f32; 16], c: &[f32; 16]) -> [[f32; 16]; 8] {
        let mut r = [[0f32; 16]; 8];
        for i in 0..16 {
            let (a, b, c) = (a[i], b[i], c[i]);
            let s1 = (a + c) * (-2.0 / 9.0);
            let m1 = b * (2.0 / 9.0);
            let s2 = a * (1.0 / 90.0) + c * (2.0 / 45.0);
            let m2 = b * (1.0 / 45.0);
            let s3 = a * (1.0 / 45.0) + c * (1.0 / 180.0);
            let m3 = b * (1.0 / 90.0);
            r[0][i] = a;
            r[1][i] = s1 - m1;
            r[2][i] = s1 + m1;
            r[3][i] = s2 + m2;
            r[4][i] = s2 - m2;
            r[5][i] = s3 + m3;
            r[6][i] = s3 - m3;
            r[7][i] = c;
        }
        r
    }

    /// Los pesos 3×3 de las salidas `[o0, o0+16)` (las que no hay, cero), al
    /// dominio de Winograd: `dst[f·pf + i·16 ..][..16]`.
    ///
    /// SAFETY: `p` son `cout·cin·9` flotantes (quizás sin alinear); `dst`, 64
    /// tramos de `cin·16` cada `pf`.
    #[inline(always)]
    pub unsafe fn panel<const F: bool>(
        p: *const f32,
        cin: usize,
        cout: usize,
        o0: usize,
        dst: *mut f32,
        pf: usize,
    ) {
        let n = (cout - o0).min(16);
        for i in 0..cin {
            let mut k = [[0f32; 16]; 9];
            for o in 0..n {
                // SAFETY: (o0+o, i) está dentro de los pesos.
                let q: [f32; 9] = unsafe { leer(p.add(((o0 + o) * cin + i) * 9)) };
                for (k, q) in k.iter_mut().zip(q) {
                    k[o] = q;
                }
            }
            let f: [_; 3] = std::array::from_fn(|y| g(&k[y * 3], &k[y * 3 + 1], &k[y * 3 + 2]));
            for x in 0..8 {
                let c = g(&f[0][x], &f[1][x], &f[2][x]);
                for (y, c) in c.iter().enumerate() {
                    // SAFETY: lo que pide la función.
                    unsafe {
                        dst.add((y * 8 + x) * pf + i * 16)
                            .cast::<[f32; 16]>()
                            .write_unaligned(*c);
                    }
                }
            }
        }
    }

    macro_rules! versiones {
        ($modulo:ident, $fma:literal $(, #[$tf:meta])?) => {
            pub mod $modulo {
                $(#[$tf])?
                pub unsafe extern "C" fn gemm(u: *const f32, ldu: usize, v: *const f32, w: *mut f32, ldw: usize, n: usize, cin: usize, ac: u32) {
                    // SAFETY: lo mismo que pide.
                    unsafe { super::gemm::<$fma>(u, ldu, v, w, ldw, n, cin, ac) }
                }
                $(#[$tf])?
                pub unsafe extern "C" fn win_in(src: *const f32, py: usize, px: usize, dst: *mut f32, pf: usize) {
                    // SAFETY: lo mismo que pide.
                    unsafe { super::win_in::<$fma>(src, py, px, dst, pf) }
                }
                $(#[$tf])?
                pub unsafe extern "C" fn win_out(src: *const f32, pf: usize, b: *const f32, alfa: f32, dst: *mut f32, py: usize, px: usize) {
                    // SAFETY: lo mismo que pide.
                    unsafe { super::win_out::<$fma>(src, pf, b, alfa, dst, py, px) }
                }
                $(#[$tf])?
                pub unsafe extern "C" fn panel(p: *const f32, cin: usize, cout: usize, o0: usize, dst: *mut f32, pf: usize) {
                    // SAFETY: lo mismo que pide.
                    unsafe { super::panel::<$fma>(p, cin, cout, o0, dst, pf) }
                }
            }
        };
    }
    #[cfg(target_arch = "aarch64")]
    versiones!(base, true);
    #[cfg(not(target_arch = "aarch64"))]
    versiones!(base, false);
    #[cfg(target_arch = "x86_64")]
    versiones!(avx2, true, #[target_feature(enable = "avx2,fma")]);
}

fn kernels_rust() -> Kernels {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") {
        return Kernels {
            nombre: "Rust (AVX2)",
            gemm: rust::avx2::gemm,
            win_in: rust::avx2::win_in,
            win_out: rust::avx2::win_out,
            panel: rust::avx2::panel,
        };
    }
    Kernels {
        nombre: "Rust",
        gemm: rust::base::gemm,
        win_in: rust::base::win_in,
        win_out: rust::base::win_out,
        panel: rust::base::panel,
    }
}

/// Todos los que hay en este binario, el mejor primero.
pub fn disponibles() -> Vec<Kernels> {
    let r = kernels_rust();
    #[cfg_attr(not(feature = "native"), allow(unused_mut))]
    let mut v = vec![r];
    #[cfg(feature = "native")]
    {
        v.insert(
            0,
            Kernels {
                nombre: "Zig",
                gemm: ffi::winsi_nn_gemm,
                win_in: ffi::winsi_nn_win_in,
                win_out: ffi::winsi_nn_win_out,
                panel: r.panel,
            },
        );
        #[cfg(winsi_v3)]
        if crate::util::simd::v3() {
            v.insert(
                0,
                Kernels {
                    nombre: "Zig (AVX2)",
                    gemm: ffi::winsi_nn_gemm_v3,
                    win_in: ffi::winsi_nn_win_in_v3,
                    win_out: ffi::winsi_nn_win_out_v3,
                    panel: r.panel,
                },
            );
        }
    }
    v
}

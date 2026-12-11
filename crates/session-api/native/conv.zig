// SPDX-License-Identifier: GPL-3.0-or-later
//! Los kernels de las redes neuronales (ver src/nn/conv.rs): el producto de
//! matrices por paneles y las transformadas de Winograd F(6×6, 3×3).
//!
//! Los datos van en bloques de 8 canales, así que todo es @Vector(8, f32) sin
//! reordenar nada. En x86-64-v3 y en ARM se multiplica y suma en una sola
//! instrucción (FMA); en baseline, no: sin la instrucción, @mulAdd sería una
//! llamada por elemento.

const builtin = @import("builtin");
const std = @import("std");

const V8 = @Vector(8, f32);

const tiene_fma = switch (builtin.cpu.arch) {
    .x86_64 => std.Target.x86.featureSetHas(builtin.cpu.features, .fma),
    .aarch64 => true,
    else => false,
};

inline fn mas(a: anytype, b: @TypeOf(a), c: @TypeOf(a)) @TypeOf(a) {
    return if (tiene_fma) @mulAdd(@TypeOf(a), a, b, c) else a * b + c;
}

inline fn por(v: V8, k: f32) V8 {
    return v * @as(V8, @splat(k));
}

inline fn masK(v: V8, k: f32, c: V8) V8 {
    return mas(v, @as(V8, @splat(k)), c);
}

// Filas por vuelta: con 16 registros de 256 bits entran 6 filas de 16 (12
// acumuladores, 2 del panel y 1 de difusión). En SSE2, 4 filas de a 8.
const filas_max = if (tiene_fma) 6 else 4;
const ancho = if (tiene_fma) 16 else 8;

inline fn nucleo(comptime r: usize, u: [*]const f32, ldu: usize, v: [*]const f32, w: [*]f32, ldw: usize, cin: usize, acumular: bool) void {
    const V = @Vector(ancho, f32);
    comptime var j = 0;
    inline while (j < 16) : (j += ancho) {
        var acc: [r]V = undefined;
        inline for (0..r) |i| {
            acc[i] = if (acumular) w[i * ldw + j ..][0..ancho].* else @splat(0);
        }
        var c: usize = 0;
        while (c < cin) : (c += 1) {
            const b: V = v[c * 16 + j ..][0..ancho].*;
            inline for (0..r) |i| {
                acc[i] = mas(@as(V, @splat(u[i * ldu + c])), b, acc[i]);
            }
        }
        inline for (0..r) |i| w[i * ldw + j ..][0..ancho].* = acc[i];
    }
}

/// w[t][0..16] (+)= Σ_c u[t][c] · v[c][0..16], para `n` filas.
pub fn winsi_nn_gemm(u: [*]const f32, ldu: usize, v: [*]const f32, w: [*]f32, ldw: usize, n: usize, cin: usize, acumular: u32) callconv(.C) void {
    const ac = acumular != 0;
    var t: usize = 0;
    while (t + filas_max <= n) : (t += filas_max) {
        nucleo(filas_max, u + t * ldu, ldu, v, w + t * ldw, ldw, cin, ac);
    }
    switch (n - t) {
        inline 1...filas_max - 1 => |r| nucleo(r, u + t * ldu, ldu, v, w + t * ldw, ldw, cin, ac),
        else => {},
    }
}

inline fn bt(d: [8]V8) [8]V8 {
    const t1 = masK(d[4], -4.25, d[2] + d[6]);
    const t2 = masK(d[3], -4.25, d[1] + d[5]);
    const t3 = masK(d[4], -1.25, masK(d[2], 0.25, d[6]));
    const t4 = masK(d[5], 2.0, masK(d[3], -2.5, por(d[1], 0.5)));
    const t5 = masK(masK(d[4], -1.25, d[2]), 4.0, d[6]);
    const t6 = masK(d[5], 0.5, masK(d[3], -2.5, por(d[1], 2.0)));
    return .{
        masK(d[4] - d[2], 5.25, d[0] - d[6]),
        t1 + t2,
        t1 - t2,
        t3 + t4,
        t3 - t4,
        t5 + t6,
        t5 - t6,
        masK(d[3] - d[5], 5.25, d[7] - d[1]),
    };
}

/// Un bloque de 8×8 (de 8 canales) al dominio de Winograd. `py`, `px`: cuánto
/// avanzar en la entrada por fila y por columna; `pf`, entre frecuencias.
pub fn winsi_nn_win_in(src: [*]const f32, py: usize, px: usize, dst: [*]f32, pf: usize) callconv(.C) void {
    var t: [8][8]V8 = undefined;
    inline for (0..8) |y| {
        var d: [8]V8 = undefined;
        inline for (0..8) |x| d[x] = src[y * py + x * px ..][0..8].*;
        t[y] = bt(d);
    }
    inline for (0..8) |x| {
        var d: [8]V8 = undefined;
        inline for (0..8) |y| d[y] = t[y][x];
        const r = bt(d);
        inline for (0..8) |y| dst[(y * 8 + x) * pf ..][0..8].* = r[y];
    }
}

inline fn at(d: [8]V8) [6]V8 {
    const a = d[1] + d[2];
    const b = d[1] - d[2];
    const c = d[3] + d[4];
    const e = d[3] - d[4];
    const f = d[5] + d[6];
    const g = d[5] - d[6];
    return .{
        masK(f, 32.0, d[0] + a + c),
        masK(g, 16.0, masK(e, 2.0, b)),
        masK(f, 8.0, masK(c, 4.0, a)),
        masK(g, 4.0, masK(e, 8.0, b)),
        masK(f, 2.0, masK(c, 16.0, a)),
        masK(e, 32.0, d[7] + b + g),
    };
}

/// De vuelta: 6×6 salidas, con el sesgo y la activación max(x, alfa·x).
pub fn winsi_nn_win_out(src: [*]const f32, pf: usize, sesgo: [*]const f32, alfa: f32, dst: [*]f32, py: usize, px: usize) callconv(.C) void {
    var t: [8][6]V8 = undefined;
    inline for (0..8) |y| {
        var d: [8]V8 = undefined;
        inline for (0..8) |x| d[x] = src[(y * 8 + x) * pf ..][0..8].*;
        t[y] = at(d);
    }
    const s: V8 = sesgo[0..8].*;
    inline for (0..6) |x| {
        var d: [8]V8 = undefined;
        inline for (0..8) |y| d[y] = t[y][x];
        const r = at(d);
        inline for (0..6) |y| {
            const v = r[y] + s;
            dst[y * py + x * px ..][0..8].* = @max(v, por(v, alfa));
        }
    }
}

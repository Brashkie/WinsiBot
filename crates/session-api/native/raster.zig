// SPDX-License-Identifier: GPL-3.0-or-later
//! Componer una fila de las tarjetas (ver src/media/raster.rs), en Zig: lo mismo
//! que native/raster.c, y bit a bit lo mismo que Rust.
//!
//! Un píxel RGBA es un @Vector(4, f32). Zig no fusiona `a * b + c` en una FMA
//! salvo con @mulAdd, así que el orden de las operaciones es el de Rust:
//!
//!   v = color · k · 255 + destino · (1 − alfa · k)

const V4 = @Vector(4, f32);

inline fn mezclar(p: [*]u8, c: V4, k: f32) void {
    const a = c[3] * k;
    const r = 1.0 - a;
    const d: V4 = .{ @floatFromInt(p[0]), @floatFromInt(p[1]), @floatFromInt(p[2]), @floatFromInt(p[3]) };
    var v = c * @as(V4, @splat(k)) * @as(V4, @splat(255.0)) + d * @as(V4, @splat(r));
    v = v + @as(V4, @splat(0.5));
    v = @max(v, @as(V4, @splat(0.0)));
    v = @min(v, @as(V4, @splat(255.0)));
    const e: @Vector(4, u8) = @intFromFloat(v);
    p[0..4].* = e;
}

/// Un color premultiplicado (0 a 1) sobre `n` píxeles.
pub fn winsi_raster_solido_zig(cob: [*]const f32, n: usize, dst: [*]u8, color: [*]const f32) callconv(.C) void {
    const c: V4 = .{ color[0], color[1], color[2], color[3] };
    var i: usize = 0;
    while (i < n) : (i += 1) {
        const k = cob[i];
        if (k <= 0.0) continue;
        mezclar(dst + i * 4, c, k);
    }
}

/// Un degradado: el píxel i toma `lut[t·255 + ½]`, con t = t0 + i·dt acotado
/// a [0, 1]; `lut`, 256 colores premultiplicados.
pub fn winsi_raster_lut_zig(cob: [*]const f32, n: usize, dst: [*]u8, lut: [*]const f32, t0: f32, dt: f32) callconv(.C) void {
    var i: usize = 0;
    while (i < n) : (i += 1) {
        const k = cob[i];
        if (k <= 0.0) continue;
        var t = t0 + @as(f32, @floatFromInt(i)) * dt;
        t = if (t < 0.0) 0.0 else if (t > 1.0) 1.0 else t;
        const j: usize = @intFromFloat(t * 255.0 + 0.5);
        const c: V4 = lut[j * 4 ..][0..4].*;
        mezclar(dst + i * 4, c, k);
    }
}

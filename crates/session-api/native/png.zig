// SPDX-License-Identifier: GPL-3.0-or-later
//! Deshacer los filtros de PNG (ver src/media/png.rs), en Zig.
//!
//! Cada píxel depende del anterior, así que no se puede hacer de a 16; pero
//! sus 3 o 4 canales son independientes entre sí, y van en un vector. El
//! filtro "arriba" sí va entero de a 32 bytes.

/// Una fila, en su lugar. `previa`, la de arriba ya deshecha. Devuelve 0 si el
/// caso no está acá (lo hace Rust).
pub fn winsi_png_unfilter(tipo: u32, fila: [*]u8, previa: [*]const u8, largo: usize, bpp: usize) callconv(.C) u32 {
    if (tipo == 2) {
        var i: usize = 0;
        while (i + 32 <= largo) : (i += 32) {
            const a: @Vector(32, u8) = fila[i..][0..32].*;
            const b: @Vector(32, u8) = previa[i..][0..32].*;
            fila[i..][0..32].* = a +% b;
        }
        while (i < largo) : (i += 1) fila[i] +%= previa[i];
        return 1;
    }
    if (tipo == 0 or tipo > 4) return 0;
    switch (bpp) {
        inline 3, 4 => |n| pixeles(n, tipo, fila, previa, largo),
        else => return 0,
    }
    return 1;
}

inline fn pixeles(comptime n: usize, tipo: u32, fila: [*]u8, previa: [*]const u8, largo: usize) void {
    const U8 = @Vector(n, u8);
    const I16 = @Vector(n, i16);
    const uno: @Vector(n, u4) = @splat(1);
    var i: usize = 0;
    switch (tipo) {
        1 => {
            var a: U8 = @splat(0);
            while (i < largo) : (i += n) {
                a +%= @as(U8, fila[i..][0..n].*);
                fila[i..][0..n].* = a;
            }
        },
        3 => {
            var a: U8 = @splat(0);
            while (i < largo) : (i += n) {
                const b: U8 = previa[i..][0..n].*;
                const m = (@as(I16, a) + @as(I16, b)) >> uno;
                a = @as(U8, fila[i..][0..n].*) +% @as(U8, @intCast(m));
                fila[i..][0..n].* = a;
            }
        },
        else => {
            // Paeth: de la izquierda (a), la de arriba (b) y la diagonal (c),
            // la más cercana a a + b - c.
            var a: I16 = @splat(0);
            var c: I16 = @splat(0);
            while (i < largo) : (i += n) {
                const b: I16 = @as(U8, previa[i..][0..n].*);
                const pa: I16 = @intCast(@abs(b - c));
                const pb: I16 = @intCast(@abs(a - c));
                const pc: I16 = @intCast(@abs(a + b - c - c));
                const menor = @min(pc, @min(pa, pb));
                const bc = @select(i16, menor == pb, b, c);
                const p = @select(i16, menor == pa, a, bc);
                const v = @as(U8, fila[i..][0..n].*) +% @as(U8, @intCast(p));
                fila[i..][0..n].* = v;
                a = v;
                c = b;
            }
        },
    }
}

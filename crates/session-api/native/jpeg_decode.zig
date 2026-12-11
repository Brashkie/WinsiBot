// SPDX-License-Identifier: GPL-3.0-or-later
//! Los tres pasos de leer un JPEG que son aritmética pura (ver
//! src/media/jpeg_decode.rs): la DCT inversa, agrandar el croma y pasar a RGB.
//!
//! Todo en enteros, con las mismas operaciones que la versión de Rust: los
//! bytes que salen son los mismos, y un test lo comprueba.

const V = @Vector(8, i32);

inline fn n(x: i32) V {
    return @splat(x);
}

inline fn der(v: V, comptime k: u5) V {
    return v >> @as(@Vector(8, u5), @splat(k));
}

inline fn izq(v: V, comptime k: u5) V {
    return v << @as(@Vector(8, u5), @splat(k));
}

/// La DCT inversa de 8 puntos de libjpeg (`jidctint`), en 8 columnas a la vez.
inline fn pasada(c: [8]V, comptime corrimiento: u5) [8]V {
    const redondeo = n(1 << (corrimiento - 1));
    const z1 = (c[2] +% c[6]) *% n(4433);
    const t2 = z1 -% c[6] *% n(15137);
    const t3 = z1 +% c[2] *% n(6270);
    const t0 = izq(c[0] +% c[4], 13) +% redondeo;
    const t1 = izq(c[0] -% c[4], 13) +% redondeo;
    const a = [4]V{ t0 +% t3, t1 +% t2, t1 -% t2, t0 -% t3 };

    const p1 = (c[7] +% c[1]) *% n(-7373);
    const p2 = (c[5] +% c[3]) *% n(-20995);
    const q5 = (c[7] +% c[3] +% c[5] +% c[1]) *% n(9633);
    const p3 = (c[7] +% c[3]) *% n(-16069) +% q5;
    const p4 = (c[5] +% c[1]) *% n(-3196) +% q5;
    const b = [4]V{
        c[1] *% n(12299) +% p1 +% p4,
        c[3] *% n(25172) +% p2 +% p3,
        c[5] *% n(16819) +% p2 +% p4,
        c[7] *% n(2446) +% p1 +% p3,
    };
    var r: [8]V = undefined;
    inline for (0..4) |i| {
        r[i] = der(a[i] +% b[i], corrimiento);
        r[7 - i] = der(a[i] -% b[i], corrimiento);
    }
    return r;
}

inline fn trasponer(m: [8]V) [8]V {
    const lo = @Vector(8, i32){ 0, -1, 1, -2, 2, -3, 3, -4 };
    const hi = @Vector(8, i32){ 4, -5, 5, -6, 6, -7, 7, -8 };
    var a = m;
    inline for (0..3) |_| {
        var b: [8]V = undefined;
        inline for (0..4) |i| {
            b[2 * i] = @shuffle(i32, a[i], a[i + 4], lo);
            b[2 * i + 1] = @shuffle(i32, a[i], a[i + 4], hi);
        }
        a = b;
    }
    return a;
}

/// Un bloque: los 64 coeficientes por su cuantización, a 8×8 píxeles.
pub fn winsi_jpegd_idct(coef: [*]const i16, q: [*]const u16, dst: [*]u8, paso: usize) callconv(.C) void {
    var c: [8]V = undefined;
    inline for (0..8) |i| {
        const a: V = @as(@Vector(8, i16), coef[i * 8 ..][0..8].*);
        const b: V = @as(@Vector(8, u16), q[i * 8 ..][0..8].*);
        c[i] = a *% b;
    }
    const f = trasponer(pasada(trasponer(pasada(c, 11)), 18));
    inline for (0..8) |y| {
        const v = @min(@max(f[y] +% n(128), n(0)), n(255));
        dst[y * paso ..][0..8].* = @as(@Vector(8, u8), @intCast(v));
    }
}

/// La mitad alta de `a·k`, por canal: `pmulhw` en x86.
inline fn alta(comptime L: usize, a: @Vector(L, i16), k: i32) @Vector(L, i16) {
    const W = @Vector(L, i32);
    const p = @as(W, a) *% @as(W, @splat(k));
    return @truncate(p >> @as(@Vector(L, u5), @splat(16)));
}

/// `L` píxeles a R, G y B, en 16 bits con 4 de fracción: los coeficientes van
/// por 4096 y el croma por 256.
inline fn rgbDe(comptime L: usize, y: @Vector(L, u8), cb: @Vector(L, u8), cr: @Vector(L, u8)) [3]@Vector(L, u8) {
    const I = @Vector(L, i16);
    const cuatro: @Vector(L, u4) = @splat(4);
    const ocho: @Vector(L, u4) = @splat(8);
    const yy = (@as(I, y) << cuatro) + @as(I, @splat(8));
    const b = (@as(I, cb) - @as(I, @splat(128))) << ocho;
    const r = (@as(I, cr) - @as(I, @splat(128))) << ocho;
    const c = [3]I{
        yy + alta(L, r, 5743),
        yy - alta(L, b, 1410) - alta(L, r, 2925),
        yy + alta(L, b, 7258),
    };
    var s: [3]@Vector(L, u8) = undefined;
    inline for (0..3) |k| {
        s[k] = @intCast(@min(@max(c[k] >> cuatro, @as(I, @splat(0))), @as(I, @splat(255))));
    }
    return s;
}

/// YCbCr a RGB (`canales` = 3) o RGBA (4), `w` píxeles.
pub fn winsi_jpegd_color(y: [*]const u8, cb: [*]const u8, cr: [*]const u8, dst: [*]u8, w: usize, canales: usize) callconv(.C) void {
    const entre = comptime entrelazar();
    var i: usize = 0;
    while (i + 16 <= w) : (i += 16) {
        const rgb = rgbDe(16, y[i..][0..16].*, cb[i..][0..16].*, cr[i..][0..16].*);
        if (canales == 4) {
            const ff: @Vector(16, u8) = @splat(255);
            const rg: @Vector(16, u16) = @bitCast(@shuffle(u8, rgb[0], rgb[1], entre));
            const ba: @Vector(16, u16) = @bitCast(@shuffle(u8, rgb[2], ff, entre));
            dst[i * 4 ..][0..64].* = @bitCast(@shuffle(u16, rg, ba, entre));
        } else {
            // Los tres canales uno al lado del otro y repartidos de una vez.
            const rg: @Vector(32, u8) = @bitCast([2]@Vector(16, u8){ rgb[0], rgb[1] });
            const bb: @Vector(32, u8) = @bitCast([2]@Vector(16, u8){ rgb[2], rgb[2] });
            dst[i * 3 ..][0..48].* = @shuffle(u8, rg, bb, de3());
        }
    }
    while (i < w) : (i += 1) {
        const c = rgbDe(1, .{y[i]}, .{cb[i]}, .{cr[i]});
        inline for (0..3) |k| dst[i * canales + k] = c[k][0];
        if (canales == 4) dst[i * 4 + 3] = 255;
    }
}

fn de3() @Vector(48, i32) {
    var m: [48]i32 = undefined;
    for (0..16) |i| {
        m[i * 3] = i;
        m[i * 3 + 1] = 16 + i;
        m[i * 3 + 2] = ~@as(i32, i);
    }
    return m;
}

fn entrelazar() @Vector(32, i32) {
    var m: [32]i32 = undefined;
    for (0..16) |i| {
        m[i * 2] = i;
        m[i * 2 + 1] = ~@as(i32, i);
    }
    return m;
}

/// Una fila de croma al doble de ancho, pesando 3 a 1 con las vecinas
/// (`cerca` y `lejos`, las dos filas más próximas). `w`: el ancho del croma.
pub fn winsi_jpegd_doble(cerca: [*]const u8, lejos: [*]const u8, dst: [*]u8, w: usize) callconv(.C) void {
    const W = @Vector(16, u16);
    const t = struct {
        inline fn uno(a: [*]const u8, b: [*]const u8, i: usize) u16 {
            return 3 * @as(u16, a[i]) + b[i];
        }
        inline fn varios(a: [*]const u8, b: [*]const u8, i: usize) W {
            const x: W = @as(@Vector(16, u8), a[i..][0..16].*);
            const y: W = @as(@Vector(16, u8), b[i..][0..16].*);
            return x * @as(W, @splat(3)) + y;
        }
    };
    const cuatro: @Vector(16, u4) = @splat(4);
    var i: usize = 0;
    while (i < w) {
        if (i >= 1 and i + 17 <= w) {
            const c = t.varios(cerca, lejos, i) * @as(W, @splat(3));
            const a = (c + t.varios(cerca, lejos, i - 1) + @as(W, @splat(8))) >> cuatro;
            const b = (c + t.varios(cerca, lejos, i + 1) + @as(W, @splat(7))) >> cuatro;
            // Los pares en los bytes bajos y los impares en los altos.
            dst[i * 2 ..][0..32].* = @bitCast(a | (b << @as(@Vector(16, u4), @splat(8))));
            i += 16;
        } else {
            const c = t.uno(cerca, lejos, i) * 3;
            const a = t.uno(cerca, lejos, if (i == 0) 0 else i - 1);
            const b = t.uno(cerca, lejos, if (i + 1 == w) i else i + 1);
            dst[i * 2] = @intCast((c + a + 8) >> 4);
            dst[i * 2 + 1] = @intCast((c + b + 7) >> 4);
            i += 1;
        }
    }
}

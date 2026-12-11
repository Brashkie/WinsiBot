/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * raster.c — componer una fila de las tarjetas (ver src/media/raster.rs), en C.
 *
 * Lo que hace el 85 % del trabajo de dibujar una tarjeta: por cada píxel de
 * la fila, `fuente sobre destino` con la cobertura que calculó Rust.
 *
 *   v = color · k · 255 + destino · (1 − alfa · k)
 *
 * Un píxel RGBA es un vector de 4 flotantes (las extensiones de vectores de
 * clang: SSE2 en x86-64, NEON en ARM, sin cabeceras ni libc). Da lo mismo bit
 * a bit que la versión de Rust y la de Zig: las mismas operaciones en el
 * mismo orden, sin FMA (build.rs compila con -ffp-contract=off), y la misma
 * conversión (sumar ½, acotar a [0, 255] y truncar).
 */

#include <stddef.h>
#include <stdint.h>

typedef float v4f __attribute__((vector_size(16)));
typedef int v4i __attribute__((vector_size(16)));

static inline void mezclar(uint8_t *p, v4f c, float k) {
    float a = c[3] * k;
    float r = 1.0f - a;
    v4f vk = {k, k, k, k};
    v4f vr = {r, r, r, r};
    v4f d = {(float)p[0], (float)p[1], (float)p[2], (float)p[3]};
    v4f v = c * vk * (v4f){255.0f, 255.0f, 255.0f, 255.0f} + d * vr;
    v = v + (v4f){0.5f, 0.5f, 0.5f, 0.5f};
    v = __builtin_elementwise_max(v, (v4f){0.0f, 0.0f, 0.0f, 0.0f});
    v = __builtin_elementwise_min(v, (v4f){255.0f, 255.0f, 255.0f, 255.0f});
    v4i e = __builtin_convertvector(v, v4i);
    p[0] = (uint8_t)e[0];
    p[1] = (uint8_t)e[1];
    p[2] = (uint8_t)e[2];
    p[3] = (uint8_t)e[3];
}

/* Un color premultiplicado (0 a 1) sobre `n` píxeles. */
void winsi_raster_solido_c(const float *cob, size_t n, uint8_t *dst, const float *color) {
    v4f c = {color[0], color[1], color[2], color[3]};
    for (size_t i = 0; i < n; i++) {
        float k = cob[i];
        if (k <= 0.0f) continue;
        mezclar(dst + i * 4, c, k);
    }
}

/* Un degradado: el píxel i toma el color `lut[t·255 + ½]`, con
 * t = t0 + i·dt acotado a [0, 1]; `lut`, 256 colores premultiplicados. */
void winsi_raster_lut_c(const float *cob, size_t n, uint8_t *dst, const float *lut, float t0, float dt) {
    for (size_t i = 0; i < n; i++) {
        float k = cob[i];
        if (k <= 0.0f) continue;
        float t = t0 + (float)i * dt;
        t = t < 0.0f ? 0.0f : (t > 1.0f ? 1.0f : t);
        const float *c = lut + (size_t)(t * 255.0f + 0.5f) * 4;
        mezclar(dst + i * 4, (v4f){c[0], c[1], c[2], c[3]}, k);
    }
}

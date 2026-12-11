/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * inflate.c — el bucle de símbolos de inflate (ver src/media/zlib.rs), en C.
 *
 * Hace lo común y nada más: mientras queden 8 bytes de entrada y lugar de
 * sobra en la salida, símbolos que entran en las tablas. Ante cualquier otra
 * cosa —un código largo, el final de los datos, una distancia inválida— deja
 * todo como estaba antes de ese símbolo y vuelve, y lo resuelve Rust, que es
 * el que sabe de errores. Así los chequeos viven en un solo lugar.
 *
 * Una entrada de tabla, de a 32 bits:
 *   0-4   bits del código (0: no entra en la tabla)
 *   5-8   bits extra
 *   9     es un literal
 *   10    es el fin del bloque
 *   16-31 el literal, o la base del largo o de la distancia
 *
 * Sin libc, como jpeg.c.
 */

#include <stddef.h>
#include <stdint.h>

#define LITERAL (1u << 9)
#define FIN (1u << 10)
#define BITS_LIT 12
#define BITS_DIST 10
/* Lo más que escribe una vuelta: 3 literales, una copia de 258 y lo que se
 * pasa por copiar de a 8. */
#define MARGEN 288

static inline uint64_t leer8(const uint8_t *p) {
    uint64_t v;
    __builtin_memcpy(&v, p, 8);
    return v;
}

static inline void copiar8(uint8_t *a, const uint8_t *de) {
    uint64_t v;
    __builtin_memcpy(&v, de, 8);
    __builtin_memcpy(a, &v, 8);
}

/* 1 si terminó el bloque; 0 si el próximo símbolo lo tiene que ver Rust. */
uint32_t winsi_inflate_bloque(const uint8_t *d, size_t largo, size_t *pos_, uint64_t *buf_,
                              uint32_t *n_, const uint32_t *lit, const uint32_t *dist,
                              uint8_t *out, size_t *o_, size_t cap) {
    size_t pos = *pos_, o = *o_;
    uint64_t buf = *buf_;
    uint32_t n = *n_, fin = 0;

#define LLENAR()                                                                                   \
    do {                                                                                           \
        buf |= leer8(d + pos) << n;                                                                \
        pos += (63 - n) >> 3;                                                                      \
        n |= 56;                                                                                   \
    } while (0)
#define GASTAR(k)                                                                                  \
    do {                                                                                           \
        buf >>= (k);                                                                               \
        n -= (k);                                                                                  \
    } while (0)

    /* Dos recargas por vuelta, de hasta 8 bytes. */
    while (pos + 16 <= largo && o + MARGEN <= cap) {
        LLENAR();
        uint32_t e = lit[buf & ((1u << BITS_LIT) - 1)];
        if (e & LITERAL) {
            GASTAR(e & 31);
            out[o++] = (uint8_t)(e >> 16);
            e = lit[buf & ((1u << BITS_LIT) - 1)];
            if (e & LITERAL) {
                GASTAR(e & 31);
                out[o++] = (uint8_t)(e >> 16);
                e = lit[buf & ((1u << BITS_LIT) - 1)];
                if (e & LITERAL) {
                    GASTAR(e & 31);
                    out[o++] = (uint8_t)(e >> 16);
                    continue;
                }
            }
        }
        /* Quedan 20 bits o más: alcanza para el código (12) y su extra (5). */
        const uint64_t buf0 = buf;
        const uint32_t n0 = n;
        const size_t pos0 = pos;
        if ((e & 31) == 0) break;
        GASTAR(e & 31);
        if (e & FIN) {
            fin = 1;
            break;
        }
        const uint32_t xl = e >> 5 & 15;
        size_t l = (e >> 16) + (size_t)(buf & ((1u << xl) - 1));
        GASTAR(xl);
        LLENAR();
        e = dist[buf & ((1u << BITS_DIST) - 1)];
        const uint32_t xd = e >> 5 & 15;
        const uint32_t de = e & 31;
        const size_t dd = (e >> 16) + (size_t)(buf >> de & ((1u << xd) - 1));
        if (de == 0 || dd > o) {
            buf = buf0;
            n = n0;
            pos = pos0;
            break;
        }
        GASTAR(de + xd);

        uint8_t *a = out + o;
        uint8_t *const hasta = a + l;
        o += l;
        size_t paso = dd;
        if (dd < 8) {
            /* El patrón es más corto que una palabra: se arma de a un byte
             * hasta tener 8 o más, y desde ahí se copia a esa distancia. */
            paso = dd * (7 / dd + 1);
            for (size_t i = 0; i < paso; i++) a[i] = a[i - dd];
            a += paso;
        }
        while (a < hasta) {
            copiar8(a, a - paso);
            a += 8;
        }
    }
    *pos_ = pos;
    *n_ = n;
    *buf_ = buf & ((1ull << n) - 1);
    *o_ = o;
    return fin;
}

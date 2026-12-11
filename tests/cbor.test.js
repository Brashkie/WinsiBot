// El CBOR propio (src/lib/storage/cbor.ts), que reemplaza a cbor-x en auth/.
import { describe, expect, it } from 'vitest'
import { decode, encode } from '../src/lib/storage/cbor.ts'

// Lo escribió cbor-x 1.6.4 con
//   { a: Buffer [1,2], u: Uint8Array [3], n: 2**40, f: 1.5, neg: -300, s: 'ñ',
//     nul: null, und: undefined, t: true, arr: [1, { b: 'c' }], vacio: {} }
// Las sesiones de antes de la 9.6 están escritas así: mapas con largo de 16
// bits, Uint8Array con el tag 64 y enteros grandes en float64.
const DE_CBOR_X =
  'b9000b61614201026175d8404103616efb42700000000000006166fb3ff8000000000000636e656739012b617362c3b1636e756cf663756e64f76174f5636172728201b900016162616365766163696fb90000'

describe('cbor', () => {
  it('lee lo que escribió cbor-x, con los mismos tipos', () => {
    const v = decode(Buffer.from(DE_CBOR_X, 'hex'))
    expect(Buffer.isBuffer(v.a)).toBe(true)
    expect([...v.a]).toEqual([1, 2])
    expect(v.u).toBeInstanceOf(Uint8Array)
    expect(Buffer.isBuffer(v.u)).toBe(false)
    expect([...v.u]).toEqual([3])
    expect(v).toMatchObject({ n: 2 ** 40, f: 1.5, neg: -300, s: 'ñ', nul: null, t: true, arr: [1, { b: 'c' }], vacio: {} })
    expect('und' in v && v.und === undefined).toBe(true)
  })

  it('ida y vuelta, con los mismos tipos', () => {
    const dato = {
      clave: Buffer.from('ab', 'hex'),
      u8: new Uint8Array([9, 8]),
      enteros: [0, 23, 24, 255, 256, 65535, 65536, 2 ** 32 - 1, 2 ** 32, -1, -24, -25, -(2 ** 32), Number.MAX_SAFE_INTEGER],
      reales: [0.5, -1.25, 1e300, Number.NaN, Number.POSITIVE_INFINITY],
      texto: 'x'.repeat(70000),
      emoji: 'ñandú 😀',
      anidado: { a: { b: { c: [null, undefined, false] } } },
      grande: 18446744073709551615n,
    }
    const v = decode(encode(dato))
    expect(Buffer.isBuffer(v.clave)).toBe(true)
    expect(v.u8).toBeInstanceOf(Uint8Array)
    expect(Buffer.isBuffer(v.u8)).toBe(false)
    expect(v.enteros).toEqual(dato.enteros)
    expect(v.reales).toEqual(dato.reales)
    expect(v.texto).toBe(dato.texto)
    expect(v.emoji).toBe(dato.emoji)
    expect(v.anidado).toEqual(dato.anidado)
    expect(v.grande).toBe(2 ** 64)
  })

  it('largos indefinidos y media precisión, que cbor-x no escribe pero son CBOR', () => {
    // {_ "a": [_ 1, 2], "b": (_ h'01', h'02')} y 1.5 en f16
    expect(decode(Buffer.from('bf6161 9f0102ff 6162 5f41014102ff ff'.replace(/ /g, ''), 'hex'))).toEqual({
      a: [1, 2],
      b: Buffer.from([1, 2]),
    })
    expect(decode(Buffer.from('f93e00', 'hex'))).toBe(1.5)
  })

  it('un archivo cortado lanza en vez de devolver algo a medias', () => {
    const b = encode({ creds: Buffer.alloc(32, 1) })
    expect(() => decode(b.subarray(0, b.length - 5))).toThrow(/termina a la mitad/)
  })

  it('__proto__ queda como dato, no cambia el prototipo', () => {
    const v = decode(encode(JSON.parse('{"__proto__": {"x": 1}}')))
    expect(Object.getPrototypeOf(v)).toBe(Object.prototype)
    expect(v.x).toBeUndefined()
  })
})

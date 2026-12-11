// El estado de los módulos en data/state.aof (src/lib/storage/jsonFile.ts): lo que se
// guarda vuelve igual, y un JSON suelto de antes de la 9.6 se lee sin tocarlo
// y pasa al log en el primer guardado.
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { describe, expect, it, vi } from 'vitest'

vi.mock('@core/logger.js', () => ({ logger: { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} } }))

const { leerJson, guardarJson, esObjeto } = await import('../src/lib/storage/jsonFile.ts')
const dir = mkdtempSync(join(tmpdir(), 'winsi-json-'))

describe('estado', () => {
  it('lo que se guarda vuelve igual', () => {
    const ruta = join(dir, 'ida.json')
    const dato = { a: 1, lista: [1, 'dos', { tres: true }], nada: null, texto: 'ñandú 😀', grande: 2 ** 40, real: 1.5 }
    expect(guardarJson(ruta, dato)).toBe(true)
    expect(leerJson(ruta, {}, esObjeto)).toEqual(dato)
    // Y lo último que se guardó gana.
    guardarJson(ruta, { a: 2 })
    expect(leerJson(ruta, {}, esObjeto)).toEqual({ a: 2 })
  })

  it('sin nada guardado, el valor por defecto', () => {
    expect(leerJson(join(dir, 'no-existe.json'), [], Array.isArray)).toEqual([])
  })

  it('un JSON de antes de la 9.6: leerlo no toca nada, guardar lo migra', () => {
    const ruta = join(dir, 'viejo.json')
    writeFileSync(ruta, JSON.stringify([{ id: 1 }, { id: 2 }]))
    // Leer (como al armar el manifiesto en el build) no escribe en data/.
    expect(leerJson(ruta, [], Array.isArray)).toEqual([{ id: 1 }, { id: 2 }])
    expect(existsSync(ruta)).toBe(true)
    expect(existsSync(`${ruta}.migrado`)).toBe(false)
    // El primer guardado lo pasa al log y el viejo queda como .migrado.
    guardarJson(ruta, [{ id: 1 }, { id: 2 }, { id: 3 }])
    expect(existsSync(ruta)).toBe(false)
    expect(JSON.parse(readFileSync(`${ruta}.migrado`, 'utf8'))).toEqual([{ id: 1 }, { id: 2 }])
    expect(leerJson(ruta, [], Array.isArray)).toEqual([{ id: 1 }, { id: 2 }, { id: 3 }])
  })

  it('un JSON viejo que no pasa la validación no se migra ni se toca', () => {
    const ruta = join(dir, 'raro.json')
    writeFileSync(ruta, '"no soy un objeto"')
    expect(leerJson(ruta, { vacio: true }, esObjeto)).toEqual({ vacio: true })
    expect(existsSync(ruta)).toBe(true)
  })

  it('lo guardado que no pasa la validación da el valor por defecto', () => {
    const ruta = join(dir, 'cambio.json')
    guardarJson(ruta, [1, 2])
    expect(leerJson(ruta, {}, esObjeto)).toEqual({})
  })
})

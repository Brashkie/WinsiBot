// El estado de los módulos del bot (recordatorios, subastas, raid, mazmorra,
// cumpleaños, portafolio…), guardado en un solo log de strenor.
//
// Hasta la 9.5 cada módulo era un JSON suelto en data/, reescrito entero en
// cada guardado: escribir aparte y renombrar, para que un corte no lo dejara a
// medias. Eran una docena de archivos y tres llamadas al sistema por guardado.
// Ahora cada uno es una clave de `data/state.aof`: guardar es agregar un
// registro al final del log —con CRC, así que un corte deja el último
// registro roto y el resto entero, y strenor lo descarta al abrir—, y cuando
// el log crece se compacta. La forma de llamarlo no cambió: `leerJson` y
// `guardarJson` con la ruta de siempre, que da el nombre de la clave.
//
// Migración: mientras un módulo no esté en el log, leer usa su JSON viejo, sin
// escribir nada (el build importa los comandos para armar el manifiesto, y
// eso no debe tocar data/). El primer guardado lo pasa al log y el JSON queda
// como `.migrado` (no se borra).
//
// En los tests (vitest), el log va a una carpeta temporal: un test nunca
// escribe en los datos de verdad.

import { existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, join } from 'node:path'
import { Strenor } from 'strenor'
import { logger } from '@core/logger.js'

/** La ruta de un archivo de data/. Da el nombre de la clave. */
export const enData = (nombre: string) => join(process.cwd(), 'data', nombre)

// Compactar cuando el log pasa de esto: cada guardado agrega el estado entero
// del módulo, y la mayoría pesa unos KB.
const COMPACTAR_DESDE = 4 * 1024 * 1024

let base: Strenor | null = null
let dirBase: string | null = null

const carpeta = () =>
  (dirBase ??= process.env.VITEST ? mkdtempSync(join(tmpdir(), 'winsi-estado-')) : join(process.cwd(), 'data'))

function estado(): Strenor {
  if (base) return base
  const dir = carpeta()
  mkdirSync(dir, { recursive: true })
  base = new Strenor({ aof: join(dir, 'state.aof'), fsync: false })
  if (base.recovery?.truncated) logger.warn('estado: el último registro estaba cortado y se descartó')
  if (base.aofSize() > COMPACTAR_DESDE) base.compact()
  process.once('exit', () => base?.close())
  return base
}

const claveDe = (ruta: string) => `json:${basename(ruta)}`

// Para leer no se abre (ni se crea) el log si todavía no existe.
const paraLeer = (): Strenor | null => base ?? (existsSync(join(carpeta(), 'state.aof')) ? estado() : null)

// Los JSON viejos ya pasados al log en esta corrida: renombrar una sola vez.
const migrados = new Set<string>()

/**
 * El contenido, o `porDefecto` si no hay nada o `valido` lo rechaza (de otra
 * versión, o editado a mano).
 */
export function leerJson<T>(ruta: string, porDefecto: T, valido: (v: unknown) => boolean = () => true): T {
  const db = paraLeer()
  const clave = claveDe(ruta)
  if (db?.exists(clave)) {
    const v = db.get(clave)
    return valido(v) ? (v as T) : porDefecto
  }
  // Todavía en un JSON suelto, de antes de la 9.6: se lee de ahí, y el
  // primer guardado lo pasa al log.
  let viejo: unknown
  try {
    viejo = JSON.parse(readFileSync(ruta, 'utf-8'))
  } catch {
    return porDefecto
  }
  return valido(viejo) ? (viejo as T) : porDefecto
}

function retirarViejo(ruta: string): void {
  if (migrados.has(ruta)) return
  migrados.add(ruta)
  if (!existsSync(ruta)) return
  try {
    renameSync(ruta, `${ruta}.migrado`)
    logger.info({ archivo: basename(ruta) }, 'estado: JSON pasado a data/state.aof (queda como .migrado)')
  } catch (err) {
    logger.warn({ err, ruta }, 'estado: guardado en el log, pero el JSON viejo no se pudo renombrar')
  }
}

/** Guarda de una vez. Un error se anota y no corta a quien llama. */
export function guardarJson(ruta: string, datos: unknown): boolean {
  try {
    const db = estado()
    db.set(claveDe(ruta), datos)
    retirarViejo(ruta)
    if (db.aofSize() > COMPACTAR_DESDE) db.compact()
    return true
  } catch (err) {
    logger.warn({ err, ruta }, 'no se pudo guardar')
    return false
  }
}

export const esObjeto = (v: unknown) => !!v && typeof v === 'object' && !Array.isArray(v)

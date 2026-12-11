// Qué ffmpeg corresponde a cada máquina y que uno con otra suma no pase (ver
// scripts/fetch_ffmpeg.js). Sin red: la descarga de verdad se probó a mano.
import { gzipSync } from 'node:zlib'
import { describe, expect, it } from 'vitest'
import { plataforma, verificar } from '../scripts/fetch_ffmpeg.js'

describe('fetch_ffmpeg', () => {
  it('la plataforma de la release, y nada en Termux', () => {
    expect(plataforma('win32', 'x64', undefined)).toBe('win32-x64')
    expect(plataforma('linux', 'x64', undefined)).toBe('linux-x64')
    expect(plataforma('linux', 'arm64', undefined)).toBe('linux-arm64')
    expect(plataforma('darwin', 'arm64', undefined)).toBe('darwin-arm64')
    expect(plataforma('android', 'arm64', undefined)).toBe(null)
    expect(plataforma('linux', 'arm64', '/data/data/com.termux/files/usr')).toBe(null)
    expect(plataforma('win32', 'arm64', undefined)).toBe(null)
    expect(plataforma('linux', 'riscv64', undefined)).toBe(null)
  })

  it('un .gz con otra suma no se descomprime ni se usa', () => {
    expect(() => verificar('linux-x64', gzipSync(Buffer.from('no soy ffmpeg')))).toThrow(/checksum del .gz/)
  })
})

// cbor.ts — CBOR (RFC 8949) propio, para los archivos de sesión de auth/.
//
// Reemplaza a cbor-x. Lee todo lo que cbor-x escribió en las sesiones que ya
// existen —mapas, bytes (Buffer), Uint8Array con el tag 64, enteros, float64,
// null, undefined— y escribe lo mismo, así que una sesión no nota el cambio.
// Solo lo que guarda Baileys: objetos planos, arrays, bytes, texto, números,
// booleanos, null y undefined. Lo demás (Map, Date, clases con métodos)
// se guarda por sus propiedades propias, como hacía cbor-x con estos datos.

const TAG_UINT8ARRAY = 64

// ── Codificar ───────────────────────────────────────────────────────────────

class Escritor {
  buf = Buffer.allocUnsafe(1024)
  n = 0

  private lugar(k: number): void {
    if (this.n + k <= this.buf.length) return
    const nuevo = Buffer.allocUnsafe(Math.max(this.buf.length * 2, this.n + k))
    this.buf.copy(nuevo, 0, 0, this.n)
    this.buf = nuevo
  }

  cabecera(mayor: number, v: number): void {
    const m = mayor << 5
    this.lugar(9)
    if (v < 24) this.buf[this.n++] = m | v
    else if (v < 0x100) {
      this.buf[this.n++] = m | 24
      this.buf[this.n++] = v
    } else if (v < 0x10000) {
      this.buf[this.n++] = m | 25
      this.buf.writeUInt16BE(v, this.n)
      this.n += 2
    } else if (v < 0x100000000) {
      this.buf[this.n++] = m | 26
      this.buf.writeUInt32BE(v, this.n)
      this.n += 4
    } else {
      this.buf[this.n++] = m | 27
      this.buf.writeBigUInt64BE(BigInt(v), this.n)
      this.n += 8
    }
  }

  bytes(b: Uint8Array): void {
    this.lugar(b.length)
    this.buf.set(b, this.n)
    this.n += b.length
  }

  byte(b: number): void {
    this.lugar(1)
    this.buf[this.n++] = b
  }

  entero64(mayor: number, v: bigint): void {
    this.lugar(9)
    this.buf[this.n++] = (mayor << 5) | 27
    this.buf.writeBigUInt64BE(v, this.n)
    this.n += 8
  }

  float64(x: number): void {
    this.lugar(9)
    this.buf[this.n++] = 0xfb
    this.buf.writeDoubleBE(x, this.n)
    this.n += 8
  }
}

function escribir(w: Escritor, v: unknown): void {
  switch (typeof v) {
    case 'string': {
      const b = Buffer.from(v, 'utf8')
      w.cabecera(3, b.length)
      w.bytes(b)
      return
    }
    case 'number':
      // Enteros hasta 32 bits como enteros; lo demás en float64, como cbor-x.
      if (Number.isInteger(v) && Math.abs(v) <= 0xffffffff) {
        if (v >= 0 && !Object.is(v, -0)) w.cabecera(0, v)
        else if (v < 0) w.cabecera(1, -1 - v)
        else w.float64(v)
      } else w.float64(v)
      return
    case 'boolean':
      w.byte(v ? 0xf5 : 0xf4)
      return
    case 'undefined':
      w.byte(0xf7)
      return
    case 'bigint':
      // Como cbor-x: un entero de 64 bits.
      if (v >= 0n && v < 2n ** 64n) w.entero64(0, v)
      else if (v < 0n && v >= -(2n ** 64n)) w.entero64(1, -1n - v)
      else throw new Error('cbor: bigint fuera de rango')
      return
    case 'object': {
      if (v === null) {
        w.byte(0xf6)
        return
      }
      if (Buffer.isBuffer(v)) {
        w.cabecera(2, v.length)
        w.bytes(v)
        return
      }
      if (v instanceof Uint8Array) {
        w.cabecera(6, TAG_UINT8ARRAY)
        w.cabecera(2, v.length)
        w.bytes(v)
        return
      }
      if (Array.isArray(v)) {
        w.cabecera(4, v.length)
        for (const x of v) escribir(w, x)
        return
      }
      const claves = Object.keys(v)
      w.cabecera(5, claves.length)
      for (const k of claves) {
        escribir(w, k)
        escribir(w, (v as Record<string, unknown>)[k])
      }
      return
    }
    default:
      // Funciones y símbolos: cbor-x los guarda como undefined.
      w.byte(0xf7)
  }
}

export function encode(v: unknown): Buffer {
  const w = new Escritor()
  escribir(w, v)
  return w.buf.subarray(0, w.n)
}

// ── Decodificar ─────────────────────────────────────────────────────────────

const FIN = Symbol('fin') // el 0xff que cierra un largo indefinido

class Lector {
  i = 0
  constructor(readonly buf: Buffer) {}

  private necesito(k: number): void {
    if (this.i + k > this.buf.length) throw new Error('cbor: el archivo termina a la mitad')
  }

  /** El argumento de la cabecera; -1 si es de largo indefinido. */
  argumento(ai: number): number {
    if (ai < 24) return ai
    if (ai === 31) return -1
    let v: number
    if (ai === 24) {
      this.necesito(1)
      v = this.buf[this.i]!
      this.i += 1
    } else if (ai === 25) {
      this.necesito(2)
      v = this.buf.readUInt16BE(this.i)
      this.i += 2
    } else if (ai === 26) {
      this.necesito(4)
      v = this.buf.readUInt32BE(this.i)
      this.i += 4
    } else if (ai === 27) {
      this.necesito(8)
      v = Number(this.buf.readBigUInt64BE(this.i))
      this.i += 8
    } else throw new Error(`cbor: cabecera inválida (${ai})`)
    return v
  }

  trozo(largo: number): Buffer {
    this.necesito(largo)
    const b = this.buf.subarray(this.i, this.i + largo)
    this.i += largo
    return b
  }

  /** Bytes o texto, también en trozos (largo indefinido). */
  cadena(mayor: number, largo: number): Buffer {
    // Sin copiar: cada archivo de auth/ se lee entero, recién descifrado, y
    // nadie más lo toca. Son KB: atarlos a sus bytes no cuesta nada.
    if (largo >= 0) return this.trozo(largo)
    const partes: Buffer[] = []
    for (;;) {
      const v = this.valor()
      if (v === FIN) break
      partes.push(mayor === 3 ? Buffer.from(v as string, 'utf8') : (v as Buffer))
    }
    return Buffer.concat(partes)
  }

  valor(): unknown {
    this.necesito(1)
    const ib = this.buf[this.i++]!
    const mayor = ib >> 5
    const ai = ib & 31
    switch (mayor) {
      case 0:
        return this.argumento(ai)
      case 1:
        return -1 - this.argumento(ai)
      case 2:
        return this.cadena(2, this.argumento(ai))
      case 3: {
        const n = this.argumento(ai)
        if (n < 0) return this.cadena(3, n).toString('utf8')
        this.necesito(n)
        const ini = this.i
        this.i += n
        // Las claves son casi siempre ASCII cortas: armarlas a mano evita
        // la llamada a C++ de toString.
        if (n < 32) {
          let t = ''
          for (let k = ini; k < ini + n; k++) {
            const c = this.buf[k]!
            if (c >= 0x80) return this.buf.toString('utf8', ini, ini + n)
            t += String.fromCharCode(c)
          }
          return t
        }
        return this.buf.toString('utf8', ini, ini + n)
      }
      case 4: {
        const n = this.argumento(ai)
        const a: unknown[] = []
        if (n >= 0) for (let k = 0; k < n; k++) a.push(this.valor())
        else for (let v = this.valor(); v !== FIN; v = this.valor()) a.push(v)
        return a
      }
      case 5: {
        const n = this.argumento(ai)
        const o: Record<string, unknown> = {}
        for (let k = 0; n < 0 || k < n; k++) {
          const clave = this.valor()
          if (clave === FIN && n < 0) break
          const v = this.valor()
          // Como JSON.parse: `__proto__` queda como propiedad común.
          if (clave === '__proto__') Object.defineProperty(o, clave, { value: v, enumerable: true, writable: true, configurable: true })
          else o[typeof clave === 'string' ? clave : String(clave)] = v
        }
        return o
      }
      case 6: {
        const tag = this.argumento(ai)
        const v = this.valor()
        if (tag === TAG_UINT8ARRAY && Buffer.isBuffer(v)) return new Uint8Array(v.buffer, v.byteOffset, v.length)
        return v // otro tag: el valor tal cual
      }
      default:
        switch (ai) {
          case 20: return false
          case 21: return true
          case 22: return null
          case 23: return undefined
          case 25: {
            const b = this.trozo(2)
            return mediaPrecision(b.readUInt16BE(0))
          }
          case 26: return this.trozo(4).readFloatBE(0)
          case 27: return this.trozo(8).readDoubleBE(0)
          case 31: return FIN
          default:
            if (ai < 24) return undefined // valor simple sin significado
            throw new Error(`cbor: valor simple inválido (${ai})`)
        }
    }
  }
}

function mediaPrecision(h: number): number {
  const exp = (h >> 10) & 0x1f
  const man = h & 0x3ff
  const signo = h & 0x8000 ? -1 : 1
  if (exp === 0) return signo * 2 ** -14 * (man / 1024)
  if (exp === 31) return man ? Number.NaN : signo * Number.POSITIVE_INFINITY
  return signo * 2 ** (exp - 15) * (1 + man / 1024)
}

export function decode(datos: Uint8Array): any {
  const buf = Buffer.isBuffer(datos) ? datos : Buffer.from(datos.buffer, datos.byteOffset, datos.length)
  const r = new Lector(buf)
  const v = r.valor()
  if (v === FIN) throw new Error('cbor: 0xff suelto')
  return v
}

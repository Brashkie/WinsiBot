// http.ts — el enrutador propio del panel, sobre node:http.
//
// Reemplaza a hono + @hono/node-server, de los que el panel usaba poco: rutas
// con `:param`, middlewares, cookies, JSON, un formulario con archivo y los
// estáticos de web/dist. Mantiene la forma de Hono que usaban las rutas
// (`c.json`, `c.req.param`, `c.set`/`c.get`, `next()`), así que cambiar de
// enrutador no tocó ninguna.

import { createReadStream } from 'node:fs'
import { stat } from 'node:fs/promises'
import { createServer, type IncomingMessage, type Server, type ServerResponse } from 'node:http'
import { extname, join, normalize, sep } from 'node:path'

export interface Respuesta {
  status: number
  headers: Record<string, string>
  body: string | Buffer | null
  /** Un archivo que se manda por partes en vez de leerlo entero. */
  archivo?: string
}

export type Next = () => Promise<Respuesta | undefined>
export type Handler = (c: Context, next: Next) => Respuesta | undefined | Promise<Respuesta | undefined>

// Más que esto no lo manda nadie al panel: la foto o el video de un sub-bot
// (20 MB, con el margen del multipart).
const MAX_CUERPO = 21 * 1024 * 1024

export class Context {
  private valores = new Map<string, unknown>()
  private cuerpo: Promise<Buffer> | null = null
  readonly cookiesSalida: string[] = []
  readonly req: {
    param: (nombre: string) => string
    header: (nombre: string) => string | undefined
    json: () => Promise<unknown>
    formData: () => Promise<FormData>
    method: string
    path: string
  }

  constructor(
    readonly raw: IncomingMessage,
    path: string,
    private params: Record<string, string>,
  ) {
    this.req = {
      param: (n) => this.params[n] ?? '',
      header: (n) => {
        const v = raw.headers[n.toLowerCase()]
        return Array.isArray(v) ? v.join(', ') : v
      },
      json: async () => JSON.parse((await this.leerCuerpo()).toString('utf8')),
      formData: async () => {
        const datos = await this.leerCuerpo()
        // El multipart lo lee el Request que ya trae Node: sin parser propio
        // ni dependencias.
        return new Request('http://panel/', {
          method: 'POST',
          headers: { 'content-type': String(raw.headers['content-type'] ?? '') },
          // Un Buffer es un BodyInit válido; los tipos de DOM piden ArrayBuffer.
          body: datos as unknown as BodyInit,
        }).formData()
      },
      method: raw.method ?? 'GET',
      path,
    }
  }

  /** @internal Para el enrutador: los parámetros cambian según la ruta que corre. */
  conParams(params: Record<string, string>): this {
    this.params = params
    return this
  }

  private leerCuerpo(): Promise<Buffer> {
    this.cuerpo ??= new Promise((resolve, reject) => {
      const partes: Buffer[] = []
      let largo = 0
      this.raw.on('data', (c: Buffer) => {
        largo += c.length
        if (largo > MAX_CUERPO) {
          reject(new Error('cuerpo demasiado grande'))
          this.raw.destroy()
          return
        }
        partes.push(c)
      })
      this.raw.on('end', () => resolve(Buffer.concat(partes)))
      this.raw.on('error', reject)
    })
    return this.cuerpo
  }

  set(clave: string, valor: unknown): void {
    this.valores.set(clave, valor)
  }
  get(clave: string): unknown {
    return this.valores.get(clave)
  }

  json(datos: unknown, status = 200): Respuesta {
    return { status, headers: { 'content-type': 'application/json; charset=utf-8' }, body: JSON.stringify(datos) }
  }
  text(texto: string, status = 200): Respuesta {
    return { status, headers: { 'content-type': 'text/plain; charset=utf-8' }, body: texto }
  }
  html(texto: string, status = 200): Respuesta {
    return { status, headers: { 'content-type': 'text/html; charset=utf-8' }, body: texto }
  }
}

// ── Cookies ─────────────────────────────────────────────────────────────────

export interface OpcionesCookie {
  httpOnly?: boolean
  secure?: boolean
  sameSite?: 'Strict' | 'Lax' | 'None'
  path?: string
  maxAge?: number
}

export function getCookie(c: Context, nombre: string): string | undefined {
  for (const parte of String(c.raw.headers.cookie ?? '').split(';')) {
    const i = parte.indexOf('=')
    if (i < 0 || parte.slice(0, i).trim() !== nombre) continue
    try {
      return decodeURIComponent(parte.slice(i + 1).trim())
    } catch {
      return undefined
    }
  }
  return undefined
}

export function setCookie(c: Context, nombre: string, valor: string, o: OpcionesCookie = {}): void {
  let s = `${nombre}=${encodeURIComponent(valor)}`
  if (o.maxAge !== undefined) s += `; Max-Age=${Math.floor(o.maxAge)}`
  s += `; Path=${o.path ?? '/'}`
  if (o.httpOnly) s += '; HttpOnly'
  if (o.secure) s += '; Secure'
  if (o.sameSite) s += `; SameSite=${o.sameSite}`
  c.cookiesSalida.push(s)
}

export function deleteCookie(c: Context, nombre: string, o: Pick<OpcionesCookie, 'path'> = {}): void {
  setCookie(c, nombre, '', { maxAge: 0, ...(o.path ? { path: o.path } : {}) })
}

// ── Rutas ───────────────────────────────────────────────────────────────────

interface Ruta {
  metodo: string | null // null: cualquiera (los `use`)
  segmentos: string[]
  handlers: Handler[]
}

function partir(path: string): string[] {
  return path.split('/').filter(Boolean)
}

function coincide(segmentos: string[], partes: string[]): Record<string, string> | null {
  const params: Record<string, string> = {}
  for (let i = 0; i < segmentos.length; i++) {
    const s = segmentos[i]!
    if (s === '*' && i === segmentos.length - 1) return params
    const p = partes[i]
    if (p === undefined) return null
    if (s[0] === ':') {
      try {
        params[s.slice(1)] = decodeURIComponent(p)
      } catch {
        return null
      }
    } else if (s !== p) return null
  }
  return segmentos.length === partes.length ? params : null
}

export class Router {
  readonly rutas: Ruta[] = []

  private agregar(metodo: string | null, path: string, handlers: Handler[]): this {
    this.rutas.push({ metodo, segmentos: partir(path), handlers })
    return this
  }
  get(path: string, ...h: Handler[]) { return this.agregar('GET', path, h) }
  post(path: string, ...h: Handler[]) { return this.agregar('POST', path, h) }
  put(path: string, ...h: Handler[]) { return this.agregar('PUT', path, h) }
  patch(path: string, ...h: Handler[]) { return this.agregar('PATCH', path, h) }
  delete(path: string, ...h: Handler[]) { return this.agregar('DELETE', path, h) }
  use(path: string, ...h: Handler[]) { return this.agregar(null, path, h) }

  /** Monta las rutas de `sub` debajo de `prefijo`. */
  route(prefijo: string, sub: Router): this {
    for (const r of sub.rutas) this.rutas.push({ ...r, segmentos: [...partir(prefijo), ...r.segmentos] })
    return this
  }

  /** Corre en orden los handlers de las rutas que coinciden, como Hono. */
  async atender(req: IncomingMessage): Promise<{ c: Context; r: Respuesta }> {
    const url = new URL(req.url ?? '/', 'http://panel')
    const metodo = req.method === 'HEAD' ? 'GET' : (req.method ?? 'GET')
    const partes = partir(url.pathname)
    const cadena: Array<{ h: Handler; params: Record<string, string> }> = []
    for (const r of this.rutas) {
      if (r.metodo && r.metodo !== metodo) continue
      const params = coincide(r.segmentos, partes)
      if (params) for (const h of r.handlers) cadena.push({ h, params })
    }
    const c = new Context(req, url.pathname, {})
    const correr = async (i: number): Promise<Respuesta | undefined> => {
      const paso = cadena[i]
      if (!paso) return undefined
      const r = await paso.h(c.conParams(paso.params), () => correr(i + 1))
      return r ?? undefined
    }
    const r = (await correr(0)) ?? c.json({ error: 'No encontrado' }, 404)
    return { c, r }
  }
}

// ── Estáticos ───────────────────────────────────────────────────────────────

const TIPOS: Record<string, string> = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.webp': 'image/webp',
  '.gif': 'image/gif',
  '.ico': 'image/x-icon',
  '.woff': 'font/woff',
  '.woff2': 'font/woff2',
  '.txt': 'text/plain; charset=utf-8',
  '.map': 'application/json; charset=utf-8',
}

/** Los archivos de `raiz`; si no hay uno con ese nombre, sigue a la próxima ruta. */
export function serveStatic(raiz: string): Handler {
  const base = normalize(raiz)
  return async (c, next) => {
    if (c.req.method !== 'GET' && c.req.method !== 'HEAD') return next()
    let ruta: string
    try {
      ruta = normalize(join(base, decodeURIComponent(c.req.path)))
    } catch {
      return next()
    }
    // Nada fuera de la carpeta (`/../`).
    if (ruta !== base && !ruta.startsWith(base + sep)) return next()
    let info = await stat(ruta).catch(() => null)
    if (info?.isDirectory()) {
      ruta = join(ruta, 'index.html')
      info = await stat(ruta).catch(() => null)
    }
    if (!info?.isFile()) return next()
    return {
      status: 200,
      headers: {
        'content-type': TIPOS[extname(ruta).toLowerCase()] ?? 'application/octet-stream',
        'content-length': String(info.size),
      },
      body: null,
      archivo: ruta,
    }
  }
}

// ── Servidor ────────────────────────────────────────────────────────────────

function responder(res: ServerResponse, metodo: string | undefined, c: Context | null, r: Respuesta): void {
  const headers: Record<string, string | string[]> = { ...r.headers }
  if (c?.cookiesSalida.length) headers['set-cookie'] = c.cookiesSalida
  if (r.body !== null && !headers['content-length']) headers['content-length'] = String(Buffer.byteLength(r.body))
  res.writeHead(r.status, headers)
  if (metodo === 'HEAD') {
    res.end()
  } else if (r.archivo) {
    createReadStream(r.archivo).on('error', () => res.destroy()).pipe(res)
  } else {
    res.end(r.body ?? undefined)
  }
}

export function serve(app: Router, port: number, host: string, listo?: () => void): Server {
  const server = createServer((req, res) => {
    app.atender(req).then(
      ({ c, r }) => responder(res, req.method, c, r),
      () => responder(res, req.method, null, {
        status: 500,
        headers: { 'content-type': 'application/json; charset=utf-8' },
        body: JSON.stringify({ error: 'Error interno' }),
      }),
    )
  })
  server.listen(port, host, listo)
  return server
}

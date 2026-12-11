// web.ts — el cliente HTTP del bot hacia afuera (APIs, imágenes, páginas).
//
// Reemplaza a axios, que se usaba solo con `axios.get`: con él se iban axios,
// follow-redirects, form-data, proxy-from-env y sus dependencias. Es lo mismo
// que rustHttp.ts hace con la Session API, pero con https, redirecciones y
// descompresión. Mantiene la forma de axios que usaban los comandos —
// `{ status, headers, data }`, y un error con `err.response` en un 4xx/5xx—
// para que cambiar de cliente no toque ninguna llamada.
//
// Los agentes keep-alive reutilizan la conexión TLS con la misma API (nekos,
// wttr, Mojang...): el apretón de manos de TLS es lo que más CPU cuesta de un
// pedido chico.

import http from 'node:http'
import https from 'node:https'
import type { LookupFunction } from 'node:net'
import type { Readable } from 'node:stream'
import zlib from 'node:zlib'

const agenteHttp = new http.Agent({ keepAlive: true, keepAliveMsecs: 10_000, maxSockets: 16, maxFreeSockets: 4 })
const agenteHttps = new https.Agent({ keepAlive: true, keepAliveMsecs: 10_000, maxSockets: 16, maxFreeSockets: 4 })

export interface WebOptions {
  /** json (por defecto: JSON si se puede, si no texto), text, arraybuffer (Buffer) o stream. */
  responseType?: 'json' | 'text' | 'arraybuffer' | 'stream'
  /** ms. Sin él, 30 s. */
  timeout?: number
  headers?: Record<string, string>
  params?: Record<string, string | number | boolean | undefined>
  /** Qué códigos no lanzan. Por defecto, solo los 2xx. */
  validateStatus?: (status: number) => boolean
  /** Por defecto 5, como axios. Con 0 se devuelve la redirección tal cual. */
  maxRedirects?: number
  /** Bytes. Si la respuesta pasa de esto, se corta y lanza. */
  maxContentLength?: number
  /** Para resolver el nombre con otras reglas (ver publicAddress.ts). */
  lookup?: LookupFunction
}

/** Un pedido con cuerpo: lo usa el canal de salida de la Session API (egress.ts). */
export interface WebRequest extends WebOptions {
  method: string
  /** Un objeto va en JSON; un Buffer o un texto, tal cual. */
  data?: unknown
}

export interface WebResponse<T> {
  status: number
  headers: http.IncomingHttpHeaders
  data: T
}

/** Error con la misma forma que el de axios: `err.response.status` y `err.code`. */
export class WebError extends Error {
  constructor(
    message: string,
    readonly response?: WebResponse<unknown>,
    readonly code?: string,
  ) {
    super(message)
    this.name = 'WebError'
  }
}

// Algunos sitios contestan distinto (o no contestan) sin un User-Agent.
const UA_POR_DEFECTO = 'Mozilla/5.0 (compatible; WinsiBot)'

function conParametros(url: string, params?: WebOptions['params']): URL {
  const u = new URL(url)
  if (params) for (const [k, v] of Object.entries(params)) if (v !== undefined) u.searchParams.set(k, String(v))
  return u
}

/** El cuerpo descomprimido según `content-encoding`. */
function descomprimido(res: http.IncomingMessage): Readable {
  switch (String(res.headers['content-encoding'] ?? '').toLowerCase()) {
    case 'gzip':
    case 'x-gzip':
      return res.pipe(zlib.createGunzip({ finishFlush: zlib.constants.Z_SYNC_FLUSH }))
    case 'deflate':
      return res.pipe(zlib.createInflate({ finishFlush: zlib.constants.Z_SYNC_FLUSH }))
    case 'br':
      return res.pipe(zlib.createBrotliDecompress({ finishFlush: zlib.constants.BROTLI_OPERATION_FLUSH }))
    default:
      return res
  }
}

function pedir(u: URL, opts: WebOptions, saltos: number, metodo = 'GET', enviar?: Buffer): Promise<WebResponse<any>> {
  const esHttps = u.protocol === 'https:'
  if (!esHttps && u.protocol !== 'http:') return Promise.reject(new WebError(`protocolo no soportado: ${u.protocol}`, undefined, 'ERR_BAD_REQUEST'))
  const timeout = opts.timeout ?? 30_000
  const cabeceras: Record<string, string> = {
    'user-agent': UA_POR_DEFECTO,
    accept: 'application/json, text/plain, */*',
    'accept-encoding': 'gzip, deflate, br',
  }
  for (const [k, v] of Object.entries(opts.headers ?? {})) cabeceras[k.toLowerCase()] = v

  if (enviar) cabeceras['content-length'] = String(enviar.length)

  return new Promise((resolve, reject) => {
    const req = (esHttps ? https : http).request(
      u,
      {
        method: metodo,
        agent: esHttps ? agenteHttps : agenteHttp,
        headers: cabeceras,
        ...(opts.lookup ? { lookup: opts.lookup } : {}),
      },
      (res) => {
        const status = res.statusCode ?? 0
        const destino = res.headers.location
        const maxSaltos = opts.maxRedirects ?? 5
        if (status >= 300 && status < 400 && destino && maxSaltos > 0) {
          res.resume()
          if (saltos >= maxSaltos) {
            reject(new WebError(`más de ${maxSaltos} redirecciones`, undefined, 'ERR_FR_TOO_MANY_REDIRECTS'))
            return
          }
          // Como los navegadores y axios: 303, y 301/302 de un POST, siguen
          // como GET sin cuerpo; 307 y 308 repiten el pedido entero.
          const comoGet = status === 303 || ((status === 301 || status === 302) && metodo !== 'GET' && metodo !== 'HEAD')
          pedir(new URL(destino, u), opts, saltos + 1, comoGet ? 'GET' : metodo, comoGet ? undefined : enviar).then(resolve, reject)
          return
        }

        const valido = opts.validateStatus ?? ((s: number) => s >= 200 && s < 300)
        const cuerpo = descomprimido(res)

        if (opts.responseType === 'stream' && valido(status)) {
          // Quien lee el stream decide cuándo termina; el timeout ya no corre.
          req.setTimeout(0)
          resolve({ status, headers: res.headers, data: cuerpo })
          return
        }

        const partes: Buffer[] = []
        let largo = 0
        cuerpo.on('data', (c: Buffer) => {
          largo += c.length
          if (opts.maxContentLength !== undefined && largo > opts.maxContentLength) {
            req.destroy(new WebError(`la respuesta pasa de ${opts.maxContentLength} bytes`, undefined, 'ERR_BAD_RESPONSE'))
            return
          }
          partes.push(c)
        })
        cuerpo.on('error', (e: any) => reject(new WebError(e?.message ?? String(e), undefined, e?.code)))
        cuerpo.on('end', () => {
          const crudo = Buffer.concat(partes)
          let data: any
          if (opts.responseType === 'arraybuffer' || opts.responseType === 'stream') data = crudo
          else {
            const texto = crudo.toString('utf8')
            data = texto
            if (opts.responseType !== 'text' && texto.length) {
              try { data = JSON.parse(texto) } catch { /* queda el texto, como en axios */ }
            }
          }
          const r: WebResponse<any> = { status, headers: res.headers, data }
          if (valido(status)) resolve(r)
          else reject(new WebError(`Request failed with status code ${status}`, r, status >= 500 ? 'ERR_BAD_RESPONSE' : 'ERR_BAD_REQUEST'))
        })
      },
    )
    req.setTimeout(timeout, () => {
      req.destroy(new WebError(`timeout of ${timeout}ms exceeded`, undefined, 'ECONNABORTED'))
    })
    req.on('error', (e: any) => reject(e instanceof WebError ? e : new WebError(e?.message ?? String(e), undefined, e?.code)))
    req.end(enviar)
  })
}

export const web = {
  get: <T = any>(url: string, opts: WebOptions = {}): Promise<WebResponse<T>> =>
    pedir(conParametros(url, opts.params), opts, 0),

  request: <T = any>(url: string, opts: WebRequest): Promise<WebResponse<T>> => {
    const { data } = opts
    let cuerpo: Buffer | undefined
    const headers = { ...opts.headers }
    if (Buffer.isBuffer(data)) cuerpo = data
    else if (typeof data === 'string') cuerpo = Buffer.from(data, 'utf8')
    else if (data !== undefined) {
      cuerpo = Buffer.from(JSON.stringify(data), 'utf8')
      if (!Object.keys(headers).some((k) => k.toLowerCase() === 'content-type')) headers['content-type'] = 'application/json'
    }
    return pedir(conParametros(url, opts.params), { ...opts, headers }, 0, opts.method.toUpperCase(), cuerpo)
  },
}

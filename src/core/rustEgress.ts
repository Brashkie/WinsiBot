// rustEgress.ts — la salida a internet de la Session API, por Node.
//
// (No confundir con egress.ts, el embudo de lo que el bot manda a WhatsApp.)
//
// Hasta la 9.5 la Session API hablaba con internet por su cuenta, con reqwest:
// la IA en la nube (OpenAI, Gemini, Claude), la búsqueda de imágenes en Bing y
// las alertas por webhook. reqwest arrastraba 43 crates —hyper, rustls,
// tower, h2…— para eso. Ahora Rust habla solo con esta máquina: lo que va a
// `https://` se lo pide a este servidor, que lo hace con web.ts, el cliente
// del bot. La lógica —qué proveedor, en qué orden, qué se hace con la
// respuesta— sigue en Rust; acá solo pasa el transporte.
//
//   POST /red   x-api-key: <SESSION_API_KEY>
//   { metodo, url, cabeceras, cuerpo_b64?, timeout_ms? }
//   → { ok: true, status, tipo, cuerpo_b64 }   (el status del otro lado, cualquiera)
//   → { ok: false, error }                      (no hubo respuesta: red, timeout)
//
//   POST /descargar   x-api-key: <SESSION_API_KEY>
//   { url, destino }  → { ok: true, bytes } | { ok: false, error }
//   Para lo grande (los modelos de visión, hasta 168 MB): se escribe directo
//   al archivo, por partes, sin pasar por la memoria ni por base64. `destino`
//   tiene que terminar en `.tmp`; Rust lo renombra cuando termina.
//
// Escucha solo en 127.0.0.1 y pide la clave de la Session API: nadie más que
// ella puede usarlo de puerta de salida. Y solo a `https://`: lo local (la IA
// de Cosxamix u Ollama) Rust lo pide directo, sin pasar por acá.

import { timingSafeEqual } from 'node:crypto'
import { createWriteStream } from 'node:fs'
import { stat, unlink } from 'node:fs/promises'
import { createServer, type Server } from 'node:http'
import { isAbsolute } from 'node:path'
import { pipeline } from 'node:stream/promises'
import { config } from '@config'
import { logger } from './logger.js'
import { web } from '../lib/util/web.js'

export const EGRESS_PORT = Number(process.env.EGRESS_PORT ?? 4003)

// Lo más grande que pasa por acá es una imagen de Bing para #image.
const MAX_PEDIDO = 2 * 1024 * 1024
const MAX_RESPUESTA = 25 * 1024 * 1024

interface Pedido {
  metodo?: unknown
  url?: unknown
  cabeceras?: unknown
  cuerpo_b64?: unknown
  timeout_ms?: unknown
}

function claveValida(dada: string | undefined): boolean {
  const esperada = Buffer.from(config.sessionApiKey ?? '', 'utf8')
  const recibida = Buffer.from(dada ?? '', 'utf8')
  return esperada.length > 0 && esperada.length === recibida.length && timingSafeEqual(esperada, recibida)
}

/** Lo que pide Rust, ya validado; un texto con el motivo si no sirve. */
export function leerPedido(p: Pedido): { metodo: string; url: string; cabeceras: Record<string, string>; cuerpo?: Buffer; timeout: number } | string {
  if (typeof p.url !== 'string' || !p.url.startsWith('https://')) return 'solo se sale a https://'
  const metodo = typeof p.metodo === 'string' ? p.metodo.toUpperCase() : 'GET'
  if (!['GET', 'POST', 'PUT', 'PATCH', 'DELETE', 'HEAD'].includes(metodo)) return `método no permitido: ${metodo}`
  const cabeceras: Record<string, string> = {}
  if (p.cabeceras && typeof p.cabeceras === 'object') {
    for (const [k, v] of Object.entries(p.cabeceras as Record<string, unknown>)) if (typeof v === 'string') cabeceras[k] = v
  }
  const cuerpo = typeof p.cuerpo_b64 === 'string' && p.cuerpo_b64 ? Buffer.from(p.cuerpo_b64, 'base64') : undefined
  const timeout = typeof p.timeout_ms === 'number' && p.timeout_ms > 0 ? Math.min(p.timeout_ms, 120_000) : 30_000
  return { metodo, url: p.url, cabeceras, ...(cuerpo ? { cuerpo } : {}), timeout }
}

function responder(res: import('node:http').ServerResponse, status: number, cuerpo: unknown): void {
  const json = JSON.stringify(cuerpo)
  res.writeHead(status, { 'content-type': 'application/json', 'content-length': Buffer.byteLength(json) })
  res.end(json)
}

/** Baja `url` a `destino` (absoluto, terminado en `.tmp`) por partes. */
async function descargar(res: import('node:http').ServerResponse, p: Pedido & { destino?: unknown }): Promise<void> {
  if (typeof p.url !== 'string' || !p.url.startsWith('https://')) return responder(res, 400, { ok: false, error: 'solo se sale a https://' })
  if (typeof p.destino !== 'string' || !isAbsolute(p.destino) || !p.destino.endsWith('.tmp')) {
    return responder(res, 400, { ok: false, error: 'destino: una ruta absoluta terminada en .tmp' })
  }
  try {
    // Sin tope de tiempo una vez que empieza a llegar: 168 MB en una conexión
    // lenta pueden tardar, y cortar a la mitad obligaría a empezar de cero.
    // Los 60 s son para que conteste.
    const r = await web.get(p.url, { responseType: 'stream', timeout: 60_000 })
    await pipeline(r.data, createWriteStream(p.destino))
    const { size } = await stat(p.destino)
    responder(res, 200, { ok: true, bytes: size })
  } catch (e: any) {
    await unlink(p.destino).catch(() => {})
    responder(res, 200, { ok: false, error: String(e?.message ?? e) })
  }
}

let servidor: Server | null = null

/** Arranca el canal (una vez). Devuelve la URL que se le pasa a la Session API. */
export function startEgress(): Promise<string> {
  const url = `http://127.0.0.1:${EGRESS_PORT}`
  if (servidor) {
    const dir = servidor.address()
    return Promise.resolve(typeof dir === 'object' && dir ? `http://127.0.0.1:${dir.port}` : url)
  }
  servidor = createServer((req, res) => {
    if (req.method !== 'POST' || (req.url !== '/red' && req.url !== '/descargar')) {
      return responder(res, 404, { ok: false, error: 'no encontrado' })
    }
    if (!claveValida(req.headers['x-api-key'] as string | undefined)) return responder(res, 401, { ok: false, error: 'clave' })
    const partes: Buffer[] = []
    let largo = 0
    req.on('data', (c: Buffer) => {
      largo += c.length
      if (largo > MAX_PEDIDO) req.destroy()
      else partes.push(c)
    })
    req.on('end', async () => {
      let crudo: Pedido & { destino?: unknown }
      try {
        crudo = JSON.parse(Buffer.concat(partes).toString('utf8'))
      } catch {
        return responder(res, 400, { ok: false, error: 'JSON inválido' })
      }
      if (req.url === '/descargar') return descargar(res, crudo)
      const pedido = leerPedido(crudo)
      if (typeof pedido === 'string') return responder(res, 400, { ok: false, error: pedido })
      try {
        const r = await web.request<Buffer>(pedido.url, {
          method: pedido.metodo,
          headers: pedido.cabeceras,
          ...(pedido.cuerpo ? { data: pedido.cuerpo } : {}),
          responseType: 'arraybuffer',
          timeout: pedido.timeout,
          maxContentLength: MAX_RESPUESTA,
          validateStatus: () => true,
        })
        responder(res, 200, {
          ok: true,
          status: r.status,
          tipo: String(r.headers['content-type'] ?? ''),
          cuerpo_b64: r.data.toString('base64'),
        })
      } catch (e: any) {
        responder(res, 200, { ok: false, error: String(e?.message ?? e) })
      }
    })
  })
  return new Promise((resolve) => {
    servidor!.once('error', (e: any) => {
      // Otro proceso del bot ya lo tiene (un segundo `npm start`): se usa ese.
      logger.warn({ err: e?.code ?? e }, `[rustEgress] puerto ${EGRESS_PORT} no disponible`)
      resolve(url)
    })
    servidor!.listen(EGRESS_PORT, '127.0.0.1', () => {
      const dir = servidor!.address()
      resolve(typeof dir === 'object' && dir ? `http://127.0.0.1:${dir.port}` : url)
    })
    servidor!.unref()
  })
}

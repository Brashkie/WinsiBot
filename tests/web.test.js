// El cliente HTTP propio (src/lib/util/web.ts), que reemplaza a axios: lo que los
// comandos esperaban de axios tiene que seguir igual.
import { createServer } from 'node:http'
import { gzipSync, brotliCompressSync } from 'node:zlib'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'
import { web } from '../src/lib/util/web.ts'

let srv
let base

beforeAll(async () => {
  srv = createServer((req, res) => {
    const u = new URL(req.url, 'http://x')
    switch (u.pathname) {
      case '/json':
        res.setHeader('content-type', 'application/json')
        res.end(JSON.stringify({ hola: 'mundo', q: u.searchParams.get('q'), ua: req.headers['user-agent'] }))
        return
      case '/texto':
        res.end('no es json')
        return
      case '/gzip':
        res.setHeader('content-encoding', 'gzip')
        res.end(gzipSync(JSON.stringify({ comprimido: 'gzip' })))
        return
      case '/br':
        res.setHeader('content-encoding', 'br')
        res.end(brotliCompressSync(Buffer.from('brotli')))
        return
      case '/salto':
        res.writeHead(302, { location: '/json?q=saltado' })
        res.end()
        return
      case '/bucle':
        res.writeHead(302, { location: '/bucle' })
        res.end()
        return
      case '/404':
        res.writeHead(404, { 'content-type': 'application/json' })
        res.end(JSON.stringify({ error: 'no está' }))
        return
      case '/grande':
        res.end(Buffer.alloc(64 * 1024, 7))
        return
      case '/lento':
        setTimeout(() => res.end('tarde'), 2000)
        return
      default:
        res.writeHead(500)
        res.end()
    }
  })
  await new Promise((r) => srv.listen(0, '127.0.0.1', r))
  base = `http://127.0.0.1:${srv.address().port}`
})

afterAll(() => srv.close())

describe('web.get', () => {
  it('JSON por defecto, con params y un User-Agent', async () => {
    const r = await web.get(`${base}/json`, { params: { q: 'á b', nada: undefined } })
    expect(r.status).toBe(200)
    expect(r.data.hola).toBe('mundo')
    expect(r.data.q).toBe('á b')
    expect(r.data.ua).toMatch(/WinsiBot/)
    expect(r.headers['content-type']).toBe('application/json')
  })

  it('si no es JSON, queda el texto', async () => {
    expect((await web.get(`${base}/texto`)).data).toBe('no es json')
    expect((await web.get(`${base}/json`, { responseType: 'text' })).data).toMatch(/^\{"hola"/)
  })

  it('arraybuffer da un Buffer', async () => {
    const r = await web.get(`${base}/grande`, { responseType: 'arraybuffer' })
    expect(Buffer.isBuffer(r.data)).toBe(true)
    expect(r.data.length).toBe(64 * 1024)
    expect(r.data[0]).toBe(7)
  })

  it('descomprime gzip y brotli', async () => {
    expect((await web.get(`${base}/gzip`)).data).toEqual({ comprimido: 'gzip' })
    expect((await web.get(`${base}/br`, { responseType: 'arraybuffer' })).data.toString()).toBe('brotli')
  })

  it('sigue redirecciones, y con maxRedirects 0 las devuelve', async () => {
    expect((await web.get(`${base}/salto`)).data.q).toBe('saltado')
    const r = await web.get(`${base}/salto`, { maxRedirects: 0, validateStatus: () => true })
    expect(r.status).toBe(302)
    expect(r.headers.location).toBe('/json?q=saltado')
    await expect(web.get(`${base}/bucle`)).rejects.toMatchObject({ code: 'ERR_FR_TOO_MANY_REDIRECTS' })
  })

  it('un 4xx lanza con err.response, salvo con validateStatus', async () => {
    const err = await web.get(`${base}/404`).then(() => null, (e) => e)
    expect(err.response.status).toBe(404)
    expect(err.response.data).toEqual({ error: 'no está' })
    expect((await web.get(`${base}/404`, { validateStatus: () => true })).status).toBe(404)
  })

  it('corta lo que pasa de maxContentLength', async () => {
    await expect(web.get(`${base}/grande`, { responseType: 'arraybuffer', maxContentLength: 1024 }))
      .rejects.toMatchObject({ code: 'ERR_BAD_RESPONSE' })
  })

  it('stream', async () => {
    const r = await web.get(`${base}/grande`, { responseType: 'stream' })
    let n = 0
    for await (const c of r.data) n += c.length
    expect(n).toBe(64 * 1024)
  })

  it('timeout', async () => {
    await expect(web.get(`${base}/lento`, { timeout: 200 })).rejects.toMatchObject({ code: 'ECONNABORTED' })
  })
})

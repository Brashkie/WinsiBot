// La salida a internet de la Session API (src/core/rustEgress.ts): solo con
// la clave, solo a https://, y lo que no es un pedido válido no sale.
import { request } from 'node:http'
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest'

vi.mock('@config', () => ({ config: { sessionApiKey: 'k'.repeat(40) } }))
vi.mock('../src/core/logger.ts', () => ({ logger: { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} } }))

process.env.EGRESS_PORT = '0'
const { leerPedido, startEgress } = await import('../src/core/rustEgress.ts')

describe('leerPedido', () => {
  it('solo https://, y métodos conocidos', () => {
    expect(leerPedido({ url: 'http://127.0.0.1:3001/' })).toMatch(/https/)
    expect(leerPedido({ url: 'file:///etc/passwd' })).toMatch(/https/)
    expect(leerPedido({ url: 'https://x.com', metodo: 'CONNECT' })).toMatch(/método/)
  })

  it('arma el pedido: cabeceras de texto, cuerpo en base64 y el timeout con tope', () => {
    const p = leerPedido({
      url: 'https://api.openai.com/v1/chat/completions',
      metodo: 'post',
      cabeceras: { Authorization: 'Bearer x', raro: 5 },
      cuerpo_b64: Buffer.from('{"a":1}').toString('base64'),
      timeout_ms: 10_000_000,
    })
    expect(p).toMatchObject({ metodo: 'POST', cabeceras: { Authorization: 'Bearer x' }, timeout: 120_000 })
    expect(p.cuerpo.toString()).toBe('{"a":1}')
    expect(leerPedido({ url: 'https://x.com' })).toMatchObject({ metodo: 'GET', timeout: 30_000 })
  })
})

describe('el servidor', () => {
  let base
  beforeAll(async () => {
    base = await startEgress()
  })
  afterAll(() => {})

  function post(ruta, cuerpo, clave) {
    return new Promise((resolve, reject) => {
      const req = request(`${base}${ruta}`, { method: 'POST', headers: clave ? { 'x-api-key': clave } : {} }, (res) => {
        const partes = []
        res.on('data', (c) => partes.push(c))
        res.on('end', () => resolve({ status: res.statusCode, json: JSON.parse(Buffer.concat(partes).toString() || '{}') }))
      })
      req.on('error', reject)
      req.end(JSON.stringify(cuerpo))
    })
  }

  it('sin la clave, o con otra, no hace nada', async () => {
    expect((await post('/red', { url: 'https://example.com' })).status).toBe(401)
    expect((await post('/red', { url: 'https://example.com' }, 'otra')).status).toBe(401)
  })

  it('con la clave, rechaza lo que no es https y los destinos raros', async () => {
    const k = 'k'.repeat(40)
    expect(await post('/red', { url: 'http://127.0.0.1:3001/' }, k)).toMatchObject({ status: 400 })
    expect(await post('/descargar', { url: 'https://x.com/a', destino: 'relativo.tmp' }, k)).toMatchObject({ status: 400 })
    expect(await post('/descargar', { url: 'https://x.com/a', destino: '/abs/sin-tmp.onnx' }, k)).toMatchObject({ status: 400 })
    expect((await post('/otra', {}, k)).status).toBe(404)
  })
})

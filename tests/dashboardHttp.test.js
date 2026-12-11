// El enrutador propio del panel (src/dashboard/http.ts), que reemplaza a hono
// y @hono/node-server.
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { request } from 'node:http'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'
import { Router, deleteCookie, getCookie, serve, serveStatic, setCookie } from '../src/dashboard/http.ts'

let server
let base
let dir

/** Un pedido crudo: fetch no deja ver un `..` en la ruta ni varias Set-Cookie juntas. */
function pedir(metodo, ruta, { headers = {}, body } = {}) {
  return new Promise((resolve, reject) => {
    const req = request(`${base}${ruta}`, { method: metodo, headers }, (res) => {
      const partes = []
      res.on('data', (c) => partes.push(c))
      res.on('end', () => resolve({ status: res.statusCode, headers: res.headers, texto: Buffer.concat(partes).toString() }))
    })
    req.on('error', reject)
    req.end(body)
  })
}

beforeAll(async () => {
  dir = mkdtempSync(join(tmpdir(), 'panel-'))
  mkdirSync(join(dir, 'assets'))
  writeFileSync(join(dir, 'index.html'), '<h1>panel</h1>')
  writeFileSync(join(dir, 'assets', 'app.js'), 'console.log(1)')
  writeFileSync(join(tmpdir(), 'fuera-del-panel.txt'), 'secreto')

  const privadas = new Router()
  privadas.get('/', (c) => c.json({ quien: c.get('usuario') }))
  privadas.post('/:id/eco', async (c) => c.json({ id: c.req.param('id'), body: await c.req.json() }))
  privadas.post('/:id/archivo', async (c) => {
    const form = await c.req.formData()
    const file = form.get('file')
    return c.json({ clave: form.get('key'), tipo: file.type, largo: file.size })
  })

  const app = new Router()
  app.get('/api/salud', (c) => c.json({ ok: true }))
  app.get('/api/cookie', (c) => {
    setCookie(c, 'a', 'valor con espacios', { httpOnly: true, sameSite: 'Strict', path: '/api', maxAge: 60 })
    deleteCookie(c, 'b', { path: '/' })
    return c.json({ leida: getCookie(c, 'x') ?? null })
  })
  app.use('/api/privado/*', async (c, next) => {
    if (getCookie(c, 'sesion') !== 'ok') return c.json({ error: 'No autenticado' }, 401)
    c.set('usuario', 'ana')
    return next()
  })
  app.route('/api/privado', privadas)
  app.get('/api/falla', () => {
    throw new Error('algo')
  })
  app.use('/*', serveStatic(dir))
  app.get('*', (c) => c.html('<h1>panel</h1>'))

  server = serve(app, 0, '127.0.0.1')
  await new Promise((r) => server.once('listening', r))
  base = `http://127.0.0.1:${server.address().port}`
})

afterAll(() => {
  server.close()
  rmSync(dir, { recursive: true, force: true })
  rmSync(join(tmpdir(), 'fuera-del-panel.txt'), { force: true })
})

describe('el enrutador del panel', () => {
  it('JSON', async () => {
    const r = await pedir('GET', '/api/salud')
    expect(r.status).toBe(200)
    expect(r.headers['content-type']).toMatch(/application\/json/)
    expect(JSON.parse(r.texto)).toEqual({ ok: true })
  })

  it('cookies: lee, escribe y borra', async () => {
    const r = await pedir('GET', '/api/cookie', { headers: { cookie: 'otra=1; x=hola%20mundo' } })
    expect(JSON.parse(r.texto)).toEqual({ leida: 'hola mundo' })
    expect(r.headers['set-cookie']).toEqual([
      'a=valor%20con%20espacios; Max-Age=60; Path=/api; HttpOnly; SameSite=Strict',
      'b=; Max-Age=0; Path=/',
    ])
  })

  it('el middleware corta sin sesión y pasa datos con ella', async () => {
    expect((await pedir('GET', '/api/privado')).status).toBe(401)
    const r = await pedir('GET', '/api/privado', { headers: { cookie: 'sesion=ok' } })
    expect(JSON.parse(r.texto)).toEqual({ quien: 'ana' })
  })

  it(':param y el cuerpo en JSON', async () => {
    const r = await pedir('POST', '/api/privado/51%2099/eco', {
      headers: { cookie: 'sesion=ok', 'content-type': 'application/json' },
      body: JSON.stringify({ a: 1 }),
    })
    expect(JSON.parse(r.texto)).toEqual({ id: '51 99', body: { a: 1 } })
  })

  it('un formulario con archivo', async () => {
    const form = new FormData()
    form.set('key', 'foto')
    form.set('file', new Blob([Buffer.alloc(1000, 1)], { type: 'image/jpeg' }), 'a.jpg')
    const req = new Request('http://x', { method: 'POST', body: form })
    const r = await pedir('POST', '/api/privado/5/archivo', {
      headers: { cookie: 'sesion=ok', 'content-type': req.headers.get('content-type') },
      body: Buffer.from(await req.arrayBuffer()),
    })
    expect(JSON.parse(r.texto)).toEqual({ clave: 'foto', tipo: 'image/jpeg', largo: 1000 })
  })

  it('un error adentro da 500 sin tumbar el servidor', async () => {
    expect((await pedir('GET', '/api/falla')).status).toBe(500)
    expect((await pedir('GET', '/api/salud')).status).toBe(200)
  })

  it('estáticos con su tipo, y lo demás va a index.html', async () => {
    const js = await pedir('GET', '/assets/app.js')
    expect(js.texto).toBe('console.log(1)')
    expect(js.headers['content-type']).toMatch(/javascript/)
    expect((await pedir('GET', '/')).texto).toBe('<h1>panel</h1>')
    expect((await pedir('GET', '/grupos/123')).texto).toBe('<h1>panel</h1>')
  })

  it('no se sale de la carpeta con ..', async () => {
    for (const ruta of ['/../fuera-del-panel.txt', '/assets/../../fuera-del-panel.txt', '/%2e%2e/fuera-del-panel.txt']) {
      const r = await pedir('GET', ruta)
      expect(r.texto, ruta).not.toContain('secreto')
    }
  })
})

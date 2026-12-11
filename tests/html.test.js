// El lector de HTML propio (src/lib/util/html.ts), que reemplaza a htmlparser2 +
// css-select.
import { describe, expect, it } from 'vitest'
import { decodificar, parsear, texto, todos } from '../src/lib/util/html.ts'

describe('decodificar', () => {
  it('entidades con nombre, decimales y hexadecimales', () => {
    expect(decodificar('a &amp; b &lt;c&gt; &quot;d&quot; &#39;e&#39; &#x1F600; &nbsp;')).toBe(
      'a & b <c> "d" \'e\' 😀  ',
    )
  })
  it('lo desconocido queda igual', () => {
    expect(decodificar('&noexiste; & solo')).toBe('&noexiste; & solo')
  })
})

describe('parsear', () => {
  it('script y style van crudos: un < adentro no abre nada', () => {
    const doc = parsear('<div><script>if (a < b && c) { x = "</div>" }</script><p>fin</p></div>')
    expect(todos('p', doc).map((p) => texto(p))).toEqual(['fin'])
    expect(texto(todos('script', doc)[0])).toContain('a < b && c')
  })

  it('etiquetas vacías y sin cerrar', () => {
    const doc = parsear('<ul><li>uno<li>dos</ul><img src=x.png><br/><span>tres</span>')
    expect(todos('li', doc).length).toBe(2)
    expect(todos('img', doc)[0].attrs.src).toBe('x.png')
    expect(todos('span', doc)[0].padre.tag).toBe('#documento')
  })

  it('comentarios y doctype no son texto', () => {
    const doc = parsear('<!doctype html><!-- <p>no</p> --><p>sí</p>')
    expect(todos('p', doc).map((p) => texto(p))).toEqual(['sí'])
  })

  it('un > dentro de un atributo con comillas no corta la etiqueta', () => {
    const doc = parsear('<a title="a > b" href=\'/x\'>t</a>')
    expect(todos('a', doc)[0].attrs).toEqual({ title: 'a > b', href: '/x' })
  })
})

describe('todos', () => {
  const doc = parsear(`
    <div id="caja" class="info row">
      <div class="item_info"><span>1</span></div>
      <div class="item_info otra"><span>2</span></div>
    </div>
    <div class="col" data-tipo="model"><a class="pill"><span class="name">A</span></a></div>
    <div class="col" data-tipo="tag"><a class="pill"><span class="name">B</span></a></div>`)

  it('clases combinadas y descendientes', () => {
    expect(todos('.info.row .item_info span', doc).map((e) => texto(e))).toEqual(['1', '2'])
    expect(todos('div.item_info.otra', doc).length).toBe(1)
    expect(todos('#caja span', doc).length).toBe(2)
  })

  it('atributos con y sin valor', () => {
    expect(texto(todos('.col[data-tipo="model"] a.pill span.name', doc)[0])).toBe('A')
    expect(todos('[data-tipo]', doc).length).toBe(2)
    expect(todos("[data-tipo='tag'] span", doc).map((e) => texto(e))).toEqual(['B'])
  })

  it('dentro de un elemento, sin contarlo a él', () => {
    const caja = todos('#caja', doc)[0]
    expect(todos('div', caja).length).toBe(2)
  })

  it('un selector que no entiende, lanza', () => {
    expect(() => todos('a > b', doc)).toThrow(/no soportado/)
  })
})

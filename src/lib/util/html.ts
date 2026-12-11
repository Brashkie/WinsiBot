// html.ts — un lector de HTML propio, con los selectores CSS que usa el bot.
//
// Reemplaza a htmlparser2 + css-select (y domhandler, domutils, entities,
// css-what, nth-check, boolbase, dom-serializer: 9 paquetes), que solo usaba
// rule34video.ts. Arma el árbol con las reglas que importan para leer una
// página: etiquetas vacías (img, br...), texto crudo en script y style,
// comentarios, entidades y etiquetas sin cerrar, que se cierran con la que las
// contiene. No valida ni corrige el HTML como un navegador: no hace falta para
// sacar datos.
//
// Selectores: `etiqueta`, `*`, `.clase`, `#id`, `[atr]`, `[atr="valor"]`,
// combinados (`a.th.js-open-popup`) y separados por espacios (descendientes).

export interface Elemento {
  tag: string
  attrs: Record<string, string>
  hijos: Nodo[]
  padre: Elemento | null
}
export type Nodo = Elemento | string

const VACIAS = new Set([
  'area', 'base', 'br', 'col', 'embed', 'hr', 'img', 'input', 'link', 'meta', 'param', 'source', 'track', 'wbr',
])
// El contenido va tal cual hasta su cierre: un `<` adentro no abre nada.
const CRUDAS = new Set(['script', 'style', 'textarea', 'title'])

const ENTIDADES: Record<string, string> = {
  amp: '&', lt: '<', gt: '>', quot: '"', apos: "'", nbsp: ' ', copy: '©', reg: '®', hellip: '…',
  ndash: '–', mdash: '—', laquo: '«', raquo: '»', lsquo: '‘', rsquo: '’', ldquo: '“', rdquo: '”',
}

export function decodificar(s: string): string {
  if (!s.includes('&')) return s
  return s.replace(/&(#x[0-9a-f]+|#\d+|[a-z]+\d*);/gi, (todo, e: string) => {
    if (e[0] === '#') {
      const n = e[1] === 'x' || e[1] === 'X' ? Number.parseInt(e.slice(2), 16) : Number.parseInt(e.slice(1), 10)
      return n > 0 && n <= 0x10ffff ? String.fromCodePoint(n) : todo
    }
    return ENTIDADES[e.toLowerCase()] ?? todo
  })
}

const RE_ATRIBUTO = /([^\s"'>/=]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?/g

function atributos(cuerpo: string): Record<string, string> {
  const attrs: Record<string, string> = {}
  for (const m of cuerpo.matchAll(RE_ATRIBUTO)) {
    const nombre = m[1]!.toLowerCase()
    if (!(nombre in attrs)) attrs[nombre] = decodificar(m[2] ?? m[3] ?? m[4] ?? '')
  }
  return attrs
}

/** Dónde termina la etiqueta que empieza en `i` (el `>`), sin cortar en uno entre comillas. */
function finDeEtiqueta(html: string, i: number): number {
  let comilla = ''
  for (let j = i; j < html.length; j++) {
    const c = html[j]
    if (comilla) {
      if (c === comilla) comilla = ''
    } else if (c === '"' || c === "'") comilla = c
    else if (c === '>') return j
  }
  return html.length
}

/** El árbol del documento: una raíz `#documento` con todo adentro. */
export function parsear(html: string): Elemento {
  const raiz: Elemento = { tag: '#documento', attrs: {}, hijos: [], padre: null }
  let actual = raiz
  let i = 0
  const texto = (hasta: number) => {
    if (hasta > i) actual.hijos.push(decodificar(html.slice(i, hasta)))
  }

  while (i < html.length) {
    const lt = html.indexOf('<', i)
    if (lt < 0) break
    const sig = html[lt + 1]
    if (html.startsWith('<!--', lt)) {
      texto(lt)
      const fin = html.indexOf('-->', lt + 4)
      i = fin < 0 ? html.length : fin + 3
    } else if (sig === '!' || sig === '?') {
      texto(lt)
      i = finDeEtiqueta(html, lt) + 1
    } else if (sig === '/') {
      texto(lt)
      const fin = finDeEtiqueta(html, lt)
      const tag = html.slice(lt + 2, fin).trim().toLowerCase()
      // Cierra hasta la que se nombra; las de adentro sin cerrar se cierran con
      // ella. Un cierre que no tiene apertura se ignora.
      for (let e: Elemento | null = actual; e && e !== raiz; e = e.padre) {
        if (e.tag === tag) {
          actual = e.padre ?? raiz
          break
        }
      }
      i = fin + 1
    } else if (sig && /[a-z]/i.test(sig)) {
      texto(lt)
      const fin = finDeEtiqueta(html, lt)
      const cuerpo = html.slice(lt + 1, fin)
      const m = /^[^\s/>]+/.exec(cuerpo)!
      const tag = m[0].toLowerCase()
      const el: Elemento = { tag, attrs: atributos(cuerpo.slice(m[0].length)), hijos: [], padre: actual }
      actual.hijos.push(el)
      i = fin + 1
      if (CRUDAS.has(tag)) {
        const cierre = new RegExp(`</${tag}\\s*>`, 'i')
        const resto = html.slice(i)
        const c = cierre.exec(resto)
        const contenido = c ? resto.slice(0, c.index) : resto
        if (contenido) el.hijos.push(tag === 'script' || tag === 'style' ? contenido : decodificar(contenido))
        i += c ? c.index + c[0].length : resto.length
      } else if (!VACIAS.has(tag) && !cuerpo.endsWith('/')) {
        actual = el
      }
    } else {
      // Un `<` suelto (`a < b`) es texto.
      texto(lt + 1)
      i = lt + 1
    }
  }
  texto(html.length)
  return raiz
}

// ── Selectores ──────────────────────────────────────────────────────────────

interface Compuesto {
  tag: string | null
  id: string | null
  clases: string[]
  attrs: Array<[nombre: string, valor: string | null]>
}

const cache = new Map<string, Compuesto[]>()

function compilar(sel: string): Compuesto[] {
  const hecho = cache.get(sel)
  if (hecho) return hecho
  const partes: Compuesto[] = []
  // Separa por espacios que no estén dentro de [...].
  for (const parte of sel.trim().match(/(?:\[[^\]]*\]|[^\s[])+/g) ?? []) {
    const c: Compuesto = { tag: null, id: null, clases: [], attrs: [] }
    const re = /^([a-z][\w-]*|\*)|\.([\w-]+)|#([\w-]+)|\[\s*([^\s=\]]+)\s*(?:=\s*(?:"([^"]*)"|'([^']*)'|([^\]\s]+)))?\s*\]/giy
    let fin = 0
    while (fin < parte.length) {
      const m = re.exec(parte)
      if (!m) break
      if (m[1]) c.tag = m[1] === '*' ? null : m[1].toLowerCase()
      else if (m[2]) c.clases.push(m[2])
      else if (m[3]) c.id = m[3]
      else if (m[4]) c.attrs.push([m[4].toLowerCase(), m[5] ?? m[6] ?? m[7] ?? null])
      fin = re.lastIndex
    }
    if (fin !== parte.length) throw new Error(`selector no soportado: ${sel}`)
    partes.push(c)
  }
  cache.set(sel, partes)
  return partes
}

function cumple(el: Elemento, c: Compuesto): boolean {
  if (c.tag && el.tag !== c.tag) return false
  if (c.id && el.attrs.id !== c.id) return false
  if (c.clases.length) {
    const tiene = (el.attrs.class ?? '').split(/\s+/)
    for (const k of c.clases) if (!tiene.includes(k)) return false
  }
  for (const [n, v] of c.attrs) {
    if (!(n in el.attrs)) return false
    if (v !== null && el.attrs[n] !== v) return false
  }
  return true
}

/** Si `el` cumple la cadena entera: el último compuesto él, los otros en sus ancestros, en orden. */
function cumpleCadena(el: Elemento, cadena: Compuesto[]): boolean {
  if (!cumple(el, cadena[cadena.length - 1]!)) return false
  let k = cadena.length - 2
  for (let a = el.padre; a && k >= 0; a = a.padre) if (cumple(a, cadena[k]!)) k--
  return k < 0
}

/** Los elementos dentro de `raiz` (sin ella) que cumplen el selector, en el orden del documento. */
export function todos(sel: string, raiz: Elemento): Elemento[] {
  const cadena = compilar(sel)
  const salida: Elemento[] = []
  const pila: Nodo[] = [...raiz.hijos].reverse()
  while (pila.length) {
    const n = pila.pop()!
    if (typeof n === 'string') continue
    if (cumpleCadena(n, cadena)) salida.push(n)
    for (let j = n.hijos.length - 1; j >= 0; j--) pila.push(n.hijos[j]!)
  }
  return salida
}

/** Todo el texto de adentro, como `textContent`. */
export function texto(n: Nodo | undefined): string {
  if (n === undefined) return ''
  if (typeof n === 'string') return n
  let s = ''
  for (const h of n.hijos) s += texto(h)
  return s
}

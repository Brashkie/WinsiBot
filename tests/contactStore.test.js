// El store de contactos y chats en data/contacts.aof (src/core/store.ts): la
// migración desde store.json, y que un mensaje que no cambia nada no escriba.
import { EventEmitter } from 'node:events'
import { existsSync, mkdirSync, mkdtempSync, statSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { afterAll, describe, expect, it, vi } from 'vitest'

vi.mock('../src/core/logger.ts', () => ({ logger: { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} } }))
vi.mock('../src/core/groupCache.ts', () => ({ setGroupMetadata: () => {} }))
vi.mock('@lib/whatsapp/phoneGuard.js', () => ({ conocer: () => {} }))
vi.mock('@config', () => ({ config: { maxContacts: 5 } }))

const antes = process.cwd()
const dir = mkdtempSync(join(tmpdir(), 'winsi-store-'))
process.chdir(dir)
mkdirSync('data')
afterAll(() => process.chdir(antes))

writeFileSync('data/store.json', JSON.stringify({
  contacts: {
    '111@s.whatsapp.net': { id: '111@s.whatsapp.net', name: 'Ana', notify: 'Ana' },
    '999@lid': { id: '999@lid' }, // vacío: se descarta
  },
  chats: { '1@g.us': { id: '1@g.us', name: 'Grupo' } },
  messages: { viejo: [] },
}))

const { winsiStore } = await import('../src/core/store.ts')
const ev = new EventEmitter()
const mensaje = (jid, pushName) => ev.emit('messages.upsert', { messages: [{ key: { remoteJid: jid }, pushName }] })

describe('store de contactos', () => {
  it('migra store.json al log y lo deja como .migrated', async () => {
    await winsiStore.load()
    expect(existsSync('data/store.json')).toBe(false)
    expect(existsSync('data/store.json.migrated')).toBe(true)
    expect(winsiStore.getName('111@s.whatsapp.net')).toBe('Ana')
    expect(winsiStore.getContact('999@lid')).toBeUndefined()
    expect(Object.keys(winsiStore.chats)).toEqual(['1@g.us'])
    winsiStore.bind({ ev })
  })

  it('un mensaje de alguien que ya está igual no escribe nada', () => {
    const tam = statSync('data/contacts.aof').size
    for (let i = 0; i < 50; i++) mensaje('111@s.whatsapp.net', 'Ana')
    expect(statSync('data/contacts.aof').size).toBe(tam)
    mensaje('111@s.whatsapp.net', 'Ana María')
    expect(statSync('data/contacts.aof').size).toBeGreaterThan(tam)
    expect(winsiStore.getName('111@s.whatsapp.net')).toBe('Ana María')
  })

  it('cargar otra vez (cada reconexión) no relee ni pisa lo que hay en memoria', async () => {
    await winsiStore.load()
    expect(winsiStore.getName('111@s.whatsapp.net')).toBe('Ana María')
  })

  it('al pasar el tope se rotan los más viejos, también en el log', async () => {
    for (let i = 0; i < 6; i++) mensaje(`20${i}@s.whatsapp.net`, `N${i}`)
    expect(winsiStore.getContact('111@s.whatsapp.net')).toBeUndefined()
    expect(winsiStore.getContact('205@s.whatsapp.net')?.name).toBe('N5')
    const { Strenor } = await import('strenor')
    const otro = new Strenor({ aof: 'data/contacts.aof' })
    expect(otro.exists('c:111@s.whatsapp.net')).toBe(false)
    expect(JSON.parse(otro.getString('c:205@s.whatsapp.net')).name).toBe('N5')
    expect(otro.exists('g:1@g.us')).toBe(true)
    otro.close()
  })
})

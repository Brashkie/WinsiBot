// Inventarios y clanes en data/rpg.aof (src/core/persistence.ts): la migración
// desde los JSON de antes de la 9.6, y que guardar solo escriba lo que cambió.
import { existsSync, mkdirSync, mkdtempSync, readFileSync, statSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { afterAll, describe, expect, it, vi } from 'vitest'

const inventory = new Map()
const clanData = new Map()
const userClan = new Map()
const vacio = { tomarTocadas: () => [], has: () => false, size: 0, set() {} }

vi.mock('../src/core/logger.ts', () => ({ logger: { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} } }))
vi.mock('../src/core/events/index.ts', () => ({
  userData: vacio,
  groupConfigs: vacio,
  clanData,
  userClan,
  defaultUserData: () => ({}),
  defaultGroupConfig: () => ({}),
}))
vi.mock('../src/plugins/commands/rpg/rollwaifu.ts', () => ({ inventory, rebuildGroupClaims: () => {} }))

// persistence.ts trabaja sobre ./data: se corre en una carpeta temporal.
const antes = process.cwd()
const dir = mkdtempSync(join(tmpdir(), 'winsi-rpg-'))
process.chdir(dir)
mkdirSync('data')
afterAll(() => process.chdir(antes))

const inv = { 'a@s.whatsapp.net': [{ id: 1, nombre: 'Uno' }], 'b@s.whatsapp.net': [{ id: 2, nombre: 'Dos' }] }
const clanes = { clans: { DRG: { nombre: 'Dragones', miembros: ['a@s.whatsapp.net'] } }, userClan: { 'a@s.whatsapp.net': 'DRG' } }
writeFileSync('data/inventory.json', JSON.stringify(inv))
writeFileSync('data/clans.json', JSON.stringify(clanes))

const { loadAll, saveAll } = await import('../src/core/persistence.ts')

describe('inventarios y clanes', () => {
  it('el primer arranque migra los JSON al log y los deja como .migrated', async () => {
    await loadAll()
    expect(Object.fromEntries(inventory)).toEqual(inv)
    expect(clanData.get('DRG')).toEqual(clanes.clans.DRG)
    expect(userClan.get('a@s.whatsapp.net')).toBe('DRG')
    expect(existsSync('data/inventory.json')).toBe(false)
    expect(existsSync('data/clans.json')).toBe(false)
    expect(JSON.parse(readFileSync('data/inventory.json.migrated', 'utf8'))).toEqual(inv)
    expect(JSON.parse(readFileSync('data/clans.json.migrated', 'utf8'))).toEqual(clanes)
  })

  it('sin cambios, guardar no escribe nada', async () => {
    await saveAll()
    const tam = statSync('data/rpg.aof').size
    await saveAll()
    expect(statSync('data/rpg.aof').size).toBe(tam)
  })

  it('solo se agrega el inventario que cambió, y las bajas se borran', async () => {
    const tam = statSync('data/rpg.aof').size
    inventory.get('a@s.whatsapp.net').push({ id: 3, nombre: 'Tres' }) // como en rollwaifu
    await saveAll()
    const crecio = statSync('data/rpg.aof').size - tam
    expect(crecio).toBeGreaterThan(0)
    expect(crecio).toBeLessThan(200) // un inventario, no los dos

    inventory.delete('b@s.whatsapp.net')
    await saveAll()
    const { Strenor } = await import('strenor')
    const otro = new Strenor({ aof: 'data/rpg.aof' })
    expect(JSON.parse(otro.getString('inv:a@s.whatsapp.net'))).toHaveLength(2)
    expect(otro.exists('inv:b@s.whatsapp.net')).toBe(false)
    expect(JSON.parse(otro.getString('clans')).userClan).toEqual(clanes.userClan)
    otro.close()
  })
})

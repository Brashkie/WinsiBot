import { writeFile, readFile, mkdir, rename } from 'node:fs/promises'
import { existsSync } from 'node:fs'
import { createHash } from 'node:crypto'
import { Strenor } from 'strenor'
import { logger } from './logger.js'
import { userData, groupConfigs, clanData, userClan, defaultUserData, defaultGroupConfig } from './events/index.js'

// inventory y charCache se importan en tiempo de ejecución para evitar
// ciclos de dependencia con rollwaifu.ts
let _inventory: Map<string, any> | null = null
let _rebuildGroupClaims: (() => void) | null = null
async function getInventory() {
  if (!_inventory) {
    const mod = await import('../plugins/commands/rpg/rollwaifu.js')
    _inventory = mod.inventory
    _rebuildGroupClaims = mod.rebuildGroupClaims
  }
  return _inventory!
}

const DIR = './data'

// ─── Escritura atómica ────────────────────────────────────────────────────────
// Dos problemas reales cuando dos atomicWrite() al MISMO path se solapan
// (p. ej. el autoguardado cada 30s coincidiendo con el guardado final al
// cerrar sesión/SIGTERM/SIGINT):
//  1. Con un nombre de temporal fijo, ambas escrituras comparten el mismo
//     ".tmp" — el primer rename() que termina se lo lleva, y el segundo
//     falla con ENOENT porque ya no existe.
//  2. Aun con temporales únicos por-llamada (arreglando el ENOENT), en
//     Windows dos rename() concurrentes hacia el MISMO destino final pueden
//     fallar con EPERM — NTFS bloquea brevemente el destino durante un
//     rename, y el segundo choca contra ese lock (confirmado con una prueba
//     de 10 escrituras concurrentes reales).
// La solución real es serializar: nunca dejar que dos escrituras al mismo
// path corran a la vez. _writeLocks encadena cada atomicWrite() al anterior
// PARA ESE PATH — nunca se solapan, sea cual sea el resultado del anterior.
// Escrituras a paths DISTINTOS (users.json vs groups.json, etc.) siguen
// corriendo en paralelo entre sí, sin perder el paralelismo de saveAll().
let _writeSeq = 0
const _writeLocks = new Map<string, Promise<void>>()

async function atomicWrite(path: string, data: string): Promise<void> {
  const prevLock = _writeLocks.get(path) ?? Promise.resolve()

  const thisWrite = prevLock.then(async () => {
    await mkdir(DIR, { recursive: true })
    const tmp = `${path}.${process.pid}.${++_writeSeq}.tmp`
    await writeFile(tmp, data, 'utf-8')
    await rename(tmp, path)
  })

  // El anchor guardado para el próximo encadenamiento NUNCA debe rechazar
  // (si no, un fallo acá rompería la cola para las próximas escrituras a
  // este path) — pero thisWrite (lo que se devuelve) sí preserva el error
  // real para que saveGroups()/etc. lo loguee normalmente.
  _writeLocks.set(path, thisWrite.then(() => {}, () => {}))

  return thisWrite
}

// ─── Store de usuarios (log de deltas) ───────────────────────────────────────
// users.json eran 2.2 MB reescritos ENTEROS cada 30s. Como xp.ts da XP en cada
// mensaje, en horas activas siempre había algún cambio, así que el hash de
// writeIfChanged() casi nunca lo salvaba: ~6 GB/día para persistir unos pocos
// cientos de bytes que de verdad cambiaron.
//
// Ahora cada usuario es una clave suya en un log append-only. En cada ciclo se
// serializa todo igual (no hay forma barata de saber qué cambió sin hacerlo:
// userData se muta en 111 sitios, muchos directamente sobre el objeto que
// devuelve getUserData), pero solo se ESCRIBEN los que cambiaron — de 2.2 MB
// por ciclo a ~870 bytes por usuario tocado. Hashear los 2557 uno por uno
// cuesta 27 ms contra los 24 ms de hashear el archivo entero: la granularidad
// fina sale casi gratis.
//
// El valor se guarda con setString() del JSON ya serializado para el hash, en
// vez de set(), para no pagar una segunda serialización dentro de strenor.
const USERS_AOF   = `${DIR}/users.aof`
const USERS_JSON  = `${DIR}/users.json`
const USERS_BAK   = `${DIR}/users.json.migrated`
const USER_PREFIX = 'user:'

// Compactar cuando el log crezca a más de 4x los datos vivos (~900 B por
// usuario). Sin esto crecería sin tope —cada delta se apendea— y el replay del
// arranque se volvería más lento cada día.
const COMPACT_FACTOR    = 4
const COMPACT_MIN_BYTES = 8 * 1024 * 1024

const sha1 = (s: string): string => createHash('sha1').update(s).digest('hex')

// jid → hash del último estado escrito. Sirve además para detectar bajas:
// un jid acá que ya no esté en userData es un usuario borrado (resetuser.ts).
const _userHash = new Map<string, string>()

let _userStore: Strenor | null = null

function userStore(): Strenor {
  if (!_userStore) {
    _userStore = new Strenor({ aof: USERS_AOF })
    const rec = _userStore.recovery
    if (rec?.truncated) {
      logger.warn(`Persistence: cola del log de usuarios truncada — ${rec.applied} registros aplicados`)
    }
  }
  return _userStore
}

// ─── Grupos (log de deltas) ──────────────────────────────────────────────────
// Lo mismo que los usuarios, por la misma razón en chico: groups.json eran
// 288 KB (449 grupos) serializados y hasheados enteros cada 30 s —1,4 ms de CPU
// por ciclo, ~4 s al día— para descubrir casi siempre que no cambió nada, y
// reescritos enteros cuando un admin tocaba un interruptor. Ahora cada grupo es
// una clave del log y se miran solo los que se pidieron (groupConfigs es un
// MapConTocados): ~640 bytes por grupo que cambió.
const GROUPS_AOF   = `${DIR}/groups.aof`
const GROUPS_JSON  = `${DIR}/groups.json`
const GROUPS_BAK   = `${DIR}/groups.json.migrated`
const GROUP_PREFIX = 'group:'

const _groupHash = new Map<string, string>()
let _groupStore: Strenor | null = null

function groupStore(): Strenor {
  if (!_groupStore) {
    _groupStore = new Strenor({ aof: GROUPS_AOF })
    const rec = _groupStore.recovery
    if (rec?.truncated) {
      logger.warn(`Persistence: cola del log de grupos truncada — ${rec.applied} registros aplicados`)
    }
  }
  return _groupStore
}

// ─── Inventario y clanes (log de deltas) ─────────────────────────────────────
// Hasta la 9.5 eran inventory.json (120 KB) y clans.json, reescritos enteros
// cada vez que alguien reclamaba un personaje. Ahora van a un log propio: cada
// inventario es una clave (`inv:<jid>`) y los clanes, que son pocos, una sola
// (`clans`). Las listas del inventario se mutan en su sitio (push/splice en
// rollwaifu), así que se compara por hash como con los usuarios, pero solo se
// escribe lo que cambió.
const RPG_AOF    = `${DIR}/rpg.aof`
const INV_JSON   = `${DIR}/inventory.json`
const CLANS_JSON = `${DIR}/clans.json`
const INV_PREFIX = 'inv:'
const CLANS_KEY  = 'clans'

const _invHash = new Map<string, string>()
let _clansHash: string | null = null
let _rpgStore: Strenor | null = null

function rpgStore(): Strenor {
  if (!_rpgStore) {
    _rpgStore = new Strenor({ aof: RPG_AOF })
    const rec = _rpgStore.recovery
    if (rec?.truncated) {
      logger.warn(`Persistence: cola del log de inventarios truncada — ${rec.applied} registros aplicados`)
    }
  }
  return _rpgStore
}

const clansJson = () => JSON.stringify({ clans: Object.fromEntries(clanData), userClan: Object.fromEntries(userClan) })

function maybeCompactUsers(store: Strenor): void {
  const size = store.aofSize()
  if (size < COMPACT_MIN_BYTES) return
  if (size <= userData.size * 900 * COMPACT_FACTOR) return
  const after = store.compact()
  logger.info(`Persistence: log de usuarios compactado — ${(size / 1024 / 1024).toFixed(1)} MB → ${(after / 1024 / 1024).toFixed(1)} MB`)
}

// ─── Carga ────────────────────────────────────────────────────────────────────
export async function loadAll(): Promise<void> {
  await loadUsers()
  await loadGroups()
  await loadInventory()
  await loadClans()
}

async function loadUsers(): Promise<void> {
  try {
    const store = userStore()
    const keys  = store.keys().filter(k => k.startsWith(USER_PREFIX))

    // Primer arranque tras el cambio de formato: sembrar el log desde el
    // users.json de siempre. El original NO se borra, se renombra a
    // users.json.migrated — si el log se pierde, se restaura con:
    //   node scripts/users.js import data/users.json.migrated
    if (keys.length === 0) {
      if (existsSync(USERS_JSON)) { await migrateUsersFromJson(store); return }
      if (existsSync(USERS_BAK)) {
        // El log está vacío pero hay un respaldo de la migración. No se carga
        // solo: un log vacío también es lo que deja un reset deliberado, y
        // resucitar datos viejos por las nuestras sería peor que no hacer nada.
        logger.warn(`Persistence: log de usuarios vacío, pero existe ${USERS_BAK} — restaurar con: node scripts/users.js import ${USERS_BAK}`)
      }
      return
    }

    for (const key of keys) {
      const json = store.getString(key)
      if (!json) continue
      const jid  = key.slice(USER_PREFIX.length)
      const data = JSON.parse(json)
      // Mezclar con defaults para rellenar campos nuevos que no existían antes
      const merged = { ...defaultUserData(data.name ?? ''), ...data }
      userData.set(jid, merged)
      // El hash se toma del objeto YA mezclado, no del JSON leído: si no, el
      // primer saveUsers() vería un hash distinto para los 2557 y reescribiría
      // el padrón entero en cada arranque. Los defaults rellenados se
      // persisten cuando ese usuario cambie por cualquier otro motivo; volver
      // a rellenarlos en cada carga es idempotente.
      _userHash.set(jid, sha1(JSON.stringify(merged)))
    }

    logger.info(`Persistence: ${userData.size} usuarios cargados`)
    maybeCompactUsers(store)
  } catch (err) {
    logger.error({ err }, 'Persistence: error cargando el log de usuarios')
  }
}

async function migrateUsersFromJson(store: Strenor): Promise<void> {
  const raw: Record<string, any> = JSON.parse(await readFile(USERS_JSON, 'utf-8'))
  store.batch(() => {
    for (const [jid, data] of Object.entries(raw)) {
      const merged = { ...defaultUserData(data.name ?? ''), ...data }
      userData.set(jid, merged)
      const json = JSON.stringify(merged)
      store.setString(`${USER_PREFIX}${jid}`, json)
      _userHash.set(jid, sha1(json))
    }
  })
  await rename(USERS_JSON, USERS_BAK)
  logger.info(`Persistence: ${userData.size} usuarios migrados a ${USERS_AOF} (respaldo en ${USERS_BAK})`)
}

// Migración única: `autolevelup` pasó de default true → false, pero los
// grupos que ya tenían groups.json guardado de antes tienen el valor viejo
// escrito explícito (saveGroups serializa el objeto completo, no un diff),
// así que el nuevo default en código no les llega — hay que bajarlo una
// sola vez acá. El marker evita que esto vuelva a pisar a un admin que
// después lo prenda a propósito con !on levelup.
const MIGRATIONS_PATH = `${DIR}/.migrations.json`

async function loadMigrations(): Promise<Record<string, boolean>> {
  try {
    return JSON.parse(await readFile(MIGRATIONS_PATH, 'utf-8'))
  } catch {
    return {}
  }
}

async function saveMigrations(migrations: Record<string, boolean>): Promise<void> {
  await atomicWrite(MIGRATIONS_PATH, JSON.stringify(migrations))
}

async function loadGroups(): Promise<void> {
  try {
    const store = groupStore()
    const keys  = store.keys().filter(k => k.startsWith(GROUP_PREFIX))

    // Primer arranque con el log: sembrarlo desde groups.json, que se renombra
    // a groups.json.migrated (restaurar con: npm run groups:import -- data/groups.json.migrated).
    if (keys.length === 0) {
      if (existsSync(GROUPS_JSON)) { await migrateGroupsFromJson(store); return }
      if (existsSync(GROUPS_BAK)) {
        logger.warn(`Persistence: log de grupos vacío, pero existe ${GROUPS_BAK} — restaurar con: npm run groups:import -- ${GROUPS_BAK}`)
      }
      return
    }

    for (const key of keys) {
      const json = store.getString(key)
      if (!json) continue
      const jid = key.slice(GROUP_PREFIX.length)
      const merged = { ...defaultGroupConfig(), ...JSON.parse(json) }
      groupConfigs.set(jid, merged)
      // Del objeto ya mezclado, como con los usuarios: si no, el primer
      // guardado reescribiría todos los grupos en cada arranque.
      _groupHash.set(jid, sha1(JSON.stringify(merged)))
    }
    logger.info(`Persistence: ${groupConfigs.size} grupos cargados`)
    if (store.aofSize() > Math.max(1024 * 1024, groupConfigs.size * 700 * COMPACT_FACTOR)) store.compact()
  } catch (err) {
    logger.error({ err }, 'Persistence: error cargando el log de grupos')
  }
}

async function migrateGroupsFromJson(store: Strenor): Promise<void> {
  const path = GROUPS_JSON
  try {
    const raw: Record<string, any> = JSON.parse(await readFile(path, 'utf-8'))
    const migrations = await loadMigrations()
    const needsAutolevelupMigration = !migrations.autolevelupOffByDefault

    store.batch(() => {
      for (const [jid, cfg] of Object.entries(raw)) {
        if (needsAutolevelupMigration) cfg.autolevelup = false
        const merged = { ...defaultGroupConfig(), ...cfg }
        groupConfigs.set(jid, merged)
        const json = JSON.stringify(merged)
        store.setString(`${GROUP_PREFIX}${jid}`, json)
        _groupHash.set(jid, sha1(json))
      }
    })
    await rename(GROUPS_JSON, GROUPS_BAK)

    if (needsAutolevelupMigration) {
      migrations.autolevelupOffByDefault = true
      await saveMigrations(migrations)
      logger.info(`Persistence: migración aplicada — autolevelup desactivado en ${groupConfigs.size} grupos existentes`)
    }

    logger.info(`Persistence: ${groupConfigs.size} grupos migrados a ${GROUPS_AOF} (respaldo en ${GROUPS_BAK})`)
  } catch (err) {
    logger.error({ err }, 'Persistence: error migrando groups.json')
  }
}

async function loadInventory(): Promise<void> {
  try {
    const store = rpgStore()
    const inv = await getInventory()
    const keys = store.keys().filter(k => k.startsWith(INV_PREFIX))
    if (keys.length === 0 && existsSync(INV_JSON)) {
      // Primer arranque con el log: sembrarlo desde inventory.json, que queda
      // como inventory.json.migrated (no se borra).
      const raw: Record<string, any[]> = JSON.parse(await readFile(INV_JSON, 'utf-8'))
      store.batch(() => {
        for (const [jid, chars] of Object.entries(raw)) {
          inv.set(jid, chars)
          const json = JSON.stringify(chars)
          store.setString(`${INV_PREFIX}${jid}`, json)
          _invHash.set(jid, sha1(json))
        }
      })
      await rename(INV_JSON, `${INV_JSON}.migrated`)
      logger.info(`Persistence: ${inv.size} inventarios migrados a ${RPG_AOF}`)
    } else {
      for (const key of keys) {
        const json = store.getString(key)
        if (!json) continue
        const jid = key.slice(INV_PREFIX.length)
        inv.set(jid, JSON.parse(json))
        _invHash.set(jid, sha1(json))
      }
    }
    // Reconstruye el índice de exclusividad por grupo desde el inventario
    // recién cargado — sin esto, tras reiniciar el bot los personajes ya
    // reclamados volverían a estar disponibles en su grupo.
    _rebuildGroupClaims?.()
    logger.info(`Persistence: ${inv.size} inventarios cargados`)
  } catch (err) {
    logger.error({ err }, 'Persistence: error cargando los inventarios')
  }
}

async function loadClans(): Promise<void> {
  try {
    const store = rpgStore()
    let json = store.getString(CLANS_KEY)
    let migrado = false
    if (json == null && existsSync(CLANS_JSON)) {
      json = await readFile(CLANS_JSON, 'utf-8')
      migrado = true
    }
    if (json == null) return
    const raw = JSON.parse(json)
    for (const [tag, clan] of Object.entries(raw.clans ?? {})) {
      clanData.set(tag, clan as any)
    }
    for (const [jid, tag] of Object.entries(raw.userClan ?? {})) {
      userClan.set(jid, tag as string)
    }
    if (migrado) {
      const actual = clansJson()
      store.setString(CLANS_KEY, actual)
      _clansHash = sha1(actual)
      await rename(CLANS_JSON, `${CLANS_JSON}.migrated`)
      logger.info(`Persistence: clanes migrados a ${RPG_AOF}`)
    } else {
      _clansHash = sha1(clansJson())
    }
    logger.info(`Persistence: ${clanData.size} clanes cargados`)
  } catch (err) {
    logger.error({ err }, 'Persistence: error cargando los clanes')
  }
}

// ─── Guardado ─────────────────────────────────────────────────────────────────
export async function saveAll(): Promise<void> {
  await Promise.all([saveUsers(), saveGroups(), saveInventory(), saveClans()])
}

async function saveUsers(): Promise<void> {
  try {
    const store = userStore()

    store.batch(() => {
      // Solo los que pudieron cambiar desde el último guardado (ver
      // MapConTocados en events/index.ts). Antes eran todos, cada 30 s.
      for (const [jid, data] of userData.tomarTocadas()) {
        const json = JSON.stringify(data)
        const hash = sha1(json)
        if (_userHash.get(jid) === hash) continue
        store.setString(`${USER_PREFIX}${jid}`, json)
        _userHash.set(jid, hash)
      }

      // Bajas: un jid con hash guardado que ya no está en userData es un
      // usuario borrado (resetuser.ts). Sin esto volvería del log al reiniciar.
      for (const jid of _userHash.keys()) {
        if (userData.has(jid)) continue
        store.del(`${USER_PREFIX}${jid}`)
        _userHash.delete(jid)
      }
    })

    maybeCompactUsers(store)
  } catch (err) {
    logger.error({ err }, 'Persistence: error guardando el log de usuarios')
  }
}

async function saveGroups(): Promise<void> {
  try {
    const store = groupStore()
    store.batch(() => {
      for (const [jid, cfg] of groupConfigs.tomarTocadas()) {
        const json = JSON.stringify(cfg)
        const hash = sha1(json)
        if (_groupHash.get(jid) === hash) continue
        store.setString(`${GROUP_PREFIX}${jid}`, json)
        _groupHash.set(jid, hash)
      }
    })
    if (store.aofSize() > Math.max(8 * 1024 * 1024, groupConfigs.size * 700 * COMPACT_FACTOR)) store.compact()
  } catch (err) {
    logger.error({ err }, 'Persistence: error guardando el log de grupos')
  }
}

async function saveInventory(): Promise<void> {
  try {
    const inv = await getInventory()
    const store = rpgStore()
    store.batch(() => {
      for (const [jid, chars] of inv) {
        const json = JSON.stringify(chars)
        const hash = sha1(json)
        if (_invHash.get(jid) === hash) continue
        store.setString(`${INV_PREFIX}${jid}`, json)
        _invHash.set(jid, hash)
      }
      // Bajas: un inventario que ya no está en el mapa se borra del log.
      for (const jid of _invHash.keys()) {
        if (inv.has(jid)) continue
        store.del(`${INV_PREFIX}${jid}`)
        _invHash.delete(jid)
      }
    })
    maybeCompactRpg(store)
  } catch (err) {
    logger.error({ err }, 'Persistence: error guardando los inventarios')
  }
}

async function saveClans(): Promise<void> {
  try {
    const json = clansJson()
    const hash = sha1(json)
    if (hash === _clansHash) return
    rpgStore().setString(CLANS_KEY, json)
    _clansHash = hash
  } catch (err) {
    logger.error({ err }, 'Persistence: error guardando los clanes')
  }
}

function maybeCompactRpg(store: Strenor): void {
  const vivos = _invHash.size * 600 + 4096
  if (store.aofSize() > Math.max(COMPACT_MIN_BYTES, vivos * COMPACT_FACTOR)) store.compact()
}

// ─── Auto-guardado periódico ──────────────────────────────────────────────────
let _timer: ReturnType<typeof setInterval> | null = null

export function startAutoSave(intervalMs = 30_000): void {
  if (_timer) clearInterval(_timer)
  _timer = setInterval(() => saveAll().catch(() => {}), intervalMs)
  _timer.unref()   // no impide que el proceso salga si no hay más trabajo
  logger.debug(`Persistence: auto-guardado cada ${intervalMs / 1000}s`)
}

/** Frena el ticker periódico — llamar antes del guardado final al apagar
 *  (SIGINT/SIGTERM/logout), para no competir con un autoguardado en curso. */
export function stopAutoSave(): void {
  if (_timer) clearInterval(_timer)
  _timer = null
}

// Igual que hacía lib/db.ts: solo 'exit'. index.ts ya tiene el shutdown
// completo, y 'exit' corre siempre al final sin importar cómo salió el proceso.
// Con fsync desactivado los writes ya están en manos del SO al volver de set(),
// así que un crash del proceso no pierde nada aunque no se llegue a cerrar.
process.once('exit', () => { _userStore?.close(); _groupStore?.close(); _rpgStore?.close() })

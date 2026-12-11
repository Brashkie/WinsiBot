// Creado por Hepein Oficial x HepeinBaileys

import type { WASocket, Contact } from '@whiskeysockets/baileys'
import { readFile, mkdir, rename } from 'node:fs/promises'
import { existsSync } from 'node:fs'
import { Strenor } from 'strenor'
import { logger } from './logger.js'
import { setGroupMetadata } from './groupCache.js'
import { conocer } from '@lib/whatsapp/phoneGuard.js'
import { config } from '@config'

// ─── Tipos ────────────────────────────────────────────────────────────────────
export interface StoreContact {
  id:      string
  name?:   string
  notify?: string
  lid?:    string
}

interface ExtendedContact extends Contact {
  lid?: string
}

interface ExtendedParticipant {
  id:    string
  admin: string | null
  lid?:  string
}

type StoreChat = { id: string; name?: string }

// Hasta la 8.14.0 se guardaban también los últimos 20 mensajes COMPLETOS de
// cada chat privado —el objeto entero de Baileys, con miniaturas en base64 de
// hasta 162 KB—, en memoria y reescritos a disco con todo lo demás. Nadie los
// leía: ni un solo llamador de getMessages(), y al socket no se le pasa
// getMessage. Eran 2 de los 3,6 MB de store.json, serializados en cada
// guardado. Un store.json viejo los trae todavía: se descartan al cargar y
// desaparecen del archivo en el próximo guardado.
//
// Desde la 9.6 el store va a un log de strenor (data/contacts.aof), una clave
// por contacto (`c:<jid>`) y por chat (`g:<jid>`), y se escribe al momento
// solo lo que cambió de verdad. Antes era store.json (365 KB) reescrito entero
// cada 30 s mientras hubiera mensajes, porque cada mensaje con pushName lo
// marcaba como cambiado aunque el contacto fuera idéntico.
const AOF        = './data/contacts.aof'
const JSON_VIEJO = './data/store.json'
const C = 'c:'
const G = 'g:'
// Rotar contactos cuando superan este límite (LRU aproximado) — configurable
// por env (MAX_CONTACTS), ver src/config.ts
const MAX_CONTACTS      = config.maxContacts

/**
 * Un contacto que no aporta nada: sin nombre, y sin un LID que lleve a otro
 * jid (o con un LID que apunta a sí mismo). Las entradas inversas —clave LID,
 * id con el jid real— sí sirven y se conservan.
 */
function esVacio(clave: string, c: StoreContact): boolean {
  if (c.name || c.notify) return false
  if (c.id && c.id !== clave) return false
  return !c.lid || c.lid === clave
}

// ─── Store ────────────────────────────────────────────────────────────────────
class WinsiStore {
  // Map y no objeto: el tamaño sale sin recorrer la tabla, y el orden de
  // inserción sirve para rotar los más viejos.
  private contactos = new Map<string, StoreContact>()
  private chatsData: Record<string, StoreChat> = {}
  private db: Strenor | null = null

  private lidMap  = new Map<string, string>()
  private nameMap = new Map<string, string>()

  // Coalescing + debounce para preloadGroup: una ráfaga de eventos del mismo
  // grupo (p. ej. varios group-participants.update seguidos) colapsa en un
  // solo fetch de groupMetadata en vez de uno por evento.
  private preloadTimers   = new Map<string, ReturnType<typeof setTimeout>>()
  private preloadInFlight = new Map<string, Promise<void>>()


  // ─── Persistencia ───────────────────────────────────────────────────────────

  /** Una sola vez por proceso: connect() lo llama en cada reconexión, y lo
   *  que está en memoria ya es lo último (el log se escribe al momento). */
  async load(): Promise<void> {
    if (this.db) return
    try {
      await mkdir('./data', { recursive: true })
      const db = new Strenor({ aof: AOF })
      this.db = db
      if (db.recovery?.truncated) logger.warn('Store: el último registro del log estaba cortado y se descartó')
      process.once('exit', () => db.close())

      const claves = db.keys()
      if (claves.length === 0 && existsSync(JSON_VIEJO)) {
        await this.migrar(db)
      } else {
        for (const k of claves) {
          const json = db.getString(k)
          if (!json) continue
          if (k.startsWith(C)) this.contactos.set(k.slice(C.length), JSON.parse(json))
          else if (k.startsWith(G)) this.chatsData[k.slice(G.length)] = JSON.parse(json)
        }
      }

      for (const [jid, c] of this.contactos) {
        if (c.name || c.notify) this.nameMap.set(jid, c.name ?? c.notify ?? '')
        if (c.lid)              this.lidMap.set(c.lid, jid)
        // Un contacto es de alguien: su número se tapa al salir (lib/whatsapp/phoneGuard.ts).
        conocer(jid); conocer(c.lid)
      }
      this.compactar()
    } catch (err) {
      logger.error({ err }, 'Store: error al cargar')
    }
  }

  /** De store.json (hasta la 9.5) al log; el JSON queda como store.json.migrated. */
  private async migrar(db: Strenor): Promise<void> {
    const leido = JSON.parse(await readFile(JSON_VIEJO, 'utf-8')) as {
      contacts?: Record<string, StoreContact>
      chats?: Record<string, StoreChat>
    }
    let vacios = 0
    db.batch(() => {
      for (const [jid, c] of Object.entries(leido.contacts ?? {})) {
        if (esVacio(jid, c)) { vacios++; continue }
        this.contactos.set(jid, c)
        db.setString(C + jid, JSON.stringify(c))
      }
      for (const [jid, chat] of Object.entries(leido.chats ?? {})) {
        this.chatsData[jid] = chat
        db.setString(G + jid, JSON.stringify(chat))
      }
    })
    await rename(JSON_VIEJO, `${JSON_VIEJO}.migrated`)
    logger.info(`Store: ${this.contactos.size} contactos migrados a ${AOF}${vacios ? ` (${vacios} sin información descartados)` : ''}`)
  }

  /** Compacta el log cuando pasa de 4 veces lo vivo (~150 B por entrada). */
  private compactar(): void {
    const db = this.db
    if (!db) return
    const vivo = (this.contactos.size + Object.keys(this.chatsData).length) * 150
    if (db.aofSize() > Math.max(4 * 1024 * 1024, vivo * 4)) db.compact()
  }

  private ponerContacto(jid: string, c: StoreContact): void {
    const viejo = this.contactos.get(jid)
    if (viejo && viejo.id === c.id && viejo.name === c.name && viejo.notify === c.notify && viejo.lid === c.lid) return
    this.contactos.set(jid, c)
    this.db?.setString(C + jid, JSON.stringify(c))
  }

  private ponerChat(jid: string, chat: StoreChat): void {
    const viejo = this.chatsData[jid]
    if (viejo && viejo.name === chat.name) return
    this.chatsData[jid] = chat
    this.db?.setString(G + jid, JSON.stringify(chat))
  }

  // ─── Registrar contacto ─────────────────────────────────────────────────────
  private registerContact(id: string, name?: string, lid?: string): void {
    conocer(id); conocer(lid)
    const existing = this.contactos.get(id) ?? { id }
    // Un participante de un grupo con LID llega con id = lid y sin nombre: un
    // LID que apunta a sí mismo, que no resuelve nada. Eran el 90% de la
    // tabla (17.989 de 20.070 en una cuenta real).
    if (!name && !existing.name && !existing.notify && (!lid || lid === id) && !existing.lid) return

    const updated: StoreContact = {
      id,
      ...(name ?? existing.name   ? { name:   name ?? existing.name }   : {}),
      ...(name ?? existing.notify ? { notify: name ?? existing.notify } : {}),
      ...(lid  ?? existing.lid    ? { lid:    lid  ?? existing.lid }    : {}),
    }

    this.ponerContacto(id, updated)

    if (name) this.nameMap.set(id, name)
    if (lid) {
      this.lidMap.set(lid, id)
      this.ponerContacto(lid, { id, lid })
    }
  }

  // ─── Rotar contactos cuando la tabla crece demasiado ───────────────────────
  private trimContacts(): void {
    let excess = this.contactos.size - MAX_CONTACTS
    if (excess <= 0) return
    this.db?.batch(() => {
      for (const k of this.contactos.keys()) {
        if (excess-- <= 0) break
        this.contactos.delete(k)
        this.nameMap.delete(k)
        this.lidMap.delete(k)
        this.db?.del(C + k)
      }
    })
    this.compactar()
  }

  // ─── Precargar desde datos ya obtenidos (sin request extra) ────────────────
  preloadFromData(groupJid: string, metadata: any): void {
    try {
      for (const p of (metadata.participants ?? []) as ExtendedParticipant[]) {
        this.registerContact(p.id, undefined, p.lid)
      }
      this.ponerChat(groupJid, {
        id: groupJid,
        ...(metadata.subject ? { name: metadata.subject } : {}),
      })
    } catch (err) {
      logger.warn({ err }, 'Store: error en preloadFromData')
    }
  }

  // ─── Precargar grupo con request (coalescing) ──────────────────────────────
  async preloadGroup(sock: WASocket, groupJid: string): Promise<void> {
    const inFlight = this.preloadInFlight.get(groupJid)
    if (inFlight) return inFlight

    const run = (async () => {
      try {
        const metadata = await sock.groupMetadata(groupJid)
        this.preloadFromData(groupJid, metadata)
        setGroupMetadata(groupJid, metadata)
      } catch (err) {
        logger.debug({ err }, 'Store: no se pudo precargar grupo')
      } finally {
        this.preloadInFlight.delete(groupJid)
      }
    })()

    this.preloadInFlight.set(groupJid, run)
    return run
  }

  /** Debounce ~2s — colapsa ráfagas de eventos del mismo grupo en un solo fetch. */
  schedulePreloadGroup(sock: WASocket, groupJid: string): void {
    const existing = this.preloadTimers.get(groupJid)
    if (existing) clearTimeout(existing)
    const timer = setTimeout(() => {
      this.preloadTimers.delete(groupJid)
      void this.preloadGroup(sock, groupJid)
    }, 2_000)
    timer.unref()
    this.preloadTimers.set(groupJid, timer)
  }

  // ─── Bind a eventos de Baileys ──────────────────────────────────────────────
  bind(sock: WASocket): void {
    sock.ev.on('contacts.update', (updates) => {
      for (const c of updates as ExtendedContact[]) {
        if (!c.id) continue
        this.registerContact(c.id, c.name ?? c.notify, c.lid)
      }
    })

    sock.ev.on('chats.upsert', (chats) => {
      for (const chat of chats) {
        this.ponerChat(chat.id, {
          id: chat.id,
          ...((chat as any).name ?? (chat as any).subject
            ? { name: (chat as any).name ?? (chat as any).subject }
            : {}),
        })
      }
    })

    sock.ev.on('messages.upsert', ({ messages }) => {
      for (const msg of messages) {
        const sender   = msg.key.participant ?? msg.key.remoteJid ?? ''
        const pushName = msg.pushName ?? ''

        if (sender && pushName) {
          this.registerContact(sender, pushName)

          if (sender.includes('@lid')) {
            const num = sender.replace('@lid', '').replace(/[^0-9]/g, '')
            if (num) {
              const normalJid = `${num}@s.whatsapp.net`
              this.lidMap.set(sender, normalJid)
              this.nameMap.set(normalJid, pushName)
              this.registerContact(normalJid, pushName, sender)
            }
          }
        }

      }

      // Rotar si la tabla de contactos creció mucho
      if (this.contactos.size > MAX_CONTACTS) this.trimContacts()
    })

    sock.ev.on('groups.update', (updates) => {
      for (const update of updates) {
        if (update.id) this.schedulePreloadGroup(sock, update.id)
      }
    })

    sock.ev.on('group-participants.update', ({ id }) => {
      this.schedulePreloadGroup(sock, id)
    })
  }

  // ─── Resolver JID ───────────────────────────────────────────────────────────
  resolveJid(id: string): { jid: string; name: string } {
    if (!id) return { jid: id, name: '' }

    if (id.endsWith('@s.whatsapp.net')) {
      return { jid: id, name: this.nameMap.get(id) ?? id.replace('@s.whatsapp.net', '') }
    }

    const mapped = this.lidMap.get(id)
    if (mapped) {
      return { jid: mapped, name: this.nameMap.get(mapped) ?? mapped.replace('@s.whatsapp.net', '') }
    }

    const contact = this.contactos.get(id)
    if (contact) {
      const jid  = contact.id.endsWith('@s.whatsapp.net')
        ? contact.id
        : `${contact.id.replace(/[^0-9]/g, '')}@s.whatsapp.net`
      const name = contact.name ?? contact.notify ?? this.nameMap.get(jid) ?? jid.replace('@s.whatsapp.net', '')
      return { jid, name }
    }

    const num         = id.replace('@lid', '').replace(/[^0-9]/g, '')
    const fallbackJid = `${num}@s.whatsapp.net`
    return { jid: fallbackJid, name: this.nameMap.get(fallbackJid) ?? num }
  }

  // ─── Getters ─────────────────────────────────────────────────────────────────
  getContact(jid: string): StoreContact | undefined {
    return this.contactos.get(jid)
  }

  getName(jid: string): string {
    return this.nameMap.get(jid)
      ?? this.contactos.get(jid)?.name
      ?? this.contactos.get(jid)?.notify
      ?? jid.replace('@s.whatsapp.net', '').replace('@lid', '')
  }

  get chats() { return this.chatsData }
}

export const winsiStore = new WinsiStore()

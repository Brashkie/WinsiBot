/**
 * Session client — interfaz TypeScript para winsibot-session-api (Rust)
 * Guarda las creds de Baileys con escritura atómica, snapshots y recuperación.
 * Si el servidor Rust no está corriendo, todas las llamadas fallan silenciosamente.
 */

import { logger } from '@core/logger.js'
import type { Numero } from '../whatsapp/phoneGuard.js'
import { rustCircuit } from '@lib/util/circuitBreaker.js'
import { rustRequest } from '@lib/api/rustHttp.js'

// ─── Fetch helper ─────────────────────────────────────────────────────────────
// Timeout hardcoded de 3s — Rust debe responder sub-ms, 3s es el worst-case.
// Sin timeout, un Rust colgado (no offline) acumula promesas pendientes para
// siempre y eventualmente agota la memoria del proceso Node.
const FETCH_TIMEOUT_MS = 3_000

// `allowNon2xx`: /rate/check devuelve HTTP 429 A PROPÓSITO cuando bloquea a
// alguien (con ok:true en el body — es una respuesta válida, no una falla de
// Rust). Sin este flag, ese 429 se confundía con "Rust no responde" y
// checkRate() caía a su fallback fail-open (`{allowed: true}`) — el rate
// limiter de Rust JAMÁS bloqueaba a nadie en la práctica, sin importar cuánto
// spameara un sender.
// `timeoutMs`: casi todo en Rust es sub-ms y usa el default de 3s, pero
// /sessions/signal/clear hace I/O real de archivos (puede borrar cientos de
// session-*.json) y /write hace un fsync() real por cada respaldo de creds —
// en Windows con antivirus de por medio, cualquiera de las dos puede tardar
// más de 3s de verdad (confirmado en vivo: "AbortError: This operation was
// aborted" en ambos endpoints), abortando una operación que Rust sí iba a
// terminar bien.
/** Lo que devuelve GET /antiban/status (ver `Estado` en antiban.rs). */
export interface AntibanEstado {
  ultimoMinuto: number
  ultimaHora: number
  ultimas24h: number
  /** 1 el día que se vinculó; null fuera del calentamiento. */
  diaCalentamiento: number | null
  tope24h: number | null
  enfriadaMs: number
  contactosEnEspera: number
}

async function apiFetch<T>(
  path: string, init?: RequestInit, opts?: { allowNon2xx?: boolean; timeoutMs?: number },
): Promise<T> {
  // Circuito abierto: fallar ya, sin pagar el timeout.
  if (!rustCircuit.canAttempt()) throw new Error('Rust API no disponible (circuito abierto)')


  // Lo que mide el circuito es si Rust CONTESTA, no si nos gustó la respuesta.
  // Un 429 de /rate/check (bloqueo intencional, ver allowNon2xx arriba) o un
  // error de negocio significan que Rust está vivo: contarlos abriría el
  // circuito justo cuando el rate limiter está haciendo su trabajo. Solo
  // cuenta como caída no llegar a tener respuesta — timeout, conexión
  // rechazada, DNS.
  let responded = false
  try {
    // El cliente único (rustHttp.ts). Acá era `fetch`, que en Windows tardaba
    // ~14 ms por llamada contra ~0,3 ms de este, y por acá pasan checkRate en
    // cada mensaje y el antiban en CADA envío.
    const method = (init?.method ?? 'GET') as 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE'
    const r = await rustRequest(method, path, init?.body ? JSON.parse(String(init.body)) : undefined, {
      timeout: opts?.timeoutMs ?? FETCH_TIMEOUT_MS,
    })
    const res = { ok: r.status >= 200 && r.status < 300, status: r.status, json: async () => r.data }
    // Cualquier respuesta HTTP es Rust vivo, tenga o no un JSON adentro. Antes
    // esto se marcaba DESPUES de parsear, y una ruta que el binario no conoce
    // —un 404 sin cuerpo, el caso de un bot actualizado con un binario de
    // Rust viejo— contaba como caída: con /antiban/permit en cada envío, eso
    // abría el circuito y cortaba TODAS las funciones de Rust.
    responded = true
    rustCircuit.recordSuccess()
    const json = (await res.json().catch(() => ({ ok: false, error: `HTTP ${res.status}` }))) as T & {
      ok: boolean
      error?: string
    }

    if (!json.ok || (!opts?.allowNon2xx && !res.ok)) throw new Error(json.error ?? `HTTP ${res.status}`)
    return json
  } catch (err) {
    if (!responded) rustCircuit.recordFailure()
    throw err
  }
}

// ─── Tipos ────────────────────────────────────────────────────────────────────
/** Un mensaje encolado que todavía no llegó a salir — candidato a reenvío. */
export interface QueuedMsg {
  id:          string
  jid:         string
  msg_type:    string
  payload:     string
  retry_count: number
  queued_at:   number
}

export interface SnapMeta {
  path:      string
  sizeBytes: number
  ts:        string
}

export interface HealthResult {
  ok:                 boolean
  sessionId:          string
  healthy:            boolean
  corruptionDetected: boolean
  lastSnapshot:       SnapMeta | null
  ts:                 string
}

export interface ClearSignalResult {
  ok:      boolean
  deleted: number
  files:   string[]
  errors:  string[]
}

export interface TrackItem {
  id:        string
  jid:       string
  msg_type?: string
  ts:        number
}

export interface AckItem {
  id:     string
  status: number  // 0=enviado, 1=entregado, 2=leido, 3=reproducido, -1=fallido
}

/** Respuesta de /antiban/permit. `reason` dice qué limitó el turno. */
export type AntibanPermit =
  // `numeros`: los que hay en el texto que se mandó, si se mandó uno (ver
  // lib/whatsapp/phoneGuard.ts); falta con un binario anterior a la 9.4.0.
  | { send: true;  waitMs: number;    reason: string; numeros?: Numero[] }
  | { send: false; retryInMs: number; reason: string }

export interface PendingMsg {
  id:          string
  jid:         string
  msg_type:    string
  sent_at:     number
  elapsed_sec: number
  is_group:    boolean
}

// ─── Cliente de sesión ────────────────────────────────────────────────────────
export class SessionClient {
  // Debounce state para save() — evita saturar Rust con una escritura por mensaje
  private _pendingCreds:  unknown | null = null
  private _debounceTimer: ReturnType<typeof setTimeout> | null = null
  private readonly _debounceMs = 5_000   // máximo 1 escritura cada 5s

  constructor(private readonly sessionId: string) {}

  /**
   * Encola las creds para escritura diferida.
   * Si ya hay un timer corriendo, simplemente actualiza el valor pendiente.
   * Llama flushNow() antes de salir para asegurar la última escritura.
   */
  async save(creds: unknown): Promise<void> {
    this._pendingCreds = creds
    if (this._debounceTimer) return   // timer ya activo — solo actualizar valor

    this._debounceTimer = setTimeout(async () => {
      this._debounceTimer = null
      await this._flush()
    }, this._debounceMs)
  }

  /** Fuerza escritura inmediata (usar en graceful shutdown). */
  async flushNow(): Promise<void> {
    if (this._debounceTimer) {
      clearTimeout(this._debounceTimer)
      this._debounceTimer = null
    }
    await this._flush()
  }

  private async _flush(): Promise<void> {
    if (!this._pendingCreds) return
    const creds = this._pendingCreds
    this._pendingCreds = null
    try {
      const data = Buffer.from(JSON.stringify(creds)).toString('base64')
      await apiFetch('/write', {
        method: 'POST',
        body:   JSON.stringify({ sessionId: this.sessionId, data }),
      }, { timeoutMs: 10_000 })
    } catch (err) {
      logger.warn({ err }, `[session:${this.sessionId}] fallo al respaldar sesión en Rust`)
    }
  }

  async load(): Promise<unknown> {
    const res = await apiFetch<{ data: string }>(`/read?sessionId=${this.sessionId}`)
    return JSON.parse(Buffer.from(res.data, 'base64').toString('utf8'))
  }

  /**
   * Lee el mejor backup disponible de creds sin restaurar ni sobreescribir nada.
   * Prueba: archivo actual → snapshot #1..10.
   * Devuelve el objeto de creds parseado, o null si no hay ninguno válido.
   * Usado por authVerifier para recuperar creds.json sin necesitar QR.
   */
  async readBackup(): Promise<{ creds: unknown; source: string; index: number } | null> {
    try {
      const res = await apiFetch<{ data: string; source: string; index: number }>(
        `/sessions/backup?sessionId=${this.sessionId}`
      )
      const creds = JSON.parse(Buffer.from(res.data, 'base64').toString('utf8'))
      return { creds, source: res.source, index: res.index }
    } catch {
      return null
    }
  }

  async health(): Promise<HealthResult> {
    return apiFetch<HealthResult>(`/healthy?sessionId=${this.sessionId}`)
  }

  async recover(): Promise<string | null> {
    try {
      const res = await apiFetch<{ message: string }>('/recover', {
        method: 'POST',
        body:   JSON.stringify({ sessionId: this.sessionId }),
      })
      return res.message
    } catch {
      return null
    }
  }

  /**
   * Limpia archivos Signal del directorio auth de Baileys para forzar
   * re-establecimiento del protocolo tras un Bad MAC flood.
   *
   * Con `groupJid`: borra SOLO los sender-key-*.json de ESE grupo (scope
   * real, no toca sesiones 1:1 con otros contactos ni sender-keys de otros
   * grupos). Sin `groupJid`: borrado global histórico (todos los
   * session-*.json y sender-key-*.json) — reservar para cuando el umbral
   * GLOBAL de Rust se dispara (corrupción repartida entre muchos grupos a
   * la vez), no para un Bad MAC aislado de un solo grupo.
   */
  async clearSignalSessions(groupJid?: string, propios: string[] = []): Promise<ClearSignalResult> {
    // `propios`: los usuarios de la propia cuenta, que nunca se borran (ver
    // `es_propio` en crates/session-api/src/routes.rs).
    return apiFetch<ClearSignalResult>(
      '/sessions/signal/clear',
      { method: 'POST', body: JSON.stringify(groupJid ? { groupJid, propios } : { propios }) },
      { timeoutMs: 15_000 },
    )
  }

  /**
   * Reporta un Bad MAC para un grupo específico.
   * Devuelve shouldClear=true cuando ese grupo alcanzó su umbral propio
   * (5 en 30s) O cuando el contador GLOBAL de Rust (agregado de todos los
   * grupos — 8 en 60s) se disparó, aunque este grupo en particular no haya
   * llegado al suyo. `scope` distingue cuál de los dos fue.
   * Falla silenciosamente si Rust no está corriendo.
   */
  async reportBadMac(jid: string): Promise<{ count: number; shouldClear: boolean; scope: 'group' | 'global' }> {
    try {
      const res = await apiFetch<{ count: number; shouldClear: boolean; scope?: string }>('/badmac/report', {
        method: 'POST',
        body:   JSON.stringify({ jid }),
      })
      return {
        count:      res.count,
        shouldClear: res.shouldClear,
        scope:      res.scope === 'global' ? 'global' : 'group',
      }
    } catch {
      return { count: 0, shouldClear: false, scope: 'group' }
    }
  }

  /**
   * Pide turno al antiban de Rust para un envío de la cuenta `account` (el
   * principal es 'main', cada sub-bot su número). Ver rust/src/antiban.rs.
   *
   * `null` si Rust no contesta: quien llama sigue con el limitador local, que
   * es lo que había antes. El timeout es corto a propósito, porque esto está
   * en el camino de CADA envío y Rust contesta en menos de un milisegundo.
   */
  async antibanPermit(account: string, jid: string, texto?: string): Promise<AntibanPermit | null> {
    // Un binario de Rust anterior a la 8.14.0 no tiene la ruta: se deja de
    // preguntar un rato en vez de pagar un viaje inútil en cada envío.
    if (Date.now() < this._antibanOffUntil) return null
    try {
      return await apiFetch<AntibanPermit>(
        '/antiban/permit',
        { method: 'POST', body: JSON.stringify({ session: account, jid, ...(texto ? { texto } : {}) }) },
        { timeoutMs: 500 },
      )
    } catch (err: any) {
      if (String(err?.message ?? '').includes('HTTP 404')) {
        this._antibanOffUntil = Date.now() + 10 * 60_000
        logger.warn('antiban: la Session API no tiene /antiban (binario anterior a la 8.14.0) — sigue el limitador local')
      }
      return null
    }
  }
  private _antibanOffUntil = 0

  /** WhatsApp devolvió un error en el ack de un envío (429, 463...). */
  async antibanReport(account: string, jid: string, code: number): Promise<void> {
    await apiFetch('/antiban/report', {
      method: 'POST',
      body:   JSON.stringify({ session: account, jid, code }),
    }).catch(() => {})
  }

  /**
   * Se escaneó un QR para `account`. Si `numero` es el que esa sesión ya
   * tenía, no empieza calentamiento: es el mismo número vinculado otra vez.
   */
  async antibanPaired(account: string, numero?: string): Promise<boolean> {
    const r = await apiFetch<{ calentamiento?: boolean }>('/antiban/paired', {
      method: 'POST',
      body:   JSON.stringify({ session: account, ...(numero ? { numero } : {}) }),
    }).catch(() => null)
    return r?.calentamiento === true
  }

  /**
   * Termina el calentamiento de `account`: el dueño dice que el número ya es
   * maduro. true si estaba en uno; null si la Session API no respondió.
   */
  async antibanMature(account: string): Promise<boolean | null> {
    const r = await apiFetch<{ estaba?: boolean }>('/antiban/mature', {
      method: 'POST',
      body:   JSON.stringify({ session: account }),
    }).catch(() => null)
    return r ? r.estaba === true : null
  }

  /** Cuánto envió `account` y qué lo limita ahora (GET /antiban/status). */
  async antibanStatus(account: string): Promise<AntibanEstado | null> {
    const r = await apiFetch<{ status?: AntibanEstado }>(
      `/antiban/status?session=${encodeURIComponent(account)}`,
    ).catch(() => null)
    return r?.status ?? null
  }

  /** Qué número tiene `account`: se avisa en cada conexión (ver antiban.rs). */
  async antibanNumero(account: string, numero: string): Promise<void> {
    await apiFetch('/antiban/numero', {
      method: 'POST',
      body:   JSON.stringify({ session: account, numero }),
    }).catch(() => {})
  }

  /**
   * Verifica si un sender puede enviar mensajes (rate limiting).
   * Límite: 15 mensajes / 10s por sender.
   * Falla abierto: si Rust no responde, siempre permite.
   */
  // ─── Message delivery tracking ───────────────────────────────────────────────

  /**
   * Registrar mensajes salientes en el SQLite de Rust.
   * Llamar después de enviar, pasando el messageId devuelto por Baileys.
   */
  async trackMessages(items: TrackItem[]): Promise<void> {
    if (!items.length) return
    await apiFetch('/messages/track', {
      method: 'POST',
      body:   JSON.stringify({ messages: items }),
    })
  }

  /**
   * Actualizar estado de entrega en lote.
   * Llamar desde el listener messages.update / message-receipt.update de Baileys.
   */
  async ackMessages(updates: AckItem[]): Promise<void> {
    if (!updates.length) return
    await apiFetch('/messages/ack', {
      method: 'POST',
      body:   JSON.stringify({ updates }),
    })
  }

  /**
   * Check combinado de frecuencia + texto repetido + bloqueo progresivo.
   * Antes vivía en Python (que envolvía spam_guard.c con ctypes); ahora está
   * en rate_limiter.rs, junto al rate limiter que ya existía.
   *
   * Timeout corto (1s) a propósito: corre en el camino crítico de cada
   * comando, y más vale dejar pasar el mensaje que hacer esperar al usuario.
   * A diferencia de /rate/check, este endpoint devuelve 200 incluso al
   * bloquear — un bloqueo es una respuesta normal, no un fallo del servicio.
   */
  async spamCheck(
    sender: string,
    text:   string,
    opts:   { maxHits: number; windowMs: number; maxRepeats: number; floodWindowMs: number },
  ): Promise<{ allowed: boolean; reason: string; cooldown_ms: number }> {
    const res = await apiFetch<{ allowed: boolean; reason: string; cooldown_ms: number }>(
      '/spam/check',
      {
        method: 'POST',
        body:   JSON.stringify({
          sender,
          text,
          max_hits:        opts.maxHits,
          window_ms:       opts.windowMs,
          max_repeats:     opts.maxRepeats,
          flood_window_ms: opts.floodWindowMs,
        }),
      },
      { timeoutMs: 1_000 },
    )
    return { allowed: res.allowed, reason: res.reason, cooldown_ms: res.cooldown_ms }
  }

  // ─── Contadores del bot ───────────────────────────────────────────────────

  /** Vuelca el acumulado de un lote. Lo llama core/botStats.ts cada minuto. */
  async bumpStats(
    day:      string,
    metrics:  Array<{ metric: string; count: number }>,
    commands: Array<{ command: string; count: number }>,
  ): Promise<void> {
    await apiFetch('/stats/bump', {
      method: 'POST',
      body:   JSON.stringify({ day, metrics, commands }),
    })
  }

  async statsCounters(): Promise<{
    total_messages: number
    total_commands: number
    messages_today: number
    commands_today: number
  }> {
    const res = await apiFetch<{ counters: {
      total_messages: number; total_commands: number
      messages_today: number; commands_today: number
    } }>('/stats/counters')
    return res.counters
  }

  async statsTopCommands(limit = 10): Promise<Array<{ command: string; count: number }>> {
    const res = await apiFetch<{ commands: Array<{ command: string; count: number }> }>(
      `/stats/top-commands?limit=${limit}`,
    )
    return res.commands ?? []
  }

  // ─── Outbox ───────────────────────────────────────────────────────────────
  // trackMessages() registra DESPUÉS de enviar y sin contenido: mide entregas,
  // pero no recupera un mensaje que nunca salió. Estos tres cierran ese hueco
  // para lo que no puede perderse (economía, compras, transferencias).

  /** Encola ANTES de enviar, con lo necesario para reconstruir el envío. */
  async enqueueOutbox(items: Array<{ id: string; jid: string; msgType?: string; payload: string }>): Promise<void> {
    if (!items.length) return
    await apiFetch('/outbox/enqueue', {
      method: 'POST',
      body:   JSON.stringify({
        messages: items.map(i => ({ id: i.id, jid: i.jid, msg_type: i.msgType ?? 'text', payload: i.payload })),
      }),
    })
  }

  /** Lo que quedó encolado sin enviarse — para reenviar al arrancar. */
  async outboxUnsent(limit = 100, maxRetries = 3): Promise<QueuedMsg[]> {
    const res = await apiFetch<{ messages: QueuedMsg[] }>(
      `/outbox/unsent?limit=${limit}&max_retries=${maxRetries}`
    )
    return res.messages ?? []
  }

  /** Marca como enviado de verdad y suelta el payload. */
  async markOutboxSent(ids: string[]): Promise<void> {
    if (!ids.length) return
    await apiFetch('/outbox/sent', { method: 'POST', body: JSON.stringify({ ids }) })
  }

  /** Suma un reintento — para que lo que siempre falla acabe cayendo del listado. */
  async bumpOutboxRetry(ids: string[]): Promise<void> {
    if (!ids.length) return
    await apiFetch('/outbox/retry', { method: 'POST', body: JSON.stringify({ ids }) })
  }

  /** Mensajes enviados hace >N minutos sin confirmación de entrega. */
  async getPendingMessages(minutes = 5, limit = 100): Promise<PendingMsg[]> {
    const res = await apiFetch<{ pending: PendingMsg[] }>(
      `/messages/pending?minutes=${minutes}&limit=${limit}`
    )
    return res.pending
  }

  /**
   * Llama esto al arrancar el bot.
   * Si la sesión está corrupta o hay error, intenta recuperar desde snapshot.
   */
  async ensureHealthy(): Promise<void> {
    let h: HealthResult | null
    try {
      h = await this.health()
    } catch {
      return // Rust no está corriendo — omitir silenciosamente
    }

    if (!h.healthy || h.corruptionDetected) {
      logger.warn(`[session:${this.sessionId}] corrupción detectada — recuperando...`)
      const msg = await this.recover()
      if (msg) {
        logger.info(`[session:${this.sessionId}] ${msg}`)
      } else {
        logger.warn(`[session:${this.sessionId}] sin snapshots — se generará QR nuevo`)
      }
    }
  }
}

export const sessionClient = new SessionClient('main')

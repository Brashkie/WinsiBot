import { config } from '@config'
import { handleJoinRequest } from '@core/events/joinRequest.js'
import {
  handleCallUpdate,
  handleDeleteUpdate,
  handleGroupsUpdate,
  handleParticipantsUpdate,
  handleViewOnce,
} from '@core/events.js'
import { alreadyProcessed } from '@core/dedup.js'
import { wrapEgress } from '@core/egress.js'
import { getGroupMetadata } from '@core/groupCache.js'
import { winsiStore } from '@core/store.js'
// El error de desconexión de Baileys es un Boom; solo se lee esto de él, así
// que alcanza con la forma y no hace falta depender de @hapi/boom.
type Boom = Error & { output?: { statusCode?: number }; data?: unknown }
import { verifyAndReport } from '@lib/whatsapp/authVerifier.js'
import makeWASocket, {
  DisconnectReason,
  fetchLatestBaileysVersion,
  isJidStatusBroadcast,
  makeCacheableSignalKeyStore,
  proto,
  type WASocket,
} from '@whiskeysockets/baileys'
import { useMultiFileAuthStateCBOR } from '@lib/whatsapp/authStateCbor.js'
import { color, components, themes } from 'ansimax'
import { EventEmitter } from 'node:events'
import pino from 'pino'
import { logger } from './logger.js'
import { anotarExpulsion } from './sessionAlert.js'
import { esLaCuentaDelBot } from '@lib/whatsapp/owner.js'
import { anotar as anotarMenciones } from '@lib/whatsapp/mentions.js'
import { jidParaLog } from '@lib/whatsapp/phoneGuard.js'
import { RitmoMensajes } from '@lib/whatsapp/messagePace.js'
import { nuevoMediaCache, recordar as recordarMediaCache } from '@lib/whatsapp/mediaUploadCache.js'

// Las subidas a WhatsApp que ya se hicieron (ver mediaUploadCache.ts). Una para
// la cuenta del bot, que sobrevive a las reconexiones.
const MEDIA_CACHE = nuevoMediaCache()

// Con el número tapado: el log también se lee y se comparte (lib/whatsapp/phoneGuard.ts).
function fmtJid(jid: string): string {
  return jidParaLog(jid).replace('@s.whatsapp.net', '').replace('@g.us', '').replace('@lid', '')
}

interface WinsiEvents {
  ready: [sock: WASocket]
  message: [msg: import('@whiskeysockets/baileys').WAMessage, sock: WASocket]
  closed: []
}

const SILENT_CODES = new Set([428, 408])
const NO_RETRY_CODES = new Set([DisconnectReason.loggedOut, 440, 401])

// Fallback local: por si Rust no está corriendo, rastreamos Bad MAC en proceso
// (Rust es la fuente de verdad cuando está disponible)
const LOCAL_BAD_MAC_THRESHOLD = 5
const LOCAL_BAD_MAC_WINDOW_MS = 30_000
const LOCAL_BAD_MAC_COOLDOWN = 10_000 // evitar clear loop

// Umbral GLOBAL, independiente del conteo por grupo (Rust y el fallback local
// de arriba son ambos por-grupo). Visto en producción: una sesión Signal
// corrupta a nivel global puede manifestarse como Bad MAC repartidos entre
// MUCHOS grupos distintos — 2-3 por grupo, nunca cruzando el umbral de
// ningún grupo individual — y el bot se queda completamente sordo (ningún
// mensaje se descifra en ningún lado) sin que la limpieza automática se
// dispare nunca. Este contador ve el total sin importar de qué grupo vino.
const GLOBAL_BAD_MAC_THRESHOLD = 8
const GLOBAL_BAD_MAC_WINDOW_MS = 60_000
const GLOBAL_BAD_MAC_COOLDOWN = 30_000 // un clear global es más disruptivo que uno por grupo

// Limpiezas de un mismo grupo antes de dejar de intentarlo (ver _handleBadMac).
const MAX_LIMPIEZAS_POR_CHAT = 2

// Los ids de mensaje que ya dieron Bad MAC: un mensaje roto llega otra vez
// con cada reintento, y tiene que contar una vez. Tope de 2000 ids: al pasarlo
// se olvida el más viejo (un Set recorre en orden de inserción).
const badMacVistos = new Set<string>()
function badMacVisto(id: string | null | undefined): boolean {
  if (!id) return true
  if (badMacVistos.has(id)) return false
  badMacVistos.add(id)
  if (badMacVistos.size > 2000) badMacVistos.delete(badMacVistos.values().next().value!)
  return true
}

export class WinsiSocket extends EventEmitter<WinsiEvents> {
  constructor() {
    super()
    this._startMemoryTrim()
  }

  /**
   * Avisa al dueño que el número entró en calentamiento, una vez y con
   * conexión. Hasta la 9.3.0 no se avisaba: el bot mandaba sus 40 mensajes del
   * primer día y se quedaba mudo casi 24 h sin que nadie supiera por qué.
   */
  private async avisarCalentamiento(): Promise<void> {
    if (!this.calentamientoPorAvisar || !this.conectado || !this.sock) return
    this.calentamientoPorAvisar = false
    const p = config.prefix[0] ?? '#'
    const texto = [
      '◈ *Antiban: número en calentamiento*',
      '',
      '§ El antiban no conocía este número, así que lo trata como nuevo: hoy salen como mucho 40 mensajes, y el tope sube día a día durante una semana.',
      '§ Es lo que protege a un número recién creado. Si este ya tiene tiempo de uso, escribe:',
      `  *${p}antiban madurar*`,
    ].join('\n')
    logger.warn('antiban: el número entró en calentamiento — se avisa al dueño')
    for (const o of config.ownerJid) {
      const destino = o.includes('@') ? o : `${o.replace(/\D/g, '')}@s.whatsapp.net`
      await this.sock.sendMessage(destino, { text: texto }).catch(() => null)
    }
  }

  private sock: WASocket | null = null
  private retryCount: number = 0
  // El antiban puso el número en calentamiento al escanear el QR: se le
  // avisa al dueño por privado en cuanto haya conexión (ver avisarCalentamiento).
  private calentamientoPorAvisar = false
  private conectado = false
  private retryTimer: ReturnType<typeof setTimeout> | null = null
  private isReconnecting = false
  // El barrido completo de verifyAndReport() (lee TODOS los session-*.json,
  // cientos de archivos) solo corre en el arranque en frío del proceso, no en
  // cada reconexión — que puede pasar varias veces por hora (red, Bad MAC,
  // watchdog zombie). Repetirlo en cada reconexión exponía el directorio
  // auth/ a falsos positivos por I/O transitorio en cada uno de esos
  // archivos, cada vez; las reconexiones ya tienen su propio mecanismo
  // dirigido para sesiones realmente corruptas (Bad MAC → clearSignalSessions).
  private hasVerifiedAuthOnce = false
  // Sin límite de reintentos — el bot no muere nunca por desconexión.
  // Solo 'loggedOut' (401) o kick de otra sesión (440) detienen el loop.

  // ─── Watchdog de conexión zombie ────────────────────────────────────────
  // Baileys detecta sockets muertos por su propio ping/pong, pero a veces
  // WhatsApp deja la conexión "abierta" a nivel de transporte sin entregar
  // mensajes nuevos a este dispositivo — ni 'close' ni error, solo silencio,
  // y puede pasar a los pocos minutos de conectar. El transporte muerto lo
  // detecta el keep-alive de Baileys; lo que mira este sondeo es el silencio
  // de mensajes, sin tocar la red (ver _startZombieWatchdog).
  private zombieCheckTimer: ReturnType<typeof setInterval> | null = null
  private readonly ZOMBIE_CHECK_INTERVAL_MS = 90_000

  // ─── Pulso de presencia ────────────────────────────────────────────────────
  // markOnlineOnConnect=false (abajo) mantiene al bot sin mostrarse "en línea"
  // — pero el keepAliveIntervalMs de Baileys es solo un ping de transporte de
  // bajo nivel: confirma que el socket sigue abierto, no le dice a WhatsApp
  // "esta sesión está activa, seguí empujando mensajes en tiempo real". Se
  // sospecha que por eso el watchdog zombie de abajo se dispara cada
  // ~10-11 min TODO EL DÍA, no solo tras inactividad real — WhatsApp le baja
  // la prioridad de entrega en tiempo real a una sesión que nunca señala
  // presencia. Mandar 'available' y volver a 'unavailable' a los pocos
  // segundos, cada pocos minutos, es un pulso breve (no queda "en línea"
  // todo el tiempo) para probar esa hipótesis sin cambiar la privacidad del
  // número de forma permanente.
  private presencePulseTimer: ReturnType<typeof setInterval> | null = null
  private readonly PRESENCE_PULSE_INTERVAL_MS = 5 * 60_000
  private readonly PRESENCE_PULSE_DURATION_MS = 8_000
  // Marca de tiempo del último 'messages.upsert' recibido (se resetea también
  // al abrir conexión). Con 400+ grupos activos, pasar este tiempo sin NINGÚN
  // evento — ni uno solo, ni siquiera ruido de Bad MAC — aun cuando el ping sí
  // responde, indica que WhatsApp dejó de empujar mensajes a este dispositivo
  // (zombie silencioso post-reconexión).
  // Punto medio a propósito: 20min dejaba al bot sordo demasiado tiempo sin
  // que nadie se enterara; 6min se probó y el zombie volvió a los 6 minutos
  // exactos tras la reconexión — cada reconexión fuerza un refetch completo
  // de metadatos de los 439 grupos, y sospechamos que reconectar tan seguido
  // puede ser lo que hace que WhatsApp empiece a limitar la entrega de
  // mensajes en tiempo real a este dispositivo (círculo vicioso). 10min de
  // margen para observar sin seguir ajustando a ciegas.
  //
  // 9.4.0: los 10 minutos fijos suponían 400+ grupos activos. Con pocos
  // grupos tranquilos —4 en la cuenta de prueba— el bot se reconectaba cada
  // ~11 min todo el día por puro silencio. Ahora el límite sale del ritmo
  // medido de mensajes nuevos (lib/whatsapp/messagePace.ts): 10 min con tráfico, como
  // antes, y hasta 3 h sin él. El ritmo se conserva entre reconexiones.
  private lastMessageEventAt = 0
  private readonly ritmo = new RitmoMensajes()

  // Precarga completa de grupos — solo re-correr si pasó bastante desde la
  // última vez que terminó bien. Antes esto corría en CADA 'open' (cada
  // reconexión, no solo el arranque en frío), y con 400+ grupos cada corrida
  // es una ráfaga real de requests a WhatsApp; el comentario de arriba sobre
  // lastMessageEventAt ya documentaba la sospecha de que reconectar
  // seguido + refetchear todo en cada una es lo que hace que WhatsApp empiece
  // a limitar la entrega de mensajes (círculo vicioso: reconexión → refetch
  // pesado → más probabilidad de zombie/Bad MAC → más reconexión). Los
  // cambios puntuales de un grupo YA se capturan en vivo vía
  // schedulePreloadGroup() (group-participants.update/groups.update), así
  // que un refetch completo reciente no aporta nada — solo carga.
  private lastGroupPreloadAt = 0
  private readonly GROUP_PRELOAD_COOLDOWN_MS = 30 * 60_000

  // ─── Backlog de mensajes pendientes ───────────────────────────────────────
  // Al reconectar después de horas apagado, WhatsApp entrega de golpe todo lo
  // que quedó pendiente, y Baileys avisa cuando terminó con
  // `receivedPendingNotifications`. En ese backlog los Bad MAC son lo
  // esperable —mensajes viejos cifrados con claves de grupo que rotaron
  // mientras el bot no estaba— y Baileys ya pide el reenvío de cada uno por su
  // cuenta. Contarlos para el umbral GLOBAL borraba TODAS las sesiones Signal
  // (miles de archivos) en plena recuperación, y con las sesiones borradas
  // llegan más Bad MAC, que disparan otro borrado: el bot quedaba girando y
  // sordo justo después de una noche apagado. Mientras dura el backlog se
  // cuentan y se loguean, pero no limpian nada.
  private backlogDone = false
  private backlogTimer: ReturnType<typeof setTimeout> | null = null
  private readonly BACKLOG_MAX_MS = 3 * 60_000
  private backlogBadMacs = 0

  // Per-group Bad MAC tracking (fallback local cuando Rust no responde)
  private badMacByGroup = new Map<
    string,
    { count: number; windowStart: number; clearedAt: number }
  >()
  // Grupos que están en proceso de clear
  private clearingGroups = new Set<string>()
  // Cuántas veces se limpió cada grupo en esta corrida, y los que ya no se
  // limpian más (ver _handleBadMac).
  private limpiezas = new Map<string, number>()
  private rendidos = new Set<string>()

  // Bad MAC global — ver comentario de GLOBAL_BAD_MAC_THRESHOLD arriba
  private globalBadMacEvents: number[] = [] // timestamps dentro de la ventana
  private globalBadMacClearedAt = 0

  private cleanup() {
    if (this.retryTimer) {
      clearTimeout(this.retryTimer)
      this.retryTimer = null
    }
    if (this.zombieCheckTimer) {
      clearInterval(this.zombieCheckTimer)
      this.zombieCheckTimer = null
    }
    if (this.presencePulseTimer) {
      clearInterval(this.presencePulseTimer)
      this.presencePulseTimer = null
    }
    if (this.backlogTimer) {
      clearTimeout(this.backlogTimer)
      this.backlogTimer = null
    }
    if (this.sock) {
      try {
        this.sock.ev.removeAllListeners('connection.update')
        this.sock.ev.removeAllListeners('messages.upsert')
        this.sock.ev.removeAllListeners('creds.update')
        this.sock.ev.removeAllListeners('contacts.update')
        this.sock.ev.removeAllListeners('chats.upsert')
        this.sock.ev.removeAllListeners('groups.update')
        this.sock.ev.removeAllListeners('group-participants.update')
        this.sock.ev.removeAllListeners('newsletter-settings.update')
      } catch (err) {
        logger.warn({ err }, 'Error al limpiar listeners')
      }
      // Cerrar el WebSocket real antes de soltar la referencia — quitar los
      // listeners solo hace que NOSOTROS dejemos de escuchar; el socket hacia
      // los servidores de WhatsApp podía seguir abierto del otro lado. Cada
      // reconexión (Bad MAC, watchdog zombie, corte de red — puede pasar
      // varias veces por hora) dejaba una conexión fantasma más acumulándose
      // con las MISMAS credenciales, sin que Baileys la cerrara nunca — el
      // patrón exacto que los sistemas antiabuso de WhatsApp usan para
      // detectar sesiones múltiples anómalas y forzar el desvínculo del
      // dispositivo. sock.end() es idempotente (Baileys ya se protege con su
      // propio flag `closed` si el socket ya se había cerrado solo).
      try {
        this.sock.end(new Error(`${config.botName}: reconectando`))
      } catch (err) {
        logger.warn({ err }, 'Error al cerrar el socket anterior')
      }
      this.sock = null
    }
  }

  private scheduleReconnect() {
    if (this.isReconnecting) return
    this.isReconnecting = true
    this.retryCount++
    // Backoff exponencial: 2s → 4s → 8s → … máx 60s — sin límite de intentos.
    // + jitter (hasta 1s) para no reconectar exactamente al mismo tiempo que
    // otros sockets (subbots) tras un corte de red compartido.
    const delay =
      Math.min(1000 * 2 ** Math.min(this.retryCount, 6), 60_000) + Math.floor(Math.random() * 1000)
    logger.info(`Reconectando en ${Math.round(delay / 1000)}s (intento #${this.retryCount})`)
    this.retryTimer = setTimeout(async () => {
      this.isReconnecting = false
      await this.connect()
    }, delay)
  }

  /** Dispara una reconexión reactiva (Bad MAC, watchdog zombie) — cierra el
   *  socket actual y agenda el siguiente intento. Si YA hay una reconexión
   *  en curso, es un no-op.
   *
   *  Sin este guard, acá antes cada disparador llamaba a cleanup()+
   *  scheduleReconnect() por su cuenta — y como el clear de Bad MAC por
   *  grupo y el clear GLOBAL pueden dispararse casi al mismo tiempo (un
   *  mismo tirón de eventos puede cruzar ambos umbrales), el SEGUNDO
   *  cleanup() cancelaba el retryTimer que el PRIMER scheduleReconnect()
   *  acababa de agendar (clearTimeout), y el segundo scheduleReconnect()
   *  no lo reemplazaba porque isReconnecting ya estaba en true (guard
   *  pensado para el caso normal, no para esta carrera). Resultado: ningún
   *  timer quedaba agendado, isReconnecting quedaba trabado en true para
   *  siempre, y el bot se quedaba con sock=null sin ningún reintento
   *  futuro — vivo (el heartbeat seguía andando) pero sordo, sin loguear
   *  un solo mensaje más. Confirmado en logs reales de producción: "452
   *  archivos... reconectando" seguido de "0 archivos... reconectando" y
   *  después silencio total, sin "WinsiBot conectado" nunca más. */
  private requestReconnect(): void {
    if (this.isReconnecting) return
    this.cleanup()
    this.scheduleReconnect()
  }

  async connect(): Promise<void> {
    this.cleanup()

    await winsiStore.load()

    // ─── Rust session API — health check + auto-recover (opcional) ────────────
    const { sessionClient } = await import('@lib/api/session.js')
    await sessionClient.ensureHealthy()

    // ─── Verificación criptográfica del auth dir (solo arranque en frío) ──────
    // Usa @brashkie/signalis-core para validar todos los pares Curve25519 antes
    // de pasárselos a Baileys. Archivos corruptos se eliminan aquí, evitando
    // que Baileys los cargue y falle en descifrado con Bad MAC. Ver comentario
    // de hasVerifiedAuthOnce arriba — no se repite en cada reconexión.
    if (!this.hasVerifiedAuthOnce) {
      this.hasVerifiedAuthOnce = true
      await verifyAndReport(config.sessionPath).catch(() => {})
    }

    const { state, saveCreds } = await useMultiFileAuthStateCBOR(config.sessionPath)
    const { version } = await fetchLatestBaileysVersion()

    this.backlogDone = false
    this.backlogBadMacs = 0

    this.sock = makeWASocket({
      version,
      mediaCache: MEDIA_CACHE,
      auth: {
        creds: state.creds,
        keys: makeCacheableSignalKeyStore(state.keys, pino({ level: 'silent' }) as any),
      },
      logger: pino({ level: 'silent' }) as any,
      generateHighQualityLinkPreview: true,
      markOnlineOnConnect: false,
      // Los estados de los contactos (status@broadcast) no los usa nada del
      // bot: handler.ts los descartaba, pero después de que Baileys los
      // descifrara, con su sesión Signal y sus claves de media. Con miles de
      // contactos son decenas por hora de trabajo tirado, y cada uno que no
      // se descifra es un Bad MAC más en el contador. Así Baileys responde el
      // ack y los suelta ANTES de descifrar.
      shouldIgnoreJid: (jid: string) => isJidStatusBroadcast(jid),
      retryRequestDelayMs: 2000,
      connectTimeoutMs: 30_000,
      keepAliveIntervalMs: 25_000,
      defaultQueryTimeoutMs: 60_000,
      // Sin esto, Baileys vuelve a pedirle groupMetadata a WhatsApp CADA VEZ
      // que se manda un mensaje a un grupo (para resolver a quién encriptar),
      // sin pasar por nuestro cache de groupCache.ts — con 400+ grupos activos
      // eso es una consulta extra por mensaje enviado, y es lo que estaba
      // causando los "rate-overlimit" (429) de WhatsApp. Reusa el mismo cache
      // (TTL 5min) que ya usa el resto del bot para lo mismo.
      cachedGroupMetadata: async (jid: string) => {
        if (!this.sock) return undefined
        return getGroupMetadata(this.sock, jid)
      },
    })

    // Embudo de salida: a partir de acá TODO sock.sendMessage pasa por el rate
    // limiter, se haya escrito con safeSend o no. Va inmediatamente después de
    // crear el socket, antes de que nada pueda usarlo. Ver core/egress.ts.
    wrapEgress(this.sock, 'main')
    recordarMediaCache(this.sock, MEDIA_CACHE)

    winsiStore.bind(this.sock)

    // ─── "Recuperando mensajes..." en tiempo real, igual que WhatsApp ────────
    // Baileys manda 'messaging-history.set' en tandas mientras sincroniza el
    // historial tras conectar/reconectar, con un `progress` (0-100) por tanda
    // — esto nunca se escuchaba, así que la consola quedaba muda durante toda
    // la sincronización (que puede tardar bastante con muchos grupos). Ahora
    // se ve una barra que se actualiza en el lugar (misma línea, sin spamear
    // el log), igual que el "Recuperando mensajes" nativo de WhatsApp.
    let historySyncActive = false
    this.sock.ev.on(
      'messaging-history.set',
      ({ progress, isLatest, chats, messages, syncType }) => {
        const typeLabel: Partial<Record<number, string>> = {
          [proto.HistorySync.HistorySyncType.INITIAL_BOOTSTRAP]: 'sincronización inicial',
          [proto.HistorySync.HistorySyncType.RECENT]: 'mensajes recientes',
          [proto.HistorySync.HistorySyncType.FULL]: 'historial completo',
          [proto.HistorySync.HistorySyncType.PUSH_NAME]: 'nombres de contactos',
          [proto.HistorySync.HistorySyncType.ON_DEMAND]: 'bajo demanda',
        }
        const label = (syncType !== undefined && typeLabel[syncType]) || 'historial'

        if (progress != null) {
          historySyncActive = true
          const bar = components.progressBar(progress, {
            width: 24,
            showPercentage: true,
            label: `◈ Recuperando ${label}`,
          })
          process.stdout.write(`\r${bar}   `)
        }

        if (isLatest) {
          if (historySyncActive) {
            process.stdout.write('\n')
            historySyncActive = false
          }
          logger.info(
            { chats: chats.length, messages: messages.length },
            `Historial sincronizado (${label}) — ${chats.length} chats, ${messages.length} mensajes`,
          )
        }
      },
    )

    // Bienvenida/despedida (welcome) y avisos de promote/demote/cambio de
    // nombre-descripción (detect) — winsiStore.bind() ya escucha estos mismos
    // eventos pero solo para refrescar el cache de groupMetadata, nunca
    // llamaba a los handlers reales de events/welcome.ts.
    this.sock.ev.on('group-participants.update', (update) => {
      if (!this.sock) return
      handleParticipantsUpdate(this.sock, update).catch((err) => {
        logger.warn({ err }, '[welcome] handleParticipantsUpdate falló')
      })
    })
    // #canal: si cambian el nombre o la descripción de un canal protegido.
    this.sock.ev.on('newsletter-settings.update', ({ id, update }) => {
      if (!this.sock) return
      import('./events/channelGuard.js')
        .then((m) => m.vigilarCanal(this.sock!, id, update))
        .catch((err) => logger.warn({ err }, '[canal] vigilarCanal falló'))
    })
    this.sock.ev.on('groups.update', (updates) => {
      if (!this.sock) return
      handleGroupsUpdate(this.sock, updates).catch((err) => {
        logger.warn({ err }, '[welcome] handleGroupsUpdate falló')
      })
    })

    // anticall — rechaza llamadas entrantes cuando está activo (global, no por grupo)
    this.sock.ev.on('call', (calls) => {
      if (!this.sock) return
      handleCallUpdate(this.sock, calls).catch((err) => {
        logger.warn({ err }, '[anticall] handleCallUpdate falló')
      })
    })

    // autoAccept/autoReject — solicitudes para unirse a grupos con aprobación
    this.sock.ev.on('group.join-request', (update) => {
      if (!this.sock) return
      handleJoinRequest(this.sock, update).catch((err) => {
        logger.warn({ err }, '[joinRequest] handleJoinRequest falló')
      })
    })

    this.sock.ev.on('creds.update', () => {
      saveCreds()
      // backup async a Rust — no bloquea, falla silenciosamente si no está corriendo
      sessionClient.save(state.creds).catch(() => {})
    })

    // ─── Delivery status tracking ─────────────────────────────────────────────
    // Baileys MessageStatus: 0=error, 1=pending, 2=server_ack, 3=delivery_ack, 4=read, 5=played
    // Rust outbox status:    0=sent,  1=entregado,             2=leido,         3=reproducido
    const STATUS_MAP: Record<number, number> = { 2: 0, 3: 1, 4: 2, 5: 3 }

    // Buffer de acks para enviar en lote cada 3s (evita una llamada HTTP por cada ack)
    const _ackBuffer: Array<{ id: string; status: number }> = []
    let _ackTimer: ReturnType<typeof setTimeout> | null = null

    const flushAcks = () => {
      if (!_ackBuffer.length) return
      const batch = _ackBuffer.splice(0)
      _ackTimer = null
      sessionClient.ackMessages(batch).catch(() => {})
    }

    const bufferAck = (id: string, rustStatus: number) => {
      _ackBuffer.push({ id, status: rustStatus })
      if (!_ackTimer) _ackTimer = setTimeout(flushAcks, 3_000)
    }

    // Actualiza status cuando WhatsApp confirma entrega/lectura
    this.sock.ev.on('messages.update', (updates) => {
      for (const upd of updates) {
        const msgId = upd.key?.id
        const baileysSt = (upd.update as any)?.status as number | undefined
        if (!msgId || baileysSt === undefined) continue
        // Un ack con error (429, 463...) NO rechaza la promesa de
        // sendMessage: llega después y solo por acá, con el código en
        // messageStubParameters. Es lo único que dice que WhatsApp está
        // frenando a la cuenta, así que va al antiban. Ver core/egress.ts.
        if (baileysSt === 0 && upd.key?.fromMe) {
          const code = Number((upd.update as any)?.messageStubParameters?.[0])
          if (Number.isFinite(code) && code > 0) {
            logger.warn({ code, jid: upd.key.remoteJid, id: msgId }, 'WhatsApp rechazó un envío (error en el ack)')
            sessionClient.antibanReport('main', upd.key.remoteJid ?? '', code)
          }
        }
        const rustSt = STATUS_MAP[baileysSt]
        if (rustSt !== undefined) bufferAck(msgId, rustSt)
      }
    })

    // Actualiza cuando un contacto lee / reproduce el mensaje
    this.sock.ev.on('message-receipt.update', (receipts) => {
      for (const receipt of receipts) {
        const msgId = receipt.key?.id
        if (!msgId) continue
        const r = receipt.receipt as any
        if (r?.readTimestamp) bufferAck(msgId, 2)
        else if (r?.playedTimestamp) bufferAck(msgId, 3)
        else if (r?.receiptTimestamp) bufferAck(msgId, 1)
      }
    })

    this.sock.ev.on('connection.update', async ({ connection, lastDisconnect, qr, isNewLogin, receivedPendingNotifications }) => {
      if (qr) {
        // `qrcode` ya está por los subbots y sabe dibujar en la terminal: no
        // hace falta qrcode-terminal solo para esto.
        const { qrTerminal } = await import('@lib/media/qr.js')
        console.log(qrTerminal(qr))
        // Por qué pide QR, que es lo primero que hay que saber cuando pasa
        // sin que nadie haya cerrado la sesión. Con `registered` en true las
        // credenciales existían y algo las invalidó; sin `me`, se crearon
        // nuevas porque no había (o no se pudieron leer: ver authStateCbor.ts).
        logger.warn(
          { registered: !!state.creds.registered, hadAccount: !!state.creds.me?.id },
          state.creds.me?.id
            ? 'Escanea el QR para conectar — había una cuenta vinculada y WhatsApp pide vincular de nuevo'
            : 'Escanea el QR para conectar — no hay credenciales (primera vez, o no se pudieron leer)',
        )
      }

      // Se escaneó un QR. Con el número, el antiban distingue un número nuevo
      // —que pasa por el calentamiento— del mismo número vinculado otra vez,
      // que no (ver `emparejado` en antiban.rs).
      if (isNewLogin) {
        const numero = (state.creds.me?.id ?? '').split('@')[0]!.split(':')[0]!
        logger.info('QR escaneado — el antiban decide si el número es nuevo')
        void sessionClient.antibanPaired('main', numero || undefined).then((empezo) => {
          if (!empezo) return
          this.calentamientoPorAvisar = true
          void this.avisarCalentamiento()
        })
      }

      if (receivedPendingNotifications && !this.backlogDone) {
        this._endBacklog('WhatsApp terminó de entregar lo pendiente')
      }

      if (connection === 'close') {
        this.conectado = false
        const code = (lastDisconnect?.error as Boom)?.output?.statusCode
        // El motivo completo, no solo el código: un 401 de "device_removed" y
        // uno de credenciales rotas piden cosas distintas.
        logger.info(
          { code, reason: lastDisconnect?.error?.message, data: (lastDisconnect?.error as Boom)?.data },
          'connection.update: close',
        )

        if (code && SILENT_CODES.has(code)) return

        if (code && NO_RETRY_CODES.has(code)) {
          if (code === 440) {
            // No es WhatsApp Web: es otra conexión con ESTAS credenciales.
            logger.error('Sesión expulsada (440): otra conexión entró con las mismas credenciales — ¿otra copia del bot, o alguien copió la sesión?')
            anotarExpulsion(440)
          } else if (code === DisconnectReason.loggedOut) {
            logger.warn('Sesion cerrada (loggedOut) — borra /auth y reconecta')
            anotarExpulsion(code)
          }
          this.cleanup()
          this.emit('closed')
          return
        }

        logger.warn({ code }, 'Conexion cerrada — reintentando')
        this.scheduleReconnect()
      }

      if (connection === 'open') {
        this.retryCount = 0
        this.isReconnecting = false
        this.lastMessageEventAt = Date.now()
        // Techo por si `receivedPendingNotifications` no llega nunca: pasado
        // este tiempo los Bad MAC vuelven a contar como siempre.
        if (!this.backlogDone && !this.backlogTimer) {
          this.backlogTimer = setTimeout(
            () => this._endBacklog(`sin aviso de fin en ${this.BACKLOG_MAX_MS / 60_000} min`),
            this.BACKLOG_MAX_MS,
          )
          this.backlogTimer.unref()
        }
        this._startZombieWatchdog()
        this._startPresencePulse()
        // El antiban anota qué número es esta sesión, si no lo sabía: así un
        // QR escaneado más adelante con el mismo número no la trata de nueva.
        const numero = (this.sock?.user?.id ?? '').split('@')[0]!.split(':')[0]!
        if (numero) void sessionClient.antibanNumero('main', numero)
        logger.info(`${config.botName} conectado`)
        this.emit('ready', this.sock!)
        this.conectado = true
        void this.avisarCalentamiento()

        // precargar grupos en background — no bloquea la conexión ni el handler de mensajes
        // timeout de 30s para evitar colgar en grupos grandes (10k+)
        // Se salta si ya precargamos hace poco (ver comentario de
        // GROUP_PRELOAD_COOLDOWN_MS) — evita repetir un refetch pesado en
        // cada reconexión cuando los reconnects vienen seguidos.
        if (Date.now() - this.lastGroupPreloadAt < this.GROUP_PRELOAD_COOLDOWN_MS) {
          logger.debug('Precarga de grupos omitida — ya se hizo hace poco')
        } else {
          const sockRef = this.sock!
          Promise.race([
            sockRef.groupFetchAllParticipating(),
            new Promise<never>((_, rej) => setTimeout(() => rej(new Error('timeout')), 30_000)),
          ])
            .then((groups) => {
              const keys = Object.keys(groups)
              for (const groupJid of keys) {
                winsiStore.preloadFromData(groupJid, (groups as Record<string, any>)[groupJid])
              }
              this.lastGroupPreloadAt = Date.now()
              logger.info(`${keys.length} grupos precargados`)
            })
            .catch((err) => {
              logger.warn({ err }, 'Error precargando grupos (no crítico — se cargan bajo demanda)')
            })
        }
      }
    })

    // ─── mensajes entrantes ───────────────────────────────────────────────────
    this.sock.ev.on('messages.upsert', ({ messages, type }) => {
      // En debug, no en info: se escribía en CADA evento, y para diagnosticar
      // un "colgado" alcanza con LOG_LEVEL=debug. Si esto deja de aparecer, el
      // problema es que Baileys dejó de emitir el evento (socket zombie, que el
      // watchdog ya detecta solo); si aparece pero no hay línea de "Handler"
      // después, el mensaje se está filtrando o el semáforo está lleno.
      logger.debug({ count: messages.length, type }, 'messages.upsert')
      this.lastMessageEventAt = Date.now()
      // Solo lo nuevo mide el ritmo: el backlog ('append') no es tráfico de ahora.
      if (type === 'notify') this.ritmo.anotar(this.lastMessageEventAt)

      // 'notify' = mensaje nuevo normal
      // 'append' = Baileys entrega mensajes recientes post-sync — aceptar si son del último minuto
      if (type !== 'notify' && type !== 'append') return

      // Baileys puede entregar VARIOS mensajes en un solo evento: el buffer
      // interno de eventos (ev.buffer()/ev.flush()) se activa automáticamente
      // en CADA reconexión, no solo en el arranque en frío (ver chats.js:
      // 'Connection is now AwaitingInitialSync, buffering events'), y todo lo
      // que llega mientras el buffer está activo se consolida en un solo
      // array cuando se vacía (event-buffer.js: 'messages.upsert' junta todos
      // los mensajes bufferizados en `messages`). Antes acá solo se leía
      // messages[0] — en un grupo activo con 10+ personas escribiendo casi al
      // mismo tiempo, justo el escenario que dispara una reconexión por Bad
      // MAC, eso descartaba en silencio el resto del lote: comandos que nunca
      // se ejecutaban, Bad MAC adicionales del mismo lote que nunca se
      // reportaban. Hay que recorrer TODO el array, no solo el primero.
      for (const msg of messages) {
        if (!msg) continue

        if (type === 'append') {
          const ts = Number(msg.messageTimestamp ?? 0) * 1000
          // descartar mensajes históricos (>5min) del sync inicial
          if (!ts || Date.now() - ts > 5 * 60_000) continue
        }

        const jidShort = fmtJid(msg.key.remoteJid ?? '')
        const isGroup = msg.key.remoteJid?.endsWith('@g.us') ?? false
        const chatLabel = isGroup ? color.magenta('Grupo') : themes.warning('Privado')
        const meLabel = msg.key.fromMe ? color.dim('fromMe') : color.cyan('entrante')

        if (!msg.message) {
          // Sin contenido no es lo mismo que sin descifrar. Baileys marca una
          // falla de descifrado como CIPHERTEXT con el motivo; lo demás —un
          // aviso del sistema, o "Message absent from node", la sincronización
          // entre los dispositivos de la propia cuenta, que no trae nada
          // cifrado para este— no es un error. Hasta la 9.3.0 todo salía como
          // "Bad MAC", y en un grupo cualquier aviso sumaba para el umbral de
          // limpieza, que borra claves y reconecta.
          const motivo = msg.messageStubType === proto.WebMessageInfo.StubType.CIPHERTEXT
            ? String(msg.messageStubParameters?.[0] ?? '')
            : ''
          // Lo que no se descifra en el chat de la PROPIA cuenta son las copias
          // que el teléfono del bot le manda de lo que se escribe desde él:
          // al bot no le sirven —los mensajes de grupo llegan por su clave de
          // grupo—, y tras vincular otra vez fallan hasta que el teléfono
          // rehace la sesión. Con una línea por mensaje llenaban la consola.
          const propio = esLaCuentaDelBot(
            msg.key.remoteJid ?? '',
            this.sock?.user?.id ?? '',
            (this.sock?.user as { lid?: string } | undefined)?.lid ?? '',
          )
          if (!motivo || motivo === 'Message absent from node' || propio) {
            logger.debug({ id: msg.key.id, jid: msg.key.remoteJid, stub: msg.messageStubType, motivo }, 'mensaje sin contenido')
            continue
          }
          // Un mensaje que no se descifra vuelve a llegar con cada reintento
          // que Baileys pide al remitente: se cuenta y se muestra UNA vez. Antes
          // contaba cada llegada, y dos o tres mensajes rotos llenaban solos el
          // umbral de limpieza.
          if (!badMacVisto(msg.key.id)) continue
          const rotulo = motivo.includes('Bad MAC') ? 'Bad MAC' : 'No se descifró'
          console.log(
            `  ${color.red('◈')} ${color.bold(color.red(rotulo))}  ${chatLabel} ${color.dim(jidShort)}  ${meLabel}  ${color.dim(motivo.slice(0, 60))}`,
          )
          // Solo un grupo tiene algo propio que limpiar: sus claves de grupo.
          // Un privado no —borrar ahí daba 0 archivos y reconectaba igual, y
          // al reconectar WhatsApp vuelve a mandar los mismos mensajes—: ahí
          // lo resuelve el reintento de Baileys, sin tocar nada.
          if (isGroup) this._handleBadMac(msg.key.remoteJid ?? '')
          continue
        }

        // Descartar re-entregas: el mismo mensaje puede llegar otra vez como
        // 'append' tras una reconexión (ventana de 5 min, arriba) o en el sync
        // posterior a un reinicio. Sin esto, un comando de economía dentro de
        // esa ventana se ejecuta dos veces. Ver core/dedup.ts.
        if (alreadyProcessed('main', msg.key.id)) {
          logger.debug({ id: msg.key.id, type }, 'mensaje duplicado descartado')
          continue
        }

        // Qué jid es cada mención, para que lo que el bot repita de este texto
        // muestre nombres y no números (ver lib/whatsapp/mentions.ts).
        const info = (msg.message.extendedTextMessage ?? msg.message.imageMessage ?? msg.message.videoMessage)?.contextInfo
        anotarMenciones([...(info?.mentionedJid ?? []), info?.participant, msg.key.participant])

        // Acá había otra línea de consola por mensaje ("Mensaje"), con los
        // mismos datos que la de "Handler" que escribe handler.ts un momento
        // después, que además trae el texto: dos escrituras a la consola por
        // mensaje para decir lo mismo.

        // ─── antidelete — "borrar para todos" llega como protocolMessage REVOKE,
        // no como un mensaje normal. El key adentro apunta al mensaje original
        // (no trae su contenido, solo de quién era).
        const revokeKey =
          msg.message.protocolMessage?.type === proto.Message.ProtocolMessage.Type.REVOKE
            ? msg.message.protocolMessage.key
            : null
        if (revokeKey?.remoteJid) {
          handleDeleteUpdate(this.sock!, {
            fromMe: !!revokeKey.fromMe,
            id: revokeKey.id ?? '',
            participant: revokeKey.participant ?? undefined,
            remoteJid: revokeKey.remoteJid,
          }).catch((err) => logger.warn({ err }, '[antidelete] handleDeleteUpdate falló'))
          continue
        }

        // ─── antiviewonce — reenvía medios "ver una vez" si el grupo lo activó
        if (msg.message.viewOnceMessageV2 || (msg.message as any).viewOnceMessageV2Extension) {
          handleViewOnce(this.sock!, msg.key.remoteJid ?? '', msg).catch((err) =>
            logger.warn({ err }, '[antiviewonce] handleViewOnce falló'),
          )
        }

        this.emit('message', msg, this.sock!)
      }
    })
  }

  getSocket(): WASocket | null {
    return this.sock
  }

  // ─── Watchdog de conexión zombie ────────────────────────────────────────
  // Hay un modo de falla donde el transporte sigue vivo y responde IQs, pero
  // WhatsApp dejó de empujar 'messages.upsert' a este dispositivo (visto tras
  // ~7-8h apagado — reconecta "ok" pero nunca más loguea un mensaje
  // entrante). Con cientos de grupos activos, tanto silencio no es tráfico
  // bajo, es la conexión colgada, y se fuerza una reconexión.
  //
  // Hasta la 8.15.0 este watchdog mandaba además su propio ping al servidor
  // cada 90 s. Era un duplicado: el keep-alive de Baileys manda EXACTAMENTE
  // el mismo IQ (`w:p`) cada keepAliveIntervalMs (25 s) y cierra la conexión
  // si en ese tiempo más 5 s no llegó nada, que es lo que el ping de acá
  // detectaba. Un despertar de la radio más, en un teléfono, sin detectar
  // nada nuevo. Lo que queda es la comprobación de silencio, que es local.
  private _startZombieWatchdog(): void {
    if (this.zombieCheckTimer) clearInterval(this.zombieCheckTimer)

    this.zombieCheckTimer = setInterval(async () => {
      // Si ya hay una reconexión en curso (p. ej. la conexión se cerró hace
      // instantes y scheduleReconnect() ya está agendado), un ping ahora
      // mismo va a fallar SIEMPRE — no es un zombie real, es que el socket
      // ya está muerto y sabemos por qué. requestReconnect() ya es un no-op
      // en ese caso (ver su comentario), pero sin este chequeo el catch de
      // abajo igual logueaba un WARN completo con stacktrace de "Connection
      // Closed" por cada uno de estos, como si fuera un segundo problema
      // real en vez de ruido esperado de la misma desconexión.
      if (!this.sock || this.isReconnecting) return

      const forceReconnect = (reason: string, extra?: Record<string, unknown>) => {
        logger.warn(extra ?? {}, reason)
        if (this.zombieCheckTimer) {
          clearInterval(this.zombieCheckTimer)
          this.zombieCheckTimer = null
        }
        this.requestReconnect()
      }

      const idleMs = Date.now() - this.lastMessageEventAt
      const limiteMs = this.ritmo.limite()
      if (idleMs > limiteMs) {
        forceReconnect(
          'Conexión zombie detectada (conectado pero sin mensajes entrantes) — forzando reconexión',
          { idleMinutes: Math.round(idleMs / 60_000), limitMinutes: Math.round(limiteMs / 60_000) },
        )
      }
    }, this.ZOMBIE_CHECK_INTERVAL_MS).unref()
  }

  // ─── Pulso de presencia ────────────────────────────────────────────────────
  // Ver comentario de PRESENCE_PULSE_INTERVAL_MS arriba. 'available' y a los
  // pocos segundos 'unavailable' — un pulso breve, no un "en línea" fijo.
  private _startPresencePulse(): void {
    if (this.presencePulseTimer) clearInterval(this.presencePulseTimer)

    this.presencePulseTimer = setInterval(async () => {
      if (!this.sock || this.isReconnecting) return
      try {
        await this.sock.sendPresenceUpdate('available')
        setTimeout(() => {
          this.sock?.sendPresenceUpdate('unavailable').catch(() => {})
        }, this.PRESENCE_PULSE_DURATION_MS).unref()
      } catch (err) {
        logger.debug({ err }, 'Pulso de presencia falló — no crítico')
      }
    }, this.PRESENCE_PULSE_INTERVAL_MS).unref()
  }

  // ─── Limpieza periódica de mapas en memoria ────────────────────────────────
  // Previene leak de memoria en bots con miles de grupos activos.
  private _startMemoryTrim(): void {
    setInterval(() => {
      const now = Date.now()
      // Limpiar entradas de Bad MAC inactivas (ventana expirada hace 5+ min)
      for (const [jid, entry] of this.badMacByGroup) {
        if (now - entry.windowStart > LOCAL_BAD_MAC_WINDOW_MS * 10) {
          this.badMacByGroup.delete(jid)
        }
      }
      // Limpiar clearingGroups atascados (seguridad: no debería quedar > 30s)
      if (this.clearingGroups.size > 10) {
        this.clearingGroups.clear()
      }
    }, 5 * 60_000).unref()
  }

  // ─── Bad MAC — por grupo, aislado ──────────────────────────────────────────
  // Rust es la fuente de verdad, tanto para el umbral por grupo como para el
  // umbral GLOBAL (agregado de todos los grupos — ver rust/src/bad_mac.rs).
  // Si Rust no está disponible, cae al fallback local en TS de abajo, que
  // hace lo mismo (por grupo + global) pero en memoria del proceso.
  private _endBacklog(why: string): void {
    this.backlogDone = true
    if (this.backlogTimer) {
      clearTimeout(this.backlogTimer)
      this.backlogTimer = null
    }
    logger.info(
      { badMacsDuringBacklog: this.backlogBadMacs },
      `Backlog terminado (${why}) — los Bad MAC vuelven a contar para la limpieza`,
    )
  }

  private _handleBadMac(groupJid: string): void {
    if (!groupJid) return
    if (this.clearingGroups.has(groupJid)) return
    // Si ya se limpió dos veces y sigue igual, limpiar no lo arregla: lo que
    // falla es del lado de quien manda, y lo resuelve el reintento de Baileys.
    // Seguir limpiando solo agrega reconexiones, y cada una trae de vuelta
    // los mismos mensajes. Visto: el mismo grupo limpiado 4 veces seguidas.
    if ((this.limpiezas.get(groupJid) ?? 0) >= MAX_LIMPIEZAS_POR_CHAT) {
      if (!this.rendidos.has(groupJid)) {
        this.rendidos.add(groupJid)
        logger.warn(
          `[socket] grupo ${groupJid.replace('@g.us', '')}: ya se limpió ${MAX_LIMPIEZAS_POR_CHAT} veces y siguen los Bad MAC — no se limpia más; quedan los reintentos de Baileys`,
        )
      }
      return
    }
    // Ver comentario de backlogDone: en el backlog no se limpia nada.
    if (!this.backlogDone) {
      this.backlogBadMacs++
      return
    }

    // Intentar con Rust primero (async, no bloquea el hilo)
    import('@lib/api/session.js')
      .then(({ sessionClient }) => {
        return sessionClient.reportBadMac(groupJid)
      })
      .then(({ count, shouldClear, scope }) => {
        if (!shouldClear) return
        if (scope === 'global') {
          this._doClearGlobal(count)
        } else {
          this._doClearForGroup(groupJid, count, 'Rust')
        }
      })
      .catch(() => {
        // Rust no disponible — usar fallback local (por grupo + global)
        this._localBadMacCheck(groupJid)
        this._globalBadMacCheck()
      })
  }

  /**
   * Los usuarios de la propia cuenta, por número y por LID, sin dispositivo
   * ni dominio: lo que la limpieza no puede tocar nunca (ver `es_propio` en
   * crates/session-api/src/routes.rs).
   */
  private propios(): string[] {
    const u = this.sock?.user as { id?: string; lid?: string } | undefined
    return [u?.id, u?.lid]
      .map((j) => (j ?? '').split('@')[0]!.split(':')[0]!)
      .filter(Boolean)
  }

  private _globalBadMacCheck(): void {
    const now = Date.now()
    if (now - this.globalBadMacClearedAt < GLOBAL_BAD_MAC_COOLDOWN) return

    this.globalBadMacEvents.push(now)
    this.globalBadMacEvents = this.globalBadMacEvents.filter(
      (t) => now - t <= GLOBAL_BAD_MAC_WINDOW_MS,
    )

    if (this.globalBadMacEvents.length >= GLOBAL_BAD_MAC_THRESHOLD) {
      this.globalBadMacEvents = []
      this.globalBadMacClearedAt = now
      this._doClearGlobal(GLOBAL_BAD_MAC_THRESHOLD)
    }
  }

  private _doClearGlobal(count: number): void {
    logger.warn(
      `[socket] ${count} Bad MACs repartidos entre varios grupos en los últimos ${GLOBAL_BAD_MAC_WINDOW_MS / 1000}s — sesión corrupta a nivel global, limpiando Signal + reconectando`,
    )
    import('@lib/api/session.js')
      .then(({ sessionClient }) => sessionClient.clearSignalSessions(undefined, this.propios()))
      .then((res) => {
        logger.info(
          `[socket] ${res.deleted} archivos Signal eliminados (clear global) — reconectando`,
        )
        this.requestReconnect()
      })
      .catch((err) => {
        logger.warn({ err }, '[socket] clearSignalSessions (global) falló — reconectando igual')
        this.requestReconnect()
      })
  }

  private _localBadMacCheck(groupJid: string): void {
    if (this.clearingGroups.has(groupJid)) return
    const now = Date.now()
    let entry = this.badMacByGroup.get(groupJid)
    if (!entry) {
      entry = { count: 0, windowStart: now, clearedAt: 0 }
      this.badMacByGroup.set(groupJid, entry)
    }
    // Cooldown post-clear
    if (now - entry.clearedAt < LOCAL_BAD_MAC_COOLDOWN) return
    // Reset ventana si expiró
    if (now - entry.windowStart > LOCAL_BAD_MAC_WINDOW_MS) {
      entry.count = 0
      entry.windowStart = now
    }
    entry.count++
    if (entry.count >= LOCAL_BAD_MAC_THRESHOLD) {
      entry.count = 0
      entry.clearedAt = now
      this._doClearForGroup(groupJid, LOCAL_BAD_MAC_THRESHOLD, 'local')
    }
  }

  private _doClearForGroup(groupJid: string, count: number, source: string): void {
    this.clearingGroups.add(groupJid)
    this.limpiezas.set(groupJid, (this.limpiezas.get(groupJid) ?? 0) + 1)
    logger.warn(
      `[socket] ${count} Bad MACs en grupo ${groupJid.replace('@g.us', '')} (${source}) — limpiando Signal + reconectando`,
    )
    import('@lib/api/session.js')
      .then(({ sessionClient }) => sessionClient.clearSignalSessions(groupJid, this.propios()))
      .then((res) => {
        logger.info(
          `[socket] ${res.deleted} archivos Signal eliminados (scope: grupo) — reconectando`,
        )
        this.clearingGroups.delete(groupJid)
        this.requestReconnect()
      })
      .catch((err) => {
        logger.warn({ err }, '[socket] clearSignalSessions falló — reconectando igual')
        this.clearingGroups.delete(groupJid)
        this.requestReconnect()
      })
  }
}

// ─── Singleton ────────────────────────────────────────────────────────────────
// Instancia única del socket principal — expuesta para que rutas de envío
// LARGAS (p. ej. handleAIResponse en handler.ts, que puede tardar 44s+
// esperando a Ollama) puedan pedir el socket VIVO justo antes de mandar, en
// vez de arrastrar el `sock` que se capturó al recibir el mensaje. Sin esto,
// una reconexión de por medio (Bad MAC, watchdog zombie, corte de red)
// invalida ese `sock` capturado, y el envío final falla con
// "Connection Closed" — aunque el bot ya esté reconectado y funcionando en
// ese mismo momento por el socket nuevo.
export const winsiSocket = new WinsiSocket()

import './lib/util/env.js'
// Antes que Baileys: reemplaza las firmas de libsignal (ver lib/whatsapp/fastCurve.ts).
import './lib/whatsapp/fastCurve.js'
import readline from 'node:readline'
import { spawn, type ChildProcess } from 'node:child_process'
import { join, resolve } from 'node:path'
import { closeSync, mkdirSync, openSync } from 'node:fs'
import { winsiSocket } from '@core/socket.js'
import { handleMessage, getActiveHandlerCount } from '@core/handler.js'
import { loadCommands } from '@plugins/commands/index.js'
import { logger } from '@core/logger.js'
import { config } from '@config'
import { loadAll, saveAll, startAutoSave, stopAutoSave } from '@core/persistence.js'
import { sessionClient } from '@lib/api/session.js'
import { flush as flushBotStats } from '@core/botStats.js'
import { rustRequest } from '@lib/api/rustHttp.js'
import { SESSION_API, sessionApiBinary, sessionApiHome } from '@lib/api/sessionApiPaths.js'
import { color, gradient, loader, ascii, themes, configure, components, BG, animate, canAnimate, setTitle, getTerminalWidth, visibleLen } from 'ansimax'
import { versionDelBot } from '@lib/util/version.js'
import { FALLOS_PARA_COLGADO, planear, reintentar, rutas } from '@lib/ai/cosxamixLaunch.js'


// Tema global — 'matrix' (verde/negro) en vez de 'dracula': recolorea TODO
// lo que usa themes.success/warning/error/style en toda la consola (no solo
// el banner de arranque), así el look "hacker" queda consistente durante
// toda la sesión, no solo al prender el bot.
themes.use('matrix')
configure({ animationSpeed: 'fast', reducedMotion: false })

// ─── Silenciar logs internos de libsignal (dependencia de Baileys) ──────────
// libsignal llama a console.info/warn/error directo con el objeto de sesión
// completo (o el stack del error) cada vez que una sesión Signal rota o un
// mensaje no se puede descifrar con ninguna sesión conocida — es ruido normal
// del protocolo (sesiones desincronizadas tras reconexiones, mensajes fuera de
// orden, etc.), ya tratado como no-fatal más abajo (unhandledRejection /
// uncaughtException), y no hay flag para desactivarlo desde fuera del paquete.
const NOISY_CONSOLE = [
  'Closing session:',
  'Decrypted message with closed session.',
  'Closing open session in favor of incoming prekey bundle',
  'Session already closed',
]
const NOISY_ERRORS  = ['Failed to decrypt message with any known session', 'Session error:']

// Estas dos también vuelcan el SessionEntry COMPLETO (buffers de claves
// incluidos) por consola — a diferencia de NOISY_CONSOLE (que se silencia
// del todo), acá queda una línea compacta para saber que está pasando sin
// el volcado gigante.
const SESSION_DUMP_LABELS: Record<string, string> = {
  'Removing old closed session:': '[libsignal] sesión Signal antigua eliminada (limpieza normal)',
  'Opening session:':             '[libsignal] nueva sesión Signal abierta',
}

const _origConsoleInfo = console.info.bind(console)
console.info = (...args: unknown[]) => {
  if (typeof args[0] === 'string' && args[0] in SESSION_DUMP_LABELS) {
    logger.debug(SESSION_DUMP_LABELS[args[0]])
    return
  }
  if (typeof args[0] === 'string' && NOISY_CONSOLE.some(p => (args[0] as string).startsWith(p))) return
  _origConsoleInfo(...args)
}

const _origConsoleWarn = console.warn.bind(console)
console.warn = (...args: unknown[]) => {
  if (typeof args[0] === 'string' && NOISY_CONSOLE.some(p => (args[0] as string).startsWith(p))) return
  _origConsoleWarn(...args)
}

const _origConsoleError = console.error.bind(console)
console.error = (...args: unknown[]) => {
  if (typeof args[0] === 'string' && NOISY_ERRORS.some(p => (args[0] as string).startsWith(p))) return
  _origConsoleError(...args)
}

// ─── Suprimir errores conocidos de decrypt ────────────────────────────────────
process.on('unhandledRejection', (reason: any) => {
  const msg = reason?.message ?? String(reason)
  if (
    msg.includes('Bad MAC') ||
    msg.includes('decrypt') ||
    msg.includes('Session error') ||
    msg.includes('Failed to decrypt') ||
    msg.includes('Connection Closed') ||
    msg.includes('Connection Lost') ||
    // sub-bot noise — never crash the main process
    msg.includes('SubBot') ||
    msg.includes('subbot') ||
    msg.includes('serbot') ||
    msg.includes('requestPairingCode') ||
    msg.includes('Cannot read properties of null')
  ) return
  logger.error({ reason }, 'Unhandled rejection')
})

process.on('uncaughtException', (err) => {
  const msg = err?.message ?? ''
  const NON_FATAL = [
    'Bad MAC', 'decrypt', 'Session error', 'Connection Closed', 'Connection Lost',
    'ECONNRESET', 'ECONNREFUSED', 'ECONNABORTED', 'ETIMEDOUT', 'ENOTFOUND',
    'EPIPE', 'ENETUNREACH', 'EHOSTUNREACH', 'socket hang up', 'read ECONNRESET',
    'write EPIPE', 'Stream Errored', 'network timeout',
    // sub-bot reconnect failures — isolated per bot, never fatal
    'reconexión falló', 'startSubBot error', 'restore falló',
    'requestPairingCode', 'Cannot read properties of null',
  ]
  if (NON_FATAL.some(e => msg.includes(e))) {
    logger.warn({ msg }, 'Error de red ignorado (no fatal)')
    return
  }
  logger.error({ err }, 'Uncaught exception fatal')
  process.exit(1)
})

// ─── Procesos hijos auto-gestionados (Rust/Python) ──────────────────────────
// El bot levanta sus propias dependencias igual que ya hacía con Python — un
// solo árbol de procesos, un solo lugar donde se limpia todo al salir.
const spawnedChildren: ChildProcess[] = []

// Evita que el reinicio automático de Rust/Python dispare un respawn
// espurio cuando la muerte del proceso fue provocada por nosotros al apagar.
let _shuttingDown = false

function killSpawnedChildren(): void {
  _shuttingDown = true
  for (const child of spawnedChildren) {
    try { child.kill() } catch {}
  }
}

// sessionClient.save() encola las creds con un debounce de 5s (ver session.ts),
// así que al apagar puede haber hasta 5 segundos de credenciales sin respaldar
// en Rust. flushNow() fuerza esa última escritura — su propio doc-comment ya
// decía "usar en graceful shutdown", pero no lo llamaba nadie. Ese respaldo es
// el que lee authVerifier.readBackup() para recuperar cuando la sesión en disco
// está corrupta: justo el momento en que interesa que esté al día.
//
// Va SIEMPRE antes de killSpawnedChildren(): escribe por HTTP contra Rust, y
// killSpawnedChildren() mata ese proceso.
//
// Techo de 2s porque /write hace un fsync() real y en Windows con antivirus
// puede tardar más (ver FETCH_TIMEOUT_MS en lib/api/session.ts). El supervisor
// manda SIGKILL a los 5s de SIGTERM, y esperar el flush arriesgaría perder
// también saveAll(), que importa más.
function flushSessionCapped(): Promise<void> {
  return Promise.race([
    // Los contadores del último minuto van con las creds: los dos escriben
    // contra Rust y los dos se perderían si se matara el proceso antes.
    Promise.all([
      sessionClient.flushNow().catch(() => {}),
      flushBotStats().catch(() => {}),
    ]).then(() => {}),
    new Promise<void>(resolve => setTimeout(resolve, 2_000)),
  ])
}

// ─── Graceful shutdown ────────────────────────────────────────────────────────
function shutdownCleanly(): void {
  console.log()
  console.log(`  ${themes.warning('◆')} ${color.bold(themes.warning(`${config.botName} detenido por el usuario`))}`)
  console.log(`  ${color.dim('Guardando datos...')}`)

  void flushSessionCapped().finally(() => {
  killSpawnedChildren()
  stopAutoSave()

  saveAll()
    .catch(() => {})
    .finally(() => {
      console.log(`  ${color.dim('Datos guardados — puedes reiniciar con npm run dev')}`)
      console.log()
      import('@plugins/commands/jadibot/serbot.js').then(({ subBots }) => {
        for (const [, bot] of subBots) {
          try { bot.sock?.ev?.removeAllListeners() } catch {}
          try { bot.sock?.ws?.close() }             catch {}
        }
      }).catch(() => {}).finally(() => {
        try { process.stdin.setRawMode(false) } catch {}
        process.exit(0)
      })
    })
  })
}

let _askingExit = false

process.on('SIGINT', () => {
  if (_askingExit) return
  _askingExit = true

  process.stdout.write('\n')
  process.stdout.write(`  ${themes.warning('◆')} ¿Deseas salir? (s/n): `)

  // Sacar stdin de raw mode para que readline pueda leer
  try { process.stdin.setRawMode(false) } catch {}
  process.stdin.resume()
  process.stdin.setEncoding('utf8')

  const rl = readline.createInterface({ input: process.stdin, terminal: false })

  // Sin respuesta en 10s → continuar
  const timer = setTimeout(() => {
    rl.close()
    process.stdout.write('\n')
    console.log(`  ${color.dim('(tiempo agotado — continuando...)')}`)
    _askingExit = false
  }, 10_000)

  rl.once('line', (line) => {
    clearTimeout(timer)
    rl.close()
    const ans = line.trim().toLowerCase()
    if (ans === 's' || ans === 'si' || ans === 'y' || ans === 'yes' || ans === '1') {
      shutdownCleanly()
    } else {
      console.log(`  ${color.dim('Continuando...')}`)
      _askingExit = false
    }
  })
})

process.on('SIGTERM', () => {
  console.log()
  console.log(`  ${themes.warning('◆')} ${color.bold(themes.warning(`${config.botName} detenido (SIGTERM)`))}`)
  try { process.stdin.setRawMode(false) } catch {}
  void flushSessionCapped().finally(() => {
    killSpawnedChildren()
    stopAutoSave()
    saveAll().catch(() => {}).finally(() => process.exit(0))
  })
})

// ─── La API de Python ya no existe ───────────────────────────────────────────
//
// Acá se levantaba `python/api/app.py` si no estaba corriendo. Desde la 8.11.0
// no hay nada que levantar: lo último que servía eran los tres comandos de
// imagen, que están en rust/src/vision.rs, y la API se había quedado con un
// solo endpoint de salud que solo consultaban sus propios vigilantes.
//
// Python sigue en el proyecto, pero solo como herramienta de consola
// (`npm run monitor`, `npm run manage`), que se abre a mano y no la lanza nadie
// automáticamente.

// ─── Rust Session API auto-arranque ──────────────────────────────────────────

async function isRustApiUp(): Promise<boolean> {
  try {
    const res = await rustRequest('GET', '/health/live', undefined, { timeout: 2_000 })
    return res.status >= 200 && res.status < 300
  } catch {
    return false
  }
}

async function ensureRust(): Promise<void> {
  if (await isRustApiUp()) return

  const exe       = sessionApiBinary()
  const hasBinary = exe !== null
  const home      = sessionApiHome()
  // AUTH_DIR absoluto: un .env viejo traído de rust/ puede decir `../auth`,
  // que era relativo a rust/ y desde data/session-api/ apuntaría a otro lado.
  // dotenvy no pisa variables que ya vienen en el entorno, así que esta gana.
  const env = { ...process.env, AUTH_DIR: resolve(config.sessionPath) }

  const stopSpin = loader.spin('Iniciando Rust Session API...')

  const proc = hasBinary
    ? spawn(exe, [], { cwd: home, env, stdio: ['ignore', 'ignore', 'ignore'] })
    : spawn(
        'cargo',
        ['run', '--release', '-p', SESSION_API, '--manifest-path', join(process.cwd(), 'Cargo.toml')],
        { cwd: home, env, stdio: ['ignore', 'ignore', 'ignore'], shell: process.platform === 'win32' },
      )
  spawnedChildren.push(proc)

  proc.on('error', (err) => {
    stopSpin(`Rust no pudo iniciar: ${err.message}`, false)
  })

  // Reiniciar Rust si muere inesperadamente (exit code != 0), salvo apagado voluntario.
  proc.on('exit', (code) => {
    if (!_shuttingDown && code !== 0 && code !== null) {
      logger.warn(`Rust Session API terminó con código ${code} — reiniciando en 3s`)
      setTimeout(() => ensureRust().catch(() => {}), 3_000)
    }
  })

  // Sin binario compilado, la primera vez puede tardar varios minutos.
  const deadline = Date.now() + (hasBinary ? 15_000 : 180_000)
  let up = false
  while (Date.now() < deadline) {
    if (await isRustApiUp()) { up = true; break }
    await new Promise(r => setTimeout(r, 500))
  }
  if (up) stopSpin('Rust Session API lista', true)
  else    stopSpin('Rust no respondió a tiempo — continuando sin él', false)
}

// ─── Cosxamix auto-arranque ──────────────────────────────────────────────────
//
// Si el .env apunta a un Cosxamix local (ver lib/ai/cosxamixLaunch.ts), el bot lo
// levanta como a la Session API, pero SIN esperarlo: cargar el modelo tarda
// ~45 s, y mientras tanto la Session API ve que no responde y sigue con el
// resto de la cascada de IA. Se lo vigila con /health cada 30 s: si deja de
// responder tres veces seguidas después de haber estado arriba, se lo mata y se
// lo relanza.

let cosxamix: ChildProcess | null = null
const caidasCosxamix: number[] = []

async function cosxamixResponde(puerto: string): Promise<boolean> {
  try {
    const r = await fetch(`http://127.0.0.1:${puerto}/health`, { signal: AbortSignal.timeout(10_000) })
    return r.ok
  } catch {
    return false
  }
}

async function ensureCosxamix(): Promise<void> {
  const plan = planear(process.env, process.cwd())
  if (!plan.arrancar) {
    // Que no lo use es lo normal y no se dice nada; que lo pida y falte algo, sí.
    if (plan.motivo !== 'el .env no apunta a Cosxamix') logger.warn(`Cosxamix: ${plan.motivo}`)
    return
  }
  const puerto = plan.entorno.COSXAMIX_PORT!
  // Si ya hay uno corriendo —lanzado a mano, o de un bot anterior que no lo
  // cerró—, se usa ese.
  if (await cosxamixResponde(puerto)) {
    console.log(`  ${themes.success('✔')} Cosxamix ya estaba corriendo en el puerto ${puerto}`)
    return
  }

  const r = rutas(process.cwd())
  mkdirSync(r.home, { recursive: true })
  // Su salida a un archivo, que se reescribe en cada arranque: la de la
  // última vez es la que explica una caída. El descriptor va directo al hijo
  // y se cierra acá, así que el bot no lee ni copia un byte de ese log.
  const log = openSync(r.log, 'w')
  const t0 = Date.now()
  const proc = spawn(r.binario, [], { cwd: r.home, env: { ...process.env, ...plan.entorno }, stdio: ['ignore', log, log] })
  closeSync(log)
  cosxamix = proc
  spawnedChildren.push(proc)
  console.log(`  ${themes.info('◈')} Cosxamix: cargando ${plan.entorno.COSXAMIX_GGUF} en segundo plano ${color.dim('(~45 s; mientras tanto, el resto de la IA)')}`)

  let arriba = false
  let colgado = false
  let fallos = 0
  const vigilante = setInterval(() => {
    void cosxamixResponde(puerto).then((ok) => {
      if (ok) {
        if (!arriba) logger.info(`Cosxamix listo en ${Math.round((Date.now() - t0) / 1000)} s`)
        arriba = true
        fallos = 0
        return
      }
      // Mientras carga no responde, y eso no es un cuelgue.
      if (!arriba || ++fallos < FALLOS_PARA_COLGADO) return
      logger.warn(`Cosxamix no responde a /health hace ${FALLOS_PARA_COLGADO} chequeos — se reinicia`)
      colgado = true
      proc.kill('SIGKILL')
    })
  }, 30_000)
  vigilante.unref()

  proc.on('error', (err) => logger.warn(`Cosxamix no pudo iniciar: ${err.message}`))
  proc.on('exit', (code) => {
    clearInterval(vigilante)
    if (cosxamix === proc) cosxamix = null
    // Matado por un cuelgue sale con señal y código null: se relanza igual.
    if (_shuttingDown || (code === 0 && !colgado)) return
    caidasCosxamix.push(Date.now())
    if (!reintentar(caidasCosxamix, Date.now())) {
      logger.warn(`Cosxamix se cayó 5 veces en 10 minutos — no se relanza. Ver ${r.log}`)
      return
    }
    logger.warn(`Cosxamix terminó (${colgado ? 'colgado' : `código ${code}`}) — se relanza en 5 s`)
    setTimeout(() => ensureCosxamix().catch(() => {}), 5_000).unref()
  })
}

// ─── Banner ───────────────────────────────────────────────────────────────────
function platformLabel(): string {
  return process.platform === 'win32'  ? 'Windows'
       : process.platform === 'linux'  ? 'Linux'
       : process.platform === 'darwin' ? 'macOS'
       : process.platform
}

// Verde matrix — mismos tonos que el tema 'matrix' de ansimax, para que el
// banner y el resto de la consola (themes.success/warning/etc, ya recoloreados
// arriba) se vean como una sola paleta consistente, no dos estilos pegados.
const MATRIX_GREEN  = '#00ff41'
const MATRIX_GREENS = [MATRIX_GREEN, '#008f11', MATRIX_GREEN]

/** Cuántas veces el supervisor reinició el bot (0 = el primer arranque). */
const REINICIO = Number(process.env.WINSI_REINICIO ?? 0)

/** El título de la ventana de la terminal (Termux lo muestra en la barra). */
function titulo(estado: string): void {
  if (process.stdout.isTTY) process.stdout.write(setTitle(`${config.botName} · ${estado}`))
}

async function printBanner() {
  // En un reinicio NO se borra la pantalla: arriba está por qué se cayó.
  if (REINICIO === 0) console.clear()
  else console.log(`\n  ${themes.warning('↻')} ${color.bold(`Reinicio #${REINICIO}`)} ${color.dim('— lo de arriba es lo que pasó')}`)
  console.log()
  titulo('iniciando')

  // Intro tipo "terminal descifrando texto" antes del logo — símbolos random
  // que se van resolviendo en el texto real. Charset a propósito solo ASCII
  // (sin katakana/unicode raro) porque la codepage de la consola de Windows
  // ya mostraba mojibake con acentos normales — no hay que darle más leña.
  //
  // Solo en el primer arranque y si la terminal anima (canAnimate: hay TTY y
  // colores); en un log, con NO_COLOR o en un reinicio, no se espera nada.
  if (REINICIO === 0 && canAnimate()) {
    await animate.reveal('DESCIFRANDO SESION...', {
      charset: '01#$%&*<>[]{}/\\?!',
      duration: 550,
    }).catch(() => {})
    console.log()
  }

  // Título con gradiente — ASCII art si está disponible, fallback a texto
  let title: string
  try {
    title = ascii.banner(config.botName.toUpperCase(), {
      font:         'big',
      colorFn:      (t: string) => gradient(t, MATRIX_GREENS),
      perCharColor: true,
    })
  } catch {
    title = `  ${gradient(`${config.botName} v${versionDelBot()}`, MATRIX_GREENS)}`
  }
  // El logo grande mide ~60 columnas: en una terminal más angosta (Termux
  // vertical) se partía renglón por renglón. Ahí va el nombre en texto.
  const ancho = getTerminalWidth()
  if (Math.max(...title.split('\n').map(l => visibleLen(l))) > ancho) {
    title = `  ${gradient(config.botName.toUpperCase(), MATRIX_GREENS)}`
  }
  console.log(title)
  console.log(`  ${color.dim('by Hepein Oficial')}  ${color.dim('·')}  ${themes.success('sistema en línea')}`)
  console.log()

  const badges = [
    components.badge('version',  versionDelBot(),  { labelBg: BG.black, valueBg: BG.green }),
    components.badge('node',     process.version,  { labelBg: BG.black, valueBg: BG.brightGreen }),
    components.badge('platform', platformLabel(),  { labelBg: BG.black, valueBg: BG.green }),
    components.badge('github',   'Brashkie',        { labelBg: BG.black, valueBg: BG.brightGreen }),
  ]
  // Los badges en las filas que hagan falta para que entren, en vez de una
  // sola línea de ~70 columnas que la terminal partía por cualquier lado.
  const filas: string[][] = [[]]
  let usado = 0
  for (const b of badges) {
    const w = visibleLen(b) + 1
    if (usado + w > ancho - 2 && filas.at(-1)!.length) { filas.push([]); usado = 0 }
    filas.at(-1)!.push(b)
    usado += w
  }
  for (const f of filas) console.log(`  ${f.join(' ')}`)
  console.log()
  console.log(`  ${ascii.divider({ width: Math.min(40, ancho - 4) })}`)
  console.log()
  // Acá había una barra "Iniciando sistema..." de 6 pasos de 280 ms que no
  // esperaba nada: 1,7 s de demora antes de levantar la Session API, en cada
  // arranque y en cada reinicio. Lo que de verdad tarda tiene su spinner abajo.
}

// ─── Info de conexión ─────────────────────────────────────────────────────────
async function printConnected(jid: string, cmdCount: number) {
  const number = jid.replace('@s.whatsapp.net', '').replace(':0', '').replace(/:.*/, '')

  console.log()
  const connectedBody = [
    `${color.dim('numero')}    ${color.cyan(`+${number}`)}`,
    `${color.dim('comandos')}  ${themes.warning(`${String(cmdCount)} cargados`)}`,
    `${color.dim('hora')}      ${new Date().toLocaleTimeString('es-PE')}`,
  ].join('\n')
  console.log(ascii.box(connectedBody, {
    title:       `${themes.success('◆')} Conectado`,
    titleAlign:  'center',
    borderStyle: 'rounded',
    padding:     1,
  }))
  console.log()

  // Acá se consultaba /api/v1/pending de Python: contaba los "mensajes
  // pendientes", los leía y los marcaba como procesados... sin hacer NADA con
  // ellos. Era un contador decorativo para este banner, y sostenerlo costaba
  // una llamada HTTP a Python por CADA mensaje del bot (la tercera del
  // middleware logger). Quien sí recupera trabajo a medias tras un reinicio es
  // replayOutbox(), que reenvía mensajes de verdad — ver lib/whatsapp/media_sender.ts.

  console.log()
  console.log(`  ${color.dim('listo — bot activo')}`)
  console.log()
}

// ─── Main ─────────────────────────────────────────────────────────────────────
async function main() {
  await printBanner()

  // La salida a internet de la Session API (ver core/rustEgress.ts): antes de
  // arrancarla, para que herede la dirección en el entorno.
  const { startEgress } = await import('@core/rustEgress.js')
  process.env.WINSI_EGRESS_URL = await startEgress()

  // Rust → Python. El bot levanta sus propias dependencias — un solo árbol de
  // procesos, un solo lugar donde se limpian.
  await ensureRust()
  // Sin await de su carga: arranca en segundo plano (ver ensureCosxamix).
  await ensureCosxamix()

  const stopData = loader.spin('Cargando datos guardados...')
  await loadAll()
  startAutoSave(30_000)
  stopData('Datos cargados', true)

  const stopLoad = loader.spin('Cargando comandos...')
  await loadCommands()
  stopLoad('Comandos cargados', true)

  const winsi = winsiSocket

  winsi.on('message', (msg, sock) => {
    handleMessage(msg, sock)
  })

  const stopConn = loader.spin('Conectando a WhatsApp...')
  titulo('conectando')

  winsi.on('ready', async (sock) => {
    stopConn('WhatsApp conectado', true)
    const jid = sock.user?.id ?? ''
    // Si la última vez WhatsApp sacó a la sesión, se les avisa a los dueños.
    void import('@core/sessionAlert.js').then((m) => m.avisarSiHubo(sock)).catch(() => {})
    const { commandRegistry } = await import('@plugins/commands/index.js')
    // El registro tiene una entrada por nombre Y por alias (808 claves para
    // 242 comandos): se cuentan los comandos, no las claves.
    await printConnected(jid, new Set(commandRegistry.values()).size)
    titulo('activo')

    try {
      const { startWebhookReceiver } = await import('@plugins/webhooks/receiver.js')
      startWebhookReceiver(sock)
    } catch {}

    try {
      const { restoreSubBots } = await import('@plugins/commands/jadibot/serbot.js')
      await restoreSubBots(sock)
    } catch {}

    // Reenviar lo que quedó encolado sin salir (crash o cuelgue a mitad de una
    // operación de economía). Va después de restoreSubBots para no competir con
    // el arranque, y es seguro en reconexiones: replayOutbox solo toma lo que
    // lleva más de 60s encolado. Ver sendCritical en lib/whatsapp/media_sender.ts.
    try {
      const { replayOutbox } = await import('@lib/whatsapp/media_sender.js')
      await replayOutbox(sock)
    } catch (err) {
      logger.warn({ err }, 'Outbox: replay falló')
    }

    try {
      // Reentrante a propósito — en cada 'ready' (primer arranque o
      // reconexión) actualiza la referencia al socket vivo; el servidor en
      // sí solo se levanta una vez (ver flag `started` en server.ts).
      const { startDashboard } = await import('@dashboard/server.js')
      startDashboard(sock)
    } catch (err) {
      logger.warn({ err }, 'Panel web no pudo iniciar')
    }

    try {
      const { setupBirthdayChecker } = await import('@plugins/commands/general/birthday.js')
      setupBirthdayChecker(sock)
    } catch {}

    try {
      const { setupReminders } = await import('@lib/util/reminders.js')
      setupReminders(sock)
    } catch (err) {
      logger.warn({ err }, 'Recordatorios no pudieron iniciar')
    }

    try {
      const { setupRaids } = await import('@lib/games/raidWorld.js')
      setupRaids(sock)
    } catch (err) {
      logger.warn({ err }, 'Raids no pudieron iniciar')
    }

    try {
      const { setupGiveaways } = await import('@lib/games/giveaways.js')
      setupGiveaways(sock)
    } catch (err) {
      logger.warn({ err }, 'Sorteos no pudieron iniciar')
    }

    try {
      const { setupSubastas } = await import('@lib/games/auctions.js')
      setupSubastas(sock)
    } catch (err) {
      logger.warn({ err }, 'Subastas no pudieron iniciar')
    }

    try {
      const { devolverManosInterrumpidas } = await import('@plugins/commands/rpg/blackjack.js')
      devolverManosInterrumpidas()
    } catch (err) {
      logger.warn({ err }, 'Blackjack: no se pudieron devolver las manos interrumpidas')
    }

    try {
      const { devolverManosInterrumpidas } = await import('@plugins/commands/rpg/poker.js')
      devolverManosInterrumpidas()
    } catch (err) {
      logger.warn({ err }, 'Póker: no se pudieron devolver las manos interrumpidas')
    }

    try {
      const { pagarPendientes } = await import('@core/economy.js')
      await pagarPendientes()
    } catch (err) {
      logger.warn({ err }, 'Economía: no se pudieron pagar los premios pendientes')
    }

    try {
      const { devolverManosInterrumpidas } = await import('@plugins/commands/rpg/invest.js')
      await devolverManosInterrumpidas()
    } catch (err) {
      logger.warn({ err }, 'Inversiones: no se pudieron devolver las interrumpidas')
    }

    try {
      const { devolverManosInterrumpidas } = await import('@plugins/commands/rpg/arena.js')
      devolverManosInterrumpidas()
    } catch (err) {
      logger.warn({ err }, 'Arena: no se pudieron devolver las apuestas interrumpidas')
    }
  })

  winsi.on('closed', () => {
    // 'closed' solo llega por loggedOut (401) o kick de otra sesión (440)
    // — no es un error de red, es que WhatsApp desconectó la sesión intencionalmente.
    console.log()
    console.log(`  ${themes.error('◆')} ${color.bold(themes.error('Sesión cerrada por WhatsApp'))}`)
    console.log(`  ${color.dim('Si fue un logout: borra /auth y reinicia para escanear QR nuevo')}`)
    console.log(`  ${color.dim('Si otra conexión entró con las mismas credenciales: ¿hay otra copia del bot?')}`)
    console.log(`  ${color.dim('Si no, alguien puede tener la sesión: cierra los dispositivos vinculados y escanea de nuevo')}`)
    console.log()
    stopAutoSave()
    saveAll().catch(() => {}).finally(() => process.exit(0))
  })

  try {
    await winsi.connect()
  } catch (err) {
    stopConn('Error al conectar', false)
    throw err
  }
}

// ─── Heartbeat diagnóstico — RAM + event-loop lag cada 60s ───────────────────
// Si el bot deja de responder pero el proceso sigue abierto, este log es la
// forma de distinguir "event loop bloqueado" (lag alto o el log deja de salir)
// de "Baileys perdió la conexión" (el log sigue saliendo normal, lag bajo).
function startHeartbeatLogger(): void {
  const INTERVAL_MS  = 60_000
  const LAG_WARN_MS  = 1_000   // drift > 1s sobre lo esperado = event loop bajo presión
  let expected = Date.now() + INTERVAL_MS

  setInterval(() => {
    const now = Date.now()
    const lag = Math.max(0, now - expected)
    expected  = now + INTERVAL_MS

    const mem = process.memoryUsage()
    const rssMB  = +(mem.rss      / 1024 / 1024).toFixed(1)
    const heapMB = +(mem.heapUsed / 1024 / 1024).toFixed(1)
    const activeHandlers = getActiveHandlerCount()

    if (lag > LAG_WARN_MS) {
      logger.warn({ rssMB, heapMB, lagMs: lag, activeHandlers }, 'Heartbeat — event loop con lag alto')
    } else {
      logger.info({ rssMB, heapMB, lagMs: lag, activeHandlers }, 'Heartbeat — proceso vivo')
    }
  }, INTERVAL_MS).unref()
}

// ─── Watchdog heartbeat — ping a Rust cada 20s ───────────────────────────────
// Si el event loop se congela, los pings dejan de llegar y Rust lo detecta.
// GET /watchdog/status desde un monitor externo puede alertar o reiniciar.
function startWatchdogPing(): void {
  // Por el cliente único (lib/api/rustHttp.ts), que pone la clave de config.
  //
  // Acá se leía RUST_API_KEY, el nombre que se retiró en la 8.12.0: todos los
  // latidos daban 401, y Rust nunca recibió uno. No se notaba porque el
  // supervisor tenía el mismo error y tampoco podía preguntar; al arreglarlo
  // solo a él, habría visto "nunca hubo latido = colgado" y reiniciado el bot a
  // los 2 minutos de arrancar, y después cada 5.
  setInterval(() => {
    rustRequest('POST', '/watchdog/ping', {}, { timeout: 2_000 }).catch(() => { /* Rust no está corriendo */ })
  }, 20_000).unref()
}

main().catch(err => {
  logger.error({ err }, 'Error fatal')
  process.exit(1)
})

startWatchdogPing()
startHeartbeatLogger()

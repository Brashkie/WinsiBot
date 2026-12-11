import type { Command } from '../../../types/index.js'
import { safeSend, sendCritical } from '@lib/whatsapp/media_sender.js'
import { logger } from '@core/logger.js'
import { getUserData, isOnCooldown, setCooldown, getCooldownLeft, fmtCooldown } from '@core/events.js'
import { cambiarSaldos } from '@core/economy.js'
import { textoDeMotivo } from '@lib/games/ledger.js'
import { ApuestasAbiertas } from '@lib/games/openBets.js'
import { resolveSymbol, fmtPrice, fmtPct, trendArrow, TIMEFRAMES } from '@lib/games/market.js'
import { montoDe } from '@lib/games/amount.js'

// ─── Apuestas pendientes (una por usuario) ─────────────────────────────────────

interface Bet {
  sender:     string
  symbol:     string
  direction:  'up' | 'down'
  amount:     number
  entryPrice: number
  resolveAt:  number
  chatJid:    string
  sock:       any
  timer:      NodeJS.Timeout
}

const activeBets = new Map<string, Bet>()

// Las inversiones abiertas viven en un temporizador en memoria: se anotan para
// devolverlas si el bot se reinicia a la mitad (ver openBets.ts).
const abiertas = new ApuestasAbiertas('invest')
const anotar = () => abiertas.anotar([...activeBets].map(([s, b]) => [s, b.amount]))

/** Ver openBets.ts. La llama el 'ready' de index.ts. */
export const devolverManosInterrumpidas = () => abiertas.devolver()

// Payout: 80% de ganancia (1.8x)
const PAYOUT = 0.80

// Cooldown entre apuestas: 10s
const BET_CD = 10_000

// ─── Resolver apuesta ─────────────────────────────────────────────────────────

async function resolveBet(bet: Bet): Promise<void> {
  activeBets.delete(bet.sender)
  anotar()

  const asset    = resolveSymbol(bet.symbol)
  const exitPrice = asset?.price ?? bet.entryPrice
  const priceDiff = exitPrice - bet.entryPrice
  const won       = bet.direction === 'up' ? priceDiff > 0 : priceDiff < 0

  const pct   = ((exitPrice - bet.entryPrice) / bet.entryPrice) * 100
  const arrow = trendArrow(pct)

  // La apuesta ya se cobró al abrir. Ganar devuelve la apuesta más la
  // ganancia; perder no cobra nada más. Hasta la 9.2 se cobraba de nuevo al
  // perder (−200%) y al ganar se pagaba solo la ganancia, sin devolver la
  // apuesta (−20% aunque se ganara).
  const gain   = Math.round(bet.amount * PAYOUT)
  if (won) await abiertas.pagar(bet.sender, bet.amount + gain)
  const newBal = getUserData(bet.sender).money

  const dirLabel = bet.direction === 'up' ? '📈 SUBE' : '📉 BAJA'
  const result   = won
    ? `✅ *¡ACERTASTE!*  ${dirLabel}`
    : `❌ *FALLASTE*  (el mercado fue ${trendArrow(-Math.sign(priceDiff) as any)})`

  const text = [
    `╭─「 📊 RESULTADO 」`,
    `│`,
    `│ ${arrow} \`${bet.symbol}\`  ¥${fmtPrice(bet.entryPrice)} → ¥${fmtPrice(exitPrice)}`,
    `│ Cambio  \`${fmtPct(pct)}\``,
    `│`,
    `│ ${result}`,
    won
      ? `│ Ganancia  +¥${gain.toLocaleString()}`
      : `│ Pérdida   -¥${bet.amount.toLocaleString()}`,
    `│ Balance   ¥${newBal.toLocaleString()}`,
    `╰─`,
  ].join('\n')

  // sendCritical: la apuesta ya se resolvió y el saldo ya se ajustó arriba.
  // Antes esto era safeSend(...).catch(() => {}) — si el envío fallaba, el
  // usuario no se enteraba NUNCA del resultado de su inversión, el dinero ya
  // se había movido, y el error se tragaba sin dejar ni un log. Ahora queda en
  // el outbox y se reenvía al arrancar; el catch solo evita una promesa
  // rechazada sin manejar (esto corre desde un setTimeout).
  await sendCritical(bet.sock, bet.chatJid, { text }).catch(err =>
    logger.warn({ err, sender: bet.sender }, 'invest: no se pudo avisar el resultado — queda en el outbox'),
  )
}

// ─── Comando ──────────────────────────────────────────────────────────────────

const command: Command = {
  name:        'invertir',
  aliases:     ['apostar', 'bet', 'inv'],
  description: 'Apuesta sobre si un activo sube o baja  |  !invertir btc 100 sube 1m',
  category:    'rpg',
  cooldown:    0,

  async execute({ sock, jid, msg, sender, pushName, args, prefix }) {

    // ─── Ya tiene una apuesta activa ──────────────────────────────────────
    if (activeBets.has(sender)) {
      const b    = activeBets.get(sender)!
      const left = Math.max(0, Math.ceil((b.resolveAt - Date.now()) / 1000))
      await safeSend(() => sock.sendMessage(jid, {
        text: [
          `╭─「 Ya tenés una apuesta activa 」`,
          `│`,
          `│ \`${b.symbol}\` ¥${b.amount.toLocaleString()} ${b.direction === 'up' ? '📈 SUBE' : '📉 BAJA'}`,
          `│ Resuelve en *${left}s*`,
          `╰─`,
        ].join('\n'),
      }, { quoted: msg }))
      return
    }

    // ─── Cooldown ──────────────────────────────────────────────────────────
    if (isOnCooldown(sender, 'lastBet', BET_CD)) {
      const left = getCooldownLeft(sender, 'lastBet', BET_CD)
      await safeSend(() => sock.sendMessage(jid, {
        text: `> ⏳ Espera *${fmtCooldown(left)}* antes de apostar de nuevo.`,
      }, { quoted: msg }))
      return
    }

    // ─── Parsear args: !invertir <símbolo> <monto> <sube|baja> [tiempo] ──
    const [symArg, amtArg, dirArg, tfArg] = args

    if (!symArg || !amtArg || !dirArg) {
      await safeSend(() => sock.sendMessage(jid, {
        text: [
          `╭─「 📊 INVERSIÓN BINARIA 」`,
          `│`,
          `│ \`${prefix}invertir <activo> <¥> <sube|baja> [tiempo]\``,
          `│`,
          `│ Activos  BTC · ETH · GOLD · SOL · WINSI · BRSCO`,
          `│ Tiempo   30s · 1m · 3m · 5m (default: 1m)`,
          `│ Pago     +80% si acertás, -100% si fallás`,
          `│`,
          `╰─ Ejemplo: \`${prefix}invertir btc 200 sube 1m\``,
        ].join('\n'),
      }, { quoted: msg }))
      return
    }

    const asset = resolveSymbol(symArg)
    if (!asset) {
      await safeSend(() => sock.sendMessage(jid, {
        text: `✗ Activo *${symArg.toUpperCase()}* no existe\n§ Usa: BTC, ETH, GOLD, SOL, WINSI, BRSCO`,
      }, { quoted: msg }))
      return
    }

    const amount = montoDe(amtArg)
    if (Number.isNaN(amount) || amount < 10) {
      await safeSend(() => sock.sendMessage(jid, {
        text: `✗ Monto mínimo: ¥10`,
      }, { quoted: msg }))
      return
    }

    const dirNorm = dirArg.toLowerCase()
    const direction: 'up' | 'down' | null =
      ['sube', 'up', 'arriba', 'alza', '📈'].includes(dirNorm) ? 'up'   :
      ['baja', 'down', 'abajo', 'cae',  '📉'].includes(dirNorm) ? 'down' : null

    if (!direction) {
      await safeSend(() => sock.sendMessage(jid, {
        text: `✗ Dirección inválida. Usa *sube* o *baja*`,
      }, { quoted: msg }))
      return
    }

    const tfKey  = (tfArg ?? '1m').toLowerCase()
    const tfMs   = TIMEFRAMES[tfKey] ?? TIMEFRAMES['1m']!
    const tfLabel = Object.entries(TIMEFRAMES).find(([,v]) => v === tfMs)?.[0] ?? '1m'

    const user = getUserData(sender, pushName)
    if (user.money < amount) {
      await safeSend(() => sock.sendMessage(jid, {
        text: `✗ No tienes suficientes BrasCoins (tienes ¥${user.money.toLocaleString()})`,
      }, { quoted: msg }))
      return
    }

    // Descontar apuesta inmediatamente, por la operación de Ada/SPARK.
    const r = await cambiarSaldos([{ cuenta: { jid: sender, campo: 'money' }, delta: -amount }])
    if (!r.ok) {
      await safeSend(() => sock.sendMessage(jid, { text: `✗ ${textoDeMotivo(r.motivo)}` }, { quoted: msg }))
      return
    }
    // En la espera pudo abrirse otra inversión del mismo usuario.
    if (activeBets.has(sender)) {
      await abiertas.pagar(sender, amount)
      await safeSend(() => sock.sendMessage(jid, { text: '✗ Ya tienes una inversión abierta.' }, { quoted: msg }))
      return
    }
    setCooldown(sender, 'lastBet')

    const entryPrice = asset.price
    const resolveAt  = Date.now() + tfMs
    const gain       = Math.round(amount * PAYOUT)
    const dirLabel   = direction === 'up' ? '📈 SUBE' : '📉 BAJA'

    const timer = setTimeout(() => resolveBet(bet), tfMs)

    const bet: Bet = { sender, symbol: asset.symbol, direction, amount, entryPrice, resolveAt, chatJid: jid, sock, timer }
    activeBets.set(sender, bet)
    anotar()

    await safeSend(() => sock.sendMessage(jid, {
      text: [
        `╭─「 📊 INVERSIÓN ABIERTA 」`,
        `│`,
        `│ Activo     ${asset.emoji} \`${asset.symbol}\` (${asset.name})`,
        `│ Entrada    ¥${fmtPrice(entryPrice)}`,
        `│ Apuesta    ¥${amount.toLocaleString()}`,
        `│ Dirección  ${dirLabel}`,
        `│ Tiempo     \`${tfLabel}\``,
        `│ Si ganás   +¥${gain.toLocaleString()} (+80%)`,
        `│`,
        `╰─ Resultado en ${tfLabel}...`,
      ].join('\n'),
    }, { quoted: msg }))
  },
}

export default command

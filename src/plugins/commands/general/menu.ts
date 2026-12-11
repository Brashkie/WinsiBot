import type { Command } from '../../../types/index.js'
import { commandRegistry } from '../index.js'
import { config, CREDIT_LINE } from '@config'
import { findMediaRandom, safeSend } from '@lib/whatsapp/media_sender.js'
import { mediaCacheDe } from '@lib/whatsapp/mediaUploadCache.js'
import { sendReply } from '@lib/whatsapp/interactive.js'
import { generateWAMessageFromContent, prepareWAMessageMedia } from '@whiskeysockets/baileys'
import { CATEGORY_SYMBOLS } from './categorySymbols.js'
import { t, nombreCategoria, aliasesPara, IDIOMAS, type Idioma } from '@lib/util/i18n.js'
import { descripcion } from '@lib/util/i18nDescriptions.js'

// rpg y roleplay se listan completas siempre — son las categorías con más
// interacción diaria (economía, mascotas, clanes, escenas). El resto se
// resume por categoría a menos que se pida "menu todo".
const PRIORITY_CATEGORIES = ['rpg', 'roleplay']

/** Los alias que se muestran van primero los del idioma de quien pidió el menú. */
export function formatCmdLine(cmd: { name: string; aliases?: string[]; description: string }, prefix: string, lang: Idioma): string {
  const lista = aliasesPara(cmd, lang)
  const aliases = lista.length
    ? `  (${lista.slice(0, 2).map(a => `${prefix}${a}`).join(', ')})`
    : ''
  return `> *${prefix}${cmd.name}*${aliases} — ${descripcion(cmd, lang)}`
}

const HORA: Record<Idioma, string> = { es: 'es-PE', en: 'en-US', pt: 'pt-BR' }

const command: Command = {
  name: 'menu',
  aliases: ['help', 'ayuda'],
  description: 'Muestra todos los comandos disponibles',
  category: 'general',

  async execute({ sock, jid, msg, args, prefix, lang }) {
    // commandRegistry tiene una entrada por CADA alias además del nombre
    // real (así resuelve #s y #sticker al mismo comando) — iterar
    // .values() directo cuenta un comando con 3 alias como 4. Deduplicar
    // por objeto antes de contar, mismo patrón que category.ts/infobot.ts.
    const unique = [...new Map([...commandRegistry.values()].map(c => [c.name, c])).values()]

    const showAll = ['todo', 'all', 'full', 'tudo'].includes((args[0] ?? '').toLowerCase())

    const byCategory = new Map<string, typeof unique>()
    for (const cmd of unique) {
      const list = byCategory.get(cmd.category) ?? []
      list.push(cmd)
      byCategory.set(cmd.category, list)
    }

    const now = new Date().toLocaleTimeString(HORA[lang], {
      hour: '2-digit', minute: '2-digit',
    })

    let text = `╭═══《𖣐 *${config.botName}* 𖣐》═══⊷❍\n`
    text    += `‖  ${CREDIT_LINE}\n`
    text    += `‖  ${now}  ·  ${unique.length} ${t(lang, 'menu.comandos')}\n`
    text    += `╰═════════════════⊷\n`

    // ── Categorías prioritarias, listado completo ──────────────────────────────
    for (const cat of PRIORITY_CATEGORIES) {
      const cmds = byCategory.get(cat)
      if (!cmds?.length) continue
      byCategory.delete(cat)

      const symbol = CATEGORY_SYMBOLS[cat] ?? '·'
      text += `\n${symbol} *${nombreCategoria(cat, lang)}* — ${cmds.length} ${t(lang, 'menu.comandos')}\n`
      text += `${cmds.map(c => formatCmdLine(c, prefix, lang)).join('\n')}\n`
    }

    // ── Resto de categorías ──────────────────────────────────────────────────
    if (showAll) {
      for (const [cat, cmds] of byCategory) {
        const symbol = CATEGORY_SYMBOLS[cat] ?? '·'
        text += `\n${symbol} *${nombreCategoria(cat, lang)}* — ${cmds.length} ${t(lang, 'menu.comandos')}\n`
        text += `${cmds.map(c => formatCmdLine(c, prefix, lang)).join('\n')}\n`
      }
    } else {
      text += `\n◆ *${t(lang, 'menu.otras')}*\n`
      for (const [cat, cmds] of byCategory) {
        const symbol = CATEGORY_SYMBOLS[cat] ?? '·'
        text += `${symbol} *${nombreCategoria(cat, lang)}*  ·  ${cmds.length} cmds\n`
      }
      text += `\n> ${t(lang, 'menu.todo', { p: prefix })}`
    }

    text += `\n> ${t(lang, 'menu.categoria', { p: prefix })}`
    text += `\n> ${t(lang, 'menu.idioma', { p: prefix, ...IDIOMAS[lang] })}`

    // Intentar con media (video/gif/imagen) + newsletter context → "Ver canal"
    const media = await findMediaRandom('menu', sock)
    const genOpts = msg
      ? { userJid: sock.user?.id ?? '', quoted: msg }
      : { userJid: sock.user?.id ?? '' }

    if (media.buffer && (media.type === 'video' || media.type === 'image')) {
      try {
        const nlCtx = config.newsletterJid ? {
          isForwarded: true,
          forwardingScore: 1,
          forwardedNewsletterMessageInfo: {
            newsletterJid:   config.newsletterJid,
            newsletterName:  config.botName,
            serverMessageId: Math.floor(Math.random() * 900) + 100,
          },
        } : undefined
        const mediaKey  = media.type === 'video' ? 'video' : 'image'
        // Por ruta y con el caché del socket: el mismo menu*.mp4 —hasta 9,6
        // MB— no se vuelve a subir en cada #menu (ver mediaUploadCache.ts).
        const mediaCache = mediaCacheDe(sock)
        const prepared  = await prepareWAMessageMedia(
          { [mediaKey]: media.path ? { url: media.path } : media.buffer! } as any,
          { upload: sock.waUploadToServer, ...(mediaCache && { mediaCache }) },
        )
        const msgKey    = media.type === 'video' ? 'videoMessage' : 'imageMessage'
        const waMsg     = generateWAMessageFromContent(jid, {
          [msgKey]: {
            ...(prepared as any)[msgKey],
            caption:     text,
            contextInfo: nlCtx,
          },
        } as any, genOpts)
        await safeSend(() => sock.relayMessage(jid, waMsg.message!, { messageId: waMsg.key.id! }))
        return
      } catch {
        // Si falla la preparación de media, caer al texto
      }
    }

    // Sin canal/media configurados, o fallo de preparación: texto vía sendReply
    await sendReply(sock, jid, text, msg)
  },
}

export default command

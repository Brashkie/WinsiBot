import type { Command } from '../../../types/index.js'
import { getGroupConfig, getUserData, chargeEmbers } from '@core/events.js'
import { searchRule34, isImagePost, Rule34AuthError } from '@lib/media/rule34.js'

const EMBER_COST = 1

const command: Command = {
  name:        'rule34',
  aliases:     ['r34'],
  description: 'Busca una imagen en Rule34 — requiere nsfw activado',
  category:    'nsfw' as any,
  cooldown:    10,
  groupOnly:   true,

  async execute({ sock, jid, msg, args, prefix, sender }) {
    const config = getGroupConfig(jid)
    if (!config.nsfw) {
      await sock.sendMessage(jid, {
        text: `✗ Los comandos NSFW están desactivados en este grupo.\n\nPide a un admin que active:\n> ${prefix}on nsfw`,
      }, { quoted: msg })
      return
    }

    if (!chargeEmbers(sender, EMBER_COST)) {
      await sock.sendMessage(jid, {
        text: `✗ Te faltan BrasEmbers — necesitás *${EMBER_COST}* y tenés *${getUserData(sender).embers}*.\n§ Conseguí más con ${prefix}ascuas, o una chance random en ${prefix}daily/${prefix}work/${prefix}crime/${prefix}mine.`,
      }, { quoted: msg })
      return
    }

    const query = args.join(' ').trim()
    if (!query) {
      await sock.sendMessage(jid, {
        text: `✗ Especifica una búsqueda.\nEjemplo: ${prefix}rule34 hinata`,
      }, { quoted: msg })
      return
    }

    let posts: Awaited<ReturnType<typeof searchRule34>>
    try {
      posts = await searchRule34(query)
    } catch (err) {
      if (err instanceof Rule34AuthError) {
        await sock.sendMessage(jid, {
          text: `✗ Rule34 no está configurado (falta API key) — avisale al owner del bot.`,
        }, { quoted: msg })
        return
      }
      posts = []
    }

    const images = posts.filter(isImagePost)

    if (!images.length) {
      await sock.sendMessage(jid, {
        text: `✗ No se encontraron imágenes para "${query}".`,
      }, { quoted: msg })
      return
    }

    const post = images[Math.floor(Math.random() * images.length)]!

    await sock.sendMessage(jid, {
      image:   { url: post.file_url },
      caption: `🔞 *${query}*\n§ ${images.length} resultados`,
    }, { quoted: msg })
  },
}

export default command

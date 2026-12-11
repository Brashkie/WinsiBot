import type { Command } from '../../../types/index.js'
import { vision } from '@lib/api/nativeBridge.js'

import { sleep } from '@lib/util/utils.js'
import { imagenDelMensaje } from '@lib/whatsapp/messages.js'

const command: Command = {
  name: 'anime',
  // `upscale` porque es lo que hace y como se lo llama en el CHANGELOG: quien
  // lo escribía recibía "el comando no existe".
  aliases: ['anime4k', 'upscale'],
  description: 'Mejora la resolución de una imagen con Anime4K (x2 o x4) — no cambia el estilo, usa #toanime para eso',
  category: 'media',
  cooldown: 30,

  async execute({ sock, jid, msg, args }) {
    const scale = args[0] === '4' ? 4 : 2

    const imageBuffer = await imagenDelMensaje(msg)
    if (!imageBuffer) {
      await sock.sendMessage(jid, {
        text: [
          `✗ Responde a una imagen con #anime`,
          ``,
          `  Uso: #anime [escala]`,
          `  Ejemplo: #anime 2  o  #anime 4`,
        ].join('\n'),
      }, { quoted: msg })
      return
    }

    const sent = await sock.sendMessage(jid, {
      text: '◈ Iniciando Anime4K...',
    }, { quoted: msg })
    const key = sent?.key

    const frames = [
      `◈◈ Cargando modelo x${scale}...`,
      '◈◈◈ Procesando imagen...',
      '◈◈ Aplicando upscale...',
      '◈ Finalizando...',
    ]

    const imageB64 = imageBuffer.toString('base64')

    const [result] = await Promise.all([
      vision.upscale(imageB64, scale)
        .catch(() => null),
      (async () => {
        for (const frame of frames) {
          await sleep(1_000)
          await sock.sendMessage(jid, { text: frame, edit: key } as any)
        }
      })(),
    ])

    if (!result?.success || !result.image) {
      await sock.sendMessage(jid, {
        text: `✗ Error: ${result?.error ?? result?.error ?? 'Error desconocido'}`,
        edit: key,
      } as any)
      return
    }

    await sock.sendMessage(jid, { text: '✔ Listo', edit: key } as any)
    await sleep(200)

    const orig = result.original
    const res  = result.result

    const caption = [
      `◆ Anime4K x${scale}`,
      orig && res
        ? `§ ${orig.w}x${orig.h} → ${res.w}x${res.h}`
        : '',
    ].filter(Boolean).join('\n')

    await sock.sendMessage(jid, {
      image:   Buffer.from(result.image, 'base64'),
      caption,
    }, { quoted: msg })
  },
}

export default command
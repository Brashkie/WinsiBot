import type { Command } from '../../../types/index.js'
import { web } from '@lib/util/web.js'
import { resolveTarget, fmt } from './_resolve.js'

const BASE  = 'https://raw.githubusercontent.com/Brashkie/module/main/download/anime/vid/role/punch'
const TOTAL = 44

const command: Command = {
  name: 'punch',
  aliases: ['golpear', 'puñetazo', 'puñete'],
  description: 'Golpea a alguien',
  category: 'roleplay',
  cooldown: 5,

  async execute({ sock, jid, msg, sender, pushName }) {
    const target = await resolveTarget(sock, jid, msg, sender)
    const me     = fmt(pushName, sender)
    const isSelf = target.jid === sender

    const caption = isSelf
      ? `${me} se golpeó a sí mismo`
      : `${me} le dio un puñetazo a ${target.display}`

    const n   = String(Math.floor(Math.random() * TOTAL) + 1).padStart(6, '0')
    const url = `${BASE}/${n}.mp4`
    const res = await web.get<ArrayBuffer>(url, { responseType: 'arraybuffer', timeout: 15_000 })

    await sock.sendMessage(jid, {
      video:       Buffer.from(res.data),
      caption,
      gifPlayback: true,
      mentions:    isSelf ? [sender] : [sender, target.jid],
    }, { quoted: msg })
  },
}

export default command

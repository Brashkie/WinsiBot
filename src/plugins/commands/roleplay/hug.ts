import type { Command } from '../../../types/index.js'
import { web } from '@lib/util/web.js'
import { resolveTarget, fmt } from './_resolve.js'

const VIDEOS = [
  'https://telegra.ph/file/b6814c2bd8fead1051cee.mp4',
  'https://telegra.ph/file/bbc8ac2b7c0827769d5c7.mp4',
  'https://telegra.ph/file/c9f2c65d2ba87d6f87962.mp4',
  'https://telegra.ph/file/a4f579ce162b62106f933.mp4',
  'https://telegra.ph/file/7db4a7604a2a5b8ce1019.mp4',
  'https://telegra.ph/file/d111a3b3d9accc6073202.mp4',
  'https://telegra.ph/file/ece314cdf9e7bad5f9863.mp4',
  'https://telegra.ph/file/47c80d1ef67c176f400d6.mp4',
]

const command: Command = {
  name: 'hug',
  aliases: ['abrazar', 'abrazo', 'hug1'],
  description: 'Abraza a alguien',
  category: 'roleplay',
  cooldown: 5,

  async execute({ sock, jid, msg, sender, pushName }) {
    const target  = await resolveTarget(sock, jid, msg, sender)
    const me      = fmt(pushName, sender)
    const isSelf  = target.jid === sender

    const caption = isSelf
      ? `${me} se abrazó a sí mismo`
      : `${me} abrazó a ${target.display}`

    const url    = VIDEOS[Math.floor(Math.random() * VIDEOS.length)]!
    const res    = await web.get<ArrayBuffer>(url, { responseType: 'arraybuffer', timeout: 15_000 })
    const buffer = Buffer.from(res.data)

    await sock.sendMessage(jid, {
      video:       buffer,
      caption,
      gifPlayback: true,
      mentions:    isSelf ? [sender] : [sender, target.jid],
    }, { quoted: msg })
  },
}

export default command

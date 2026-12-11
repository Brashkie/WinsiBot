import type { Command } from '../../../types/index.js'
import { saludDe } from '@lib/games/health.js'
import { getUserData, expForLevel } from '@core/events.js'

const bar = (cur: number, max: number, len = 8) => {
  const filled = Math.min(len, Math.floor((cur / max) * len))
  const pct    = Math.min(100, Math.floor((cur / max) * 100))
  return `${'▓'.repeat(filled)}${'░'.repeat(len - filled)} ${pct}%`
}

const command: Command = {
  name: 'xp',
  aliases: ['exp', 'experiencia', 'nivel'],
  description: 'Ver estadisticas RPG',
  category: 'rpg',
  cooldown: 5,

  async execute({ sock, jid, msg, sender, pushName }) {
    const target  = (msg.message?.extendedTextMessage?.contextInfo?.mentionedJid ?? [])[0] ?? sender
    const user    = getUserData(target, pushName)
    const need    = expForLevel(user.level)
    const topDragon = [...user.dragons].sort((a, b) => b.level - a.level)[0]
    const petLine = topDragon
      ? `${user.dragons.length} · Nv.${topDragon.level} "${topDragon.name}"`
      : 'sin dragones'

    await sock.sendMessage(jid, {
      text: `*${user.name || pushName}*  Nv.${user.level}  _${user.profile.role}_

> XP     ${user.exp}/${need}  ${bar(user.exp, need)}
> Coins  ¥${user.money}   Banco ¥${user.bank}
> Diam.  ${user.diamonds}   Salud ${saludDe(user)}/100

> ⚔  ${user.items.sword}   🧪 ${user.items.pc}   ✨ ${user.items.sp}   🏆 ${user.items.legendary}
> 🐉 ${petLine}${user.premium ? '\n> ★ _Premium_' : ''}`,
      mentions: [target],
    }, { quoted: msg })
  },
}

export default command

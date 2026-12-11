// El ffmpeg para los tests que lo usan: el de bin/ (lo baja el postinstall con
// scripts/fetch_ffmpeg.js) o el del PATH. Sin ninguno, esos tests se saltean.
import { execFileSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { join } from 'node:path'

export function buscarFfmpeg() {
  const propio = join(process.cwd(), 'bin', process.platform === 'win32' ? 'ffmpeg.exe' : 'ffmpeg')
  if (existsSync(propio)) return propio
  try {
    execFileSync('ffmpeg', ['-version'], { stdio: 'ignore' })
    return 'ffmpeg'
  } catch {
    return null
  }
}

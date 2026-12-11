#!/usr/bin/env node
// Baja ffmpeg a bin/, donde el bot lo busca primero (src/lib/media/ffmpeg.ts).
//
// Hasta la 9.5 lo traía `ffmpeg-static` (opcional en npm): 82 MB en
// node_modules, cuatro dependencias suyas para bajarlo (http-basic,
// https-proxy-agent, progress, env-paths) y ninguna verificación del binario.
// Este script baja el MISMO ejecutable —la release b6.1.1 de
// github.com/eugeneware/ffmpeg-static— y lo verifica contra las sumas que
// GitHub publica de cada archivo, fijadas acá: las del .gz y las del
// ejecutable ya descomprimido. Un binario con otra suma no se usa ni queda en
// disco.
//
//     npm run ffmpeg:fetch            si no está en bin/
//     npm run ffmpeg:fetch -- --siempre
//
// Corre en el postinstall, como antes ffmpeg-static, pero si falla no corta
// `npm install`: sin ffmpeg el bot arranca igual, y solo fallan las notas de
// voz, los efectos de audio y los videos que se convierten.
//
// En Termux no hay ejecutable que sirva —los de Linux piden glibc y Android
// usa Bionic—: ahí es `pkg install ffmpeg`, que lo pone en el PATH, y el bot
// lo encuentra solo.

import { createHash } from 'node:crypto'
import { chmodSync, existsSync, mkdirSync, renameSync, unlinkSync, writeFileSync } from 'node:fs'
import { arch, platform } from 'node:os'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { gunzipSync } from 'node:zlib'
import { bajar } from './prebuilt.js'

const VERSION = 'b6.1.1'
const BASE = `https://github.com/eugeneware/ffmpeg-static/releases/download/${VERSION}`
const DEST = join(process.cwd(), 'bin')

// SHA-256 de cada archivo de la release, como los da la API de GitHub
// (`digest` de cada asset): [el .gz, el ejecutable].
const SUMAS = {
  'win32-x64': [
    '8883a3dffbd0a16cf4ef95206ea05283f78908dbfb118f73c83f4951dcc06d77',
    '04e1307997530f9cf2fe35cba2ca7e8875ca91da02f89d6c7243df819c94ad00',
  ],
  'linux-x64': [
    'bfe8a8fc511530457b528c48d77b5737527b504a3797a9bc4866aeca69c2dffa',
    'e7e7fb30477f717e6f55f9180a70386c62677ef8a4d4d1a5d948f4098aa3eb99',
  ],
  'linux-arm64': [
    '754a678672298bc68156adff58aa7385a592c2b30b1d0ae8750c45c915c4bac0',
    '6bb182d0d75d23028db82e9e4f723ca69b853d055698486e6984ddb2c06fb8ce',
  ],
  'linux-arm': [
    '64b115a12f0ab77c277e3c418aae8b40ef881e75e746a0e2d066a206b9bc5172',
    '0afba4a11110e6e402053e0fc14c33a7eb207d7a588688ae87dba471a0f06c71',
  ],
  'linux-ia32': [
    '169b27c078a8ecedb814cac67afccf15a9868d63e9d74ef86088adefaa500d00',
    'c6472eb993612db72ca50893a34137ba11173e60a1a4c028d4660a3f755d2490',
  ],
  'darwin-x64': [
    '929b375c1182d956c51f7ac25e0b2b0411fb01f6f407aa15c9758efeb4242106',
    'ebdddc936f61e14049a2d4b549a412b8a40deeff6540e58a9f2a2da9e6b18894',
  ],
  'darwin-arm64': [
    '8923876afa8db5585022d7860ec7e589af192f441c56793971276d450ed3bbfa',
    'a90e3db6a3fd35f6074b013f948b1aa45b31c6375489d39e572bea3f18336584',
  ],
}

/** La plataforma de la release para esta máquina, o null si no hay (Termux, otras). */
export function plataforma(p = platform(), a = arch(), prefijo = process.env.PREFIX) {
  if (p === 'android' || prefijo?.includes('com.termux')) return null
  const clave = `${p}-${a}`
  return clave in SUMAS ? clave : null
}

const sha256 = (b) => createHash('sha256').update(b).digest('hex')

/** Los bytes del ejecutable si las dos sumas coinciden; si no, lanza. */
export function verificar(clave, gz) {
  const [sumaGz, sumaExe] = SUMAS[clave]
  const real = sha256(gz)
  if (real !== sumaGz) throw new Error(`checksum del .gz no coincide (esperaba ${sumaGz.slice(0, 16)}…, obtuve ${real.slice(0, 16)}…)`)
  const exe = gunzipSync(gz)
  const realExe = sha256(exe)
  if (realExe !== sumaExe) throw new Error(`checksum del ejecutable no coincide (${realExe.slice(0, 16)}…)`)
  return exe
}

async function main() {
  const enPostinstall = process.argv.includes('--postinstall')
  const exe = platform() === 'win32' ? 'ffmpeg.exe' : 'ffmpeg'
  const destino = join(DEST, exe)
  if (existsSync(destino) && !process.argv.includes('--siempre')) {
    if (!enPostinstall) console.log(`  ffmpeg: ya está en bin/${exe} (para bajarlo otra vez, --siempre)`)
    return
  }
  const clave = plataforma()
  if (!clave) {
    console.log(
      platform() === 'android' || process.env.PREFIX?.includes('com.termux')
        ? '  ffmpeg: en Termux se instala con `pkg install ffmpeg`'
        : `  ffmpeg: no hay ejecutable publicado para ${platform()}/${arch()}; instálalo con tu gestor de paquetes`,
    )
    return
  }

  const bin = verificar(clave, await bajar(`${BASE}/ffmpeg-${clave}.gz`))
  mkdirSync(DEST, { recursive: true })
  const tmp = `${destino}.tmp`
  writeFileSync(tmp, bin)
  if (platform() !== 'win32') chmodSync(tmp, 0o755)
  try {
    renameSync(tmp, destino)
  } catch (e) {
    try { unlinkSync(tmp) } catch {}
    throw new Error(`no se pudo instalar en bin/ (${e.message}); si el bot está convirtiendo algo, páralo y vuelve a intentar`)
  }
  console.log(`  ✓ ffmpeg ${VERSION} en bin/${exe} (${(bin.length / 1024 / 1024).toFixed(1)} MB, SHA-256 verificado)`)
}

// Solo si se lo ejecuta; importado desde el test, no baja nada.
if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) {
  main().catch((e) => {
    console.error(`  ✗ ffmpeg: ${e.message}`)
    // En el postinstall no corta `npm install`: sin ffmpeg el bot arranca igual.
    if (!process.argv.includes('--postinstall')) process.exitCode = 1
    else console.error('    Se puede reintentar con `npm run ffmpeg:fetch`.')
  })
}

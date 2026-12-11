<div align="center">

<img src="https://capsule-render.vercel.app/api?type=waving&color=0:6C63FF,100:00C9FF&height=180&section=header&text=WinsiBot&fontSize=62&fontColor=ffffff&fontAlignY=38&desc=v9.6.0%20%E2%80%94%20Enterprise%20WhatsApp%20Bot&descAlignY=58&descSize=18" width="100%"/>

<br/>

[![Node](https://img.shields.io/badge/Node.js-20%2B-339933?style=for-the-badge&logo=node.js&logoColor=white)](https://nodejs.org)
[![TypeScript](https://img.shields.io/badge/TypeScript-5.x-3178C6?style=for-the-badge&logo=typescript&logoColor=white)](https://www.typescriptlang.org)
[![Rust](https://img.shields.io/badge/Rust-1.75%2B-CE422B?style=for-the-badge&logo=rust&logoColor=white)](https://rust-lang.org)

[![License](https://img.shields.io/badge/License-GPL--3.0-blue?style=flat-square)](LICENSE)
[![Version](https://img.shields.io/badge/Version-9.5.0-6C63FF?style=flat-square)](CHANGELOG.md)
[![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20Linux%20%7C%20macOS%20%7C%20Android-lightgrey?style=flat-square)](https://github.com/Brashkie/WinsiBot)
[![PRs Welcome](https://img.shields.io/badge/PRs-welcome-brightgreen?style=flat-square)](https://github.com/Brashkie/WinsiBot/pulls)

<br/>

> Bot de WhatsApp de alto rendimiento con arquitectura multi-lenguaje de tres capas.<br/>
> Sin límite artificial de grupos, pensado para miles de mensajes por hora y múltiples instancias.<br/>
> v9.6.0 — **Menos de terceros.** Siete dependencias ajenas —axios, htmlparser2, css-select, hono, `@hono/node-server`, cbor-x y ffmpeg-static— salieron, y con ellas 33 paquetes: `node_modules` pasa de 1,7 a 1,3 GB. Lo que hacían lo hacen archivos propios, y cada pedido a una API usa la mitad de CPU. ffmpeg se baja verificado con SHA-256.<br/>
> v9.4.0 — **Los números de la gente, protegidos, y sin sharp.** Lo que el bot envía y lo que escribe en el log muestran los números de WhatsApp tapados (`51••••••740`), con la regla demostrada en Ada/SPARK, y la base de la IA guarda a cada uno con un seudónimo. Los stickers —también animados—, las tarjetas y `#toimg` los hace la Session API con libwebp, resvg y Zig: 30 MB menos en disco, 35 MB menos de RAM y nada que compilar en Termux.<br/>

<br/>

**[🇺🇸 English version →](README.en.md)** &nbsp;·&nbsp; **[📖 Comandos →](docs/commands.md)** &nbsp;·&nbsp; **[💰 Guía de economía →](docs/economy.md)** &nbsp;·&nbsp; **[📜 Historial de versiones →](CHANGELOG.md)** &nbsp;·&nbsp; **[🐛 Reportar bug](https://github.com/Brashkie/WinsiBot/issues)**

</div>

---

## Tabla de contenidos

<details>
<summary>Expandir</summary>

- [¿Qué es WinsiBot?](#qué-es-winsibot)
- [Stack técnico](#stack-técnico)
- [Características](#características)
- [Arquitectura](#arquitectura)
- [Requisitos](#requisitos)
- [Instalación](#instalación)
- [Configuración](#configuración)
- [Ejecutar el bot](#ejecutar-el-bot)
- [Comandos](#comandos)
- [CLI de mantenimiento](#cli-de-mantenimiento)
- [API Webhook](#api-webhook)
- [Monitoreo](#monitoreo)
- [Referencia Session API](#referencia-session-api)
- [Estructura del proyecto](#estructura-del-proyecto)
- [Solución de problemas](#solución-de-problemas)
- [Preguntas frecuentes](#preguntas-frecuentes)
- [Seguridad](#seguridad)
- [Licencia](#licencia)

</details>

---

## ¿Qué es WinsiBot?

**WinsiBot** es un bot de WhatsApp empresarial construido sobre [Baileys](https://github.com/WhiskeySockets/Baileys) con una arquitectura de tres capas especializadas que cooperan en tiempo real:

| Capa | Tecnología | Responsabilidad |
|------|-----------|----------------|
| 🟦 **Core** | TypeScript / Node.js | Protocolo WhatsApp, dispatcher de comandos, RPG, economía, panel web. Las firmas de los mensajes de grupo se verifican con el Ed25519 nativo de OpenSSL, 72 veces más rápido que la criptografía en JavaScript puro que traía Baileys |
| ⚙️ **Session + IA** | Rust / Axum | Creds atómicas y snapshots, tracker Bad MAC, rate limiter, antiban, clasificación de intenciones, personalidad y humor, reputación, perfiles de estilo, Ollama y APIs cloud, imágenes |
| 🛡 **Antirrobo y economía** | Ada/SPARK | La decisión del antirrobo de grupos, cada cambio de saldo de la economía —todo o nada, sin negativos, y en `#pay` y el banco el total de monedas se conserva siempre—, el lector de montos, el turno de cada envío del antiban el nombre de cada sesión —que termina siendo una carpeta del disco— y los números de WhatsApp de la gente —lo que el bot envía y lo que escribe en el log los muestra tapados, `51••••••740`, y la base de la IA guarda a cada uno con un seudónimo SipHash-2-4—, y el sello de los respaldos de la sesión de WhatsApp (ChaCha20-Poly1305 de SPARKNaCl), con sus garantías demostradas por GNATprove para toda entrada, enlazados dentro de la Session API |
| 🧮 **Kernels nativos** | C + Zig | Anime4K y el códec JPEG, compilados con Zig dentro del binario de la Session API. Se usa el que gana midiendo, y en x86-64 la copia para AVX2 si la CPU la tiene. |

### Novedades en v9.6.0

**Menos de terceros: 33 paquetes menos.** axios, htmlparser2, css-select, hono, `@hono/node-server`, cbor-x y ffmpeg-static salieron del bot, con lo que cada uno arrastraba. Lo que hacían lo hacen ahora archivos propios, sin dependencias: el cliente web (`src/lib/util/web.ts`), el lector de HTML (`src/lib/util/html.ts`), el enrutador del panel (`src/dashboard/http.ts`) y el CBOR de la sesión (`src/lib/storage/cbor.ts`), que lee las sesiones que ya existen tal cual. ffmpeg lo baja ahora el propio `npm install` a `bin/`, el mismo binario que traía ffmpeg-static pero **verificado con SHA-256**, cosa que ffmpeg-static no hacía.

| Medido | Antes | Ahora |
|------|------|------|
| `node_modules` | 1,7 GB, 251 carpetas | 1,3 GB, 223 carpetas |
| Un pedido a una API (tiempo / CPU) | ~390 / ~475 µs | ~200 / ~225 µs |
| Cargar el CBOR de la sesión al arrancar | ~17 ms y 1,5 MB | nada |
| Crates de la Session API | 197 | 25 |
| Binario de la Session API | 37 MB | 5,8 MB |
| RAM de la Session API | 20 MB | 9 MB |
| `#removebg` | 1,05 s y 1.490 MB | 0,7 s y 660 MB |
| `#toanime` | 1,27 s y 950 MB | 0,55 s y 490 MB |

**La Session API, casi toda propia: 197 → 25 crates, y de 37 a 5,8 MB.** Los modelos de imagen (`#removebg`, `#toanime`) los corre un motor de redes propio en vez de ONNX Runtime: más rápido, con menos de la mitad de RAM y de CPU, y sin quedar cargado entre un uso y otro. El servidor HTTP es propio y ya no usa axum ni tokio: cada conexión es un hilo. Las tarjetas (#qc, #texto, #perfil, el mapa) las dibuja un renderizador propio: el perfil pasa de 950 a **9 ms**, y se ven igual. PNG, JPEG, GIF y zlib también son propios, con los caminos calientes en Zig y C. Y ahora hay binario para **Mac Intel**.

**El código, ordenado por tema.** `src/lib` (110 archivos sueltos) y la Session API (59) están en carpetas, y los tests del bot, en `tests/`.

Los registros, las fechas, base64, el `.env` y las reglas de moderación ya no usan tracing, chrono, base64, dotenvy ni regex. Y ya no sale a internet por su cuenta con reqwest (43 crates): habla con la IA local con un cliente HTTP propio, y lo que va a internet —la IA en la nube, Bing, las alertas— lo pide el bot. El estado de los módulos (recordatorios, subastas, raid, cumpleaños…) deja de ser una docena de JSON sueltos y pasa a un solo log de strenor, `data/state.aof`. Y la IA local pasa a **Cosxamix 0.15.0**.

**Para actualizar:** `git pull`, `npm install` (baja la Session API 5.21.0 y Cosxamix 0.15.0) y `npm run build`. Si ya tenías `bin/ffmpeg`, se usa ese; si no, `npm install` lo baja. El detalle, en el [CHANGELOG](CHANGELOG.md).

### Novedades en v9.5.0

**La sesión de WhatsApp, sellada.** Con los archivos de `auth/` se *es* el bot: quien los copiaba —un respaldo, una carpeta compartida, el almacenamiento de Termux— entraba a WhatsApp como él, sin QR. Ahora cada archivo se guarda cifrado y autenticado con **ChaCha20-Poly1305**, y los respaldos de la Session API los sella **SPARKNaCl, en Ada/SPARK** (493 checks demostrados). La clave vive en `vault.key`; en Windows la protege **DPAPI**, así que solo la abre tu usuario en tu PC. Lo que estaba en claro se sella solo, una vez, al arrancar: 302 archivos en 372 ms. **Si `vault.key` se pierde, hay que escanear el QR otra vez**; por eso, si falta la clave o es otra, el bot no arranca la sesión y no toca nada, en vez de pedir QR o borrar archivos.

**`#imagine` y `#gpt`, sin API.** `#imagine` crea la imagen **en esta máquina**: SD-Turbo en la CPU, dentro de Cosxamix, ~17 s a 512×512 y sin clave de pago. El prompt se pasa a inglés con el Qwen local, no con Google. `#gpt` contesta con ese mismo Qwen. OpenAI queda como respaldo, si hay clave. El modelo de imágenes (~2,6 GB) se baja con `npm run modelo:imagen`; cada imagen lleva "Powered by Stability AI", como pide su licencia.

**Fotos sin volver a subirse.** `WinsiBot.png` (1,8 MB) se subía entera a WhatsApp en cada bienvenida y en `#ping`, y un video del menú —hasta 9,6 MB— en cada `#menu`. Ahora la subida se reusa durante una hora, y la miniatura de cada archivo se calcula una sola vez. La miniatura de un personaje de `#rw` baja de ~1,9 a ~1,2 ms.

| Medido | Antes | Ahora |
|------|------|------|
| `#imagine` sin clave de OpenAI | no funcionaba | ~17 s, en la PC |
| Decodificar la imagen (VAE → TAESD) | 27 s | 3 s |
| Miniatura de `WinsiBot.png`, desde el segundo envío | 15,6 ms | 0 (en caché) |
| Achicar un personaje de 230×345 a 32 px | 0,70 ms | 0,18 ms |

**Para actualizar:** `git pull`, `npm install` (baja la Session API 5.20.0 y Cosxamix 0.10.0) y `npm run build`. Para `#imagine` sin API, además, `npm run modelo:imagen`. El detalle, en el [CHANGELOG](CHANGELOG.md).

### Novedades en v9.4.0

**Los números de WhatsApp de la gente, protegidos en tiempo real.** WhatsApp esconde los números en los grupos con LID, y el bot sabe a quién corresponde cada uno: si lo escribía —un comando que lo muestra, la IA que lo repite— rompía esa privacidad. Ahora todo lo que sale del bot pasa por un filtro: un número que es de alguien sale tapado, `51924360740` → `51••••••740`. En el privado con el owner se ve entero, porque lo necesita para moderar. Quién encuentra y tapa los números es **Ada/SPARK**, y GNATprove demuestra que lo tapado deja ver solo los dos primeros y los tres últimos dígitos (420 checks en total). El log tapa igual los números (`LOG_NUMEROS=completo` los muestra, para depurar). La base de la IA ya no guarda números: cada persona es un **seudónimo SipHash-2-4** con una clave propia (`privacy.key`), y lo viejo se migró una vez al arrancar. La auditoría también los tapa y se borra a los 90 días.

**Sin sharp.** Los stickers —también los de GIF y WebP animado—, las tarjetas de `#qc`, `#texto`, `#perfil` y el mapa, `#toimg` y el QR ya no pasan por sharp (libvips, un addon `.node`): los hace la Session API, con libwebp en C, resvg y el redimensionado de Zig. Las tarjetas se ven iguales.

| Medido | Con sharp | Ahora |
|------|------|------|
| Sticker desde un PNG / un JPEG de 1536x1024 | 43,8 / 56,8 ms | 28,1 / 21,3 ms |
| Sticker animado (GIF de 20 cuadros) | 421 ms | 334 ms |
| Disco (`node_modules`) | +30 MB | — |
| RAM del bot, desde el primer sticker | +35 MB | — |

En Termux ya no hay nada que compilar desde fuente. `.npmrc` evita que npm instale sharp porque Baileys lo pide; las miniaturas de las fotos y la foto de perfil (`#setpp`) las prepara la Session API.

**Más.** Un detector de plataforma (SIMD, núcleos grandes y chicos, RAM, Termux), y el trabajo de las imágenes repartido en tandas para que los núcleos rápidos no esperen a los lentos. **Arreglos:** las fotos de más de ~1,5 MB fallaban en `#upscale`, `#removebg`, `#toanime` y LEGO; y el bot se reconectaba cada 11 minutos en grupos tranquilos, porque confundía el silencio con una conexión colgada. **Limpieza:** 1,5 GB menos en `data/`. El detalle, en el [CHANGELOG](CHANGELOG.md).

**Para actualizar:** `git pull`, `npm install` (saca sharp solo) y `npm run build`.

### Novedades en v9.3.5

**Seguridad, demostrada.** El nombre de una sesión llega por HTTP y termina siendo una carpeta del disco. Antes se aceptaba cualquier letra Unicode y nombres que Windows reserva (`con`, `nul`, `com1`). Ahora lo decide Ada/SPARK, y GNATprove demuestra que acepta exactamente de 1 a 64 caracteres de `a-z`, `A-Z`, `0-9`, `-` y `_` que no sean reservados. La copia en Rust da lo mismo en las 16,7 millones de cadenas de hasta 3 bytes. Además, la API key se compara siempre en el mismo tiempo, sin importar el largo de lo que llega.

**El JPEG de `#anime`, más rápido**, siempre igual byte a byte:

| 3072x2048, un núcleo | x86 (AVX2) | ARM64 |
|------|------|------|
| Huffman (C), con una máscara SIMD de los coeficientes que no son cero | 14,2 → 7,9 ms | ~10,5 → 6,0 ms |
| Color y DCT (Zig), con carga, submuestreo, trasposición y zigzag vectoriales | 20,4 → 14,6 ms | 26,2 → 17,0 ms |
| Redimensionado, la pasada vertical de a 4 píxeles | 60,7 → 54,3 ms | sin cambio |

**La IA** ya no copia los comandos del grupo como si fueran su respuesta (contestó "#hepein bot mode toxico"), y el log deja un aviso cuando no contestó ningún modelo y salió una plantilla. **`#upscale`** ahora también llama a `#anime`. El detalle, en el [CHANGELOG](CHANGELOG.md).

### Novedades en v9.3.4

**`npm install` vuelve a funcionar en Termux.** El npm nuevo de Termux solo acepta paquetes del registro oficial: rechaza los que vienen de un repositorio git (`EALLOWGIT`) y los que se bajan por URL (`EALLOWREMOTE`). Baileys traía `libsignal` desde git, así que la instalación se cortaba ahí. Ahora el bot usa `libsignal` 6.0.0 del registro, del mismo repositorio: **el mismo código byte a byte**, probado con una conversación cifrada completa y con las sesiones ya guardadas. Son 5 paquetes menos. Y el README explica cómo [actualizar](#actualizar) un clon que ya tenés: `git clone` no cambia solo cuando sale una versión nueva.

**Para actualizar en Termux:** `git pull`, `rm -rf node_modules` y `npm install`.

### Novedades en v9.3.3

**`#upscale` un 20 % más rápido en ARM.** En ARM —Termux, Linux ARM— las dos pasadas de Anime4K son el 80 % del comando, así que se midió cada alternativa en el runner ARM64 de CI, siempre con el mismo resultado bit a bit:

| Pasada (3072x2048, un núcleo / cuatro) | ARM64 |
|------|------|
| De a 16 píxeles (la de x86) | 482 / 134 ms |
| De a 8 | 431 / 120 ms |
| De a 4 | 660 ms |
| Kernel en C con intrínsecas NEON, de a 8 | 377–395 / 104–107 ms |
| **De a 8 sumando los vecinos como enteros** | **385 / 108 ms** |

Quedó la última: **−20 %** frente a la 9.3.2. El kernel en C empató dentro del ruido y no justificaba un segundo kernel que mantener, así que salió. En x86 sigue de a 16, que ahí es la más rápida. CI vuelve a medir las dos en ARM en cada push. El detalle, en el [CHANGELOG](CHANGELOG.md).

### Novedades en v9.3.2

Un arreglo chico: sin sesión todavía —antes del primer QR o después de `npm run manage:reset-qr`, que borra `auth/`— el arranque lo dice como algo normal ("se va a pedir el QR") y no como una advertencia. Para reiniciar el bot, `npm run start`: `manage:reset-qr` es solo para vincular el número otra vez. Lo demás, en la 9.3.1:

### Novedades en v9.3.1

**Lo que apareció al usar la 9.3.0 en grupos de verdad.** El detalle completo está en el [CHANGELOG](CHANGELOG.md).

| Área | Cambio |
|------|--------|
| **Antiban** | Un número que el antiban no conocía entra en calentamiento: 40 mensajes el primer día, y sube durante una semana. Antes el bot se quedaba mudo sin explicación; ahora **le avisa al dueño por privado**, el log dice a qué hora vuelve a enviar, y `#antiban` muestra cuánto salió. Si el número ya tiene uso, **`#antiban madurar`** lo termina. Lo que el antiban frena ya no queda en el outbox para reenviarse horas después |
| **Dueño** | En grupos con @lid el dueño salía como "Owner ✗ No": ahora su teléfono se toma de la lista de participantes. Y quien escribe desde el número del propio bot también es dueño |
| **La IA** | Ya no le contesta a otro bot que la nombra al pasar ("El comando *hepein* no existe"): el nombre tiene que estar como palabra suelta. El modo tóxico contesta en vez de copiar "búscalo tú", no salen respuestas vacías como ". 😄", y `#hepein toxico` o `#hepein modo toxico` funcionan sin el `bot` del medio |
| **Menciones** | En grupos con @lid, lo que el bot repite —la razón de un `#afk`, por ejemplo— mostraba "@160305996898368": ahora muestra el nombre |
| **Descargas** | `npm run ytdlp:fetch` baja yt-dlp a `bin/`, verificado. Si falta, `#play` lo dice en vez de quedarse callado |
| **Log** | "Bad MAC" solo cuando falla el descifrado de verdad, con su motivo: la sincronización con el teléfono del bot ya no llena la consola, ni los avisos de grupo cuentan para la limpieza de claves |

**Para actualizar:** `git pull`, `npm install` y `npm run build`, con el bot parado (ver [Actualizar](#actualizar)). Para las descargas, `npm run ytdlp:fetch` (en Termux, `pkg install yt-dlp`).

### Novedades en v9.3.0

**Más seguro, más demostrado y más liviano.** Toda la economía pasa por Ada/SPARK, las firmas de grupo se verifican 72 veces más rápido, `#removebg` y `#toanime` son un tercio más rápidos, y `#play` ya no puede ejecutar comandos en la máquina. El detalle completo está en el [CHANGELOG](CHANGELOG.md).

---

## Stack técnico

<div align="center">

| Área | Tecnología | Propósito |
|------|-----------|-----------|
| Runtime | Node.js 20 LTS | Loop de eventos WhatsApp |
| Lenguaje | TypeScript 5.x | Tipado estricto end-to-end |
| WhatsApp | Baileys 6.x | Protocolo WA Web multi-device |
| IA y NLP | Rust | Intenciones por reglas, personalidad y humor, reputación, perfiles de estilo |
| Modelos de lenguaje | Cosxamix (propio) u Ollama → GPT → Gemini → Claude | Cascada, con caída a plantillas locales si ninguno responde |
| Session Store | Rust + Axum + SQLite | Creds atómicas, delivery tracking, outbox con dead-letter |
| Cálculo pesado | C + Zig (feature `native`) | Kernels de Anime4K con SIMD y códec JPEG propio: Zig para lo vectorizable, C para lo que decide bit a bit |
| Criptografía | `@brashkie/signalis-core` | Curve25519 / Ed25519 / HKDF / AES-GCM (Rust NAPI) |
| Persistencia — usuarios y grupos | `strenor` (Rust NAPI) | `data/users.aof` y `data/groups.aof`, logs de deltas: solo se escribe el usuario o el grupo que cambió |
| Persistencia — resto | Logs de `strenor` en `data/` (`core/persistence.ts`, `lib/storage/jsonFile.ts`) | Inventarios y clanes en `rpg.aof`, estado de los módulos en `state.aof` — solo se escribe lo que cambió |
| KV embebido | `strenor` (Rust NAPI) | Sesiones del panel web, con TTL real |
| Panel web | React + Vite + Tailwind + TanStack | Dashboard en tiempo real — admin y self-service de sub-bots/grupos |

</div>

---

## Características

<table>
<tr>
<td width="50%">

### 📡 Mensajería
- Rate limiting por sender (Rust, sin lock global)
- Cola priorizada: `urgent` → `normal` → `broadcast`
- Tracking de entrega: enviado → entregado → leído
- Detección de Bad MAC flood por grupo + auto-limpieza
- Sin límite artificial de grupos, sin degradación de rendimiento
- Máximo 25 handlers concurrentes (semáforo)

</td>
<td width="50%">

### 🔒 Sesión & Estabilidad
- Escritura atómica Rust: `tmp → fsync → rename`
- 10 snapshots rotativos con recovery automático
- Verificación de claves Curve25519 al arrancar
- Restauración automática de creds sin QR
- Escritura atómica de `auth/` en Node también, con `creds.cbor.bak` y sin crear credenciales nuevas a escondidas
- La sesión, sellada en el disco: `auth/` y los respaldos van cifrados y autenticados con ChaCha20-Poly1305 —los de la Session API, con SPARKNaCl en Ada/SPARK—, con la clave protegida por DPAPI en Windows. Copiar la carpeta ya no alcanza para entrar como el bot
- Antiban: topes por minuto/hora/día, calentamiento de números nuevos, 463 y 429; la decisión de cada turno, en Ada/SPARK y demostrada: ningún envío rompe un tope
- Reconexión infinita con backoff exponencial (máx 64s)
- Supervisor (`npm start`) que reinicia el bot si el proceso muere o se cuelga sin heartbeat

</td>
</tr>
<tr>
<td width="50%">

### 🎮 RPG & Economía
- Sistema de XP / niveles / prestige (10 rangos) + medallas
- Curva de niveles no-exponencial — alcanzable hasta nivel 400
- Rachas diarias con bono progresivo (`#daily`, ×1.00–×1.20+)
- Moneda propia (BrasCoins) + banco
- **BrasEmbers**: moneda escasa que gatea el uso de comandos NSFW (`#ascuas`)
- **Negocios**: 6 negocios comprables con ingreso pasivo por hora (`#business`/`#collect`)
- Gacha (rollwaifu / pokédex / marvel / anime) + colección (`#harem`)
- **Clanes avanzados**: territorios, guerras 24h, alianzas, tesorería
- Misiones: trabajo, minería, cofre, crimen, robo
- **Sistema de regalos**: catálogo 30+ items, buzón, wishlist, trueques
- **Arena PvP**: ELO, 9 divisiones, apuestas, 5 acciones de combate
- **Cueva por grupo** (`#explorar`): 40x40 con niebla, una ficha para todos, reliquia por temporada
- **Dragon City**: 579 dragones reales, huevos, evolución con video, Oro pasivo
- **Quiz de programación**: 42 preguntas, ELO, 5 dificultades
- **Draw & Guess**: 55 palabras, pistas progresivas, puntuación

</td>
<td width="50%">

### 🤖 Inteligencia Artificial
- Multi-modelo: **Cosxamix (la IA propia, por defecto) u Ollama** → GPT → Gemini → Claude, **todo desde Rust**
- **12 modos de personalidad** por grupo, que se notan: medido con el 3B, en 60 de 72 respuestas (antes, 21), sin copiar frases hechas
- **Ayuda con los comandos**: si le preguntas cómo hacer algo con el bot, busca entre los 250+ comandos los que sirven y te dice cuál usar, sin inventar
- Aprende el estilo de cada usuario y del grupo, y lo refleja al responder
- Si ningún modelo contesta, cae a plantillas locales sin repetir las últimas
- Reputación por usuario: modula el tono según cómo se porta
- Clasificación de intenciones por reglas en Rust, sub-milisegundo
- Historial de conversación por usuario (12 msgs) · 20 req/hora por JID

</td>
</tr>
<tr>
<td width="50%">

### 🛡️ Moderación
- Antilink, antispam, antiflood, antitoxic
- Antirrobo: si alguien degrada o saca a un admin protegido, se revierte (decisión en Ada/SPARK, demostrada)
- Bloqueo por plataforma: Telegram, Discord, TikTok
- Bienvenida / despedida personalizables
- Modo admin: solo admins usan comandos
- Warns con límite y auto-kick

</td>
<td width="50%">

### ⚙️ Infraestructura
- Sub-bots independientes (JadiBot)
- Webhook HTTP con HMAC-SHA256
- Scheduler con jobs programables vía cron
- CLI de mantenimiento multi-servicio
- Panel web en tiempo real (React) — admin y self-service de sub-bots/grupos
- **Mensajes interactivos**: botones nativos, listas, carrusel, álbum, sylph
- **Respuesta automática de botones**: handler intercepta `interactiveResponseMessage`

</td>
</tr>
</table>

---

## Arquitectura

```
╔════════════════════════════════════════════════╗
║                WinsiBot v9.6.0                 ║
╠═════════════════════╦══════════════════════════╣
║      TypeScript     ║           Rust           ║
║    Node.js :4001    ║                          ║
║                     ║                          ║
║  ┌───────────────┐  ║ ┌──────────────────────┐ ║
║  │  Baileys WS   │  ║ │   Session API :3001  │ ║
║  ├───────────────┤  ║ ├──────────────────────┤ ║
║  │    Handler    │  ║ │ ● creds atómicas     │ ║
║  │   (semáforo)  │  ║ │ ● snapshots ×10      │ ║
║  ├───────────────┤  ║ │ ● bad_mac tracker    │ ║
║  │   125+ Cmds   │  ║ │ ● rate_limiter+spam  │ ║
║  ├───────────────┤  ║ │ ● watchdog heartbeat │ ║
║  │    egress     │  ║ │ ● outbox + DLQ       │ ║
║  │ (rate limit)  │  ║ ├──────────────────────┤ ║
║  ├───────────────┤  ║ │ nlp      intenciones │ ║
║  │  persistence  │  ║ │ person.  12 modos    │ ║
║  │   (strenor)   │  ║ │ memory   reputación  │ ║
║  ├───────────────┤  ║ │ ai_chat  Cosxamix→   │ ║
║  │ authVerifier  │  ║ │          GPT→Gemini→ │ ║
║  │  Curve25519   │  ║ │          Claude      │ ║
║  └───────────────┘  ║ │ convers. perfiles    │ ║
║                     ║ │ imagefx  mosaico     │ ║
║                     ║ │ imagesrc búsqueda    │ ║
║                     ║ │ vision   redes (nn)  │ ║
║                     ║ └──────────────────────┘ ║
╚═════════════════════╩══════════════════════════╝
           │                        │
           └───────────┬────────────┘
                       │
               WhatsApp Network
```

---

## Requisitos

| Herramienta | Versión mínima | Requerido | Notas |
|-------------|---------------|:---------:|-------|
| Node.js | 20.12+ | ✅ | `node --version` |
| npm | 9.x | ✅ | incluido con Node |
| Rust + Cargo | 1.75+ | ❌ | solo para compilar la Session API vos mismo: `npm install` baja el binario de tu plataforma |
| [Cosxamix](https://github.com/Brashkie/Cosxamix) **u** Ollama | 0.7.0 | ❌ | IA local, sin clave de API. Cosxamix es la de por defecto y no hay que instalarlo aparte; Ollama sigue con tres líneas del `.env` — ver `.env.example`. Con el `.env` apuntando a Cosxamix, `npm install` baja su binario solo (`npm run cosxamix:fetch` para bajarlo igual), y `npm run cosxamix:model` baja el modelo preguntando, con el tamaño elegido según la RAM. Con los dos, el bot lo arranca solo y lo vigila |
| FFmpeg | 6.x | ❌ | stickers animados, notas de voz, efectos de audio, videos de los dragones. En Windows, Linux y macOS lo baja `npm install` a `bin/`, verificado con SHA-256 (`npm run ffmpeg:fetch` para reintentar); en Termux, `pkg install ffmpeg` |
| yt-dlp | reciente | ❌ | descargas de YouTube y otros sitios. `npm run ytdlp:fetch` baja el ejecutable oficial a `bin/`, verificado con su SHA-256 —correrlo otra vez lo actualiza—; también sirve uno en el `PATH`. En Termux, `pkg install yt-dlp` |

**Sistemas operativos soportados:** Windows 10/11 · Ubuntu 20.04+ · Debian 11+ · macOS 12+ · Android (Termux)

> **Nota de plataforma:** en Termux/Android y en Linux/macOS sin GUI, Ollama es opcional igual que en Windows — el bot degrada bien sin ellos. Desde la 8.12.0 tampoco hace falta un compilador de C: `npm run spam:build` y `npm run cython:build` se fueron junto con la librería C de spam y las extensiones Cython, que compilaban código que ya estaba en Rust. El panel web (`web/`) usa el mismo Node.js ya requerido — no suma una herramienta nueva, solo un `npm install && npm run build` aparte (ver sección Instalación).
>
> **Dos cosas a tener en cuenta en dispositivos débiles (Termux/Android, ARM de placa única):**
>
> - Ninguna dependencia de Node tiene que compilar desde código fuente en Android. Hasta la 9.3.5 lo hacía **`sharp`** (libvips); desde la 9.4.0 no está —los stickers, también animados, las tarjetas (#qc, #texto, #perfil, el mapa), #toimg y el QR los hace la Session API, con libwebp y un dibujante de SVG propio— y `.npmrc` (`legacy-peer-deps=true`) evita que npm lo instale porque Baileys lo pide. Desde la 9.6 tampoco está `cbor-x`, que intentaba compilar su parte nativa: el CBOR de la sesión es propio (`src/lib/storage/cbor.ts`).
> - **Python salió del proyecto en la 8.15.0.** Ya no estaba en el camino de ningún mensaje desde la 8.12.0; ahora tampoco quedan las dos herramientas de consola, que pasaron a Node. Lo único externo que puede tirar de Python es **yt-dlp**, para los comandos de descarga: sus releases traen un ejecutable autónomo para Windows, Linux y macOS que no lo necesita, y en Termux `pkg install yt-dlp` lo instala.
> - La primera compilación de Rust (`npm run rust:build`) tarda unos minutos (~3 min en un PC de escritorio; bastante más en un teléfono) porque compila todo el árbol de dependencias con LTO. Es normal — no cierres la terminal, solo dale tiempo (y evitá que el dispositivo se duerma).

> **IA local:** después de `npm install`, `npm run cosxamix:model` baja el modelo (te pregunta antes y elige el tamaño según tu RAM). Sin modelo el bot funciona igual, con las APIs cloud si tenés clave o con sus plantillas. Para usar Ollama en su lugar: OPCIÓN B de `.env.example` y `ollama pull llama3.2:3b`.

---

## Instalación

```bash
# 1 — Clonar el repositorio
git clone https://github.com/Brashkie/WinsiBot.git
cd WinsiBot

# 2 — Dependencias
npm install
#
# Esto también baja el binario ya compilado de la Session API de Rust para tu
# plataforma y verifica su SHA-256. Si para la tuya no hay binario, lo dice en
# una línea y podés compilarlo vos con `npm run rust:build`.

# 3 — Configuración
cp .env.example .env
#      ...y editá OWNER_JID con tu número

# 4 — Panel web (opcional — el bot arranca igual sin esto)
npm run web:build

# 5 — Arrancar
npm start
```

### Actualizar

`git clone` baja lo que hay en GitHub **en ese momento**: un clon que ya tenés no cambia solo cuando sale una versión nueva. Para traerla, con el bot parado:

```bash
cd WinsiBot
git pull          # trae los cambios de GitHub
npm install       # dependencias nuevas y el binario de la Session API de esa versión
npm run build     # compila el bot
npm start         # en Termux: ./start.sh
```

Si `npm install` falló a mitad de camino en una instalación anterior, borrá antes `node_modules` (`rm -rf node_modules`) y volvé a correrlo.

> **No hace falta Python.** Desde la 8.15.0 no queda nada de Python en el
> proyecto: el CLI de mantenimiento (`npm run manage`) está en Node y el
> supervisor (`npm start`) reemplaza al viejo `monitor.py`. Si tenías una
> carpeta `python/` de una versión anterior, se puede borrar entera.
---

### Instalación en Termux (Android)

> Instalá Termux desde **F-Droid**, no desde Play Store — la versión de Play Store está descontinuada y desactualizada.

```bash
# 0 — Paquetes del sistema (una sola vez)
pkg update && pkg upgrade -y
pkg install -y nodejs-lts git tmux ffmpeg

# Opcional — solo si el bot va a leer/escribir en el almacenamiento compartido
# del teléfono (fuera de su propia carpeta de datos):
termux-setup-storage
```

Y después los mismos 5 pasos de [Instalación](#instalación), sin cambios.

**Ya no hace falta `rust`, `python`, `clang`, `make` ni `pkg-config`.** Hasta la 8.12.0 había que compilar la Session API en el teléfono —varios minutos— y crear un entorno virtual de Python. Ahora `npm install` baja el binario ya compilado para `aarch64-linux-android`, que es el target propio de Termux: Android usa la libc **Bionic**, no glibc, así que un binario de Linux ARM normal bajaría bien y no arrancaría. Para los comandos de descarga hace falta yt-dlp: `pkg install yt-dlp`.

Los comandos de imagen (`#toanime`, `#removebg`, `#upscale`) **funcionan en el teléfono**, porque los corre un motor de redes propio, sin ninguna librería nativa que buscar para Android.

**Nada tiene que compilar desde fuente**: `sharp` (libvips), que era lo único, no está desde la 9.4.0. Desde la 9.6 tampoco hay `cbor-x`, que intentaba compilar su parte nativa.

**Arrancar: `./start.sh`.** Hace todo lo que en el teléfono es fácil olvidarse: verifica Node (20.12 o más nuevo), corre `npm install` si faltan dependencias, compila si hay cambios en `src/` (después de un `git pull`), pide el **wake lock** de Termux para que Android no duerma el bot con la pantalla apagada (si está instalado `termux-api`), y arranca el supervisor, que reinicia el bot si se cae o se cuelga y en Termux le pone un techo de 512 MB al heap. Sin terminal (con `nohup`, a un log) o con `NO_COLOR=1`, sale sin colores ni animaciones.

**Mantener el bot corriendo en segundo plano:**

- Corré el bot dentro de una sesión de `tmux` (`tmux new -s winsibot`, después `./start.sh`) para que el proceso siga vivo aunque cierres la app de Termux — reconectá con `tmux attach -t winsibot`.
- Para autoarranque al reiniciar el teléfono, instalá el complemento **Termux:Boot** (F-Droid) y agregá un script en `~/.termux/boot/` que haga `cd ~/WinsiBot && ./start.sh`.
- La consola se adapta al ancho: con el teléfono vertical (40–50 columnas) cada mensaje es un renglón y el logo grande pasa a texto, en vez de partirse.

> **RAM:** `npm run cosxamix:model` elige el modelo por la RAM del teléfono —el 3B desde 8 GB, el 1.5B desde 6, el 0.5B en lo demás— y en un ARM con `sdot` Cosxamix usa sus kernels para esa instrucción. Si el teléfono no da, las APIs cloud (`OPENAI_API_KEY`/`ANTHROPIC_API_KEY`/`GEMINI_API_KEY`) o el motor local de plantillas, que no necesita ningún modelo.
---

## Configuración

### `.env` — Variables principales

```env
# ─── Bot ──────────────────────────────────────────────────────────────────────
PREFIX="!,.,#,/"                        # Prefijos que activan comandos
BOT_NAME=WinsiBot                        # Nombre del bot
OWNER_JID=51999999999@s.whatsapp.net     # Tu número (código de país, sin +)
SESSION_PATH=./auth                      # Carpeta de sesión de WhatsApp
NEWSLETTER_JID=                          # Opcional — tu canal de WhatsApp, para el "Ver canal" del menú
MAX_CONTACTS=20000                       # Máximo de contactos en caché antes de rotar los más antiguos
NODE_ENV=production                      # development | production
LOG_LEVEL=info                           # silent | info | debug | error

# ─── IA — todos opcionales, el bot funciona con cualquier subconjunto ──────────
OPENAI_API_KEY=sk-...                    # GPT-4o-mini / DALL-E 3
ANTHROPIC_API_KEY=sk-ant-...             # Claude Haiku
GEMINI_API_KEY=AIza...                   # Gemini 1.5 Flash
OLLAMA_URL=http://127.0.0.1:11435        # Cosxamix (por defecto); Ollama: http://localhost:11434
OLLAMA_MODEL=qwen2.5-3b-instruct-q3_k_m  # el que bajó `npm run cosxamix:model`

# ─── Session API (Rust) ───────────────────────────────────────────────────────
SESSION_API_URL=http://127.0.0.1:3001
SESSION_API_KEY=                         # openssl rand -hex 32

# ─── Webhook ──────────────────────────────────────────────────────────────────
WEBHOOK_PORT=4001
WEBHOOK_SECRET=                          # openssl rand -hex 32

# ─── Otros ────────────────────────────────────────────────────────────────────
API_SECRET_KEY=                          # openssl rand -hex 32
# RAID_CADA_H=6                          # cada cuántas horas aparece el jefe de mundo (#raid)
# RAID_DURA_MIN=60                       # minutos antes de que escape
# TTS_MOTOR=auto                         # #tts: piper · espeak · sapi · say (auto: el primero que haya)
# PIPER_MODEL=                           # ruta a una voz .onnx de Piper, la de mejor calidad

# ─── Spotify (opcional) ───────────────────────────────────────────────────────
SPOTIFY_CLIENT_ID=
SPOTIFY_CLIENT_SECRET=
```

### `data/session-api/.env` — Session API *(opcional)*

La Session API lee el `.env` de la raíz —`SESSION_API_URL` y `SESSION_API_KEY`
son los mismos para el bot y para ella—, así que normalmente no hace falta
nada más. El bot la arranca con `data/session-api/` como carpeta de trabajo,
y ahí viven sus datos: `data/messages.db`, `data/ai_conversations.db`,
`sessions/`, `antiban.json` y `logs/`. Un `.env` en esa carpeta, si existe, se
lee primero; sirve para lo que sea solo de la API:

```env
RUST_LOG=winsibot_session_api=info
# SESSIONS_DIR, DB_PATH, CONV_DB_PATH y MODELS_DIR: relativos a data/session-api/
```

> Hasta la 8.14.0 todo esto vivía en `rust/`, mezclado con el código. Al
> actualizar, el bot mueve `rust/data`, `rust/sessions`, `rust/logs` y
> `rust/.env` a `data/session-api/` en el primer arranque, sin pisar nada.

> **Generar claves seguras:** `openssl rand -hex 32`

<details>
<summary>Ver todas las variables</summary>

| Variable | Default | Descripción |
|----------|---------|-------------|
| `PREFIX` | `"!,.,#,/"` | Prefijos separados por coma |
| `NEWSLETTER_JID` | — | Canal propio para el "Ver canal" del menú (opcional) |
| `MAX_CONTACTS` | `20000` | Contactos en caché antes de rotar los más antiguos |
| `WEBHOOK_PORT` | `4001` | Puerto del receiver HTTP |
| `EGRESS_PORT` | `4003` | Por donde la Session API sale a internet (solo 127.0.0.1, con la API key) |
| `SESSION_API_URL` | `http://127.0.0.1:3001` | URL de la Session API Rust |
| `NODE_ENV` | `production` | Modo de ejecución |
| `LOG_LEVEL` | `info` | Nivel de logs Pino |
| `OPENAI_API_KEY` | — | GPT / DALL-E (opcional) |
| `ANTHROPIC_API_KEY` | — | Claude (opcional) |
| `GEMINI_API_KEY` | — | Gemini (opcional) |
| `OLLAMA_URL` | `http://127.0.0.1:11435` | La IA local: Cosxamix por defecto (el bot lo arranca), u Ollama en `http://localhost:11434` |
| `OLLAMA_MODEL` | `qwen2.5-3b-instruct-q3_k_m` | El modelo de la IA local |
| `OLLAMA_TIMEOUT` | `60` | Segundos de espera de la IA local |
| `DASHBOARD_HOST` | `127.0.0.1` | Dónde escucha el panel web: solo esta máquina por defecto; `0.0.0.0` lo abre a la red (mejor detrás de un proxy con HTTPS) |
| `CONV_RETENCION_DIAS` | `365` | Días de mensajes de grupo que guarda la base de conversaciones; lo más viejo se borra cada hora. `0` los guarda para siempre |
| `WINSI_A4K_PASADA` | según la CPU | La pasada de Anime4K (`#upscale`): `zig16` (la de x86) o `zig8e` (la de ARM). Solo para medir; cada arquitectura ya usa la que ganó |
| `WINSI_FUENTES` | — | Una carpeta con fuentes para las tarjetas (#qc, #texto, #perfil), además de las del sistema |
| `WINSI_TANDAS` | `4` | En cuántas tandas reparte cada hilo las filas de `#upscale` y del JPEG: el que termina toma la siguiente, y en un teléfono los núcleos grandes no esperan a los chicos. `1` es el reparto fijo de antes, para medir |
| `WINSI_CURVE_JS` | — | `1` vuelve a verificar las firmas de los mensajes de grupo con la criptografía en JavaScript puro, ~70 veces más lenta que OpenSSL |
| `WINSI_VAULT_KEY` | — | Las dos claves con las que se sella la sesión de WhatsApp (128 hexadecimales), en vez de `vault.key`. Sin ella, la Session API las crea solas; en Windows, protegidas con DPAPI. **Si se pierden, hay que escanear el QR otra vez** |

</details>

---

## Ejecutar el bot

### Todo en uno *(recomendado)*

```bash
npm run start
```

Compila e inicia el bot **detrás de un supervisor liviano** (`src/supervisor.ts`)
que lo reinicia solo si crashea o si se cuelga sin heartbeat. El bot, a su vez,
levanta su propia dependencia —la Session API— si no está corriendo ya, y cada una se reinicia sola si crashea — cada una con
su propio indicador de estado, y un solo Ctrl+C para apagar todo junto.

### Por componentes *(para desarrollo)*

```bash
npm run rust:start      # Solo Session API Rust, de forma aislada
npm run dev             # Solo Node.js sin compilar — desarrollo rápido / escanear QR
```

<details>
<summary>Ver todos los scripts npm</summary>

| Script | Descripción |
|--------|-------------|
| `start` | Compila e inicia el bot **vía supervisor** — reinicia solo si crashea o se cuelga, y levanta la Session API por su cuenta, con su propio auto-restart |
| `start:unsupervised` | Igual que `start` pero sin la capa de supervisor — arranca `dist/index.js` directo |
| `dev` | Node.js directo — desarrollo / escanear QR |
| `build` | Compilar TypeScript → `dist/`. **Borra `dist/` primero**: `tsc` no limpia, y el cargador de comandos registra todo `.js` que encuentre ahí, así que un archivo de una versión anterior seguiría ejecutándose |
| `rust:start` | Session API de Rust |
| `rust:build` | Compilar Rust en release |
| `manage` | CLI de mantenimiento (menú interactivo) |
| `manage:status` | Estado de servicios |
| `manage:diagnose` | Diagnóstico profundo |
| `manage:repair` | Reparación automática (intenta restauración sin QR primero) |
| `manage:reset-signal` | Limpiar sesiones Signal (Bad MAC) |
| `manage:reset-qr` | Reset completo + nuevo QR |
| `manage:backup` | Forzar backup de sesión |
| `manage:restore` | Restaurar desde backup |
| `manage:logs` | Ver logs recientes |
| `chaos` | Provoca fallos a propósito y verifica que el bot aguanta (`npm run chaos dedup` filtra por escenario) |
| `users:export` | Exportar el padrón de usuarios a un JSON legible |
| `users:import` | Restaurar el padrón desde un JSON (con el bot parado) |
| `users:stats` | Cuántos usuarios hay y cuánto ocupa el log |
| `groups:export` / `groups:import` / `groups:stats` | Lo mismo para la configuración de los grupos (`data/groups.aof`) |
| `typecheck` | Verificar tipos sin compilar |
| `lint` / `lint:fix` | Biome — linter de `src/`/`scripts/` (revisa / revisa y corrige lo seguro). Una advertencia ya es un fallo, como en CI |
| `format` / `format:fix` | Biome — formateo de `src/`/`scripts/` (solo mostrar diff / escribir) |
| `check` / `check:fix` | Biome — lint + formato + orden de imports en un solo paso |
| `rust:lint` | `cargo clippy` sobre todo el workspace sin una advertencia, y el formato de `rustfmt`, como en CI |
| `rust:bench` | Benchmarks de Criterion sobre el camino caliente (informes HTML en `target/criterion/`) |
| `native:build` | Compila la Session API con los kernels de C y Zig (`--features native`). Necesita [Zig](https://ziglang.org) 0.14 |
| `native:test` | Tests que comparan los kernels de C y Zig con los de Rust, bit a bit |
| `native:bench` | Los kernels de Anime4K en Rust, C y Zig, y PNG contra los dos JPEG, medidos con Criterion |
| `cluster:test` | Los tests del motor de almacenamiento propio, incluidos los de cortes a mitad de escritura |
| `cluster:compare` | El motor propio contra SQLite con las cargas del bot (ver `CLUSTER_CACHE_MB` y `SQLITE_PRAGMAS` en `crates/cluster/examples/compare.rs`) |
| `bench:api` | Arranca la Session API en una carpeta temporal y mide la CPU que gasta Rust en cada endpoint del camino por mensaje |
| `bench:hops` | Cuánto cuesta un viaje de Node a la Session API —latencia y CPU de Node—, con la API corriendo |
| `mem:profile` | Cuánta RAM agrega cada pieza al arrancar —Baileys, el núcleo, los comandos— y lo que se ahorra cargando algo al usarlo. `-- --deps` mide cada dependencia sola |
| `ai:bench` | Mide cuánto cuesta que Ollama tenga el modelo frío contra caliente, y comprueba si el endpoint que usa el bot respeta `keep_alive`. Necesita Ollama corriendo |
| `rust:test` | Tests unitarios de Rust (`cargo test`) |
| `lint:all` | Corre `lint` + `rust:lint` de una |
| `test` | Vitest |

</details>

---

## Comandos

El bot tiene **200+ comandos** en **16 categorías**.

→ **[📖 Ver referencia completa de comandos](docs/commands.md)**

<details>
<summary>Resumen de categorías</summary>

| Categoría | Comandos destacados | Descripción |
|-----------|--------------------|----|
| 🤖 IA | `!gpt` `!claude` `!imagine` `!translate` | Chat multi-modelo, imágenes, traducciones |
| 💰 RPG | `!work` `!daily` `!perfil` (tarjeta) `!simular` `!explorar` `!setdesc` `!setgenre` `!salud` `!hospital` `!rw` `!clan` `!prestige` `!harem` `!forjar` `!subasta` `!leveltop` | Economía, salud, gacha, niveles (racha en daily), clanes, prestige, forja, subastas |
| 🎮 Juegos | `!arena` `!raid` `!mazmorra` `!bj` `!poker` `!quiz` `!adivinar` `!pet` | PvP Arena (y contra la CPU), jefe de mundo, mazmorra del día, blackjack, Casino Hold'em, Quiz coding, Draw & Guess, dragones |
| 🎁 Social | `!regalo` | Sistema de regalos, buzón, wishlist, trueques |
| 🛡️ Admin | `!ban` `!kick` `!promote` `!cerrar` `!fantasmas` `!antilink` `!warn` `!setwelcome` `!testwelcome` | Moderación de grupos, dar admin, cerrar el grupo, inactivos, bienvenida propia |
| 👑 Owner | `!broadcast` `!premium` `!boost` `!restart` | Administrar el bot |
| ⬇️ Descargas | `!yt` `!ytmp4` `!tiktok` `!ttsearch` `!ig` `!spotify` `!apk` | Descargadores multimedia + búsqueda con carrusel |
| 🎨 Stickers | `!sticker` `!take` `!setmeta` `!qc` `!texto` `!toimg` `!newpack` `!getpack` `!stickerpack` | Creación, tu pack y autor, mensajes y textos como sticker, de vuelta a imagen, tus paquetes |
| 🎮 Fun | `!asesino` `!historia` `!ship` `!parejas` `!lista` `!meme` `!sega` `!giphy` `!top` | Asesino en el chat (estilo Mafia), teléfono descompuesto con IA, compatibilidad, listas de partidas, entretenimiento |
| 💞 Roleplay | `!hug` `!kiss` `!pat` `!slap` `!kill` `!punch` `!laugh` `!sad` `!sleep` | GIFs de anime interactivos |
| 🎵 Música | `!play` `!lyrics` `!spotify` | Audio y letras |
| 🎚️ Efectos de audio | `!nightcore` `!bass` `!reverb` `!lento` `!robot` `!ardilla` `!8d` `!efectos` | 13 efectos sobre un audio, una nota de voz o un video citado |
| 🌐 Media | `!anime` `!removebg` `!wimage` | Imágenes de anime, fondo, personajes |
| 🔧 Util | `!getpic` `!suggest` `!resumen` `!encuesta` `!recordar` `!sorteo` `!nota` `!actividad` `!paises` `!tts` `!clima` `!imagen` | ¿Qué me perdí?, encuestas, recordatorios, sorteos, notas del grupo, actividad, países, texto a voz sin internet, clima, imágenes |
| ℹ️ Info | `!ping` `!creator` `!infobot` `!menu` `!idioma` | Información del bot, idioma (es/en/pt) |
| 🤝 Jadibot | `!jadibot` `!stopbot` | Sub-bots vinculados |
| 🔞 NSFW | `!porngif` `!rule34` `!sexyimg` `!stickerporn` | Solo grupos con NSFW activo |

</details>

---

## CLI de mantenimiento

```bash
npm run manage
```

Menú interactivo, o un comando directo con `npm run manage -- <comando>`. Está en Node desde la 8.15.0 —antes era Python— y lee los backups que dejó la versión anterior.

| Opción | Comando | Cuándo usarlo |
|:------:|---------|---------------|
| 1 | `manage:status` | Ver estado de Rust / Webhook / Panel web |
| 2 | `manage:diagnose` | Analizar sesión, archivos Signal, Rust, logs |
| 3 | `manage:repair` | creds roto → copia de la Session API → último backup válido → QR solo si no queda nada. **No borra las sesiones Signal**: eso es `reset-signal` |
| 4 | `manage:reset-signal` | Solo borrar `session-*.json` (conserva `creds.json`) |
| 5 | `manage:reset-qr` | Eliminar sesión completa y obtener QR nuevo |
| 6 | `manage:backup` | Crear backup verificado con SHA-256 |
| 7 | `manage:restore` | Elegir y restaurar un backup |
| 8 | `manage:logs` | Ver últimos 30 eventos del session log |

### Referencia rápida de problemas

| Síntoma | Solución |
|---------|---------|
| Bot sin respuesta, mensajes no llegan | `manage:reset-signal` |
| "Bad MAC" repetitivo en terminal | automático — o `manage:reset-signal` |
| Sesión expirada / `loggedOut` | `manage:reset-qr` |
| `creds.json` corrupto | `manage:repair` (intenta sin QR primero) |
| Antes de apagar el servidor | `manage:backup` |
| Después de actualizar | `manage:diagnose` |

---

## API Webhook

El receiver escucha en `http://127.0.0.1:4001` y permite controlar el bot desde servicios externos.

### Autenticación

Todas las peticiones requieren el header `x-webhook-signature` con firma HMAC-SHA256:

```js
import { createHmac } from 'crypto'

const sig = createHmac('sha256', WEBHOOK_SECRET).update(body).digest('hex')
const headers = { 'x-webhook-signature': `sha256=${sig}` }
```

<details>
<summary>Ver todos los endpoints</summary>

#### `GET /health`
```json
{ "ok": true, "uptime": 3600, "connected": true }
```

#### `POST /webhook` — Enviar mensaje
```json
{
  "event": "send_message",
  "jid": "51999999999@s.whatsapp.net",
  "text": "Hola desde el webhook"
}
```

#### `POST /webhook` — Broadcast
```json
{
  "event": "broadcast",
  "jids": ["51111111111@s.whatsapp.net"],
  "text": "Mensaje masivo"
}
```

#### `POST /webhook` — Ping
```json
{ "event": "ping" }
```

</details>

### Códigos de respuesta

| Código | Significado |
|:------:|-------------|
| `200` | Éxito |
| `400` | Body inválido o campo faltante |
| `401` | Firma HMAC inválida |
| `413` | Body demasiado grande (>64 KB) |
| `422` | Socket no disponible |
| `429` | Rate limit excedido (1 req/s por IP) |
| `500` | Error interno |

---

## Monitoreo

### Session API de Rust (`:3001`)

| Endpoint | Descripción |
|----------|-------------|
| `GET /health` | Estado general + sesiones activas |
| `GET /health/live` | Liveness (Docker / K8s) |
| `GET /health/ready` | Readiness |
| `GET /messages/pending?minutes=5` | Mensajes sin confirmar entrega |
| `GET /watchdog/status` | Heartbeat de Node.js — 503 si Node murió |
| `GET /sessions/backup?sessionId=main` | Mejor backup disponible (restauración sin QR) |

### Mensajes sin confirmar entrega

```bash
curl -H "x-api-key: TU_CLAVE" http://127.0.0.1:3001/messages/pending
```

```json
{
  "total": 1500,
  "delivered": 1420,
  "read": 980,
  "failed": 3,
  "delivery_pct": "94.7",
  "read_pct": "65.3"
}
```

> Si `delivery_pct` baja de **80%**, ejecuta `npm run manage:diagnose`; si apunta a las sesiones Signal, `npm run manage:reset-signal`.

---

## Referencia Session API

<details>
<summary>Lista completa de rutas</summary>

| Método | Ruta | Descripción |
|--------|------|-------------|
| | **Sesión** | |
| `POST` | `/write` | Escribir creds (base64) con rename atómico |
| `GET` | `/read` | Leer creds actuales |
| `POST` | `/snapshot` | Forzar rotación de snapshot |
| `POST` | `/recover` | Restaurar desde el mejor snapshot válido |
| `GET` | `/healthy` | Salud de sesión + detección de corrupción |
| `GET` | `/sessions` | Listar IDs de sesión activos |
| `POST` | `/sessions/signal/clear` | Eliminar archivos Signal (fix Bad MAC) |
| `GET` | `/sessions/backup` | Mejor creds válido para restauración sin QR |
| `POST` | `/badmac/report` | Reportar Bad MAC de un grupo (cooldown escalonado) |
| | **Flujo** | |
| `POST` | `/antiban/permit` | Turno para un envío de una cuenta: espera, o rechazo con motivo |
| `POST` | `/antiban/report` | Error en el *ack* de WhatsApp (429, 463) — enfría la cuenta o el contacto |
| `POST` | `/antiban/paired` | Número recién vinculado — empieza su calentamiento |
| `GET` | `/antiban/status` | Envíos del último minuto, hora y 24 h, y qué limita ahora |
| `POST` | `/antiban/mature` | El dueño dice que el número ya es maduro: termina el calentamiento (`#antiban madurar`) |
| `POST` | `/rate/check` | Si un sender está dentro del rate limit |
| `POST` | `/spam/check` | Frecuencia + texto repetido + bloqueo progresivo |
| `POST` | `/watchdog/ping` | Heartbeat desde Node.js |
| `GET` | `/watchdog/status` | Vivo/muerto + tiempo del último ping |
| | **IA** | |
| `POST` | `/arena/simular` | #simular: miles de peleas contra la CPU de #arena en todos los núcleos, con las mismas reglas que el bot (un test cruzado lo exige) |
| `POST` | `/msg/ingest` | Lo que el bot pide por cada mensaje de grupo, en un viaje: clasificarlo, guardarlo para el estilo del grupo y actualizar la memoria del remitente |
| `POST` | `/msg/ingest/batch` | Lo mismo para varios mensajes en un viaje (`{ items: [...] }`): el bot junta los que llegan en el mismo turno |
| `POST` | `/economy/move` | Mover un monto de un saldo a otro, decidido por Ada/SPARK: el total se conserva siempre |
| `POST` | `/nlp/fast` | Clasificación de intenciones por reglas (sub-ms) |
| `POST` | `/ai/learn` | Guardar un intercambio con la IA |
| `POST` | `/ai/observe` | Guardar un mensaje suelto de grupo (alimenta el perfil) |
| `GET` | `/ai/context/:sender` | Historial reciente para armar el prompt |
| `GET` · `DELETE` | `/ai/profile/:jid` | Perfil de estilo de un usuario (GET) · borrarlo todo (DELETE) |
| `GET` | `/ai/group-style/:gjid` | Perfil de estilo de un grupo |
| `GET` | `/ai/group/activity/:gjid` | Cuántos mensajes mandó cada uno en `days` días, y desde cuándo hay registro: lo usan `#actividad` y `#fantasmas` |
| `GET` | `/ai/group/recent/:gjid` | Los últimos mensajes de un grupo (`limit`, `hours`), quién habló y de qué: lo usa `#resumen` |
| `POST` | `/ai/story` | El teléfono descompuesto: un giro desde UN fragmento (`modo: seguir`) o un título (`modo: titulo`); `text: null` si ninguna IA contestó |
| `POST` | `/ai/summarize` | Resumir una conversación con IA, sin personalidad; `text: null` si ninguna IA contestó |
| `GET` | `/ai/corpus/stats` | Tamaño del corpus de aprendizaje |
| `POST` | `/ai/chat/respond` | Respuesta con IA: Cosxamix u Ollama → GPT → Gemini → Claude → plantilla |
| `POST` | `/ai/chat/imitate` | Responder imitando el estilo de un usuario |
| `POST` | `/ai/personality/respond` | Respuesta local por plantillas (sin modelo) |
| `GET` · `POST` | `/ai/personality/mode` | Modo activo y lista de modos (GET) · cambiarlo (POST) |
| `POST` | `/ai/personality/reset` | Volver al modo por defecto |
| `GET` | `/ai/memory/:jid` | Reputación y comportamiento de un usuario |
| `POST` | `/ai/memory/:jid/update` | Registrar un mensaje en su reputación |
| `GET` | `/ai/memory/toxic` | Los usuarios con peor reputación |
| | **Imágenes** | |
| `POST` | `/imagefx/lego` | Mosaico estilo LEGO |
| `POST` | `/search/image` | Buscar y descargar una imagen |
| `POST` | `/search/images` | Buscar y devolver solo las URLs |
| `POST` | `/vision/removebg` | Quitar el fondo (isnetis) |
| `POST` | `/vision/toanime` | Convertir a estilo anime (AnimeGANv2) |
| `POST` | `/vision/upscale` | Ampliar x2 o x4 con Anime4K (sin modelo) |
| | **Entrega** | |
| `POST` | `/messages/track` | Registrar IDs de mensajes salientes |
| `POST` | `/messages/ack` | Actualizar estado de entrega en lote |
| `GET` | `/messages/pending` | Mensajes sin confirmación de entrega |
| `POST` | `/outbox/enqueue` | Encolar un envío ANTES de mandarlo, con su contenido |
| `GET` | `/outbox/unsent` | Lo que quedó encolado sin salir — para reenviar al arrancar |
| `POST` | `/outbox/sent` | Marcar como enviado de verdad (libera el contenido) |
| `POST` | `/outbox/retry` | Sumar un reintento (dead-letter tras 3) |
| | **Sub-bots** | |
| `POST` | `/subbots/register` | Registrar un sub-bot nuevo |
| `GET` | `/subbots` | Listar sub-bots |
| `GET` · `DELETE` | `/subbots/:id` | Estado de un sub-bot |
| `PUT` | `/subbots/:id/state` | Cambiar su estado |
| `POST` | `/subbots/:id/heartbeat` | Latido de un sub-bot |
| `POST` | `/subbots/:id/messages` | Sumar mensajes a su cuota |
| `POST` | `/subbots/:id/errors` | Registrar un error |
| `GET` | `/subbots/can-create` | Si queda cupo para otro |
| `GET` | `/subbots/config` | Configuración, con recarga en caliente |
| `GET` | `/subbots/stats` | Totales de sub-bots |
| `POST` | `/subbots/cleanup` | Limpiar los que quedaron colgados |
| | **Estado** | |
| `GET` | `/health` | Estado general + sesiones activas + plataforma |
| `GET` | `/health/live` | Liveness (Docker / K8s) |
| `GET` | `/health/ready` | Readiness |
| `GET` | `/metrics` | Contadores atómicos (escrituras, lecturas, bytes) |
| `GET` | `/analytics` | Panel agregado |
| `POST` | `/stats/bump` | Sumar a los contadores del bot |
| `GET` | `/stats/counters` | Contadores acumulados |
| `GET` | `/stats/top-commands` | Comandos más usados |

</details>

### Flujo de recuperación sin QR

```
Bot arranca → verifyAndReport(authDir)
  → creds.json corrupto detectado vía Curve25519 publicFromPrivate
  → _restoreCredsFromRust() → GET /sessions/backup (Rust)
    → Rust prueba: archivo actual → snapshot #1 → ... → snapshot #10
    → primer JSON válido devuelto
  → TypeScript re-verifica el backup con Curve25519
  → escritura atómica: creds.json.tmp → rename → creds.json
  → bot continúa — sin QR necesario
```

---

## Estructura del proyecto

```
WinsiBot/
├── src/                              # TypeScript — bot principal
│   ├── config.ts                     # Variables de entorno, validadas a mano
│   ├── index.ts                      # Entry point
│   ├── supervisor.ts                 # Reinicia el bot si crashea o se cuelga (watchdog externo)
│   ├── types/
│   │   └── index.d.ts                # Tipos globales (Command, UserData, etc.)
│   ├── core/
│   │   ├── socket.ts                 # Conexión WebSocket a WhatsApp
│   │   ├── handler.ts                # Dispatcher de mensajes → comandos (semáforo con espera acotada)
│   │   ├── dedup.ts                  # Descarta re-entregas del mismo mensaje (por instancia, sobrevive reinicios)
│   │   ├── loadShedding.ts           # Degrada por lag del event loop — nunca tira moderación ni admin
│   │   ├── botStats.ts               # Contadores en memoria, volcados a Rust cada minuto
│   │   ├── egress.ts                 # Embudo de salida — TODO sendMessage pasa por el rate limiter
│   │   ├── groupCache.ts             # Cache canónico de groupMetadata (TTL + debounce/coalescing)
│   │   ├── store.ts                  # Contactos y chats (contacts.aof, solo lo que cambió)
│   │   ├── persistence.ts            # Persistencia (users/groups/rpg.aof, logs de strenor)
│   │   ├── lid_mapper.ts             # Resolución @lid ↔ número real
│   │   ├── logger.ts                 # Pino logger
│   │   └── events/
│   │       ├── index.ts              # UserData, GroupConfig, clanes, helpers globales
│   │       ├── xp.ts                 # Sistema de experiencia / niveles
│   │       ├── welcome.ts            # Bienvenida / despedida
│   │       ├── antispam.ts           # Detección de spam
│   │       ├── antilink.ts           # Filtro de enlaces
│   │       ├── antidelete.ts         # Reenvío de mensajes eliminados
│   │       └── anticall.ts           # Bloqueo de llamadas
│   ├── lib/
│   │   ├── whatsapp/                 # La sesión sellada, los envíos, a quién apunta un comando, los números tapados
│   │   ├── media/                    # Stickers, tarjetas, audio, descargas (yt-dlp, ffmpeg)
│   │   ├── games/                    # RPG, economía, arena, mazmorra, raid, poker, trivia…
│   │   ├── ai/                       # Cosxamix, la IA en la nube, traducir, texto a voz
│   │   ├── api/                      # El cliente de la Session API de Rust
│   │   ├── storage/                  # Guardar: strenor, CBOR, MessagePack, cachés
│   │   └── util/                     # El cliente web, idiomas, fechas, plataforma, consola
│   ├── plugins/
│   │   ├── commands/                 # 200+ comandos organizados por categoría
│   │   ├── middlewares/              # Auth, anti-spam, cooldown, rate limit
│   │   └── webhooks/                 # Receiver HTTP
│   └── dashboard/                    # Backend del panel web (enrutador propio sobre node:http + WebSocket)
│       ├── server.ts                 # API + WS + estático de web/dist
│       ├── auth.ts                   # Login vinculando WhatsApp (#login <código>)
│       └── routes/                   # /api/subbots, /api/groups, /api/admin
├── tests/                            # Tests del bot (vitest): `npm test`
├── scripts/                          # Instalar, administrar, medir
├── crates/cluster/                   # Motor de almacenamiento propio (LSM)
├── crates/session-api/               # Session API (Rust) — workspace en el Cargo.toml de la raíz
│   ├── ada/                          # Lo demostrado en Ada/SPARK
│   ├── native/                       # Kernels en C y Zig (feature `native`, la de las releases)
│   │   ├── anime4k.c · anime4k.zig   # El #upscale
│   │   ├── conv.zig                  # Las redes: producto de matrices y Winograd
│   │   ├── jpeg.c · jpeg.zig         # Escribir JPEG: Huffman en C; color y DCT en Zig
│   │   ├── jpeg_decode.zig           # Leer JPEG: DCT inversa, croma y color
│   │   ├── inflate.c · png.zig       # Leer PNG: inflate en C, los filtros en Zig
│   │   ├── raster.c · raster.zig     # Componer las tarjetas
│   │   └── resize.zig                # Redimensionar
│   ├── assets/                       # Frases y catálogo de comandos, incrustados en el binario
│   └── src/
│       ├── main.rs                   # Arranque, rutas y cierre ordenado
│       ├── routes.rs                 # Los handlers de la sesión y el estado compartido
│       ├── tasks.rs                  # Tareas de fondo: snapshots, limpiezas, watchdog
│       ├── http/                     # Servidor y cliente HTTP/1.1 propios, la API key
│       ├── session/                  # SQLite, snapshots, sellado, Bad MAC, sub-bots, seudónimos
│       ├── guard/                    # Antiban, límites por persona, antirrobo, números tapados
│       ├── ai/                       # Clasificador, personalidad, memoria, conversaciones
│       ├── media/                    # PNG, JPEG, GIF, SVG, fuentes, stickers, Anime4K
│       ├── nn/                       # Redes neuronales: lector de ONNX y convoluciones (Winograd)
│       ├── games/                    # Economía (Ada/SPARK), montos, simulador de la arena
│       └── util/                     # Registros, fechas, base64, hilos, mapa concurrente
├── web/                               # Panel web — React + Vite + Tailwind + TanStack
│   └── src/routes/                   # login, subbots, groups, admin (TanStack Router)
├── docs/
│   ├── commands.md                   # Referencia completa de comandos (ES)
│   └── commands.en.md                # Full command reference (EN)
├── .env.example                      # Plantilla de configuración principal
├── crates/session-api/.env.example   # Plantilla de la Session API
└── package.json
```

---

## Solución de problemas

<details>
<summary><b>El bot no responde a mensajes</b></summary>

1. Verifica que está conectado: `npm run manage:status`
2. Revisa si hay errores Bad MAC en la terminal (gestionados por grupo desde v8.2.1)
3. Ejecuta: `npm run manage:reset-signal`
4. Si persiste: `npm run manage:repair`

</details>

<details>
<summary><b>"Bad MAC" continuamente en terminal</b></summary>

Desde v8.2.1, el Bad MAC se gestiona **por grupo** — un grupo inundando Bad MACs ya no dispara una reconexión global. El bot detecta el umbral automáticamente (5 MACs en 30s por grupo) y limpia solo la sesión Signal de ese grupo.

Para forzarlo manualmente:

```bash
npm run manage:reset-signal
```

</details>

<details>
<summary><b>Error "auth dir missing" o "creds.json corrupt"</b></summary>

Desde v8.2.1, el bot intenta recuperación automática sin QR desde los snapshots de Rust al arrancar. Si eso falla:

```bash
npm run manage:repair
# Si no hay backup disponible:
npm run manage:reset-qr
```

</details>

<details>
<summary><b>El bot se reinicia cada cierto tiempo</b></summary>

Desde v8.4.0 esto puede ser el **supervisor** (`src/supervisor.ts`) actuando como se espera: reinicia el bot si crashea (código de salida != 0) o si detecta, vía `GET /watchdog/status`, que el event loop se colgó sin heartbeat por un buen rato. Es intencional — así el bot se auto-recupera sin intervención manual.

Si el reinicio no parece justificado, revisa el estado del watchdog con `GET /watchdog/status`: el supervisor reinicia cuando la Session API dice que el bot dejó de mandar heartbeat. Para descartar que sea el supervisor, arranca sin él con `npm run start:unsupervised`.

</details>

<details>
<summary><b>Error 440 — "Expulsado por otra instancia"</b></summary>

WhatsApp Web está abierto en el navegador con el mismo número. Cierra todas las sesiones web y espera 60 segundos. El bot se reconectará solo (sin límite de reintentos desde v8.2.1).

</details>

<details>
<summary><b><code>npm run rust:build</code> falla en Windows</b></summary>

```bash
rustup update stable
```

En Windows también necesitas las **Build Tools de Visual Studio** (MSVC). Descárgalas desde el instalador de Visual Studio seleccionando "Desarrollo para escritorio con C++".

</details>

<details>
<summary><b>La IA contesta frases genéricas / cae en cloud</b></summary>

Primero, quién contestó: cada respuesta de Cosxamix deja una línea `generado ... ms=...` en `data/cosxamix/cosxamix.log`. Si no está:

- **Recién arrancado:** Cosxamix tarda ~45 s en cargar el 3B; hasta que la consola dice `Cosxamix listo`, contesta el resto de la cascada.
- **Falta el binario o el modelo:** la consola lo dice al arrancar (`Cosxamix: falta ...`) con el comando que lo arregla: `npm run cosxamix:fetch` o `npm run cosxamix:model`.
- **`OLLAMA_MODEL` no coincide** con un modelo bajado: el bot no arranca Cosxamix y avisa cuál falta.
- **Con Ollama:** `ollama serve` y `ollama pull llama3.2:3b`.

Si ninguna IA responde, el bot usa su **motor local de plantillas** — 489 frases en 12 modos, con el modo del grupo y sin repetir las últimas respuestas.

</details>

---

## Preguntas frecuentes

<details>
<summary><b>¿Puedo usar el bot con múltiples números?</b></summary>

Sí, mediante el sistema **JadiBot** (`!jadibot`). Cada sub-bot tiene su propia sesión independiente.

</details>

<details>
<summary><b>¿Cuántos grupos puede manejar?</b></summary>

No hay ningún límite artificial de grupos en el código. El rate limiter de Rust y el tracker Bad MAC por grupo usan estructuras `HashMap`/`DashMap` diseñadas para alta cardinalidad, con limpieza automática cada 5,000 llamadas — el techo real depende de los recursos (RAM/CPU) de la máquina donde corra el bot, no de un contador fijo.

</details>

<details>
<summary><b>¿Cada cuánto tiempo hacer backup?</b></summary>

La Session API guarda una copia de `creds` con cada cambio y conserva los últimos **10 snapshots**, y `creds.cbor.bak` guarda la versión anterior al lado. Un backup completo de `auth/` se hace a mano con `npm run manage:backup`, que deja los 5 más recientes.

</details>

<details>
<summary><b>¿Funciona con WhatsApp Business?</b></summary>

Sí. El tracking de delivery también funciona con Business. Sin embargo, funciones como catálogos o botones de la API oficial de Business no están disponibles.

</details>

<details>
<summary><b>¿Los datos de usuarios se pierden al reiniciar?</b></summary>

No. `core/persistence.ts` guarda todo en `data/`: los usuarios en `users.aof` y los grupos en `groups.aof` (logs append-only de `strenor`, donde solo se escribe lo que cambió), y los inventarios y clanes en `rpg.aof`. Se carga automáticamente al iniciar. Para ver o respaldar el padrón de usuarios en formato legible: `npm run users:export`.

</details>

<details>
<summary><b>¿Qué hace @brashkie/signalis-core?</b></summary>

Es una librería NAPI basada en Rust que expone primitivos criptográficos a Node.js: Curve25519, Ed25519, HKDF, AES-GCM, HMAC, SHA-256. WinsiBot la usa para verificar que cada par de claves en `creds.json` sea internamente consistente (`publicFromPrivate(priv) === stored_pub`) antes de que Baileys las cargue — detectando corrupción antes de que cause errores Bad MAC en tiempo de ejecución.

</details>

---

## Seguridad

> ⚠️ La carpeta `auth/` contiene las claves privadas de tu cuenta de WhatsApp. **Nunca la incluyas en commits.**

- Usa claves API largas y aleatorias (`openssl rand -hex 32`)
- El webhook receiver solo escucha en `127.0.0.1` por defecto
- Todas las rutas de la Session API requieren API key en header
- El webhook valida firma HMAC-SHA256 en cada petición
- Los backups incluyen verificación de checksums SHA-256
- Los pares de claves de `creds.json` verificados con Curve25519 en cada arranque
- `auth/` está en `.gitignore` — no la expongas

---

## Licencia

**GPL-3.0-or-later** — ver [LICENSE](LICENSE)

<div align="center">

---

Desarrollado con ❤️ por **[Brashkie](https://github.com/Brashkie)** · Hepein Oficial

<img src="https://capsule-render.vercel.app/api?type=waving&color=0:6C63FF,100:00C9FF&height=80&section=footer" width="100%"/>

</div>

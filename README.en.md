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

> High-performance WhatsApp bot with a three-layer multi-language architecture.<br/>
> No artificial group limit, built for thousands of messages per hour and multiple instances.<br/>
> v9.6.0 — **Fewer third parties.** Seven outside dependencies —axios, htmlparser2, css-select, hono, `@hono/node-server`, cbor-x and ffmpeg-static— are gone, and 33 packages with them: `node_modules` goes from 1.7 to 1.3 GB. Our own files now do what they did, and each request to an API uses half the CPU. ffmpeg is fetched verified with SHA-256.<br/>
> v9.4.0 — **People's numbers, protected, and no more sharp.** What the bot sends and what it writes to the log show WhatsApp numbers masked (`51••••••740`), with the rule proven in Ada/SPARK, and the AI database stores everyone under a pseudonym. Stickers —animated ones too—, the cards and `#toimg` are made by the Session API with libwebp, resvg and Zig: 30 MB less on disk, 35 MB less RAM and nothing to build on Termux.<br/>

<br/>

**[🇪🇸 Versión en español →](README.md)** &nbsp;·&nbsp; **[📖 Commands →](docs/commands.en.md)** &nbsp;·&nbsp; **[💰 Economy guide →](docs/economy.en.md)** &nbsp;·&nbsp; **[📜 Version history →](CHANGELOG.md)** &nbsp;·&nbsp; **[🐛 Report issue](https://github.com/Brashkie/WinsiBot/issues)**

</div>

---

## Table of Contents

<details>
<summary>Expand</summary>

- [What is WinsiBot?](#what-is-winsibot)
- [Technical Stack](#technical-stack)
- [Features](#features)
- [Architecture](#architecture)
- [Requirements](#requirements)
- [Installation](#installation)
- [Configuration](#configuration)
- [Running the Bot](#running-the-bot)
- [Commands](#commands)
- [Maintenance CLI](#maintenance-cli)
- [Webhook API](#webhook-api)
- [Monitoring](#monitoring)
- [Session API Reference](#session-api-reference)
- [Project Structure](#project-structure)
- [Troubleshooting](#troubleshooting)
- [FAQ](#faq)
- [Security](#security)
- [License](#license)

</details>

---

## What is WinsiBot?

**WinsiBot** is an enterprise-grade WhatsApp bot built on [Baileys](https://github.com/WhiskeySockets/Baileys) with a three-layer specialized architecture that cooperates in real time:

| Layer | Technology | Responsibility |
|-------|-----------|----------------|
| 🟦 **Core** | TypeScript / Node.js | WhatsApp protocol, command dispatcher, RPG, economy, web panel. Group message signatures are verified with OpenSSL's native Ed25519, 72 times faster than the pure-JavaScript cryptography Baileys shipped with |
| ⚙️ **Session + AI** | Rust / Axum | Atomic creds and snapshots, Bad MAC tracker, rate limiter, intent classification, personality and humour, reputation, style profiles, Ollama and cloud APIs, images |
| 🛡 **Anti-takeover and economy** | Ada/SPARK | The group anti-takeover decision, every balance change in the economy —all or nothing, never negative, and in `#pay` and the bank the total of coins is always conserved—, the amount reader, the antiban's turn for each send the name of each session —which ends up as a folder on disk— and people's WhatsApp numbers —what the bot sends and writes to the log shows them masked, `51••••••740`, and the AI database stores each person under a SipHash-2-4 pseudonym—, and the seal on the WhatsApp session backups (SPARKNaCl's ChaCha20-Poly1305), their guarantees proven by GNATprove for every input, linked into the Session API |
| 🧮 **Native kernels** | C + Zig | Anime4K and the JPEG codec, compiled with Zig into the Session API binary. The fastest one is used, measured, and on x86-64 the AVX2 copy if the CPU has it. |

### What's new in v9.6.0

**Fewer third parties: 33 packages fewer.** axios, htmlparser2, css-select, hono, `@hono/node-server`, cbor-x and ffmpeg-static left the bot, along with everything each one pulled in. What they did is now done by our own files, with no dependencies: the web client (`src/lib/util/web.ts`), the HTML reader (`src/lib/util/html.ts`), the panel router (`src/dashboard/http.ts`) and the session's CBOR (`src/lib/storage/cbor.ts`), which reads existing sessions as they are. ffmpeg is now fetched into `bin/` by `npm install` itself, the same binary ffmpeg-static shipped but **verified with SHA-256**, which ffmpeg-static did not do.

| Measured | Before | Now |
|------|------|------|
| `node_modules` | 1.7 GB, 251 folders | 1.3 GB, 223 folders |
| One request to an API (time / CPU) | ~390 / ~475 µs | ~200 / ~225 µs |
| Loading the session's CBOR at startup | ~17 ms and 1.5 MB | nothing |
| Session API crates | 197 | 25 |
| Session API binary | 37 MB | 5.8 MB |
| Session API RAM | 20 MB | 9 MB |
| `#removebg` | 1.05 s and 1,490 MB | 0.7 s and 660 MB |
| `#toanime` | 1.27 s and 950 MB | 0.55 s and 490 MB |

**The Session API, almost all our own: 197 → 25 crates, and from 37 to 5.8 MB.** The image models (`#removebg`, `#toanime`) run on our own neural network engine instead of ONNX Runtime: faster, with less than half the RAM and CPU, and without staying loaded between uses. The HTTP server is our own and no longer uses axum or tokio: each connection is a thread. The cards (#qc, #texto, #perfil, the map) are drawn by our own renderer: the profile card goes from 950 to **9 ms**, and they look the same. PNG, JPEG, GIF and zlib are our own too, with the hot paths in Zig and C. And there is now a binary for **Intel Macs**.

**The code, sorted by topic.** `src/lib` (110 loose files) and the Session API (59) are now in folders, and the bot's tests, in `tests/`.

Logging, dates, base64, the `.env` and the moderation rules no longer use tracing, chrono, base64, dotenvy or regex. And it no longer goes out to the internet on its own with reqwest (43 crates): it talks to the local AI with its own HTTP client, and what goes to the internet —the cloud AI, Bing, alerts— is requested through the bot. The modules' state (reminders, auctions, raid, birthdays…) stops being a dozen loose JSON files and moves into a single strenor log, `data/state.aof`. And the local AI moves to **Cosxamix 0.15.0**.

**To update:** `git pull`, `npm install` (fetches Session API 5.21.0 and Cosxamix 0.15.0) and `npm run build`. If you already had `bin/ffmpeg`, that one is used; otherwise `npm install` fetches it. The details are in the [CHANGELOG](CHANGELOG.md).

### What's new in v9.5.0

**The WhatsApp session, sealed.** Whoever has the files in `auth/` *is* the bot: anyone who copied them —a backup, a shared folder, Termux storage— logged into WhatsApp as it, with no QR. Now every file is stored encrypted and authenticated with **ChaCha20-Poly1305**, and the Session API's backups are sealed by **SPARKNaCl, in Ada/SPARK** (493 proven checks). The key lives in `vault.key`; on Windows **DPAPI** protects it, so only your user on your PC can open it. Whatever was in the clear gets sealed once, at startup: 302 files in 372 ms. **If `vault.key` is lost, the QR has to be scanned again**; that is why, if the key is missing or wrong, the bot does not start the session and touches nothing, instead of asking for a QR or deleting files.

**`#imagine` and `#gpt`, no API.** `#imagine` creates the image **on this machine**: SD-Turbo on the CPU, inside Cosxamix, ~17 s at 512×512 and no paid key. The prompt is translated to English with the local Qwen, not with Google. `#gpt` answers with that same Qwen. OpenAI stays as a fallback, if there is a key. The image model (~2.6 GB) is downloaded with `npm run modelo:imagen`; every image carries "Powered by Stability AI", as its license asks.

**Photos that are not uploaded again.** `WinsiBot.png` (1.8 MB) was uploaded whole to WhatsApp on every welcome and on `#ping`, and a menu video —up to 9.6 MB— on every `#menu`. Now the upload is reused for an hour, and each file's thumbnail is computed only once. The thumbnail of a `#rw` character goes from ~1.9 to ~1.2 ms.

| Measured | Before | Now |
|------|------|------|
| `#imagine` without an OpenAI key | did not work | ~17 s, on the PC |
| Decoding the image (VAE → TAESD) | 27 s | 3 s |
| `WinsiBot.png` thumbnail, from the second send | 15.6 ms | 0 (cached) |
| Shrinking a 230×345 character to 32 px | 0.70 ms | 0.18 ms |

**To update:** `git pull`, `npm install` (fetches Session API 5.20.0 and Cosxamix 0.10.0) and `npm run build`. For `#imagine` without an API, also `npm run modelo:imagen`. The details are in the [CHANGELOG](CHANGELOG.md).

### What's new in v9.4.0

**People's WhatsApp numbers, protected in real time.** WhatsApp hides numbers in LID groups, and the bot knows who each one belongs to: if it wrote one —a command that shows it, the AI repeating it— it broke that privacy. Now everything the bot sends goes through a filter: a number that belongs to someone comes out masked, `51924360740` → `51••••••740`. In the owner's private chat it shows in full, since it's needed for moderation. Finding and masking the numbers is done by **Ada/SPARK**, and GNATprove proves that the masked form only shows the first two and the last three digits (420 checks in total). The log masks them too (`LOG_NUMEROS=completo` shows them, for debugging). The AI database no longer stores numbers: each person is a **SipHash-2-4 pseudonym** with its own key (`privacy.key`), and the old data was migrated once at startup. The audit log masks them too and is deleted after 90 days.

**No more sharp.** Stickers —GIF and animated WebP ones too—, the `#qc`, `#texto`, `#perfil` and map cards, `#toimg` and the QR no longer go through sharp (libvips, a `.node` addon): the Session API makes them, with libwebp in C, resvg and the Zig resizer. The cards look the same.

| Measured | With sharp | Now |
|------|------|------|
| Sticker from a 1536x1024 PNG / JPEG | 43.8 / 56.8 ms | 28.1 / 21.3 ms |
| Animated sticker (20-frame GIF) | 421 ms | 334 ms |
| Disk (`node_modules`) | +30 MB | — |
| Bot RAM, from the first sticker | +35 MB | — |

Nothing has to build from source on Termux anymore. `.npmrc` keeps npm from installing sharp because Baileys asks for it; photo thumbnails and the profile picture (`#setpp`) are prepared by the Session API.

**More.** A platform detector (SIMD, big and small cores, RAM, Termux), and image work split into batches so fast cores don't wait for slow ones. **Fixes:** photos over ~1.5 MB failed in `#upscale`, `#removebg`, `#toanime` and LEGO; and the bot reconnected every 11 minutes in quiet groups, mistaking silence for a hung connection. **Cleanup:** 1.5 GB less in `data/`. The details are in the [CHANGELOG](CHANGELOG.md).

**To update:** `git pull`, `npm install` (it removes sharp by itself) and `npm run build`.

### What's new in v9.3.5

**Security, proven.** A session name arrives over HTTP and ends up as a folder on disk. Before, any Unicode letter was accepted, and so were names Windows reserves (`con`, `nul`, `com1`). Now Ada/SPARK decides, and GNATprove proves it accepts exactly 1 to 64 characters of `a-z`, `A-Z`, `0-9`, `-` and `_` that aren't reserved. The Rust copy gives the same answer on all 16.7 million strings of up to 3 bytes. Also, the API key is always compared in the same time, whatever the length of what arrives.

**`#anime`'s JPEG, faster**, always the same byte for byte:

| 3072x2048, one core | x86 (AVX2) | ARM64 |
|------|------|------|
| Huffman (C), with a SIMD mask of the non-zero coefficients | 14.2 → 7.9 ms | ~10.5 → 6.0 ms |
| Colour and DCT (Zig), with vector loads, subsampling, transpose and zigzag | 20.4 → 14.6 ms | 26.2 → 17.0 ms |
| Resize, the vertical pass 4 pixels at a time | 60.7 → 54.3 ms | no change |

**The AI** no longer copies the group's commands as if they were its answer (it replied "#hepein bot mode toxico"), and the log warns when no model answered and a template went out. **`#upscale`** now also calls `#anime`. Details in the [CHANGELOG](CHANGELOG.md).

### What's new in v9.3.4

**`npm install` works on Termux again.** Termux's newer npm only accepts packages from the official registry: it rejects those coming from a git repository (`EALLOWGIT`) and those downloaded by URL (`EALLOWREMOTE`). Baileys pulled `libsignal` from git, so the install stopped there. The bot now uses `libsignal` 6.0.0 from the registry, from the same repository: **the same code, byte for byte**, tested with a full encrypted conversation and with already-saved sessions. That's 5 fewer packages. And the README explains how to [update](#updating) a clone you already have: `git clone` doesn't change by itself when a new version comes out.

**To update on Termux:** `git pull`, `rm -rf node_modules` and `npm install`.

### What's new in v9.3.3

**`#upscale` 20% faster on ARM.** On ARM —Termux, Linux ARM— the two Anime4K passes are 80% of the command, so every alternative was measured on CI's ARM64 runner, always with the same bit-for-bit result:

| Pass (3072x2048, one core / four) | ARM64 |
|------|------|
| 16 pixels at a time (the x86 one) | 482 / 134 ms |
| 8 at a time | 431 / 120 ms |
| 4 at a time | 660 ms |
| C kernel with NEON intrinsics, 8 at a time | 377–395 / 104–107 ms |
| **8 at a time, adding the neighbours as integers** | **385 / 108 ms** |

The last one stayed: **−20%** versus 9.3.2. The C kernel tied within the noise and didn't justify a second kernel to maintain, so it was removed. x86 stays at 16, the fastest there. CI measures both on ARM on every push. Details in the [CHANGELOG](CHANGELOG.md).

### What's new in v9.3.2

A small fix: with no session yet —before the first QR or after `npm run manage:reset-qr`, which deletes `auth/`— startup says so as something normal ("the QR will be requested") instead of a warning. To restart the bot, `npm run start`: `manage:reset-qr` is only for linking the number again. Everything else, in 9.3.1:

### What's new in v9.3.1

**What showed up using 9.3.0 in real groups.** The full detail is in the [CHANGELOG](CHANGELOG.md).

| Area | Change |
|------|--------|
| **Antiban** | A number the antiban didn't know enters warm-up: 40 messages on day one, rising over a week. The bot used to go silent with no explanation; now it **tells the owner by private message**, the log says when it will send again, and `#antiban` shows how much went out. If the number is already in use, **`#antiban madurar`** ends it. What the antiban holds back no longer stays in the outbox to be resent hours later |
| **Owner** | In @lid groups the owner showed up as "Owner ✗ No": their phone is now taken from the group's participant list. And whoever writes from the bot's own number is an owner too |
| **The AI** | It no longer replies to another bot that mentions it in passing ("El comando *hepein* no existe"): the name has to be a standalone word. Toxic mode answers instead of copying "búscalo tú", no empty replies like ". 😄", and `#hepein toxico` or `#hepein modo toxico` work without the `bot` in the middle |
| **Mentions** | In @lid groups, what the bot repeats —an `#afk` reason, for example— showed "@160305996898368": it now shows the name |
| **Downloads** | `npm run ytdlp:fetch` fetches yt-dlp into `bin/`, verified. If it's missing, `#play` says so instead of staying silent |
| **Log** | "Bad MAC" only when decryption really fails, with its reason: syncing with the bot's own phone no longer floods the console, and group notices no longer count toward key cleanup |

**To update:** `git pull`, `npm install` and `npm run build`, with the bot stopped (see [Updating](#updating)). For downloads, `npm run ytdlp:fetch` (on Termux, `pkg install yt-dlp`).

### What's new in v9.3.0

**Safer, more proven and lighter.** The whole economy goes through Ada/SPARK, group signatures are verified 72 times faster, `#removebg` and `#toanime` are a third faster, and `#play` can no longer run commands on the machine. The full detail is in the [CHANGELOG](CHANGELOG.md).

---

## Technical Stack

<div align="center">

| Area | Technology | Purpose |
|------|-----------|---------|
| Runtime | Node.js 20 LTS | WhatsApp event loop |
| Language | TypeScript 5.x | End-to-end strict typing |
| WhatsApp | Baileys 6.x | WA Web multi-device protocol |
| AI and NLP | Rust | Rule-based intents, personality and humour, reputation, style profiles |
| Language models | Cosxamix (in-house) or Ollama → GPT → Gemini → Claude | Cascade, falling back to local templates if none answer |
| Session Store | Rust + Axum + SQLite | Atomic creds, delivery tracking, outbox with dead-letter |
| Heavy compute | C + Zig (`native` feature) | Anime4K kernels with SIMD and an in-house JPEG codec: Zig for what vectorizes, C for what decides bit by bit |
| Crypto | `@brashkie/signalis-core` | Curve25519 / Ed25519 / HKDF / AES-GCM (Rust NAPI) |
| Persistence — users and groups | `strenor` (Rust NAPI) | `data/users.aof` and `data/groups.aof`, delta logs: only the user or group that changed gets written |
| Persistence — rest | `strenor` logs under `data/` (`core/persistence.ts`, `lib/storage/jsonFile.ts`) | Inventories and clans in `rpg.aof`, module state in `state.aof` — only what changed gets written |
| Embedded KV | `strenor` (Rust NAPI) | Web panel sessions, with real TTL |
| Web Panel | React + Vite + Tailwind + TanStack | Real-time dashboard — admin and self-service for sub-bots/groups |

</div>

---

## Features

<table>
<tr>
<td width="50%">

### 📡 Messaging
- Per-sender rate limiting (Rust, no global lock)
- Priority queue: `urgent` → `normal` → `broadcast`
- Delivery tracking: sent → delivered → read
- Per-group Bad MAC flood detection + auto-clear
- No artificial group limit, no performance degradation
- Max 25 concurrent handlers (semaphore)

</td>
<td width="50%">

### 🔒 Session & Stability
- Atomic Rust write: `tmp → fsync → rename`
- 10 rotating snapshots with automatic recovery
- Curve25519 key integrity check at startup
- Auto QR-free restore from Rust snapshot
- Atomic `auth/` writes on the Node side too, with `creds.cbor.bak` and no silently created credentials
- The session, sealed on disk: `auth/` and its backups are encrypted and authenticated with ChaCha20-Poly1305 —the Session API's with SPARKNaCl, in Ada/SPARK— and the key is protected by DPAPI on Windows. Copying the folder is no longer enough to log in as the bot
- Antiban: per-minute/hour/day caps, warm-up for new numbers, 463 and 429; the decision for each turn, in Ada/SPARK and proven: no send ever breaks a cap
- Infinite reconnect with exponential backoff (max 64s)
- Supervisor (`npm start`) that restarts the bot if the process dies or hangs without a heartbeat

</td>
</tr>
<tr>
<td width="50%">

### 🎮 RPG & Economy
- XP / levels / prestige system (10 ranks) + medals
- Non-exponential leveling curve — reachable up to level 400
- Daily streak with progressive bonus (`#daily`, ×1.00–×1.20+)
- Own currency (BrasCoins) + bank
- **BrasEmbers**: scarce currency gating NSFW commands (`#ascuas`)
- **Businesses**: 6 buyable businesses with passive hourly income (`#business`/`#collect`)
- Gacha (rollwaifu / pokédex / marvel / anime) + collection (`#harem`)
- **Advanced Clans**: territories, 24h wars, alliances, treasury
- Missions: work, mining, chest, crime, theft
- **Gift System**: 30+ item catalog, mailbox, wishlist, trades
- **PvP Arena**: ELO, 9 divisions, bets, 5 combat actions
- **Per-group cave** (`#explorar`): 40x40 with fog of war, one token for everyone, a relic per season
- **Dragon City**: 579 real dragons, eggs, video evolution, passive Gold
- **Coding Quiz**: 42 questions, ELO, 5 difficulty levels
- **Draw & Guess**: 55 words, progressive hints, scoring

</td>
<td width="50%">

### 🤖 Artificial Intelligence
- Multi-model: **Cosxamix (the in-house AI, by default) or Ollama** → GPT → Gemini → Claude, **all from Rust**
- **12 personality modes** per group, and they show: measured with the 3B, in 60 of 72 replies (21 before), without copying canned phrases
- **Helps with the commands**: ask it how to do something with the bot and it looks through the 250+ commands for the ones that fit and tells you which to use, without making any up
- Learns each user's and the group's style, and mirrors it when replying
- If no model answers, falls back to local templates without repeating recent ones
- Per-user reputation: shapes the tone according to how they behave
- Rule-based intent classification in Rust, sub-millisecond
- Conversation history per user (12 messages) · 20 req/hour per JID

</td>
</tr>
<tr>
<td width="50%">

### 🛡️ Moderation
- Antilink, antispam, antiflood, antitoxic
- Anti-takeover: if someone demotes or removes a protected admin, it's reverted (decision in Ada/SPARK, proven)
- Platform block: Telegram, Discord, TikTok
- Customizable welcome / farewell messages
- Admin mode: only admins can use commands
- Warns with limit and auto-kick

</td>
<td width="50%">

### ⚙️ Infrastructure
- Independent sub-bots (JadiBot)
- HTTP Webhook with HMAC-SHA256
- Scheduler with programmable cron jobs
- Multi-service maintenance CLI
- Real-time web panel (React) — admin and self-service for sub-bots/groups
- **Interactive messages**: native buttons, lists, carousel, album, sylph
- **Button auto-response**: handler intercepts `interactiveResponseMessage`

</td>
</tr>
</table>

---

## Architecture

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
║                     ║ │ vision   nets (nn)   │ ║
║                     ║ └──────────────────────┘ ║
╚═════════════════════╩══════════════════════════╝
           │                        │
           └───────────┬────────────┘
                       │
               WhatsApp Network
```

---

## Requirements

| Tool | Minimum | Required | Notes |
|------|---------|:--------:|-------|
| Node.js | 20.12+ | ✅ | `node --version` |
| npm | 9.x | ✅ | bundled with Node |
| Rust + Cargo | 1.75+ | ❌ | only to build the Session API yourself: `npm install` fetches the binary for your platform |
| [Cosxamix](https://github.com/Brashkie/Cosxamix) **or** Ollama | 0.7.0 | ❌ | local AI, no API key. Cosxamix is the default and needs no separate install; Ollama is three lines of `.env` away — see `.env.example`. With `.env` pointing at Cosxamix, `npm install` fetches its binary by itself (`npm run cosxamix:fetch` to fetch it anyway), and `npm run cosxamix:model` downloads the model after asking, sized by RAM. With both in place, the bot starts it by itself and watches it |
| FFmpeg | 6.x | ❌ | animated stickers, voice notes, audio effects, dragon videos. On Windows, Linux and macOS `npm install` fetches it into `bin/`, verified with SHA-256 (`npm run ffmpeg:fetch` to retry); on Termux, `pkg install ffmpeg` |
| yt-dlp | recent | ❌ | downloads from YouTube and other sites. `npm run ytdlp:fetch` fetches the official executable into `bin/`, verified with its SHA-256 —running it again updates it—; one on `PATH` works too. On Termux, `pkg install yt-dlp` |

**Supported OS:** Windows 10/11 · Ubuntu 20.04+ · Debian 11+ · macOS 12+ · Android (Termux)

> **Platform note:** on Termux/Android and headless Linux/macOS, Ollama is optional just like on Windows — the bot degrades gracefully without it. As of 8.12.0 a C compiler is no longer needed either: `npm run spam:build` and `npm run cython:build` are gone along with the C spam library and the Cython extensions, which were compiling code that already lived in Rust. The web panel (`web/`) uses the same Node.js already required — no new tool, just a separate `npm install && npm run build` (see Installation).
>
> **Two things to expect on weaker devices (Termux/Android, single-board ARM):**
>
> - No Node dependency has to build from source on Android. Up to 9.3.5 **`sharp`** (libvips) did; since 9.4.0 it is gone —stickers, animated ones too, the cards (#qc, #texto, #perfil, the map), #toimg and the QR are made by the Session API, with libwebp and our own SVG renderer— and `.npmrc` (`legacy-peer-deps=true`) keeps npm from installing it because Baileys asks for it. Since 9.6 `cbor-x`, which tried to build its native part, is gone too: the session's CBOR is our own (`src/lib/storage/cbor.ts`).
> - **Python left the project in 8.15.0.** It hadn't been on any message path since 8.12.0; now the two console tools are gone too, moved to Node. The only external thing that may pull in Python is **yt-dlp**, for the download commands: its releases ship a standalone executable for Windows, Linux and macOS that doesn't need it, and on Termux `pkg install yt-dlp` installs it.
> - The first Rust build (`npm run rust:build`) takes a few minutes (~3 min on a desktop; considerably longer on a phone) because it compiles the whole dependency tree with LTO. That's expected — don't close the terminal, just let it run (and keep the device from sleeping).

> **Local AI:** after `npm install`, `npm run cosxamix:model` downloads the model (it asks first and picks the size from your RAM). Without a model the bot works the same, with the cloud APIs if you have a key or with its templates. To use Ollama instead: OPTION B in `.env.example` and `ollama pull llama3.2:3b`.

---

## Installation

```bash
# 1 — Clone the repository
git clone https://github.com/Brashkie/WinsiBot.git
cd WinsiBot

# 2 — Dependencies
npm install
#
# This also downloads the prebuilt Rust Session API binary for your platform
# and verifies its SHA-256. If there is no binary for yours, it says so in one
# line and you can build it yourself with `npm run rust:build`.

# 3 — Configuration
cp .env.example .env
#      ...then set OWNER_JID to your number

# 4 — Web panel (optional — the bot starts fine without it)
npm run web:build

# 5 — Start
npm start
```

### Updating

`git clone` downloads what is on GitHub **at that moment**: a clone you already have doesn't change by itself when a new version comes out. To get it, with the bot stopped:

```bash
cd WinsiBot
git pull          # brings in the changes from GitHub
npm install       # new dependencies and the Session API binary for that version
npm run build     # builds the bot
npm start         # on Termux: ./start.sh
```

If `npm install` failed halfway in an earlier install, delete `node_modules` first (`rm -rf node_modules`) and run it again.

> **No Python needed.** Since 8.15.0 there is nothing of Python left in the
> project: the maintenance CLI (`npm run manage`) is in Node and the
> supervisor (`npm start`) replaces the old `monitor.py`. If you have a
> `python/` folder from an earlier version, it can be deleted entirely.
---

### Installing on Termux (Android)

> Install Termux from **F-Droid**, not the Play Store — the Play Store build is discontinued and outdated.

```bash
# 0 — System packages (once)
pkg update && pkg upgrade -y
pkg install -y nodejs-lts git tmux ffmpeg

# Optional — only if the bot will read/write the phone's shared storage
# (outside its own data folder):
termux-setup-storage
```

Then the same 5 steps from [Installation](#installation), unchanged.

**`rust`, `python`, `clang`, `make` and `pkg-config` are no longer needed.** Up to 8.12.0 you had to build the Session API on the phone — several minutes — and create a Python virtualenv. Now `npm install` fetches the prebuilt binary for `aarch64-linux-android`, which is Termux's own target: Android uses the **Bionic** libc, not glibc, so an ordinary Linux ARM binary would download fine and fail to start. The download commands need yt-dlp: `pkg install yt-dlp`.

The image commands (`#toanime`, `#removebg`, `#upscale`) **work on the phone**, because they run on our own neural network engine, with no native library to look for on Android.

**Nothing has to build from source**: `sharp` (libvips), the only one that did, is gone since 9.4.0. Since 9.6 there is no `cbor-x` either, which tried to build its native part.

**Start it with `./start.sh`.** It does everything that's easy to forget on a phone: checks Node (20.12 or newer), runs `npm install` if dependencies are missing, rebuilds if `src/` changed (after a `git pull`), takes the Termux **wake lock** so Android doesn't put the bot to sleep with the screen off (if `termux-api` is installed), and starts the supervisor, which restarts the bot if it crashes or hangs and, on Termux, caps the heap at 512 MB. Without a terminal (`nohup`, a log file) or with `NO_COLOR=1`, it runs without colors or animations.

**Keeping the bot running in the background:**

- Run the bot inside a `tmux` session (`tmux new -s winsibot`, then `./start.sh`) so the process survives closing the Termux app — reattach with `tmux attach -t winsibot`.
- For autostart on reboot, install the **Termux:Boot** add-on (F-Droid) and drop a script in `~/.termux/boot/` that runs `cd ~/WinsiBot && ./start.sh`.
- The console adapts to its width: with the phone upright (40–50 columns) each message is one line and the big logo becomes text, instead of wrapping.

> **RAM:** `npm run cosxamix:model` picks the model from the phone's RAM — the 3B from 8 GB, the 1.5B from 6, the 0.5B otherwise — and on an ARM with `sdot` Cosxamix uses its kernels for that instruction. If the phone can't cope, the cloud APIs (`OPENAI_API_KEY`/`ANTHROPIC_API_KEY`/`GEMINI_API_KEY`) or the local template engine, which needs no model at all.
---

## Configuration

### `.env` — Main variables

```env
# ─── Bot ──────────────────────────────────────────────────────────────────────
PREFIX="!,.,#,/"                        # Command prefixes (comma-separated)
BOT_NAME=WinsiBot                        # Bot display name
OWNER_JID=51999999999@s.whatsapp.net     # Your number (country code, no +)
SESSION_PATH=./auth                      # WhatsApp session folder
NEWSLETTER_JID=                          # Optional — your own WhatsApp channel, for the menu's "View channel"
MAX_CONTACTS=20000                       # Max cached contacts before rotating the oldest ones out
NODE_ENV=production                      # development | production
LOG_LEVEL=info                           # silent | info | debug | error

# ─── AI — all optional, bot works with any subset ─────────────────────────────
OPENAI_API_KEY=sk-...                    # GPT-4o-mini / DALL-E 3
ANTHROPIC_API_KEY=sk-ant-...             # Claude Haiku
GEMINI_API_KEY=AIza...                   # Gemini 1.5 Flash
OLLAMA_URL=http://127.0.0.1:11435        # Cosxamix (default); Ollama: http://localhost:11434
OLLAMA_MODEL=qwen2.5-3b-instruct-q3_k_m  # the one `npm run cosxamix:model` downloaded

# ─── Session API (Rust) ───────────────────────────────────────────────────────
SESSION_API_URL=http://127.0.0.1:3001
SESSION_API_KEY=                         # openssl rand -hex 32

# ─── Webhook ──────────────────────────────────────────────────────────────────
WEBHOOK_PORT=4001
WEBHOOK_SECRET=                          # openssl rand -hex 32

# ─── Other ────────────────────────────────────────────────────────────────────
API_SECRET_KEY=                          # openssl rand -hex 32
# RAID_CADA_H=6                          # how many hours between world boss spawns (#raid)
# RAID_DURA_MIN=60                       # minutes before it escapes
# TTS_MOTOR=auto                         # #tts: piper · espeak · sapi · say (auto: the first one available)
# PIPER_MODEL=                           # path to a Piper .onnx voice, the best quality

# ─── Spotify (optional) ───────────────────────────────────────────────────────
SPOTIFY_CLIENT_ID=
SPOTIFY_CLIENT_SECRET=
```

### `data/session-api/.env` — Session API *(optional)*

The Session API reads the root `.env` —`SESSION_API_URL` and `SESSION_API_KEY`
are the same for the bot and for it—, so normally nothing else is needed. The
bot starts it with `data/session-api/` as its working directory, and its data
lives there: `data/messages.db`, `data/ai_conversations.db`, `sessions/`,
`antiban.json` and `logs/`. A `.env` in that folder, if present, is read first;
use it for API-only settings:

```env
RUST_LOG=winsibot_session_api=info
# SESSIONS_DIR, DB_PATH, CONV_DB_PATH and MODELS_DIR: relative to data/session-api/
```

> Up to 8.14.0 all of this lived in `rust/`, mixed with the code. On upgrade,
> the bot moves `rust/data`, `rust/sessions`, `rust/logs` and `rust/.env` to
> `data/session-api/` on first start, without overwriting anything.

> **Generate secure keys:** `openssl rand -hex 32`

<details>
<summary>All environment variables</summary>

| Variable | Default | Description |
|----------|---------|-------------|
| `PREFIX` | `"!,.,#,/"` | Comma-separated command prefixes |
| `NEWSLETTER_JID` | — | Own channel for the menu's "View channel" (optional) |
| `MAX_CONTACTS` | `20000` | Cached contacts before rotating the oldest out |
| `WEBHOOK_PORT` | `4001` | HTTP receiver port |
| `EGRESS_PORT` | `4003` | Where the Session API goes out to the internet (127.0.0.1 only, with the API key) |
| `SESSION_API_URL` | `http://127.0.0.1:3001` | Rust Session API URL |
| `NODE_ENV` | `production` | Execution mode |
| `LOG_LEVEL` | `info` | Pino log level |
| `OPENAI_API_KEY` | — | GPT / DALL-E (optional) |
| `ANTHROPIC_API_KEY` | — | Claude (optional) |
| `GEMINI_API_KEY` | — | Gemini (optional) |
| `OLLAMA_URL` | `http://127.0.0.1:11435` | The local AI: Cosxamix by default (the bot starts it), or Ollama at `http://localhost:11434` |
| `OLLAMA_MODEL` | `qwen2.5-3b-instruct-q3_k_m` | The local AI's model |
| `OLLAMA_TIMEOUT` | `60` | Seconds to wait for the local AI |
| `DASHBOARD_HOST` | `127.0.0.1` | Where the web panel listens: this machine only by default; `0.0.0.0` opens it to the network (better behind an HTTPS proxy) |
| `CONV_RETENCION_DIAS` | `365` | Days of group messages the conversation database keeps; older ones are deleted every hour. `0` keeps them forever |
| `WINSI_FUENTES` | — | A folder of fonts for the cards (#qc, #texto, #perfil), on top of the system ones |
| `WINSI_TANDAS` | `4` | How many batches each thread splits the rows of `#upscale` and the JPEG into: whoever finishes takes the next, so on a phone the big cores don't wait for the small ones. `1` is the old fixed split, for measuring |
| `WINSI_A4K_PASADA` | by CPU | The Anime4K pass (`#upscale`): `zig16` (the x86 one) or `zig8e` (the ARM one). Only for measuring; each architecture already uses the winner |
| `WINSI_CURVE_JS` | — | `1` goes back to verifying group message signatures with pure-JavaScript cryptography, ~70 times slower than OpenSSL |
| `WINSI_VAULT_KEY` | — | The two keys that seal the WhatsApp session (128 hex digits), instead of `vault.key`. Without it the Session API creates them itself; on Windows, protected with DPAPI. **If they are lost, the QR has to be scanned again** |

</details>

---

## Running the Bot

### All-in-one *(recommended)*

```bash
npm run start
```

Builds and starts the bot **behind a lightweight supervisor** (`src/supervisor.ts`)
that restarts it if it crashes or hangs without a heartbeat. The bot, in turn,
brings up its own dependency —the Session API—
if they aren't already running, and each one restarts itself if it crashes —
each with its own status indicator, and a single Ctrl+C to shut everything down together.

### By component *(for development)*

```bash
npm run rust:start      # Rust Session API only, standalone
npm run dev             # Node.js only, no build step — fast iteration / QR scan
```

<details>
<summary>All npm scripts</summary>

| Script | Description |
|--------|-------------|
| `start` | Build and start the bot **via the supervisor** — restarts it if it crashes or hangs, and brings up the Session API on its own, with its own auto-restart |
| `start:unsupervised` | Same as `start` but without the supervisor layer — runs `dist/index.js` directly |
| `dev` | Node.js direct — development / QR scan |
| `build` | Compile TypeScript → `dist/`. **Wipes `dist/` first**: `tsc` never cleans, and the command loader registers every `.js` it finds there, so a file from an earlier release would keep running |
| `rust:start` | Rust Session API |
| `rust:build` | Compile Rust in release mode |
| `manage` | Maintenance CLI (interactive menu) |
| `manage:status` | Service status overview |
| `manage:diagnose` | Deep session / Signal / Rust diagnostics |
| `manage:repair` | Automatic repair (tries QR-free restore first) |
| `manage:reset-signal` | Clear Signal sessions (Bad MAC) |
| `manage:reset-qr` | Full session reset + new QR |
| `manage:backup` | Force session backup |
| `manage:restore` | Restore from a backup |
| `manage:logs` | View recent session log events |
| `chaos` | Break things on purpose and verify the bot holds up (`npm run chaos dedup` filters by scenario) |
| `users:export` | Export the user table to a readable JSON |
| `users:import` | Restore the user table from a JSON (with the bot stopped) |
| `users:stats` | How many users there are and how big the log is |
| `groups:export` / `groups:import` / `groups:stats` | The same for the group settings (`data/groups.aof`) |
| `typecheck` | Type-check without compiling |
| `lint` / `lint:fix` | Biome — lints `src/`/`scripts/` (check-only / auto-fix what's safe). A warning is already a failure, as in CI |
| `format` / `format:fix` | Biome — formats `src/`/`scripts/` (show diff only / write) |
| `check` / `check:fix` | Biome — lint + format + import sorting in one pass |
| `rust:lint` | `cargo clippy` over the whole workspace with zero warnings, plus `rustfmt` formatting, as in CI |
| `native:build` | Builds the Session API with the C and Zig kernels (`--features native`). Needs [Zig](https://ziglang.org) 0.14 |
| `native:test` | Tests comparing the C and Zig kernels with the Rust ones, bit for bit |
| `native:bench` | The Anime4K kernels in Rust, C and Zig, and PNG against both JPEGs, measured with Criterion |
| `cluster:test` | Tests for the in-house storage engine, including the ones that cut writes midway |
| `cluster:compare` | The in-house engine against SQLite with the bot's workloads (see `CLUSTER_CACHE_MB` and `SQLITE_PRAGMAS` in `crates/cluster/examples/compare.rs`) |
| `bench:api` | Starts the Session API in a temporary folder and measures the CPU Rust spends on each per-message endpoint |
| `bench:hops` | What a trip from Node to the Session API costs —latency and Node CPU—, with the API running |
| `mem:profile` | How much RAM each piece adds at startup —Baileys, the core, the commands— and what lazy loading saves. `-- --deps` measures each dependency on its own |
| `ai:bench` | Measures what a cold Ollama model costs versus a warm one, and checks whether the endpoint the bot uses honours `keep_alive`. Needs Ollama running |
| `rust:test` | Rust unit tests (`cargo test`) |
| `rust:bench` | Criterion benchmarks on the hot path (HTML reports in `target/criterion/`) |
| `lint:all` | Runs `lint` + `rust:lint` in one go |
| `test` | Vitest |

</details>

---

## Commands

The bot has **200+ commands** across **16 categories**.

→ **[📖 Full command reference](docs/commands.en.md)**

<details>
<summary>Category overview</summary>

| Category | Notable commands | Description |
|----------|-----------------|-------------|
| 🤖 AI | `!gpt` `!claude` `!imagine` `!translate` | Multi-model chat, images, translations |
| 💰 RPG | `!work` `!daily` `!perfil` (card) `!simular` `!explorar` `!setdesc` `!setgenre` `!salud` `!hospital` `!rw` `!clan` `!prestige` `!harem` `!forjar` `!subasta` `!leveltop` | Economy, health, gacha, levels (daily streak), clans, prestige, forge, auctions |
| 🎮 Games | `!arena` `!raid` `!mazmorra` `!bj` `!poker` `!quiz` `!adivinar` `!pet` | PvP Arena (and vs the CPU), world boss, daily dungeon, blackjack, Casino Hold'em, Coding Quiz, Draw & Guess, dragons |
| 🎁 Social | `!regalo` | Gift system, mailbox, wishlist, trades |
| 🛡️ Admin | `!ban` `!kick` `!promote` `!cerrar` `!fantasmas` `!antilink` `!warn` `!setwelcome` `!testwelcome` | Group moderation, promote, close the group, inactive members, custom welcome |
| 👑 Owner | `!broadcast` `!premium` `!boost` `!restart` | Manage the bot |
| ⬇️ Downloads | `!yt` `!ytmp4` `!tiktok` `!ttsearch` `!ig` `!spotify` `!apk` | Media downloaders + carousel search |
| 🎨 Stickers | `!sticker` `!take` `!setmeta` `!qc` `!texto` `!toimg` `!newpack` `!getpack` `!stickerpack` | Create stickers, your pack and author, messages and text as stickers, back to image, your packs |
| 🎮 Fun | `!asesino` `!historia` `!ship` `!parejas` `!lista` `!meme` `!sega` `!giphy` `!top` | Killer in the chat (Mafia-style), AI broken telephone, compatibility, match lineups, entertainment |
| 💞 Roleplay | `!hug` `!kiss` `!pat` `!slap` `!kill` `!punch` `!laugh` `!sad` `!sleep` | Interactive anime GIFs |
| 🎵 Music | `!play` `!lyrics` `!spotify` | Audio and lyrics |
| 🎚️ Audio effects | `!nightcore` `!bass` `!reverb` `!lento` `!robot` `!ardilla` `!8d` `!efectos` | 13 effects on a quoted audio, voice note or video |
| 🌐 Media | `!anime` `!removebg` `!wimage` | Anime images, background removal, characters |
| 🔧 Util | `!getpic` `!suggest` `!resumen` `!encuesta` `!recordar` `!sorteo` `!nota` `!actividad` `!paises` `!tts` `!clima` `!imagen` | What did I miss?, polls, reminders, giveaways, group notes, activity, countries, offline text-to-speech, weather, images |
| ℹ️ Info | `!ping` `!creator` `!infobot` `!menu` `!idioma` | Bot information, language (es/en/pt) |
| 🤝 Jadibot | `!jadibot` `!stopbot` | Linked sub-bots |
| 🔞 NSFW | `!porngif` `!rule34` `!sexyimg` `!stickerporn` | Groups with NSFW enabled only |

</details>

---

## Maintenance CLI

```bash
npm run manage
```

Interactive menu, or a direct command with `npm run manage -- <command>`. It's in Node since 8.15.0 —it used to be Python— and reads the backups the previous version left.

| Option | Command | When to use |
|:------:|---------|-------------|
| 1 | `manage:status` | Check Rust / Webhook / Web panel status |
| 2 | `manage:diagnose` | Analyze session, Signal files, Rust, logs |
| 3 | `manage:repair` | broken creds → Session API copy → last valid backup → QR only if nothing is left. **Does not delete Signal sessions**: that's `reset-signal` |
| 4 | `manage:reset-signal` | Delete `session-*.json` only (keeps `creds.json`) |
| 5 | `manage:reset-qr` | Full session wipe and new QR |
| 6 | `manage:backup` | Create SHA-256 verified backup |
| 7 | `manage:restore` | Select and restore a backup |
| 8 | `manage:logs` | View last 30 session log events |

### Quick symptom guide

| Symptom | Solution |
|---------|---------|
| Bot unresponsive, messages not processed | `manage:reset-signal` |
| Repeated "Bad MAC" in terminal | automatic — or `manage:reset-signal` |
| Expired session / `loggedOut` | `manage:reset-qr` |
| `creds.json` corrupted | `manage:repair` (tries QR-free first) |
| Before shutting down the server | `manage:backup` |
| After an update | `manage:diagnose` |

---

## Webhook API

The receiver listens on `http://127.0.0.1:4001` and allows controlling the bot from external services.

### Authentication

All requests require the `x-webhook-signature` header with an HMAC-SHA256 signature:

```js
import { createHmac } from 'crypto'

const sig = createHmac('sha256', WEBHOOK_SECRET).update(body).digest('hex')
const headers = { 'x-webhook-signature': `sha256=${sig}` }
```

<details>
<summary>All endpoints</summary>

#### `GET /health`
```json
{ "ok": true, "uptime": 3600, "connected": true }
```

#### `POST /webhook` — Send message
```json
{
  "event": "send_message",
  "jid": "51999999999@s.whatsapp.net",
  "text": "Hello from webhook"
}
```

#### `POST /webhook` — Broadcast
```json
{
  "event": "broadcast",
  "jids": ["51111111111@s.whatsapp.net"],
  "text": "Mass message"
}
```

#### `POST /webhook` — Ping
```json
{ "event": "ping" }
```

</details>

### Response codes

| Code | Meaning |
|:----:|---------|
| `200` | Success |
| `400` | Invalid body or missing field |
| `401` | Invalid HMAC signature |
| `413` | Body too large (>64 KB) |
| `422` | Socket not available |
| `429` | Rate limit exceeded (1 req/s per IP) |
| `500` | Internal error |

---

## Monitoring

### Session API (Rust `:3001`)

| Endpoint | Description |
|----------|-------------|
| `GET /health` | General status + active sessions |
| `GET /health/live` | Liveness probe (Docker / K8s) |
| `GET /health/ready` | Readiness probe |
| `GET /messages/pending?minutes=5` | Messages without delivery confirmation |
| `GET /watchdog/status` | Node.js heartbeat — 503 if Node died |
| `GET /sessions/backup?sessionId=main` | Best available creds backup (QR-free restore) |

### Messages pending delivery example

```bash
curl -H "x-api-key: YOUR_KEY" http://127.0.0.1:3001/messages/pending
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

> If `delivery_pct` drops below **80%**, run `npm run manage:diagnose`; if it points at Signal sessions, `npm run manage:reset-signal`.

---

## Session API Reference

<details>
<summary>Full route list</summary>

| Method | Path | Description |
|--------|------|-------------|
| | **Session** | |
| `POST` | `/write` | Write creds (base64) with an atomic rename |
| `GET` | `/read` | Read current creds |
| `POST` | `/snapshot` | Force a snapshot rotation |
| `POST` | `/recover` | Restore from the best valid snapshot |
| `GET` | `/healthy` | Session health + corruption detection |
| `GET` | `/sessions` | List active session IDs |
| `POST` | `/sessions/signal/clear` | Delete Signal files (Bad MAC fix) |
| `GET` | `/sessions/backup` | Best valid creds for QR-free recovery |
| `POST` | `/badmac/report` | Report a group Bad MAC (staged cooldown) |
| | **Flow control** | |
| `POST` | `/antiban/permit` | Turn for one account's send: wait, or rejection with reason |
| `POST` | `/antiban/report` | Error in WhatsApp's *ack* (429, 463) — cools the account or the contact |
| `POST` | `/antiban/paired` | Freshly linked number — starts its warm-up |
| `GET` | `/antiban/status` | Sends in the last minute, hour and 24 h, and what limits now |
| `POST` | `/antiban/mature` | The owner says the number is already mature: ends the warm-up (`#antiban madurar`) |
| `POST` | `/rate/check` | Whether a sender is within the rate limit |
| `POST` | `/spam/check` | Frequency + repeated text + progressive blocking |
| `POST` | `/watchdog/ping` | Heartbeat from Node.js |
| `GET` | `/watchdog/status` | Alive/dead + time since last ping |
| | **AI** | |
| `POST` | `/arena/simular` | #simular: thousands of fights against the #arena CPU on every core, with the bot's same rules (a cross-language test enforces it) |
| `POST` | `/msg/ingest` | What the bot asks for on every group message, in one round trip: classify it, store it for the group's style and update the sender's memory |
| `POST` | `/msg/ingest/batch` | The same for several messages in one round trip (`{ items: [...] }`): the bot groups the ones that arrive in the same tick |
| `POST` | `/economy/move` | Move an amount from one balance to another, decided by Ada/SPARK: the total is always conserved |
| `POST` | `/nlp/fast` | Rule-based intent classification (sub-ms) |
| `POST` | `/ai/learn` | Store an AI exchange |
| `POST` | `/ai/observe` | Store a plain group message (feeds the profile) |
| `GET` | `/ai/context/:sender` | Recent history for building the prompt |
| `GET` · `DELETE` | `/ai/profile/:jid` | A user's style profile (GET) · wipe everything (DELETE) |
| `GET` | `/ai/group-style/:gjid` | A group's style profile |
| `GET` | `/ai/group/activity/:gjid` | How many messages each member sent in `days` days, and since when there's a record: used by `#actividad` and `#fantasmas` |
| `GET` | `/ai/group/recent/:gjid` | A group's latest messages (`limit`, `hours`), who spoke and about what: used by `#resumen` |
| `POST` | `/ai/story` | Broken telephone: a twist from ONE fragment (`modo: seguir`) or a title (`modo: titulo`); `text: null` if no AI answered |
| `POST` | `/ai/summarize` | Summarize a conversation with AI, without personality; `text: null` if no AI answered |
| `GET` | `/ai/corpus/stats` | Size of the learning corpus |
| `POST` | `/ai/chat/respond` | AI reply: Cosxamix or Ollama → GPT → Gemini → Claude → template |
| `POST` | `/ai/chat/imitate` | Reply imitating a user's style |
| `POST` | `/ai/personality/respond` | Local template reply (no model) |
| `GET` · `POST` | `/ai/personality/mode` | Active mode and mode list (GET) · change it (POST) |
| `POST` | `/ai/personality/reset` | Back to the default mode |
| `GET` | `/ai/memory/:jid` | A user's reputation and behaviour |
| `POST` | `/ai/memory/:jid/update` | Record a message against their reputation |
| `GET` | `/ai/memory/toxic` | Users with the worst reputation |
| | **Images** | |
| `POST` | `/imagefx/lego` | LEGO-style mosaic |
| `POST` | `/search/image` | Search for and download an image |
| `POST` | `/search/images` | Search and return only the URLs |
| `POST` | `/vision/removebg` | Remove the background (isnetis) |
| `POST` | `/vision/toanime` | Convert to anime style (AnimeGANv2) |
| `POST` | `/vision/upscale` | Upscale x2 or x4 with Anime4K (no model) |
| | **Delivery** | |
| `POST` | `/messages/track` | Track outgoing message IDs |
| `POST` | `/messages/ack` | Batch-update delivery status |
| `GET` | `/messages/pending` | Messages without delivery confirmation |
| `POST` | `/outbox/enqueue` | Queue a send BEFORE dispatching it, with its payload |
| `GET` | `/outbox/unsent` | What stayed queued without going out — to replay at startup |
| `POST` | `/outbox/sent` | Mark as genuinely sent (frees the payload) |
| `POST` | `/outbox/retry` | Add a retry (dead-letter after 3) |
| | **Sub-bots** | |
| `POST` | `/subbots/register` | Register a new sub-bot |
| `GET` | `/subbots` | List sub-bots |
| `GET` · `DELETE` | `/subbots/:id` | A sub-bot's status |
| `PUT` | `/subbots/:id/state` | Change its state |
| `POST` | `/subbots/:id/heartbeat` | A sub-bot's heartbeat |
| `POST` | `/subbots/:id/messages` | Add messages to its quota |
| `POST` | `/subbots/:id/errors` | Record an error |
| `GET` | `/subbots/can-create` | Whether there is room for another |
| `GET` | `/subbots/config` | Configuration, with hot reload |
| `GET` | `/subbots/stats` | Sub-bot totals |
| `POST` | `/subbots/cleanup` | Clean up the ones left hanging |
| | **Status** | |
| `GET` | `/health` | General status + active sessions + platform |
| `GET` | `/health/live` | Liveness (Docker / K8s) |
| `GET` | `/health/ready` | Readiness |
| `GET` | `/metrics` | Atomic counters (writes, reads, bytes) |
| `GET` | `/analytics` | Aggregated dashboard |
| `POST` | `/stats/bump` | Add to the bot's counters |
| `GET` | `/stats/counters` | Accumulated counters |
| `GET` | `/stats/top-commands` | Most-used commands |

</details>

### QR-free recovery flow

```
Bot starts → verifyAndReport(authDir)
  → creds.json corrupted detected via Curve25519 publicFromPrivate
  → _restoreCredsFromRust() → GET /sessions/backup (Rust)
    → Rust tries: current file → snapshot #1 → ... → snapshot #10
    → first valid JSON returned
  → TypeScript re-verifies backup with Curve25519
  → atomic write: creds.json.tmp → rename → creds.json
  → bot continues — no QR needed
```

---

## Project Structure

```
WinsiBot/
├── src/                              # TypeScript — main bot
│   ├── config.ts                     # Environment variables, validated by hand
│   ├── index.ts                      # Entry point
│   ├── supervisor.ts                 # Restarts the bot if it crashes or hangs (external watchdog)
│   ├── types/
│   │   └── index.d.ts                # Global types (Command, UserData, etc.)
│   ├── core/
│   │   ├── socket.ts                 # WhatsApp WebSocket connection
│   │   ├── handler.ts                # Message dispatcher → commands (semaphore with bounded wait)
│   │   ├── dedup.ts                  # Drops re-delivered duplicates (per instance, survives restarts)
│   │   ├── loadShedding.ts           # Degrades on event loop lag — never sheds moderation or admin
│   │   ├── groupCache.ts             # Canonical groupMetadata cache (TTL + debounce/coalescing)
│   │   ├── store.ts                  # Contacts and chats (contacts.aof, only what changed)
│   │   ├── persistence.ts            # Persistence (users/groups/rpg.aof, strenor logs)
│   │   ├── lid_mapper.ts             # @lid ↔ real number resolution
│   │   ├── logger.ts                 # Pino logger
│   │   └── events/
│   │       ├── index.ts              # UserData, GroupConfig, clans, global helpers
│   │       ├── xp.ts                 # XP / level system
│   │       ├── welcome.ts            # Welcome / farewell
│   │       ├── antispam.ts           # Spam detection
│   │       ├── antilink.ts           # Link filter
│   │       ├── antidelete.ts         # Deleted message forwarding
│   │       └── anticall.ts           # Call blocking
│   ├── lib/
│   │   ├── whatsapp/                 # The sealed session, sending, who a command targets, masked numbers
│   │   ├── media/                    # Stickers, cards, audio, downloads (yt-dlp, ffmpeg)
│   │   ├── games/                    # RPG, economy, arena, dungeon, raid, poker, trivia…
│   │   ├── ai/                       # Cosxamix, the cloud AI, translation, text to speech
│   │   ├── api/                      # The client of the Rust Session API
│   │   ├── storage/                  # Storage: strenor, CBOR, MessagePack, caches
│   │   └── util/                     # The web client, languages, dates, platform, console
│   ├── plugins/
│   │   ├── commands/                 # 200+ commands organized by category
│   │   ├── middlewares/              # Auth, anti-spam, cooldown, rate limit
│   │   └── webhooks/                 # HTTP receiver
│   └── dashboard/                    # Web panel backend (our own router on node:http + WebSocket)
│       ├── server.ts                 # API + WS + web/dist static files
│       ├── auth.ts                   # WhatsApp-linked login (#login <code>)
│       └── routes/                   # /api/subbots, /api/groups, /api/admin
├── tests/                            # The bot's tests (vitest): `npm test`
├── scripts/                          # Install, manage, measure
├── crates/cluster/                   # Our own storage engine (LSM)
├── crates/session-api/               # Session API (Rust) — workspace in the root Cargo.toml
│   ├── ada/                          # The parts proven in Ada/SPARK
│   ├── native/                       # Kernels in C and Zig (`native` feature, the one in releases)
│   │   ├── anime4k.c · anime4k.zig   # #upscale
│   │   ├── conv.zig                  # The networks: matrix product and Winograd
│   │   ├── jpeg.c · jpeg.zig         # Writing JPEG: Huffman in C; color and DCT in Zig
│   │   ├── jpeg_decode.zig           # Reading JPEG: inverse DCT, chroma and color
│   │   ├── inflate.c · png.zig       # Reading PNG: inflate in C, filters in Zig
│   │   ├── raster.c · raster.zig     # Compositing the cards
│   │   └── resize.zig                # Resizing
│   ├── assets/                       # Phrases and command catalog, embedded in the binary
│   └── src/
│       ├── main.rs                   # Startup, routes and graceful shutdown
│       ├── routes.rs                 # The session handlers and the shared state
│       ├── tasks.rs                  # Background tasks: snapshots, cleanups, watchdog
│       ├── http/                     # Our own HTTP/1.1 server and client, the API key
│       ├── session/                  # SQLite, snapshots, sealing, Bad MAC, sub-bots, pseudonyms
│       ├── guard/                    # Antiban, per-person limits, anti-theft, masked numbers
│       ├── ai/                       # Classifier, personality, memory, conversations
│       ├── media/                    # PNG, JPEG, GIF, SVG, fonts, stickers, Anime4K
│       ├── nn/                       # Neural networks: ONNX reader and convolutions (Winograd)
│       ├── games/                    # Economy (Ada/SPARK), amounts, arena simulator
│       └── util/                     # Logging, dates, base64, threads, concurrent map
├── web/                               # Web panel — React + Vite + Tailwind + TanStack
│   └── src/routes/                   # login, subbots, groups, admin (TanStack Router)
├── docs/
│   ├── commands.md                   # Full command reference (ES)
│   └── commands.en.md                # Full command reference (EN)
├── .env.example
├── crates/session-api/.env.example   # Session API template
└── package.json
```

---

## Troubleshooting

<details>
<summary><b>Bot not responding to messages</b></summary>

1. Check connection: `npm run manage:status`
2. Look for Bad MAC errors in the terminal (auto-handled per group in v8.2.1)
3. Run: `npm run manage:reset-signal`
4. If the issue persists: `npm run manage:repair`

</details>

<details>
<summary><b>Repeated "Bad MAC" in terminal</b></summary>

From v8.2.1, Bad MAC is handled **per group** — one group flooding Bad MACs no longer triggers a global reconnect. The bot auto-detects the threshold (5 MACs in 30s per group) and clears only that group's Signal session.

To force a manual clear:

```bash
npm run manage:reset-signal
```

</details>

<details>
<summary><b>"auth dir missing" or "creds.json corrupt"</b></summary>

From v8.2.1, the bot attempts automatic QR-free recovery from Rust snapshots at startup. If that fails:

```bash
npm run manage:repair
# If no backup is available:
npm run manage:reset-qr
```

</details>

<details>
<summary><b>Bot restarts every few hours</b></summary>

Since v8.4.0 this may be the **supervisor** (`src/supervisor.ts`) working as intended: it restarts the bot if it crashes (non-zero exit code) or if `GET /watchdog/status` shows the event loop hung without a heartbeat for a while. This is intentional — it lets the bot self-heal without manual intervention.

If the restart doesn't seem justified, check the watchdog state via `GET /watchdog/status`: the supervisor restarts when the Session API reports the bot stopped sending heartbeats. To rule out the supervisor, start without it using `npm run start:unsupervised`.

</details>

<details>
<summary><b>Error 440 — "Replaced by another instance"</b></summary>

WhatsApp Web is open in a browser with the same number. Close all web sessions and wait 60 seconds. The bot reconnects automatically with no retry limit (v8.2.1).

</details>

<details>
<summary><b><code>npm run rust:build</code> fails on Windows</b></summary>

```bash
rustup update stable
```

On Windows you also need **Visual Studio Build Tools** (MSVC). Download them from the Visual Studio Installer selecting "Desktop development with C++".

</details>

<details>
<summary><b>The AI answers generic phrases / falls back to cloud</b></summary>

First, who answered: every Cosxamix answer leaves a `generado ... ms=...` line in `data/cosxamix/cosxamix.log`. If it isn't there:

- **Just started:** Cosxamix takes ~45 s to load the 3B; until the console says `Cosxamix listo`, the rest of the cascade answers.
- **Missing binary or model:** the console says so at startup (`Cosxamix: falta ...`) with the command that fixes it: `npm run cosxamix:fetch` or `npm run cosxamix:model`.
- **`OLLAMA_MODEL` doesn't match** a downloaded model: the bot doesn't start Cosxamix and says which one is missing.
- **With Ollama:** `ollama serve` and `ollama pull llama3.2:3b`.

If no AI answers, the bot uses its **local template engine** — 489 phrases across 12 modes, honouring the group's mode and avoiding recent repeats.

</details>

---

## FAQ

<details>
<summary><b>Can I use the bot with multiple numbers?</b></summary>

Yes, via the **JadiBot** system (`!jadibot`). Each sub-bot has its own independent session.

</details>

<details>
<summary><b>How many groups can it handle?</b></summary>

There's no artificial group limit in the code. The Rust rate limiter and per-group Bad MAC tracker use `HashMap`/`DashMap` structures designed for high cardinality, with automatic cleanup every 5,000 calls — the real ceiling depends on the machine's resources (RAM/CPU), not a fixed counter.

</details>

<details>
<summary><b>How often should I back up?</b></summary>

The Session API keeps a copy of `creds` on every change and the last **10 snapshots**, and `creds.cbor.bak` keeps the previous version alongside. A full backup of `auth/` is done by hand with `npm run manage:backup`, which keeps the 5 most recent.

</details>

<details>
<summary><b>Does it work with WhatsApp Business?</b></summary>

Yes. Delivery tracking also works with Business. However, features like catalogs or buttons from the official Business API are not available.

</details>

<details>
<summary><b>Is user data lost on restart?</b></summary>

No. `core/persistence.ts` stores everything under `data/`: users in `users.aof` and groups in `groups.aof` (`strenor` append-only logs where only what changed gets written), and inventories and clans in `rpg.aof`. It loads automatically at startup. To view or back up the user table in readable form: `npm run users:export`.

</details>

<details>
<summary><b>What does @brashkie/signalis-core do?</b></summary>

It is a Rust-powered NAPI library exposing cryptographic primitives to Node.js: Curve25519, Ed25519, HKDF, AES-GCM, HMAC, SHA-256. WinsiBot uses it to verify that every key pair in `creds.json` is internally consistent (`publicFromPrivate(priv) === stored_pub`) before Baileys loads them — catching corruption before it causes Bad MAC errors at runtime.

</details>

---

## Security

> ⚠️ The `auth/` folder contains the private keys of your WhatsApp account. **Never include it in commits.**

- Use long random API keys (`openssl rand -hex 32`)
- The webhook receiver only listens on `127.0.0.1` by default
- All Session API routes require the API key in a header
- The webhook validates HMAC-SHA256 on every request
- Backups include SHA-256 checksum verification
- `creds.json` key pairs verified with Curve25519 at every startup
- `auth/` is in `.gitignore` — never expose it

---

## License

**GPL-3.0-or-later** — see [LICENSE](LICENSE)

<div align="center">

---

Built with care by **[Brashkie](https://github.com/Brashkie)** · Hepein Oficial

<img src="https://capsule-render.vercel.app/api?type=waving&color=0:6C63FF,100:00C9FF&height=80&section=footer" width="100%"/>

</div>

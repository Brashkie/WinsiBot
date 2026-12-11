// Los módulos viven en la lib (src/lib.rs) para que benches y tests puedan
// importarlos; el binario los reutiliza desde ahí.
use winsibot_session_api::ai::ai_chat;
use winsibot_session_api::ai::conversations;
use winsibot_session_api::ai::nlp;
use winsibot_session_api::ai::personality;
use winsibot_session_api::ai::user_memory;
use winsibot_session_api::analytics;
use winsibot_session_api::config;
use winsibot_session_api::guard::antiban;
use winsibot_session_api::guard::rate_limiter;
use winsibot_session_api::http::auth;
use winsibot_session_api::media::animation;
use winsibot_session_api::media::imagefx;
use winsibot_session_api::media::imagesearch;
use winsibot_session_api::media::render;
use winsibot_session_api::media::sticker;
use winsibot_session_api::media::vision;
use winsibot_session_api::metrics;
use winsibot_session_api::routes;
use winsibot_session_api::session::bad_mac;
use winsibot_session_api::session::db;
use winsibot_session_api::session::lock_manager;
use winsibot_session_api::session::session_id;
use winsibot_session_api::session::snapshot;
use winsibot_session_api::session::subbots;
use winsibot_session_api::session::vault;
use winsibot_session_api::tasks;
use winsibot_session_api::util::platform;
use winsibot_session_api::watchdog;

use routes::AppState;
use std::path::Path;
use std::time::Duration;
use winsibot_session_api::http::server::{
    routing::{get, post, put},
    Router,
};

// Techo global por request — antes no había NINGÚN timeout del lado del
// servidor; un handler colgado (esperando un lock indefinidamente, una
// consulta lenta) no se cortaba nunca acá, solo del lado del cliente
// (Node.js), que sí tiene sus propios timeouts pero no libera nada de este
// proceso. 30s es generoso a propósito — no debe interferir con operaciones
// legítimas más lentas (exports a Parquet, snapshots con muchas sesiones),
// solo cortar lo que está genuinamente colgado.
const REQUEST_TIMEOUT_SECS: u64 = 30;

// ── Apagado ordenado: Ctrl+C/SIGTERM → snapshot final de todas las sesiones ──
fn al_cerrar(state: &AppState) {
    winsibot_session_api::warn!(
        "señal de apagado recibida — tomando snapshot final de todas las sesiones"
    );
    // Lo que la escritura diferida tenga en cola (mensajes observados y
    // perfiles de memoria, ver conversations.rs) se escribe antes de salir.
    {
        let db = state.conv_db.clone();
        let _ = winsibot_session_api::util::background::protegido(move || db.vaciar_pendientes());
    }

    let sessions_dir = state.sessions_dir.clone();
    // Y lo que haya quedado para después de contestar.
    winsibot_session_api::util::background::terminar_aparte(Duration::from_secs(3));
    let (ok, total) = winsibot_session_api::util::background::protegido(move || {
        let sessions = session_id::list_sessions(&sessions_dir);
        let total = sessions.len();
        let mut ok = 0u32;

        for sid in &sessions {
            if let Ok(path) = session_id::resolve(&sessions_dir, sid) {
                if snapshot::create(&path).is_ok() {
                    ok += 1;
                }
            }
        }
        (ok, total)
    })
    .unwrap_or((0, 0));

    winsibot_session_api::warn!(ok, total, "snapshot final completado — cerrando proceso");
}

/// El límite de las rutas que reciben una imagen en base64 dentro de un JSON.
/// El común es de 2 MB: hasta la 9.4.0, una foto de más de ~1,5 MB
/// fallaba en #upscale, #removebg, #toanime y LEGO antes de llegar al
/// handler. Es lo que acepta /image/sticker crudo, más el tercio del base64.
fn imagen_b64() -> winsibot_session_api::http::server::extract::DefaultBodyLimit {
    winsibot_session_api::http::server::extract::DefaultBodyLimit::max(
        sticker::MAX_ENTRADA / 3 * 4 + 4096,
    )
}

fn main() {
    // Antes de crear ningún hilo (ver background.rs).
    winsibot_session_api::util::background::preparar_cierre();

    // Log a archivo con rotación real — antes stdout se redirigía a mano a un
    // único archivo (rust_startup.log) que crecía sin límite (1.7MB y
    // subiendo tras unas horas). Ahora: un archivo nuevo por minuto, y solo
    // se conservan los últimos 20 (≈ los últimos 20 minutos) — los viejos se
    // borran solos, sin tarea de limpieza aparte. `non_blocking` además saca
    // la escritura a disco del hilo que atiende requests — antes cada línea
    // de log escribía sincrónicamente ahí mismo.
    // Rotación DIARIA, no por minuto. Con MINUTELY y 20 archivos solo quedaban
    // los últimos ~20 minutos: si el bot fallaba de madrugada y se miraba por
    // la mañana, el log ya no existía — justo cuando hace falta. Y no era un
    // problema de espacio: medido, los 20 archivos sumaban 28 líneas y 4 KB,
    // así que lo que se estaba ahorrando no existía.
    //
    // 14 días de historia, un archivo por día (fácil de encontrar: "el log del
    // martes"). Si algún día se dispara por un bucle de errores, solo crece ese
    // archivo y max_log_files sigue acotando el total.
    // Los registros propios (log.rs): consola y logs/winsibot.AAAA-MM-DD.log,
    // escrito por un hilo aparte.
    winsibot_session_api::util::log::iniciar("./logs", "winsibot", 14);

    let cfg = config::Config::load();
    let platform = platform::detect();

    winsibot_session_api::info!(
        port         = cfg.port,
        sessions_dir = %cfg.sessions_dir,
        db_path      = %cfg.db_path,
        "winsibot-session-api v{} iniciando", env!("CARGO_PKG_VERSION")
    );
    winsibot_session_api::info!(
        os = platform.os,
        arch = platform.arch,
        family = platform.family,
        cores = platform.cores,
        "plataforma detectada — {}",
        platform.summary()
    );

    // Las fuentes de las tarjetas (render.rs), en segundo plano: con el disco
    // frío, leer las ~360 de Windows tardó 3,6 s una vez (y 23 ms con el
    // disco caliente). Así no le toca esperar al primero que pide un #perfil.
    std::thread::spawn(render::cuantas_fuentes);

    // Crear directorio para la DB si no existe
    if let Some(parent) = Path::new(&cfg.db_path).parent() {
        if !parent.exists() {
            std::fs::create_dir_all(parent).expect("no se pudo crear directorio de DB");
        }
    }

    // La bóveda con las claves de la sesión (vault.rs), al lado de la base. Si
    // vault.key existe y no se puede abrir no se crea otra: se avisa, y el bot
    // no arranca la sesión en vez de perderla.
    let dir_datos = Path::new(&cfg.db_path)
        .parent()
        .unwrap_or_else(|| Path::new("."));
    match vault::iniciar(dir_datos) {
        Ok(()) => {
            let n = vault::sellar_respaldos_viejos(Path::new(&cfg.sessions_dir));
            if n > 0 {
                winsibot_session_api::info!(
                    archivos = n,
                    "bóveda: respaldos de la sesión sellados"
                );
            }
        }
        Err(e) => winsibot_session_api::error!("bóveda: {e}"),
    }

    let database = db::open(&cfg.db_path).expect("no se pudo abrir SQLite");

    // Conexión SQLite única, compartida entre conversations.rs y bad_mac.rs
    // (mismo archivo) — ver comentario al inicio de conversations.rs.
    let conv_db =
        conversations::init(&cfg.conv_db_path).expect("no se pudo abrir la DB de conversaciones");
    bad_mac::init_schema(&conv_db);
    personality::init_schema(&conv_db);
    user_memory::init_schema(&conv_db);
    // Lo guardado con números, a seudónimos: una vez (ver privacy.rs).
    conversations::migrar_a_seudonimos(&conv_db);

    let state = AppState {
        sessions_dir: cfg.sessions_dir.clone(),
        auth_dir: cfg.auth_dir.clone(),
        locks: lock_manager::LockManager::new(),
        db: database,
        conv_db: conv_db.clone(),
        bad_mac: bad_mac::BadMacTracker::new(),
        rate_limiter: rate_limiter::RateLimiter::new(),
        watchdog: watchdog::WatchdogState::new(),
        subbots: subbots::SubBotManager::new(),
        metrics: metrics::Metrics::new(),
        alert_webhook_url: cfg.alert_webhook_url.clone(),
        // Junto a la base de datos: es estado del bot, como ella, y `data/`
        // ya esta ignorado por git.
        antiban: antiban::Antiban::cargar(
            &Path::new(&cfg.db_path)
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join("antiban.json"),
            antiban::Politica::desde_entorno(),
        ),
    };

    // Hidratar reincidencia de Bad MAC desde el historial persistido (últimas
    // 24h) — así un reinicio de Rust no resetea la escalada de cooldown de
    // un grupo que ya venía siendo problemático.
    for (jid, lifetime_clears) in bad_mac::recent_clear_counts(&conv_db, 24) {
        state.bad_mac.seed(&jid, lifetime_clears);
    }

    // Tareas de fondo: auto-snapshot, limpieza de mensajes/subbots, watchdog
    tasks::start(state.clone());

    // Rutas públicas (sin API key)
    let public = Router::new()
        .route("/health", get(routes::health))
        .route("/health/live", get(routes::liveness))
        .route("/health/ready", get(routes::readiness));

    // Rutas protegidas por API key
    let protected = Router::new()
        // ─── Sesión ───────────────────────────────────────────────────────────
        .route("/write", post(routes::write))
        .route("/read", get(routes::read))
        .route("/snapshot", post(routes::snapshot_route))
        .route("/recover", post(routes::recover))
        .route("/healthy", get(routes::is_healthy))
        .route("/sessions", get(routes::list_sessions))
        .route(
            "/sessions/signal/clear",
            post(routes::clear_signal_sessions),
        )
        .route("/sessions/backup", get(routes::read_backup))
        // La clave con la que el bot sella auth/ (vault.rs).
        .route("/vault/auth", get(routes::vault_auth))
        // ─── NLP fast-path ───────────────────────────────────────────────────
        .route("/nlp/fast", post(nlp::nlp_fast))
        // Clasificar, observar y la memoria del remitente en UN viaje: lo que el
        // bot pide por cada mensaje de grupo (ver ingest.rs).
        .route(
            "/msg/ingest",
            post(winsibot_session_api::ai::ingest::ingest),
        )
        // Lo mismo en lote: los mensajes que llegan en el mismo turno del bot.
        .route(
            "/msg/ingest/batch",
            post(winsibot_session_api::ai::ingest::ingest_lote),
        )
        // #simular: miles de peleas contra la CPU de #arena, en todos los núcleos (ver arena.rs).
        .route(
            "/arena/simular",
            post(winsibot_session_api::games::arena::simular_handler),
        )
        // ─── AI conversations (SQLite) ────────────────────────────────────────
        .route("/ai/learn", post(conversations::ai_learn))
        .route("/ai/context/:sender", get(conversations::ai_context))
        .route("/ai/observe", post(conversations::ai_observe))
        .route(
            "/ai/profile/:jid",
            get(conversations::ai_profile).delete(conversations::ai_delete_profile),
        )
        .route("/ai/group-style/:gjid", get(conversations::ai_group_style))
        // "¿Qué me perdí?": lo que se dijo en el grupo, y un resumen sin
        // personalidad (ver conversations.rs y ai_chat.rs).
        .route(
            "/ai/group/recent/:gjid",
            post(conversations::ai_group_recent),
        )
        // Quién escribe cuánto en el grupo (#actividad, #fantasmas).
        .route(
            "/ai/group/activity/:gjid",
            post(conversations::ai_group_activity),
        )
        .route("/ai/summarize", post(ai_chat::summarize))
        // El teléfono descompuesto: un giro desde UN fragmento, o un título.
        .route("/ai/story", post(ai_chat::story))
        .route("/ai/corpus/stats", get(conversations::ai_corpus_stats))
        // Portados de Python en la 8.11.0 (ver imagefx.rs e imagesearch.rs).
        .route("/imagefx/lego", post(imagefx::lego).layer(imagen_b64()))
        // Una imagen a sticker WebP, sin sharp (ver sticker.rs).
        .route("/image/sticker", sticker::ruta())
        // SVG a imagen, y convertir o redimensionar una (ver render.rs).
        .route("/image/svg", render::ruta_svg())
        .route("/image/convert", render::ruta_convert())
        // Un GIF o WebP animado a MJPEG, para #toimg (ver animation.rs).
        .route("/image/mjpeg", animation::ruta_mjpeg())
        .route("/search/image", post(imagesearch::search_image))
        .route("/search/images", post(imagesearch::search_images))
        // Portados de Python en la 8.11.0: personalidad, reputacion y la IA
        // de verdad (ver personality.rs, user_memory.rs y ai_chat.rs).
        .route("/ai/personality/respond", post(personality::respond))
        .route(
            "/ai/personality/mode",
            get(personality::mode_get).post(personality::mode_set),
        )
        .route("/ai/personality/reset", post(personality::mode_reset))
        .route("/ai/memory/toxic", get(user_memory::toxic))
        .route("/ai/memory/:jid", get(user_memory::get))
        .route("/ai/memory/:jid/update", post(user_memory::update))
        .route("/ai/chat/respond", post(ai_chat::respond))
        .route("/ai/chat/imitate", post(ai_chat::imitate))
        // Modelos de imagen con ONNX Runtime (ver vision.rs). Portados de
        // Python: dos de los tres comandos de anime ni siquiera usaban torch.
        .route(
            "/vision/removebg",
            post(vision::removebg).layer(imagen_b64()),
        )
        .route("/vision/toanime", post(vision::toanime).layer(imagen_b64()))
        .route(
            "/vision/upscale",
            post(vision::upscale_handler).layer(imagen_b64()),
        )
        // ─── Bad MAC per-group tracker ────────────────────────────────────────
        .route("/badmac/report", post(bad_mac::report_bad_mac))
        // ─── Economía: mover un saldo a otro, en Ada/SPARK (ver ledger.rs) ─────
        .route(
            "/economy/move",
            post(winsibot_session_api::games::ledger::move_handler),
        )
        .route(
            "/economy/apply",
            post(winsibot_session_api::games::ledger::apply_handler),
        )
        // ─── Antirrobo de grupos: la decisión, en Ada/SPARK (ver group_guard.rs)
        .route(
            "/group/guard/decide",
            post(winsibot_session_api::guard::group_guard::decide),
        )
        // ─── Ritmo de salida por cuenta (ver antiban.rs) ──────────────────────
        .route("/antiban/permit", post(antiban::permit))
        .route("/antiban/report", post(antiban::report))
        .route("/antiban/paired", post(antiban::paired))
        .route("/antiban/numero", post(antiban::numero))
        .route("/antiban/mature", post(antiban::mature))
        .route("/antiban/status", get(antiban::status))
        // ─── Rate limiter per-sender ──────────────────────────────────────────
        .route("/rate/check", post(rate_limiter::rate_check))
        .route("/spam/check", post(rate_limiter::spam_check))
        // ─── Watchdog — heartbeat desde Node.js ────────────────────────────────
        .route("/watchdog/ping", post(watchdog::ping))
        .route("/watchdog/status", get(watchdog::status))
        // ─── Métricas internas y dashboard agregado ───────────────────────────
        .route("/metrics", get(metrics::get_metrics))
        .route("/analytics", get(analytics::analytics))
        // ─── Message delivery tracking ────────────────────────────────────────
        .route("/messages/track", post(routes::messages_track))
        .route("/messages/ack", post(routes::messages_ack))
        .route("/messages/pending", get(routes::messages_pending))
        .route("/outbox/enqueue", post(routes::outbox_enqueue))
        .route("/outbox/unsent", get(routes::outbox_unsent))
        .route("/outbox/sent", post(routes::outbox_sent))
        .route("/outbox/retry", post(routes::outbox_retry))
        .route("/stats/bump", post(routes::stats_bump))
        .route("/stats/counters", get(routes::stats_counters))
        .route("/stats/top-commands", get(routes::stats_top_commands))
        // ─── Sub-bots (100 cap, ShardMap, quota, cooldown) ─────────────────────
        .route("/subbots/register", post(subbots::register))
        .route("/subbots/stats", get(subbots::stats))
        .route("/subbots/can-create", get(subbots::can_create))
        .route("/subbots/cleanup", post(subbots::cleanup))
        .route("/subbots", get(subbots::list_all))
        .route(
            "/subbots/config",
            get(subbots::get_config).patch(subbots::patch_config),
        )
        .route(
            "/subbots/:id",
            get(subbots::get_one).delete(subbots::unregister),
        )
        .route("/subbots/:id/state", put(subbots::update_state))
        .route("/subbots/:id/heartbeat", post(subbots::heartbeat))
        .route("/subbots/:id/messages", post(subbots::inc_messages))
        .route("/subbots/:id/errors", post(subbots::inc_errors))
        .proteger(auth::require_api_key(cfg.api_key.clone()));

    let shutdown_state = state.clone();

    let metricas = state.clone();
    let app = Router::new()
        .merge(public)
        .merge(protected)
        .with_state(state)
        // El techo de cada pedido: pasado, contesta 408 y suelta el handler.
        // Hasta la 9.5 lo ponía tower-http, y después un middleware de axum.
        .tope(Duration::from_secs(REQUEST_TIMEOUT_SECS))
        // Las respuestas que no son 2xx se cuentan en las métricas.
        .al_responder(move |estado| {
            if !estado.is_success() {
                metricas.metrics.inc_error();
            }
        });

    // Solo loopback — el API lo consume Node.js en la misma máquina. Enlazar a
    // 0.0.0.0 ata el bind a TODAS las interfaces, incluida la virtual de WSL2
    // (vEthernet), que puede chocar con reservas de puerto internas de WSL/Hyper-V
    // y producir AddrInUse aunque ningún proceso visible tenga el puerto.
    let addr = format!("127.0.0.1:{}", cfg.port);
    winsibot_session_api::info!("escuchando en http://{}", addr);

    let escucha = std::net::TcpListener::bind(&addr).unwrap();
    std::thread::spawn(move || winsibot_session_api::http::server::serve(escucha, app));

    winsibot_session_api::util::background::esperar_cierre();
    al_cerrar(&shutdown_state);
}

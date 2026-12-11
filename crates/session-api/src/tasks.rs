/// tasks.rs — Tareas de fondo, lanzadas desde main().
///
///  - auto_snapshot  : cada 5 min toma snapshot de todas las sesiones activas.
///  - cleanup_msgs   : cada 30 min elimina del outbox mensajes de más de 7 días.
///  - cleanup_bots   : cada 10 min elimina subbots muertos/inactivos (>5 min).
///  - cleanup_badmac : cada 30 min libera memoria de grupos Bad MAC inactivos
///    sin historial de clears (>1h sin actividad).
///  - watchdog_check : cada 60 s registra advertencia si Node.js no responde.
///  - podar_conversaciones : cada hora borra los mensajes de más de
///    CONV_RETENCION_DIAS (365 por defecto; ver conversations.rs).
use std::time::{Duration, Instant};

use crate::alerts;
use crate::routes::AppState;
use crate::session::db;
use crate::session::session_id;
use crate::session::snapshot;
use crate::util::background::{protegido, repetir};

const SNAP_INTERVAL_SECS: u64 = 300; // 5 min
const CLEANUP_MSG_SECS: u64 = 1_800; // 30 min
const CLEANUP_BOT_SECS: u64 = 600; // 10 min
const CLEANUP_BADMAC_SECS: u64 = 1_800; // 30 min
const BADMAC_INACTIVE_SECS: u64 = 3_600; // 1h sin actividad → elegible para liberar
const WATCHDOG_CHECK_SECS: u64 = 60; // 1 min

/// Cuánto esperar después de arrancar para la primera poda: una base de años
/// puede tener millones de filas para borrar, y eso no tiene por qué competir
/// con el arranque.
const PRIMERA_PODA_SECS: u64 = 60;
const PODA_SECS: u64 = 3_600;

/// Tres hilos: el que vacía la escritura diferida, que no puede esperar a
/// nadie; el del watchdog, que cuando avisa sale a la red; y el del resto, que
/// mira cada tanto a cuál le toca.
pub fn start(state: AppState) {
    let s = state.clone();
    hilo("vaciar", move || {
        repetir(Duration::from_secs(1), || vaciar_conversaciones(&s))
    });
    let s = state.clone();
    hilo("watchdog", move || {
        // Vivo al iniciar, para no alertar en la primera vuelta.
        let mut vivo = true;
        repetir(Duration::from_secs(WATCHDOG_CHECK_SECS), || {
            vivo = watchdog_check(&s, vivo);
        })
    });
    hilo("tareas", move || {
        let dias = crate::ai::conversations::retencion_dias();
        let podar = move |s: &AppState| podar_conversaciones(s, dias);
        type Tarea<'a> = (u64, &'a dyn Fn(&AppState));
        let tareas: [Tarea; 6] = [
            (60, &guardar_antiban),
            (SNAP_INTERVAL_SECS, &auto_snapshot),
            (CLEANUP_BOT_SECS, &cleanup_bots),
            (CLEANUP_MSG_SECS, &cleanup_msgs),
            (CLEANUP_BADMAC_SECS, &cleanup_badmac),
            (PODA_SECS, &podar),
        ];
        let ahora = Instant::now();
        let mut toca: Vec<Instant> = tareas
            .iter()
            .map(|(cada, _)| ahora + Duration::from_secs(*cada))
            .collect();
        toca[5] = ahora + Duration::from_secs(PRIMERA_PODA_SECS);
        repetir(Duration::from_secs(5), || {
            for ((cada, f), t) in tareas.iter().zip(&mut toca) {
                if Instant::now() >= *t {
                    *t = Instant::now() + Duration::from_secs(*cada);
                    if let Err(e) = protegido(|| f(&state)) {
                        crate::error!(error = %e, "falló una tarea periódica");
                    }
                }
            }
        })
    });
}

fn hilo(nombre: &str, f: impl FnOnce() + Send + 'static) {
    let r = std::thread::Builder::new().name(nombre.into()).spawn(f);
    if let Err(e) = r {
        crate::error!(error = %e, "no se pudo crear el hilo {nombre}");
    }
}

/// Escribe cada segundo lo que la escritura diferida de conversations.rs
/// tenga en cola —mensajes observados y perfiles de memoria— en UNA
/// transacción. Si no hay nada, no toca la base.
fn vaciar_conversaciones(state: &AppState) {
    if state.conv_db.hay_pendientes() {
        state.conv_db.vaciar_pendientes();
    }
}

/// Borra los mensajes que pasaron la retención.
fn podar_conversaciones(state: &AppState, dias: i64) {
    if dias == 0 {
        return;
    }
    let corte = crate::util::clock::Utc::now().timestamp_millis() - dias * 86_400_000;
    let n = crate::ai::conversations::podar(&state.conv_db, corte);
    if n > 0 {
        crate::info!(
            borrados = n,
            dias,
            "conversaciones: mensajes vencidos borrados"
        );
    }
}

/// Guarda el estado del antiban cada minuto, si cambio. Un reinicio pierde
/// como mucho un minuto de envios contados, y no puede saltarse el tope del
/// calentamiento reiniciando, que es lo que importa.
fn guardar_antiban(state: &AppState) {
    if state.antiban.hay_cambios() {
        state.antiban.guardar();
    }
}

fn auto_snapshot(state: &AppState) {
    let sessions = session_id::list_sessions(&state.sessions_dir);
    let total = sessions.len();
    let mut ok = 0u32;
    for sid in &sessions {
        if let Ok(path) = session_id::resolve(&state.sessions_dir, sid) {
            if snapshot::create(&path).is_ok() {
                state.metrics.inc_snapshot_auto();
                ok += 1;
            }
        }
    }
    if total > 0 {
        crate::info!(ok, total, "auto-snapshot completado");
    }
}

fn cleanup_msgs(state: &AppState) {
    match db::cleanup(&state.db, 7) {
        Ok(n) if n > 0 => {
            crate::info!(deleted = n, "outbox: registros antiguos eliminados (tarea)")
        }
        Err(e) => crate::warn!(error = %e, "cleanup_msgs: error de DB"),
        _ => {}
    }
}

fn cleanup_bots(state: &AppState) {
    let removed = state.subbots.cleanup_dead(300);
    if removed > 0 {
        crate::info!(removed, "subbots inactivos eliminados (tarea)");
    }
}

fn cleanup_badmac(state: &AppState) {
    let removed = state.bad_mac.cleanup(BADMAC_INACTIVE_SECS);
    if removed > 0 {
        crate::info!(
            removed,
            "bad_mac: grupos inactivos liberados de memoria (tarea)"
        );
    }
}

/// Avisa cuando Node.js deja de responder o vuelve. Devuelve si está vivo.
fn watchdog_check(state: &AppState, was_alive: bool) -> bool {
    let st = state.watchdog.status();
    let alive = st["alive"].as_bool().unwrap_or(true);
    if !alive && was_alive {
        // Transición vivo → muerto
        let secs = st["lastPingSecs"].as_u64().unwrap_or(0);
        crate::warn!(
            secs_without_ping = secs,
            "WATCHDOG MUERTO — Node.js sin respuesta"
        );
        let detail = serde_json::json!({ "lastPingSecs": secs }).to_string();
        let _ = db::audit_log(&state.db, "watchdog", "death", Some(&detail));
        alerts::fire(
            state,
            &format!("🔴 WinsiBot: Node.js dejó de responder ({secs}s sin ping)"),
        );
    } else if alive && !was_alive {
        // Transición muerto → vivo
        crate::info!("watchdog: Node.js volvió a responder");
        let _ = db::audit_log(&state.db, "watchdog", "recovered", None);
        alerts::fire(state, "🟢 WinsiBot: Node.js volvió a responder");
    }
    alive
}

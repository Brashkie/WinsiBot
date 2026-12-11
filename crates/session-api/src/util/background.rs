// SPDX-License-Identifier: GPL-3.0-or-later
//! Trabajo fuera del pedido, sin tokio.
//!
//! Hasta la 9.5 la API corría sobre un runtime asíncrono (tokio, con mio,
//! parking_lot, socket2…) para atender una docena de conexiones de un solo
//! cliente en la misma máquina; y como todo lo que hace es leer la base o
//! trabajar una imagen, cada pedido terminaba igual en un hilo aparte. Ahora
//! cada conexión es un hilo (ver server.rs) y el código es directo. Lo que
//! queda acá:
//!
//! - [`protegido`]: correr algo y que un pánico sea un error de ese pedido.
//! - [`aparte`]: dejar algo para después de contestar, en orden, en un hilo.
//! - [`esperar_cierre`]: Ctrl+C, SIGTERM o cerrar la ventana.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Corre `f`; si entra en pánico, `Err` con el mensaje en vez de llevarse el
/// hilo.
pub fn protegido<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(f)).map_err(|e| {
        e.downcast_ref::<&str>()
            .map(|s| (*s).to_string())
            .or_else(|| e.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "falló sin decir por qué".into())
    })
}

type Trabajo = Box<dyn FnOnce() + Send>;

fn cola() -> &'static Mutex<Sender<Trabajo>> {
    static COLA: OnceLock<Mutex<Sender<Trabajo>>> = OnceLock::new();
    COLA.get_or_init(|| {
        let (enviar, recibir) = channel::<Trabajo>();
        let hilo = std::thread::Builder::new().name("aparte".into());
        let r = hilo.spawn(move || {
            for t in recibir {
                if let Err(e) = protegido(t) {
                    crate::error!(error = %e, "falló un trabajo de fondo");
                }
            }
        });
        if let Err(e) = r {
            crate::error!(error = %e, "sin hilo para los trabajos de fondo");
        }
        Mutex::new(enviar)
    })
}

/// Deja `f` para un hilo aparte, que hace de a uno y en orden. Es para
/// escrituras cortas que no tienen que demorar la respuesta; algo largo lleva
/// su propio hilo.
pub fn aparte(f: impl FnOnce() + Send + 'static) {
    let r = cola()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .send(Box::new(f));
    if let Err(e) = r {
        // Sin el hilo (no se pudo crear), acá mismo.
        (e.0)();
    }
}

/// Espera a que termine todo lo que se dejó hasta ahora, hasta `tope`.
pub fn terminar_aparte(tope: Duration) -> bool {
    let (listo, esperar) = channel();
    aparte(move || {
        let _ = listo.send(());
    });
    esperar.recv_timeout(tope).is_ok()
}

/// Cada `cada`, `f`, para siempre, en el hilo que llama: la próxima se cuenta
/// desde que termina la anterior.
pub fn repetir(cada: Duration, mut f: impl FnMut()) -> ! {
    loop {
        std::thread::sleep(cada);
        if let Err(e) = protegido(&mut f) {
            crate::error!(error = %e, "falló una tarea periódica");
        }
    }
}

// ── El cierre ────────────────────────────────────────────────────────────────

/// Se prepara para recibir la señal de cierre. En Unix hay que llamarla antes
/// de crear ningún hilo: todos heredan que la señal la espera uno solo.
pub fn preparar_cierre() {
    so::preparar();
}

/// Espera a que pidan cerrar el proceso.
pub fn esperar_cierre() {
    so::esperar();
}

#[cfg(windows)]
mod so {
    use std::sync::{Condvar, Mutex};
    use std::time::Duration;

    static PEDIDO: Mutex<bool> = Mutex::new(false);
    static AVISO: Condvar = Condvar::new();

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(f: Option<unsafe extern "system" fn(u32) -> i32>, si: i32) -> i32;
    }

    /// La llama Windows en un hilo suyo.
    unsafe extern "system" fn al_cerrar(evento: u32) -> i32 {
        *PEDIDO.lock().unwrap_or_else(|e| e.into_inner()) = true;
        AVISO.notify_all();
        // 0 y 1 son Ctrl+C y Ctrl+Break. Con los otros (cerrar la ventana,
        // apagar la PC) Windows mata el proceso apenas se vuelve de acá: se le
        // da tiempo al guardado, que cuando termina sale solo.
        if evento > 1 {
            std::thread::sleep(Duration::from_secs(5));
        }
        1
    }

    pub fn preparar() {
        // SAFETY: es una función estática, válida mientras viva el proceso.
        unsafe { SetConsoleCtrlHandler(Some(al_cerrar), 1) };
    }

    pub fn esperar() {
        let mut p = PEDIDO.lock().unwrap_or_else(|e| e.into_inner());
        while !*p {
            p = AVISO.wait(p).unwrap_or_else(|e| e.into_inner());
        }
    }
}

#[cfg(unix)]
mod so {
    /// De sobra para el `sigset_t` de Linux (128 bytes), Android y macOS.
    #[repr(C, align(16))]
    struct Senales([u64; 16]);

    unsafe extern "C" {
        fn sigemptyset(s: *mut Senales) -> i32;
        fn sigaddset(s: *mut Senales, n: i32) -> i32;
        fn pthread_sigmask(como: i32, s: *const Senales, antes: *mut Senales) -> i32;
        fn sigwait(s: *const Senales, n: *mut i32) -> i32;
    }
    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;
    const SIG_BLOCK: i32 = if cfg!(target_vendor = "apple") { 1 } else { 0 };

    fn las_de_cierre() -> Senales {
        let mut s = Senales([0; 16]);
        // SAFETY: `s` es más grande que el sigset_t de estos sistemas.
        unsafe {
            sigemptyset(&mut s);
            sigaddset(&mut s, SIGINT);
            sigaddset(&mut s, SIGTERM);
        }
        s
    }

    pub fn preparar() {
        let s = las_de_cierre();
        // SAFETY: bloquea dos señales para este hilo y los que cree.
        unsafe { pthread_sigmask(SIG_BLOCK, &s, std::ptr::null_mut()) };
    }

    pub fn esperar() {
        let s = las_de_cierre();
        let mut n = 0;
        // SAFETY: espera una de las dos, que quedaron bloqueadas en `preparar`.
        while unsafe { sigwait(&s, &mut n) } != 0 {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn un_panico_es_un_error() {
        assert_eq!(protegido(|| 5), Ok(5));
        assert_eq!(protegido(|| -> i32 { panic!("ay") }), Err("ay".into()));
        assert_eq!(
            protegido(|| -> i32 { panic!("{} y {}", 1, 2) }),
            Err("1 y 2".into())
        );
    }

    /// La señal llega a quien la espera y no mata el proceso.
    #[cfg(unix)]
    #[test]
    fn espera_la_senal_de_cierre() {
        unsafe extern "C" {
            fn pthread_self() -> usize;
            fn pthread_kill(hilo: usize, senal: i32) -> i32;
        }
        std::thread::spawn(|| {
            preparar_cierre();
            // SAFETY: se manda SIGTERM a este hilo, que la tiene bloqueada.
            assert_eq!(unsafe { pthread_kill(pthread_self(), 15) }, 0);
            esperar_cierre();
        })
        .join()
        .unwrap();
    }

    #[test]
    fn lo_de_aparte_va_en_orden_y_un_panico_no_lo_frena() {
        let v = Arc::new(Mutex::new(Vec::new()));
        for i in 0..50 {
            let v = v.clone();
            aparte(move || {
                assert!(i != 20, "a propósito");
                v.lock().unwrap().push(i);
            });
        }
        assert!(terminar_aparte(Duration::from_secs(10)));
        let espero: Vec<i32> = (0..50).filter(|i| *i != 20).collect();
        assert_eq!(*v.lock().unwrap(), espero);
    }
}

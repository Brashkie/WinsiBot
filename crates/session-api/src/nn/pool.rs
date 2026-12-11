// SPDX-License-Identifier: GPL-3.0-or-later
//! Un equipo de hilos que vive lo que dura una inferencia.
//!
//! Una red son cientos de operaciones cortas: crear los hilos para cada una
//! costaría más que muchas de ellas. Acá se crean una vez, y entre una y otra
//! esperan —primero girando unos microsegundos, después dormidos—. Al terminar
//! la inferencia no queda ninguno.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};

/// Una tarea: se llama con (índice, hilo).
type Tarea<'a> = &'a (dyn Fn(usize, usize) + Sync);

#[derive(Clone, Copy)]
struct Puntero(*const (dyn Fn(usize, usize) + Sync));
// SAFETY: `repartir` no vuelve hasta que todos los hilos soltaron la tarea.
unsafe impl Send for Puntero {}

struct Pedido {
    tarea: Option<Puntero>,
    n: usize,
    cerrar: bool,
}

pub struct Equipo {
    pedido: Mutex<Pedido>,
    hay: Condvar,
    /// Sube con cada tarea; los hilos giran mirándolo antes de dormirse.
    ronda: AtomicUsize,
    siguiente: AtomicUsize,
    trabajando: AtomicUsize,
    listo_m: Mutex<()>,
    listo: Condvar,
    fallo: AtomicBool,
    pub hilos: usize,
}

/// Cuántas vueltas girar antes de dormirse (~20 µs).
const GIROS: u32 = 2_000;

/// Corre `f` con un equipo de `hilos` (contando el que llama).
pub fn con_equipo<R>(hilos: usize, f: impl FnOnce(&Equipo) -> R) -> R {
    let hilos = hilos.max(1);
    let e = Equipo {
        pedido: Mutex::new(Pedido {
            tarea: None,
            n: 0,
            cerrar: false,
        }),
        hay: Condvar::new(),
        ronda: AtomicUsize::new(0),
        siguiente: AtomicUsize::new(0),
        trabajando: AtomicUsize::new(0),
        listo_m: Mutex::new(()),
        listo: Condvar::new(),
        fallo: AtomicBool::new(false),
        hilos,
    };
    /// Cierra el equipo aunque `f` entre en pánico: si no, `scope` esperaría
    /// para siempre a los hilos dormidos.
    struct Cierre<'a>(&'a Equipo);
    impl Drop for Cierre<'_> {
        fn drop(&mut self) {
            let mut p = self.0.pedido.lock().unwrap_or_else(|e| e.into_inner());
            p.cerrar = true;
            self.0.ronda.fetch_add(1, Ordering::Release);
            self.0.hay.notify_all();
        }
    }
    std::thread::scope(|s| {
        let cierre = Cierre(&e);
        for h in 1..hilos {
            let e = &e;
            s.spawn(move || e.ayudante(h));
        }
        let r = f(&e);
        drop(cierre);
        r
    })
}

impl Equipo {
    fn ayudante(&self, h: usize) {
        let mut vista = 0;
        loop {
            for _ in 0..GIROS {
                if self.ronda.load(Ordering::Acquire) != vista {
                    break;
                }
                std::hint::spin_loop();
            }
            let (tarea, n) = {
                let mut p = self.pedido.lock().unwrap_or_else(|e| e.into_inner());
                while self.ronda.load(Ordering::Acquire) == vista {
                    p = self.hay.wait(p).unwrap_or_else(|e| e.into_inner());
                }
                vista = self.ronda.load(Ordering::Acquire);
                if p.cerrar {
                    return;
                }
                (p.tarea, p.n)
            };
            if let Some(t) = tarea {
                // SAFETY: la tarea vive hasta que `trabajando` llega a 0, y
                // este hilo todavía no restó.
                self.trabajar(unsafe { &*t.0 }, n, h);
            }
            if self.trabajando.fetch_sub(1, Ordering::AcqRel) == 1 {
                drop(self.listo_m.lock().unwrap_or_else(|e| e.into_inner()));
                self.listo.notify_one();
            }
        }
    }

    fn trabajar(&self, f: Tarea, n: usize, h: usize) {
        let r = catch_unwind(AssertUnwindSafe(|| loop {
            let i = self.siguiente.fetch_add(1, Ordering::Relaxed);
            if i >= n {
                break;
            }
            f(i, h);
        }));
        if r.is_err() {
            self.fallo.store(true, Ordering::Release);
            self.siguiente.store(n, Ordering::Relaxed);
        }
    }

    /// Llama `f(i, hilo)` para cada `i` en `0..n`, repartido, y espera a que
    /// terminen todas. `hilo` es único entre los que corren a la vez.
    pub fn repartir(&self, n: usize, f: &(dyn Fn(usize, usize) + Sync)) {
        if n == 0 {
            return;
        }
        if self.hilos == 1 || n == 1 {
            for i in 0..n {
                f(i, 0);
            }
            return;
        }
        self.siguiente.store(0, Ordering::Relaxed);
        self.trabajando.store(self.hilos - 1, Ordering::Release);
        {
            let mut p = self.pedido.lock().unwrap_or_else(|e| e.into_inner());
            // SAFETY: solo se alarga la vida en el tipo; no se vuelve de esta
            // función hasta que nadie más usa el puntero.
            p.tarea = Some(Puntero(unsafe {
                std::mem::transmute::<Tarea<'_>, Tarea<'static>>(f)
            }));
            p.n = n;
            self.ronda.fetch_add(1, Ordering::Release);
            self.hay.notify_all();
        }
        self.trabajar(f, n, 0);
        for _ in 0..GIROS {
            if self.trabajando.load(Ordering::Acquire) == 0 {
                break;
            }
            std::hint::spin_loop();
        }
        let mut g = self.listo_m.lock().unwrap_or_else(|e| e.into_inner());
        while self.trabajando.load(Ordering::Acquire) != 0 {
            g = self.listo.wait(g).unwrap_or_else(|e| e.into_inner());
        }
        drop(g);
        assert!(
            !self.fallo.swap(false, Ordering::AcqRel),
            "falló un hilo de la red"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reparte_todo_una_sola_vez() {
        con_equipo(6, |e| {
            for ronda in 1..200 {
                let cuentas: Vec<AtomicUsize> = (0..ronda).map(|_| AtomicUsize::new(0)).collect();
                e.repartir(ronda, &|i, h| {
                    assert!(h < 6);
                    cuentas[i].fetch_add(1, Ordering::Relaxed);
                });
                assert!(cuentas.iter().all(|c| c.load(Ordering::Relaxed) == 1));
            }
        });
    }

    #[test]
    fn un_panico_llega_al_que_llama_y_no_traba() {
        let r = catch_unwind(|| {
            con_equipo(4, |e| {
                e.repartir(100, &|i, _| assert!(i != 50, "a propósito"));
            })
        });
        assert!(r.is_err());
    }
}

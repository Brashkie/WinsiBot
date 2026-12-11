// SPDX-License-Identifier: GPL-3.0-or-later
//! Las cuentas de una red convolucional.
//!
//! Los datos van en bloques de 8 canales, cada uno un plano de
//! `[alto][ancho][8]`: un vector es "los 8 canales de un píxel", y ninguna
//! operación tiene que reordenar. Los planos se comparten: juntar los canales
//! de dos tensores es hacer una lista, sin copiar nada.
//!
//! Las convoluciones de 3×3 van por Winograd F(6×6, 3×3): cada bloque de 8×8
//! de la entrada se transforma, se multiplica por los pesos transformados y
//! vuelve como 6×6 salidas, con 64 multiplicaciones donde la cuenta directa
//! hace 324. Las dilatadas también: una convolución con dilatación `d` son
//! `d×d` convoluciones comunes sobre la imagen salteada, así que solo cambia
//! cuánto se avanza al leer y al escribir un bloque.
//!
//! Los pesos transformados ocupan 7 veces lo que los originales (1,2 GB en
//! isnetis), así que no se guardan: se transforman al vuelo, y en las capas de
//! muchos canales y pocos bloques, de a un panel de 16 salidas.

use super::kernels::Kernels;
use super::pool::Equipo;
use std::cell::UnsafeCell;
use std::collections::HashMap;
use std::sync::Arc;

// ── Tensores ─────────────────────────────────────────────────────────────────

/// 8 canales de un píxel, alineados para cargarlos de una vez.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C, align(32))]
pub struct V8(pub [f32; 8]);

const CERO: V8 = V8([0.0; 8]);

type Plano = Arc<Vec<V8>>;

/// `c` canales de `h`×`w`, en planos de 8 (el último, con lo que sobre en
/// cero).
pub struct Tensor {
    pub c: usize,
    pub h: usize,
    pub w: usize,
    planos: Vec<Plano>,
}

impl Tensor {
    pub fn get(&self, c: usize, y: usize, x: usize) -> f32 {
        self.planos[c / 8][y * self.w + x].0[c % 8]
    }

    fn fila(&self, p: usize, y: usize) -> &[V8] {
        &self.planos[p][y * self.w..][..self.w]
    }

    fn leer(&self) -> Vec<Lee> {
        self.planos.iter().map(|p| Lee(p.as_ptr().cast())).collect()
    }

    /// Para escribir: los planos tienen que ser solo de este tensor.
    fn escribir(&mut self) -> Vec<Escribe> {
        self.planos
            .iter_mut()
            .map(|p| {
                let p = Arc::get_mut(p).expect("plano compartido");
                Escribe(p.as_mut_ptr().cast())
            })
            .collect()
    }

    /// Los canales de este y después los de los demás (todos menos el último
    /// con un múltiplo de 8 canales), sin copiarlos.
    pub fn juntar(partes: &[&Tensor]) -> Tensor {
        let (h, w) = (partes[0].h, partes[0].w);
        for (i, p) in partes.iter().enumerate() {
            assert!((p.h, p.w) == (h, w) && (p.c.is_multiple_of(8) || i + 1 == partes.len()));
        }
        Tensor {
            c: partes.iter().map(|p| p.c).sum(),
            h,
            w,
            planos: partes.iter().flat_map(|p| p.planos.clone()).collect(),
        }
    }
}

/// `n` vectores en cero, pedidos así al sistema (no se tocan hasta usarlos).
fn ceros(n: usize) -> Vec<V8> {
    if n == 0 {
        return Vec::new();
    }
    let l = std::alloc::Layout::array::<V8>(n).expect("tamaño");
    // SAFETY: V8 son 8 flotantes y todo en cero es válido; el Vec queda dueño
    // de la memoria, con el mismo Layout con el que la va a soltar.
    unsafe {
        let p = std::alloc::alloc_zeroed(l).cast::<V8>();
        if p.is_null() {
            std::alloc::handle_alloc_error(l);
        }
        Vec::from_raw_parts(p, n, n)
    }
}

/// `v`, o uno nuevo en su lugar si no alcanza para `n` flotantes.
fn agrandar(v: &mut Vec<V8>, n: usize) {
    if v.len() * 8 < n {
        // Primero se suelta el chico.
        *v = Vec::new();
        *v = ceros(n.div_ceil(8));
    }
}

#[derive(Clone, Copy)]
struct Lee(*const f32);
#[derive(Clone, Copy)]
struct Escribe(*mut f32);
// SAFETY: se comparten entre los hilos de una operación, que leen lo mismo y
// escriben cada uno su parte.
unsafe impl Send for Lee {}
unsafe impl Sync for Lee {}
unsafe impl Send for Escribe {}
unsafe impl Sync for Escribe {}
impl Lee {
    fn mas(self, n: usize) -> *const f32 {
        // SAFETY: quien llama se queda dentro del plano.
        unsafe { self.0.add(n) }
    }
}
impl Escribe {
    fn mas(self, n: usize) -> *mut f32 {
        // SAFETY: quien llama se queda dentro del plano.
        unsafe { self.0.add(n) }
    }
}

/// La memoria que se reutiliza entre operaciones: un borrador por hilo, los
/// pesos o la entrada transformados, y los planos que ya nadie usa, por tamaño.
pub struct Memoria {
    borradores: Vec<UnsafeCell<Vec<V8>>>,
    comun: Vec<V8>,
    libres: HashMap<usize, Vec<Plano>>,
}
// SAFETY: cada hilo toma solo el borrador de su número (ver `Equipo`).
unsafe impl Sync for Memoria {}

impl Memoria {
    pub fn new(hilos: usize) -> Self {
        Self {
            borradores: (0..hilos).map(|_| UnsafeCell::new(Vec::new())).collect(),
            comun: Vec::new(),
            libres: HashMap::new(),
        }
    }

    /// Un tensor, con lo que hubiera en memoria: la operación lo escribe todo.
    fn tensor(&mut self, c: usize, h: usize, w: usize) -> Tensor {
        let libres = self.libres.entry(h * w).or_default();
        let planos = (0..c.div_ceil(8))
            .map(|_| libres.pop().unwrap_or_else(|| Arc::new(ceros(h * w))))
            .collect();
        Tensor { c, h, w, planos }
    }

    /// Un tensor con estos valores, en orden canal, fila, columna.
    pub fn de_valores(&mut self, c: usize, h: usize, w: usize, v: &[f32]) -> Tensor {
        assert_eq!(v.len(), c * h * w);
        let mut t = self.tensor(c, h, w);
        for (p, plano) in t.planos.iter_mut().enumerate() {
            let plano = Arc::get_mut(plano).expect("recién pedido");
            plano.fill(CERO);
            for l in 0..8.min(c - p * 8) {
                let canal = &v[(p * 8 + l) * h * w..][..h * w];
                for (d, v) in plano.iter_mut().zip(canal) {
                    d.0[l] = *v;
                }
            }
        }
        t
    }

    pub fn soltar(&mut self, t: Tensor) {
        let libres = self.libres.entry(t.h * t.w).or_default();
        for mut p in t.planos {
            if Arc::get_mut(&mut p).is_some() {
                libres.push(p);
            }
        }
    }

    /// El mismo tensor si nadie más usa sus planos, o una copia.
    fn propio(&mut self, e: &Equipo, mut t: Tensor) -> Tensor {
        if t.planos.iter_mut().all(|p| Arc::get_mut(p).is_some()) {
            return t;
        }
        let mut out = self.tensor(t.c, t.h, t.w);
        por_fila(e, &mut out, |o, p, y| o.copy_from_slice(t.fila(p, y)));
        self.soltar(t);
        out
    }

    /// El borrador del hilo, de al menos `n` flotantes.
    ///
    /// SAFETY: `hilo` es el que da el `Equipo`, único entre los que corren.
    unsafe fn borrador(&self, hilo: usize, n: usize) -> *mut f32 {
        // SAFETY: nadie más toca este borrador (arriba).
        let b = unsafe { &mut *self.borradores[hilo].get() };
        agrandar(b, n);
        b.as_mut_ptr().cast()
    }
}

// ── Convolución ──────────────────────────────────────────────────────────────

/// Pesos que quedan en el archivo mapeado (quizás sin alinear).
#[derive(Clone, Copy, Debug)]
pub struct Pesos {
    ptr: *const f32,
    pub n: usize,
}
// SAFETY: memoria de solo lectura.
unsafe impl Send for Pesos {}
unsafe impl Sync for Pesos {}

impl Pesos {
    /// # Safety
    ///
    /// `b` tiene que vivir tanto como los pesos.
    pub unsafe fn de_bytes(b: &[u8]) -> Self {
        Pesos {
            ptr: b.as_ptr().cast(),
            n: b.len() / 4,
        }
    }

    pub fn en(&self, i: usize) -> f32 {
        assert!(i < self.n);
        // SAFETY: está adentro, y puede no estar alineado.
        unsafe { self.ptr.add(i).read_unaligned() }
    }
}

#[derive(Clone, Debug)]
pub struct Conv {
    pub pesos: Pesos,
    pub sesgo: Option<Pesos>,
    pub cin: usize,
    pub cout: usize,
    pub k: usize,
    pub paso: usize,
    /// Cuánto borde: arriba, a la izquierda, abajo, a la derecha.
    pub pad: [usize; 4],
    /// El borde refleja la imagen, en vez de ser cero.
    pub reflejo: bool,
    pub dil: usize,
    pub grupos: usize,
    /// La activación: max(x, alfa·x). 1 = ninguna, 0 = ReLU.
    pub alfa: f32,
}

impl Conv {
    /// El alto y el ancho de la salida; `None` si la entrada no alcanza.
    pub fn salida(&self, h: usize, w: usize) -> Option<(usize, usize)> {
        let lado = |n: usize, a: usize, b: usize| {
            Some((n + a + b).checked_sub(self.dil * (self.k - 1) + 1)? / self.paso + 1)
        };
        let [y0, x0, y1, x1] = self.pad;
        Some((lado(h, y0, y1)?, lado(w, x0, x1)?))
    }

    /// Si hay con qué hacerla.
    pub fn cubierta(&self) -> bool {
        let cuentas = self.pesos.n == self.cout * (self.cin / self.grupos) * self.k * self.k;
        let sueltos = self.grupos == self.cin && self.cin == self.cout;
        cuentas
            && if self.grupos > 1 {
                sueltos && self.dil == 1 && self.paso == 1
            } else if self.k == 1 {
                self.pad == [0; 4]
            } else {
                self.dil == 1 || self.winograd()
            }
    }

    fn winograd(&self) -> bool {
        self.k == 3 && self.paso == 1
    }

    /// Los sesgos, completados con ceros hasta un múltiplo de 16.
    fn sesgos(&self) -> Vec<f32> {
        let mut v = vec![0f32; self.cout.next_multiple_of(16)];
        if let Some(b) = self.sesgo {
            for (i, v) in v.iter_mut().enumerate().take(self.cout) {
                *v = b.en(i);
            }
        }
        v
    }
}

/// De qué posición sale la `i` de un eje con borde; `None`, es cero.
fn lugar(i: isize, n: usize, fin: usize, reflejo: bool) -> Option<usize> {
    let n = n as isize;
    let j = match i {
        _ if (0..n).contains(&i) => i,
        _ if !reflejo || i >= n + fin as isize => return None,
        _ if i < 0 => -i,
        _ => 2 * (n - 1) - i,
    };
    (0..n).contains(&j).then_some(j as usize)
}

/// Cuánto separar dos frecuencias: que no caigan todas en el mismo conjunto de
/// la caché (con una distancia múltiplo de 4096 bytes, las 64 pelean por 8
/// lugares).
fn separar(n: usize) -> usize {
    n.next_multiple_of(128) + 16
}

pub fn conv(e: &Equipo, k: &Kernels, m: &mut Memoria, x: &Tensor, c: &Conv) -> Tensor {
    assert!(x.c == c.cin && c.cubierta());
    let (h, w) = c.salida(x.h, x.w).expect("entrada chica");
    if c.grupos == 1 && !c.winograd() && c.pad != [0; 4] {
        // Con borde y por la cuenta directa: primero se agrega el borde.
        let ancha = rellenar(e, m, x, c.pad, c.reflejo);
        let sin = Conv {
            pad: [0; 4],
            ..c.clone()
        };
        let r = conv(e, k, m, &ancha, &sin);
        m.soltar(ancha);
        return r;
    }
    let mut out = m.tensor(c.cout, h, w);
    if c.grupos > 1 {
        por_canal(e, x, c, &mut out);
    } else if c.winograd() {
        winograd(e, k, m, x, c, &mut out);
    } else if c.k == 1 {
        de_1x1(e, k, m, x, c, &mut out);
    } else {
        directa(e, k, m, x, c, &mut out);
    }
    out
}

/// Un bloque de salida de 6×6: dónde empieza (los demás, cada `dil`).
#[derive(Clone, Copy)]
struct Bloque {
    y: usize,
    x: usize,
}

fn winograd(e: &Equipo, k: &Kernels, m: &mut Memoria, x: &Tensor, c: &Conv, out: &mut Tensor) {
    let d = c.dil;
    let (h, w) = (out.h, out.w);
    let mut bloques = Vec::new();
    for oy in 0..d.min(h) {
        for ox in 0..d.min(w) {
            for y in (oy..h).step_by(6 * d) {
                bloques.extend((ox..w).step_by(6 * d).map(|x| Bloque { y, x }));
            }
        }
    }
    let t = bloques.len();
    let (cin, cout) = (c.cin.next_multiple_of(8), c.cout.next_multiple_of(16));
    let sesgos = c.sesgos();
    let (src, dst) = (x.leer(), out.escribir());

    // Un bloque de entrada al dominio de Winograd, en `u[f·pf + plano·8]`.
    let entrar = |b: Bloque, u: *mut f32, pf: usize| {
        let (y0, x0) = (
            b.y as isize - c.pad[0] as isize,
            b.x as isize - c.pad[1] as isize,
        );
        let dentro = y0 >= 0 && x0 >= 0 && y0 as usize + 7 * d < x.h && x0 as usize + 7 * d < x.w;
        if dentro {
            let i = (y0 as usize * x.w + x0 as usize) * 8;
            for (p, s) in src.iter().enumerate() {
                // SAFETY: los 8×8 están en la imagen.
                unsafe { (k.win_in)(s.mas(i), d * x.w * 8, d * 8, u.add(p * 8), pf) };
            }
            return;
        }
        // En el borde: de dónde sale cada uno de los 8×8, y a una copia.
        let ys: [_; 8] =
            std::array::from_fn(|j| lugar(y0 + (j * d) as isize, x.h, c.pad[2], c.reflejo));
        let xs: [_; 8] =
            std::array::from_fn(|j| lugar(x0 + (j * d) as isize, x.w, c.pad[3], c.reflejo));
        for (p, plano) in x.planos.iter().enumerate() {
            let tmp: [V8; 64] = std::array::from_fn(|i| match (ys[i / 8], xs[i % 8]) {
                (Some(y), Some(xx)) => plano[y * x.w + xx],
                _ => CERO,
            });
            // SAFETY: `tmp` son los 8×8 vectores seguidos.
            unsafe { (k.win_in)(tmp.as_ptr().cast(), 64, 8, u.add(p * 8), pf) };
        }
    };
    // El plano `p` de una salida, desde `v[f·pf]`.
    let salir = |b: Bloque, p: usize, v: *const f32, pf: usize| {
        let a = dst[p].mas((b.y * w + b.x) * 8);
        let s = sesgos[p * 8..].as_ptr();
        // SAFETY: si los 6×6 entran se escriben directo; si no, solo los que
        // están en la imagen. Cada bloque escribe lo suyo.
        unsafe {
            if b.y + 5 * d < h && b.x + 5 * d < w {
                (k.win_out)(v, pf, s, c.alfa, a, d * w * 8, d * 8);
            } else {
                let mut tmp = [CERO; 36];
                (k.win_out)(v, pf, s, c.alfa, tmp.as_mut_ptr().cast(), 48, 8);
                for (i, t) in tmp.iter().enumerate() {
                    let (yy, xx) = (i / 6 * d, i % 6 * d);
                    if b.y + yy < h && b.x + xx < w {
                        a.add((yy * w + xx) * 8).cast::<V8>().write(*t);
                    }
                }
            }
        }
    };

    let mut comun = std::mem::take(&mut m.comun);
    let mem = &*m;
    if t >= cout {
        // Muchos bloques: los pesos transformados enteros (son chicos) y los
        // bloques por tandas que entran en la caché.
        let pv = separar(cin * 16);
        let paneles = cout / 16;
        agrandar(&mut comun, 64 * pv * paneles);
        let vp = Escribe(comun.as_mut_ptr().cast());
        e.repartir(paneles, &|p, _| {
            // SAFETY: cada panel escribe su tramo de 64·pv.
            unsafe { (k.panel)(c.pesos.ptr, c.cin, c.cout, p * 16, vp.mas(p * 64 * pv), pv) };
        });
        let tanda = (TANDA / (256 * (cin + cout))).clamp(6, 96) / 6 * 6;
        let (pu, pw) = (separar(tanda * cin), separar(tanda * cout));
        e.repartir(t.div_ceil(tanda), &|i, hilo| {
            let mios = &bloques[i * tanda..((i + 1) * tanda).min(t)];
            // SAFETY: el borrador es de este hilo y alcanza para las dos partes.
            unsafe {
                let u = mem.borrador(hilo, 64 * (pu + pw));
                let wp = u.add(64 * pu);
                for (j, b) in mios.iter().enumerate() {
                    entrar(*b, u.add(j * cin), pu);
                }
                for f in 0..64 {
                    for p in 0..paneles {
                        let v = vp.mas((p * 64 + f) * pv);
                        let w = wp.add(f * pw + p * 16);
                        producto(k, u.add(f * pu), cin, v, w, cout, mios.len(), c.cin);
                    }
                }
                for p in 0..dst.len() {
                    for (j, b) in mios.iter().enumerate() {
                        salir(*b, p, wp.add(j * cout + p * 8), pw);
                    }
                }
            }
        });
    } else {
        // Muchos canales y pocos bloques: la entrada transformada entera, y
        // cada hilo transforma, usa y descarta los pesos de 16 salidas.
        let pu = separar(t * cin);
        agrandar(&mut comun, 64 * pu);
        let up = Escribe(comun.as_mut_ptr().cast());
        const DE_A: usize = 4;
        e.repartir(t.div_ceil(DE_A), &|i, _| {
            for (j, b) in bloques.iter().enumerate().skip(i * DE_A).take(DE_A) {
                entrar(*b, up.mas(j * cin), pu);
            }
        });
        let (pv, pw) = (separar(cin * 16), separar(t * 16));
        e.repartir(cout / 16, &|p, hilo| {
            // SAFETY: como arriba.
            unsafe {
                let v = mem.borrador(hilo, 64 * (pv + pw));
                let wp = v.add(64 * pv);
                (k.panel)(c.pesos.ptr, c.cin, c.cout, p * 16, v, pv);
                for f in 0..64 {
                    let (u, v, w) = (up.mas(f * pu), v.add(f * pv), wp.add(f * pw));
                    producto(k, u, cin, v, w, 16, t, c.cin);
                }
                for q in p * 2..(p * 2 + 2).min(dst.len()) {
                    for (j, b) in bloques.iter().enumerate() {
                        salir(*b, q, wp.add(j * 16 + (q % 2) * 8), pw);
                    }
                }
            }
        });
    }
    m.comun = comun;
}

/// Cuántos bytes de trabajo por tanda de bloques (entrada y salida
/// transformadas): el doble de la L2 de un núcleo común.
const TANDA: usize = 512 * 1024;

/// Columnas por vuelta: 256×16 pesos son 16 KB, la mitad de la L1.
const KC: usize = 256;

/// `w = u·v` para un panel de 16 salidas, de a KC columnas.
///
/// SAFETY: `u` tiene `n` filas de `cin` cada `ldu`; `v`, `cin`×16; `w`, `n`
/// filas de 16 cada `ldw`.
#[allow(clippy::too_many_arguments)]
unsafe fn producto(
    k: &Kernels,
    u: *const f32,
    ldu: usize,
    v: *const f32,
    w: *mut f32,
    ldw: usize,
    n: usize,
    cin: usize,
) {
    for c0 in (0..cin).step_by(KC) {
        let nc = KC.min(cin - c0);
        // SAFETY: son tramos de lo mismo.
        unsafe {
            (k.gemm)(
                u.add(c0),
                ldu,
                v.add(c0 * 16),
                w,
                ldw,
                n,
                nc,
                u32::from(c0 > 0),
            );
        }
    }
}

/// Las salidas de un panel (`w`, de a 16 por píxel) a sus dos planos.
///
/// SAFETY: `w` son `n`×16 flotantes cada `ldw`; los píxeles `[i, i+n)` de los
/// planos los escribe solo quien llama.
#[allow(clippy::too_many_arguments)]
unsafe fn repartir_panel(
    w: *const f32,
    ldw: usize,
    n: usize,
    i: usize,
    panel: usize,
    dst: &[Escribe],
    sesgos: &[f32],
    alfa: f32,
) {
    for (q, d) in dst.iter().enumerate().skip(panel * 2).take(2) {
        let s = &sesgos[q * 8..][..8];
        for j in 0..n {
            // SAFETY: lo que pide la función.
            unsafe {
                let mut r: [f32; 8] = w
                    .add(j * ldw + (q % 2) * 8)
                    .cast::<[f32; 8]>()
                    .read_unaligned();
                for (r, s) in r.iter_mut().zip(s) {
                    *r += s;
                }
                activar(&mut r, alfa);
                d.mas((i + j) * 8).cast::<V8>().write(V8(r));
            }
        }
    }
}

/// De 1×1: los canales de cada píxel en una fila, y un producto de matrices.
fn de_1x1(e: &Equipo, k: &Kernels, m: &Memoria, x: &Tensor, c: &Conv, out: &mut Tensor) {
    const TANDA: usize = 48;
    let (col, cout) = (c.cin.next_multiple_of(8), c.cout.next_multiple_of(16));
    let v = empaquetar(c);
    let sesgos = c.sesgos();
    let (n, w) = (out.h * out.w, out.w);
    let dst = out.escribir();
    e.repartir(n.div_ceil(TANDA), &|i, hilo| {
        let (i, n) = (i * TANDA, TANDA.min(n - i * TANDA));
        // SAFETY: el borrador es de este hilo, y cada tanda escribe sus píxeles.
        unsafe {
            let u = m.borrador(hilo, TANDA * (col + 16));
            let wp = u.add(TANDA * col);
            for (p, plano) in x.planos.iter().enumerate() {
                for j in 0..n {
                    let s = plano[((i + j) / w * x.w + (i + j) % w) * c.paso];
                    u.add(j * col + p * 8).cast::<V8>().write(s);
                }
            }
            for p in 0..cout / 16 {
                producto(k, u, col, v.as_ptr().add(p * col * 16), wp, 16, n, col);
                repartir_panel(wp, 16, n, i, p, &dst, &sesgos, c.alfa);
            }
        }
    });
}

/// Los pesos en el orden de los kernels: `[panel][plano][ky][kx][8][16]`.
fn empaquetar(c: &Conv) -> Vec<f32> {
    let (kk, cin, cout) = (
        c.k * c.k,
        c.cin.next_multiple_of(8),
        c.cout.next_multiple_of(16),
    );
    let mut v = vec![0f32; cout * cin * kk];
    for o in 0..c.cout {
        for i in 0..c.cin {
            for q in 0..kk {
                let fila = (o / 16) * cin * kk + (i / 8 * kk + q) * 8 + i % 8;
                v[fila * 16 + o % 16] = c.pesos.en((o * c.cin + i) * kk + q);
            }
        }
    }
    v
}

/// La cuenta directa, sin borde (7×7, o con paso). Los `k` píxeles seguidos de
/// una fila de la entrada ya están como los pide el producto de matrices —la
/// fila de un píxel de salida empieza 8 flotantes después que la del
/// anterior—, así que se lee de la imagen, sin armar nada.
fn directa(e: &Equipo, k: &Kernels, m: &Memoria, x: &Tensor, c: &Conv, out: &mut Tensor) {
    const TRAMO: usize = 96;
    let cin = c.cin.next_multiple_of(8);
    let v = empaquetar(c);
    let sesgos = c.sesgos();
    let (h, w) = (out.h, out.w);
    let (src, dst) = (x.leer(), out.escribir());
    let paneles = dst.len().div_ceil(2);
    let col = c.k * 8;
    e.repartir(paneles * h, &|i, hilo| {
        let (p, y) = (i / h, i % h);
        let v = v[p * cin * c.k * c.k * 16..].as_ptr();
        // SAFETY: el borrador es de este hilo; la salida pide justo las filas
        // y columnas de la entrada que existen (ver `Conv::salida`), y cada
        // tarea escribe una fila de sus dos planos.
        unsafe {
            let wp = m.borrador(hilo, TRAMO * 16);
            for x0 in (0..w).step_by(TRAMO) {
                let n = TRAMO.min(w - x0);
                for (q, s) in src.iter().enumerate() {
                    for ky in 0..c.k {
                        let u = s.mas(((y * c.paso + ky) * x.w + x0 * c.paso) * 8);
                        let v = v.add((q * c.k + ky) * col * 16);
                        let seguir = u32::from(q + ky > 0);
                        (k.gemm)(u, c.paso * 8, v, wp, 16, n, col, seguir);
                    }
                }
                repartir_panel(wp, 16, n, y * w + x0, p, &dst, &sesgos, c.alfa);
            }
        }
    });
}

/// Una convolución de cada canal por separado.
fn por_canal(e: &Equipo, x: &Tensor, c: &Conv, out: &mut Tensor) {
    let kk = c.k * c.k;
    let sesgos = c.sesgos();
    let [y0, x0, y1, x1] = c.pad;
    let w = out.w;
    por_fila(e, out, |o, p, y| {
        let pesos: Vec<[f32; 8]> = (0..kk)
            .map(|q| {
                std::array::from_fn(|l| match p * 8 + l {
                    o if o < c.cout => c.pesos.en(o * kk + q),
                    _ => 0.0,
                })
            })
            .collect();
        let sesgo: [f32; 8] = sesgos[p * 8..][..8].try_into().expect("8");
        let filas: Vec<Option<&[V8]>> = (0..c.k)
            .map(|ky| {
                let i = (y + ky) as isize - y0 as isize;
                lugar(i, x.h, y1, c.reflejo).map(|i| x.fila(p, i))
            })
            .collect();
        for (ox, o) in o.iter_mut().enumerate() {
            let mut s = sesgo;
            let borde = ox < x0 || ox + x1 >= w;
            for (f, pesos) in filas.iter().zip(pesos.chunks_exact(c.k)) {
                let Some(f) = f else { continue };
                for (kx, p) in pesos.iter().enumerate() {
                    let d = if borde {
                        let i = (ox + kx) as isize - x0 as isize;
                        lugar(i, x.w, x1, c.reflejo).map_or(&CERO, |i| &f[i])
                    } else {
                        &f[ox + kx - x0]
                    };
                    for l in 0..8 {
                        s[l] += p[l] * d.0[l];
                    }
                }
            }
            activar(&mut s, c.alfa);
            o.0 = s;
        }
    });
}

// ── El resto de las operaciones ──────────────────────────────────────────────

/// `f(fila de salida, plano, y)` para cada fila de `out`, repartidas.
fn por_fila(e: &Equipo, out: &mut Tensor, f: impl Fn(&mut [V8], usize, usize) + Sync) {
    let (h, w) = (out.h, out.w);
    let dst = out.escribir();
    // De a varias filas, para que el reparto no cueste más que la cuenta.
    let de_a = (16_384 / w.max(1)).clamp(1, h.max(1));
    let tramos = h.div_ceil(de_a);
    e.repartir(dst.len() * tramos, &|i, _| {
        let (p, t) = (i / tramos, i % tramos);
        con_avx2(|| {
            for y in t * de_a..((t + 1) * de_a).min(h) {
                // SAFETY: cada fila de cada plano la escribe un solo hilo.
                let fila = unsafe {
                    std::slice::from_raw_parts_mut(dst[p].mas(y * w * 8).cast::<V8>(), w)
                };
                f(fila, p, y);
            }
        });
    });
}

/// Corre `f` compilada para AVX2 si la CPU lo tiene: son bucles simples que el
/// compilador vectoriza solo, con registros del doble de ancho.
#[inline(always)]
fn con_avx2(f: impl FnOnce()) {
    #[cfg(target_arch = "x86_64")]
    {
        #[target_feature(enable = "avx2,fma")]
        fn ancho(f: impl FnOnce()) {
            f();
        }
        if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma")
        {
            // SAFETY: se acaba de comprobar.
            return unsafe { ancho(f) };
        }
    }
    f();
}

#[inline(always)]
fn activar(v: &mut [f32; 8], alfa: f32) {
    for v in v {
        let a = *v * alfa;
        *v = if *v > a { *v } else { a };
    }
}

/// `a + b`, con activación, en el lugar de `a`.
pub fn sumar(e: &Equipo, m: &mut Memoria, a: Tensor, b: &Tensor, alfa: f32) -> Tensor {
    assert_eq!((a.c, a.h, a.w), (b.c, b.h, b.w));
    let mut out = m.propio(e, a);
    por_fila(e, &mut out, |f, p, y| {
        for (o, b) in f.iter_mut().zip(b.fila(p, y)) {
            for i in 0..8 {
                o.0[i] += b.0[i];
            }
            activar(&mut o.0, alfa);
        }
    });
    out
}

/// Una función de cada valor, en su lugar.
pub fn cada(e: &Equipo, m: &mut Memoria, a: Tensor, f: impl Fn(f32) -> f32 + Sync) -> Tensor {
    let mut out = m.propio(e, a);
    por_fila(e, &mut out, |o, _, _| {
        for o in o {
            o.0 = o.0.map(&f);
        }
    });
    out
}

/// Normaliza el tensor entero a media 0 y varianza 1, y después cada canal
/// `x·escala + sesgo`, con activación; en el lugar de `a`.
pub fn normalizar(
    e: &Equipo,
    m: &mut Memoria,
    a: Tensor,
    eps: f32,
    escala: &[f32],
    sesgo: &[f32],
    alfa: f32,
) -> Tensor {
    assert!(a.c.is_multiple_of(8) && escala.len() == a.c && sesgo.len() == a.c);
    // La suma y la de los cuadrados de cada fila; después se juntan en orden,
    // así que el resultado no depende de los hilos.
    let mut sumas = vec![CERO; a.planos.len() * a.h];
    let s = Escribe(sumas.as_mut_ptr().cast());
    e.repartir(a.planos.len(), &|p, _| {
        con_avx2(|| {
            for y in 0..a.h {
                let (mut s1, mut s2) = ([0f32; 8], [0f32; 8]);
                for v in a.fila(p, y) {
                    for l in 0..8 {
                        s1[l] += v.0[l];
                        s2[l] += v.0[l] * v.0[l];
                    }
                }
                let mut r = [0f32; 8];
                for l in 0..4 {
                    r[l] = s1[l] + s1[l + 4];
                    r[l + 4] = s2[l] + s2[l + 4];
                }
                // SAFETY: cada fila de cada plano tiene su lugar.
                unsafe { s.mas((p * a.h + y) * 8).cast::<V8>().write(V8(r)) };
            }
        });
    });
    let n = (a.c * a.h * a.w) as f64;
    let total = |r: std::ops::Range<usize>| -> f64 {
        sumas
            .iter()
            .flat_map(|v| &v.0[r.clone()])
            .map(|v| f64::from(*v))
            .sum()
    };
    let media = total(0..4) / n;
    let inv = 1.0 / (total(4..8) / n - media * media + f64::from(eps)).sqrt();
    let mut out = m.propio(e, a);
    por_fila(e, &mut out, |o, p, _| {
        let canal = |l: usize| inv * f64::from(escala[p * 8 + l]);
        let k: [f32; 8] = std::array::from_fn(|l| canal(l) as f32);
        let b: [f32; 8] =
            std::array::from_fn(|l| (f64::from(sesgo[p * 8 + l]) - media * canal(l)) as f32);
        for o in o {
            for l in 0..8 {
                o.0[l] = o.0[l] * k[l] + b[l];
            }
            activar(&mut o.0, alfa);
        }
    });
    out
}

/// El máximo de cada 2×2, con la última fila y columna incompletas.
pub fn maximo2(e: &Equipo, m: &mut Memoria, a: &Tensor) -> Tensor {
    let mut out = m.tensor(a.c, a.h.div_ceil(2), a.w.div_ceil(2));
    por_fila(e, &mut out, |o, p, y| {
        let f0 = a.fila(p, y * 2);
        let f1 = a.fila(p, (y * 2 + 1).min(a.h - 1));
        for (x, o) in o.iter_mut().enumerate() {
            let x1 = (x * 2 + 1).min(a.w - 1);
            let (p, q, r, s) = (&f0[x * 2].0, &f0[x1].0, &f1[x * 2].0, &f1[x1].0);
            for l in 0..8 {
                let a = if p[l] > q[l] { p[l] } else { q[l] };
                let b = if r[l] > s[l] { r[l] } else { s[l] };
                o.0[l] = if a > b { a } else { b };
            }
        }
    });
    out
}

/// Con un borde de ceros, o que refleja la imagen (sin repetir el píxel del
/// borde): arriba, a la izquierda, abajo, a la derecha.
pub fn rellenar(
    e: &Equipo,
    m: &mut Memoria,
    a: &Tensor,
    [y0, x0, y1, x1]: [usize; 4],
    reflejo: bool,
) -> Tensor {
    let mut out = m.tensor(a.c, a.h + y0 + y1, a.w + x0 + x1);
    por_fila(e, &mut out, |o, p, y| {
        let Some(y) = lugar(y as isize - y0 as isize, a.h, y1, reflejo) else {
            return o.fill(CERO);
        };
        let f = a.fila(p, y);
        o[x0..x0 + a.w].copy_from_slice(f);
        for x in (0..x0).chain(x0 + a.w..o.len()) {
            let i = lugar(x as isize - x0 as isize, a.w, x1, reflejo);
            o[x] = i.map_or(CERO, |i| f[i]);
        }
    });
    out
}

/// Bilineal a `h`×`w`: con las esquinas alineadas, o por el centro del píxel.
pub fn redimensionar(
    e: &Equipo,
    m: &mut Memoria,
    a: &Tensor,
    h: usize,
    w: usize,
    esquinas: bool,
) -> Tensor {
    let eje = |n: usize, o: usize| -> Vec<(usize, usize, f32)> {
        (0..o)
            .map(|i| {
                let p = if o == 1 {
                    0.0
                } else if esquinas {
                    i as f32 * (n - 1) as f32 / (o - 1) as f32
                } else {
                    (i as f32 + 0.5) * n as f32 / o as f32 - 0.5
                };
                let p = p.clamp(0.0, (n - 1) as f32);
                let b = p as usize;
                (b, (b + 1).min(n - 1), p - b as f32)
            })
            .collect()
    };
    let (ys, xs) = (eje(a.h, h), eje(a.w, w));
    let mut out = m.tensor(a.c, h, w);
    por_fila(e, &mut out, |o, p, y| {
        let (ya, yb, fy) = ys[y];
        let (f0, f1) = (a.fila(p, ya), a.fila(p, yb));
        for (o, &(xa, xb, fx)) in o.iter_mut().zip(&xs) {
            let (p, q, r, s) = (&f0[xa].0, &f0[xb].0, &f1[xa].0, &f1[xb].0);
            for l in 0..8 {
                let arriba = p[l] + (q[l] - p[l]) * fx;
                let abajo = r[l] + (s[l] - r[l]) * fx;
                o.0[l] = arriba + (abajo - arriba) * fy;
            }
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nn::kernels::disponibles;
    use crate::nn::pool::con_equipo;

    struct Azar(u32);
    impl Azar {
        fn f(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            (self.0 % 2001) as f32 / 1000.0 - 1.0
        }

        fn v(&mut self, n: usize) -> Vec<f32> {
            (0..n).map(|_| self.f()).collect()
        }

        fn tensor(&mut self, c: usize, h: usize, w: usize) -> Tensor {
            let v = self.v(c * h * w);
            Memoria::new(1).de_valores(c, h, w, &v)
        }
    }

    /// La convolución como se define.
    fn cuenta(x: &Tensor, c: &Conv) -> Vec<f32> {
        let (h, w) = c.salida(x.h, x.w).unwrap();
        let (cg, kk) = (c.cin / c.grupos, c.k * c.k);
        let mut v = Vec::new();
        for i in 0..c.cout * h * w {
            let (o, y, xx) = (i / (h * w), i / w % h, i % w);
            let g = o / (c.cout / c.grupos);
            let mut s = c.sesgo.map_or(0.0, |b| f64::from(b.en(o)));
            for q in 0..kk {
                let yy = (y * c.paso + q / c.k * c.dil) as isize - c.pad[0] as isize;
                let xi = (xx * c.paso + q % c.k * c.dil) as isize - c.pad[1] as isize;
                let yy = lugar(yy, x.h, c.pad[2], c.reflejo);
                let xi = lugar(xi, x.w, c.pad[3], c.reflejo);
                if let (Some(yy), Some(xi)) = (yy, xi) {
                    for i in 0..cg {
                        s += f64::from(x.get(g * cg + i, yy, xi))
                            * f64::from(c.pesos.en((o * cg + i) * kk + q));
                    }
                }
            }
            let s = s as f32;
            v.push(s.max(s * c.alfa));
        }
        v
    }

    #[test]
    fn todas_las_convoluciones_dan_lo_mismo_que_la_cuenta_directa() {
        // (cin, cout, k, paso, pad, dil, grupos, h, w)
        let casos = [
            (16, 24, 3, 1, [1; 4], 1, 1, 37, 41), // muchos bloques
            (64, 80, 3, 1, [1; 4], 1, 1, 14, 9),  // muchos canales
            (8, 16, 3, 1, [0; 4], 1, 1, 23, 8),
            (16, 16, 3, 1, [2; 4], 2, 1, 32, 27), // dilatadas
            (40, 72, 3, 1, [8; 4], 8, 1, 16, 19),
            (16, 1, 3, 1, [1; 4], 1, 1, 20, 20),
            (3, 16, 3, 2, [1; 4], 1, 1, 33, 30), // con paso
            (16, 24, 3, 2, [0, 0, 1, 1], 1, 1, 32, 18),
            (3, 32, 7, 1, [3; 4], 1, 1, 19, 22),
            (32, 3, 7, 1, [0; 4], 1, 1, 15, 113),
            (264, 40, 1, 1, [0; 4], 1, 1, 9, 11), // más de KC columnas
            (24, 24, 3, 1, [1; 4], 1, 24, 12, 17), // por canal
            (16, 16, 3, 1, [0, 1, 2, 0], 1, 16, 7, 9),
        ];
        let mut a = Azar(77);
        for (k, reflejo) in disponibles()
            .into_iter()
            .flat_map(|k| [(k, false), (k, true)])
        {
            for &(cin, cout, kk, paso, pad, dil, grupos, h, w) in &casos {
                let x = a.tensor(cin, h, w);
                let bytes =
                    |v: Vec<f32>| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<_>>();
                let p = bytes(a.v(cout * cin / grupos * kk * kk));
                let s = bytes(a.v(cout));
                // SAFETY: `p` y `s` viven hasta el final de la vuelta.
                let (pesos, sesgo) = unsafe { (Pesos::de_bytes(&p), Some(Pesos::de_bytes(&s))) };
                let c = Conv {
                    pesos,
                    sesgo,
                    cin,
                    cout,
                    k: kk,
                    paso,
                    pad,
                    reflejo,
                    dil,
                    grupos,
                    alfa: 0.2,
                };
                let r = con_equipo(3, |e| conv(e, &k, &mut Memoria::new(3), &x, &c));
                let d = cuenta(&x, &c);
                let escala = d.iter().fold(1f32, |m, v| m.max(v.abs()));
                for (i, d) in d.iter().enumerate() {
                    let v = r.get(i / (r.h * r.w), i / r.w % r.h, i % r.w);
                    assert!(
                        (v - d).abs() < 2e-4 * escala,
                        "{}: {cin}→{cout} k{kk} s{paso} p{pad:?} d{dil}: {v} en vez de {d}",
                        k.nombre
                    );
                }
            }
        }
    }

    #[test]
    fn las_operaciones_chicas() {
        let mut a = Azar(5);
        con_equipo(3, |e| {
            let mut m = Memoria::new(3);
            let x = a.tensor(16, 5, 7);
            let p = maximo2(e, &mut m, &x);
            assert_eq!((p.h, p.w), (3, 4));
            assert_eq!(p.get(9, 2, 3), x.get(9, 4, 6));
            let r = rellenar(e, &mut m, &x, [2, 1, 3, 2], true);
            assert_eq!((r.h, r.w), (10, 10));
            assert_eq!(r.get(3, 0, 0), x.get(3, 2, 1));
            assert_eq!(r.get(3, 9, 9), x.get(3, 1, 4));
            let g = redimensionar(e, &mut m, &x, 9, 13, true);
            assert!((g.get(0, 8, 12) - x.get(0, 4, 6)).abs() < 1e-6);
            assert!((g.get(0, 2, 2) - x.get(0, 1, 1)).abs() < 1e-6);
            // Juntar comparte los planos: sumar sobre uno no toca el otro.
            let j = Tensor::juntar(&[&x, &x]);
            let s = sumar(e, &mut m, j, &Tensor::juntar(&[&x, &x]), 1.0);
            assert_eq!(s.get(19, 4, 4), 2.0 * x.get(3, 4, 4));
            assert_eq!(x.get(3, 4, 4) * 2.0, s.get(3, 4, 4));
            let n = normalizar(e, &mut m, x, 0.0, &[1.0; 16], &[0.0; 16], 1.0);
            let v = (0..560).map(|i| f64::from(n.get(i / 35, i / 7 % 5, i % 7)));
            let media = v.clone().sum::<f64>() / 560.0;
            let var = v.map(|x| x * x).sum::<f64>() / 560.0;
            assert!(media.abs() < 1e-4 && (var - 1.0).abs() < 1e-4);
        });
    }
}

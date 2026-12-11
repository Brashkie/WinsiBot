// SPDX-License-Identifier: GPL-3.0-or-later
//! Lee un modelo `.onnx` y lo corre con conv.rs.
//!
//! Un ONNX es un protobuf: la lista de operaciones, cada una con los nombres
//! de sus entradas y salidas, y los pesos. El archivo se mapea a memoria y los
//! pesos se leen de ahí, sin copiarlos: los 168 MB de isnetis no ocupan RAM
//! del proceso, y el sistema puede soltarlos cuando los necesite.
//!
//! Las formas se resuelven al abrir, no al correr: los dos modelos tienen la
//! entrada fija. De ahí sale un plan con lo que se puede juntar ya junto —una
//! convolución con su ReLU, una normalización con su escala, su sesgo y su
//! activación— y con cuándo se usa por última vez cada tensor.
//!
//! Lo que no está en la lista de operaciones da un error al abrir, con el
//! nombre de la operación: nunca un resultado mal calculado.

use super::conv::{self, Conv, Memoria, Pesos, Tensor};
use super::kernels::{self, Kernels};
use super::pool::{con_equipo, Equipo};
use crate::util::mapped::Mapa;
use std::collections::HashMap;
use std::path::Path;

// ── Protobuf ─────────────────────────────────────────────────────────────────

enum Campo<'a> {
    Num(u64),
    Bytes(&'a [u8]),
    F32(f32),
}

struct Pb<'a>(&'a [u8]);

impl<'a> Pb<'a> {
    fn varint(&mut self) -> Option<u64> {
        let mut v = 0u64;
        for i in 0..10 {
            let (&b, resto) = self.0.split_first()?;
            self.0 = resto;
            v |= u64::from(b & 127) << (7 * i);
            if b < 128 {
                return Some(v);
            }
        }
        None
    }

    fn tomar(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }

    /// El próximo campo: `Ok(None)` al terminar.
    fn campo(&mut self) -> Result<Option<(u64, Campo<'a>)>, String> {
        if self.0.is_empty() {
            return Ok(None);
        }
        self.campo_().map(Some).ok_or_else(|| "ONNX cortado".into())
    }

    fn campo_(&mut self) -> Option<(u64, Campo<'a>)> {
        let k = self.varint()?;
        let c = match k & 7 {
            0 => Campo::Num(self.varint()?),
            1 => Campo::Bytes(self.tomar(8)?),
            2 => {
                let n = usize::try_from(self.varint()?).ok()?;
                Campo::Bytes(self.tomar(n)?)
            }
            5 => Campo::F32(f32::from_le_bytes(self.tomar(4)?.try_into().ok()?)),
            _ => return None,
        };
        Some((k >> 3, c))
    }
}

/// Un campo repetido de enteros: suelto, o todos juntos.
fn enteros(c: &Campo, v: &mut Vec<i64>) -> Result<(), String> {
    match c {
        Campo::Num(n) => v.push(*n as i64),
        Campo::Bytes(b) => {
            let mut p = Pb(b);
            while !p.0.is_empty() {
                v.push(p.varint().ok_or("ONNX cortado")? as i64);
            }
        }
        Campo::F32(_) => {}
    }
    Ok(())
}

fn texto(c: &Campo) -> String {
    match c {
        Campo::Bytes(b) => String::from_utf8_lossy(b).into_owned(),
        _ => String::new(),
    }
}

#[derive(Default)]
struct Nodo {
    op: String,
    entradas: Vec<String>,
    salidas: Vec<String>,
    enteros: HashMap<String, Vec<i64>>,
    floats: HashMap<String, f32>,
    textos: HashMap<String, String>,
}

impl Nodo {
    fn leer(b: &[u8]) -> Result<Nodo, String> {
        let mut n = Nodo::default();
        let mut p = Pb(b);
        while let Some((id, c)) = p.campo()? {
            match (id, &c) {
                (1, _) => n.entradas.push(texto(&c)),
                (2, _) => n.salidas.push(texto(&c)),
                (4, _) => n.op = texto(&c),
                (5, Campo::Bytes(a)) => n.atributo(a)?,
                _ => {}
            }
        }
        Ok(n)
    }

    fn atributo(&mut self, b: &[u8]) -> Result<(), String> {
        let (mut nombre, mut ent) = (String::new(), Vec::new());
        let (mut f, mut s) = (None, None);
        let mut p = Pb(b);
        while let Some((id, c)) = p.campo()? {
            match (id, &c) {
                (1, _) => nombre = texto(&c),
                (2, Campo::F32(v)) => f = Some(*v),
                (3 | 8, _) => enteros(&c, &mut ent)?,
                (4, _) => s = Some(texto(&c)),
                _ => {}
            }
        }
        if let Some(f) = f {
            self.floats.insert(nombre.clone(), f);
        }
        if let Some(s) = s {
            self.textos.insert(nombre.clone(), s);
        }
        self.enteros.insert(nombre, ent);
        Ok(())
    }

    /// Un atributo entero con el mismo valor en todas sus posiciones.
    fn parejo(&self, k: &str, defecto: usize) -> Result<usize, String> {
        match self.enteros.get(k).map(Vec::as_slice) {
            None | Some([]) => Ok(defecto),
            Some(v) if v.iter().all(|x| *x == v[0] && *x >= 0) => Ok(v[0] as usize),
            Some(v) => Err(format!("{k} = {v:?}")),
        }
    }

    fn modo(&self, k: &str) -> Option<&str> {
        self.textos.get(k).map(String::as_str)
    }
}

// ── El plan ──────────────────────────────────────────────────────────────────

/// Un tensor del plan, por número.
type Id = usize;
/// Canales, alto y ancho.
type Forma = [usize; 3];

enum Op {
    Conv(Conv),
    Sumar {
        alfa: f32,
    },
    Normalizar {
        eps: f32,
        escala: Vec<f32>,
        sesgo: Vec<f32>,
        alfa: f32,
    },
    Activar {
        alfa: f32,
    },
    Sigmoide,
    Tanh,
    Juntar,
    Maximo,
    Reflejar([usize; 4]),
    Redimensionar {
        esquinas: bool,
    },
}

struct Paso {
    op: Op,
    de: Vec<Id>,
    a: Id,
    /// Los que no se usan más después de este paso.
    soltar: Vec<Id>,
}

/// Lo que vale un nombre mientras se arma el plan.
#[derive(Clone)]
enum Valor {
    Tensor(Id),
    /// Un tensor visto como `[1, 1, n]`, entre dos Reshape.
    Plano(Id),
    Enteros(Vec<i64>),
    Pesos(Vec<usize>, Pesos),
}

pub struct Modelo {
    pasos: Vec<Paso>,
    formas: Vec<Forma>,
    salida: Id,
    hilos: usize,
    kernels: Kernels,
    /// Los pesos apuntan acá.
    _mapa: Mapa,
}

impl Modelo {
    pub fn abrir(ruta: &Path, hilos: usize) -> Result<Modelo, String> {
        let mapa =
            Mapa::abrir(ruta).ok_or_else(|| format!("no se pudo abrir {}", ruta.display()))?;
        let mut plan = Plan::default();
        let mut p = Pb(mapa.bytes());
        while let Some((id, c)) = p.campo()? {
            if let (7, Campo::Bytes(g)) = (id, c) {
                plan.grafo(g)?;
            }
        }
        let salida = plan.salida.ok_or("el modelo no tiene salida")?;
        plan.cerrar(salida);
        Ok(Modelo {
            pasos: plan.pasos,
            formas: plan.formas,
            salida,
            hilos: hilos.max(1),
            kernels: kernels::disponibles()[0],
            _mapa: mapa,
        })
    }

    /// Con otros kernels (para medir y para los tests).
    pub fn con_kernels(mut self, k: Kernels) -> Modelo {
        self.kernels = k;
        self
    }

    /// (canales, alto, ancho) de la entrada.
    pub fn entrada(&self) -> Forma {
        self.formas[0]
    }

    /// Corre la red: `x` en orden canal, fila, columna, como la salida.
    pub fn correr(&self, x: &[f32]) -> Result<(Forma, Vec<f32>), String> {
        let [c, h, w] = self.formas[0];
        if x.len() != c * h * w {
            return Err(format!(
                "la entrada es de {} y el modelo pide {c}x{h}x{w}",
                x.len()
            ));
        }
        let mut m = Memoria::new(self.hilos);
        let mut t: Vec<Option<Tensor>> = (0..self.formas.len()).map(|_| None).collect();
        t[0] = Some(m.de_valores(c, h, w, x));
        con_equipo(self.hilos, |eq| {
            for p in &self.pasos {
                let r = self.paso(eq, &mut m, p, &mut t)?;
                debug_assert_eq!([r.c, r.h, r.w], self.formas[p.a]);
                t[p.a] = Some(r);
                for &s in &p.soltar {
                    if let Some(x) = t[s].take() {
                        m.soltar(x);
                    }
                }
            }
            Ok::<_, String>(())
        })?;
        let s = t[self.salida].take().ok_or("sin salida")?;
        let mut out = Vec::with_capacity(s.c * s.h * s.w);
        for c in 0..s.c {
            out.extend((0..s.h * s.w).map(|i| s.get(c, i / s.w, i % s.w)));
        }
        Ok((self.formas[self.salida], out))
    }

    fn paso(
        &self,
        e: &Equipo,
        m: &mut Memoria,
        p: &Paso,
        t: &mut [Option<Tensor>],
    ) -> Result<Tensor, String> {
        // Las que trabajan sobre su primera entrada se la llevan si nadie más
        // la usa; si no, una que comparte sus planos (y los copian ellas).
        let mut tomar = || {
            let i = p.de[0];
            match p.soltar.contains(&i) {
                true => t[i].take(),
                false => t[i].as_ref().map(|x| Tensor::juntar(&[x])),
            }
            .ok_or("falta un tensor")
        };
        let propio = match p.op {
            Op::Sumar { .. }
            | Op::Normalizar { .. }
            | Op::Activar { .. }
            | Op::Sigmoide
            | Op::Tanh => Some(tomar()?),
            _ => None,
        };
        let de = |i: usize| t[p.de[i]].as_ref().ok_or("falta un tensor");
        let [_, h, w] = self.formas[p.a];
        Ok(match (&p.op, propio) {
            (Op::Sumar { alfa }, Some(a)) => {
                // x + x: la segunda es la misma que se acaba de tomar.
                let copia = (p.de[0] == p.de[1]).then(|| Tensor::juntar(&[&a]));
                let b = match &copia {
                    Some(b) => b,
                    None => de(1)?,
                };
                conv::sumar(e, m, a, b, *alfa)
            }
            (
                Op::Normalizar {
                    eps,
                    escala,
                    sesgo,
                    alfa,
                },
                Some(a),
            ) => conv::normalizar(e, m, a, *eps, escala, sesgo, *alfa),
            (Op::Activar { alfa }, Some(a)) => {
                let k = *alfa;
                conv::cada(e, m, a, move |v| v.max(v * k))
            }
            (Op::Tanh, Some(a)) => conv::cada(e, m, a, f32::tanh),
            (_, Some(a)) => conv::cada(e, m, a, |v| 1.0 / (1.0 + (-v).exp())),
            (Op::Conv(c), _) => conv::conv(e, &self.kernels, m, de(0)?, c),
            (Op::Juntar, _) => {
                let v = (0..p.de.len()).map(de).collect::<Result<Vec<_>, _>>()?;
                Tensor::juntar(&v)
            }
            (Op::Maximo, _) => conv::maximo2(e, m, de(0)?),
            (Op::Reflejar(b), _) => conv::rellenar(e, m, de(0)?, *b, true),
            (Op::Redimensionar { esquinas }, _) => {
                conv::redimensionar(e, m, de(0)?, h, w, *esquinas)
            }
            _ => return Err("falta un tensor".into()),
        })
    }
}

#[derive(Default)]
struct Plan {
    valores: HashMap<String, Valor>,
    formas: Vec<Forma>,
    pasos: Vec<Paso>,
    /// Cuántas operaciones leen cada nombre: solo se junta lo que se usa una vez.
    usos: HashMap<String, usize>,
    salida: Option<Id>,
}

/// El lado más grande que se acepta: lo que hay en un archivo no puede pedir
/// más memoria que esto por canal.
const MAX_PIXELES: i64 = 1 << 24;

impl Plan {
    fn grafo(&mut self, b: &[u8]) -> Result<(), String> {
        let mut nodos = Vec::new();
        let (mut entradas, mut salidas) = (Vec::new(), Vec::new());
        let mut p = Pb(b);
        while let Some((id, c)) = p.campo()? {
            let Campo::Bytes(x) = c else { continue };
            match id {
                1 => nodos.push(Nodo::leer(x)?),
                5 => self.pesos(x)?,
                11 => entradas.push(forma_declarada(x)?),
                12 => salidas.push(forma_declarada(x)?.0),
                _ => {}
            }
        }
        // Los modelos viejos declaran también los pesos como entradas.
        entradas.retain(|(n, _)| !self.valores.contains_key(n));
        let [(entrada, dims)] = entradas.as_slice() else {
            return Err("se esperaba una sola entrada".into());
        };
        let f = match dims[..] {
            [1, c, h, w] => self.forma_de(c, h, w)?,
            _ => return Err(format!("la entrada tiene que ser fija, 1xCxHxW: {dims:?}")),
        };
        let id = self.nuevo(f);
        self.valores.insert(entrada.clone(), Valor::Tensor(id));
        for e in nodos.iter().flat_map(|n| &n.entradas) {
            *self.usos.entry(e.clone()).or_default() += 1;
        }
        for n in &nodos {
            let s = n.salidas.first().ok_or("operación sin salida")?;
            let v = self.nodo(n).map_err(|e| format!("{} ({s}): {e}", n.op))?;
            self.valores.insert(s.clone(), v);
        }
        let s = salidas.first().ok_or("el modelo no declara su salida")?;
        self.salida = Some(self.tensor(s)?);
        Ok(())
    }

    fn forma_de(&self, c: i64, h: i64, w: i64) -> Result<Forma, String> {
        let bien = (1..=8192).contains(&c)
            && (1..=1 << 16).contains(&h)
            && (1..=1 << 16).contains(&w)
            && h * w <= MAX_PIXELES;
        if bien {
            Ok([c as usize, h as usize, w as usize])
        } else {
            Err(format!("forma inválida: {c}x{h}x{w}"))
        }
    }

    fn pesos(&mut self, b: &[u8]) -> Result<(), String> {
        let (mut dims, mut tipo, mut nombre) = (Vec::new(), 0, String::new());
        let mut datos: &[u8] = &[];
        let mut p = Pb(b);
        while let Some((id, c)) = p.campo()? {
            match (id, &c) {
                (1, _) => enteros(&c, &mut dims)?,
                (2, Campo::Num(t)) => tipo = *t,
                (8, _) => nombre = texto(&c),
                (9, Campo::Bytes(d)) => datos = d,
                (4 | 5 | 7, _) => return Err("pesos que no son raw_data".into()),
                _ => {}
            }
        }
        let dims: Vec<usize> = dims.iter().map(|d| *d as usize).collect();
        let n = dims
            .iter()
            .try_fold(1usize, |a, d| a.checked_mul(*d))
            .filter(|n| *n < 1 << 40)
            .ok_or("pesos inválidos")?;
        let v = match tipo {
            1 if datos.len() == n * 4 => {
                // SAFETY: `datos` es del archivo mapeado, que va en el mismo
                // Modelo que los pesos y no se mueve en memoria.
                Valor::Pesos(dims, unsafe { Pesos::de_bytes(datos) })
            }
            7 if datos.len() == n * 8 => Valor::Enteros(
                datos
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .map(|b| i64::from_le_bytes(*b))
                    .collect(),
            ),
            _ => {
                let n = datos.len();
                return Err(format!("{nombre}: pesos de tipo {tipo} con {n} bytes"));
            }
        };
        self.valores.insert(nombre, v);
        Ok(())
    }

    fn nuevo(&mut self, f: Forma) -> Id {
        self.formas.push(f);
        self.formas.len() - 1
    }

    fn valor(&self, n: &str) -> Result<&Valor, String> {
        self.valores
            .get(n)
            .ok_or_else(|| format!("no existe «{n}»"))
    }

    fn tensor(&self, n: &str) -> Result<Id, String> {
        match self.valor(n)? {
            Valor::Tensor(i) => Ok(*i),
            _ => Err(format!("{n} no es un tensor de 4 dimensiones")),
        }
    }

    fn lista(&self, n: &str) -> Result<Vec<i64>, String> {
        match self.valor(n)? {
            Valor::Enteros(v) => Ok(v.clone()),
            _ => Err(format!("{n} no se conoce de antemano")),
        }
    }

    fn agregar(&mut self, op: Op, de: Vec<Id>, f: Forma) -> Id {
        let a = self.nuevo(f);
        self.pasos.push(Paso {
            op,
            de,
            a,
            soltar: Vec::new(),
        });
        a
    }

    /// El último paso, si es el que hizo `nombre` y nadie más lo usa.
    fn fundible(&mut self, nombre: &str) -> Option<&mut Op> {
        let Valor::Tensor(id) = *self.valores.get(nombre)? else {
            return None;
        };
        if self.usos.get(nombre) != Some(&1) {
            return None;
        }
        self.pasos
            .last_mut()
            .filter(|p| p.a == id)
            .map(|p| &mut p.op)
    }

    /// Pesos con un valor por canal: `[c, 1, 1]` o `[1, c, 1, 1]`.
    fn por_canal(&self, n: &str, c: usize) -> Option<Vec<f32>> {
        match self.valores.get(n)? {
            Valor::Pesos(d, p) if matches!(d[..], [x, 1, 1] | [1, x, 1, 1] if x == c) => {
                Some((0..c).map(|i| p.en(i)).collect())
            }
            _ => None,
        }
    }

    fn nodo(&mut self, n: &Nodo) -> Result<Valor, String> {
        let arg = |i: usize| -> Result<&str, String> {
            n.entradas
                .get(i)
                .map(String::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("falta la entrada {i}"))
        };
        let x = arg(0)?;
        // Las que hacen un tensor nuevo.
        let (op, de, f) = match n.op.as_str() {
            "Conv" => {
                let mut id = self.tensor(x)?;
                let (mut c, f) = self.convolucion(n, id)?;
                // Un borde por reflejo lo agrega la convolución al leer.
                if c.pad == [0; 4] && c.k > 1 {
                    if let Some(Op::Reflejar(b)) = self.fundible(x) {
                        (c.pad, c.reflejo) = (*b, true);
                        id = self.pasos.pop().ok_or("sin borde")?.de[0];
                    }
                }
                (Op::Conv(c), vec![id], f)
            }
            "Relu" | "LeakyRelu" => {
                let a = match n.op.as_str() {
                    "Relu" => 0.0,
                    _ => n.floats.get("alpha").copied().unwrap_or(0.01),
                };
                if !(0.0..1.0).contains(&a) {
                    return Err(format!("alpha = {a}"));
                }
                let id = self.tensor(x)?;
                if let Some(
                    Op::Conv(Conv { alfa, .. }) | Op::Sumar { alfa } | Op::Normalizar { alfa, .. },
                ) = self.fundible(x)
                {
                    if *alfa == 1.0 {
                        *alfa = a;
                        return Ok(Valor::Tensor(id));
                    }
                }
                (Op::Activar { alfa: a }, vec![id], self.formas[id])
            }
            "Sigmoid" | "Tanh" => {
                let id = self.tensor(x)?;
                let op = match n.op.as_str() {
                    "Tanh" => Op::Tanh,
                    _ => Op::Sigmoide,
                };
                (op, vec![id], self.formas[id])
            }
            "Add" | "Mul" => {
                let (id, y) = (self.tensor(x)?, arg(1)?);
                let f = self.formas[id];
                if let Some(v) = self.por_canal(y, f[0]) {
                    self.escalar(x, &v, n.op == "Add")?;
                    return Ok(Valor::Tensor(id));
                }
                let otro = self.tensor(y)?;
                if n.op == "Mul" || self.formas[otro] != f {
                    return Err(format!("{f:?} con {:?}", self.formas[otro]));
                }
                (Op::Sumar { alfa: 1.0 }, vec![id, otro], f)
            }
            "InstanceNormalization" => {
                // Solo sobre `[1, 1, n]` con escala 1 y sesgo 0: es como PyTorch
                // exporta GroupNorm con un grupo. La escala de verdad viene
                // después, en un Mul y un Add por canal.
                let Valor::Plano(id) = *self.valor(x)? else {
                    return Err("por canal".into());
                };
                for (i, espero) in [(1, 1.0), (2, 0.0)] {
                    match self.valor(arg(i)?)? {
                        Valor::Pesos(_, p) if p.n == 1 && p.en(0) == espero => {}
                        _ => return Err("con escala propia".into()),
                    }
                }
                let f = self.formas[id];
                if !f[0].is_multiple_of(8) {
                    return Err(format!("{} canales", f[0]));
                }
                let op = Op::Normalizar {
                    eps: n.floats.get("epsilon").copied().unwrap_or(1e-5),
                    escala: vec![1.0; f[0]],
                    sesgo: vec![0.0; f[0]],
                    alfa: 1.0,
                };
                return Ok(Valor::Plano(self.agregar(op, vec![id], f)));
            }
            "Concat" => {
                if matches!(self.valor(x)?, Valor::Enteros(_)) {
                    let mut v = Vec::new();
                    for e in &n.entradas {
                        v.extend(self.lista(e)?);
                    }
                    return Ok(Valor::Enteros(v));
                }
                if n.parejo("axis", 0)? != 1 {
                    return Err("en otro eje".into());
                }
                let ids = n
                    .entradas
                    .iter()
                    .map(|e| self.tensor(e))
                    .collect::<Result<Vec<_>, _>>()?;
                let [_, h, w] = self.formas[ids[0]];
                let mut c = 0;
                for (i, id) in ids.iter().enumerate() {
                    let f = self.formas[*id];
                    let justo = f[0].is_multiple_of(8) || i + 1 == ids.len();
                    if [f[1], f[2]] != [h, w] || !justo {
                        return Err(format!("de formas {f:?} y {h}x{w}"));
                    }
                    c += f[0];
                }
                (Op::Juntar, ids, [c, h, w])
            }
            "MaxPool" => {
                let id = self.tensor(x)?;
                let [c, h, w] = self.formas[id];
                let pares = h.is_multiple_of(2) && w.is_multiple_of(2);
                let lados = (n.parejo("kernel_shape", 0)?, n.parejo("strides", 1)?);
                if lados != (2, 2)
                    || n.parejo("pads", 0)? != 0
                    || !(pares || n.parejo("ceil_mode", 0)? == 1)
                {
                    return Err("que no es de 2×2".into());
                }
                (Op::Maximo, vec![id], [c, h.div_ceil(2), w.div_ceil(2)])
            }
            "Pad" => {
                if n.modo("mode") != Some("reflect") {
                    return Err("que no es por reflejo".into());
                }
                let p = self.lista(arg(1)?)?;
                let id = self.tensor(x)?;
                let [c, h, w] = self.formas[id];
                let [0, 0, y0, x0, 0, 0, y1, x1] = p[..] else {
                    return Err(format!("{p:?}"));
                };
                let entra = |v: i64, n: usize| v >= 0 && v < n as i64;
                if !(entra(y0, h) && entra(y1, h) && entra(x0, w) && entra(x1, w)) {
                    return Err(format!("{p:?} en {h}x{w}"));
                }
                let b = [y0, x0, y1, x1].map(|v| v as usize);
                let f = [c, h + b[0] + b[2], w + b[1] + b[3]];
                (Op::Reflejar(b), vec![id], f)
            }
            "Resize" => {
                let esquinas = match n.modo("coordinate_transformation_mode") {
                    Some("align_corners") => true,
                    Some("pytorch_half_pixel" | "half_pixel") | None => false,
                    Some(m) => return Err(m.into()),
                };
                if n.modo("mode") != Some("linear") {
                    return Err("que no es lineal".into());
                }
                let s = self.lista(arg(3)?)?;
                let id = self.tensor(x)?;
                let f = match s[..] {
                    [1, c, h, w] if c == self.formas[id][0] as i64 => self.forma_de(c, h, w)?,
                    _ => return Err(format!("a {s:?}")),
                };
                (Op::Redimensionar { esquinas }, vec![id], f)
            }
            // Los cambios de forma y las cuentas con formas se resuelven acá.
            "Reshape" => {
                let forma = self.lista(arg(1)?)?;
                let id = match *self.valor(x)? {
                    Valor::Tensor(i) | Valor::Plano(i) => i,
                    _ => return Err("de algo que no es un tensor".into()),
                };
                let [c, h, w] = self.formas[id].map(|v| v as i64);
                return match forma[..] {
                    [0 | 1, 1, -1] => Ok(Valor::Plano(id)),
                    [1, a, b, d] if [a, b, d] == [c, h, w] => Ok(Valor::Tensor(id)),
                    _ => Err(format!("a {forma:?} desde {c}x{h}x{w}")),
                };
            }
            "Shape" => {
                let [c, h, w] = self.formas[self.tensor(x)?].map(|v| v as i64);
                return Ok(Valor::Enteros(vec![1, c, h, w]));
            }
            "Slice" => {
                let v = self.lista(x)?;
                let uno = |i: usize, defecto: i64| match arg(i) {
                    Err(_) => Ok(defecto),
                    Ok(a) => self.lista(a)?.first().copied().ok_or("vacío".to_string()),
                };
                let n = v.len() as i64;
                let lugar = |i: i64| (if i < 0 { i + n } else { i }).clamp(0, n) as usize;
                if uno(3, 0)? != 0 || uno(4, 1)? != 1 {
                    return Err("en otro eje o con paso".into());
                }
                let (a, b) = (lugar(uno(1, 0)?), lugar(uno(2, n)?));
                return Ok(Valor::Enteros(v[a.min(b)..b].to_vec()));
            }
            _ => return Err("operación sin implementar".into()),
        };
        Ok(Valor::Tensor(self.agregar(op, de, f)))
    }

    fn convolucion(&self, n: &Nodo, id: Id) -> Result<(Conv, Forma), String> {
        let [cin, h, w] = self.formas[id];
        let Some(Valor::Pesos(d, pesos)) = n.entradas.get(1).and_then(|e| self.valores.get(e))
        else {
            return Err("sin pesos fijos".into());
        };
        let [cout, cg, k, k2] = d[..] else {
            return Err(format!("pesos de {d:?}"));
        };
        let sesgo = match n.entradas.get(2).filter(|s| !s.is_empty()) {
            None => None,
            Some(b) => match self.valor(b)? {
                Valor::Pesos(_, p) if p.n == cout => Some(*p),
                _ => return Err("sesgo inválido".into()),
            },
        };
        let c = Conv {
            pesos: *pesos,
            sesgo,
            cin,
            cout,
            k,
            paso: n.parejo("strides", 1)?,
            pad: [n.parejo("pads", 0)?; 4],
            reflejo: false,
            dil: n.parejo("dilations", 1)?,
            grupos: n.parejo("group", 1)?,
            alfa: 1.0,
        };
        if k != k2 || k == 0 || k > 64 || [c.paso, c.dil, c.grupos].contains(&0) {
            return Err(format!("pesos de {d:?}"));
        }
        if cg * c.grupos != cin || !c.cubierta() {
            return Err(format!("pesos de {d:?} para {cin} canales"));
        }
        let (h, w) = c.salida(h, w).ok_or("entrada chica")?;
        Ok((c, [cout, h, w]))
    }

    /// Junta un Mul o un Add por canal con la normalización de la que sale.
    fn escalar(&mut self, x: &str, v: &[f32], suma: bool) -> Result<(), String> {
        let Some(Op::Normalizar {
            escala,
            sesgo,
            alfa,
            ..
        }) = self.fundible(x)
        else {
            return Err("por canal, fuera de una normalización".into());
        };
        if *alfa != 1.0 {
            return Err("por canal, después de la activación".into());
        }
        for (i, v) in v.iter().enumerate() {
            if suma {
                sesgo[i] += v;
            } else {
                escala[i] *= v;
                sesgo[i] *= v;
            }
        }
        Ok(())
    }

    /// Saca lo que no lleva a la salida y anota cuándo soltar cada tensor.
    fn cerrar(&mut self, salida: Id) {
        let mut vivo = vec![false; self.formas.len()];
        vivo[salida] = true;
        let mut pasos = Vec::new();
        for mut p in std::mem::take(&mut self.pasos).into_iter().rev() {
            if !vivo[p.a] {
                continue;
            }
            for &d in &p.de {
                if !vivo[d] {
                    vivo[d] = true;
                    p.soltar.push(d);
                }
            }
            pasos.push(p);
        }
        pasos.reverse();
        self.pasos = pasos;
    }
}

/// El nombre y la forma de un ValueInfo; lo que no es fijo, -1.
fn forma_declarada(b: &[u8]) -> Result<(String, Vec<i64>), String> {
    let (mut nombre, mut dims) = (String::new(), Vec::new());
    let mut p = Pb(b);
    while let Some((id, c)) = p.campo()? {
        match (id, &c) {
            (1, _) => nombre = texto(&c),
            (2, Campo::Bytes(t)) => {
                // TypeProto: tensor_type(1), shape(2), dim(1), dim_value(1).
                for t in dentro(t, 1)? {
                    for s in dentro(t, 2)? {
                        for d in dentro(s, 1)? {
                            let mut v = -1;
                            let mut q = Pb(d);
                            while let Some((i, c)) = q.campo()? {
                                if let (1, Campo::Num(n)) = (i, c) {
                                    v = n as i64;
                                }
                            }
                            dims.push(v);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok((nombre, dims))
}

/// Los submensajes del campo `k`.
fn dentro(b: &[u8], k: u64) -> Result<Vec<&[u8]>, String> {
    let mut v = Vec::new();
    let mut p = Pb(b);
    while let Some((id, c)) = p.campo()? {
        if let (true, Campo::Bytes(x)) = (id == k, c) {
            v.push(x);
        }
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Un escritor de protobuf mínimo, para armar modelos de prueba.
    fn varint(mut n: u64, v: &mut Vec<u8>) {
        while n >= 128 {
            v.push(n as u8 | 128);
            n >>= 7;
        }
        v.push(n as u8);
    }
    fn msj(k: u64, b: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        varint(k << 3 | 2, &mut v);
        varint(b.len() as u64, &mut v);
        v.extend_from_slice(b);
        v
    }
    fn num(k: u64, n: u64) -> Vec<u8> {
        let mut v = Vec::new();
        varint(k << 3, &mut v);
        varint(n, &mut v);
        v
    }
    fn pesos(nombre: &str, dims: &[u64], d: &[f32]) -> Vec<u8> {
        let mut v: Vec<u8> = dims.iter().flat_map(|x| num(1, *x)).collect();
        v.extend(num(2, 1));
        v.extend(msj(8, nombre.as_bytes()));
        v.extend(msj(
            9,
            &d.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<_>>(),
        ));
        msj(5, &v)
    }
    fn nodo(op: &str, de: &[&str], a: &str, atributos: &[(&str, &[u64])]) -> Vec<u8> {
        let mut v: Vec<u8> = de.iter().flat_map(|x| msj(1, x.as_bytes())).collect();
        v.extend(msj(2, a.as_bytes()));
        v.extend(msj(4, op.as_bytes()));
        for (k, e) in atributos {
            let mut b = msj(1, k.as_bytes());
            b.extend(e.iter().flat_map(|x| num(8, *x)));
            v.extend(msj(5, &b));
        }
        msj(1, &v)
    }
    fn puerto(k: u64, nombre: &str, dims: &[u64]) -> Vec<u8> {
        let d: Vec<u8> = dims.iter().flat_map(|x| msj(1, &num(1, *x))).collect();
        let mut v = msj(1, nombre.as_bytes());
        v.extend(msj(2, &msj(1, &msj(2, &d))));
        msj(k, &v)
    }
    fn modelo(partes: &[Vec<u8>], archivo: &str) -> Result<Modelo, String> {
        let p = std::env::temp_dir().join(format!("winsi-{}-{archivo}", std::process::id()));
        std::fs::write(&p, msj(7, &partes.concat())).unwrap();
        let m = Modelo::abrir(&p, 2);
        let _ = std::fs::remove_file(&p);
        m
    }

    #[test]
    fn corre_un_modelo_chico() {
        // Una convolución identidad (por 2) con sesgo -3 y ReLU, sumada a la
        // entrada; y una rama que no lleva a la salida.
        let mut k = vec![0f32; 4 * 9];
        k[4] = 2.0;
        k[3 * 9 + 4] = 2.0;
        let m = modelo(
            &[
                puerto(11, "x", &[1, 2, 9, 7]),
                puerto(12, "y", &[1, 2, 9, 7]),
                pesos("k", &[2, 2, 3, 3], &k),
                pesos("b", &[2], &[-3.0, -3.0]),
                nodo("Conv", &["x", "k", "b"], "c", &[("pads", &[1, 1, 1, 1])]),
                nodo("Relu", &["c"], "r", &[]),
                nodo("Sigmoid", &["r"], "sobra", &[]),
                nodo("Add", &["r", "x"], "y", &[]),
            ],
            "chico.onnx",
        )
        .unwrap();
        // La ReLU se junta con la convolución y la rama que sobra se va.
        assert_eq!(m.pasos.len(), 2);
        let x: Vec<f32> = (0..2 * 63).map(|i| (i % 5) as f32).collect();
        let (f, y) = m.correr(&x).unwrap();
        assert_eq!(f, [2, 9, 7]);
        for (x, y) in x.iter().zip(&y) {
            let d = (2.0 * x - 3.0).max(0.0) + x;
            assert!((y - d).abs() < 1e-4, "{y} en vez de {d}");
        }
        assert!(m.correr(&x[1..]).is_err());
    }

    #[test]
    fn lo_que_no_sabe_hacer_da_error_al_abrir() {
        let e = modelo(
            &[
                puerto(11, "x", &[1, 2, 4, 4]),
                puerto(12, "y", &[1, 2, 4, 4]),
                nodo("Einsum", &["x"], "y", &[]),
            ],
            "raro.onnx",
        )
        .err()
        .unwrap();
        assert!(e.contains("Einsum"), "{e}");
        assert!(modelo(&[vec![0xFF; 40]], "basura.onnx").is_err());
        assert!(modelo(&[puerto(11, "x", &[1, 1, 1 << 40, 1])], "enorme.onnx").is_err());
    }
}

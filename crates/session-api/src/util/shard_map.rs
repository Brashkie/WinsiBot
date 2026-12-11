// SPDX-License-Identifier: GPL-3.0-or-later
//! Un mapa concurrente por particiones: lo que se usaba de dashmap, sin él.
//!
//! N `RwLock<HashMap>` y cada clave en la partición que le toca por su hash:
//! dos hilos con claves distintas casi nunca esperan el mismo lock. Los
//! nombres son los de dashmap (`entry().or_insert_with()`, `get`, `get_mut`,
//! `retain`…), así que quien lo usa no cambió.
//!
//! `Ref` y `RefMut` guardan el lock de su partición mientras viven, como en
//! dashmap: no se puede pedir otra clave de la misma partición teniendo uno
//! (se trabaría).

use std::borrow::Borrow;
use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hash};
use std::ops::{Deref, DerefMut};
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

pub struct ShardMap<K, V> {
    particiones: Box<[RwLock<HashMap<K, V>>]>,
    hasher: RandomState,
}

impl<K: Hash + Eq, V> Default for ShardMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

/// Un valor leído; la partición queda bloqueada para escribir mientras vive.
pub struct Ref<'a, K, V> {
    _guardia: RwLockReadGuard<'a, HashMap<K, V>>,
    valor: *const V,
}

/// Un valor para modificar; la partición queda bloqueada mientras vive.
pub struct RefMut<'a, K, V> {
    _guardia: RwLockWriteGuard<'a, HashMap<K, V>>,
    valor: *mut V,
}

impl<K, V> Deref for Ref<'_, K, V> {
    type Target = V;
    fn deref(&self) -> &V {
        // SAFETY: `valor` apunta dentro del mapa que bloquea `_guardia`; con
        // el lock tomado nadie lo mueve ni lo borra.
        unsafe { &*self.valor }
    }
}

impl<K, V> Deref for RefMut<'_, K, V> {
    type Target = V;
    fn deref(&self) -> &V {
        // SAFETY: como en Ref, con el lock de escritura.
        unsafe { &*self.valor }
    }
}

impl<K, V> DerefMut for RefMut<'_, K, V> {
    fn deref_mut(&mut self) -> &mut V {
        // SAFETY: el lock de escritura es de este RefMut, y `&mut self` impide
        // otra referencia al mismo valor.
        unsafe { &mut *self.valor }
    }
}

/// Una clave por insertar o ya presente (de `entry`).
pub struct Entry<'a, K, V> {
    guardia: RwLockWriteGuard<'a, HashMap<K, V>>,
    clave: K,
}

impl<'a, K: Hash + Eq, V> Entry<'a, K, V> {
    pub fn or_insert_with(self, f: impl FnOnce() -> V) -> RefMut<'a, K, V> {
        let mut guardia = self.guardia;
        let valor: *mut V = guardia.entry(self.clave).or_insert_with(f);
        RefMut {
            _guardia: guardia,
            valor,
        }
    }

    pub fn or_default(self) -> RefMut<'a, K, V>
    where
        V: Default,
    {
        self.or_insert_with(V::default)
    }
}

fn leer<T>(l: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    l.read().unwrap_or_else(|e| e.into_inner())
}

fn escribir<T>(l: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    l.write().unwrap_or_else(|e| e.into_inner())
}

impl<K: Hash + Eq, V> ShardMap<K, V> {
    /// Una partición por núcleo, redondeado a potencia de 2.
    pub fn new() -> Self {
        let n = std::thread::available_parallelism().map_or(4, |n| n.get()) * 4;
        Self::with_capacity_and_shard_amount(0, n)
    }

    pub fn with_capacity_and_shard_amount(capacidad: usize, particiones: usize) -> Self {
        let n = particiones.max(1).next_power_of_two();
        let por = capacidad.div_ceil(n);
        Self {
            particiones: (0..n)
                .map(|_| RwLock::new(HashMap::with_capacity(por)))
                .collect(),
            hasher: RandomState::new(),
        }
    }

    fn particion<Q: Hash + ?Sized>(&self, k: &Q) -> &RwLock<HashMap<K, V>> {
        // Los bits altos: el HashMap de adentro usa los bajos.
        let h = self.hasher.hash_one(k);
        let i = (h >> 32) as usize & (self.particiones.len() - 1);
        &self.particiones[i]
    }

    pub fn entry(&self, clave: K) -> Entry<'_, K, V> {
        Entry {
            guardia: escribir(self.particion(&clave)),
            clave,
        }
    }

    pub fn get<Q: Hash + Eq + ?Sized>(&self, k: &Q) -> Option<Ref<'_, K, V>>
    where
        K: Borrow<Q>,
    {
        let guardia = leer(self.particion(k));
        let valor: *const V = guardia.get(k)?;
        Some(Ref {
            _guardia: guardia,
            valor,
        })
    }

    pub fn get_mut<Q: Hash + Eq + ?Sized>(&self, k: &Q) -> Option<RefMut<'_, K, V>>
    where
        K: Borrow<Q>,
    {
        let mut guardia = escribir(self.particion(k));
        let valor: *mut V = guardia.get_mut(k)?;
        Some(RefMut {
            _guardia: guardia,
            valor,
        })
    }

    pub fn insert(&self, k: K, v: V) -> Option<V> {
        escribir(self.particion(&k)).insert(k, v)
    }

    pub fn remove<Q: Hash + Eq + ?Sized>(&self, k: &Q) -> Option<(K, V)>
    where
        K: Borrow<Q>,
    {
        escribir(self.particion(k)).remove_entry(k)
    }

    pub fn contains_key<Q: Hash + Eq + ?Sized>(&self, k: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        leer(self.particion(k)).contains_key(k)
    }

    /// Cuántas claves hay (bloquea las particiones de a una).
    pub fn len(&self) -> usize {
        self.particiones.iter().map(|p| leer(p).len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.particiones.iter().all(|p| leer(p).is_empty())
    }

    /// Deja solo lo que `f` acepta, partición por partición.
    pub fn retain(&self, mut f: impl FnMut(&K, &mut V) -> bool) {
        for p in self.particiones.iter() {
            escribir(p).retain(|k, v| f(k, v));
        }
    }

    /// `f` sobre cada par, partición por partición.
    pub fn for_each(&self, mut f: impl FnMut(&K, &V)) {
        for p in self.particiones.iter() {
            for (k, v) in leer(p).iter() {
                f(k, v);
            }
        }
    }

    /// `f` sobre cada par, partición por partición, y lo que devuelve.
    pub fn map_collect<T>(&self, mut f: impl FnMut(&K, &V) -> T) -> Vec<T> {
        let mut v = Vec::new();
        for p in self.particiones.iter() {
            v.extend(leer(p).iter().map(|(k, x)| f(k, x)));
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn hace_lo_de_un_mapa() {
        let m: ShardMap<String, u32> = ShardMap::new();
        *m.entry("a".into()).or_insert_with(|| 1) += 10;
        *m.entry("a".into()).or_default() += 1;
        m.insert("b".into(), 2);
        assert_eq!(*m.get("a").unwrap(), 12);
        *m.get_mut("b").unwrap() = 5;
        assert_eq!(m.len(), 2);
        assert!(m.contains_key("b"));
        m.retain(|_, v| *v > 10);
        assert_eq!(m.len(), 1);
        assert_eq!(m.remove("a"), Some(("a".into(), 12)));
        assert!(m.is_empty() && m.get("a").is_none());
    }

    #[test]
    fn varios_hilos_no_pierden_nada() {
        let m: Arc<ShardMap<u32, u64>> = Arc::new(ShardMap::with_capacity_and_shard_amount(64, 8));
        let hilos: Vec<_> = (0..8)
            .map(|h| {
                let m = m.clone();
                std::thread::spawn(move || {
                    for i in 0..10_000u32 {
                        *m.entry(i % 97).or_default() += h as u64 + 1;
                    }
                })
            })
            .collect();
        for h in hilos {
            h.join().unwrap();
        }
        let total: u64 = m.map_collect(|_, v| *v).into_iter().sum();
        assert_eq!(total, 10_000 * (1..=8).sum::<u64>());
        assert_eq!(m.len(), 97);
    }
}

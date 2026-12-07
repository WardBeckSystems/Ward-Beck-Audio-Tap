// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! A map that keeps insertion order like a JavaScript Map: setting a key that is there keeps its
//! place, deleting one keeps the order of the rest, and a key set again after a delete goes last.

use std::collections::HashMap;
use std::hash::Hash;

#[derive(Clone, Debug)]
pub struct OMap<K, V> {
    slots: Vec<Option<(K, V)>>,
    index: HashMap<K, usize>,
}

impl<K: Hash + Eq + Clone, V> Default for OMap<K, V> {
    fn default() -> Self {
        Self { slots: Vec::new(), index: HashMap::new() }
    }
}

impl<K: Hash + Eq + Clone, V> OMap<K, V> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.index.len()
    }

    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    pub fn contains_key(&self, k: &K) -> bool {
        self.index.contains_key(k)
    }

    pub fn get(&self, k: &K) -> Option<&V> {
        self.index.get(k).and_then(|&i| self.slots[i].as_ref()).map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, k: &K) -> Option<&mut V> {
        match self.index.get(k) {
            Some(&i) => self.slots[i].as_mut().map(|(_, v)| v),
            None => None,
        }
    }

    pub fn set(&mut self, k: K, v: V) {
        if let Some(&i) = self.index.get(&k) {
            self.slots[i] = Some((k, v));
        } else {
            self.index.insert(k.clone(), self.slots.len());
            self.slots.push(Some((k, v)));
        }
    }

    pub fn remove(&mut self, k: &K) -> Option<V> {
        let i = self.index.remove(k)?;
        let out = self.slots[i].take().map(|(_, v)| v);
        if self.slots.len() > 64 && self.index.len() * 2 < self.slots.len() {
            self.compact();
        }
        out
    }

    pub fn clear(&mut self) {
        self.slots.clear();
        self.index.clear();
    }

    fn compact(&mut self) {
        let slots = std::mem::take(&mut self.slots);
        self.index.clear();
        for (k, v) in slots.into_iter().flatten() {
            self.index.insert(k.clone(), self.slots.len());
            self.slots.push(Some((k, v)));
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.slots.iter().filter_map(|s| s.as_ref().map(|(k, v)| (k, v)))
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.iter().map(|(_, v)| v)
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut V> {
        self.slots.iter_mut().filter_map(|s| s.as_mut().map(|(_, v)| v))
    }

    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.iter().map(|(k, _)| k)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_javascript_map_order() {
        let mut m = OMap::new();
        m.set(3, 'a');
        m.set(1, 'b');
        m.set(2, 'c');
        m.set(3, 'd');
        assert_eq!(m.iter().map(|(k, v)| (*k, *v)).collect::<Vec<_>>(), vec![(3, 'd'), (1, 'b'), (2, 'c')]);
        m.remove(&1);
        m.set(1, 'e');
        assert_eq!(m.keys().copied().collect::<Vec<_>>(), vec![3, 2, 1]);
        for i in 10..200 {
            m.set(i, 'x');
        }
        for i in 10..190 {
            m.remove(&i);
        }
        assert_eq!(m.len(), 13);
        assert_eq!(m.keys().take(4).copied().collect::<Vec<_>>(), vec![3, 2, 1, 190]);
    }
}

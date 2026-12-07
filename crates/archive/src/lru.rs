//! A weighted LRU. Links are keys so removal and promotion need no list walk.
use std::collections::HashMap;
use std::hash::Hash;

struct Entry<K, V> {
    value: V,
    weight: usize,
    older: Option<K>,
    newer: Option<K>,
}

pub(crate) struct Lru<K, V> {
    entries: HashMap<K, Entry<K, V>>,
    oldest: Option<K>,
    newest: Option<K>,
    weight: usize,
    budget: usize,
}

impl<K: Copy + Eq + Hash, V> Lru<K, V> {
    pub fn new(budget: usize) -> Self {
        Self { entries: HashMap::new(), oldest: None, newest: None, weight: 0, budget }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn pop_oldest(&mut self) -> Option<K> {
        let key = self.oldest?;
        self.remove(key);
        Some(key)
    }

    pub fn remove(&mut self, key: K) -> Option<V> {
        let entry = self.entries.remove(&key)?;
        if let Some(k) = entry.older {
            self.entries.get_mut(&k).unwrap().newer = entry.newer;
        } else {
            self.oldest = entry.newer;
        }
        if let Some(k) = entry.newer {
            self.entries.get_mut(&k).unwrap().older = entry.older;
        } else {
            self.newest = entry.older;
        }
        self.weight -= entry.weight;
        Some(entry.value)
    }

    pub fn insert(&mut self, key: K, value: V, weight: usize) -> Option<V> {
        self.remove(key);
        if weight > self.budget {
            return Some(value);
        }
        let older = self.newest.replace(key);
        if let Some(k) = older {
            self.entries.get_mut(&k).unwrap().newer = Some(key);
        } else {
            self.oldest = Some(key);
        }
        self.entries.insert(key, Entry { value, weight, older, newer: None });
        self.weight += weight;
        let mut evicted = None;
        while self.weight > self.budget {
            evicted = self.remove(self.oldest.unwrap());
        }
        evicted
    }

    pub fn get(&mut self, key: K) -> Option<V>
    where
        V: Clone,
    {
        if self.newest == Some(key) {
            return Some(self.entries[&key].value.clone());
        }
        let weight = self.entries.get(&key)?.weight;
        let value = self.remove(key).unwrap();
        let result = value.clone();
        self.insert(key, value, weight);
        Some(result)
    }
}

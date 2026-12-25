//! Compiler-internal map and set aliases.
//!
//! Source text is not currently a hash-flooding security boundary, so the
//! compiler uses a small deterministic FxHash-style hasher instead of the
//! standard library's randomly seeded SipHash. Revisit this choice if the
//! compiler ever processes untrusted source across a trust boundary.

use std::hash::{BuildHasherDefault, Hash, Hasher};

const FX_K: u64 = 0x517cc1b727220a95;

#[derive(Clone, Default)]
pub(crate) struct FxHasher {
    hash: u64,
}

impl FxHasher {
    #[inline]
    fn add(&mut self, word: u64) {
        self.hash = (self.hash.rotate_left(5) ^ word).wrapping_mul(FX_K);
    }
}

impl Hasher for FxHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.hash
    }

    #[inline]
    fn write(&mut self, mut bytes: &[u8]) {
        while bytes.len() >= 8 {
            let (chunk, rest) = bytes.split_at(8);
            self.add(u64::from_ne_bytes(chunk.try_into().unwrap()));
            bytes = rest;
        }
        if bytes.len() >= 4 {
            let (chunk, rest) = bytes.split_at(4);
            self.add(u64::from(u32::from_ne_bytes(chunk.try_into().unwrap())));
            bytes = rest;
        }
        if bytes.len() >= 2 {
            let (chunk, rest) = bytes.split_at(2);
            self.add(u64::from(u16::from_ne_bytes(chunk.try_into().unwrap())));
            bytes = rest;
        }
        if let Some(&byte) = bytes.first() {
            self.add(u64::from(byte));
        }
    }

    #[inline]
    fn write_u8(&mut self, value: u8) {
        self.add(u64::from(value));
    }

    #[inline]
    fn write_u16(&mut self, value: u16) {
        self.add(u64::from(value));
    }

    #[inline]
    fn write_u32(&mut self, value: u32) {
        self.add(u64::from(value));
    }

    #[inline]
    fn write_u64(&mut self, value: u64) {
        self.add(value);
    }

    #[inline]
    fn write_usize(&mut self, value: usize) {
        self.add(value as u64);
    }
}

pub(crate) type HashMap<K, V> = std::collections::HashMap<K, V, BuildHasherDefault<FxHasher>>;
pub(crate) type HashSet<T> = std::collections::HashSet<T, BuildHasherDefault<FxHasher>>;

pub(crate) fn map_from<const N: usize, K: Eq + Hash, V>(entries: [(K, V); N]) -> HashMap<K, V> {
    entries.into_iter().collect()
}

pub(crate) fn set_from<const N: usize, T: Eq + Hash>(items: [T; N]) -> HashSet<T> {
    items.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash_one<T: Hash>(value: &T) -> u64 {
        let mut hasher = FxHasher::default();
        value.hash(&mut hasher);
        hasher.finish()
    }

    #[test]
    fn fx_hasher_is_deterministic_and_distinguishes_inputs() {
        assert_eq!(hash_one(&"alpha"), hash_one(&"alpha".to_owned()));
        assert_ne!(hash_one(&"alpha"), hash_one(&"beta"));
        assert_ne!(hash_one(&1_i64), hash_one(&2_i64));
    }

    #[test]
    fn aliases_support_default_construction_and_collection() {
        let mut map: HashMap<String, i64> = HashMap::default();
        map.insert("answer".to_owned(), 42);
        assert_eq!(map.get("answer"), Some(&42));

        let set: HashSet<i64> = [1, 2, 3].into_iter().collect();
        assert!(set.contains(&2));
        assert_eq!(set_from([1, 2]).len(), 2);
    }
}

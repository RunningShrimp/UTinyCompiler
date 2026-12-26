//! Simple append-only string interner with typed indices.

use std::collections::HashMap;

/// Typed index referencing a string owned by a [`StringInterner`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InternedStr(pub u32);

/// Deterministic arena string interner.
#[derive(Debug, Default, Clone)]
pub struct StringInterner {
    strings: Vec<String>,
    map: HashMap<String, InternedStr>,
}

impl StringInterner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn intern(&mut self, value: &str) -> InternedStr {
        if let Some(&id) = self.map.get(value) {
            return id;
        }
        let id = InternedStr(u32::try_from(self.strings.len()).expect("interner u32 overflow"));
        let owned = value.to_owned();
        self.strings.push(owned.clone());
        self.map.insert(owned, id);
        id
    }

    pub fn resolve(&self, id: InternedStr) -> &str {
        self.strings[id.0 as usize].as_str()
    }

    pub fn len(&self) -> usize {
        self.strings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.strings.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::StringInterner;

    #[test]
    fn interner_deduplicates_and_resolves() {
        let mut i = StringInterner::new();
        let a = i.intern("main");
        let b = i.intern("foo");
        let a2 = i.intern("main");
        assert_eq!(a, a2);
        assert_ne!(a, b);
        assert_eq!(i.resolve(a), "main");
        assert_eq!(i.resolve(b), "foo");
        assert_eq!(i.len(), 2);
    }
}

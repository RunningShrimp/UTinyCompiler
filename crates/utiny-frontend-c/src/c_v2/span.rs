//! Compact file-interned spans, token locations, and fast two-level lexical scope stack.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use utiny_base::diagnostic::{SourceSpan, find_similar_name as base_find_similar_name};
use utiny_base::hash::FxBuildHasher;

/// Compact interned file handle into a [`FileTable`]. `FileId(0)` is always `""`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileId(pub u32);

/// Compact 12-byte `Copy` source span referencing a [`FileTable`] entry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CSpan {
    pub file: FileId,
    pub start: u32,
    pub end: u32,
}

impl CSpan {
    #[inline]
    pub const fn empty() -> Self {
        Self {
            file: FileId(0),
            start: 0,
            end: 0,
        }
    }

    #[inline]
    pub fn merge(&self, end: &CSpan) -> CSpan {
        if self.file == end.file && end.end >= self.start {
            CSpan {
                file: self.file,
                start: self.start,
                end: end.end,
            }
        } else {
            *self
        }
    }
}

/// Compact 20-byte `Copy` token location carrying zero `Arc` clones.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CTokenLoc {
    pub file: FileId,
    pub line: u32,
    pub col: u32,
    pub byte_start: u32,
    pub byte_end: u32,
}

impl CTokenLoc {
    #[inline]
    pub const fn empty() -> Self {
        Self {
            file: FileId(0),
            line: 1,
            col: 1,
            byte_start: 0,
            byte_end: 0,
        }
    }

    #[inline]
    pub const fn to_cspan(self) -> CSpan {
        CSpan {
            file: self.file,
            start: self.byte_start,
            end: self.byte_end,
        }
    }
}

/// Deterministic lookup-only file path interning table (`FileId(0)` reserved for `""`).
#[derive(Debug, Clone)]
pub struct FileTable {
    files: Vec<Arc<str>>,
    index: HashMap<Arc<str>, FileId, FxBuildHasher>,
    last: Option<(Arc<str>, FileId)>,
}

impl Default for FileTable {
    fn default() -> Self {
        Self::new()
    }
}

impl FileTable {
    pub fn new() -> Self {
        let empty: Arc<str> = Arc::from("");
        let mut index = HashMap::with_hasher(FxBuildHasher);
        index.insert(Arc::clone(&empty), FileId(0));
        Self {
            files: vec![empty],
            index,
            last: None,
        }
    }

    #[inline]
    pub fn intern_arc(&mut self, path: &Arc<str>) -> FileId {
        if let Some((ref last_arc, id)) = self.last {
            if Arc::ptr_eq(last_arc, path) {
                return id;
            }
        }
        let id = if let Some(&existing) = self.index.get(path.as_ref()) {
            existing
        } else {
            let next = FileId(u32::try_from(self.files.len()).unwrap_or(u32::MAX));
            self.files.push(Arc::clone(path));
            self.index.insert(Arc::clone(path), next);
            next
        };
        self.last = Some((Arc::clone(path), id));
        id
    }

    #[inline]
    pub fn intern_str(&mut self, path: &str) -> FileId {
        if path.is_empty() {
            return FileId(0);
        }
        if let Some((ref last_arc, id)) = self.last {
            if last_arc.as_ref() == path {
                return id;
            }
        }
        if let Some(&existing) = self.index.get(path) {
            self.last = Some((Arc::clone(&self.files[existing.0 as usize]), existing));
            return existing;
        }
        let arc: Arc<str> = Arc::from(path);
        let next = FileId(u32::try_from(self.files.len()).unwrap_or(u32::MAX));
        self.files.push(Arc::clone(&arc));
        self.index.insert(Arc::clone(&arc), next);
        self.last = Some((arc, next));
        next
    }

    #[inline]
    pub fn get(&self, path: &str) -> Option<FileId> {
        self.index.get(path).copied()
    }

    #[inline]
    pub fn path(&self, id: FileId) -> &str {
        self.files.get(id.0 as usize).map(Arc::as_ref).unwrap_or("")
    }

    #[inline]
    pub fn to_source_span(&self, span: CSpan) -> SourceSpan {
        SourceSpan {
            file: self.path(span.file).to_owned(),
            start: span.start as usize,
            end: span.end as usize,
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.files.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

/// Two-level deterministic-lookup lexical scope stack using [`FxBuildHasher`] + undo trail.
///
/// Lookup order: active local bindings (innermost shadowing outer via undo trail)
/// followed by root scope bindings. HashMap iteration is never exposed unsorted.
#[derive(Debug, Clone)]
pub struct FastScopeStack<V: Copy> {
    root: HashMap<String, V, FxBuildHasher>,
    locals: HashMap<String, (u32, V), FxBuildHasher>,
    trail: Vec<(String, Option<(u32, V)>)>,
    scope_marks: Vec<usize>,
    depth: u32,
}

impl<V: Copy> Default for FastScopeStack<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V: Copy> FastScopeStack<V> {
    pub fn new() -> Self {
        Self {
            root: HashMap::with_hasher(FxBuildHasher),
            locals: HashMap::with_hasher(FxBuildHasher),
            trail: Vec::new(),
            scope_marks: Vec::new(),
            depth: 0,
        }
    }

    #[inline]
    pub fn depth(&self) -> usize {
        self.depth as usize
    }

    #[inline]
    pub fn push(&mut self) {
        if self.depth >= 1 {
            self.scope_marks.push(self.trail.len());
        }
        self.depth += 1;
    }

    #[inline]
    pub fn pop(&mut self) -> Option<()> {
        if self.depth == 0 {
            return None;
        }
        if self.depth == 1 {
            self.root.clear();
            self.locals.clear();
            self.trail.clear();
            self.scope_marks.clear();
            self.depth = 0;
            return Some(());
        }
        let mark = self.scope_marks.pop().expect("matching scope mark");
        while self.trail.len() > mark {
            let (k, prev) = self.trail.pop().expect("trail entry");
            match prev {
                Some(entry) => {
                    self.locals.insert(k, entry);
                }
                None => {
                    self.locals.remove(&k);
                }
            }
        }
        self.depth -= 1;
        Some(())
    }

    #[inline]
    pub fn define(&mut self, name: impl Into<String>, value: V) {
        if self.depth == 0 {
            return;
        }
        let key = name.into();
        if self.depth == 1 {
            self.root.insert(key, value);
            return;
        }
        let level = self.depth;
        if let Some(entry) = self.locals.get_mut(&key) {
            if entry.0 == level {
                entry.1 = value;
                return;
            }
            let prev = *entry;
            *entry = (level, value);
            self.trail.push((key, Some(prev)));
        } else {
            self.locals.insert(key.clone(), (level, value));
            self.trail.push((key, None));
        }
    }

    #[inline]
    pub fn lookup(&self, name: &str) -> Option<&V> {
        self.locals
            .get(name)
            .map(|(_, v)| v)
            .or_else(|| self.root.get(name))
    }

    #[inline]
    pub fn lookup_in_current(&self, name: &str) -> Option<&V> {
        if self.depth == 0 {
            None
        } else if self.depth == 1 {
            self.root.get(name)
        } else {
            self.locals
                .get(name)
                .and_then(|(lvl, v)| (*lvl == self.depth).then_some(v))
        }
    }

    #[inline]
    pub fn lookup_in_root(&self, name: &str) -> Option<&V> {
        if self.depth == 0 {
            None
        } else {
            self.root.get(name)
        }
    }

    #[inline]
    pub fn define_in_root(&mut self, name: impl Into<String>, value: V) {
        if self.depth >= 1 {
            self.root.insert(name.into(), value);
        }
    }

    /// Exports the root scope into a deterministically ordered `BTreeMap`.
    pub fn to_root_btree(&self) -> BTreeMap<String, V> {
        self.root.iter().map(|(k, &v)| (k.clone(), v)).collect()
    }

    /// Suggests the closest visible identifier with deterministic lexicographic tie-breaking.
    pub fn find_similar_name(&self, target: &str) -> Option<&str> {
        let mut candidates: Vec<&str> = Vec::with_capacity(self.root.len() + self.locals.len());
        candidates.extend(self.root.keys().map(String::as_str));
        candidates.extend(self.locals.keys().map(String::as_str));
        candidates.sort_unstable();
        candidates.dedup();
        base_find_similar_name(target, candidates)
    }
}

#[cfg(test)]
mod tests {
    use std::mem::size_of;
    use std::sync::Arc;

    use crate::c_v2::CToken;
    use crate::c_v2::span::{CSpan, CTokenLoc, FastScopeStack, FileId, FileTable};

    #[test]
    fn test_v2_w8_perf_01_cspan_file_table_and_fast_scope_stack() {
        assert_eq!(size_of::<CSpan>(), 12);
        assert_eq!(size_of::<CTokenLoc>(), 20);
        assert!(
            size_of::<CToken>() <= 72,
            "CToken size must be <= 72B, got {}",
            size_of::<CToken>()
        );

        let mut ft = FileTable::new();
        assert_eq!(ft.path(FileId::default()), "");
        let arc_a: Arc<str> = Arc::from("include/foo.h");
        let arc_a_same = Arc::clone(&arc_a);
        let arc_a_dup: Arc<str> = Arc::from("include/foo.h");
        let arc_b: Arc<str> = Arc::from("src/bar.c");
        let id_a1 = ft.intern_arc(&arc_a);
        let id_a2 = ft.intern_arc(&arc_a_same);
        let id_a3 = ft.intern_arc(&arc_a_dup);
        let id_b = ft.intern_arc(&arc_b);
        assert_eq!(id_a1, id_a2);
        assert_eq!(id_a1, id_a3);
        assert_ne!(id_a1, id_b);
        assert_eq!(ft.path(id_a1), "include/foo.h");
        assert_eq!(ft.path(id_b), "src/bar.c");
        assert_eq!(ft.intern_str("src/bar.c"), id_b);
        assert_eq!(ft.get("include/foo.h"), Some(id_a1));
        assert_eq!(ft.get("missing.h"), None);
        assert_eq!(ft.len(), 3);

        let sp = CSpan {
            file: id_a1,
            start: 12,
            end: 45,
        };
        let ssp = ft.to_source_span(sp);
        assert_eq!(ssp.file, "include/foo.h");
        assert_eq!(ssp.start, 12);
        assert_eq!(ssp.end, 45);

        let mut sc: FastScopeStack<u32> = FastScopeStack::new();
        assert_eq!(sc.depth(), 0);
        assert_eq!(sc.pop(), None);
        sc.push();
        sc.define("x", 1);
        sc.define("alpha", 10);
        sc.define("gamma", 30);
        assert_eq!(sc.lookup("x"), Some(&1));
        assert_eq!(sc.lookup_in_current("x"), Some(&1));
        assert_eq!(sc.lookup_in_root("x"), Some(&1));

        // Shadowing in nested local scope must unwind cleanly and preserve root access.
        sc.push();
        sc.define("x", 2);
        sc.define("y", 20);
        assert_eq!(sc.lookup("x"), Some(&2));
        assert_eq!(sc.lookup_in_current("x"), Some(&2));
        assert_eq!(sc.lookup_in_current("alpha"), None);
        assert_eq!(sc.lookup_in_root("x"), Some(&1));
        sc.define_in_root("x", 99);
        sc.define_in_root("ext_fn", 77);
        assert_eq!(sc.lookup("x"), Some(&2), "local shadow must remain active");
        assert_eq!(sc.lookup_in_root("x"), Some(&99));
        assert_eq!(sc.lookup("ext_fn"), Some(&77));

        // Same-scope overwrite inside inner scope unwinds to outer shadow.
        sc.push();
        sc.define("x", 3);
        sc.define("x", 4);
        assert_eq!(sc.lookup("x"), Some(&4));
        sc.pop();
        assert_eq!(sc.lookup("x"), Some(&2));
        sc.pop();
        assert_eq!(sc.lookup("x"), Some(&99));
        assert_eq!(sc.lookup("y"), None);
        assert_eq!(sc.lookup("ext_fn"), Some(&77));

        // Deterministic tie-breaking in find_similar_name across root and locals.
        sc.push();
        sc.define("cat", 101);
        sc.define("bat", 102);
        sc.define("hat", 103);
        assert_eq!(sc.find_similar_name("dat"), Some("bat"));
        assert_eq!(sc.find_similar_name("dat"), Some("bat"));
    }
}

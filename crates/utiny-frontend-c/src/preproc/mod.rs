//! Industrial C11/C23/GNU11 PP-token stream preprocessor (`Task 3A.1`).
//!
//! Public entry point: [`preprocess`]. Uses pure [`TargetSpec`] target facts
//! (zero host-target conditional compilation leakage), `BTreeMap`/`BTreeSet` deterministic
//! state, and caches pre-lexed headers across translation units via
//! [`CachedHeaderProvider`].

pub mod directives;
pub mod if_eval;
pub mod lexer;
pub mod macro_expand;
pub mod predefined;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, RwLock};

use utiny_base::diagnostic::DiagnosticLimits;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::hash::FxBuildHasher;
use utiny_frontend_kit::TargetSpec;

pub use directives::{
    is_known_attribute, is_known_builtin, is_known_c_attribute, is_known_feature, lex_header_once,
};
pub use lexer::{
    LexedHeader, PpLocation, PpStrInterner, PpToken, PpTokenKind, lex_pp_tokens, set_expansion_from,
};

/// C language standard governing preprocessor keywords, predefined macros, and diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CStandard {
    C11,
    C23,
    Gnu11,
    Gnu23,
}

impl CStandard {
    pub const fn is_gnu(self) -> bool {
        matches!(self, CStandard::Gnu11 | CStandard::Gnu23)
    }

    pub const fn is_c23(self) -> bool {
        matches!(self, CStandard::C23 | CStandard::Gnu23)
    }

    pub const fn stdc_version(self) -> u64 {
        if self.is_c23() { 202311 } else { 201112 }
    }
}

/// Configuration for [`preprocess`].
#[derive(Debug, Clone)]
pub struct PreprocConfig {
    pub target: TargetSpec,
    pub standard: CStandard,
    pub freestanding: bool,
    pub unsigned_char: bool,
    pub short_wchar: bool,
    pub include_dirs: Vec<String>,
    pub quote_include_dirs: Vec<String>,
    pub system_include_dirs: Vec<String>,
    pub after_include_dirs: Vec<String>,
    pub sysroot: Option<String>,
    pub forced_includes: Vec<String>,
    pub defines: Vec<(String, Option<String>)>,
    pub undefs: Vec<String>,
    pub opt_level: u8,
    pub max_include_depth: usize,
    pub limits: DiagnosticLimits,
}

impl PreprocConfig {
    pub fn new(target: TargetSpec, standard: CStandard) -> Self {
        Self {
            target,
            standard,
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            include_dirs: Vec::new(),
            quote_include_dirs: Vec::new(),
            system_include_dirs: Vec::new(),
            after_include_dirs: Vec::new(),
            sysroot: None,
            forced_includes: Vec::new(),
            defines: Vec::new(),
            undefs: Vec::new(),
            opt_level: 0,
            max_include_depth: 200,
            limits: DiagnosticLimits::default(),
        }
    }
}

/// Visibility mode recorded by `#pragma GCC visibility push(...)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisibilityKind {
    Default,
    Hidden,
    Protected,
}

/// Action recorded by `#pragma pack(...)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackAction {
    Set(Option<u32>),
    Push(Option<String>, Option<u32>),
    Pop(Option<String>),
}

/// `#pragma pack(...)` event positioned in the emitted token stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PragmaPackEvent {
    pub token_index: usize,
    pub action: PackAction,
}

/// `#pragma GCC visibility push/pop` event positioned in the emitted token stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PragmaVisibilityEvent {
    pub token_index: usize,
    pub visibility: Option<VisibilityKind>,
}

/// Output produced by [`preprocess`].
#[derive(Debug, Clone)]
pub struct PreprocOutput {
    pub tokens: Vec<PpToken>,
    pub included_files: BTreeSet<String>,
    pub pragma_packs: Vec<PragmaPackEvent>,
    pub pragma_visibilities: Vec<PragmaVisibilityEvent>,
    pub diagnostics: DiagnosticBag,
}

/// Source provider abstraction for `#include` resolution (pure DI for memory/FS/cache).
pub trait HeaderProvider: Send + Sync {
    fn read_header(&self, path: &str) -> Option<String>;

    fn read_lexed_header(&self, path: &str) -> Option<Arc<LexedHeader>> {
        let content = self.read_header(path)?;
        Some(lex_header_once(path, &content))
    }
}

/// In-memory header provider for unit tests and embedded workspaces.
#[derive(Debug, Clone, Default)]
pub struct MemoryHeaderProvider {
    files: BTreeMap<String, String>,
}

impl MemoryHeaderProvider {
    pub fn new(files: BTreeMap<String, String>) -> Self {
        let norm = files
            .into_iter()
            .map(|(k, v)| (normalize_path(&k), v))
            .collect();
        Self { files: norm }
    }
}

impl HeaderProvider for MemoryHeaderProvider {
    fn read_header(&self, path: &str) -> Option<String> {
        self.files.get(&normalize_path(path)).cloned()
    }
}

/// Filesystem-backed header provider.
#[derive(Debug, Clone, Copy, Default)]
pub struct FsHeaderProvider;

impl HeaderProvider for FsHeaderProvider {
    fn read_header(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }
}

/// Thread-safe cache wrapping any [`HeaderProvider`] to avoid re-lexing hot system/kernel headers.
pub struct CachedHeaderProvider<P: HeaderProvider> {
    inner: P,
    cache: RwLock<HashMap<String, Option<Arc<LexedHeader>>, FxBuildHasher>>,
}

impl<P: HeaderProvider> CachedHeaderProvider<P> {
    pub fn new(inner: P) -> Self {
        Self {
            inner,
            cache: RwLock::new(HashMap::with_hasher(FxBuildHasher)),
        }
    }
}

impl<P: HeaderProvider> HeaderProvider for CachedHeaderProvider<P> {
    fn read_header(&self, path: &str) -> Option<String> {
        self.inner.read_header(path)
    }

    fn read_lexed_header(&self, path: &str) -> Option<Arc<LexedHeader>> {
        let key = normalize_path(path);
        if let Ok(guard) = self.cache.read() {
            if let Some(hit) = guard.get(&key) {
                return hit.clone();
            }
        }
        let loaded = self.inner.read_lexed_header(&key);
        if let Ok(mut guard) = self.cache.write() {
            guard.insert(key, loaded.clone());
        }
        loaded
    }
}

/// Lexically normalizes a path (forward slashes, collapses `.` and `..`).
pub fn normalize_path(path: &str) -> String {
    let bytes = path.as_bytes();
    let is_abs = bytes.first() == Some(&b'/');
    if !bytes.is_empty() && bytes[bytes.len() - 1] != b'/' && !bytes.contains(&b'\\') {
        let mut clean = true;
        let mut i = usize::from(is_abs);
        while i < bytes.len() {
            let start = i;
            while i < bytes.len() && bytes[i] != b'/' {
                i += 1;
            }
            let seg = &bytes[start..i];
            if seg.is_empty() || seg == b"." || seg == b".." {
                clean = false;
                break;
            }
            i += 1;
        }
        if clean {
            return path.to_owned();
        }
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in path.split(['/', '\\']) {
        match seg {
            "" | "." => {}
            ".." => {
                if let Some(&last) = parts.last() {
                    if last != ".." {
                        let _ = parts.pop();
                    } else if !is_abs {
                        parts.push("..");
                    }
                } else if !is_abs {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    let joined = parts.join("/");
    if is_abs { format!("/{joined}") } else { joined }
}

/// Returns the parent directory prefix of a normalized path.
pub fn parent_dir(path: &str) -> String {
    let norm = normalize_path(path);
    match norm.rfind('/') {
        Some(0) => "/".to_owned(),
        Some(idx) => norm[..idx].to_owned(),
        None => String::new(),
    }
}

/// Discovers the compiler builtin header directory (for `<stddef.h>`, `<stdarg.h>`, etc.).
pub fn compiler_builtin_include_dir() -> Option<String> {
    static CACHED: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    CACHED
        .get_or_init(|| {
            if let Ok(out) = Command::new("clang").arg("-print-resource-dir").output() {
                if out.status.success() {
                    let dir = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                    if !dir.is_empty() {
                        let inc = format!("{dir}/include");
                        if Path::new(&inc).is_dir() {
                            return Some(normalize_path(&inc));
                        }
                    }
                }
            }
            for root in ["/usr/lib/clang", "/usr/lib/llvm-18/lib/clang"] {
                if let Ok(rd) = std::fs::read_dir(root) {
                    let mut candidates: Vec<(Vec<u32>, String)> = rd
                        .flatten()
                        .filter_map(|e| {
                            let ver_name = e.file_name().to_string_lossy().into_owned();
                            let inc = format!("{}/include", e.path().display());
                            if !Path::new(&inc).is_dir() {
                                return None;
                            }
                            let key: Vec<u32> = ver_name
                                .split('.')
                                .filter_map(|part| part.parse::<u32>().ok())
                                .collect();
                            Some((key, inc))
                        })
                        .collect();
                    candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
                    if let Some((_, best)) = candidates.pop() {
                        return Some(normalize_path(&best));
                    }
                }
            }
            None
        })
        .clone()
}

/// Computes deterministic default system include directories strictly from [`TargetSpec`] and `sysroot`.
pub fn default_sysroot_include_dirs(target: &TargetSpec, sysroot: Option<&str>) -> Vec<String> {
    let base = sysroot.map(|s| s.trim_end_matches('/')).unwrap_or("");
    let mut dirs = Vec::new();
    if target.is_linux() || target.is_apple() {
        if let Some(builtin) = compiler_builtin_include_dir() {
            dirs.push(builtin);
        }
    }
    if target.is_linux() {
        let multiarch = match target.arch {
            "x86_64" => Some("x86_64-linux-gnu"),
            "aarch64" => Some("aarch64-linux-gnu"),
            _ => None,
        };
        if let Some(ma) = multiarch {
            let d = format!("{base}/usr/include/{ma}");
            if Path::new(&d).is_dir() || sysroot.is_some() {
                dirs.push(normalize_path(&d));
            }
        }
        dirs.push(normalize_path(&format!("{base}/usr/include")));
        if sysroot.is_some() {
            let cross_inc = format!("{base}/include");
            if Path::new(&cross_inc).is_dir() {
                dirs.push(normalize_path(&cross_inc));
            }
        }
    } else if target.is_apple() {
        dirs.push(normalize_path(&format!("{base}/usr/include")));
    }
    dirs
}

/// Runs full C11/C23/GNU11 preprocessing on `source`.
pub fn preprocess(
    entry_file: &str,
    source: &str,
    config: &PreprocConfig,
    provider: &dyn HeaderProvider,
) -> PreprocOutput {
    let mut pp = directives::Preprocessor::new(entry_file, config, provider);
    pp.process_forced_includes();
    let file_arc: Arc<str> = Arc::from(normalize_path(entry_file));
    let tokens = lex_pp_tokens(&file_arc, source, &mut pp.diagnostics);
    pp.process_tokens(file_arc.as_ref(), &tokens, None, 0);
    pp.emit_unused_include_warnings();
    PreprocOutput {
        tokens: pp.output,
        included_files: pp.included_files,
        pragma_packs: pp.pragma_packs,
        pragma_visibilities: pp.pragma_visibilities,
        diagnostics: pp.diagnostics,
    }
}

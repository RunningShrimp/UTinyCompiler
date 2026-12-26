//! Deterministic virtual `core` / `alloc` / `std` catalog for `rust2024/0.1` (`SPEC-RUST-001`).

use utiny_base::source::digest_bytes;

// --- rust2024_stdlib_digest_fn ---
/// Deterministic content digest of the virtual Rust 2024 standard library catalog.
pub fn rust2024_stdlib_digest() -> String {
    let mut material = Vec::new();
    material.extend_from_slice(b"utiny.rust2024.stdlib.v1\0");
    for m in SUPPORTED_STD_MODULES {
        material.extend_from_slice(m.as_bytes());
        material.push(b'\n');
    }
    for (p, r) in UNSUPPORTED_HOST_STD_PATHS {
        material.extend_from_slice(p.as_bytes());
        material.push(b'=');
        material.extend_from_slice(r.as_bytes());
        material.push(b'\n');
    }
    digest_bytes(&material)
}

// --- supported_std_modules ---
/// Supported virtual `core`/`alloc`/`std` module prefixes (pure, offline, deterministic).
pub const SUPPORTED_STD_MODULES: &[&str] = &[
    "std",
    "core",
    "alloc",
    "std::collections",
    "alloc::collections",
    "std::collections::btree_map",
    "std::collections::hash_map",
    "std::rc",
    "alloc::rc",
    "std::cell",
    "core::cell",
    "std::boxed",
    "alloc::boxed",
    "std::vec",
    "alloc::vec",
    "std::string",
    "alloc::string",
    "std::option",
    "core::option",
    "std::result",
    "core::result",
    "std::fmt",
    "core::fmt",
    "std::cmp",
    "core::cmp",
    "std::mem",
    "core::mem",
    "std::ops",
    "core::ops",
    "std::iter",
    "core::iter",
    "std::convert",
    "core::convert",
    "std::str",
    "core::str",
    "std::char",
    "core::char",
    "std::marker",
    "core::marker",
    "std::clone",
    "core::clone",
    "std::default",
    "core::default",
    "std::error",
    "core::error",
    "std::slice",
    "core::slice",
    "std::prelude",
    "std::prelude::v1",
    "std::prelude::rust_2024",
    "core::prelude",
    "core::prelude::v1",
    "core::prelude::rust_2024",
];

/// Host-OS / concurrency / raw-memory stdlib paths explicitly excluded by `SPEC-RUST-001` §4
/// (`recognized_unsupported` -> `E-RUST-UNSUPPORTED`).
pub const UNSUPPORTED_HOST_STD_PATHS: &[(&str, &str)] = &[
    (
        "std::thread",
        "OS multithreading (`std::thread`) is outside the deterministic single-VM boundary",
    ),
    (
        "std::fs",
        "host filesystem IO (`std::fs`) is outside the offline deterministic compiler boundary",
    ),
    (
        "std::net",
        "host networking (`std::net`) is outside the offline deterministic compiler boundary",
    ),
    (
        "std::process",
        "host process spawning (`std::process`) is outside the deterministic VM boundary",
    ),
    (
        "std::time",
        "host wall-clock time (`std::time`) is outside the deterministic VM boundary",
    ),
    (
        "std::env",
        "host environment access (`std::env`) is outside the deterministic VM boundary",
    ),
    (
        "std::os",
        "OS-specific extensions (`std::os`) are outside the deterministic VM boundary",
    ),
    (
        "std::ffi",
        "foreign function interface (`std::ffi`) is outside the Safe Rust 2024 VM boundary",
    ),
    (
        "std::sync",
        "concurrent synchronization primitives (`std::sync`) are outside the deterministic VM boundary",
    ),
    (
        "alloc::sync",
        "concurrent synchronization primitives (`alloc::sync`) are outside the deterministic VM boundary",
    ),
    (
        "std::mem::transmute",
        "`std::mem::transmute` performs unchecked memory reinterpretation and is unsupported",
    ),
    (
        "core::mem::transmute",
        "`core::mem::transmute` performs unchecked memory reinterpretation and is unsupported",
    ),
    (
        "std::ptr",
        "raw pointer memory manipulation (`std::ptr`) is outside the Safe Rust 2024 boundary",
    ),
    (
        "core::ptr",
        "raw pointer memory manipulation (`core::ptr`) is outside the Safe Rust 2024 boundary",
    ),
];

/// Returns true if `crate_name` is one of the built-in Rust standard library root crates.
pub fn is_virtual_std_root(crate_name: &str) -> bool {
    matches!(crate_name, "std" | "core" | "alloc")
}

/// Checks if a `::`-joined path hits an explicitly excluded host/unsafe stdlib module or symbol.
pub fn unsupported_host_std_reason(path: &str) -> Option<&'static str> {
    let norm = path.strip_prefix("::").unwrap_or(path);
    for &(prefix, reason) in UNSUPPORTED_HOST_STD_PATHS {
        if norm == prefix
            || norm
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with("::"))
        {
            return Some(reason);
        }
    }
    None
}

/// Checks if a `::`-joined path is a supported virtual `core`/`alloc`/`std` module or item.
pub fn is_supported_std_path(path: &str) -> bool {
    let norm = path.strip_prefix("::").unwrap_or(path);
    if unsupported_host_std_reason(norm).is_some() {
        return false;
    }
    SUPPORTED_STD_MODULES.iter().any(|&m| {
        norm == m
            || norm
                .strip_prefix(m)
                .is_some_and(|rest| rest.starts_with("::"))
    })
}

/// Built-in prelude & virtual stdlib symbol kinds mapped from canonical paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum VirtualStdSymbol {
    // Types / containers / smart pointers
    Box,
    Rc,
    RefCell,
    Vec,
    String,
    BTreeMap,
    HashMap,
    Option,
    Result,
    Ordering,
    Formatter,
    // Prelude enum variants
    Some,
    None,
    Ok,
    Err,
    // Built-in traits
    TraitCopy,
    TraitClone,
    TraitDebug,
    TraitDisplay,
    TraitPartialEq,
    TraitEq,
    TraitPartialOrd,
    TraitOrd,
    TraitDefault,
    TraitDrop,
    TraitFrom,
    TraitInto,
    TraitTryFrom,
    TraitTryInto,
    TraitIterator,
    TraitIntoIterator,
    TraitFromStr,
    TraitIndex,
    TraitIndexMut,
    TraitDeref,
    TraitDerefMut,
    TraitError,
    TraitWrite,
    // Built-in free functions
    FnDrop,
    FnSwap,
    FnReplace,
    FnTake,
    FnMin,
    FnMax,
    FnCharFromU32,
}

/// Resolves a canonical `std::...` / `core::...` / `alloc::...` path to a virtual stdlib symbol.
pub fn resolve_virtual_std_symbol(segments: &[String]) -> Option<VirtualStdSymbol> {
    if segments.is_empty() || !is_virtual_std_root(&segments[0]) {
        return None;
    }
    let last = segments.last()?.as_str();
    let mid: Vec<&str> = segments[1..segments.len().saturating_sub(1)]
        .iter()
        .map(String::as_str)
        .collect();
    match (mid.as_slice(), last) {
        (["boxed"], "Box") | (["prelude", ..], "Box") => Some(VirtualStdSymbol::Box),
        (["rc"], "Rc") => Some(VirtualStdSymbol::Rc),
        (["cell"], "RefCell") => Some(VirtualStdSymbol::RefCell),
        (["vec"], "Vec") | (["prelude", ..], "Vec") => Some(VirtualStdSymbol::Vec),
        (["string"], "String") | (["prelude", ..], "String") => Some(VirtualStdSymbol::String),
        (["collections"] | ["collections", "btree_map"], "BTreeMap") => {
            Some(VirtualStdSymbol::BTreeMap)
        }
        (["collections"] | ["collections", "hash_map"], "HashMap") => {
            Some(VirtualStdSymbol::HashMap)
        }
        (["option"], "Option") | (["prelude", ..], "Option") => Some(VirtualStdSymbol::Option),
        (["option", "Option"], "Some") | (["prelude", ..], "Some") => Some(VirtualStdSymbol::Some),
        (["option", "Option"], "None") | (["prelude", ..], "None") => Some(VirtualStdSymbol::None),
        (["result"], "Result") | (["prelude", ..], "Result") => Some(VirtualStdSymbol::Result),
        (["result", "Result"], "Ok") | (["prelude", ..], "Ok") => Some(VirtualStdSymbol::Ok),
        (["result", "Result"], "Err") | (["prelude", ..], "Err") => Some(VirtualStdSymbol::Err),
        (["cmp"], "Ordering") => Some(VirtualStdSymbol::Ordering),
        (["fmt"], "Formatter") => Some(VirtualStdSymbol::Formatter),
        (["fmt"], "Display") => Some(VirtualStdSymbol::TraitDisplay),
        (["fmt"], "Debug") => Some(VirtualStdSymbol::TraitDebug),
        (["fmt"], "Write") => Some(VirtualStdSymbol::TraitWrite),
        (["fmt"], "Result") => Some(VirtualStdSymbol::Result),
        (["marker"], "Copy") | (["prelude", ..], "Copy") => Some(VirtualStdSymbol::TraitCopy),
        (["clone"], "Clone") | (["prelude", ..], "Clone") => Some(VirtualStdSymbol::TraitClone),
        (["cmp"], "PartialEq") | (["prelude", ..], "PartialEq") => {
            Some(VirtualStdSymbol::TraitPartialEq)
        }
        (["cmp"], "Eq") | (["prelude", ..], "Eq") => Some(VirtualStdSymbol::TraitEq),
        (["cmp"], "PartialOrd") | (["prelude", ..], "PartialOrd") => {
            Some(VirtualStdSymbol::TraitPartialOrd)
        }
        (["cmp"], "Ord") | (["prelude", ..], "Ord") => Some(VirtualStdSymbol::TraitOrd),
        (["default"], "Default") | (["prelude", ..], "Default") => {
            Some(VirtualStdSymbol::TraitDefault)
        }
        (["ops"], "Drop") | (["prelude", ..], "Drop") => Some(VirtualStdSymbol::TraitDrop),
        (["convert"], "From") | (["prelude", ..], "From") => Some(VirtualStdSymbol::TraitFrom),
        (["convert"], "Into") | (["prelude", ..], "Into") => Some(VirtualStdSymbol::TraitInto),
        (["convert"], "TryFrom") | (["prelude", ..], "TryFrom") => {
            Some(VirtualStdSymbol::TraitTryFrom)
        }
        (["convert"], "TryInto") | (["prelude", ..], "TryInto") => {
            Some(VirtualStdSymbol::TraitTryInto)
        }
        (["iter"], "Iterator") | (["prelude", ..], "Iterator") => {
            Some(VirtualStdSymbol::TraitIterator)
        }
        (["iter"], "IntoIterator") | (["prelude", ..], "IntoIterator") => {
            Some(VirtualStdSymbol::TraitIntoIterator)
        }
        (["str"], "FromStr") => Some(VirtualStdSymbol::TraitFromStr),
        (["ops"], "Index") => Some(VirtualStdSymbol::TraitIndex),
        (["ops"], "IndexMut") => Some(VirtualStdSymbol::TraitIndexMut),
        (["ops"], "Deref") => Some(VirtualStdSymbol::TraitDeref),
        (["ops"], "DerefMut") => Some(VirtualStdSymbol::TraitDerefMut),
        (["error"], "Error") => Some(VirtualStdSymbol::TraitError),
        (["mem"], "drop") | (["prelude", ..], "drop") => Some(VirtualStdSymbol::FnDrop),
        (["mem"], "swap") => Some(VirtualStdSymbol::FnSwap),
        (["mem"], "replace") => Some(VirtualStdSymbol::FnReplace),
        (["mem"], "take") => Some(VirtualStdSymbol::FnTake),
        (["cmp"], "min") => Some(VirtualStdSymbol::FnMin),
        (["cmp"], "max") => Some(VirtualStdSymbol::FnMax),
        (["char"], "from_u32") => Some(VirtualStdSymbol::FnCharFromU32),
        _ => None,
    }
}

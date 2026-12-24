//! r18-c95: strict recognition of the synthetic file-scope globals initializer
//! functions emitted by the C frontend. The frontend names them exactly
//! `__utiny_globals_init` or `__utiny_globals_init_<digits>`; the linker later
//! adds a `__m<module-index>_` prefix to linked non-entry functions. Any other
//! function sharing the reserved marker substring (for example a user
//! `__utiny_globals_init_evil`) is not a synthetic initializer.

use super::FunctionIrV2;

const BASE: &str = "__utiny_globals_init";

/// Strip the linker's `__m<digits>_` module prefix when present.
fn strip_module_prefix(name: &str) -> &str {
    let Some(rest) = name.strip_prefix("__m") else {
        return name;
    };
    let digits = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return name;
    }
    match rest[digits..].strip_prefix('_') {
        Some(tail) => tail,
        None => name,
    }
}

fn is_strict_name(name: &str) -> bool {
    if name == BASE {
        return true;
    }
    match name.strip_prefix("__utiny_globals_init_") {
        Some(suffix) => !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()),
        None => false,
    }
}

/// Strict synthetic name used by module IR (frontend/backend/VM scan).
pub fn is_globals_init_name(name: &str) -> bool {
    is_strict_name(name)
}

/// Linked whole-program functions may carry the linker's `__m<digits>_`
/// prefix; both prefixed and unprefixed strict synthetic names are accepted.
pub fn is_globals_init_linked_name(name: &str) -> bool {
    is_strict_name(strip_module_prefix(name))
}

/// Whether a user-visible function's final namespace segment is a reserved
/// synthetic initializer name. Frontends such as Python (`module:fn`) and
/// Rust/MiniLang (`module::fn`) namespace their IR names, but source code
/// naming the reserved function still has to be refused (r18-c97 D1).
pub fn is_reserved_globals_init_user_name(name: &str) -> bool {
    let after_path = name.rsplit("::").next().unwrap_or(name);
    let leaf = after_path.rsplit(':').next().unwrap_or(after_path);
    is_globals_init_name(leaf) || is_globals_init_linked_name(leaf)
}

/// Synthetic initializer function (module IR, unprefixed name).
pub fn is_globals_init(f: &FunctionIrV2) -> bool {
    f.params.is_empty() && f.results.is_empty() && is_globals_init_name(&f.name)
}

/// Synthetic initializer function in a linked whole program.
pub fn is_globals_init_linked(f: &FunctionIrV2) -> bool {
    f.params.is_empty() && f.results.is_empty() && is_globals_init_linked_name(&f.name)
}

/// Whether a name falls anywhere in the reserved synthetic marker namespace.
/// Used only to conservatively reject user collisions.
pub fn mentions_globals_init_marker(name: &str) -> bool {
    name.contains(BASE) || strip_module_prefix(name).contains(BASE)
}

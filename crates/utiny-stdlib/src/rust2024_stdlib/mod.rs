//! Deterministic virtual `core` / `alloc` / `std` catalog for `rust2024/0.1` (`SPEC-RUST-001`).

use utiny_core::source::digest_bytes;

mod rust2024_stdlib_digest_fn;
mod supported_std_modules;

pub use rust2024_stdlib_digest_fn::rust2024_stdlib_digest;
pub use supported_std_modules::{
    SUPPORTED_STD_MODULES, UNSUPPORTED_HOST_STD_PATHS, VirtualStdSymbol, is_supported_std_path,
    is_virtual_std_root, resolve_virtual_std_symbol, unsupported_host_std_reason,
};

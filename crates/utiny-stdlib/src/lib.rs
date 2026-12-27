//! Virtual standard libraries of the built-in frontends (`SPEC-STD-001`):
//! header tables, library sources and the IR modules they compile to.

pub mod cpp20_stdlib;
pub mod go1_stdlib;
pub mod py3_stdlib;
pub mod rust2024_stdlib;

pub use go1_stdlib::{go1_stdlib_archive_digest, virtual_go_stdlib_source};

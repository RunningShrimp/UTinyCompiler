//! r18-c96: reject source declarations of the strict synthetic globals
//! initializer names (`__utiny_globals_init` / `__utiny_globals_init_<digits>`).
//!
//! The C frontend, linker and LIR recognize a function by that exact name as
//! the module's synthetic initializer. A user declaration under the same name
//! would be lowered or replayed as that initializer (B4-R1: the user body was
//! cleared to `return;` and its calls dropped), so the name is reserved by
//! the implementation and refused at every declaration site before any IR
//! exists. The LIR marker collision check stays as a second line of defense.

use super::*;

const RESERVED_INIT_NAME_NOTE: &str =
    "reserved by the implementation (synthetic globals initializer)";

/// `Err(E-C11-DECLARATION)` when `name` is a strict synthetic initializer name.
pub(crate) fn reject_reserved_init_name(
    file: &str,
    name: &str,
    span: Range<usize>,
) -> C11Result<()> {
    if !utiny_ir::v2::is_globals_init_name(name) {
        return Ok(());
    }
    Err(c11_error(
        file,
        span,
        "E-C11-DECLARATION",
        "type_check",
        format!("identifier '{name}' is {RESERVED_INIT_NAME_NOTE}"),
    ))
}

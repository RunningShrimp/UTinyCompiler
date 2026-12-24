//! r18-c95: conservative rejection of user functions whose names collide with
//! the reserved synthetic `__utiny_globals_init` namespace without being a
//! strict synthetic initializer.

use utiny_core::diagnostic::Diagnostic;

use super::support::unsupported_inst;
use super::*;

pub(super) fn collision(functions: &[FunctionIrV2]) -> Option<String> {
    functions
        .iter()
        .find(|f| {
            utiny_ir::v2::mentions_globals_init_marker(&f.name)
                && !utiny_ir::v2::is_globals_init_linked(f)
        })
        .map(|f| f.name.clone())
}

pub(super) fn error(name: &str) -> Box<Diagnostic> {
    unsupported_inst(format!(
        "function \"{name}\" uses the reserved __utiny_globals_init namespace but is not a synthetic globals initializer"
    ))
}

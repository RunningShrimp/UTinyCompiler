//! W12-A (ABI-CC-07): the utiny VM does not execute variadic calls. The
//! native C route carries the tail through `CallDirectVariadic` and its
//! siblings into C text; wherever the VM meets one it reports instead.

use super::*;

/// The diagnostic every VM site reports for a variadic call instruction.
pub(super) fn variadic_call_unsupported() -> Box<Diagnostic> {
    Diagnostic::project_config(
        "E-UNSUPPORTED-FEATURE",
        "the utiny VM does not execute variadic calls (ABI-CC-07: the native C route carries the variadic tail)",
        "build with --backend c11-emit, whose C text keeps the variadic call",
    )
}

//! Freestanding text policy of the `c11-emit` backend (r19-c3 kernel lane).
//!
//! A freestanding entry-less TU includes only clang's freestanding headers,
//! declares the four memory functions the generated code calls with their
//! standard const-qualified prototypes (unless the TU itself defines the C
//! symbol), and refuses the hosted heap / dynamic-alloca runtime shims before
//! any text is produced.

use std::collections::BTreeSet;

use utiny_core::diagnostic::DiagnosticResult;
use utiny_lir::LirFunction;

use super::analysis::ModuleInfo;
use super::writer::Writer;
use crate::spi::native_codegen_error;

/// Headers clang ships without needing any host libc headers.
pub(super) const INCLUDES: [&str; 4] = [
    "#include <stdbool.h>",
    "#include <stddef.h>",
    "#include <stdint.h>",
    "#include <limits.h>",
];

const MEMORY_FUNCTIONS: [&str; 4] = ["memcpy", "memmove", "memset", "memcmp"];

const MEMORY_PROTOTYPES: [(&str, &str); 4] = [
    (
        "memcpy",
        "void *memcpy(void *dst, const void *src, size_t n);",
    ),
    (
        "memmove",
        "void *memmove(void *dst, const void *src, size_t n);",
    ),
    ("memset", "void *memset(void *dst, int c, size_t n);"),
    (
        "memcmp",
        "int memcmp(const void *s1, const void *s2, size_t n);",
    ),
];

/// Refuses a module that needs the hosted heap shim or the dynamic-alloca
/// helper: freestanding has no heap runtime to back them.
pub(super) fn reject_hosted_runtime(info: &ModuleInfo<'_>) -> DiagnosticResult<()> {
    if info.needs.has_heap_shims {
        return Err(native_codegen_error(
            "E-NATIVE-UNSUPPORTED-INST",
            "freestanding lane has no heap runtime: the module calls malloc/calloc/realloc/free, which need the hosted heap shim",
            "remove heap allocation from the module or build it with a hosted (stdlib=true) manifest",
        ));
    }
    if info.needs.has_dyn_alloca {
        return Err(native_codegen_error(
            "E-NATIVE-UNSUPPORTED-INST",
            "freestanding lane has no heap runtime: a runtime-sized alloca needs the hosted heap shim",
            "give the array a constant size or build the module with a hosted (stdlib=true) manifest",
        ));
    }
    Ok(())
}

fn is_memory_name(name: &str) -> bool {
    MEMORY_FUNCTIONS.contains(&name)
}

/// The generated C names of the memory functions this TU defines (exported
/// functions keep their LIR name; absorbed initializers emit no definition).
pub(super) fn defined_memory_functions<'a>(
    functions: &[LirFunction],
    names: &'a [String],
    absorbed_inits: &BTreeSet<String>,
) -> BTreeSet<&'a str> {
    functions
        .iter()
        .enumerate()
        .filter(|(idx, f)| !absorbed_inits.contains(&f.name) && is_memory_name(&names[*idx]))
        .map(|(idx, _)| names[idx].as_str())
        .collect()
}

/// Emits the standard prototypes for whichever of the four memory functions
/// this TU does not define. For a defined one the generated forward
/// declaration and definition are the only declarations.
pub(super) fn write_memory_prototypes(w: &mut Writer, defined: &BTreeSet<&str>) {
    let mut wrote = false;
    for (name, declaration) in MEMORY_PROTOTYPES {
        if defined.contains(name) {
            continue;
        }
        if !wrote {
            w.raw("");
            w.raw("/* Freestanding memory functions the generated code may call. */");
            wrote = true;
        }
        w.raw(declaration);
    }
}

//! LIR → C11 text.
//!
//! The entry point lowers a whole SSA LIR module into ONE self-contained C11
//! translation unit: a generation header, the standard includes, the runtime
//! helper prelude the module actually needs, prototypes for external callees,
//! forward declarations and then the definitions of the program's functions,
//! and finally a real `int main(void)` that calls the LIR `main` and returns
//! its result as the exit status. The output is a pure function of its
//! inputs: no filesystem access, no process spawning, no global state.

mod analysis;
mod arith;
mod asm_inst;
mod call;
mod cast;
mod control;
mod decls_fn;
mod fnctx;
mod funcgen;
mod instgen;
mod memory_inst;
mod prelude;
mod shift;
pub(crate) mod types;
mod writer;

use analysis::{ModuleInfo, analyze_module};
use decls_fn::{write_extern_prototypes, write_forward_decls, write_struct_typedefs};
use funcgen::return_type;
use utiny_core::diagnostic::{DiagnosticResult, LineIndex};
use utiny_lir::LirFunction;
use writer::Writer;

use crate::spi::{CodegenOptions, native_codegen_error};

/// The includes are unconditional: every header is standard C11 and the
/// emitted text stays independent of what the module happens to use.
const INCLUDES: [&str; 8] = [
    "#include <stdbool.h>",
    "#include <stddef.h>",
    "#include <stdint.h>",
    "#include <stdio.h>",
    "#include <stdlib.h>",
    "#include <string.h>",
    "#include <math.h>",
    "#include <limits.h>",
];

/// Lowers a whole SSA LIR program to one self-contained C11 translation unit.
pub fn emit_lir_module_to_c11(
    functions: &[LirFunction],
    opts: &CodegenOptions,
) -> DiagnosticResult<String> {
    let names: Vec<String> = (0..functions.len()).map(fn_name).collect();
    emit_lir_text(
        functions,
        opts,
        &names,
        |_| false,
        &[],
        &std::collections::BTreeSet::new(),
        emit_c_main,
    )
}

/// Emits an entry-less module's C11 text (N-01, AC-NATIVE-12): the exported
/// functions keep their C ABI LIR names so the object's symbols stay linkable,
/// module-internal helpers keep their positional names and stay `static`, and
/// no `int main` wrapper is emitted because the module has no entry function.
pub fn emit_lir_module_to_c11_unlinked(
    functions: &[LirFunction],
    opts: &CodegenOptions,
    exported: &std::collections::BTreeSet<String>,
    global_defs: &[String],
    absorbed_inits: &std::collections::BTreeSet<String>,
) -> DiagnosticResult<String> {
    let names: Vec<String> = functions
        .iter()
        .enumerate()
        .map(|(idx, f)| {
            if exported.contains(&f.name) {
                f.name.clone()
            } else {
                fn_name(idx)
            }
        })
        .collect();
    emit_lir_text(
        functions,
        opts,
        &names,
        |f| exported.contains(&f.name),
        global_defs,
        absorbed_inits,
        |_, _, _| Ok(()),
    )
}

/// Shared C11 text shape: header, includes, prelude, prototypes, declarations,
/// definitions and then the caller's tail (the whole-program route appends the
/// `int main` wrapper; the entry-less route stops after the definitions).
fn emit_lir_text(
    functions: &[LirFunction],
    opts: &CodegenOptions,
    names: &[String],
    exported_of: impl Fn(&LirFunction) -> bool,
    global_defs: &[String],
    absorbed_inits: &std::collections::BTreeSet<String>,
    tail: impl Fn(&mut Writer, &analysis::ModuleInfo, &[LirFunction]) -> DiagnosticResult<()>,
) -> DiagnosticResult<String> {
    let lines: std::collections::BTreeMap<String, LineIndex> = opts
        .sources
        .iter()
        .map(|(k, v)| (k.clone(), LineIndex::from_str(v)))
        .collect();
    let mut anchor: Option<(String, usize)> = None;
    let mut info = analyze_module(functions, opts.safety_checks)?;
    // N-03c: callees whose emitted C name is not the positional one (exported
    // functions keep their LIR name) must be CALLED by that name — drop them
    // from the positional index so `callee_symbol` falls back to the name.
    // Whole-program routes name everything positionally, so this is a no-op
    // there.
    info.index.retain(|_, idx| names[*idx] == fn_name(*idx));
    let mut w = Writer::new();
    write_file_header(&mut w);
    for inc in INCLUDES {
        w.raw(inc);
    }
    w.raw("");
    prelude::write_prelude(&mut w, &info.needs);
    write_struct_typedefs(&mut w, &info, functions);
    write_extern_prototypes(&mut w, &info);
    // N-03c (2026-12-18): forward-declare the module functions BEFORE the
    // data definitions — an address-constant initializer (`&add2` behind a
    // function-pointer global) references the function by name, and the
    // function definitions come last.
    write_forward_decls(&mut w, functions, names, &exported_of, absorbed_inits);
    // N-01b (AC-NATIVE-12): the mutable file-scope globals with their static
    // initializers land right after the runtime prelude.
    for g in global_defs {
        w.raw(g);
    }
    if !global_defs.is_empty() {
        w.raw("");
    }
    for idx in 0..functions.len() {
        if absorbed_inits.contains(&functions[idx].name) {
            continue;
        }
        emit_one_function(
            &mut w,
            &info,
            functions,
            idx,
            opts.safety_checks,
            &lines,
            &opts.sources,
            &mut anchor,
            names,
            &names[idx],
            exported_of(&functions[idx]),
        )?;
    }
    tail(&mut w, &info, functions)?;
    Ok(w.finish())
}

fn write_file_header(w: &mut Writer) {
    w.raw("/* Generated by utiny `c11-emit`: one self-contained C11 translation unit.");
    w.raw(" *");
    w.raw(" * Semantics contract: this text runs exactly like the utiny VM for the");
    w.raw(" * SSA LIR it was lowered from (exit status, stdout bytes and E-VM-* traps).");
    w.raw(" */");
}

#[allow(clippy::too_many_arguments)]
fn emit_one_function(
    w: &mut Writer,
    info: &ModuleInfo,
    functions: &[LirFunction],
    idx: usize,
    safety: bool,
    lines: &std::collections::BTreeMap<String, LineIndex>,
    sources: &std::collections::BTreeMap<String, String>,
    anchor: &mut Option<(String, usize)>,
    names: &[String],
    cname: &str,
    visible: bool,
) -> DiagnosticResult<()> {
    let f = &functions[idx];
    let ctx = &info.ctxs[idx];
    let ret = return_type(idx, &f.results);
    funcgen::emit_function_body(
        w,
        functions,
        idx,
        ctx,
        &info.index,
        names,
        safety,
        &ret,
        lines,
        sources,
        anchor,
        cname,
        visible,
    )?;
    Ok(())
}

fn emit_c_main(
    w: &mut Writer,
    info: &ModuleInfo,
    functions: &[LirFunction],
) -> DiagnosticResult<()> {
    let Some(idx) = info.main_index else {
        // Entry-less unlinked module (N-01): no `int main` wrapper exists.
        return Ok(());
    };
    let f = &functions[idx];
    if !f.params.is_empty() {
        return Err(native_codegen_error(
            "E-NATIVE-UNSUPPORTED-INST",
            format!(
                "the LIR `main` takes {} parameters, but the C entry point is `int main(void)`",
                f.params.len()
            ),
            "emit a module whose `main` has no parameters",
        ));
    }
    if f.results.len() > 1 {
        return Err(native_codegen_error(
            "E-NATIVE-UNSUPPORTED-INST",
            "the LIR `main` returns more than one value, which `int main` cannot express",
            "emit a module whose `main` returns at most one value",
        ));
    }
    let name = fn_name(idx);
    w.raw("");
    w.open("int main(void) {");
    match f.results.first() {
        Some(t) => w.line(&format!("return ({}){name}();", types::c_type(*t))),
        None => {
            w.line(&format!("(void){name}();"));
            w.line("return 0;");
        }
    }
    w.close("}");
    Ok(())
}

/// Positional, collision-free internal name; the LIR name stays in a comment.
pub(crate) fn fn_name(idx: usize) -> String {
    format!("utiny_fn{idx}")
}

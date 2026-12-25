//! Call lowering for the `c11-emit` backend.
//!
//! An internal callee is called by its positional C name, a heap symbol goes
//! to its zero-filling shim and every other external callee keeps its name.
//! The pre-scan half of this file refuses the calls the C cannot express
//! (one that disagrees with its definition, a callee that is not a C
//! identifier) and records what a legal one needs: the heap shims, and a
//! prototype for an external callee the included headers do not declare.

use std::collections::BTreeMap;

use super::analysis::{ExternProto, ScanState, unsupported};
use super::fnctx::FuncCtx;
use super::writer::Writer;
use crate::c11::emit::types::c_type;
use utiny_core::diagnostic::Diagnostic;
use utiny_lir::{LirFunction, LirType, Reg};

/// The C symbol `callee` is called as.
pub fn callee_symbol(callee: &str, index: &BTreeMap<&str, usize>) -> String {
    if let Some(&idx) = index.get(callee) {
        return super::fn_name(idx);
    }
    match callee {
        "malloc" => "utiny_rt_malloc",
        "calloc" => "utiny_rt_calloc",
        "realloc" => "utiny_rt_realloc",
        "free" => "utiny_rt_free",
        other => other,
    }
    .to_owned()
}

/// One call instruction as the pre-scan sees it.
pub(super) struct CallSite<'a> {
    pub f: &'a LirFunction,
    pub has_dst: bool,
    pub ty: Option<LirType>,
    pub callee: &'a str,
    pub args: &'a [Reg],
    /// W13-A: trailing arguments that are a variadic call's tail (0 = none).
    pub variadic_tail: u32,
}

/// The pre-scan of a call.
pub(super) fn scan_call(
    ctx: &FuncCtx,
    site: CallSite<'_>,
    state: &mut ScanState,
) -> Result<(), Box<Diagnostic>> {
    let CallSite {
        f,
        has_dst,
        ty,
        callee,
        args,
        variadic_tail,
    } = site;
    if let Some(&idx) = state.index.get(callee) {
        return check_internal_call(f, &state.functions[idx], has_dst, args, variadic_tail);
    }
    if !is_c_identifier(callee) {
        return Err(unsupported(
            &f.name,
            &format!("an external callee `{callee}` that is not a C identifier"),
        ));
    }
    if has_dst && ty.is_none() {
        return Err(unsupported(
            &f.name,
            &format!("a call to `{callee}` that uses its result without a declared result type"),
        ));
    }
    if is_heap_symbol(callee) {
        state.needs.has_heap_shims = true;
        return Ok(());
    }
    let already_seen = state.seen.iter().any(|s| s == callee);
    if state.needs.freestanding {
        // Freestanding declares every external callee explicitly; the four
        // memory functions use the standard const-qualified prototypes of
        // `freestanding.rs` instead of a LIR-derived one.
        if is_freestanding_memory_fn(callee) || already_seen {
            return Ok(());
        }
    } else if is_known_external(callee) || already_seen {
        return Ok(());
    }
    // A variadic tail follows the fixed parameters: the prototype names only
    // the fixed parameter types and ends in `, ...` (C keeps the default
    // argument promotions on the caller side).
    let fixed = args.len().saturating_sub(variadic_tail as usize);
    let params: Vec<LirType> = args[..fixed]
        .iter()
        .map(|r| {
            ctx.reg_ty.get(&r.0).copied().ok_or_else(|| {
                unsupported(
                    &f.name,
                    &format!("a call to `{callee}` with an untyped argument register"),
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    state.seen.push(callee.to_owned());
    state.protos.push(ExternProto {
        name: callee.to_owned(),
        ret: ty.unwrap_or(LirType::I32),
        params,
        is_variadic: variadic_tail > 0,
    });
    Ok(())
}

/// Pre-scan of an indirect call: non-closure function-pointer calls are
/// lowerable when the callee, arguments and result types are all known.
pub(super) fn scan_indirect_call(
    f: &LirFunction,
    ctx: &FuncCtx,
    inst: &utiny_lir::LirInst,
) -> Result<(), Box<Diagnostic>> {
    let utiny_lir::LirInst::CallIndirect {
        dst,
        ty,
        callee,
        args,
        is_closure,
    } = inst
    else {
        unreachable!("scan_indirect_call is called only for CallIndirect");
    };
    if *is_closure {
        return Err(unsupported(
            &f.name,
            "a closure call; closures are outside the subset",
        ));
    }
    if dst.is_some() && ty.is_none() {
        return Err(unsupported(
            &f.name,
            "an indirect call using its result without a declared result type",
        ));
    }
    if !ctx.reg_ty.contains_key(&callee.0) || args.iter().any(|a| !ctx.reg_ty.contains_key(&a.0)) {
        return Err(unsupported(
            &f.name,
            "an indirect call with an untyped callee or argument register",
        ));
    }
    Ok(())
}

/// A call to a function of the module must agree with its definition: as many
/// arguments as parameters, and a result register only for exactly one result.
/// The C such a disagreement would become is wrong or fails only in the host
/// compiler, so it is the backend's own diagnostic instead.
fn check_internal_call(
    f: &LirFunction,
    callee: &LirFunction,
    has_dst: bool,
    args: &[Reg],
    variadic_tail: u32,
) -> Result<(), Box<Diagnostic>> {
    let takes_result = usize::from(has_dst);
    // W13-A: a call to a variadic definition may pass the fixed parameters
    // plus the tail; the marker must agree with the tail count.
    let variadic = super::types::is_variadic_fn(callee);
    let arity = if variadic {
        variadic_tail as usize == args.len().saturating_sub(callee.params.len())
            && args.len() >= callee.params.len()
    } else {
        variadic_tail == 0 && args.len() == callee.params.len()
    };
    let agrees = arity && (takes_result == 0 || callee.results.len() == 1);
    if agrees {
        return Ok(());
    }
    Err(unsupported(
        &f.name,
        &format!(
            "a call to `{}` that passes {} argument(s) and takes {} result(s), where the callee has {} parameter(s) and {} result(s)",
            callee.name,
            args.len(),
            takes_result,
            callee.params.len(),
            callee.results.len()
        ),
    ))
}

fn is_c_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let ok_first = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    ok_first && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Callees the always-included headers already declare, or that the emitter
/// reroutes to a shim, so no prototype is generated for them.
fn is_known_external(name: &str) -> bool {
    matches!(
        name,
        "malloc"
            | "calloc"
            | "realloc"
            | "free"
            | "memcpy"
            | "memmove"
            | "memset"
            | "strlen"
            | "putchar"
            | "puts"
            | "printf"
            | "sprintf"
            | "sscanf"
            | "strtod"
            | "sqrt"
            | "floor"
            | "ceil"
            | "fabs"
            | "sin"
            | "cos"
            | "tan"
            | "log"
            | "exp"
            | "round"
            | "trunc"
            | "pow"
            | "fmod"
            | "atan2"
    )
}

fn is_heap_symbol(name: &str) -> bool {
    matches!(name, "malloc" | "calloc" | "realloc" | "free")
}

fn is_freestanding_memory_fn(name: &str) -> bool {
    matches!(name, "memcpy" | "memmove" | "memset" | "memcmp")
}

/// Lowers a call. A result register receives the callee's single result
/// converted to the register's type.
pub fn emit_call(
    w: &mut Writer,
    fn_name: &str,
    ctx: &FuncCtx,
    index: &BTreeMap<&str, usize>,
    dst: Option<&Reg>,
    callee: &str,
    args: &[Reg],
) -> Result<(), Box<Diagnostic>> {
    let args_text = args
        .iter()
        .map(|a| format!("v{}", a.0))
        .collect::<Vec<_>>()
        .join(", ");
    let target = callee_symbol(callee, index);
    match dst {
        Some(d) => {
            let dty = ctx.reg_ty.get(&d.0).copied().ok_or_else(|| {
                unsupported(
                    fn_name,
                    &format!("a call result of undeclared type (register %{})", d.0),
                )
            })?;
            w.line(&format!(
                "v{} = ({}){target}({args_text});",
                d.0,
                c_type(dty)
            ));
        }
        None => w.line(&format!("{target}({args_text});")),
    }
    Ok(())
}

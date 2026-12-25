//! Module-level pre-scan for the `c11-emit` backend: one deterministic pass
//! over the LIR slice collects the positional names, register types, external
//! prototypes and runtime helpers, and refuses anything the backend cannot
//! lower as `E-NATIVE-UNSUPPORTED-INST` before any text is produced.

use std::collections::BTreeMap;

use utiny_lir::{BinOpKind, CastKind, LirFunction, LirInst, LirTerminator, LirType, Reg, UnOpKind};

use super::call::{CallSite, scan_call, scan_indirect_call};
use super::fnctx::{AllocaKind, FuncCtx};
use super::prelude::Needs;
use crate::spi::native_codegen_error;
use utiny_core::diagnostic::Diagnostic;

pub use super::fnctx::ExternProto;

/// Everything the emitter pre-computed about one module.
pub struct ModuleInfo<'a> {
    pub ctxs: Vec<FuncCtx>,
    pub extern_protos: Vec<ExternProto>,
    /// Position in the caller's slice of the LIR function named `main`, if the
    /// module has one. An entry-less unlinked module (N-01, AC-NATIVE-12) has
    /// none, and the emitted C then carries no `int main` definition.
    pub main_index: Option<usize>,
    pub needs: Needs,
    /// Position of every function by LIR name, so a call site resolves in one lookup.
    pub index: BTreeMap<&'a str, usize>,
}
pub fn unsupported(f_name: &str, what: &str) -> Box<Diagnostic> {
    native_codegen_error(
        "E-NATIVE-UNSUPPORTED-INST",
        format!("backend `c11-emit` cannot lower {what} in function `{f_name}`"),
        "keep the program inside the C-family LIR subset the c11-emit backend lowers",
    )
}
/// Runs the whole pre-scan; `Err` when the module contains an unsupported shape.
pub fn analyze_module<'a>(
    functions: &'a [LirFunction],
    safety_checks: bool,
    freestanding: bool,
) -> Result<ModuleInfo<'a>, Box<Diagnostic>> {
    let mut ctxs = Vec::with_capacity(functions.len());
    for f in functions {
        ctxs.push(FuncCtx::build(f).map_err(|what| unsupported(&f.name, &what))?);
    }
    // N-01 (2026-12-18): an entry-less module is a valid unlinked emission
    // target, so the scan no longer requires a `main` function. The `int main`
    // wrapper is only emitted when one exists.
    let main_index = functions.iter().position(|f| f.name == "main");
    // A duplicated name keeps its first definition, as a linear scan would.
    let mut index = BTreeMap::new();
    for (idx, f) in functions.iter().enumerate() {
        index.entry(f.name.as_str()).or_insert(idx);
    }
    let mut state = ScanState {
        protos: Vec::new(),
        seen: Vec::new(),
        needs: Needs {
            freestanding,
            ..Needs::default()
        },
        functions,
        index: &index,
    };
    for (idx, f) in functions.iter().enumerate() {
        scan_function(f, &ctxs[idx], &mut state, safety_checks)?;
    }
    // The heap shims and the dynamic-alloca helper call `utiny_trap`, so the helper is required if either is present.
    state.needs.is_trap =
        state.needs.is_trap || state.needs.has_heap_shims || state.needs.has_dyn_alloca;

    Ok(ModuleInfo {
        ctxs,
        extern_protos: state.protos,
        main_index,
        needs: state.needs,
        index,
    })
}
/// What the scan has collected so far, plus the module it reads.
pub(super) struct ScanState<'a> {
    pub(super) protos: Vec<ExternProto>,
    pub(super) seen: Vec<String>,
    pub(super) needs: Needs,
    pub(super) functions: &'a [LirFunction],
    pub(super) index: &'a BTreeMap<&'a str, usize>,
}

fn scan_function(
    f: &LirFunction,
    ctx: &FuncCtx,
    state: &mut ScanState,
    safety: bool,
) -> Result<(), Box<Diagnostic>> {
    for block in &f.blocks {
        for inst in &block.insts {
            scan_inst(f, ctx, inst, state, safety)?;
        }
        if matches!(block.terminator, LirTerminator::Trap { .. }) {
            state.needs.is_trap = true;
        }
    }
    Ok(())
}

fn scan_inst(
    f: &LirFunction,
    ctx: &FuncCtx,
    inst: &LirInst,
    state: &mut ScanState,
    safety: bool,
) -> Result<(), Box<Diagnostic>> {
    match inst {
        LirInst::Call {
            dst,
            ty,
            callee,
            args,
            variadic_tail,
        } => {
            let site = CallSite {
                f,
                has_dst: dst.is_some(),
                ty: *ty,
                callee,
                args,
                variadic_tail: *variadic_tail,
            };
            scan_call(ctx, site, state)?;
        }
        LirInst::BinOp {
            op, ty, checked, ..
        } => {
            mark_binop_needs(&mut state.needs, safety, *op, *ty, *checked);
        }
        LirInst::UnOp {
            op, ty, checked, ..
        } => {
            mark_unop_needs(&mut state.needs, safety, *op, *ty, *checked);
        }
        LirInst::Cast { kind, to, .. } => match kind {
            CastKind::FloatToInt => state.needs.is_trap |= safety,
            CastKind::IntToFloat | CastKind::FloatToFloat => {
                mark_canon(&mut state.needs, *to);
            }
            // Bitcasts lower to inline `memcpy` statements, not helpers.
            CastKind::Bitcast | CastKind::Trunc | CastKind::Sext | CastKind::Zext => {}
        },
        LirInst::Load { .. } | LirInst::Store { .. } => state.needs.is_trap |= safety,
        LirInst::Asm { operands, .. } => state.needs.note_asm_checks(operands, safety),
        LirInst::Alloca { dst, size, count } => {
            note_alloca(f, ctx, *dst, *size, *count, &mut state.needs, safety)?;
        }
        LirInst::ConstFloat { ty, .. } => {
            state.needs.has_f32_bits |= *ty == LirType::F32;
            state.needs.has_f64_bits |= *ty == LirType::F64;
        }
        // Dynamic values have no C representation; refuse the module before emitting text.
        LirInst::ConstDyn { .. } => {
            return Err(unsupported(
                &f.name,
                "a dynamic-value constant (ConstDyn); dynamic values are outside the c11-emit subset",
            ));
        }
        // W9-B: only module-defined function addresses render (extern thunks stay refused).
        LirInst::ConstFunc { function, .. } => {
            if *function >= state.functions.len() {
                return Err(unsupported(
                    &f.name,
                    "a function pointer constant referring outside the module (an extern thunk)",
                ));
            }
        }
        LirInst::MakeClosure { .. } => {
            return Err(unsupported(
                &f.name,
                "a closure; closures are outside the subset",
            ));
        }
        LirInst::CallIndirect { .. } => scan_indirect_call(f, ctx, inst)?,
        LirInst::DynBox { .. }
        | LirInst::DynUnbox { .. }
        | LirInst::DynUnary { .. }
        | LirInst::DynBinary { .. }
        | LirInst::DynContainer { .. } => {
            return Err(unsupported(
                &f.name,
                "a dynamic-value instruction; dynamic values are outside the c11-emit subset",
            ));
        }
        LirInst::Slice { .. } => {
            return Err(unsupported(
                &f.name,
                "a slice instruction; the native slice runtime is outside the c11-emit subset",
            ));
        }
        LirInst::Map { .. } => {
            return Err(unsupported(
                &f.name,
                "a map instruction; the native map runtime is outside the c11-emit subset",
            ));
        }
        LirInst::Str { .. } => {
            return Err(unsupported(
                &f.name,
                "a string instruction; the native string runtime is outside the c11-emit subset",
            ));
        }
        LirInst::Chan { .. } => {
            return Err(unsupported(
                &f.name,
                "a channel instruction; the native channel runtime is outside the c11-emit subset",
            ));
        }
        LirInst::Spawn { .. } => {
            return Err(unsupported(
                &f.name,
                "a goroutine spawn; the native goroutine runtime is outside the c11-emit subset",
            ));
        }
        LirInst::Select { .. } => {
            return Err(unsupported(
                &f.name,
                "a select instruction; the native channel runtime is outside the c11-emit subset",
            ));
        }
        LirInst::DeferPush { .. } | LirInst::DeferRun | LirInst::Exception { .. } => {
            return Err(unsupported(
                &f.name,
                "a defer or exception instruction; the native unwinding runtime is outside the c11-emit subset",
            ));
        }
        _ => {}
    }
    Ok(())
}

/// Notes what one `Alloca` needs with the same classification the declarations
/// and the instruction share (`FuncCtx::alloca_kind`), so it refuses the same shapes.
fn note_alloca(
    f: &LirFunction,
    ctx: &FuncCtx,
    dst: Reg,
    size: u64,
    count: Reg,
    needs: &mut Needs,
    safety: bool,
) -> Result<(), Box<Diagnostic>> {
    let kind = ctx
        .alloca_kind(dst, size, count)
        .map_err(|what| unsupported(&f.name, &what))?;
    match kind {
        AllocaKind::Fixed { .. } => {}
        AllocaKind::NonPositive => needs.is_trap |= safety,
        AllocaKind::Dynamic => {
            needs.has_dyn_alloca = true;
            needs.is_trap |= safety;
        }
    }
    Ok(())
}

fn mark_binop_needs(needs: &mut Needs, safety: bool, op: BinOpKind, ty: LirType, checked: bool) {
    if ty == LirType::F32 {
        needs.has_canon32 = true;
        return;
    }
    if ty == LirType::F64 {
        needs.has_canon64 = true;
        return;
    }
    match op {
        BinOpKind::Div | BinOpKind::Rem | BinOpKind::Shl | BinOpKind::Shr => {
            needs.is_trap |= safety;
        }
        BinOpKind::Add | BinOpKind::Sub | BinOpKind::Mul => {
            needs.is_trap |= safety && checked && super::types::is_signed(ty);
        }
        BinOpKind::And | BinOpKind::Or | BinOpKind::Xor => {}
    }
}

fn mark_unop_needs(needs: &mut Needs, safety: bool, op: UnOpKind, ty: LirType, checked: bool) {
    if ty == LirType::F32 {
        needs.has_canon32 = true;
    } else if ty == LirType::F64 {
        needs.has_canon64 = true;
    } else if op == UnOpKind::Neg && checked && super::types::is_signed(ty) {
        needs.is_trap |= safety;
    }
}

fn mark_canon(needs: &mut Needs, to: LirType) {
    if to == LirType::F32 {
        needs.has_canon32 = true;
    } else {
        needs.has_canon64 = true;
    }
}

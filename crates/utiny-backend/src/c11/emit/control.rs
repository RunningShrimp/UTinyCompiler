//! Control-flow lowering for the `c11-emit` backend: block labels, phi
//! resolution, terminators and returns.
//!
//! Phis use a two-phase copy: every edge into a phi block writes that block's
//! temporaries (`utiny_ph{dst}`) BEFORE jumping, and the block head copies the
//! temporaries into the phi registers. A conditional predecessor writes its
//! copies inside the matching `if`/`else` arm so the untaken arm cannot
//! overwrite them; swaps and phi cycles fall out because both phases are
//! plain assignments. Only labels some terminator actually targets are
//! emitted, always followed by a statement (C11 requires one).

use utiny_lir::{LirBlock, LirFunction, LirInst, LirTerminator};

use super::arith::emit_trap;
use super::fnctx::FuncCtx;
use super::funcgen::ReturnType;
use super::writer::Writer;
use crate::c11::emit::analysis::unsupported;
use utiny_core::diagnostic::Diagnostic;

fn reg(r: u32) -> String {
    format!("v{r}")
}

pub fn term_targets(t: &LirTerminator) -> Vec<usize> {
    match t {
        LirTerminator::Jump(target) => vec![*target],
        LirTerminator::Branch {
            if_true, if_false, ..
        } => vec![*if_true, *if_false],
        LirTerminator::AsmGoto {
            targets,
            fallthrough,
            ..
        } => {
            let mut out = targets.clone();
            out.push(*fallthrough);
            out
        }
        LirTerminator::Return(_) | LirTerminator::Trap { .. } | LirTerminator::Unreachable => {
            Vec::new()
        }
    }
}

pub fn block_by_id(f: &LirFunction, id: usize) -> Option<&LirBlock> {
    f.blocks.iter().find(|b| b.id == id)
}

pub fn targeted_blocks(f: &LirFunction) -> Vec<usize> {
    let mut out = Vec::new();
    for b in &f.blocks {
        for t in term_targets(&b.terminator) {
            if !out.contains(&t) {
                out.push(t);
            }
        }
    }
    out
}

/// Writes `v{dst} = utiny_ph{dst}` once per distinct phi of the block: the
/// interpreter resolves every phi from the predecessor-end state before it
/// executes the block, whatever position the phi holds in the instruction list.
pub fn emit_phi_resolutions(w: &mut Writer, block: &LirBlock) {
    let mut seen: Vec<u32> = Vec::new();
    for inst in &block.insts {
        if let LirInst::Phi { dst, .. } = inst {
            if !seen.contains(&dst.0) {
                seen.push(dst.0);
                w.line(&format!("v{} = utiny_ph{};", dst.0, dst.0));
            }
        }
    }
}

/// Writes the phi temporaries of `target` on the edge `pred -> target`, or
/// fails when a phi has no incoming for that predecessor (the interpreter
/// refuses such LIR as well).
pub fn emit_edge_phi_copies(
    w: &mut Writer,
    f: &LirFunction,
    pred: usize,
    target: usize,
) -> Result<(), Box<Diagnostic>> {
    let Some(target_block) = block_by_id(f, target) else {
        return Err(unsupported(
            &f.name,
            &format!("a terminator edge to missing block {target}"),
        ));
    };
    for inst in &target_block.insts {
        let LirInst::Phi { dst, incomings, .. } = inst else {
            continue;
        };
        let Some(&(_, incoming)) = incomings.iter().find(|(b, _)| *b == pred) else {
            return Err(unsupported(
                &f.name,
                &format!(
                    "a phi in block {target} without an incoming for predecessor block {pred}"
                ),
            ));
        };
        w.line(&format!("utiny_ph{} = {};", dst.0, reg(incoming.0)));
    }
    Ok(())
}

pub fn emit_terminator(
    w: &mut Writer,
    ctx: &FuncCtx,
    ret_ty: &ReturnType,
    f: &LirFunction,
    block: &LirBlock,
) -> Result<(), Box<Diagnostic>> {
    match &block.terminator {
        LirTerminator::Jump(target) => {
            emit_edge_phi_copies(w, f, block.id, *target)?;
            w.line(&format!("goto utiny_bb{target};"));
        }
        LirTerminator::Branch {
            cond,
            if_true,
            if_false,
        } => emit_branch(w, f, block.id, cond.0, *if_true, *if_false)?,
        LirTerminator::AsmGoto { fallthrough, .. } => {
            // The asm statement itself was emitted in goto form while walking
            // the block's instructions; falling through always jumps to the
            // explicit fallthrough block, never to textually following text.
            w.line(&format!("goto utiny_bb{fallthrough};"));
        }
        LirTerminator::Return(regs) => emit_return(w, ctx, ret_ty, regs)?,
        LirTerminator::Trap { code } => emit_trap(w, code),
        LirTerminator::Unreachable => {
            // An empty infinite loop keeps control from falling through.
            w.line("for (;;) { }");
        }
    }
    Ok(())
}

fn emit_branch(
    w: &mut Writer,
    f: &LirFunction,
    pred: usize,
    cond: u32,
    if_true: usize,
    if_false: usize,
) -> Result<(), Box<Diagnostic>> {
    if if_true == if_false {
        // One target: the copies are the same on both arms, so emit them once.
        emit_edge_phi_copies(w, f, pred, if_true)?;
        w.line(&format!("goto utiny_bb{if_true};"));
        return Ok(());
    }
    // Phi copies belong inside the matching arm, never before the branch:
    // the untaken arm must not overwrite the temporaries.
    w.open(&format!("if ({}) {{", reg(cond)));
    emit_edge_phi_copies(w, f, pred, if_true)?;
    w.line(&format!("goto utiny_bb{if_true};"));
    w.mid("} else {");
    emit_edge_phi_copies(w, f, pred, if_false)?;
    w.line(&format!("goto utiny_bb{if_false};"));
    w.close("}");
    Ok(())
}

fn emit_return(
    w: &mut Writer,
    ctx: &FuncCtx,
    ret_ty: &ReturnType,
    regs: &[utiny_lir::Reg],
) -> Result<(), Box<Diagnostic>> {
    if ctx.has_dyn_alloca {
        w.line("utiny_dyn_release(&utiny_dyn);");
    }
    match (ret_ty, regs.len()) {
        (ReturnType::Void, 0) => w.line("return;"),
        (ReturnType::Scalar(_), 1) => w.line(&format!("return {};", reg(regs[0].0))),
        (ReturnType::Struct { name, tys }, n) if n == tys.len() => {
            w.line(&format!("{name} utiny_rv;"));
            for (i, r) in regs.iter().enumerate() {
                w.line(&format!("utiny_rv.f{i} = {};", reg(r.0)));
            }
            w.line("return utiny_rv;");
        }
        _ => {
            return Err(unsupported(
                "(unknown)",
                "a return whose value count disagrees with the function signature",
            ));
        }
    }
    Ok(())
}

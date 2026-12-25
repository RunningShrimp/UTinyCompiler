//! Function inlining (ADR-018): replaces a call to a small non-recursive
//! function in the same module by the function's body.

mod clone;
mod clone_ops;
mod graph;
mod rewrite;

use utiny_core::diagnostic::DiagnosticResult;

use super::LirPass;
use crate::{LirFunction, LirInst, LirTerminator, passes::cfg};

/// Largest callee body, in instructions, that may be copied: the ADR-018
/// inline budget (docs/project/INSTANCE.md) bounds code growth while still covering
/// the small `__m1_*` stdlib wrappers.
pub(crate) const MAX_INLINE_INSTRUCTIONS: usize = 256;
/// A caller may not grow past this many instructions: the second ADR-018
/// inline budget (docs/project/INSTANCE.md). A caller only grows, so a call site
/// skipped for this budget stays skipped.
pub(crate) const MAX_CALLER_INSTRUCTIONS: usize = 4096;
/// Defensive work cap for the fixpoint loop. Every successful inline adds at
/// most `MAX_INLINE_INSTRUCTIONS + 1` instructions to a caller that stays
/// below `MAX_CALLER_INSTRUCTIONS`, so real modules finish far below this.
const MAX_INLINE_OPERATIONS: usize = 100_000;

#[derive(Debug, Clone, Copy, Default)]
pub struct Inline;

impl Inline {
    pub fn new() -> Self {
        Self
    }

    /// Rewrites `module` in place; returns whether anything changed.
    // The signature is the pass contract: tests and PassManager consumers call
    // this inherent method with `&mut Vec<LirFunction>`, as the stub had it.
    #[allow(clippy::ptr_arg)]
    pub fn run_on_module(module: &mut Vec<LirFunction>) -> bool {
        let mut changed = false;
        for _ in 0..MAX_INLINE_OPERATIONS {
            // Recomputed per round: a body that was small can inline into
            // another candidate's body (twice calls add), so the next round
            // must see the calls the clone introduced.
            let inlinable = graph::inlinable_names(module);
            let Some((site, callee_idx)) = rewrite::next_site(module, &inlinable) else {
                break;
            };
            rewrite::apply(module, &site, callee_idx);
            changed = true;
        }
        changed
    }

    /// Whether the call `inst` in `caller` to module function `callee` is an
    /// inline candidate: matching signature, within both budgets, and - for a
    /// valued call - a body whose every return carries exactly one value.
    fn call_is_candidate(caller: &LirFunction, callee: &LirFunction, inst: &LirInst) -> bool {
        let LirInst::Call { dst, ty, args, .. } = inst else {
            return false;
        };
        if contains_va_ops(callee) || contains_asm_goto(callee) {
            return false;
        }
        let callee_size = cfg::count_instructions(callee);
        if callee_size > MAX_INLINE_INSTRUCTIONS || args.len() != callee.params.len() {
            return false;
        }
        // A valued call adds one instruction to the caller: the phi that
        // joins the callee's return values in the continuation block.
        let added = callee_size + usize::from(dst.is_some());
        if cfg::count_instructions(caller) + added > MAX_CALLER_INSTRUCTIONS {
            return false;
        }
        match (dst, ty) {
            (Some(_), Some(result)) => {
                callee.results.len() == 1
                    && callee.results[0] == *result
                    && single_valued_returns(callee)
            }
            (None, None) => callee.results.is_empty(),
            _ => false,
        }
    }
}

/// W13-A: a variadic definition is never inlined: its `MarkVariadic` marker
/// and `VaStart`'s last-parameter index belong to the callee's own frame.
fn contains_va_ops(callee: &LirFunction) -> bool {
    callee.blocks.iter().flat_map(|b| b.insts.iter()).any(|i| {
        matches!(
            i,
            LirInst::MarkVariadic
                | LirInst::VaStart { .. }
                | LirInst::VaEnd { .. }
                | LirInst::VaCopy { .. }
                | LirInst::VaArg { .. }
                | LirInst::FrameAddr { .. }
                | LirInst::ReturnAddr { .. }
        )
    })
}

/// A callee with `asm goto` is never inlined: cloning its source-label table
/// twice would define the same C label twice in one function, and a phi in a
/// cloned target block would have no place to put its edge copies.
fn contains_asm_goto(callee: &LirFunction) -> bool {
    callee
        .blocks
        .iter()
        .any(|b| matches!(b.terminator, LirTerminator::AsmGoto { .. }))
}

/// Whether `callee` has at least one return and every return carries exactly
/// one value, as the continuation phi needs.
fn single_valued_returns(callee: &LirFunction) -> bool {
    let mut returns = 0;
    for b in &callee.blocks {
        if let LirTerminator::Return(regs) = &b.terminator {
            if regs.len() != 1 {
                return false;
            }
            returns += 1;
        }
    }
    returns > 0
}

impl LirPass for Inline {
    fn name(&self) -> &'static str {
        "inline"
    }

    fn run(&mut self, module: &mut Vec<LirFunction>) -> DiagnosticResult<bool> {
        Ok(Self::run_on_module(module))
    }
}

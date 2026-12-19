//! Escape analysis (ADR-018): turns a heap allocation whose address never
//! leaves the function into a stack slot and drops the `free` that released
//! it. It reasons about SSA values only: pointers that travel through other
//! allocas, loads or stores are not tracked, and such a site stays untouched.

mod analyze;

use std::collections::BTreeSet;

use utiny_core::diagnostic::DiagnosticResult;

use super::LirPass;
use crate::passes::cfg;
use crate::{LirFunction, LirInst, LirType, Reg};

/// Largest heap block, in bytes, that may become a stack slot: the ADR-018
/// stack-slot size limit (docs/project/INSTANCE.md), sized so a converted block can
/// never blow a native stack frame.
pub(crate) const MAX_STACK_SLOT_BYTES: u64 = 65536;
/// Callee names that allocate: the libc symbol and its stdlib wrapper.
pub(crate) const ALLOCATORS: [&str; 2] = ["malloc", "__m1_malloc"];
/// Callee names that release: the libc symbol and its stdlib wrapper.
pub(crate) const FREES: [&str; 2] = ["free", "__m1_free"];

#[derive(Debug, Clone, Copy, Default)]
pub struct EscapeAnalysis;

impl EscapeAnalysis {
    pub fn new() -> Self {
        Self
    }

    /// Rewrites `f` in place; returns whether anything changed.
    pub fn run_on_function(f: &mut LirFunction) -> bool {
        let mut changed = false;
        while convert_one_site(f) {
            changed = true;
        }
        changed
    }
}

/// Converts the first convertible allocation site: the call becomes an
/// `alloca` of one block whose element count register is freshly defined by
/// an `i64` constant 1, and the frees of that block disappear.
fn convert_one_site(f: &mut LirFunction) -> bool {
    let Some(site) = analyze::convertible_site(f) else {
        return false;
    };
    let count = cfg::fresh_reg(f);
    let block = &mut f.blocks[site.block];
    block.insts[site.inst] = LirInst::Alloca {
        dst: site.pointer,
        size: site.size,
        count,
    };
    block.insts.insert(
        site.inst,
        LirInst::ConstInt {
            dst: count,
            ty: LirType::I64,
            bits: 1,
        },
    );
    let set = analyze::derived_set(f, site.pointer);
    for b in &mut f.blocks {
        b.insts.retain(|inst| !is_free_of(inst, &set));
    }
    true
}

/// A void `free` of exactly one pointer derived from the converted block.
fn is_free_of(inst: &LirInst, set: &BTreeSet<Reg>) -> bool {
    match inst {
        LirInst::Call {
            dst: None,
            ty: None,
            callee,
            args,
            ..
        } => FREES.contains(&callee.as_str()) && args.len() == 1 && set.contains(&args[0]),
        _ => false,
    }
}

impl LirPass for EscapeAnalysis {
    fn name(&self) -> &'static str {
        "escape"
    }

    fn run(&mut self, module: &mut Vec<LirFunction>) -> DiagnosticResult<bool> {
        Ok(module
            .iter_mut()
            .map(Self::run_on_function)
            .fold(false, |a, b| a | b))
    }
}

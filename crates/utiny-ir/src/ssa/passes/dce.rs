//! Dead code elimination preserving all side-effecting SSA instructions.

use crate::ssa::arena::{BlockId, ValueId};
use crate::ssa::inst::{BinOp, Inst};
use crate::ssa::module::{SsaFunction, SsaModuleData};
use crate::ssa::passes::{SsaPass, ValueMap, compact_function};
use crate::ssa::visitor::{IrVisitor, walk_inst, walk_term};

/// Removes pure dead instructions and compacts dense `ValueId` arenas.
#[derive(Debug, Clone, Copy, Default)]
pub struct DcePass;

impl SsaPass for DcePass {
    fn name(&self) -> &'static str {
        "dce"
    }

    fn preserves_cfg(&self) -> bool {
        true
    }

    fn run_on_module(&self, data: &mut SsaModuleData) -> bool {
        let mut changed = false;
        for (_, func) in data.functions.iter_mut() {
            if !func.is_declaration {
                changed |= eliminate_dead_in_function(func);
            }
        }
        changed
    }
}

/// Exhaustive side-effect classification over all 33 `Inst` variants (no wildcard).
pub(super) fn is_side_effecting(inst: &Inst) -> bool {
    match inst {
        Inst::BinOp {
            op: BinOp::SDiv | BinOp::UDiv | BinOp::SRem | BinOp::URem,
            ..
        }
        | Inst::Alloca { count: Some(_), .. }
        | Inst::Load { .. }
        | Inst::Store { .. }
        | Inst::Memcpy { .. }
        | Inst::Memset { .. }
        | Inst::Call { .. }
        | Inst::CallIndirect { .. }
        | Inst::AtomicRmw { .. }
        | Inst::CmpXchg { .. }
        | Inst::Fence { .. }
        | Inst::InlineAsm(_)
        | Inst::VaArg { .. }
        | Inst::VaCtl { .. } => true,
        Inst::ConstInt { .. }
        | Inst::ConstFloat { .. }
        | Inst::ConstNull
        | Inst::ConstAddr { .. }
        | Inst::BinOp {
            op:
                BinOp::Add
                | BinOp::Sub
                | BinOp::Mul
                | BinOp::And
                | BinOp::Or
                | BinOp::Xor
                | BinOp::Shl
                | BinOp::LShr
                | BinOp::AShr
                | BinOp::FAdd
                | BinOp::FSub
                | BinOp::FMul
                | BinOp::FDiv
                | BinOp::FRem,
            ..
        }
        | Inst::UnaryOp { .. }
        | Inst::ICmp { .. }
        | Inst::FCmp { .. }
        | Inst::Select { .. }
        | Inst::Trunc { .. }
        | Inst::ZExt { .. }
        | Inst::SExt { .. }
        | Inst::FpCast { .. }
        | Inst::BitCast { .. }
        | Inst::PtrToInt { .. }
        | Inst::IntToPtr { .. }
        | Inst::Alloca { count: None, .. }
        | Inst::Gep { .. }
        | Inst::ExtractValue { .. }
        | Inst::InsertValue { .. }
        | Inst::Phi { .. } => false,
    }
}

struct UseCollector(Vec<ValueId>);

impl IrVisitor for UseCollector {
    fn visit_value(&mut self, val: ValueId) {
        self.0.push(val);
    }
}

fn eliminate_dead_in_function(func: &mut SsaFunction) -> bool {
    let mut def_site: ValueMap<(BlockId, usize)> = ValueMap::with_capacity(func.values.len());
    let mut live: Vec<Vec<bool>> = Vec::with_capacity(func.blocks.len());
    for (raw_bb, block) in func.blocks.iter() {
        let bb = BlockId(raw_bb);
        live.push(vec![false; block.insts.len()]);
        for (idx, node) in block.insts.iter().enumerate() {
            def_site.insert(node.result, (bb, idx));
        }
    }

    let mut worklist: Vec<(BlockId, usize)> = Vec::new();
    let mut uses = UseCollector(Vec::new());

    for (raw_bb, block) in func.blocks.iter() {
        let bb = BlockId(raw_bb);
        uses.0.clear();
        walk_term(&mut uses, &block.term);
        for &val in &uses.0 {
            if let Some(&loc) = def_site.get(val) {
                let flag = &mut live[loc.0.0 as usize][loc.1];
                if !*flag {
                    *flag = true;
                    worklist.push(loc);
                }
            }
        }
        for (idx, node) in block.insts.iter().enumerate() {
            if is_side_effecting(&node.inst) {
                let flag = &mut live[raw_bb as usize][idx];
                if !*flag {
                    *flag = true;
                    worklist.push((bb, idx));
                }
            }
        }
    }

    while let Some((bb, idx)) = worklist.pop() {
        uses.0.clear();
        let inst = &func.blocks.get(bb.0).expect("def block exists").insts[idx].inst;
        walk_inst(&mut uses, inst);
        for &val in &uses.0 {
            if let Some(&loc) = def_site.get(val) {
                let flag = &mut live[loc.0.0 as usize][loc.1];
                if !*flag {
                    *flag = true;
                    worklist.push(loc);
                }
            }
        }
    }

    let mut removed_any = false;
    for (raw_bb, block) in func.blocks.iter_mut() {
        let block_live = &live[raw_bb as usize];
        let mut idx = 0_usize;
        let before = block.insts.len();
        block.insts.retain(|_| {
            let keep = block_live[idx];
            idx += 1;
            keep
        });
        if block.insts.len() != before {
            removed_any = true;
        }
    }

    if removed_any {
        compact_function(func, None);
    }
    removed_any
}

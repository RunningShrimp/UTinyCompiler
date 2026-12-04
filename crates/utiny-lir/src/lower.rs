//! `HIR → LIR` lowering (`ADR-018` Phase 2 pillar 1): stack-based `utiny.ir.v2`
//! functions lowered to SSA `utiny_lir::LirFunction`.
//!
//! Strategy (MVP for P2-2):
//! - A **compile-time value stack** mirrors the IR v2 operand stack: each
//!   stack-producing instruction emits a fresh SSA `Reg`, each consuming
//!   instruction pops its operands. Block entry stacks are empty (IR v2
//!   carries values across blocks only through locals / terminators, which the
//!   lowering maps to `Load`/`Store` mem cells — register promotion via
//!   `mem2reg` is the P2-3 PassManager's job, not the lowering's).
//! - Locals map to memory cells (`Local` declares, `StoreLocal` → `Store`,
//!   `LoadLocal` → `Load`), keeping the SSA value semantics explicit.
//! - Control flow lowers one-to-one to block terminators.

use std::collections::BTreeMap;

use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_ir::v2::inst::{CastMode, CompareOpV2, InstructionV2, IntOp, TerminatorV2};
use utiny_ir::v2::types::{FloatWidth, IntWidth, TypeId, TypeKind, TypeTable};
use utiny_ir::v2::{FunctionIrV2, VerifiedIrV2};

use crate::{
    BinOpKind, CmpOpKind, LirBlock, LirFunction, LirInst, LirTerminator, LirType, Reg, UnOpKind,
};

/// Lowers every function of a verified whole program into SSA LIR (entry fn first).
pub fn lower_program_to_lir(program: &VerifiedIrV2) -> DiagnosticResult<Vec<LirFunction>> {
    let ir = program.program();
    let mut out = Vec::with_capacity(ir.functions.len());
    for f in &ir.functions {
        out.push(lower_function_to_lir(f, &ir.type_table)?);
    }
    Ok(out)
}

/// Lowers a single IR v2 function into an SSA `LirFunction`.
pub fn lower_function_to_lir(f: &FunctionIrV2, table: &TypeTable) -> DiagnosticResult<LirFunction> {
    let mut lw = Lowerer {
        table,
        next_reg: f.params.len() as u32,
        blocks: Vec::new(),
    };
    let params: Vec<LirType> = f
        .params
        .iter()
        .map(|&t| lw.lir_ty(t))
        .collect::<DiagnosticResult<Vec<_>>>()?;
    let results: Vec<LirType> = f
        .results
        .iter()
        .map(|&t| lw.lir_ty(t))
        .collect::<DiagnosticResult<Vec<_>>>()?;

    for (bidx, b) in f.blocks.iter().enumerate() {
        let block_id = bidx;
        let mut stack: Vec<Reg> = Vec::new();
        let mut locals: BTreeMap<usize, LirType> = BTreeMap::new();
        let mut insts: Vec<LirInst> = Vec::new();
        for inst in &b.instructions {
            lw.lower_inst(inst, &mut stack, &mut locals, &mut insts)?;
        }
        let terminator = lw.lower_terminator(&b.terminator, &mut stack, &mut insts, block_id, f)?;
        lw.blocks.push(LirBlock {
            id: block_id,
            insts,
            terminator,
        });
    }

    Ok(LirFunction {
        name: f.name.clone(),
        params,
        results,
        entry: f.entry,
        blocks: lw.blocks,
    })
}

struct Lowerer<'a> {
    table: &'a TypeTable,
    next_reg: u32,
    blocks: Vec<LirBlock>,
}

impl<'a> Lowerer<'a> {
    fn fresh(&mut self) -> Reg {
        let r = Reg(self.next_reg);
        self.next_reg += 1;
        r
    }

    fn pop(&self, stack: &mut Vec<Reg>, what: &str) -> DiagnosticResult<Reg> {
        stack.pop().ok_or_else(|| {
            Diagnostic::project_config(
                "E-LIR-STACK-UNDERFLOW",
                format!("operand stack underflow lowering {what}"),
                "the verified IR must keep a balanced operand stack",
            )
        })
    }

    fn lir_ty(&self, ty: TypeId) -> DiagnosticResult<LirType> {
        let resolved = self.table.unwrap_named(ty);
        match self.table.get(resolved) {
            Some(TypeKind::Bool) => Ok(LirType::Bool),
            Some(TypeKind::Int { width, signed }) => Ok(match (width, signed) {
                (IntWidth::I8, true) => LirType::I8,
                (IntWidth::I8, false) => LirType::U8,
                (IntWidth::I16, true) => LirType::I16,
                (IntWidth::I16, false) => LirType::U16,
                (IntWidth::I32, true) => LirType::I32,
                (IntWidth::I32, false) => LirType::U32,
                (IntWidth::I64, true) => LirType::I64,
                (IntWidth::I64, false) => LirType::U64,
            }),
            Some(TypeKind::Float { width }) => Ok(match width {
                FloatWidth::F32 => LirType::F32,
                FloatWidth::F64 => LirType::F64,
            }),
            Some(TypeKind::Pointer { .. }) | Some(TypeKind::Func { .. }) => Ok(LirType::Ptr),
            Some(other) => Err(Diagnostic::project_config(
                "E-LIR-UNSUPPORTED-TYPE",
                format!("type {other:?} is not yet lowerable to LIR"),
                "aggregate/string/dyn lowering lands with the full HIR→LIR pipeline (P2-3+)",
            )),
            None => Err(Diagnostic::project_config(
                "E-IR-TYPE-ID",
                "type id out of bounds in HIR→LIR lowering",
                "",
            )),
        }
    }

    fn lower_inst(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<Reg>,
        locals: &mut BTreeMap<usize, LirType>,
        out: &mut Vec<LirInst>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::ConstUnit => {}
            InstructionV2::ConstBool(b) => {
                let dst = self.fresh();
                out.push(LirInst::ConstBool { dst, value: *b });
                stack.push(dst);
            }
            InstructionV2::ConstInt { ty, bits } => {
                let lty = self.lir_ty(*ty)?;
                let dst = self.fresh();
                out.push(LirInst::ConstInt {
                    dst,
                    ty: lty,
                    bits: *bits,
                });
                stack.push(dst);
            }
            InstructionV2::IntOpAt { ty, op, .. } => {
                let lty = self.lir_ty(*ty)?;
                match op {
                    IntOp::Neg | IntOp::BitNot => {
                        let src = self.pop(stack, "IntOp unary")?;
                        let dst = self.fresh();
                        let kind = if matches!(op, IntOp::Neg) {
                            UnOpKind::Neg
                        } else {
                            UnOpKind::Not
                        };
                        out.push(LirInst::UnOp {
                            dst,
                            op: kind,
                            ty: lty,
                            src,
                        });
                        stack.push(dst);
                    }
                    _ => {
                        let rhs = self.pop(stack, "IntOp rhs")?;
                        let lhs = self.pop(stack, "IntOp lhs")?;
                        let dst = self.fresh();
                        let kind = match op {
                            IntOp::Add => BinOpKind::Add,
                            IntOp::Sub => BinOpKind::Sub,
                            IntOp::Mul => BinOpKind::Mul,
                            IntOp::Div => BinOpKind::Div,
                            IntOp::Rem => BinOpKind::Rem,
                            IntOp::BitAnd => BinOpKind::And,
                            IntOp::BitOr => BinOpKind::Or,
                            IntOp::BitXor => BinOpKind::Xor,
                            IntOp::Shl => BinOpKind::Shl,
                            IntOp::Shr => BinOpKind::Shr,
                            IntOp::Neg | IntOp::BitNot => unreachable!(),
                        };
                        out.push(LirInst::BinOp {
                            dst,
                            op: kind,
                            ty: lty,
                            lhs,
                            rhs,
                        });
                        stack.push(dst);
                    }
                }
            }
            InstructionV2::CompareAt { ty, op, .. } => {
                let lty = self.lir_ty(*ty)?;
                let rhs = self.pop(stack, "CompareAt rhs")?;
                let lhs = self.pop(stack, "CompareAt lhs")?;
                let dst = self.fresh();
                let kind = match op {
                    CompareOpV2::Eq => CmpOpKind::Eq,
                    CompareOpV2::Ne => CmpOpKind::Ne,
                    CompareOpV2::Lt => CmpOpKind::Lt,
                    CompareOpV2::Le => CmpOpKind::Le,
                    CompareOpV2::Gt => CmpOpKind::Gt,
                    CompareOpV2::Ge => CmpOpKind::Ge,
                };
                out.push(LirInst::Cmp {
                    dst,
                    op: kind,
                    ty: lty,
                    lhs,
                    rhs,
                });
                stack.push(dst);
            }
            InstructionV2::Not => {
                let src = self.pop(stack, "Not")?;
                let dst = self.fresh();
                out.push(LirInst::UnOp {
                    dst,
                    op: UnOpKind::Not,
                    ty: LirType::Bool,
                    src,
                });
                stack.push(dst);
            }
            InstructionV2::Local(slot, ty) => {
                locals.insert(*slot, self.lir_ty(*ty)?);
            }
            InstructionV2::StoreLocal(slot) => {
                let src = self.pop(stack, "StoreLocal")?;
                let lty = locals.get(slot).copied().ok_or_else(|| {
                    Diagnostic::project_config(
                        "E-IR-LOCAL",
                        format!("local slot {slot} not declared"),
                        "",
                    )
                })?;
                let addr = self.fresh();
                // Model the local as a memory cell at a stable per-slot address.
                out.push(LirInst::ConstInt {
                    dst: addr,
                    ty: LirType::Ptr,
                    bits: (*slot as u64) * 8,
                });
                out.push(LirInst::Store { ty: lty, addr, src });
            }
            InstructionV2::LoadLocal(slot) => {
                let lty = locals.get(slot).copied().ok_or_else(|| {
                    Diagnostic::project_config(
                        "E-IR-LOCAL",
                        format!("local slot {slot} not declared"),
                        "",
                    )
                })?;
                let addr = self.fresh();
                out.push(LirInst::ConstInt {
                    dst: addr,
                    ty: LirType::Ptr,
                    bits: (*slot as u64) * 8,
                });
                let dst = self.fresh();
                out.push(LirInst::Load { dst, ty: lty, addr });
                stack.push(dst);
            }
            InstructionV2::Drop => {
                let _ = self.pop(stack, "Drop")?;
            }
            InstructionV2::CastAt { from, to, mode, .. } => {
                // Numeric/bool casts that are identity at the SSA value level for the
                // scalar MVP subset; real bit-width casts land with the full pipeline.
                let src = self.pop(stack, "CastAt")?;
                let to_ty = self.lir_ty(*to)?;
                let from_ty = self.lir_ty(*from)?;
                match mode {
                    CastMode::ScalarToBool => {
                        // bool <- int/ptr : dst = (src != 0)
                        let dst = self.fresh();
                        let zero = self.fresh();
                        out.push(LirInst::ConstInt {
                            dst: zero,
                            ty: from_ty,
                            bits: 0,
                        });
                        out.push(LirInst::Cmp {
                            dst,
                            op: CmpOpKind::Ne,
                            ty: from_ty,
                            lhs: src,
                            rhs: zero,
                        });
                        stack.push(dst);
                    }
                    CastMode::BoolToInt => {
                        // int <- bool : zero-extend (identity reg with new type via const fold)
                        let dst = self.fresh();
                        out.push(LirInst::UnOp {
                            dst,
                            op: UnOpKind::Neg,
                            ty: to_ty,
                            src,
                        });
                        // Use a second neg to round-trip bool->int as (0 - (0 - x)) is wrong;
                        // instead emit a no-op cast by re-pushing src cast: for MVP treat as identity.
                        out.pop();
                        out.push(LirInst::BinOp {
                            dst,
                            op: BinOpKind::And,
                            ty: to_ty,
                            lhs: src,
                            rhs: src,
                        });
                        stack.push(dst);
                    }
                    _ => {
                        // Identity cast for the MVP subset (same bit-width int/int).
                        stack.push(src);
                    }
                }
            }
            other => {
                return Err(Diagnostic::project_config(
                    "E-LIR-UNSUPPORTED-INST",
                    format!(
                        "instruction {} is not yet lowerable to LIR",
                        inst_name(other)
                    ),
                    "the full HIR→LIR instruction coverage lands with P2-3+",
                ));
            }
        }
        Ok(())
    }

    fn lower_terminator(
        &mut self,
        term: &TerminatorV2,
        stack: &mut Vec<Reg>,
        _insts: &mut Vec<LirInst>,
        _block_id: usize,
        _f: &FunctionIrV2,
    ) -> DiagnosticResult<LirTerminator> {
        Ok(match term {
            TerminatorV2::Return { count } => {
                let mut regs = Vec::with_capacity(*count);
                for _ in 0..*count {
                    regs.push(self.pop(stack, "Return")?);
                }
                regs.reverse();
                LirTerminator::Return(regs)
            }
            TerminatorV2::Jump { target } => LirTerminator::Jump(*target),
            TerminatorV2::Branch { if_true, if_false } => {
                let cond = self.pop(stack, "Branch")?;
                LirTerminator::Branch {
                    cond,
                    if_true: *if_true,
                    if_false: *if_false,
                }
            }
        })
    }
}

fn inst_name(inst: &InstructionV2) -> &'static str {
    match inst {
        InstructionV2::ConstUnit => "ConstUnit",
        InstructionV2::ConstBool(_) => "ConstBool",
        InstructionV2::ConstInt { .. } => "ConstInt",
        InstructionV2::ConstFloat { .. } => "ConstFloat",
        InstructionV2::ConstComplex { .. } => "ConstComplex",
        InstructionV2::ConstString(_) => "ConstString",
        InstructionV2::ConstNull(_) => "ConstNull",
        InstructionV2::ConstFunc { .. } => "ConstFunc",
        InstructionV2::ZeroInit(_) => "ZeroInit",
        InstructionV2::Local(..) => "Local",
        InstructionV2::LoadLocal(_) => "LoadLocal",
        InstructionV2::StoreLocal(_) => "StoreLocal",
        _ => "extended instruction",
    }
}

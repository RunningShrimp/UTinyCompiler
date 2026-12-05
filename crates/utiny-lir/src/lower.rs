//! HIR to LIR lowering (ADR-018 Phase 2 pillar 1): stack-based utiny.ir.v2
//! functions lowered to SSA utiny_lir::LirFunction.
//!
//! Model (P2-2b, C-family core):
//! - A compile-time value stack mirrors the IR v2 operand stack: every producer
//!   emits a fresh SSA Reg and every consumer pops its operands. Verified IR v2
//!   starts each block with an empty operand stack, so values cross blocks only
//!   through locals, which are memory.
//! - Locals are real stack slots: one Alloca per slot in the entry block. IR v2
//!   parameters occupy slots 0..n, so their slots are pre-filled from the
//!   parameter registers.
//! - Aggregate values (array / struct / union) are pointers into stack memory
//!   and keep the VM value semantics: reads and field projections copy.
//! - Instructions that fault in the VM (array bounds, division by zero) lower to
//!   an explicit guard that branches to a Trap block.

use std::collections::BTreeMap;

use utiny_core::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_ir::v2::inst::{
    CastMode, CompareOpV2, FloatOp, InstructionV2, IntOp, OverflowMode, StdlibBuiltinOp,
    TerminatorV2,
};
use utiny_ir::v2::module::ImportFunc;
use utiny_ir::v2::types::{FloatWidth, IntWidth, TypeId, TypeKind, TypeTable};
use utiny_ir::v2::{FunctionIrV2, VerifiedIrV2};

use crate::{
    BinOpKind, CastKind, CmpOpKind, LirBlock, LirFunction, LirInst, LirTerminator, LirType, Reg,
    UnOpKind,
};

/// Lowers every function of a verified whole program into SSA LIR.
pub fn lower_program_to_lir(program: &VerifiedIrV2) -> DiagnosticResult<Vec<LirFunction>> {
    let ir = program.program();
    let mut out = Vec::with_capacity(ir.functions.len());
    for f in &ir.functions {
        out.push(lower_function_to_lir(
            f,
            &ir.functions,
            &ir.extern_imports,
            &ir.type_table,
        )?);
    }
    Ok(out)
}

/// Lowers a single IR v2 function into an SSA LirFunction.
pub fn lower_function_to_lir(
    f: &FunctionIrV2,
    functions: &[FunctionIrV2],
    imports: &[ImportFunc],
    table: &TypeTable,
) -> DiagnosticResult<LirFunction> {
    let mut lw = Lowerer {
        table,
        functions,
        imports,
        next_reg: f.params.len() as u32,
        next_block: f.blocks.len(),
        blocks: Vec::new(),
        cur_id: f.entry,
        cur: Vec::new(),
        slots: BTreeMap::new(),
        traps: BTreeMap::new(),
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
    for &r in &f.results {
        if lw.is_aggregate(r) {
            return Err(unsupported_type(format!(
                "function {} returns an aggregate value, which would point into the callee frame",
                f.name
            )));
        }
    }

    // Entry prologue: one alloca per slot, parameter slots filled from Reg(0..n).
    for (i, &pty) in f.params.iter().enumerate() {
        let addr = lw.alloca_value(pty)?;
        lw.slots.insert(i, Slot { addr, ty: pty });
        lw.store_value(pty, addr, Reg(i as u32))?;
    }
    for inst in f.blocks.iter().flat_map(|b| &b.instructions) {
        if let InstructionV2::Local(slot, ty) = *inst {
            let addr = lw.alloca_value(ty)?;
            lw.slots.insert(slot, Slot { addr, ty });
        }
    }
    let mut prologue = Some(std::mem::take(&mut lw.cur));

    for (bidx, b) in f.blocks.iter().enumerate() {
        lw.cur_id = bidx;
        lw.cur = if bidx == f.entry {
            prologue.take().unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut stack: Vec<TypedReg> = Vec::new();
        for inst in &b.instructions {
            lw.lower_inst(inst, &mut stack)?;
        }
        let terminator = lw.lower_terminator(&b.terminator, &mut stack)?;
        lw.finish_block(terminator);
    }

    Ok(LirFunction {
        name: f.name.clone(),
        params,
        results,
        entry: f.entry,
        blocks: lw.blocks,
    })
}

#[derive(Debug, Clone, Copy)]
struct TypedReg {
    reg: Reg,
    ty: TypeId,
}

#[derive(Debug, Clone, Copy)]
struct Slot {
    addr: Reg,
    ty: TypeId,
}

struct Lowerer<'a> {
    table: &'a TypeTable,
    functions: &'a [FunctionIrV2],
    imports: &'a [ImportFunc],
    next_reg: u32,
    next_block: usize,
    blocks: Vec<LirBlock>,
    cur_id: usize,
    cur: Vec<LirInst>,
    slots: BTreeMap<usize, Slot>,
    traps: BTreeMap<String, usize>,
}

impl Lowerer<'_> {
    fn fresh(&mut self) -> Reg {
        let r = Reg(self.next_reg);
        self.next_reg += 1;
        r
    }

    fn emit(&mut self, inst: LirInst) {
        self.cur.push(inst);
    }

    fn finish_block(&mut self, terminator: LirTerminator) {
        self.blocks.push(LirBlock {
            id: self.cur_id,
            insts: std::mem::take(&mut self.cur),
            terminator,
        });
    }

    fn trap_block(&mut self, code: &str) -> usize {
        if let Some(&id) = self.traps.get(code) {
            return id;
        }
        let id = self.next_block;
        self.next_block += 1;
        self.blocks.push(LirBlock {
            id,
            insts: Vec::new(),
            terminator: LirTerminator::Trap {
                code: code.to_owned(),
            },
        });
        self.traps.insert(code.to_owned(), id);
        id
    }

    /// Continues in a fresh block only when cond holds; otherwise traps.
    fn guard(&mut self, cond: Reg, code: &str) {
        let trap = self.trap_block(code);
        let next = self.next_block;
        self.next_block += 1;
        self.finish_block(LirTerminator::Branch {
            cond,
            if_true: next,
            if_false: trap,
        });
        self.cur_id = next;
    }

    fn pop(&self, stack: &mut Vec<TypedReg>, what: &str) -> DiagnosticResult<TypedReg> {
        stack.pop().ok_or_else(|| {
            Diagnostic::project_config(
                "E-LIR-STACK-UNDERFLOW",
                format!("operand stack underflow lowering {what}"),
                "the verified IR must keep a balanced operand stack",
            )
        })
    }

    fn slot(&self, slot: usize) -> DiagnosticResult<Slot> {
        self.slots.get(&slot).copied().ok_or_else(|| {
            Diagnostic::project_config(
                "E-IR-LOCAL",
                format!("local slot {slot} is not declared"),
                "",
            )
        })
    }

    // ---- types -----------------------------------------------------------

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
            Some(TypeKind::Pointer { .. })
            | Some(TypeKind::Func { .. })
            | Some(TypeKind::Array { .. })
            | Some(TypeKind::Struct { .. })
            | Some(TypeKind::Union { .. }) => Ok(LirType::Ptr),
            Some(other) => Err(unsupported_type(format!(
                "type {other:?} is not yet lowerable to LIR"
            ))),
            None => Err(Diagnostic::project_config(
                "E-IR-TYPE-ID",
                "type id out of bounds in HIR to LIR lowering",
                "",
            )),
        }
    }

    fn kind(&self, ty: TypeId) -> DiagnosticResult<&TypeKind> {
        self.table
            .get(self.table.unwrap_named(ty))
            .ok_or_else(|| Diagnostic::project_config("E-IR-TYPE-ID", "type id out of bounds", ""))
    }

    fn is_aggregate(&self, ty: TypeId) -> bool {
        matches!(
            self.kind(ty),
            Ok(TypeKind::Array { .. } | TypeKind::Struct { .. } | TypeKind::Union { .. })
        )
    }

    fn size_of(&self, ty: TypeId) -> DiagnosticResult<u64> {
        self.table
            .size_of(ty)
            .ok_or_else(|| unsupported_type(format!("type {ty:?} has no computable size")))
    }

    fn pointee(&self, ptr_ty: TypeId) -> DiagnosticResult<TypeId> {
        match self.kind(ptr_ty)? {
            TypeKind::Pointer { target, .. } => Ok(*target),
            other => Err(invalid(
                "E-IR-TYPE",
                format!("expected a pointer type, got {other:?}"),
            )),
        }
    }

    fn array_parts(&self, ty: TypeId) -> DiagnosticResult<(TypeId, u64)> {
        match self.kind(ty)? {
            TypeKind::Array { elem, len } => Ok((*elem, *len)),
            other => Err(invalid(
                "E-IR-TYPE",
                format!("expected an array type, got {other:?}"),
            )),
        }
    }

    fn struct_fields(&self, ty: TypeId) -> DiagnosticResult<Vec<(TypeId, u64)>> {
        match self.kind(ty)? {
            TypeKind::Struct { fields, .. } => {
                let mut out = Vec::with_capacity(fields.len());
                for f in fields {
                    if f.bitfield.is_some() {
                        return Err(unsupported_type(
                            "bitfield struct fields are not yet lowerable to LIR",
                        ));
                    }
                    out.push((f.ty, f.byte_offset));
                }
                Ok(out)
            }
            other => Err(invalid(
                "E-IR-TYPE",
                format!("expected a struct type, got {other:?}"),
            )),
        }
    }

    fn struct_field(&self, ty: TypeId, idx: usize) -> DiagnosticResult<(TypeId, u64)> {
        let fields = self.struct_fields(ty)?;
        fields
            .get(idx)
            .copied()
            .ok_or_else(|| invalid("E-IR-FIELD", format!("struct field {idx} is out of bounds")))
    }

    fn union_field(&self, ty: TypeId, idx: usize) -> DiagnosticResult<(TypeId, u64)> {
        match self.kind(ty)? {
            TypeKind::Union { fields, .. } => fields.get(idx).map(|f| (f.ty, 0)).ok_or_else(|| {
                invalid("E-IR-FIELD", format!("union field {idx} is out of bounds"))
            }),
            other => Err(invalid(
                "E-IR-TYPE",
                format!("expected a union type, got {other:?}"),
            )),
        }
    }

    fn int_shape(&self, ty: TypeId) -> DiagnosticResult<(u32, bool)> {
        match self.kind(ty)? {
            TypeKind::Int { width, signed } => Ok((u32::from(width.bits()), *signed)),
            other => Err(invalid(
                "E-IR-TYPE",
                format!("expected an integer type, got {other:?}"),
            )),
        }
    }

    // ---- value helpers ---------------------------------------------------

    fn const_int(&mut self, ty: LirType, bits: u64) -> Reg {
        let dst = self.fresh();
        self.emit(LirInst::ConstInt { dst, ty, bits });
        dst
    }

    fn const_i64(&mut self, bits: u64) -> Reg {
        self.const_int(LirType::I64, bits)
    }

    fn const_zero(&mut self, ty: LirType) -> Reg {
        let dst = self.fresh();
        match ty {
            LirType::Bool => self.emit(LirInst::ConstBool { dst, value: false }),
            LirType::F32 | LirType::F64 => self.emit(LirInst::ConstFloat { dst, ty, bits: 0 }),
            _ => self.emit(LirInst::ConstInt { dst, ty, bits: 0 }),
        }
        dst
    }

    fn alloca(&mut self, size: u64, count: Reg) -> Reg {
        let dst = self.fresh();
        self.emit(LirInst::Alloca { dst, size, count });
        dst
    }

    fn alloca_value(&mut self, ty: TypeId) -> DiagnosticResult<Reg> {
        let size = self.size_of(ty)?;
        let one = self.const_i64(1);
        Ok(self.alloca(size, one))
    }

    fn gep_const(&mut self, base: Reg, offset: u64) -> Reg {
        let index = self.const_i64(offset);
        self.gep_scaled(base, index, 1)
    }

    fn gep_scaled(&mut self, base: Reg, index: Reg, scale: u64) -> Reg {
        let dst = self.fresh();
        self.emit(LirInst::Gep {
            dst,
            base,
            index,
            scale,
        });
        dst
    }

    fn memcpy(&mut self, dst: Reg, src: Reg, size: u64) {
        let n = self.const_i64(size);
        self.emit(LirInst::Call {
            dst: None,
            ty: None,
            callee: "memcpy".to_owned(),
            args: vec![dst, src, n],
        });
    }

    fn memset_zero(&mut self, dst: Reg, size: u64) {
        let fill = self.const_int(LirType::I32, 0);
        let n = self.const_i64(size);
        self.emit(LirInst::Call {
            dst: None,
            ty: None,
            callee: "memset".to_owned(),
            args: vec![dst, fill, n],
        });
    }

    fn load_value(&mut self, ty: TypeId, addr: Reg) -> DiagnosticResult<Reg> {
        if self.is_aggregate(ty) {
            let size = self.size_of(ty)?;
            let tmp = self.alloca_value(ty)?;
            self.memcpy(tmp, addr, size);
            return Ok(tmp);
        }
        let lty = self.lir_ty(ty)?;
        let dst = self.fresh();
        self.emit(LirInst::Load { dst, ty: lty, addr });
        Ok(dst)
    }

    fn store_value(&mut self, ty: TypeId, addr: Reg, src: Reg) -> DiagnosticResult<()> {
        if self.is_aggregate(ty) {
            let size = self.size_of(ty)?;
            self.memcpy(addr, src, size);
            return Ok(());
        }
        let lty = self.lir_ty(ty)?;
        self.emit(LirInst::Store { ty: lty, addr, src });
        Ok(())
    }

    fn zero_value(&mut self, ty: TypeId) -> DiagnosticResult<Reg> {
        if self.is_aggregate(ty) {
            let size = self.size_of(ty)?;
            let dst = self.alloca_value(ty)?;
            self.memset_zero(dst, size);
            return Ok(dst);
        }
        let lty = self.lir_ty(ty)?;
        Ok(self.const_zero(lty))
    }

    fn widen_i64(&mut self, v: TypedReg) -> DiagnosticResult<Reg> {
        let lty = self.lir_ty(v.ty)?;
        if lty == LirType::I64 {
            return Ok(v.reg);
        }
        let kind = if matches!(
            lty,
            LirType::Bool | LirType::U8 | LirType::U16 | LirType::U32 | LirType::U64
        ) {
            CastKind::Zext
        } else {
            CastKind::Sext
        };
        let dst = self.fresh();
        self.emit(LirInst::Cast {
            dst,
            kind,
            from: lty,
            to: LirType::I64,
            src: v.reg,
        });
        Ok(dst)
    }

    fn ensure_bool(&mut self, v: TypedReg) -> DiagnosticResult<Reg> {
        let lty = self.lir_ty(v.ty)?;
        if lty == LirType::Bool {
            return Ok(v.reg);
        }
        let zero = self.const_zero(lty);
        let dst = self.fresh();
        self.emit(LirInst::Cmp {
            dst,
            op: CmpOpKind::Ne,
            ty: lty,
            lhs: v.reg,
            rhs: zero,
        });
        Ok(dst)
    }

    /// Coerces an operand whose IR type differs from the operation type: IR v2
    /// accepts any integer width for shift amounts, LIR needs an explicit cast.
    fn coerce(&mut self, v: TypedReg, to: TypeId) -> DiagnosticResult<Reg> {
        let from_lty = self.lir_ty(v.ty)?;
        let to_lty = self.lir_ty(to)?;
        if from_lty == to_lty {
            return Ok(v.reg);
        }
        let kind = match (self.int_shape(v.ty), self.int_shape(to)) {
            (Ok((fw, fsigned)), Ok((tw, _))) => {
                if tw < fw {
                    CastKind::Trunc
                } else if tw > fw {
                    if fsigned {
                        CastKind::Sext
                    } else {
                        CastKind::Zext
                    }
                } else {
                    CastKind::Bitcast
                }
            }
            _ if matches!(self.kind(v.ty)?, TypeKind::Float { .. })
                && matches!(self.kind(to)?, TypeKind::Float { .. }) =>
            {
                CastKind::FloatToFloat
            }
            _ => CastKind::Bitcast,
        };
        let dst = self.fresh();
        self.emit(LirInst::Cast {
            dst,
            kind,
            from: from_lty,
            to: to_lty,
            src: v.reg,
        });
        Ok(dst)
    }

    fn guard_index(&mut self, idx: TypedReg, len: u64) -> DiagnosticResult<()> {
        let lty = self.lir_ty(idx.ty)?;
        let uty = unsigned_of(lty);
        let idx_u = if uty == lty {
            idx.reg
        } else {
            let dst = self.fresh();
            self.emit(LirInst::Cast {
                dst,
                kind: CastKind::Bitcast,
                from: lty,
                to: uty,
                src: idx.reg,
            });
            dst
        };
        let limit = self.const_int(uty, len);
        let cond = self.fresh();
        self.emit(LirInst::Cmp {
            dst: cond,
            op: CmpOpKind::Lt,
            ty: uty,
            lhs: idx_u,
            rhs: limit,
        });
        self.guard(cond, "E-VM-ARRAY-BOUNDS");
        Ok(())
    }

    // ---- instructions ----------------------------------------------------

    fn lower_inst(
        &mut self,
        inst: &InstructionV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        match inst {
            InstructionV2::ConstUnit
            | InstructionV2::ScopeEnter
            | InstructionV2::ScopeExit
            | InstructionV2::Local(..) => {}
            InstructionV2::ConstBool(b) => {
                let dst = self.fresh();
                self.emit(LirInst::ConstBool { dst, value: *b });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.bool_id(),
                });
            }
            InstructionV2::ConstInt { ty, bits } => {
                let lty = self.lir_ty(*ty)?;
                let dst = self.fresh();
                self.emit(LirInst::ConstInt {
                    dst,
                    ty: lty,
                    bits: *bits,
                });
                stack.push(TypedReg { reg: dst, ty: *ty });
            }
            InstructionV2::ConstFloat { ty, bits } => {
                let lty = self.lir_ty(*ty)?;
                let dst = self.fresh();
                self.emit(LirInst::ConstFloat {
                    dst,
                    ty: lty,
                    bits: *bits,
                });
                stack.push(TypedReg { reg: dst, ty: *ty });
            }
            InstructionV2::ConstNull(ty) => {
                let dst = self.const_int(LirType::Ptr, 0);
                stack.push(TypedReg { reg: dst, ty: *ty });
            }
            InstructionV2::ZeroInit(ty) => {
                let v = self.zero_value(*ty)?;
                stack.push(TypedReg { reg: v, ty: *ty });
            }
            InstructionV2::LoadLocal(slot) => {
                let s = self.slot(*slot)?;
                let v = self.load_value(s.ty, s.addr)?;
                stack.push(TypedReg { reg: v, ty: s.ty });
            }
            InstructionV2::StoreLocal(slot) => {
                let v = self.pop(stack, "StoreLocal")?;
                let s = self.slot(*slot)?;
                self.store_value(s.ty, s.addr, v.reg)?;
            }
            InstructionV2::MakeArray { ty, len } => {
                let (elem, _) = self.array_parts(*ty)?;
                let mut elems = Vec::with_capacity(*len as usize);
                for _ in 0..(*len as usize) {
                    elems.push(self.pop(stack, "MakeArray")?);
                }
                elems.reverse();
                let base = self.alloca_value(*ty)?;
                let esize = self.size_of(elem)?;
                for (i, e) in elems.iter().enumerate() {
                    let addr = self.gep_const(base, (i as u64) * esize);
                    self.store_value(elem, addr, e.reg)?;
                }
                stack.push(TypedReg { reg: base, ty: *ty });
            }
            InstructionV2::MakeStruct { ty } => {
                let fields = self.struct_fields(*ty)?;
                let mut vals = Vec::with_capacity(fields.len());
                for _ in 0..fields.len() {
                    vals.push(self.pop(stack, "MakeStruct")?);
                }
                vals.reverse();
                let base = self.alloca_value(*ty)?;
                for ((fty, off), v) in fields.iter().zip(vals.iter()) {
                    let addr = self.gep_const(base, *off);
                    self.store_value(*fty, addr, v.reg)?;
                }
                stack.push(TypedReg { reg: base, ty: *ty });
            }
            InstructionV2::MakeUnion { ty, field_idx } => {
                let (fty, off) = self.union_field(*ty, *field_idx)?;
                let v = self.pop(stack, "MakeUnion")?;
                let base = self.alloca_value(*ty)?;
                let addr = self.gep_const(base, off);
                self.store_value(fty, addr, v.reg)?;
                stack.push(TypedReg { reg: base, ty: *ty });
            }
            InstructionV2::IndexArrayAt { ty, .. } => {
                let (elem, len) = self.array_parts(*ty)?;
                let idx = self.pop(stack, "IndexArrayAt index")?;
                let base = self.pop(stack, "IndexArrayAt array")?;
                self.guard_index(idx, len)?;
                let esize = self.size_of(elem)?;
                let addr = self.gep_scaled(base.reg, idx.reg, esize);
                let v = self.load_value(elem, addr)?;
                stack.push(TypedReg { reg: v, ty: elem });
            }
            InstructionV2::SetArrayElemAt { ty, .. } => {
                let (elem, len) = self.array_parts(*ty)?;
                let val = self.pop(stack, "SetArrayElemAt value")?;
                let idx = self.pop(stack, "SetArrayElemAt index")?;
                let base = self.pop(stack, "SetArrayElemAt array")?;
                self.guard_index(idx, len)?;
                let esize = self.size_of(elem)?;
                let addr = self.gep_scaled(base.reg, idx.reg, esize);
                self.store_value(elem, addr, val.reg)?;
                stack.push(TypedReg {
                    reg: base.reg,
                    ty: *ty,
                });
            }
            InstructionV2::ProjectField { ty, field_idx } => {
                let (fty, off) = self.struct_field(*ty, *field_idx)?;
                let base = self.pop(stack, "ProjectField")?;
                let addr = self.gep_const(base.reg, off);
                let v = self.load_value(fty, addr)?;
                stack.push(TypedReg { reg: v, ty: fty });
            }
            InstructionV2::SetField { ty, field_idx } => {
                let (fty, off) = self.struct_field(*ty, *field_idx)?;
                let val = self.pop(stack, "SetField value")?;
                let base = self.pop(stack, "SetField struct")?;
                let addr = self.gep_const(base.reg, off);
                self.store_value(fty, addr, val.reg)?;
                stack.push(TypedReg {
                    reg: base.reg,
                    ty: *ty,
                });
            }
            InstructionV2::ReadUnionFieldAt { ty, field_idx, .. } => {
                let (fty, off) = self.union_field(*ty, *field_idx)?;
                let base = self.pop(stack, "ReadUnionFieldAt")?;
                let addr = self.gep_const(base.reg, off);
                let v = self.load_value(fty, addr)?;
                stack.push(TypedReg { reg: v, ty: fty });
            }
            InstructionV2::WriteUnionFieldAt { ty, field_idx, .. } => {
                let (fty, off) = self.union_field(*ty, *field_idx)?;
                let val = self.pop(stack, "WriteUnionFieldAt value")?;
                let base = self.pop(stack, "WriteUnionFieldAt union")?;
                let addr = self.gep_const(base.reg, off);
                self.store_value(fty, addr, val.reg)?;
                stack.push(TypedReg {
                    reg: base.reg,
                    ty: *ty,
                });
            }
            InstructionV2::WrapNamed { to, .. } | InstructionV2::UnwrapNamed { to, .. } => {
                // Named and enum wrappers share the underlying representation.
                let v = self.pop(stack, "named wrapper")?;
                stack.push(TypedReg {
                    reg: v.reg,
                    ty: *to,
                });
            }
            InstructionV2::StackAllocAt {
                ptr_ty,
                count_on_stack,
                ..
            } => {
                let target = self.pointee(*ptr_ty)?;
                let size = self.size_of(target)?;
                let count = if *count_on_stack {
                    self.pop(stack, "StackAllocAt count")?.reg
                } else {
                    self.const_i64(1)
                };
                let dst = self.alloca(size, count);
                stack.push(TypedReg {
                    reg: dst,
                    ty: *ptr_ty,
                });
            }
            InstructionV2::HeapAllocAt {
                ptr_ty,
                count_on_stack,
                ..
            } => {
                let target = self.pointee(*ptr_ty)?;
                let size = self.size_of(target)?;
                let total = if *count_on_stack {
                    let c = self.pop(stack, "HeapAllocAt count")?;
                    let c64 = self.widen_i64(c)?;
                    let sz = self.const_i64(size);
                    let dst = self.fresh();
                    self.emit(LirInst::BinOp {
                        dst,
                        op: BinOpKind::Mul,
                        ty: LirType::I64,
                        lhs: sz,
                        rhs: c64,
                        checked: false,
                    });
                    dst
                } else {
                    self.const_i64(size)
                };
                let dst = self.fresh();
                self.emit(LirInst::Call {
                    dst: Some(dst),
                    ty: Some(LirType::Ptr),
                    callee: "malloc".to_owned(),
                    args: vec![total],
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: *ptr_ty,
                });
            }
            InstructionV2::HeapFreeAt { .. } => {
                let p = self.pop(stack, "HeapFreeAt")?;
                self.emit(LirInst::Call {
                    dst: None,
                    ty: None,
                    callee: "free".to_owned(),
                    args: vec![p.reg],
                });
            }
            InstructionV2::MarkReadonly { ptr_ty } => {
                let p = self.pop(stack, "MarkReadonly")?;
                stack.push(TypedReg {
                    reg: p.reg,
                    ty: *ptr_ty,
                });
            }
            InstructionV2::LoadPtrAt { ptr_ty, .. } => {
                let target = self.pointee(*ptr_ty)?;
                let p = self.pop(stack, "LoadPtrAt")?;
                let v = self.load_value(target, p.reg)?;
                stack.push(TypedReg { reg: v, ty: target });
            }
            InstructionV2::StorePtrAt { ptr_ty, .. } => {
                let target = self.pointee(*ptr_ty)?;
                let val = self.pop(stack, "StorePtrAt value")?;
                let p = self.pop(stack, "StorePtrAt pointer")?;
                self.store_value(target, p.reg, val.reg)?;
            }
            InstructionV2::PtrAddAt { ptr_ty, .. } => {
                let target = self.pointee(*ptr_ty)?;
                let scale = self.size_of(target)?;
                let off = self.pop(stack, "PtrAddAt offset")?;
                let p = self.pop(stack, "PtrAddAt pointer")?;
                let dst = self.gep_scaled(p.reg, off.reg, scale);
                stack.push(TypedReg {
                    reg: dst,
                    ty: *ptr_ty,
                });
            }
            InstructionV2::PtrDiffAt { ptr_ty, .. } => {
                let target = self.pointee(*ptr_ty)?;
                let scale = self.size_of(target)?;
                let rhs = self.pop(stack, "PtrDiffAt rhs")?;
                let lhs = self.pop(stack, "PtrDiffAt lhs")?;
                let dst = self.fresh();
                self.emit(LirInst::PtrDiff {
                    dst,
                    ty: LirType::I64,
                    lhs: lhs.reg,
                    rhs: rhs.reg,
                    scale,
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.i64_id(),
                });
            }
            InstructionV2::IntOpAt {
                ty, op, overflow, ..
            } => {
                let lty = self.lir_ty(*ty)?;
                let checked = matches!(overflow, OverflowMode::Checked);
                match op {
                    IntOp::Neg | IntOp::BitNot => {
                        let src = self.coerce(self.pop(stack, "IntOp unary")?, *ty)?;
                        let dst = self.fresh();
                        let kind = if matches!(op, IntOp::Neg) {
                            UnOpKind::Neg
                        } else {
                            UnOpKind::Not
                        };
                        self.emit(LirInst::UnOp {
                            dst,
                            op: kind,
                            ty: lty,
                            src,
                            checked: checked && matches!(op, IntOp::Neg),
                        });
                        stack.push(TypedReg { reg: dst, ty: *ty });
                    }
                    _ => {
                        let rhs = self.coerce(self.pop(stack, "IntOp rhs")?, *ty)?;
                        let lhs = self.coerce(self.pop(stack, "IntOp lhs")?, *ty)?;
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
                        if matches!(op, IntOp::Div | IntOp::Rem) {
                            let zero = self.const_zero(lty);
                            let cond = self.fresh();
                            self.emit(LirInst::Cmp {
                                dst: cond,
                                op: CmpOpKind::Ne,
                                ty: lty,
                                lhs: rhs,
                                rhs: zero,
                            });
                            self.guard(cond, "E-VM-DIVIDE-BY-ZERO");
                        }
                        let dst = self.fresh();
                        self.emit(LirInst::BinOp {
                            dst,
                            op: kind,
                            ty: lty,
                            lhs,
                            rhs,
                            checked,
                        });
                        stack.push(TypedReg { reg: dst, ty: *ty });
                    }
                }
            }
            InstructionV2::FloatOpAt { ty, op, .. } => {
                let lty = self.lir_ty(*ty)?;
                if matches!(op, FloatOp::Neg) {
                    let src = self.coerce(self.pop(stack, "FloatOp unary")?, *ty)?;
                    let dst = self.fresh();
                    self.emit(LirInst::UnOp {
                        dst,
                        op: UnOpKind::Neg,
                        ty: lty,
                        src,
                        checked: false,
                    });
                    stack.push(TypedReg { reg: dst, ty: *ty });
                } else {
                    let rhs = self.coerce(self.pop(stack, "FloatOp rhs")?, *ty)?;
                    let lhs = self.coerce(self.pop(stack, "FloatOp lhs")?, *ty)?;
                    let kind = match op {
                        FloatOp::Add => BinOpKind::Add,
                        FloatOp::Sub => BinOpKind::Sub,
                        FloatOp::Mul => BinOpKind::Mul,
                        FloatOp::Div => BinOpKind::Div,
                        FloatOp::Neg => unreachable!(),
                    };
                    let dst = self.fresh();
                    self.emit(LirInst::BinOp {
                        dst,
                        op: kind,
                        ty: lty,
                        lhs,
                        rhs,
                        checked: false,
                    });
                    stack.push(TypedReg { reg: dst, ty: *ty });
                }
            }
            InstructionV2::CompareAt { ty, op, .. } => {
                let lty = self.lir_ty(*ty)?;
                let rhs = self.coerce(self.pop(stack, "CompareAt rhs")?, *ty)?;
                let lhs = self.coerce(self.pop(stack, "CompareAt lhs")?, *ty)?;
                let kind = match op {
                    CompareOpV2::Eq => CmpOpKind::Eq,
                    CompareOpV2::Ne => CmpOpKind::Ne,
                    CompareOpV2::Lt => CmpOpKind::Lt,
                    CompareOpV2::Le => CmpOpKind::Le,
                    CompareOpV2::Gt => CmpOpKind::Gt,
                    CompareOpV2::Ge => CmpOpKind::Ge,
                };
                let dst = self.fresh();
                self.emit(LirInst::Cmp {
                    dst,
                    op: kind,
                    ty: lty,
                    lhs,
                    rhs,
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.bool_id(),
                });
            }
            InstructionV2::Not => {
                let src = self.pop(stack, "Not")?;
                let dst = self.fresh();
                self.emit(LirInst::UnOp {
                    dst,
                    op: UnOpKind::Not,
                    ty: LirType::Bool,
                    src: src.reg,
                    checked: false,
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.bool_id(),
                });
            }
            InstructionV2::CastAt { from, to, mode, .. } => {
                let src = self.pop(stack, "CastAt")?;
                let v = self.lower_cast(src, *from, *to, *mode)?;
                stack.push(TypedReg { reg: v, ty: *to });
            }
            InstructionV2::CallDirect { function } => {
                let callee = self.functions.get(*function).cloned().ok_or_else(|| {
                    invalid(
                        "E-IR-CALL",
                        format!("call refers to missing function {function}"),
                    )
                })?;
                self.lower_call(&callee.name, &callee.params, &callee.results, stack)?;
            }
            InstructionV2::CallExtern { import_idx } => {
                let imp = self.imports.get(*import_idx).cloned().ok_or_else(|| {
                    invalid(
                        "E-IR-CALL",
                        format!("extern import {import_idx} is out of bounds"),
                    )
                })?;
                self.lower_call(&imp.symbol, &imp.params, &imp.results, stack)?;
            }
            InstructionV2::BuiltinAt { op, aux_ty, .. } => {
                self.lower_builtin(*op, *aux_ty, stack)?;
            }
            InstructionV2::Drop => {
                let _ = self.pop(stack, "Drop")?;
            }
            other => {
                return Err(unsupported_inst(format!(
                    "instruction {} is not yet lowerable to LIR",
                    inst_name(other)
                )));
            }
        }
        Ok(())
    }

    fn lower_cast(
        &mut self,
        src: TypedReg,
        from: TypeId,
        to: TypeId,
        mode: CastMode,
    ) -> DiagnosticResult<Reg> {
        let from_lty = self.lir_ty(from)?;
        let to_lty = self.lir_ty(to)?;
        let kind = match mode {
            CastMode::IntToInt => {
                let (fw, fsigned) = self.int_shape(from)?;
                let (tw, _) = self.int_shape(to)?;
                if tw < fw {
                    CastKind::Trunc
                } else if tw > fw {
                    if fsigned {
                        CastKind::Sext
                    } else {
                        CastKind::Zext
                    }
                } else {
                    CastKind::Bitcast
                }
            }
            CastMode::IntToFloat => CastKind::IntToFloat,
            CastMode::FloatToIntC11 | CastMode::FloatToIntGo => CastKind::FloatToInt,
            CastMode::FloatToFloat => CastKind::FloatToFloat,
            CastMode::BoolToInt => CastKind::Zext,
            CastMode::ScalarToBool => {
                let zero = self.const_zero(from_lty);
                let dst = self.fresh();
                self.emit(LirInst::Cmp {
                    dst,
                    op: CmpOpKind::Ne,
                    ty: from_lty,
                    lhs: src.reg,
                    rhs: zero,
                });
                return Ok(dst);
            }
            CastMode::PtrToPtr => return Ok(src.reg),
            other => {
                return Err(unsupported_type(format!(
                    "cast mode {other:?} is not yet lowerable to LIR"
                )));
            }
        };
        let dst = self.fresh();
        self.emit(LirInst::Cast {
            dst,
            kind,
            from: from_lty,
            to: to_lty,
            src: src.reg,
        });
        Ok(dst)
    }

    fn lower_call(
        &mut self,
        name: &str,
        params: &[TypeId],
        results: &[TypeId],
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        if results.len() > 1 {
            return Err(unsupported_inst(format!(
                "call to {name} returns {} values; multi-result calls are not yet lowerable",
                results.len()
            )));
        }
        let mut args = Vec::with_capacity(params.len());
        for _ in 0..params.len() {
            args.push(self.pop(stack, "call argument")?.reg);
        }
        args.reverse();
        match results.first() {
            Some(&rty) => {
                if self.is_aggregate(rty) {
                    return Err(unsupported_type(format!(
                        "call to {name} returns an aggregate value"
                    )));
                }
                let lty = self.lir_ty(rty)?;
                let dst = self.fresh();
                self.emit(LirInst::Call {
                    dst: Some(dst),
                    ty: Some(lty),
                    callee: name.to_owned(),
                    args,
                });
                stack.push(TypedReg { reg: dst, ty: rty });
            }
            None => self.emit(LirInst::Call {
                dst: None,
                ty: None,
                callee: name.to_owned(),
                args,
            }),
        }
        Ok(())
    }

    fn lower_builtin(
        &mut self,
        op: StdlibBuiltinOp,
        aux_ty: Option<TypeId>,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<()> {
        // Pointer-typed builtins without an explicit aux type fall back to the
        // canonical void-pointer slot, matching the native backend.
        let ptr_ty = aux_ty.unwrap_or(TypeId(13));
        match op {
            StdlibBuiltinOp::WriteStdoutByte => {
                let v = self.pop(stack, "WriteStdoutByte")?;
                let dst = self.fresh();
                self.emit(LirInst::Call {
                    dst: Some(dst),
                    ty: Some(LirType::I32),
                    callee: "putchar".to_owned(),
                    args: vec![v.reg],
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.i32_id(),
                });
            }
            StdlibBuiltinOp::AllocBytes => {
                let n = self.pop(stack, "AllocBytes")?;
                let n64 = self.widen_i64(n)?;
                let dst = self.fresh();
                self.emit(LirInst::Call {
                    dst: Some(dst),
                    ty: Some(LirType::Ptr),
                    callee: "malloc".to_owned(),
                    args: vec![n64],
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: ptr_ty,
                });
            }
            StdlibBuiltinOp::ReallocBytes => {
                let n = self.pop(stack, "ReallocBytes size")?;
                let p = self.pop(stack, "ReallocBytes pointer")?;
                let n64 = self.widen_i64(n)?;
                let dst = self.fresh();
                self.emit(LirInst::Call {
                    dst: Some(dst),
                    ty: Some(LirType::Ptr),
                    callee: "realloc".to_owned(),
                    args: vec![p.reg, n64],
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: ptr_ty,
                });
            }
            StdlibBuiltinOp::FreeBytes => {
                let p = self.pop(stack, "FreeBytes")?;
                self.emit(LirInst::Call {
                    dst: None,
                    ty: None,
                    callee: "free".to_owned(),
                    args: vec![p.reg],
                });
            }
            StdlibBuiltinOp::MemCopy => {
                let n = self.pop(stack, "MemCopy length")?;
                let src = self.pop(stack, "MemCopy source")?;
                let dst_ptr = self.pop(stack, "MemCopy destination")?;
                let n64 = self.widen_i64(n)?;
                let dst = self.fresh();
                self.emit(LirInst::Call {
                    dst: Some(dst),
                    ty: Some(LirType::Ptr),
                    callee: "memcpy".to_owned(),
                    args: vec![dst_ptr.reg, src.reg, n64],
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: ptr_ty,
                });
            }
            StdlibBuiltinOp::MathSqrt
            | StdlibBuiltinOp::MathFloor
            | StdlibBuiltinOp::MathCeil
            | StdlibBuiltinOp::MathFabs
            | StdlibBuiltinOp::MathSin
            | StdlibBuiltinOp::MathCos
            | StdlibBuiltinOp::MathLog
            | StdlibBuiltinOp::MathExp
            | StdlibBuiltinOp::MathTan
            | StdlibBuiltinOp::MathRound
            | StdlibBuiltinOp::MathTrunc
            | StdlibBuiltinOp::MathPow
            | StdlibBuiltinOp::MathFmod
            | StdlibBuiltinOp::MathAtan2 => {
                let arity = if matches!(
                    op,
                    StdlibBuiltinOp::MathPow
                        | StdlibBuiltinOp::MathFmod
                        | StdlibBuiltinOp::MathAtan2
                ) {
                    2
                } else {
                    1
                };
                let mut args = Vec::with_capacity(arity);
                for _ in 0..arity {
                    args.push(self.pop(stack, "math builtin argument")?.reg);
                }
                args.reverse();
                let name = match op {
                    StdlibBuiltinOp::MathSqrt => "sqrt",
                    StdlibBuiltinOp::MathFloor => "floor",
                    StdlibBuiltinOp::MathCeil => "ceil",
                    StdlibBuiltinOp::MathFabs => "fabs",
                    StdlibBuiltinOp::MathSin => "sin",
                    StdlibBuiltinOp::MathCos => "cos",
                    StdlibBuiltinOp::MathLog => "log",
                    StdlibBuiltinOp::MathExp => "exp",
                    StdlibBuiltinOp::MathTan => "tan",
                    StdlibBuiltinOp::MathRound => "round",
                    StdlibBuiltinOp::MathTrunc => "trunc",
                    StdlibBuiltinOp::MathPow => "pow",
                    StdlibBuiltinOp::MathFmod => "fmod",
                    _ => "atan2",
                };
                let dst = self.fresh();
                self.emit(LirInst::Call {
                    dst: Some(dst),
                    ty: Some(LirType::F64),
                    callee: name.to_owned(),
                    args,
                });
                stack.push(TypedReg {
                    reg: dst,
                    ty: self.table.f64_id(),
                });
            }
            other => {
                return Err(unsupported_type(format!(
                    "builtin {other:?} needs the String type, which is not yet lowerable to LIR"
                )));
            }
        }
        Ok(())
    }

    fn lower_terminator(
        &mut self,
        term: &TerminatorV2,
        stack: &mut Vec<TypedReg>,
    ) -> DiagnosticResult<LirTerminator> {
        Ok(match term {
            TerminatorV2::Return { count } => {
                let mut regs = Vec::with_capacity(*count);
                for _ in 0..*count {
                    regs.push(self.pop(stack, "Return")?.reg);
                }
                regs.reverse();
                LirTerminator::Return(regs)
            }
            TerminatorV2::Jump { target } => LirTerminator::Jump(*target),
            TerminatorV2::Branch { if_true, if_false } => {
                let c = self.pop(stack, "Branch")?;
                let cond = self.ensure_bool(c)?;
                LirTerminator::Branch {
                    cond,
                    if_true: *if_true,
                    if_false: *if_false,
                }
            }
        })
    }
}

fn unsigned_of(ty: LirType) -> LirType {
    match ty {
        LirType::I8 => LirType::U8,
        LirType::I16 => LirType::U16,
        LirType::I32 => LirType::U32,
        LirType::I64 => LirType::U64,
        other => other,
    }
}

fn unsupported_type(msg: impl Into<String>) -> Box<Diagnostic> {
    Diagnostic::project_config(
        "E-LIR-UNSUPPORTED-TYPE",
        msg,
        "string, slice, map, interface, channel, closure, dynamic, Rc/RefCell, tagged-enum and complex values land with the Go and polyglot lowering",
    )
}

fn unsupported_inst(msg: impl Into<String>) -> Box<Diagnostic> {
    Diagnostic::project_config(
        "E-LIR-UNSUPPORTED-INST",
        msg,
        "slices, strings, maps, closures, interfaces, channels, goroutines, defer/panic, exceptions and dynamic values land with the Go and polyglot lowering",
    )
}

fn invalid(code: &str, msg: impl Into<String>) -> Box<Diagnostic> {
    Diagnostic::project_config(code, msg, "")
}

fn inst_name(inst: &InstructionV2) -> String {
    format!("{inst:?}")
        .chars()
        .take_while(|c| c.is_alphanumeric())
        .collect()
}

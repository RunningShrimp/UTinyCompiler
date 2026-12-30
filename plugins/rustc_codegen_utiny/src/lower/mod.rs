//! MIR function lowering into `utiny_ir::ssa::SsaFunction`.

mod place;
mod rvalue;
mod term;

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use rustc_abi::{BackendRepr, TyAndLayout};
use rustc_middle::mir::interpret::Scalar as InterpScalar;
use rustc_middle::mir::{
    BasicBlock, Body, ConstValue, InlineAsmOperand, Local, Operand, Rvalue, StatementKind,
    TerminatorKind,
};
use rustc_middle::ty::{Instance, InstanceKind, Ty, TyCtxt, TyKind, TypingEnv};
use rustc_span::Span;
use utiny_ir::ssa::{
    Arena, BinOp, BlockId, FuncId, GepIndex, ICmpPred, Inst, InstNode, SsaBlock, SsaFunction,
    SsaParam, SsaTypeTable, SymbolRef, Term, TrapCode, TypeId, ValueDef, ValueId, ValueKind,
};

use crate::constant::ModuleCtx;
use crate::types::{
    AbiArgPlan, LoweredFnSig, int_type, is_valid_mem_align, lower_fn_abi, mask_int,
    pair_second_offset, scalar_ssa_type, slot_array_type,
};

/// Address of a MIR `Place` inside the lowered SSA function.
#[derive(Clone, Copy)]
pub struct PlaceAddr<'tcx> {
    pub ptr: ValueId,
    pub layout: TyAndLayout<'tcx, Ty<'tcx>>,
    pub align: u32,
    pub meta: Option<ValueId>,
}

/// Lowers one monomorphized `Instance` into its pre-reserved `FuncId`.
pub fn lower_function<'tcx>(cx: &mut ModuleCtx<'tcx>, instance: Instance<'tcx>, fid: FuncId) {
    let tcx = cx.tcx;
    let body = tcx.instance_mir(instance.def);
    let fn_abi = tcx
        .fn_abi_of_instance(
            TypingEnv::fully_monomorphized()
                .as_query_input((instance, rustc_middle::ty::List::empty())),
        )
        .unwrap_or_else(|e| {
            tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: failed to compute FnAbi for `{instance}`: {e:?}"
            ))
        });
    let allow_simd = cx.is_internal_simd_fn(instance);
    let sig = lower_fn_abi(tcx, &mut cx.module, fn_abi, allow_simd).unwrap_or_else(|e| {
        tcx.dcx().fatal(format!(
            "rustc_codegen_utiny: unsupported FnAbi for `{instance}`: {e}"
        ))
    });

    let (linkage, vis_name) = match cx.module.functions().get(fid.0) {
        Some(f) => (f.linkage, f.name.clone()),
        None => unreachable!("reserved FuncId must exist"),
    };

    let mut values = Arena::new();
    let params: Vec<SsaParam> = sig
        .param_tys
        .iter()
        .enumerate()
        .map(|(i, &ty)| {
            let value = ValueId(values.alloc(ValueDef {
                ty,
                kind: ValueKind::Param { index: i as u32 },
            }));
            SsaParam {
                name: format!("p{i}"),
                ty,
                value,
                byval_align: sig.param_byval_aligns.get(i).copied().flatten(),
            }
        })
        .collect();

    let mut blocks = Arena::new();
    let entry_bb = BlockId(blocks.alloc(SsaBlock {
        name: "entry".to_owned(),
        insts: Vec::new(),
        term: Term::Unreachable,
    }));

    let func = SsaFunction {
        name: vis_name,
        linkage,
        calling_conv: utiny_ir::ssa::CallingConv::C,
        params,
        ret_ty: sig.ret_ty,
        variadic: sig.variadic,
        section: tcx
            .codegen_fn_attrs(instance.def_id())
            .link_section
            .map(|s| s.as_str().to_owned()),
        is_declaration: false,
        blocks,
        values,
        entry: Some(entry_bb),
        span: None,
        debug_subprogram: None,
        is_noreturn: false,
        inline_hint: utiny_ir::ssa::InlineHint::None,
    };

    let reachable = compute_reachable_blocks(body);
    let const_bools = compute_const_bool_locals(tcx, body, instance);
    let mut bb_map = BTreeMap::new();
    let mut func = func;
    for bb in &reachable {
        let bid = BlockId(func.blocks.alloc(SsaBlock {
            name: format!("mir_bb{}", bb.as_u32()),
            insts: Vec::new(),
            term: Term::Unreachable,
        }));
        bb_map.insert(*bb, bid);
    }

    let mut fx = FnCtx {
        cx,
        instance,
        body,
        sig,
        func,
        entry_bb,
        cur_bb: entry_bb,
        bb_map,
        locals: BTreeMap::new(),
        const_bools,
        sret_ptr: None,
        caller_loc_param: None,
    };

    fx.setup_locals_and_params();

    let start_bid = fx.bb_map[&rustc_middle::mir::START_BLOCK];
    fx.terminate(Term::Br(start_bid));

    // Lower only blocks reachable after folding immutable const-bool locals / RuntimeChecks,
    // preventing dead precondition_check calls or orphan ValueDefs.
    let mut visited_mir = BTreeSet::new();
    let mut worklist = VecDeque::new();
    visited_mir.insert(rustc_middle::mir::START_BLOCK);
    worklist.push_back(rustc_middle::mir::START_BLOCK);
    while let Some(bb) = worklist.pop_front() {
        let bid = fx.bb_map[&bb];
        fx.cur_bb = bid;
        let data = &body.basic_blocks[bb];
        for stmt in &data.statements {
            fx.lower_statement(&stmt.kind);
        }
        fx.lower_terminator(&data.terminator.kind, data.terminator.source_info.span);
        // Enqueue MIR blocks targeted by the terminator we actually emitted!
        let mut live_bids = BTreeSet::new();
        let mut scan_q = VecDeque::new();
        live_bids.insert(bid);
        scan_q.push_back(bid);
        while let Some(b) = scan_q.pop_front() {
            let term = &fx.func.blocks.get(b.0).expect("block").term;
            let mut add = |t: BlockId| {
                if live_bids.insert(t) {
                    scan_q.push_back(t);
                }
            };
            match term {
                Term::Br(t) => add(*t),
                Term::CondBr {
                    then_bb, else_bb, ..
                } => {
                    add(*then_bb);
                    add(*else_bb);
                }
                Term::Switch {
                    default_bb, cases, ..
                } => {
                    add(*default_bb);
                    for (_, t) in cases {
                        add(*t);
                    }
                }
                Term::CallBr {
                    normal, indirect, ..
                } => {
                    add(*normal);
                    for t in indirect {
                        add(*t);
                    }
                }
                Term::Ret(_) | Term::Unreachable | Term::Trap(_) => {}
            }
        }
        for (&mbb, &mbid) in &fx.bb_map {
            if live_bids.contains(&mbid) && visited_mir.insert(mbb) {
                worklist.push_back(mbb);
            }
        }
    }

    let built = fx.func;
    if let Some(slot) = cx.module.functions_mut().get_mut(fid.0) {
        *slot = built;
    }
}

fn compute_reachable_blocks(body: &Body<'_>) -> Vec<BasicBlock> {
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    let mut order = Vec::new();
    let start = rustc_middle::mir::START_BLOCK;
    visited.insert(start);
    queue.push_back(start);
    while let Some(bb) = queue.pop_front() {
        order.push(bb);
        let term = &body.basic_blocks[bb].terminator;
        let mut push = |t: BasicBlock| {
            if visited.insert(t) {
                queue.push_back(t);
            }
        };
        match &term.kind {
            TerminatorKind::Goto { target, .. } => push(*target),
            TerminatorKind::SwitchInt { targets, .. } => {
                for (_, t) in targets.iter() {
                    push(t);
                }
                push(targets.otherwise());
            }
            TerminatorKind::Assert { target, .. } => push(*target),
            TerminatorKind::Call { target, .. } => {
                if let Some(t) = *target {
                    push(t);
                }
            }
            TerminatorKind::Drop { target, .. } => push(*target),
            TerminatorKind::FalseEdge { real_target, .. }
            | TerminatorKind::FalseUnwind { real_target, .. } => push(*real_target),
            TerminatorKind::InlineAsm { targets, .. } => {
                for &t in targets.iter() {
                    push(t);
                }
            }
            TerminatorKind::Return
            | TerminatorKind::Unreachable
            | TerminatorKind::UnwindResume
            | TerminatorKind::UnwindTerminate(_)
            | TerminatorKind::TailCall { .. }
            | TerminatorKind::CoroutineDrop
            | TerminatorKind::Yield { .. } => {}
        }
    }
    order
}

fn compute_const_bool_locals<'tcx>(
    tcx: TyCtxt<'tcx>,
    body: &Body<'tcx>,
    instance: Instance<'tcx>,
) -> BTreeMap<Local, bool> {
    let mut disqualified = BTreeSet::new();
    let mut write_count: BTreeMap<Local, usize> = BTreeMap::new();
    let mut candidate: BTreeMap<Local, bool> = BTreeMap::new();

    for bb_data in body.basic_blocks.iter() {
        for stmt in &bb_data.statements {
            match &stmt.kind {
                StatementKind::Assign(boxed) => {
                    let (place, rvalue) = &**boxed;
                    match rvalue {
                        Rvalue::Ref(_, _, p) | Rvalue::RawPtr(_, p) | Rvalue::Reborrow(_, _, p) => {
                            disqualified.insert(p.local);
                        }
                        _ => {}
                    }
                    let l = place.local;
                    if !place.projection.is_empty() {
                        disqualified.insert(l);
                        continue;
                    }
                    let count = write_count.entry(l).or_insert(0);
                    *count += 1;
                    if *count > 1 {
                        disqualified.insert(l);
                        continue;
                    }
                    let val = match rvalue {
                        Rvalue::Use(Operand::RuntimeChecks(rc), _) => Some(rc.value(tcx.sess)),
                        Rvalue::Use(Operand::Constant(c), _) if c.const_.ty().is_bool() => {
                            let inst_c = instance.instantiate_mir_and_normalize_erasing_regions(
                                tcx,
                                TypingEnv::fully_monomorphized(),
                                rustc_middle::ty::EarlyBinder::bind(tcx, c.const_),
                            );
                            inst_c
                                .eval(tcx, TypingEnv::fully_monomorphized(), body.span)
                                .ok()
                                .and_then(|cv| match cv {
                                    ConstValue::Scalar(InterpScalar::Int(si))
                                        if si.size().bytes() == 1 =>
                                    {
                                        Some(si.to_u8() != 0)
                                    }
                                    _ => None,
                                })
                        }
                        _ => None,
                    };
                    if let Some(b) = val {
                        candidate.insert(l, b);
                    } else {
                        disqualified.insert(l);
                    }
                }
                StatementKind::SetDiscriminant { place, .. } => {
                    disqualified.insert(place.local);
                }
                _ => {}
            }
        }
        match &bb_data.terminator.kind {
            TerminatorKind::Drop { place, .. } => {
                disqualified.insert(place.local);
            }
            TerminatorKind::InlineAsm { operands, .. } => {
                for op in operands {
                    match op {
                        InlineAsmOperand::Out { place: Some(p), .. }
                        | InlineAsmOperand::InOut {
                            out_place: Some(p), ..
                        } => {
                            disqualified.insert(p.local);
                        }
                        _ => {}
                    }
                }
            }
            TerminatorKind::Call {
                func, destination, ..
            } => {
                let l = destination.local;
                if !destination.projection.is_empty() {
                    disqualified.insert(l);
                    continue;
                }
                let count = write_count.entry(l).or_insert(0);
                *count += 1;
                if *count > 1 {
                    disqualified.insert(l);
                    continue;
                }
                let fn_ty = instance.instantiate_mir_and_normalize_erasing_regions(
                    tcx,
                    TypingEnv::fully_monomorphized(),
                    rustc_middle::ty::EarlyBinder::bind(tcx, func.ty(body, tcx)),
                );
                let mut val = None;
                if let TyKind::FnDef(def_id, generic_args) = fn_ty.kind() {
                    let erased_args = tcx.instantiate_bound_regions_with_erased(generic_args);
                    if let Ok(Some(inst)) = Instance::try_resolve(
                        tcx,
                        TypingEnv::fully_monomorphized(),
                        def_id,
                        erased_args,
                    ) {
                        match inst.def {
                            InstanceKind::Intrinsic(_) => {
                                match tcx.item_name(inst.def_id()).as_str() {
                                    "needs_drop" => {
                                        let ty = inst.args.type_at(0);
                                        val = Some(
                                            ty.needs_drop(tcx, TypingEnv::fully_monomorphized()),
                                        );
                                    }
                                    "ub_checks" => val = Some(tcx.sess.ub_checks()),
                                    "contract_checks" => val = Some(tcx.sess.contract_checks()),
                                    "is_val_statically_known" => val = Some(false),
                                    _ => {}
                                }
                            }
                            _ => {
                                if tcx.is_diagnostic_item(rustc_span::sym::needs_drop, def_id) {
                                    let ty = inst.args.type_at(0);
                                    val =
                                        Some(ty.needs_drop(tcx, TypingEnv::fully_monomorphized()));
                                }
                            }
                        }
                    }
                }
                if let Some(b) = val {
                    candidate.insert(l, b);
                } else {
                    disqualified.insert(l);
                }
            }
            TerminatorKind::Yield { resume_arg, .. } => {
                disqualified.insert(resume_arg.local);
            }
            _ => {}
        }
    }

    let mut out = BTreeMap::new();
    for (local, val) in candidate {
        if local.as_usize() <= body.arg_count || disqualified.contains(&local) {
            continue;
        }
        if write_count.get(&local) != Some(&1) {
            continue;
        }
        let decl_ty = instance.instantiate_mir_and_normalize_erasing_regions(
            tcx,
            TypingEnv::fully_monomorphized(),
            rustc_middle::ty::EarlyBinder::bind(tcx, body.local_decls[local].ty),
        );
        if decl_ty.is_bool() {
            out.insert(local, val);
        }
    }
    out
}

pub struct FnCtx<'a, 'tcx> {
    pub cx: &'a mut ModuleCtx<'tcx>,
    pub instance: Instance<'tcx>,
    pub body: &'tcx Body<'tcx>,
    pub sig: LoweredFnSig,
    pub func: SsaFunction,
    pub entry_bb: BlockId,
    pub cur_bb: BlockId,
    pub bb_map: BTreeMap<BasicBlock, BlockId>,
    pub locals: BTreeMap<Local, PlaceAddr<'tcx>>,
    pub const_bools: BTreeMap<Local, bool>,
    pub sret_ptr: Option<ValueId>,
    pub caller_loc_param: Option<ValueId>,
}

impl<'a, 'tcx> FnCtx<'a, 'tcx> {
    pub fn usize_ty(&self) -> TypeId {
        match self.cx.ptr_bits {
            32 => SsaTypeTable::I32,
            _ => SsaTypeTable::I64,
        }
    }

    pub fn layout_of(&self, ty: Ty<'tcx>) -> TyAndLayout<'tcx, Ty<'tcx>> {
        let subst_ty = self.instance.instantiate_mir_and_normalize_erasing_regions(
            self.cx.tcx,
            TypingEnv::fully_monomorphized(),
            rustc_middle::ty::EarlyBinder::bind(self.cx.tcx, ty),
        );
        self.cx
            .tcx
            .layout_of(TypingEnv::fully_monomorphized().as_query_input(subst_ty))
            .unwrap_or_else(|e| {
                self.cx.tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: layout_of failed for `{subst_ty}` in `{}`: {e:?}",
                    self.instance
                ))
            })
    }

    pub fn try_scalar_ssa_ty(&mut self, layout: TyAndLayout<'tcx, Ty<'tcx>>) -> Option<TypeId> {
        if layout.ty.is_bool() {
            return Some(SsaTypeTable::I1);
        }
        match layout.backend_repr {
            BackendRepr::Scalar(s) => {
                scalar_ssa_type(&mut self.cx.module, s, self.cx.ptr_bits).ok()
            }
            _ => None,
        }
    }

    pub fn emit(&mut self, result_ty: TypeId, inst: Inst) -> ValueId {
        let bb = self.cur_bb;
        self.emit_in(bb, result_ty, inst)
    }

    pub fn emit_void(&mut self, inst: Inst) {
        let bb = self.cur_bb;
        let _ = self.emit_in(bb, SsaTypeTable::VOID, inst);
    }

    pub fn emit_in(&mut self, block: BlockId, result_ty: TypeId, inst: Inst) -> ValueId {
        let index = self.func.blocks.get(block.0).expect("block").insts.len() as u32;
        let result = ValueId(self.func.values.alloc(ValueDef {
            ty: result_ty,
            kind: ValueKind::Inst { block, index },
        }));
        self.func
            .blocks
            .get_mut(block.0)
            .expect("block")
            .insts
            .push(InstNode {
                inst,
                result,
                result_ty,
                span: None,
                debug_loc: None,
            });
        result
    }

    pub fn terminate(&mut self, term: Term) {
        self.func.blocks.get_mut(self.cur_bb.0).expect("block").term = term;
    }

    pub fn terminate_trap(&mut self, code: TrapCode) {
        self.terminate(Term::Trap(code));
    }

    pub fn new_block(&mut self, name: &str) -> BlockId {
        BlockId(self.func.blocks.alloc(SsaBlock {
            name: name.to_owned(),
            insts: Vec::new(),
            term: Term::Unreachable,
        }))
    }

    pub fn const_int(&mut self, ty: TypeId, value: u128) -> ValueId {
        let bits = self.cx.module.types().int_bits(ty).unwrap_or(64);
        self.emit(
            ty,
            Inst::ConstInt {
                ty,
                value: mask_int(bits, value),
            },
        )
    }

    pub fn const_bool(&mut self, v: bool) -> ValueId {
        self.const_int(SsaTypeTable::I1, u128::from(v))
    }

    pub fn dangling_ptr(&mut self, align: u32) -> ValueId {
        let u_ty = self.usize_ty();
        let v = self.const_int(u_ty, align.max(1) as u128);
        self.emit(
            SsaTypeTable::PTR,
            Inst::IntToPtr {
                val: v,
                to: SsaTypeTable::PTR,
            },
        )
    }

    pub fn alloc_temp_bytes(&mut self, size: u64, align: u32) -> ValueId {
        let eff_align = is_valid_mem_align(u64::from(align));
        if size == 0 {
            return self.dangling_ptr(eff_align);
        }
        let arr_ty = slot_array_type(&mut self.cx.module, size);
        let entry = self.entry_bb;
        self.emit_in(
            entry,
            SsaTypeTable::PTR,
            Inst::Alloca {
                ty: arr_ty,
                align: eff_align,
                count: None,
            },
        )
    }

    pub fn temp_place(&mut self, layout: TyAndLayout<'tcx, Ty<'tcx>>) -> PlaceAddr<'tcx> {
        let align = is_valid_mem_align(layout.align.bytes());
        let ptr = self.alloc_temp_bytes(layout.size.bytes(), align);
        PlaceAddr {
            ptr,
            layout,
            align,
            meta: None,
        }
    }

    fn value_ty(&self, v: ValueId) -> TypeId {
        self.func.values.get(v.0).expect("value def").ty
    }

    pub fn coerce_to_i1(&mut self, v: ValueId) -> ValueId {
        let ty = self.value_ty(v);
        if ty == SsaTypeTable::I1 {
            return v;
        }
        let zero = self.const_int(ty, 0);
        self.emit(
            SsaTypeTable::I1,
            Inst::ICmp {
                pred: ICmpPred::Ne,
                lhs: v,
                rhs: zero,
            },
        )
    }

    pub fn coerce_int(&mut self, v: ValueId, to_bits: u16, signed: bool) -> ValueId {
        let from_ty = self.value_ty(v);
        let to_ty = int_type(&mut self.cx.module, to_bits);
        if from_ty == to_ty {
            return v;
        }
        let Some(from_bits) = self.cx.module.types().int_bits(from_ty) else {
            if from_ty == SsaTypeTable::PTR {
                return self.emit(to_ty, Inst::PtrToInt { val: v, to: to_ty });
            }
            return v;
        };
        if to_bits < from_bits {
            self.emit(to_ty, Inst::Trunc { val: v, to: to_ty })
        } else if signed {
            self.emit(to_ty, Inst::SExt { val: v, to: to_ty })
        } else {
            self.emit(to_ty, Inst::ZExt { val: v, to: to_ty })
        }
    }

    pub fn mul_usize(&mut self, count: ValueId, elem_size: u64) -> ValueId {
        let u_ty = self.usize_ty();
        let c = self.coerce_int(count, self.cx.ptr_bits, false);
        if elem_size == 1 {
            return c;
        }
        let sz = self.const_int(u_ty, elem_size as u128);
        self.emit(
            u_ty,
            Inst::BinOp {
                op: BinOp::Mul,
                lhs: c,
                rhs: sz,
            },
        )
    }

    pub fn mul_isize(&mut self, count: ValueId, elem_size: i64) -> ValueId {
        let u_ty = self.usize_ty();
        let c = self.coerce_int(count, self.cx.ptr_bits, true);
        if elem_size == 1 {
            return c;
        }
        let sz = self.const_int(u_ty, elem_size as u128);
        self.emit(
            u_ty,
            Inst::BinOp {
                op: BinOp::Mul,
                lhs: c,
                rhs: sz,
            },
        )
    }

    pub fn gep_bytes(&mut self, base: ValueId, offset: u64) -> ValueId {
        if offset == 0 {
            return base;
        }
        let off = self.const_int(self.usize_ty(), offset as u128);
        self.emit(
            SsaTypeTable::PTR,
            Inst::Gep {
                base,
                base_ty: SsaTypeTable::I8,
                indices: vec![GepIndex::Elem(off)],
            },
        )
    }

    pub fn load_raw(
        &mut self,
        ptr: ValueId,
        ty: TypeId,
        align: u32,
        volatile: bool,
        atomic: Option<utiny_ir::ssa::AtomicOrdering>,
    ) -> ValueId {
        let eff_align = is_valid_mem_align(u64::from(align));
        if ty == SsaTypeTable::I1 {
            let b = self.emit(
                SsaTypeTable::I8,
                Inst::Load {
                    ptr,
                    ty: SsaTypeTable::I8,
                    align: eff_align,
                    volatile,
                    atomic,
                },
            );
            return self.emit(
                SsaTypeTable::I1,
                Inst::Trunc {
                    val: b,
                    to: SsaTypeTable::I1,
                },
            );
        }
        self.emit(
            ty,
            Inst::Load {
                ptr,
                ty,
                align: eff_align,
                volatile,
                atomic,
            },
        )
    }

    pub fn store_raw(
        &mut self,
        ptr: ValueId,
        val: ValueId,
        ty: TypeId,
        align: u32,
        volatile: bool,
        atomic: Option<utiny_ir::ssa::AtomicOrdering>,
    ) {
        let eff_align = is_valid_mem_align(u64::from(align));
        let stored_val = if ty == SsaTypeTable::I1 {
            self.emit(
                SsaTypeTable::I8,
                Inst::ZExt {
                    val,
                    to: SsaTypeTable::I8,
                },
            )
        } else {
            val
        };
        self.emit_void(Inst::Store {
            ptr,
            val: stored_val,
            align: eff_align,
            volatile,
            atomic,
        });
    }

    pub fn load_scalar(&mut self, place: PlaceAddr<'tcx>, ty: TypeId) -> ValueId {
        let v = self.load_raw(place.ptr, ty, place.align, false, None);
        if self.value_ty(v) != ty {
            self.emit(ty, Inst::BitCast { val: v, to: ty })
        } else {
            v
        }
    }

    pub fn store_scalar(&mut self, dest: PlaceAddr<'tcx>, val: ValueId) {
        if dest.layout.size.bytes() == 0 {
            return;
        }
        let val_ty = self.value_ty(val);
        self.store_raw(dest.ptr, val, val_ty, dest.align, false, None);
    }

    pub fn store_pair(
        &mut self,
        dest: PlaceAddr<'tcx>,
        v1: ValueId,
        t1: TypeId,
        v2: ValueId,
        t2: TypeId,
    ) {
        if dest.layout.size.bytes() == 0 {
            return;
        }
        let off2 = pair_second_offset(dest.layout);
        self.store_raw(dest.ptr, v1, t1, dest.align, false, None);
        let p2 = self.gep_bytes(dest.ptr, off2);
        self.store_raw(p2, v2, t2, 1, false, None);
    }

    pub fn load_fat_ptr(&mut self, place: PlaceAddr<'tcx>) -> (ValueId, ValueId) {
        let BackendRepr::ScalarPair { a, b, .. } = place.layout.backend_repr else {
            self.cx.tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: expected fat pointer ScalarPair, got `{}`",
                place.layout.ty
            ));
        };
        let t1 = scalar_ssa_type(&mut self.cx.module, a, self.cx.ptr_bits).unwrap();
        let t2 = scalar_ssa_type(&mut self.cx.module, b, self.cx.ptr_bits).unwrap();
        let off2 = pair_second_offset(place.layout);
        let v1 = self.load_raw(place.ptr, t1, place.align, false, None);
        let p2 = self.gep_bytes(place.ptr, off2);
        let v2 = self.load_raw(p2, t2, 1, false, None);
        (v1, v2)
    }

    pub fn copy_place(&mut self, dest: PlaceAddr<'tcx>, src: PlaceAddr<'tcx>) {
        let size = dest.layout.size.bytes();
        if size == 0 {
            return;
        }
        if let Some(ty) = self.try_scalar_ssa_ty(dest.layout) {
            if src.layout.size.bytes() == size {
                let v = self.load_scalar(src, ty);
                self.store_scalar(dest, v);
                return;
            }
        }
        let len = self.const_int(self.usize_ty(), size as u128);
        self.emit_void(Inst::Memcpy {
            dst: dest.ptr,
            src: src.ptr,
            len,
            volatile: false,
            allow_overlap: true,
        });
    }

    pub fn const_str_slice(&mut self, text: &str) -> (ValueId, ValueId) {
        let bytes = text.as_bytes();
        let seq = self.cx.alloc_seq;
        self.cx.alloc_seq += 1;
        let name = format!("__utiny_str_{seq}");
        let ty = slot_array_type(&mut self.cx.module, bytes.len() as u64);
        let gid = utiny_ir::ssa::GlobalId(self.cx.module.globals_mut().alloc(
            utiny_ir::ssa::GlobalData {
                name: name.clone(),
                ty,
                linkage: utiny_ir::ssa::Linkage::Internal,
                is_const: true,
                align: 1,
                section: None,
                init: utiny_ir::ssa::GlobalInit::Bytes(bytes.to_vec()),
                span: None,
            },
        ));
        self.cx.global_ids.insert(name, gid);
        let ptr = self.emit(
            SsaTypeTable::PTR,
            Inst::ConstAddr {
                sym: SymbolRef::Global(gid),
            },
        );
        let len = self.const_int(self.usize_ty(), bytes.len() as u128);
        (ptr, len)
    }

    pub fn caller_location(&mut self) -> ValueId {
        self.caller_location_at(self.body.span)
    }

    pub fn caller_location_at(&mut self, span: Span) -> ValueId {
        if let Some(p) = self.caller_loc_param {
            return p;
        }
        let cv = self.cx.tcx.span_as_caller_location(span);
        let layout = self.layout_of(self.cx.tcx.caller_location_ty());
        let tmp = self.temp_place(layout);
        self.write_const_value(tmp, cv, layout);
        self.load_scalar(tmp, SsaTypeTable::PTR)
    }

    fn setup_locals_and_params(&mut self) {
        let mut p_idx = 0usize;
        if self.sig.has_sret {
            self.sret_ptr = Some(self.func.params[p_idx].value);
            p_idx += 1;
        }
        // Allocate every MIR local in the entry block so slots dominate all uses.
        for (idx, decl) in self.body.local_decls.iter().enumerate() {
            let local = Local::from_usize(idx);
            let layout = self.layout_of(decl.ty);
            let place = self.temp_place(layout);
            self.locals.insert(local, place);
        }
        let arg_plans = self.sig.arg_plans.clone();
        let mut plan_idx = 0usize;
        for arg_i in 0..self.body.arg_count {
            let local = Local::from_usize(arg_i + 1);
            let place = self.locals[&local];
            if Some(local) == self.body.spread_arg {
                let TyKind::Tuple(tupled_tys) = place.layout.ty.kind() else {
                    self.cx.tcx.dcx().fatal(format!(
                        "rustc_codegen_utiny: spread_arg is not a tuple (`{}`)",
                        place.layout.ty
                    ));
                };
                for (fi, fty) in tupled_tys.iter().enumerate() {
                    if plan_idx >= arg_plans.len() {
                        break;
                    }
                    let off = place.layout.fields.offset(fi).bytes();
                    let fl = self.layout_of(fty);
                    let f_place = PlaceAddr {
                        ptr: self.gep_bytes(place.ptr, off),
                        layout: fl,
                        align: is_valid_mem_align(fl.align.bytes()).min(place.align),
                        meta: None,
                    };
                    let plan = &arg_plans[plan_idx];
                    plan_idx += 1;
                    self.receive_abi_arg(None, plan, f_place, &mut p_idx);
                }
            } else if plan_idx < arg_plans.len() {
                let plan = &arg_plans[plan_idx];
                plan_idx += 1;
                self.receive_abi_arg(Some(local), plan, place, &mut p_idx);
            }
        }
        if self.instance.def.requires_caller_location(self.cx.tcx) && p_idx < self.func.params.len()
        {
            self.caller_loc_param = Some(self.func.params[p_idx].value);
        }
    }

    fn receive_abi_arg(
        &mut self,
        local_opt: Option<Local>,
        plan: &AbiArgPlan,
        place: PlaceAddr<'tcx>,
        p_idx: &mut usize,
    ) {
        match plan {
            AbiArgPlan::Ignore => {}
            AbiArgPlan::Direct(_) => {
                let pv = self.func.params[*p_idx].value;
                *p_idx += 1;
                self.store_scalar(place, pv);
            }
            AbiArgPlan::Pair(t1, t2) => {
                let v1 = self.func.params[*p_idx].value;
                let v2 = self.func.params[*p_idx + 1].value;
                *p_idx += 2;
                self.store_pair(place, v1, *t1, v2, *t2);
            }
            AbiArgPlan::Cast {
                fields,
                pad_i32_count,
            } => {
                *p_idx += *pad_i32_count;
                let mut off = 0u64;
                let total = place.layout.size.bytes();
                for &fty in fields {
                    let pv = self.func.params[*p_idx].value;
                    *p_idx += 1;
                    let fbytes = self.ssa_type_bytes(fty);
                    let chunk_ptr = self.gep_bytes(place.ptr, off);
                    if off + fbytes <= total {
                        self.store_raw(chunk_ptr, pv, fty, 1, false, None);
                    } else {
                        let tmp = self.alloc_temp_bytes(fbytes, 8);
                        self.store_raw(tmp, pv, fty, 1, false, None);
                        let rem = total.saturating_sub(off);
                        if rem > 0 {
                            let len = self.const_int(self.usize_ty(), rem as u128);
                            self.emit_void(Inst::Memcpy {
                                dst: chunk_ptr,
                                src: tmp,
                                len,
                                volatile: false,
                                allow_overlap: false,
                            });
                        }
                    }
                    off += fbytes;
                }
            }
            AbiArgPlan::IndirectPtr { meta_ty, .. } => {
                let ptr_val = self.func.params[*p_idx].value;
                *p_idx += 1;
                let meta = meta_ty.map(|_| {
                    let m = self.func.params[*p_idx].value;
                    *p_idx += 1;
                    m
                });
                if let Some(local) = local_opt {
                    self.locals.insert(
                        local,
                        PlaceAddr {
                            ptr: ptr_val,
                            layout: place.layout,
                            align: place.align,
                            meta,
                        },
                    );
                } else if place.layout.size.bytes() > 0 {
                    let len = self.const_int(self.usize_ty(), place.layout.size.bytes() as u128);
                    self.emit_void(Inst::Memcpy {
                        dst: place.ptr,
                        src: ptr_val,
                        len,
                        volatile: false,
                        allow_overlap: false,
                    });
                }
            }
            AbiArgPlan::IndirectByVal { size, align, .. } => {
                let agg_param = self.func.params[*p_idx].value;
                *p_idx += 1;
                let agg_ty = self.value_ty(agg_param);
                let tmp = self.emit_in(
                    self.entry_bb,
                    SsaTypeTable::PTR,
                    Inst::Alloca {
                        ty: agg_ty,
                        align: is_valid_mem_align(u64::from(*align)),
                        count: None,
                    },
                );
                self.emit_void(Inst::Store {
                    ptr: tmp,
                    val: agg_param,
                    align: is_valid_mem_align(u64::from(*align)),
                    volatile: false,
                    atomic: None,
                });
                if *size > 0 {
                    let len = self.const_int(self.usize_ty(), *size as u128);
                    self.emit_void(Inst::Memcpy {
                        dst: place.ptr,
                        src: tmp,
                        len,
                        volatile: false,
                        allow_overlap: false,
                    });
                }
            }
        }
    }

    fn ssa_type_bytes(&self, ty: TypeId) -> u64 {
        let target = crate::types::target_spec_from_sess(self.cx.tcx.sess);
        self.cx.module.types().size_of(&target, ty).unwrap_or(8)
    }

    pub fn operand_layout(&self, op: &Operand<'tcx>) -> TyAndLayout<'tcx, Ty<'tcx>> {
        let ty = op.ty(self.body, self.cx.tcx);
        self.layout_of(ty)
    }

    fn lower_statement(&mut self, stmt: &StatementKind<'tcx>) {
        match stmt {
            StatementKind::Assign(boxed) => {
                let (place, rvalue) = &**boxed;
                let dest = self.lower_place(place);
                self.lower_rvalue(dest, rvalue);
            }
            StatementKind::SetDiscriminant {
                place,
                variant_index,
            } => {
                let dest = self.lower_place(place);
                self.write_discriminant(dest, *variant_index);
            }
            StatementKind::Intrinsic(boxed) => match &**boxed {
                rustc_middle::mir::NonDivergingIntrinsic::Assume(_) => {}
                rustc_middle::mir::NonDivergingIntrinsic::CopyNonOverlapping(cno) => {
                    let src = self.eval_operand_scalar(&cno.src);
                    let dst = self.eval_operand_scalar(&cno.dst);
                    let count = self.eval_operand_scalar(&cno.count);
                    let ptr_ty = self.operand_layout(&cno.src).ty;
                    let elem_ty = ptr_ty.builtin_deref(true).unwrap_or(self.cx.tcx.types.u8);
                    let elem_size = self.layout_of(elem_ty).size.bytes();
                    if elem_size > 0 {
                        let bytes = self.mul_usize(count, elem_size);
                        self.emit_void(Inst::Memcpy {
                            dst,
                            src,
                            len: bytes,
                            volatile: false,
                            allow_overlap: false,
                        });
                    }
                }
            },
            _ => {}
        }
    }
}

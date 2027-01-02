//! MIR terminator, return, assert/panic, and ABI/indirect call lowering.

use std::collections::BTreeSet;

use rustc_ast::{InlineAsmOptions, InlineAsmTemplatePiece};
use rustc_attr_ir::LangItem;
use rustc_middle::mir::interpret::Scalar as InterpScalar;
use rustc_middle::mir::{
    AssertKind, ConstValue, InlineAsmMacro, InlineAsmOperand, Local, Operand, TerminatorKind,
};
use rustc_middle::ty::{Instance, InstanceKind, ShimKind, TyKind, TypingEnv};
use rustc_span::Span;
use rustc_target::asm::{
    InlineAsmReg, InlineAsmRegClass, InlineAsmRegOrRegClass, X86InlineAsmReg, X86InlineAsmRegClass,
};
use utiny_ir::ssa::{
    AsmDialect, FuncId, ICmpPred, InlineAsmPayload, Inst, SsaType, SsaTypeTable, Term, TrapCode,
    TypeId, ValueId,
};

use crate::intrinsics::lower_intrinsic;
use crate::types::{
    AbiArgPlan, LoweredFnSig, fn_type, int_type, is_valid_mem_align, lower_fn_abi, mask_int,
    pair_second_offset, struct_type,
};

use super::{FnCtx, PlaceAddr};

impl<'a, 'tcx> FnCtx<'a, 'tcx> {
    pub(super) fn lower_terminator(&mut self, term: &TerminatorKind<'tcx>, span: Span) {
        match term {
            TerminatorKind::Goto { target, .. } => {
                let bid = self.bb_map[target];
                self.terminate(Term::Br(bid));
            }
            TerminatorKind::SwitchInt { discr, targets, .. } => {
                let known_val = match discr {
                    Operand::RuntimeChecks(rc) => Some(u128::from(rc.value(self.cx.tcx.sess))),
                    Operand::Copy(p) | Operand::Move(p) if p.projection.is_empty() => {
                        self.const_bools.get(&p.local).map(|&b| u128::from(b))
                    }
                    Operand::Constant(c) => {
                        let layout = self.operand_layout(discr);
                        match self.eval_mir_const(c.const_, layout) {
                            ConstValue::Scalar(InterpScalar::Int(si)) => {
                                Some(si.to_bits(si.size()))
                            }
                            _ => None,
                        }
                    }
                    _ => None,
                };
                if let Some(kv) = known_val {
                    let target_bb = targets.target_for_value(kv);
                    let bid = self.bb_map[&target_bb];
                    self.terminate(Term::Br(bid));
                    return;
                }
                let val = self.eval_operand_scalar(discr);
                let ty = self.value_ty(val);
                let bits = self.cx.module.types().int_bits(ty).unwrap_or(64);
                let otherwise = self.bb_map[&targets.otherwise()];
                let mut cases = Vec::new();
                let mut seen = BTreeSet::new();
                for (cval, target) in targets.iter() {
                    let masked = mask_int(bits, cval);
                    if seen.insert(masked) {
                        cases.push((masked, self.bb_map[&target]));
                    }
                }
                if cases.is_empty() {
                    self.terminate(Term::Br(otherwise));
                } else if cases.len() == 1 {
                    let (cv, tbb) = cases[0];
                    let rhs = self.const_int(ty, cv);
                    let cond = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Eq,
                            lhs: val,
                            rhs,
                        },
                    );
                    self.terminate(Term::CondBr {
                        cond,
                        then_bb: tbb,
                        else_bb: otherwise,
                    });
                } else {
                    self.terminate(Term::Switch {
                        scrutinee: val,
                        default_bb: otherwise,
                        cases,
                    });
                }
            }
            TerminatorKind::Return => {
                self.emit_return();
            }
            TerminatorKind::Unreachable | TerminatorKind::UnwindResume => {
                self.terminate(Term::Unreachable);
            }
            TerminatorKind::UnwindTerminate(_) => {
                self.terminate_trap(TrapCode::ExplicitTrap);
            }
            TerminatorKind::Assert {
                cond,
                expected,
                msg,
                target,
                ..
            } => {
                let cv = self.eval_operand_scalar(cond);
                let c_i1 = self.coerce_to_i1(cv);
                let pass_bb = self.bb_map[target];
                let fail_bb = self.new_block("assert_fail");
                if *expected {
                    self.terminate(Term::CondBr {
                        cond: c_i1,
                        then_bb: pass_bb,
                        else_bb: fail_bb,
                    });
                } else {
                    self.terminate(Term::CondBr {
                        cond: c_i1,
                        then_bb: fail_bb,
                        else_bb: pass_bb,
                    });
                }
                self.cur_bb = fail_bb;
                self.emit_assert_panic(msg, span);
            }
            TerminatorKind::Drop { place, target, .. } => {
                let p = self.lower_place(place);
                let cont_bb = self.bb_map[target];
                if matches!(p.layout.ty.kind(), TyKind::Dynamic(..)) {
                    let vtable_ptr = p.meta.unwrap_or_else(|| {
                        self.cx.tcx.dcx().fatal(format!(
                            "rustc_codegen_utiny: dropping dyn trait `{}` without vtable metadata in `{}`",
                            p.layout.ty, self.instance
                        ))
                    });
                    let drop_fn = self.load_raw(
                        vtable_ptr,
                        SsaTypeTable::PTR,
                        self.cx.ptr_bytes as u32,
                        false,
                        None,
                    );
                    let null_fn = self.emit(SsaTypeTable::PTR, Inst::ConstNull);
                    let non_null = self.emit(
                        SsaTypeTable::I1,
                        Inst::ICmp {
                            pred: ICmpPred::Ne,
                            lhs: drop_fn,
                            rhs: null_fn,
                        },
                    );
                    let call_bb = self.new_block("dyn_drop_call");
                    self.terminate(Term::CondBr {
                        cond: non_null,
                        then_bb: call_bb,
                        else_bb: cont_bb,
                    });
                    self.cur_bb = call_bb;
                    let sig_ty = fn_type(
                        &mut self.cx.module,
                        vec![SsaTypeTable::PTR],
                        SsaTypeTable::VOID,
                        false,
                    );
                    self.emit_void(Inst::CallIndirect {
                        callee: drop_fn,
                        sig: sig_ty,
                        args: vec![p.ptr],
                    });
                } else if p
                    .layout
                    .ty
                    .needs_drop(self.cx.tcx, TypingEnv::fully_monomorphized())
                {
                    let drop_inst = Instance::resolve_drop_glue(self.cx.tcx, p.layout.ty);
                    if !matches!(
                        drop_inst.def,
                        InstanceKind::Shim(ShimKind::DropGlue(_, None))
                    ) {
                        let fid = self.cx.get_or_declare_instance(drop_inst);
                        let mut args = vec![p.ptr];
                        if p.layout.is_unsized() {
                            if let Some(meta) = p.meta {
                                args.push(meta);
                            }
                        }
                        self.emit_void(Inst::Call { callee: fid, args });
                    }
                }
                self.terminate(Term::Br(cont_bb));
            }
            TerminatorKind::FalseEdge { real_target, .. }
            | TerminatorKind::FalseUnwind { real_target, .. } => {
                let bid = self.bb_map[real_target];
                self.terminate(Term::Br(bid));
            }
            TerminatorKind::Call {
                func,
                args,
                destination,
                target,
                ..
            } => {
                let dest_place = self.lower_place(destination);
                let raw_args: Vec<Operand<'tcx>> = args.iter().map(|s| s.node.clone()).collect();
                let returns = self.lower_call(func, &raw_args, dest_place);
                if returns {
                    if let Some(t) = target {
                        let bid = self.bb_map[t];
                        self.terminate(Term::Br(bid));
                    } else {
                        self.terminate(Term::Unreachable);
                    }
                }
            }
            TerminatorKind::TailCall { func, args, .. } => {
                let ret_place = self.locals[&Local::ZERO];
                let raw_args: Vec<Operand<'tcx>> = args.iter().map(|s| s.node.clone()).collect();
                if self.lower_call(func, &raw_args, ret_place) {
                    self.emit_return();
                }
            }
            TerminatorKind::InlineAsm {
                asm_macro,
                template,
                operands,
                options,
                targets,
                ..
            } => {
                self.lower_inline_asm(*asm_macro, template, operands, *options, targets);
            }
            TerminatorKind::CoroutineDrop | TerminatorKind::Yield { .. } => {
                self.cx.tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: coroutine terminator is not supported in `{}`",
                    self.instance
                ));
            }
        }
    }

    fn emit_return(&mut self) {
        let ret_place = self.locals[&Local::ZERO];
        let plan = self.sig.ret_plan.clone();
        match plan {
            AbiArgPlan::Ignore => self.terminate(Term::Ret(None)),
            AbiArgPlan::Direct(ty) => {
                let v = self.load_scalar(ret_place, ty);
                self.terminate(Term::Ret(Some(v)));
            }
            AbiArgPlan::Pair(t1, t2) => {
                let st_ty = struct_type(&mut self.cx.module, vec![t1, t2], false);
                let off2 = pair_second_offset(ret_place.layout);
                let v1 = self.load_raw(ret_place.ptr, t1, ret_place.align, false, None);
                let p2 = self.gep_bytes(ret_place.ptr, off2);
                let v2 = self.load_raw(p2, t2, 1, false, None);
                let zero_agg = self.emit_zero_struct(st_ty);
                let s1 = self.emit(
                    st_ty,
                    Inst::InsertValue {
                        agg: zero_agg,
                        agg_ty: st_ty,
                        val: v1,
                        indices: vec![0],
                    },
                );
                let s2 = self.emit(
                    st_ty,
                    Inst::InsertValue {
                        agg: s1,
                        agg_ty: st_ty,
                        val: v2,
                        indices: vec![1],
                    },
                );
                self.terminate(Term::Ret(Some(s2)));
            }
            AbiArgPlan::Cast { fields, .. } => {
                if fields.len() == 1 {
                    let fty = fields[0];
                    let fbytes = self.ssa_type_bytes(fty);
                    let total = ret_place.layout.size.bytes();
                    let val = if total >= fbytes {
                        self.load_raw(ret_place.ptr, fty, 1, false, None)
                    } else {
                        let tmp = self.alloc_temp_bytes(fbytes, 8);
                        let zero_b = self.const_int(SsaTypeTable::I8, 0);
                        let zero_l = self.const_int(self.usize_ty(), fbytes as u128);
                        self.emit_void(Inst::Memset {
                            dst: tmp,
                            val: zero_b,
                            len: zero_l,
                            volatile: false,
                        });
                        if total > 0 {
                            let len = self.const_int(self.usize_ty(), total as u128);
                            self.emit_void(Inst::Memcpy {
                                dst: tmp,
                                src: ret_place.ptr,
                                len,
                                volatile: false,
                                allow_overlap: false,
                            });
                        }
                        self.load_raw(tmp, fty, 1, false, None)
                    };
                    self.terminate(Term::Ret(Some(val)));
                } else {
                    let st_ty = struct_type(&mut self.cx.module, fields.clone(), false);
                    let mut agg = self.emit_zero_struct(st_ty);
                    let mut off = 0u64;
                    for (i, fty) in fields.into_iter().enumerate() {
                        let p = self.gep_bytes(ret_place.ptr, off);
                        let fbytes = self.ssa_type_bytes(fty);
                        let fv = self.load_raw(p, fty, 1, false, None);
                        agg = self.emit(
                            st_ty,
                            Inst::InsertValue {
                                agg,
                                agg_ty: st_ty,
                                val: fv,
                                indices: vec![i as u32],
                            },
                        );
                        off += fbytes;
                    }
                    self.terminate(Term::Ret(Some(agg)));
                }
            }
            AbiArgPlan::IndirectPtr { .. } => {
                if let Some(sret) = self.sret_ptr {
                    let sz = ret_place.layout.size.bytes();
                    if sz > 0 && sret != ret_place.ptr {
                        let len = self.const_int(self.usize_ty(), sz as u128);
                        self.emit_void(Inst::Memcpy {
                            dst: sret,
                            src: ret_place.ptr,
                            len,
                            volatile: false,
                            allow_overlap: true,
                        });
                    }
                }
                self.terminate(Term::Ret(None));
            }
            AbiArgPlan::IndirectByVal { .. } => unreachable!(),
        }
    }

    fn emit_zero_struct(&mut self, st_ty: TypeId) -> ValueId {
        let size = self.ssa_type_bytes(st_ty).max(1);
        let tmp = self.alloc_temp_bytes(size, 8);
        let len = self.const_int(self.usize_ty(), size as u128);
        let z = self.const_int(SsaTypeTable::I8, 0);
        self.emit_void(Inst::Memset {
            dst: tmp,
            val: z,
            len,
            volatile: false,
        });
        self.emit(
            st_ty,
            Inst::Load {
                ptr: tmp,
                ty: st_ty,
                align: 1,
                volatile: false,
                atomic: None,
            },
        )
    }

    fn emit_assert_panic(&mut self, msg: &AssertKind<Operand<'tcx>>, span: Span) {
        let tcx = self.cx.tcx;
        let (lang_item, extra_ops): (LangItem, Vec<&Operand<'tcx>>) = match msg {
            AssertKind::BoundsCheck { len, index } => {
                (LangItem::PanicBoundsCheck, vec![index, len])
            }
            AssertKind::MisalignedPointerDereference { required, found } => (
                LangItem::PanicMisalignedPointerDereference,
                vec![required, found],
            ),
            AssertKind::NullPointerDereference => (LangItem::PanicNullPointerDereference, vec![]),
            AssertKind::NullReferenceConstructed => {
                (LangItem::PanicNullReferenceConstructed, vec![])
            }
            AssertKind::InvalidEnumConstruction(source) => {
                (LangItem::PanicInvalidEnumConstruction, vec![source])
            }
            _ => (msg.panic_function(), vec![]),
        };
        let Some(def_id) = tcx.lang_items().get(lang_item) else {
            self.terminate_trap(TrapCode::ExplicitTrap);
            return;
        };
        let Ok(Some(inst)) = Instance::try_resolve(
            tcx,
            TypingEnv::fully_monomorphized(),
            def_id,
            rustc_middle::ty::GenericArgs::empty(),
        ) else {
            self.terminate_trap(TrapCode::ExplicitTrap);
            return;
        };
        let Ok(fn_abi) = tcx.fn_abi_of_instance(
            TypingEnv::fully_monomorphized()
                .as_query_input((inst, rustc_middle::ty::List::empty())),
        ) else {
            self.terminate_trap(TrapCode::ExplicitTrap);
            return;
        };
        let allow_simd = self.cx.is_internal_simd_fn(inst);
        let sig = lower_fn_abi(tcx, &mut self.cx.module, fn_abi, allow_simd).unwrap_or_else(|e| {
            tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: unsupported panic lang item ABI `{inst}`: {e}"
            ))
        });
        let mut arg_places: Vec<PlaceAddr<'tcx>> = extra_ops
            .into_iter()
            .map(|op| self.eval_operand_to_place(op))
            .collect();
        if inst.def.requires_caller_location(tcx) && arg_places.len() + 1 == sig.arg_plans.len() {
            let loc_ptr = self.caller_location_at(span);
            let loc_layout = self.layout_of(tcx.caller_location_ty());
            let loc_place = self.temp_place(loc_layout);
            self.store_scalar(loc_place, loc_ptr);
            arg_places.push(loc_place);
        }
        let never_dest = self.temp_place(self.layout_of(tcx.types.never));
        let fid = self.cx.get_or_declare_instance(inst);
        self.emit_abi_call(Some(fid), None, &sig, &arg_places, never_dest);
        self.terminate(Term::Unreachable);
    }

    pub fn call_fn_value_with_tuple(
        &mut self,
        fn_place: PlaceAddr<'tcx>,
        tup: PlaceAddr<'tcx>,
        dest: PlaceAddr<'tcx>,
    ) {
        let tcx = self.cx.tcx;
        let TyKind::FnDef(def_id, args) = fn_place.layout.ty.kind() else {
            tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: const_eval_select non-FnDef `{}`",
                fn_place.layout.ty
            ));
        };
        let inst = Instance::expect_resolve(
            tcx,
            TypingEnv::fully_monomorphized(),
            def_id,
            tcx.instantiate_bound_regions_with_erased(args),
            self.body.span,
        );
        let TyKind::Tuple(elems) = tup.layout.ty.kind() else {
            tcx.dcx()
                .fatal("rustc_codegen_utiny: const_eval_select expected tuple arg");
        };
        let mut arg_places = Vec::new();
        for (i, elem_ty) in elems.iter().enumerate() {
            let off = tup.layout.fields.offset(i).bytes();
            let el = self.layout_of(elem_ty);
            arg_places.push(PlaceAddr {
                ptr: self.gep_bytes(tup.ptr, off),
                layout: el,
                align: is_valid_mem_align(el.align.bytes()),
                meta: None,
            });
        }
        let fn_abi = tcx
            .fn_abi_of_instance(
                TypingEnv::fully_monomorphized()
                    .as_query_input((inst, rustc_middle::ty::List::empty())),
            )
            .unwrap_or_else(|e| {
                tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: const_eval_select fn_abi failed for `{inst}`: {e:?}"
                ))
            });
        let allow_simd = self.cx.is_internal_simd_fn(inst);
        let sig = lower_fn_abi(tcx, &mut self.cx.module, fn_abi, allow_simd).unwrap_or_else(|e| {
            tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: const_eval_select unsupported call ABI for `{inst}`: {e}"
            ))
        });
        let fid = self.cx.get_or_declare_instance(inst);
        self.emit_abi_call(Some(fid), None, &sig, &arg_places, dest);
    }

    fn lower_call(
        &mut self,
        func: &Operand<'tcx>,
        args: &[Operand<'tcx>],
        dest: PlaceAddr<'tcx>,
    ) -> bool {
        let tcx = self.cx.tcx;
        let fn_ty = func.ty(self.body, tcx);
        let fn_ty = self.instance.instantiate_mir_and_normalize_erasing_regions(
            tcx,
            TypingEnv::fully_monomorphized(),
            rustc_middle::ty::EarlyBinder::bind(tcx, fn_ty),
        );

        let mut direct_inst = None;
        let mut vtable_slot = None;
        if let TyKind::FnDef(def_id, generic_args) = fn_ty.kind() {
            let inst = Instance::expect_resolve(
                tcx,
                TypingEnv::fully_monomorphized(),
                def_id,
                tcx.instantiate_bound_regions_with_erased(generic_args),
                self.body.span,
            );
            match inst.def {
                InstanceKind::Intrinsic(_) => {
                    let name = tcx.item_name(inst.def_id());
                    return lower_intrinsic(self, inst, name.as_str(), inst.args, args, dest);
                }
                InstanceKind::Virtual(_, idx) => {
                    vtable_slot = Some((inst, idx));
                }
                InstanceKind::Shim(ShimKind::DropGlue(_, None)) => {
                    return true;
                }
                InstanceKind::Shim(ShimKind::DropGlue(_, Some(dty)))
                    if !dty.needs_drop(tcx, TypingEnv::fully_monomorphized()) =>
                {
                    return true;
                }
                _ => {
                    if args.len() == 1
                        && dest.layout.ty.is_simd()
                        && tcx.item_name(inst.def_id()).as_str() == "splat"
                        && matches!(tcx.crate_name(inst.def_id().krate).as_str(), "core" | "std")
                        && self.operand_layout(&args[0]).ty
                            == dest.layout.ty.simd_size_and_type(tcx).1
                    {
                        return lower_intrinsic(self, inst, "simd_splat", inst.args, args, dest);
                    }
                    if tcx.is_foreign_item(inst.def_id()) {
                        let sig = tcx
                            .fn_sig(inst.def_id())
                            .instantiate_identity()
                            .skip_binder();
                        if sig.abi() == rustc_abi::ExternAbi::LlvmIntrinsic {
                            let attrs = tcx.codegen_fn_attrs(inst.def_id());
                            let name = attrs
                                .symbol_name
                                .map(|s| s.as_str().to_owned())
                                .unwrap_or_else(|| {
                                    tcx.item_name(inst.def_id()).as_str().to_owned()
                                });
                            return crate::intrinsics::lower_llvm_intrinsic(
                                self, inst, &name, args, dest,
                            );
                        }
                    }
                    direct_inst = Some(inst);
                }
            }
        }

        let (is_rust_call, c_variadic, sig_inputs_len) = match fn_ty.kind() {
            TyKind::FnPtr(sig_tys, hdr) => {
                let sig = tcx.instantiate_bound_regions_with_erased(sig_tys);
                (
                    hdr.abi() == rustc_abi::ExternAbi::RustCall,
                    hdr.c_variadic(),
                    sig.inputs().len(),
                )
            }
            TyKind::FnDef(def_id, _) => {
                let sig = tcx.fn_sig(def_id).instantiate_identity().skip_binder();
                (
                    sig.abi() == rustc_abi::ExternAbi::RustCall,
                    sig.c_variadic(),
                    sig.inputs().len(),
                )
            }
            _ => (false, false, args.len()),
        };

        let extra_args_ty = if c_variadic && args.len() > sig_inputs_len {
            let extras: Vec<_> = args[sig_inputs_len..]
                .iter()
                .map(|a| self.operand_layout(a).ty)
                .collect();
            tcx.mk_type_list(&extras)
        } else {
            rustc_middle::ty::List::empty()
        };

        let fn_abi = if let Some(inst) = direct_inst {
            tcx.fn_abi_of_instance(
                TypingEnv::fully_monomorphized().as_query_input((inst, extra_args_ty)),
            )
        } else if let Some((inst, _)) = vtable_slot {
            tcx.fn_abi_of_instance(
                TypingEnv::fully_monomorphized().as_query_input((inst, extra_args_ty)),
            )
        } else if let TyKind::FnPtr(sig_tys, hdr) = fn_ty.kind() {
            tcx.fn_abi_of_fn_ptr(
                TypingEnv::fully_monomorphized().as_query_input((sig_tys.with(hdr), extra_args_ty)),
            )
        } else {
            tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: unsupported callee type `{fn_ty}` in `{}`",
                self.instance
            ));
        }
        .unwrap_or_else(|e| {
            tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: fn_abi failed for `{fn_ty}`: {e:?}"
            ))
        });

        let allow_simd = direct_inst.is_some_and(|inst| self.cx.is_internal_simd_fn(inst));
        let sig = lower_fn_abi(tcx, &mut self.cx.module, fn_abi, allow_simd).unwrap_or_else(|e| {
            tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: unsupported call ABI for `{fn_ty}`: {e}"
            ))
        });

        let is_indirect = direct_inst.is_none();
        let target = crate::types::target_spec_from_sess(tcx.sess);
        for (arg_idx, plan) in sig.arg_plans.iter().enumerate() {
            if !is_indirect && !(c_variadic && arg_idx >= sig_inputs_len) {
                continue;
            }
            if let AbiArgPlan::IndirectByVal { agg_ty, align, .. } = plan {
                let natural_align = self
                    .cx
                    .module
                    .types()
                    .align_of(&target, *agg_ty)
                    .unwrap_or(1);
                if u64::from(*align) > natural_align {
                    tcx.dcx().fatal(format!(
                        "rustc_codegen_utiny: over-aligned byval argument (align {align}) is unsupported in indirect or variadic calls"
                    ));
                }
            }
        }

        let mut arg_places: Vec<PlaceAddr<'tcx>> = Vec::with_capacity(sig.arg_plans.len());
        if is_rust_call {
            if let Some((tup_op, first)) = args.split_last() {
                for a in first {
                    arg_places.push(self.eval_operand_to_place(a));
                }
                let tup = self.eval_operand_to_place(tup_op);
                if let TyKind::Tuple(elems) = tup.layout.ty.kind() {
                    for (fi, fty) in elems.iter().enumerate() {
                        let off = tup.layout.fields.offset(fi).bytes();
                        let fl = self.layout_of(fty);
                        arg_places.push(PlaceAddr {
                            ptr: self.gep_bytes(tup.ptr, off),
                            layout: fl,
                            align: is_valid_mem_align(fl.align.bytes()).min(tup.align),
                            meta: None,
                        });
                    }
                } else {
                    arg_places.push(tup);
                }
            }
        } else {
            for a in args {
                arg_places.push(self.eval_operand_to_place(a));
            }
        }

        let callee_needs_loc = direct_inst
            .or(vtable_slot.map(|(i, _)| i))
            .is_some_and(|i| i.def.requires_caller_location(tcx));
        if callee_needs_loc && arg_places.len() + 1 == sig.arg_plans.len() {
            let loc_ptr = self.caller_location();
            let loc_layout = self.layout_of(tcx.caller_location_ty());
            let loc_place = self.temp_place(loc_layout);
            self.store_scalar(loc_place, loc_ptr);
            arg_places.push(loc_place);
        }

        if let Some(inst) = direct_inst {
            let fid = self.cx.get_or_declare_instance(inst);
            self.emit_abi_call(Some(fid), None, &sig, &arg_places, dest);
        } else if let Some((_, slot_idx)) = vtable_slot {
            let (self_data, vtable_ptr) = self.load_fat_ptr(arg_places[0]);
            let fn_ptr_slot = self.gep_bytes(vtable_ptr, (slot_idx as u64) * self.cx.ptr_bytes);
            let callee_ptr = self.load_raw(
                fn_ptr_slot,
                SsaTypeTable::PTR,
                self.cx.ptr_bytes as u32,
                false,
                None,
            );
            let mut virt_args = arg_places;
            let self_data_slot = self.alloc_temp_bytes(self.cx.ptr_bytes, self.cx.ptr_bytes as u32);
            self.store_raw(
                self_data_slot,
                self_data,
                SsaTypeTable::PTR,
                self.cx.ptr_bytes as u32,
                false,
                None,
            );
            virt_args[0] = PlaceAddr {
                ptr: self_data_slot,
                layout: self.layout_of(tcx.types.unit),
                align: self.cx.ptr_bytes as u32,
                meta: None,
            };
            let mut virt_sig = sig;
            let was_pair = matches!(virt_sig.arg_plans[0], AbiArgPlan::Pair(..));
            virt_sig.arg_plans[0] = AbiArgPlan::Direct(SsaTypeTable::PTR);
            let sret_off = usize::from(virt_sig.has_sret);
            if let Some(first) = virt_sig.param_tys.get_mut(sret_off) {
                *first = SsaTypeTable::PTR;
            }
            if was_pair && virt_sig.param_tys.len() > sret_off + 1 {
                virt_sig.param_tys.remove(sret_off + 1);
            }
            self.emit_abi_call_with_virtual_self(
                callee_ptr, &virt_sig, self_data, &virt_args, dest,
            );
        } else {
            let callee_ptr = self.eval_operand_scalar(func);
            self.emit_abi_call(None, Some(callee_ptr), &sig, &arg_places, dest);
        }
        true
    }

    fn emit_abi_call_with_virtual_self(
        &mut self,
        callee_ptr: ValueId,
        sig: &LoweredFnSig,
        self_data: ValueId,
        arg_places: &[PlaceAddr<'tcx>],
        dest: PlaceAddr<'tcx>,
    ) {
        let mut call_args = Vec::new();
        if sig.has_sret {
            call_args.push(dest.ptr);
        }
        call_args.push(self_data);
        for (i, plan) in sig.arg_plans.iter().enumerate().skip(1) {
            self.push_abi_call_arg(plan, arg_places[i], &mut call_args);
        }
        self.finish_call_emit(None, Some(callee_ptr), sig, call_args, dest);
    }

    fn emit_abi_call(
        &mut self,
        callee_fid: Option<FuncId>,
        callee_ptr: Option<ValueId>,
        sig: &LoweredFnSig,
        arg_places: &[PlaceAddr<'tcx>],
        dest: PlaceAddr<'tcx>,
    ) {
        let mut call_args = Vec::new();
        if sig.has_sret {
            call_args.push(dest.ptr);
        }
        if arg_places.len() != sig.arg_plans.len() {
            self.cx.tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: arg count mismatch in `{}` callee={} plans={} args={}",
                self.instance,
                callee_fid
                    .and_then(|f| self.cx.module.functions().get(f.0))
                    .map(|f| f.name.as_str())
                    .unwrap_or("<indirect>"),
                sig.arg_plans.len(),
                arg_places.len()
            ));
        }
        for (i, plan) in sig.arg_plans.iter().enumerate() {
            self.push_abi_call_arg(plan, arg_places[i], &mut call_args);
        }
        self.finish_call_emit(callee_fid, callee_ptr, sig, call_args, dest);
    }

    fn push_abi_call_arg(
        &mut self,
        plan: &AbiArgPlan,
        place: PlaceAddr<'tcx>,
        out: &mut Vec<ValueId>,
    ) {
        match plan {
            AbiArgPlan::Ignore => {}
            AbiArgPlan::Direct(ty) => {
                let v = self.load_scalar(place, *ty);
                out.push(v);
            }
            AbiArgPlan::Pair(t1, t2) => {
                let off2 = pair_second_offset(place.layout);
                let v1 = self.load_raw(place.ptr, *t1, place.align, false, None);
                let p2 = self.gep_bytes(place.ptr, off2);
                let v2 = self.load_raw(p2, *t2, 1, false, None);
                out.push(v1);
                out.push(v2);
            }
            AbiArgPlan::Cast {
                fields,
                pad_i32_count,
            } => {
                for _ in 0..*pad_i32_count {
                    out.push(self.const_int(SsaTypeTable::I32, 0));
                }
                let mut off = 0u64;
                let total = place.layout.size.bytes();
                for &fty in fields {
                    let fbytes = self.ssa_type_bytes(fty);
                    let chunk_ptr = self.gep_bytes(place.ptr, off);
                    let v = if off + fbytes <= total {
                        self.load_raw(chunk_ptr, fty, 1, false, None)
                    } else {
                        let tmp = self.alloc_temp_bytes(fbytes, 8);
                        let zval = self.const_int(SsaTypeTable::I8, 0);
                        let zlen = self.const_int(self.usize_ty(), fbytes as u128);
                        self.emit_void(Inst::Memset {
                            dst: tmp,
                            val: zval,
                            len: zlen,
                            volatile: false,
                        });
                        let rem = total.saturating_sub(off);
                        if rem > 0 {
                            let len = self.const_int(self.usize_ty(), rem as u128);
                            self.emit_void(Inst::Memcpy {
                                dst: tmp,
                                src: chunk_ptr,
                                len,
                                volatile: false,
                                allow_overlap: false,
                            });
                        }
                        self.load_raw(tmp, fty, 1, false, None)
                    };
                    out.push(v);
                    off += fbytes;
                }
            }
            AbiArgPlan::IndirectPtr { has_meta, .. } => {
                let copy = self.temp_place(place.layout);
                self.copy_place(copy, place);
                out.push(copy.ptr);
                if *has_meta {
                    if let Some(m) = place.meta {
                        out.push(m);
                    }
                }
            }
            AbiArgPlan::IndirectByVal {
                agg_ty,
                size,
                align,
            } => {
                let tmp = self.emit_in(
                    self.entry_bb,
                    SsaTypeTable::PTR,
                    Inst::Alloca {
                        ty: *agg_ty,
                        align: is_valid_mem_align(u64::from(*align)),
                        count: None,
                    },
                );
                if *size > 0 {
                    let len = self.const_int(self.usize_ty(), *size as u128);
                    self.emit_void(Inst::Memcpy {
                        dst: tmp,
                        src: place.ptr,
                        len,
                        volatile: false,
                        allow_overlap: false,
                    });
                }
                let val = self.emit(
                    *agg_ty,
                    Inst::Load {
                        ptr: tmp,
                        ty: *agg_ty,
                        align: is_valid_mem_align(u64::from(*align)),
                        volatile: false,
                        atomic: None,
                    },
                );
                out.push(val);
            }
        }
    }

    fn finish_call_emit(
        &mut self,
        callee_fid: Option<FuncId>,
        callee_ptr: Option<ValueId>,
        sig: &LoweredFnSig,
        call_args: Vec<ValueId>,
        dest: PlaceAddr<'tcx>,
    ) {
        let ret_ty = sig.ret_ty;
        let res = if let Some(fid) = callee_fid {
            self.emit(
                ret_ty,
                Inst::Call {
                    callee: fid,
                    args: call_args,
                },
            )
        } else {
            let fn_sig_ty = fn_type(
                &mut self.cx.module,
                sig.param_tys.clone(),
                ret_ty,
                sig.variadic,
            );
            self.emit(
                ret_ty,
                Inst::CallIndirect {
                    callee: callee_ptr.expect("callee ptr"),
                    sig: fn_sig_ty,
                    args: call_args,
                },
            )
        };
        match &sig.ret_plan {
            AbiArgPlan::Ignore
            | AbiArgPlan::IndirectPtr { .. }
            | AbiArgPlan::IndirectByVal { .. } => {}
            AbiArgPlan::Direct(_) => self.store_scalar(dest, res),
            AbiArgPlan::Pair(t1, t2) => {
                let v1 = self.emit(
                    *t1,
                    Inst::ExtractValue {
                        agg: res,
                        agg_ty: ret_ty,
                        indices: vec![0],
                    },
                );
                let v2 = self.emit(
                    *t2,
                    Inst::ExtractValue {
                        agg: res,
                        agg_ty: ret_ty,
                        indices: vec![1],
                    },
                );
                self.store_pair(dest, v1, *t1, v2, *t2);
            }
            AbiArgPlan::Cast { fields, .. } => {
                if fields.len() == 1 {
                    let fty = fields[0];
                    let fbytes = self.ssa_type_bytes(fty);
                    let total = dest.layout.size.bytes();
                    if total >= fbytes {
                        self.store_raw(dest.ptr, res, fty, 1, false, None);
                    } else if total > 0 {
                        let tmp = self.alloc_temp_bytes(fbytes, 8);
                        self.store_raw(tmp, res, fty, 1, false, None);
                        let len = self.const_int(self.usize_ty(), total as u128);
                        self.emit_void(Inst::Memcpy {
                            dst: dest.ptr,
                            src: tmp,
                            len,
                            volatile: false,
                            allow_overlap: false,
                        });
                    }
                } else {
                    let mut off = 0u64;
                    let total = dest.layout.size.bytes();
                    for (i, &fty) in fields.iter().enumerate() {
                        let fv = self.emit(
                            fty,
                            Inst::ExtractValue {
                                agg: res,
                                agg_ty: ret_ty,
                                indices: vec![i as u32],
                            },
                        );
                        let fbytes = self.ssa_type_bytes(fty);
                        let p = self.gep_bytes(dest.ptr, off);
                        if off + fbytes <= total {
                            self.store_raw(p, fv, fty, 1, false, None);
                        } else {
                            let rem = total.saturating_sub(off);
                            if rem > 0 {
                                let tmp = self.alloc_temp_bytes(fbytes, 8);
                                self.store_raw(tmp, fv, fty, 1, false, None);
                                let len = self.const_int(self.usize_ty(), rem as u128);
                                self.emit_void(Inst::Memcpy {
                                    dst: p,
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
            }
        }
    }

    fn lower_inline_asm(
        &mut self,
        asm_macro: InlineAsmMacro,
        template: &[InlineAsmTemplatePiece],
        operands: &[InlineAsmOperand<'tcx>],
        options: InlineAsmOptions,
        targets: &[rustc_middle::mir::BasicBlock],
    ) {
        if !matches!(asm_macro, InlineAsmMacro::Asm) {
            self.cx.tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: unsupported inline asm macro `{asm_macro:?}` in `{}`",
                self.instance
            ));
        }
        if options.contains(InlineAsmOptions::RAW) {
            self.cx.tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: InlineAsmOptions::RAW is not supported in `{}`",
                self.instance
            ));
        }
        if options.contains(InlineAsmOptions::MAY_UNWIND) {
            self.cx.tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: InlineAsmOptions::MAY_UNWIND is not supported in `{}`",
                self.instance
            ));
        }
        let is_noreturn = options.contains(InlineAsmOptions::NORETURN);
        if !is_noreturn && targets.len() != 1 {
            self.cx.tcx.dcx().fatal(format!(
                "rustc_codegen_utiny: InlineAsm with {} targets is not supported in `{}`",
                targets.len(),
                self.instance
            ));
        }

        let tcx = self.cx.tcx;
        let instance = self.instance;
        let reg_constraint = |reg: &InlineAsmRegOrRegClass| -> &'static str {
            match reg {
                InlineAsmRegOrRegClass::RegClass(InlineAsmRegClass::X86(
                    X86InlineAsmRegClass::reg,
                )) => "r",
                InlineAsmRegOrRegClass::RegClass(InlineAsmRegClass::X86(
                    X86InlineAsmRegClass::reg_abcd,
                )) => "Q",
                InlineAsmRegOrRegClass::RegClass(InlineAsmRegClass::X86(
                    X86InlineAsmRegClass::reg_byte,
                )) => "q",
                InlineAsmRegOrRegClass::RegClass(InlineAsmRegClass::X86(
                    X86InlineAsmRegClass::xmm_reg,
                )) => "x",
                InlineAsmRegOrRegClass::Reg(InlineAsmReg::X86(r)) => match r {
                    X86InlineAsmReg::ax => "{ax}",
                    X86InlineAsmReg::bx => "{bx}",
                    X86InlineAsmReg::cx => "{cx}",
                    X86InlineAsmReg::dx => "{dx}",
                    X86InlineAsmReg::si => "{si}",
                    X86InlineAsmReg::di => "{di}",
                    X86InlineAsmReg::r8 => "{r8}",
                    X86InlineAsmReg::r9 => "{r9}",
                    X86InlineAsmReg::r10 => "{r10}",
                    X86InlineAsmReg::r11 => "{r11}",
                    X86InlineAsmReg::r12 => "{r12}",
                    X86InlineAsmReg::r13 => "{r13}",
                    X86InlineAsmReg::r14 => "{r14}",
                    X86InlineAsmReg::r15 => "{r15}",
                    X86InlineAsmReg::al => "{al}",
                    X86InlineAsmReg::ah => "{ah}",
                    X86InlineAsmReg::bl => "{bl}",
                    X86InlineAsmReg::bh => "{bh}",
                    X86InlineAsmReg::cl => "{cl}",
                    X86InlineAsmReg::ch => "{ch}",
                    X86InlineAsmReg::dl => "{dl}",
                    X86InlineAsmReg::dh => "{dh}",
                    X86InlineAsmReg::sil => "{sil}",
                    X86InlineAsmReg::dil => "{dil}",
                    X86InlineAsmReg::r8b => "{r8b}",
                    X86InlineAsmReg::r9b => "{r9b}",
                    X86InlineAsmReg::r10b => "{r10b}",
                    X86InlineAsmReg::r11b => "{r11b}",
                    X86InlineAsmReg::r12b => "{r12b}",
                    X86InlineAsmReg::r13b => "{r13b}",
                    X86InlineAsmReg::r14b => "{r14b}",
                    X86InlineAsmReg::r15b => "{r15b}",
                    other => tcx.dcx().fatal(format!(
                        "rustc_codegen_utiny: unsupported InlineAsm x86 register `{other:?}` in `{instance}`",
                    )),
                },
                other => tcx.dcx().fatal(format!(
                    "rustc_codegen_utiny: unsupported InlineAsm register `{other:?}` in `{instance}`",
                )),
            }
        };
        let is_xmm_reg = |reg: &InlineAsmRegOrRegClass| -> bool {
            matches!(
                reg,
                InlineAsmRegOrRegClass::RegClass(InlineAsmRegClass::X86(
                    X86InlineAsmRegClass::xmm_reg
                ))
            )
        };

        let mut out_constraints: Vec<String> = Vec::new();
        let mut out_slots: Vec<(Option<PlaceAddr<'tcx>>, TypeId)> = Vec::new();
        let mut in_constraints: Vec<String> = Vec::new();
        let mut in_args: Vec<ValueId> = Vec::new();
        let mut in_arg_types: Vec<TypeId> = Vec::new();
        // (is_output, sub_index) per MIR operand
        let mut op_locs: Vec<(bool, usize)> = Vec::with_capacity(operands.len());

        for op in operands {
            match op {
                InlineAsmOperand::In { reg, value } => {
                    let c = reg_constraint(reg);
                    let (val, ty) =
                        if is_xmm_reg(reg) && self.operand_layout(value).size.bits() == 128 {
                            let p = self.eval_operand_to_place(value);
                            let i128_ty = int_type(&mut self.cx.module, 128);
                            let align = is_valid_mem_align(p.layout.align.bytes());
                            let loaded = self.load_raw(p.ptr, i128_ty, align, false, None);
                            (loaded, i128_ty)
                        } else {
                            let v = self.eval_operand_scalar(value);
                            let t = self.value_ty(v);
                            (v, t)
                        };
                    let sub = in_constraints.len();
                    in_constraints.push(c.to_owned());
                    in_args.push(val);
                    in_arg_types.push(ty);
                    op_locs.push((false, sub));
                }
                InlineAsmOperand::Out { reg, late, place } => {
                    let c = reg_constraint(reg);
                    let (dst_opt, ty) = if let Some(p) = place {
                        let dst = self.lower_place(p);
                        let bits = dst.layout.size.bits();
                        let ty = match bits {
                            8 => SsaTypeTable::I8,
                            16 => SsaTypeTable::I16,
                            32 => SsaTypeTable::I32,
                            64 => SsaTypeTable::I64,
                            128 if is_xmm_reg(reg) => int_type(&mut self.cx.module, 128),
                            _ => self.cx.tcx.dcx().fatal(format!(
                                "rustc_codegen_utiny: unsupported InlineAsm Out size {bits}b in `{}`",
                                self.instance
                            )),
                        };
                        (Some(dst), ty)
                    } else {
                        let ty = if is_xmm_reg(reg) {
                            int_type(&mut self.cx.module, 128)
                        } else if matches!(
                            reg,
                            InlineAsmRegOrRegClass::RegClass(InlineAsmRegClass::X86(
                                X86InlineAsmRegClass::reg_byte
                            )) | InlineAsmRegOrRegClass::Reg(InlineAsmReg::X86(
                                X86InlineAsmReg::al
                                    | X86InlineAsmReg::ah
                                    | X86InlineAsmReg::bl
                                    | X86InlineAsmReg::bh
                                    | X86InlineAsmReg::cl
                                    | X86InlineAsmReg::ch
                                    | X86InlineAsmReg::dl
                                    | X86InlineAsmReg::dh
                                    | X86InlineAsmReg::sil
                                    | X86InlineAsmReg::dil
                                    | X86InlineAsmReg::r8b
                                    | X86InlineAsmReg::r9b
                                    | X86InlineAsmReg::r10b
                                    | X86InlineAsmReg::r11b
                                    | X86InlineAsmReg::r12b
                                    | X86InlineAsmReg::r13b
                                    | X86InlineAsmReg::r14b
                                    | X86InlineAsmReg::r15b
                            ))
                        ) {
                            SsaTypeTable::I8
                        } else if self.cx.ptr_bits == 32 {
                            SsaTypeTable::I32
                        } else {
                            SsaTypeTable::I64
                        };
                        (None, ty)
                    };
                    let sub = out_constraints.len();
                    out_constraints.push(format!("{}{c}", if *late { "=" } else { "=&" }));
                    out_slots.push((dst_opt, ty));
                    op_locs.push((true, sub));
                }
                InlineAsmOperand::InOut {
                    reg,
                    late,
                    in_value,
                    out_place,
                } => {
                    let c = reg_constraint(reg);
                    let is_xmm = is_xmm_reg(reg);
                    let (val, ty) = if is_xmm && self.operand_layout(in_value).size.bits() == 128 {
                        let p = self.eval_operand_to_place(in_value);
                        let i128_ty = int_type(&mut self.cx.module, 128);
                        let align = is_valid_mem_align(p.layout.align.bytes());
                        let loaded = self.load_raw(p.ptr, i128_ty, align, false, None);
                        (loaded, i128_ty)
                    } else {
                        let v = self.eval_operand_scalar(in_value);
                        let t = self.value_ty(v);
                        (v, t)
                    };
                    let in_bits = match self.cx.module.types().get(ty) {
                        Some(SsaType::Int { bits })
                            if matches!(bits, 8 | 16 | 32 | 64) || (is_xmm && *bits == 128) =>
                        {
                            *bits
                        }
                        Some(SsaType::Ptr) => self.cx.ptr_bits,
                        other => self.cx.tcx.dcx().fatal(format!(
                            "rustc_codegen_utiny: unsupported InlineAsm InOut input type `{other:?}` in `{}`",
                            self.instance
                        )),
                    };
                    let dst = out_place.as_ref().map(|p| {
                        let d = self.lower_place(p);
                        let out_bits = d.layout.size.bits();
                        if out_bits != u64::from(in_bits) {
                            self.cx.tcx.dcx().fatal(format!(
                                "rustc_codegen_utiny: mismatched InlineAsm InOut widths ({in_bits}b in vs {out_bits}b out) in `{}`",
                                self.instance
                            ));
                        }
                        d
                    });
                    let out_sub = out_constraints.len();
                    out_constraints.push(format!("{}{c}", if *late { "=" } else { "=&" }));
                    in_constraints.push(out_sub.to_string());
                    in_args.push(val);
                    in_arg_types.push(ty);
                    out_slots.push((dst, ty));
                    op_locs.push((true, out_sub));
                }
                other => {
                    self.cx.tcx.dcx().fatal(format!(
                        "rustc_codegen_utiny: unsupported InlineAsm operand `{other:?}` in `{}`",
                        self.instance
                    ));
                }
            }
        }

        let num_outs = out_constraints.len();
        let mut llvm_template = String::new();
        for piece in template {
            match piece {
                InlineAsmTemplatePiece::String(s) => {
                    llvm_template.push_str(&s.replace('$', "$$"));
                }
                InlineAsmTemplatePiece::Placeholder {
                    operand_idx,
                    modifier,
                    ..
                } => {
                    let &(is_out, sub) = op_locs.get(*operand_idx).unwrap_or_else(|| {
                        self.cx.tcx.dcx().fatal(format!(
                            "rustc_codegen_utiny: InlineAsm template index {operand_idx} out of bounds in `{}`",
                            self.instance
                        ))
                    });
                    let llvm_idx = if is_out { sub } else { num_outs + sub };
                    if let Some(m) = modifier {
                        let mapped = match m {
                            'e' => 'k',
                            'r' => 'q',
                            'x' => 'w',
                            'l' => 'b',
                            'h' => 'h',
                            other => self.cx.tcx.dcx().fatal(format!(
                                "rustc_codegen_utiny: unsupported InlineAsm template modifier `:{other}` in `{}`",
                                self.instance
                            )),
                        };
                        llvm_template.push_str(&format!("${{{llvm_idx}:{mapped}}}"));
                    } else {
                        llvm_template.push_str(&format!("${llvm_idx}"));
                    }
                }
            }
        }

        let mut all_constraints = out_constraints;
        all_constraints.extend(in_constraints);
        if !options.contains(InlineAsmOptions::NOMEM) {
            all_constraints.push("~{memory}".to_owned());
        }
        if !options.contains(InlineAsmOptions::PRESERVES_FLAGS) {
            all_constraints.push("~{dirflag}".to_owned());
            all_constraints.push("~{fpsr}".to_owned());
            all_constraints.push("~{flags}".to_owned());
        }
        let arg_elem_types = vec![None; in_args.len()];
        let dialect = if options.contains(InlineAsmOptions::ATT_SYNTAX) {
            AsmDialect::Att
        } else {
            AsmDialect::Intel
        };
        let payload = InlineAsmPayload {
            template: llvm_template,
            constraints: all_constraints.join(","),
            args: in_args,
            arg_types: in_arg_types,
            arg_elem_types,
            side_effects: !options.contains(InlineAsmOptions::PURE),
            align_stack: !options.contains(InlineAsmOptions::NOSTACK),
            dialect,
        };

        if out_slots.len() > 1 {
            let out_tys: Vec<TypeId> = out_slots.iter().map(|(_, ty)| *ty).collect();
            let agg_ty = struct_type(&mut self.cx.module, out_tys, false);
            let res = self.emit(agg_ty, Inst::InlineAsm(payload));
            for (idx, (dst_opt, out_ty)) in out_slots.into_iter().enumerate() {
                if let Some(dst) = dst_opt {
                    let elem = self.emit(
                        out_ty,
                        Inst::ExtractValue {
                            agg: res,
                            agg_ty,
                            indices: vec![idx as u32],
                        },
                    );
                    let align = is_valid_mem_align(dst.layout.align.bytes());
                    self.store_raw(dst.ptr, elem, out_ty, align, false, None);
                }
            }
        } else if let Some((dst_opt, out_ty)) = out_slots.pop() {
            let res = self.emit(out_ty, Inst::InlineAsm(payload));
            if let Some(dst) = dst_opt {
                let align = is_valid_mem_align(dst.layout.align.bytes());
                self.store_raw(dst.ptr, res, out_ty, align, false, None);
            }
        } else {
            self.emit_void(Inst::InlineAsm(payload));
        }

        if is_noreturn {
            self.terminate(Term::Unreachable);
        } else {
            let bid = self.bb_map[&targets[0]];
            self.terminate(Term::Br(bid));
        }
    }
}

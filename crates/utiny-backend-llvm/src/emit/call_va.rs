//! LLVM 18 variadic (`va_start`/`va_end`/`va_copy`/`va_arg`), call-site ABI marshaling, and inline-asm formatting.

use std::fmt::Write as _;

use utiny_abi::{AbiClass, ArgPassMode, CcId, ScalarAbiKind, classify_aggregate};
use utiny_base::diagnostic::DiagnosticResult;
use utiny_ir::ssa::arena::{TypeId, ValueId};
use utiny_ir::ssa::inst::{AsmDialect, CallingConv, InlineAsmPayload, InstNode, VaOp};
use utiny_ir::ssa::module::SsaFunction;
use utiny_ir::ssa::types::{FloatKind, SsaType, SsaTypeTable};

use crate::emit::ModuleEmitter;
use crate::emit::abi::{
    FnAbiSig, ParamAbi, RetAbi, consume_sysv64_scalar, direct_chunks, flatten_ssa_layout,
};
use crate::emit::fmt::{
    asm_constraint_allows_imm, cc_prefix, escape_llvm_str, is_aggregate, push_u128,
};
use crate::emit::inst::{DbgSuffix, ValRepr, write_dbg, write_val};
use crate::spi::backend_codegen_error;

impl<'a> ModuleEmitter<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_va_ctl(
        &mut self,
        out: &mut String,
        vals: &[Option<ValRepr>],
        op: &VaOp,
        ap: ValueId,
        src: Option<ValueId>,
        dbg: DbgSuffix,
    ) -> DiagnosticResult<()> {
        let ap_v = self.val_str(vals, ap);
        let src = &src;
        match op {
            VaOp::Start => {
                self.intrinsics
                    .insert("declare void @llvm.va_start(ptr)".to_owned());
                let _ = writeln!(out, "  call void @llvm.va_start(ptr {ap_v}){dbg}");
            }
            VaOp::End => {
                self.intrinsics
                    .insert("declare void @llvm.va_end(ptr)".to_owned());
                let _ = writeln!(out, "  call void @llvm.va_end(ptr {ap_v}){dbg}");
            }
            VaOp::Copy => {
                let Some(src_id) = src else {
                    return Err(backend_codegen_error(
                        "E-NATIVE-UNSUPPORTED-INST",
                        "VaCtl::Copy missing source va_list pointer",
                        "ensure the module passed verify_ssa",
                    ));
                };
                let src_v = self.val_str(vals, *src_id);
                self.intrinsics
                    .insert("declare void @llvm.va_copy(ptr, ptr)".to_owned());
                let _ = writeln!(
                    out,
                    "  call void @llvm.va_copy(ptr {ap_v}, ptr {src_v}){dbg}"
                );
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_va_arg(
        &mut self,
        out: &mut String,
        allocas: &mut String,
        node: &InstNode,
        vals: &[Option<ValRepr>],
        ap: ValueId,
        ty: TypeId,
        dbg: DbgSuffix,
    ) -> DiagnosticResult<()> {
        let ap = &ap;
        let ty = &ty;
        let res = self.val_str(vals, node.result);
        let ap_v = self.val_str(vals, *ap);
        let arg_ty = self.ty_str(*ty).to_owned();
        let sysv_x64 = self.target.cc_id == CcId::Sysv64;
        let aapcs64_linux = self.target.cc_id == CcId::Aapcs64 && self.target.is_linux();
        if !is_aggregate(&self.data.types, *ty) {
            if aapcs64_linux {
                let vp = self.next_tmp();
                let load_al = match self.data.types.get(*ty) {
                    Some(SsaType::Float(_)) => {
                        self.va_arg_aapcs64_fp_helper = true;
                        let _ = writeln!(
                            out,
                            "  {vp} = call ptr @__utiny_va_arg_aapcs64_fp(ptr {ap_v}, i64 8){dbg}"
                        );
                        1
                    }
                    Some(SsaType::Int { bits: 128 }) => {
                        self.va_arg_aapcs64_gp_helper = true;
                        let _ = writeln!(
                            out,
                            "  {vp} = call ptr @__utiny_va_arg_aapcs64_gp(ptr {ap_v}, i64 16, i64 16){dbg}"
                        );
                        8
                    }
                    _ => {
                        self.va_arg_aapcs64_gp_helper = true;
                        let _ = writeln!(
                            out,
                            "  {vp} = call ptr @__utiny_va_arg_aapcs64_gp(ptr {ap_v}, i64 8, i64 8){dbg}"
                        );
                        1
                    }
                };
                let _ = writeln!(
                    out,
                    "  {res} = load {arg_ty}, ptr {vp}, align {load_al}{dbg}"
                );
            } else if sysv_x64 {
                match self.data.types.get(*ty) {
                    Some(SsaType::Float(FloatKind::F80)) => {
                        let ovf_p = self.next_tmp();
                        let ovf = self.next_tmp();
                        let ovf_i = self.next_tmp();
                        let ovf_a = self.next_tmp();
                        let ovf_m = self.next_tmp();
                        let aligned = self.next_tmp();
                        let next_ovf = self.next_tmp();
                        let _ =
                            writeln!(out, "  {ovf_p} = getelementptr i8, ptr {ap_v}, i64 8{dbg}");
                        let _ = writeln!(out, "  {ovf} = load ptr, ptr {ovf_p}, align 8{dbg}");
                        let _ = writeln!(out, "  {ovf_i} = ptrtoint ptr {ovf} to i64{dbg}");
                        let _ = writeln!(out, "  {ovf_a} = add i64 {ovf_i}, 15{dbg}");
                        let _ = writeln!(out, "  {ovf_m} = and i64 {ovf_a}, -16{dbg}");
                        let _ = writeln!(out, "  {aligned} = inttoptr i64 {ovf_m} to ptr{dbg}");
                        let _ = writeln!(
                            out,
                            "  {next_ovf} = getelementptr i8, ptr {aligned}, i64 16{dbg}"
                        );
                        let _ = writeln!(out, "  store ptr {next_ovf}, ptr {ovf_p}, align 8{dbg}");
                        let _ =
                            writeln!(out, "  {res} = load {arg_ty}, ptr {aligned}, align 16{dbg}");
                    }
                    Some(SsaType::Float(_)) => {
                        self.va_arg_fp_helper = true;
                        let vp = self.next_tmp();
                        let _ = writeln!(
                            out,
                            "  {vp} = call ptr @__utiny_va_arg_x86_64_fp(ptr {ap_v}, i64 8, i64 8){dbg}"
                        );
                        let _ = writeln!(out, "  {res} = load {arg_ty}, ptr {vp}, align 1{dbg}");
                    }
                    Some(SsaType::Int { bits: 128 }) => {
                        self.intrinsics.insert(
                                    "declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly, ptr noalias readonly, i64, i1 immarg)"
                                        .to_owned(),
                                );
                        self.va_arg_agg16_helper = true;
                        let slot = self.next_tmp();
                        let _ = writeln!(allocas, "  {slot} = alloca {arg_ty}, align 16");
                        let _ = writeln!(
                            out,
                            "  call void @__utiny_va_arg_x86_64_agg16(ptr {ap_v}, ptr {slot}, i64 16, i64 16){dbg}"
                        );
                        let _ = writeln!(out, "  {res} = load {arg_ty}, ptr {slot}, align 16{dbg}");
                    }
                    _ => {
                        self.va_arg_gp_helper = true;
                        let vp = self.next_tmp();
                        let _ = writeln!(
                            out,
                            "  {vp} = call ptr @__utiny_va_arg_x86_64_gp(ptr {ap_v}, i64 8, i64 8){dbg}"
                        );
                        let _ = writeln!(out, "  {res} = load {arg_ty}, ptr {vp}, align 1{dbg}");
                    }
                }
            } else {
                let _ = writeln!(out, "  {res} = va_arg ptr {ap_v}, {arg_ty}{dbg}");
            }
        } else {
            let sz = self.data.types.size_of(&self.target, *ty).unwrap_or(0);
            let al = self.effective_type_align(*ty);
            if sz == 0 {
                let slot = self.next_tmp();
                let _ = writeln!(allocas, "  {slot} = alloca {arg_ty}, align {al}");
                let _ = writeln!(
                    out,
                    "  store {arg_ty} zeroinitializer, ptr {slot}, align {al}{dbg}"
                );
                let _ = writeln!(out, "  {res} = load {arg_ty}, ptr {slot}, align {al}{dbg}");
            } else if aapcs64_linux {
                let layout_opt =
                    flatten_ssa_layout(&self.data.types, &self.data.abi_layouts, &self.target, *ty);
                let mode = layout_opt
                    .as_ref()
                    .and_then(|layout| classify_aggregate(&self.target, layout).ok())
                    .map(|plan| plan.mode)
                    .unwrap_or(ArgPassMode::Indirect);
                match mode {
                    ArgPassMode::Hfa { elem, count } => {
                        self.intrinsics.insert(
                                    "declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly, ptr noalias readonly, i64, i1 immarg)"
                                        .to_owned(),
                                );
                        self.va_arg_aapcs64_hfa_helper = true;
                        let elem_sz = if elem == ScalarAbiKind::Float(32) {
                            4
                        } else {
                            8
                        };
                        let slot = self.next_tmp();
                        let _ = writeln!(allocas, "  {slot} = alloca {arg_ty}, align {al}");
                        let _ = writeln!(
                            out,
                            "  call void @__utiny_va_arg_aapcs64_hfa(ptr {ap_v}, ptr {slot}, i64 {elem_sz}, i64 {count}){dbg}"
                        );
                        let _ =
                            writeln!(out, "  {res} = load {arg_ty}, ptr {slot}, align {al}{dbg}");
                    }
                    ArgPassMode::Direct(_) => {
                        self.intrinsics.insert(
                                    "declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly, ptr noalias readonly, i64, i1 immarg)"
                                        .to_owned(),
                                );
                        self.va_arg_aapcs64_gp_helper = true;
                        let unadj_al = if layout_opt.as_ref().is_some_and(|l| {
                            l.fields
                                .iter()
                                .any(|f| matches!(f.kind, ScalarAbiKind::Int(128)))
                        }) {
                            16
                        } else {
                            8
                        };
                        let vp = self.next_tmp();
                        let slot = self.next_tmp();
                        let _ = writeln!(allocas, "  {slot} = alloca {arg_ty}, align {al}");
                        let _ = writeln!(
                            out,
                            "  {vp} = call ptr @__utiny_va_arg_aapcs64_gp(ptr {ap_v}, i64 {sz}, i64 {unadj_al}){dbg}"
                        );
                        let _ = writeln!(
                            out,
                            "  call void @llvm.memcpy.p0.p0.i64(ptr align 1 {slot}, ptr align 1 {vp}, i64 {sz}, i1 false){dbg}"
                        );
                        let _ =
                            writeln!(out, "  {res} = load {arg_ty}, ptr {slot}, align {al}{dbg}");
                    }
                    _ => {
                        self.va_arg_aapcs64_gp_helper = true;
                        let vp = self.next_tmp();
                        let ind = self.next_tmp();
                        let _ = writeln!(
                            out,
                            "  {vp} = call ptr @__utiny_va_arg_aapcs64_gp(ptr {ap_v}, i64 8, i64 8){dbg}"
                        );
                        let _ = writeln!(out, "  {ind} = load ptr, ptr {vp}, align 8{dbg}");
                        let _ =
                            writeln!(out, "  {res} = load {arg_ty}, ptr {ind}, align {al}{dbg}");
                    }
                }
            } else if sysv_x64 {
                let eff_al = al.max(8);
                let layout_opt =
                    flatten_ssa_layout(&self.data.types, &self.data.abi_layouts, &self.target, *ty);
                let mode = layout_opt
                    .as_ref()
                    .and_then(|layout| classify_aggregate(&self.target, layout).ok())
                    .map(|plan| plan.mode)
                    .unwrap_or(ArgPassMode::Indirect);
                match mode {
                    ArgPassMode::Direct(classes)
                        if classes == [AbiClass::Integer] || classes == [AbiClass::Float] =>
                    {
                        self.intrinsics.insert(
                                    "declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly, ptr noalias readonly, i64, i1 immarg)"
                                        .to_owned(),
                                );
                        let dst_off = layout_opt
                            .as_ref()
                            .and_then(|layout| {
                                direct_chunks(CcId::Sysv64, sz, &classes, &layout.fields, false)
                                    .1
                                    .first()
                                    .map(|(off, _)| *off)
                            })
                            .unwrap_or(0);
                        let is_fp = classes[0] == AbiClass::Float;
                        let slot = self.next_tmp();
                        let _ = writeln!(allocas, "  {slot} = alloca {arg_ty}, align {al}");
                        if dst_off > 0 {
                            let helper = if is_fp {
                                self.va_arg_fp_off_helper = true;
                                "@__utiny_va_arg_x86_64_fp_off"
                            } else {
                                self.va_arg_gp_off_helper = true;
                                "@__utiny_va_arg_x86_64_gp_off"
                            };
                            let _ = writeln!(
                                out,
                                "  store {arg_ty} zeroinitializer, ptr {slot}, align {al}{dbg}"
                            );
                            let _ = writeln!(
                                out,
                                "  call void {helper}(ptr {ap_v}, ptr {slot}, i64 {sz}, i64 {eff_al}, i64 {dst_off}){dbg}"
                            );
                        } else {
                            let helper = if is_fp {
                                self.va_arg_fp_helper = true;
                                "@__utiny_va_arg_x86_64_fp"
                            } else {
                                self.va_arg_gp_helper = true;
                                "@__utiny_va_arg_x86_64_gp"
                            };
                            let vp = self.next_tmp();
                            let _ = writeln!(
                                out,
                                "  {vp} = call ptr {helper}(ptr {ap_v}, i64 {sz}, i64 {eff_al}){dbg}"
                            );
                            let _ = writeln!(
                                out,
                                "  call void @llvm.memcpy.p0.p0.i64(ptr align 1 {slot}, ptr align 1 {vp}, i64 {sz}, i1 false){dbg}"
                            );
                        }
                        let _ =
                            writeln!(out, "  {res} = load {arg_ty}, ptr {slot}, align {al}{dbg}");
                    }
                    ArgPassMode::Direct(classes)
                        if matches!(
                            classes.as_slice(),
                            [AbiClass::Integer, AbiClass::Integer]
                                | [AbiClass::Float, AbiClass::Float]
                                | [AbiClass::Integer, AbiClass::Float]
                                | [AbiClass::Float, AbiClass::Integer]
                        ) =>
                    {
                        self.intrinsics.insert(
                                    "declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly, ptr noalias readonly, i64, i1 immarg)"
                                        .to_owned(),
                                );
                        let helper = match classes.as_slice() {
                            [AbiClass::Integer, AbiClass::Integer] => {
                                self.va_arg_agg16_helper = true;
                                "@__utiny_va_arg_x86_64_agg16"
                            }
                            [AbiClass::Float, AbiClass::Float] => {
                                self.va_arg_fp16_helper = true;
                                "@__utiny_va_arg_x86_64_fp16"
                            }
                            [AbiClass::Integer, AbiClass::Float] => {
                                self.va_arg_gp_fp_helper = true;
                                "@__utiny_va_arg_x86_64_gp_fp"
                            }
                            _ => {
                                self.va_arg_fp_gp_helper = true;
                                "@__utiny_va_arg_x86_64_fp_gp"
                            }
                        };
                        let slot = self.next_tmp();
                        let _ = writeln!(allocas, "  {slot} = alloca {arg_ty}, align {al}");
                        let _ = writeln!(
                            out,
                            "  call void {helper}(ptr {ap_v}, ptr {slot}, i64 {sz}, i64 {eff_al}){dbg}"
                        );
                        let _ =
                            writeln!(out, "  {res} = load {arg_ty}, ptr {slot}, align {al}{dbg}");
                    }
                    _ => {
                        let step = sz.div_ceil(8) * 8;
                        let ovf_p = self.next_tmp();
                        let ovf = self.next_tmp();
                        let src = if eff_al > 8 {
                            let ovf_i = self.next_tmp();
                            let ovf_a = self.next_tmp();
                            let ovf_m = self.next_tmp();
                            let aligned = self.next_tmp();
                            let _ = writeln!(
                                out,
                                "  {ovf_p} = getelementptr i8, ptr {ap_v}, i64 8{dbg}"
                            );
                            let _ = writeln!(out, "  {ovf} = load ptr, ptr {ovf_p}, align 8{dbg}");
                            let _ = writeln!(out, "  {ovf_i} = ptrtoint ptr {ovf} to i64{dbg}");
                            let _ =
                                writeln!(out, "  {ovf_a} = add i64 {ovf_i}, {}{dbg}", eff_al - 1);
                            let _ = writeln!(out, "  {ovf_m} = and i64 {ovf_a}, -{eff_al}{dbg}");
                            let _ = writeln!(out, "  {aligned} = inttoptr i64 {ovf_m} to ptr{dbg}");
                            aligned
                        } else {
                            let _ = writeln!(
                                out,
                                "  {ovf_p} = getelementptr i8, ptr {ap_v}, i64 8{dbg}"
                            );
                            let _ = writeln!(out, "  {ovf} = load ptr, ptr {ovf_p}, align 8{dbg}");
                            ovf
                        };
                        let next_ovf = self.next_tmp();
                        let _ = writeln!(
                            out,
                            "  {next_ovf} = getelementptr i8, ptr {src}, i64 {step}{dbg}"
                        );
                        let _ = writeln!(out, "  store ptr {next_ovf}, ptr {ovf_p}, align 8{dbg}");
                        let _ =
                            writeln!(out, "  {res} = load {arg_ty}, ptr {src}, align {al}{dbg}");
                    }
                }
            } else if sz <= 8 {
                let slot_al = al.max(8);
                let slot = self.next_tmp();
                let raw = self.next_tmp();
                let _ = writeln!(allocas, "  {slot} = alloca i64, align {slot_al}");
                let _ = writeln!(out, "  {raw} = va_arg ptr {ap_v}, i64{dbg}");
                let _ = writeln!(out, "  store i64 {raw}, ptr {slot}, align 8{dbg}");
                let _ = writeln!(out, "  {res} = load {arg_ty}, ptr {slot}, align {al}{dbg}");
            } else {
                let chunks = sz.div_ceil(8);
                let slot_al = al.max(8);
                let slot = self.next_tmp();
                let _ = writeln!(
                    allocas,
                    "  {slot} = alloca [{chunks} x i64], align {slot_al}"
                );
                for idx in 0..chunks {
                    let word = self.next_tmp();
                    let elem_p = self.next_tmp();
                    let _ = writeln!(out, "  {word} = va_arg ptr {ap_v}, i64{dbg}");
                    let _ = writeln!(
                        out,
                        "  {elem_p} = getelementptr i64, ptr {slot}, i64 {idx}{dbg}"
                    );
                    let _ = writeln!(out, "  store i64 {word}, ptr {elem_p}, align 8{dbg}");
                }
                let _ = writeln!(out, "  {res} = load {arg_ty}, ptr {slot}, align {al}{dbg}");
            }
        }

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_call_arg(
        &mut self,
        out: &mut String,
        allocas: &mut String,
        call_args: &mut String,
        has_args: &mut bool,
        arg_ty_id: TypeId,
        arg: ValueId,
        vals: &[Option<ValRepr>],
        pabi: &ParamAbi,
        dbg: DbgSuffix,
    ) {
        let align = self.effective_type_align(arg_ty_id);
        let push_sep = |buf: &mut String, seen: &mut bool| {
            if *seen {
                buf.push_str(", ");
            }
            *seen = true;
        };
        match pabi {
            ParamAbi::Empty => {}
            ParamAbi::Direct { .. } => {
                let arg_llvm = self.ty_str(arg_ty_id);
                push_sep(call_args, has_args);
                call_args.push_str(arg_llvm);
                call_args.push(' ');
                write_val(call_args, vals, arg);
            }
            ParamAbi::Indirect {
                agg_llvm,
                byval,
                align: p_align,
            } => {
                let slot = self.next_tmp();
                let eff_align = (*p_align).max(align);
                let _ = writeln!(allocas, "  {slot} = alloca {agg_llvm}, align {eff_align}");
                out.push_str("  store ");
                out.push_str(agg_llvm);
                out.push(' ');
                write_val(out, vals, arg);
                out.push_str(", ptr ");
                out.push_str(&slot);
                out.push_str(", align ");
                push_u128(out, u128::from(eff_align));
                write_dbg(out, dbg.0);
                out.push('\n');
                push_sep(call_args, has_args);
                if *byval {
                    call_args.push_str("ptr byval(");
                    call_args.push_str(agg_llvm);
                    call_args.push_str(") align ");
                    push_u128(call_args, u128::from(*p_align));
                    call_args.push(' ');
                    call_args.push_str(&slot);
                } else {
                    call_args.push_str("ptr ");
                    call_args.push_str(&slot);
                }
            }
            ParamAbi::DirectScalar { llvm_ty } | ParamAbi::Hfa { llvm_ty } => {
                let slot = self.next_tmp();
                let arg_llvm = self.ty_str(arg_ty_id);
                allocas.push_str("  ");
                allocas.push_str(&slot);
                allocas.push_str(" = alloca ");
                allocas.push_str(arg_llvm);
                allocas.push_str(", align ");
                push_u128(allocas, u128::from(align));
                allocas.push('\n');
                out.push_str("  store ");
                out.push_str(arg_llvm);
                out.push(' ');
                write_val(out, vals, arg);
                out.push_str(", ptr ");
                out.push_str(&slot);
                out.push_str(", align ");
                push_u128(out, u128::from(align));
                write_dbg(out, dbg.0);
                out.push('\n');
                let loaded = self.next_tmp();
                out.push_str("  ");
                out.push_str(&loaded);
                out.push_str(" = load ");
                out.push_str(llvm_ty);
                out.push_str(", ptr ");
                out.push_str(&slot);
                out.push_str(", align 1");
                write_dbg(out, dbg.0);
                out.push('\n');
                push_sep(call_args, has_args);
                call_args.push_str(llvm_ty);
                call_args.push(' ');
                call_args.push_str(&loaded);
            }
            ParamAbi::Split {
                chunks,
                buf_bytes,
                agg_size,
            } => {
                let slot = self.next_tmp();
                let arg_llvm = self.ty_str(arg_ty_id);
                if buf_bytes > agg_size {
                    let slot_align = align.max(8);
                    let _ = writeln!(
                        allocas,
                        "  {slot} = alloca [{buf_bytes} x i8], align {slot_align}"
                    );
                    let _ = writeln!(
                        out,
                        "  store [{buf_bytes} x i8] zeroinitializer, ptr {slot}, align {slot_align}{dbg}"
                    );
                } else {
                    allocas.push_str("  ");
                    allocas.push_str(&slot);
                    allocas.push_str(" = alloca ");
                    allocas.push_str(arg_llvm);
                    allocas.push_str(", align ");
                    push_u128(allocas, u128::from(align));
                    allocas.push('\n');
                }
                out.push_str("  store ");
                out.push_str(arg_llvm);
                out.push(' ');
                write_val(out, vals, arg);
                out.push_str(", ptr ");
                out.push_str(&slot);
                out.push_str(", align ");
                push_u128(out, u128::from(align));
                write_dbg(out, dbg.0);
                out.push('\n');
                for (off, cty) in chunks {
                    let ptr_tmp = if *off == 0 {
                        slot.clone()
                    } else {
                        let gep = self.next_tmp();
                        let _ = writeln!(
                            out,
                            "  {gep} = getelementptr i8, ptr {slot}, i64 {off}{dbg}"
                        );
                        gep
                    };
                    let loaded = self.next_tmp();
                    let _ = writeln!(out, "  {loaded} = load {cty}, ptr {ptr_tmp}, align 1{dbg}");
                    push_sep(call_args, has_args);
                    call_args.push_str(cty);
                    call_args.push(' ');
                    call_args.push_str(&loaded);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_call_site(
        &mut self,
        out: &mut String,
        allocas: &mut String,
        func: &SsaFunction,
        cc: CallingConv,
        sig: &FnAbiSig,
        callee_repr: &str,
        args: &[ValueId],
        result: ValueId,
        result_ty: TypeId,
        vals: &[Option<ValRepr>],
        dbg: DbgSuffix,
    ) -> DiagnosticResult<()> {
        let mut call_args = String::with_capacity(args.len() * 12 + 16);
        let mut has_args = false;
        let mut sret_slot = None;
        if let RetAbi::Indirect { agg_llvm, align } = &sig.ret {
            let slot = self.next_tmp();
            let _ = writeln!(allocas, "  {slot} = alloca {agg_llvm}, align {align}");
            call_args.push_str("ptr sret(");
            call_args.push_str(agg_llvm);
            call_args.push_str(") align ");
            push_u128(&mut call_args, u128::from(*align));
            call_args.push(' ');
            call_args.push_str(&slot);
            has_args = true;
            sret_slot = Some((slot, agg_llvm.clone(), *align));
        }

        let mut rem_gpr = sig.rem_gpr;
        let mut rem_xmm = sig.rem_xmm;
        let is_sysv64 = Self::uses_c_abi(cc) && self.target.cc_id == CcId::Sysv64;
        for (idx, &arg) in args.iter().enumerate() {
            let arg_ty_id = self.val_ty_id(func, arg);
            if let Some(pabi) = sig.params.get(idx) {
                self.emit_call_arg(
                    out,
                    allocas,
                    &mut call_args,
                    &mut has_args,
                    arg_ty_id,
                    arg,
                    vals,
                    pabi,
                    dbg,
                );
            } else if Self::uses_c_abi(cc) && is_aggregate(&self.data.types, arg_ty_id) {
                let extra_abi =
                    self.classify_param_agg(arg_ty_id, None, &mut rem_gpr, &mut rem_xmm)?;
                self.emit_call_arg(
                    out,
                    allocas,
                    &mut call_args,
                    &mut has_args,
                    arg_ty_id,
                    arg,
                    vals,
                    &extra_abi,
                    dbg,
                );
            } else {
                if is_sysv64 {
                    consume_sysv64_scalar(&self.data.types, arg_ty_id, &mut rem_gpr, &mut rem_xmm);
                }
                let arg_llvm = self.ty_str(arg_ty_id);
                if has_args {
                    call_args.push_str(", ");
                }
                has_args = true;
                call_args.push_str(arg_llvm);
                call_args.push(' ');
                write_val(&mut call_args, vals, arg);
            }
        }

        let ret_llvm = self.sig_ret_llvm(sig);
        let sig_suffix = if sig.variadic {
            format!(" ({})", self.sig_param_types_only(sig).join(", "))
        } else {
            String::new()
        };
        let cc_str = cc_prefix(cc);
        match &sig.ret {
            RetAbi::Void | RetAbi::Empty => {
                out.push_str("  call ");
                out.push_str(cc_str);
                out.push_str("void");
                out.push_str(&sig_suffix);
                out.push(' ');
                out.push_str(callee_repr);
                out.push('(');
                out.push_str(&call_args);
                out.push(')');
                write_dbg(out, dbg.0);
                out.push('\n');
            }
            RetAbi::Indirect { .. } => {
                let (slot, agg_llvm, align) = sret_slot.expect("sret slot allocated");
                out.push_str("  call ");
                out.push_str(cc_str);
                out.push_str("void");
                out.push_str(&sig_suffix);
                out.push(' ');
                out.push_str(callee_repr);
                out.push('(');
                out.push_str(&call_args);
                out.push(')');
                write_dbg(out, dbg.0);
                out.push('\n');
                out.push_str("  ");
                write_val(out, vals, result);
                out.push_str(" = load ");
                out.push_str(&agg_llvm);
                out.push_str(", ptr ");
                out.push_str(&slot);
                out.push_str(", align ");
                push_u128(out, u128::from(align));
                write_dbg(out, dbg.0);
                out.push('\n');
            }
            RetAbi::Direct { .. } => {
                out.push_str("  ");
                write_val(out, vals, result);
                out.push_str(" = call ");
                out.push_str(cc_str);
                out.push_str(&ret_llvm);
                out.push_str(&sig_suffix);
                out.push(' ');
                out.push_str(callee_repr);
                out.push('(');
                out.push_str(&call_args);
                out.push(')');
                write_dbg(out, dbg.0);
                out.push('\n');
            }
            RetAbi::DirectScalar { llvm_ty } | RetAbi::Hfa { llvm_ty } => {
                let raw = self.next_tmp();
                let align = self.effective_type_align(result_ty);
                let slot = self.next_tmp();
                let res_ssa_ty = self.ty_str(result_ty);
                let _ = writeln!(allocas, "  {slot} = alloca {res_ssa_ty}, align {align}");
                let _ = writeln!(
                    out,
                    "  {raw} = call {cc_str}{llvm_ty}{sig_suffix} {callee_repr}({call_args}){dbg}"
                );
                let _ = writeln!(out, "  store {llvm_ty} {raw}, ptr {slot}, align 1{dbg}");
                out.push_str("  ");
                write_val(out, vals, result);
                out.push_str(" = load ");
                out.push_str(res_ssa_ty);
                out.push_str(", ptr ");
                out.push_str(&slot);
                out.push_str(", align ");
                push_u128(out, u128::from(align));
                write_dbg(out, dbg.0);
                out.push('\n');
            }
            RetAbi::Split {
                chunks,
                ret_llvm,
                buf_bytes,
                agg_size,
            } => {
                let raw = self.next_tmp();
                let align = self.effective_type_align(result_ty);
                let slot = self.next_tmp();
                let res_ssa_ty = self.ty_str(result_ty);
                if buf_bytes > agg_size {
                    let slot_align = align.max(8);
                    let _ = writeln!(
                        allocas,
                        "  {slot} = alloca [{buf_bytes} x i8], align {slot_align}"
                    );
                } else {
                    let _ = writeln!(allocas, "  {slot} = alloca {res_ssa_ty}, align {align}");
                }
                let _ = writeln!(
                    out,
                    "  {raw} = call {cc_str}{ret_llvm}{sig_suffix} {callee_repr}({call_args}){dbg}"
                );
                for (ci, (off, cty)) in chunks.iter().enumerate() {
                    let piece = if chunks.len() == 1 {
                        raw.clone()
                    } else {
                        let ev = self.next_tmp();
                        let _ = writeln!(out, "  {ev} = extractvalue {ret_llvm} {raw}, {ci}{dbg}");
                        ev
                    };
                    let ptr_tmp = if *off == 0 {
                        slot.clone()
                    } else {
                        let gep = self.next_tmp();
                        let _ = writeln!(
                            out,
                            "  {gep} = getelementptr i8, ptr {slot}, i64 {off}{dbg}"
                        );
                        gep
                    };
                    let _ = writeln!(out, "  store {cty} {piece}, ptr {ptr_tmp}, align 1{dbg}");
                }
                let res_ssa_ty = self.ty_str(result_ty);
                out.push_str("  ");
                write_val(out, vals, result);
                out.push_str(" = load ");
                out.push_str(res_ssa_ty);
                out.push_str(", ptr ");
                out.push_str(&slot);
                out.push_str(", align ");
                push_u128(out, u128::from(align));
                write_dbg(out, dbg.0);
                out.push('\n');
            }
        }
        Ok(())
    }

    pub(super) fn format_inline_asm(
        &self,
        asm: &InlineAsmPayload,
        vals: &[Option<ValRepr>],
    ) -> String {
        let mut flags = String::new();
        if asm.side_effects {
            flags.push_str(" sideeffect");
        }
        if asm.align_stack {
            flags.push_str(" alignstack");
        }
        if asm.dialect == AsmDialect::Intel {
            flags.push_str(" inteldialect");
        }
        let arg_constraints: Vec<&str> = asm
            .constraints
            .split(',')
            .skip_while(|c| {
                let t = c.trim();
                t.starts_with('=') && !t.starts_with("=*")
            })
            .collect();
        let args: Vec<String> = asm
            .args
            .iter()
            .zip(asm.arg_types.iter())
            .enumerate()
            .map(|(idx, (v, ty))| {
                let elem_attr = if *ty == SsaTypeTable::PTR {
                    asm.arg_elem_types
                        .get(idx)
                        .copied()
                        .flatten()
                        .map(|ety| format!(" elementtype({})", self.ty_str(ety)))
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                let allow_imm = arg_constraints
                    .get(idx)
                    .is_some_and(|c| asm_constraint_allows_imm(c));
                let repr = if allow_imm {
                    self.cur_const_exprs
                        .get(v)
                        .cloned()
                        .unwrap_or_else(|| self.val_str(vals, *v))
                } else {
                    self.val_str(vals, *v)
                };
                format!("{}{elem_attr} {repr}", self.ty_str(*ty))
            })
            .collect();
        format!(
            "asm{flags} \"{}\", \"{}\"({})",
            escape_llvm_str(asm.template.as_bytes()),
            escape_llvm_str(asm.constraints.as_bytes()),
            args.join(", ")
        )
    }
}

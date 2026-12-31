//! LLVM 18 function declaration, body, instruction, call-site, terminator, and inline-asm emission.

use std::fmt::Write as _;

use utiny_abi::{AbiClass, ArgPassMode, CcId, ScalarAbiKind, classify_aggregate};
use utiny_base::diagnostic::DiagnosticResult;
use utiny_ir::ssa::arena::{BlockId, FuncId, SymbolRef, TypeId, ValueId};
use utiny_ir::ssa::inst::{
    AsmDialect, AtomicOrdering, CallingConv, GepIndex, InlineAsmPayload, Inst, InstNode, Linkage,
    Term, UnaryOp, VaOp,
};
use utiny_ir::ssa::module::{InlineHint, SsaFunction};
use utiny_ir::ssa::types::{FloatKind, SsaType, SsaTypeTable};
use utiny_ir::ssa::verify::SsaCfg;

use crate::dwarf::DebugFnScope;
use crate::emit::ModuleEmitter;
use crate::emit::abi::{
    FnAbiSig, ParamAbi, RetAbi, consume_sysv64_scalar, direct_chunks, effective_align,
    flatten_ssa_layout,
};
use crate::emit::fmt::{
    asm_constraint_allows_imm, binop_str, cc_prefix, code_label, escape_llvm_str, fcmp_str,
    format_float_const, fpcast_str, icmp_str, is_aggregate, llvm_global_name, llvm_vis_prefix,
    mask_bits, ordering_str, push_u32, push_u128, rmw_str, scalar_bit_width, sext_bits,
    write_llvm_global_name, write_val_id,
};
use crate::spi::backend_codegen_error;

#[derive(Clone)]
enum ValRepr {
    Reg,
    ConstInt(u128),
    Static(&'static str),
    Text(String),
}

#[inline]
fn write_val(out: &mut String, vals: &[Option<ValRepr>], val: ValueId) {
    match vals.get(val.0 as usize).and_then(Option::as_ref) {
        Some(ValRepr::Reg) | None => write_val_id(out, val),
        Some(ValRepr::ConstInt(n)) => push_u128(out, *n),
        Some(ValRepr::Static(s)) => out.push_str(s),
        Some(ValRepr::Text(s)) => out.push_str(s),
    }
}

#[inline]
fn write_dbg(out: &mut String, dbg: Option<u32>) {
    if let Some(id) = dbg {
        out.push_str(", !dbg !");
        push_u32(out, id);
    }
}

#[derive(Clone, Copy)]
struct DbgSuffix(Option<u32>);

impl std::fmt::Display for DbgSuffix {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(id) = self.0 {
            f.write_str(", !dbg !")?;
            std::fmt::Display::fmt(&id, f)
        } else {
            Ok(())
        }
    }
}

impl<'a> ModuleEmitter<'a> {
    fn sanitizer_attrs(&self) -> String {
        let mut out = String::new();
        for s in &self.sanitizers {
            match s.as_str() {
                "address" => out.push_str(" sanitize_address"),
                "thread" => out.push_str(" sanitize_thread"),
                _ => {}
            }
        }
        if self.no_red_zone {
            out.push_str(" noredzone");
        }
        out
    }

    pub(super) fn emit_declaration(
        &self,
        out: &mut String,
        func_id: FuncId,
        func: &SsaFunction,
    ) -> DiagnosticResult<()> {
        if func.name == "llvm.returnaddress" || func.name == "llvm.frameaddress.p0" {
            let _ = writeln!(out, "declare ptr @{}(i32 immarg)\n", func.name);
            return Ok(());
        }
        if func.name == "llvm.stacksave.p0" {
            out.push_str("declare ptr @llvm.stacksave.p0()\n\n");
            return Ok(());
        }
        if func.name == "llvm.stackrestore.p0" {
            out.push_str("declare void @llvm.stackrestore.p0(ptr)\n\n");
            return Ok(());
        }
        let param_tys: Vec<TypeId> = func.params.iter().map(|p| p.ty).collect();
        let param_aligns: Vec<Option<u32>> = func.params.iter().map(|p| p.byval_align).collect();
        let sig = self.classify_fn_sig(
            func.calling_conv,
            &param_tys,
            &param_aligns,
            func.ret_ty,
            func.variadic,
        )?;
        let ret = self.sig_ret_llvm(&sig);
        let params = self.sig_param_types_llvm(&sig, None).join(", ");
        let link = if func.linkage == Linkage::ExternWeak {
            "extern_weak "
        } else {
            ""
        };
        let dso = if self.dso_local
            && func.linkage != Linkage::ExternWeak
            && !func.name.starts_with("llvm.")
        {
            "dso_local "
        } else {
            ""
        };
        let vis = if func.name.starts_with("llvm.")
            || !self.is_extern_referenced(SymbolRef::Func(func_id), &func.name)
        {
            ""
        } else {
            llvm_vis_prefix(
                func.linkage,
                self.data.symbol_visibility(SymbolRef::Func(func_id)),
            )
        };
        let cc = cc_prefix(func.calling_conv);
        let nr = if func.is_noreturn { " noreturn" } else { "" };
        let inl = match func.inline_hint {
            InlineHint::None => "",
            InlineHint::NoInline => " noinline",
            InlineHint::AlwaysInline => " alwaysinline",
        };
        out.push_str("declare ");
        out.push_str(link);
        out.push_str(dso);
        out.push_str(vis);
        out.push_str(cc);
        out.push_str(&ret);
        out.push(' ');
        write_llvm_global_name(out, &func.name);
        out.push('(');
        out.push_str(&params);
        out.push(')');
        out.push_str(nr);
        out.push_str(inl);
        out.push_str("\n\n");
        Ok(())
    }

    fn call_returns_empty_agg(&self, inst: &Inst, result_ty: TypeId) -> bool {
        if !is_aggregate(&self.data.types, result_ty) {
            return false;
        }
        let is_c = match inst {
            Inst::Call { callee, .. } => self
                .data
                .functions
                .get(callee.0)
                .is_some_and(|f| Self::uses_c_abi(f.calling_conv)),
            Inst::CallIndirect { .. } => true,
            _ => false,
        };
        is_c && self.data.types.size_of(&self.target, result_ty) == Some(0)
    }

    pub(super) fn emit_definition(
        &mut self,
        out: &mut String,
        func_id: FuncId,
        func: &SsaFunction,
    ) -> DiagnosticResult<()> {
        let param_tys: Vec<TypeId> = func.params.iter().map(|p| p.ty).collect();
        let param_aligns: Vec<Option<u32>> = func.params.iter().map(|p| p.byval_align).collect();
        let sig = self.classify_fn_sig(
            func.calling_conv,
            &param_tys,
            &param_aligns,
            func.ret_ty,
            func.variadic,
        )?;
        let raw_param_names: Vec<String> = (0..func.params.len())
            .map(|i| {
                let mut s = String::with_capacity(8);
                s.push_str("%__p");
                push_u32(&mut s, i as u32);
                s
            })
            .collect();
        let ret = self.sig_ret_llvm(&sig);
        let params = self
            .sig_param_types_llvm(&sig, Some(&raw_param_names))
            .join(", ");
        let link = match func.linkage {
            Linkage::External => "",
            Linkage::Internal => "internal ",
            Linkage::Weak => "weak ",
            Linkage::ExternDecl => "external ",
            Linkage::ExternWeak => "extern_weak ",
        };
        let dso =
            if self.dso_local && matches!(func.linkage, Linkage::External | Linkage::ExternDecl) {
                "dso_local "
            } else {
                ""
            };
        let vis = llvm_vis_prefix(
            func.linkage,
            self.data.symbol_visibility(SymbolRef::Func(func_id)),
        );
        let cc = cc_prefix(func.calling_conv);
        let sec = func
            .section
            .as_deref()
            .map(|s| format!(" section \"{}\"", escape_llvm_str(s.as_bytes())))
            .unwrap_or_default();
        let san = self.sanitizer_attrs();
        let nr = if func.is_noreturn { " noreturn" } else { "" };
        let inl = match func.inline_hint {
            InlineHint::None => "",
            InlineHint::NoInline => " noinline",
            InlineHint::AlwaysInline => " alwaysinline",
        };

        let dbg_scope = self.dwarf.as_mut().map(|d| {
            d.begin_function(
                func,
                self.data.source_file.as_deref(),
                &self.data.types,
                &self.target,
            )
        });
        let dbg_attr = dbg_scope
            .as_ref()
            .map(|s| format!(" !dbg !{}", s.sp_id))
            .unwrap_or_default();

        let _ = writeln!(
            out,
            "define {link}{dso}{vis}{cc}{ret} {}({params}){san}{nr}{inl}{sec}{dbg_attr} {{",
            llvm_global_name(&func.name)
        );

        let cfg = SsaCfg::build(func);
        let has_inline_asm = func.blocks.iter().any(|(_, b)| {
            matches!(b.term, Term::CallBr { .. })
                || b.insts.iter().any(|n| matches!(n.inst, Inst::InlineAsm(_)))
        });
        let mut value_repr: Vec<Option<ValRepr>> = vec![None; func.values.len()];
        let mut const_ints: Vec<Option<(u32, u128)>> = if has_inline_asm {
            vec![None; func.values.len()]
        } else {
            Vec::new()
        };
        self.cur_const_exprs.clear();
        let mut allocas = String::new();
        let mut entry_prologue = String::new();

        // Pre-populate constant value representations and empty-aggregate call results.
        for (_, block) in func.blocks.iter() {
            for node in &block.insts {
                match &node.inst {
                    Inst::ConstInt { ty, value } => {
                        if let Some(slot) = value_repr.get_mut(node.result.0 as usize) {
                            *slot = Some(ValRepr::ConstInt(*value));
                        }
                        if has_inline_asm {
                            self.cur_const_exprs.insert(node.result, value.to_string());
                            if let Some(SsaType::Int { bits }) = self.data.types.get(*ty) {
                                if let Some(slot) = const_ints.get_mut(node.result.0 as usize) {
                                    *slot = Some((u32::from(*bits), *value));
                                }
                            }
                        }
                    }
                    Inst::ConstFloat { ty, bits } => {
                        if let Some(slot) = value_repr.get_mut(node.result.0 as usize) {
                            *slot = Some(ValRepr::Text(format_float_const(
                                &self.data.types,
                                *ty,
                                *bits,
                            )));
                        }
                    }
                    Inst::ConstNull => {
                        if let Some(slot) = value_repr.get_mut(node.result.0 as usize) {
                            *slot = Some(ValRepr::Static("null"));
                        }
                        if has_inline_asm {
                            self.cur_const_exprs.insert(node.result, "null".to_owned());
                        }
                    }
                    Inst::ConstAddr { sym } => {
                        let repr = self.sym_name(*sym);
                        if has_inline_asm {
                            self.cur_const_exprs.insert(node.result, repr.clone());
                        }
                        if let Some(slot) = value_repr.get_mut(node.result.0 as usize) {
                            *slot = Some(ValRepr::Text(repr));
                        }
                    }
                    other if self.call_returns_empty_agg(other, node.result_ty) => {
                        if let Some(slot) = value_repr.get_mut(node.result.0 as usize) {
                            *slot = Some(ValRepr::Static("zeroinitializer"));
                        }
                    }
                    _ => {}
                }
            }
        }
        // Fold derived constant expressions (GEPs and scalar casts) for inline asm immediates.
        if has_inline_asm {
            for _ in 0..8 {
                let mut changed = false;
                for &bb in &cfg.rpo {
                    let Some(block) = func.blocks.get(bb.0) else {
                        continue;
                    };
                    for node in &block.insts {
                        if self.cur_const_exprs.contains_key(&node.result) {
                            continue;
                        }
                        let folded = match &node.inst {
                            Inst::BitCast { val, .. } => self.cur_const_exprs.get(val).cloned(),
                            Inst::ZExt { val, to } => {
                                if let (
                                    Some(&(from_bits, raw)),
                                    Some(SsaType::Int { bits: to_bits }),
                                ) = (
                                    const_ints.get(val.0 as usize).and_then(Option::as_ref),
                                    self.data.types.get(*to),
                                ) {
                                    let v = mask_bits(raw, from_bits);
                                    if let Some(slot) = const_ints.get_mut(node.result.0 as usize) {
                                        *slot = Some((u32::from(*to_bits), v));
                                    }
                                    Some(format!("{v}"))
                                } else {
                                    None
                                }
                            }
                            Inst::SExt { val, to } => {
                                if let (
                                    Some(&(from_bits, raw)),
                                    Some(SsaType::Int { bits: to_bits }),
                                ) = (
                                    const_ints.get(val.0 as usize).and_then(Option::as_ref),
                                    self.data.types.get(*to),
                                ) {
                                    let v =
                                        mask_bits(sext_bits(raw, from_bits), u32::from(*to_bits));
                                    if let Some(slot) = const_ints.get_mut(node.result.0 as usize) {
                                        *slot = Some((u32::from(*to_bits), v));
                                    }
                                    Some(format!("{v}"))
                                } else {
                                    None
                                }
                            }
                            Inst::Trunc { val, to } => {
                                if let (Some(&(_, raw)), Some(SsaType::Int { bits: to_bits })) = (
                                    const_ints.get(val.0 as usize).and_then(Option::as_ref),
                                    self.data.types.get(*to),
                                ) {
                                    let v = mask_bits(raw, u32::from(*to_bits));
                                    if let Some(slot) = const_ints.get_mut(node.result.0 as usize) {
                                        *slot = Some((u32::from(*to_bits), v));
                                    }
                                    Some(format!("{v}"))
                                } else {
                                    None
                                }
                            }
                            Inst::PtrToInt { val, to } => self
                                .cur_const_exprs
                                .get(val)
                                .map(|s| format!("ptrtoint (ptr {s} to {})", self.ty_str(*to))),
                            Inst::IntToPtr { val, to } => self.cur_const_exprs.get(val).map(|s| {
                                format!(
                                    "inttoptr ({} {s} to {})",
                                    self.ty_str(self.val_ty_id(func, *val)),
                                    self.ty_str(*to)
                                )
                            }),
                            Inst::Gep {
                                base,
                                base_ty,
                                indices,
                            } => self.cur_const_exprs.get(base).and_then(|base_c| {
                                let bty = self.ty_str(*base_ty);
                                let mut parts = Vec::with_capacity(indices.len() + 1);
                                if matches!(indices.first(), Some(GepIndex::Field(_))) {
                                    parts.push("i32 0".to_owned());
                                }
                                for idx in indices {
                                    match idx {
                                        GepIndex::Field(f) => parts.push(format!("i32 {f}")),
                                        GepIndex::Elem(v) => {
                                            let vc = self.cur_const_exprs.get(v)?;
                                            let vty = self.ty_str(self.val_ty_id(func, *v));
                                            parts.push(format!("{vty} {vc}"));
                                        }
                                    }
                                }
                                Some(format!(
                                    "getelementptr ({bty}, ptr {base_c}, {})",
                                    parts.join(", ")
                                ))
                            }),
                            _ => None,
                        };
                        if let Some(expr) = folded {
                            self.cur_const_exprs.insert(node.result, expr);
                            changed = true;
                        }
                    }
                }
                if !changed {
                    break;
                }
            }
        }

        // Unmarshal incoming ABI parameters into SSA value representations.
        for (idx, param) in func.params.iter().enumerate() {
            let pabi = &sig.params[idx];
            let align = self.effective_type_align(param.ty);
            match pabi {
                ParamAbi::Direct { .. } => {
                    if let Some(slot) = value_repr.get_mut(param.value.0 as usize) {
                        *slot = Some(ValRepr::Text(raw_param_names[idx].clone()));
                    }
                }
                ParamAbi::Empty => {
                    if let Some(slot) = value_repr.get_mut(param.value.0 as usize) {
                        *slot = Some(ValRepr::Static("zeroinitializer"));
                    }
                }
                ParamAbi::Indirect { align: p_align, .. } => {
                    let ssa_ty = self.ty_str(param.ty);
                    let eff_align = (*p_align).max(align);
                    let _ = writeln!(
                        entry_prologue,
                        "  %v{} = load {ssa_ty}, ptr {}, align {eff_align}",
                        param.value.0, raw_param_names[idx]
                    );
                    if let Some(slot) = value_repr.get_mut(param.value.0 as usize) {
                        *slot = Some(ValRepr::Reg);
                    }
                }
                ParamAbi::DirectScalar { llvm_ty } | ParamAbi::Hfa { llvm_ty } => {
                    let tmp_slot = self.next_tmp();
                    let ssa_ty = self.ty_str(param.ty);
                    let _ = writeln!(allocas, "  {tmp_slot} = alloca {ssa_ty}, align {align}");
                    let _ = writeln!(
                        entry_prologue,
                        "  store {llvm_ty} {}, ptr {tmp_slot}, align 1",
                        raw_param_names[idx]
                    );
                    let _ = writeln!(
                        entry_prologue,
                        "  %v{} = load {ssa_ty}, ptr {tmp_slot}, align {align}",
                        param.value.0
                    );
                    if let Some(slot) = value_repr.get_mut(param.value.0 as usize) {
                        *slot = Some(ValRepr::Reg);
                    }
                }
                ParamAbi::Split {
                    chunks,
                    buf_bytes,
                    agg_size,
                } => {
                    let tmp_slot = self.next_tmp();
                    if buf_bytes > agg_size {
                        let slot_align = align.max(8);
                        let _ = writeln!(
                            allocas,
                            "  {tmp_slot} = alloca [{buf_bytes} x i8], align {slot_align}"
                        );
                    } else {
                        let ssa_ty = self.ty_str(param.ty);
                        let _ = writeln!(allocas, "  {tmp_slot} = alloca {ssa_ty}, align {align}");
                    }
                    for (ci, (off, cty)) in chunks.iter().enumerate() {
                        let ptr_tmp = if *off == 0 {
                            tmp_slot.clone()
                        } else {
                            let gep = self.next_tmp();
                            let _ = writeln!(
                                entry_prologue,
                                "  {gep} = getelementptr i8, ptr {tmp_slot}, i64 {off}"
                            );
                            gep
                        };
                        let _ = writeln!(
                            entry_prologue,
                            "  store {cty} {}_c{ci}, ptr {ptr_tmp}, align 1",
                            raw_param_names[idx]
                        );
                    }
                    let ssa_ty = self.ty_str(param.ty);
                    let _ = writeln!(
                        entry_prologue,
                        "  %v{} = load {ssa_ty}, ptr {tmp_slot}, align {align}",
                        param.value.0
                    );
                    if let Some(slot) = value_repr.get_mut(param.value.0 as usize) {
                        *slot = Some(ValRepr::Reg);
                    }
                }
            }
        }

        let mut dbg_scope = dbg_scope;
        if let (Some(dwarf), Some(scope)) = (self.dwarf.as_mut(), dbg_scope.as_ref()) {
            let entry_loc = dwarf.location(scope, None);
            for (idx, var_id) in &scope.param_vars {
                let param = &func.params[*idx];
                if value_repr
                    .get(param.value.0 as usize)
                    .is_some_and(Option::is_some)
                {
                    self.intrinsics.insert(
                        "declare void @llvm.dbg.value(metadata, metadata, metadata)".to_owned(),
                    );
                    let pty = self.ty_str(param.ty);
                    entry_prologue.push_str("  call void @llvm.dbg.value(metadata ");
                    entry_prologue.push_str(pty);
                    entry_prologue.push(' ');
                    write_val(&mut entry_prologue, &value_repr, param.value);
                    let _ = writeln!(
                        entry_prologue,
                        ", metadata !{var_id}, metadata !DIExpression()), !dbg !{entry_loc}"
                    );
                }
            }
        }

        // Map all remaining non-constant instruction and CallBr results ahead of block emission.
        for (_, block) in func.blocks.iter() {
            for node in &block.insts {
                if node.result_ty != SsaTypeTable::VOID {
                    if let Some(slot) = value_repr.get_mut(node.result.0 as usize) {
                        if slot.is_none() {
                            *slot = Some(ValRepr::Reg);
                        }
                    }
                }
            }
            if let Term::CallBr { result, ret_ty, .. } = &block.term {
                if *ret_ty != SsaTypeTable::VOID {
                    if let Some(slot) = value_repr.get_mut(result.0 as usize) {
                        *slot = Some(ValRepr::Reg);
                    }
                }
            }
        }

        let est_fn: usize = func
            .blocks
            .iter()
            .map(|(_, b)| b.insts.len() * 44 + 32)
            .sum();
        let mut blocks_out = String::with_capacity(est_fn);
        let mut phis_out = String::new();
        let mut body_out = String::new();
        let mut alloca_insert_pos: Option<usize> = None;
        for (rpo_idx, &bb) in cfg.rpo.iter().enumerate() {
            let Some(block) = func.blocks.get(bb.0) else {
                continue;
            };
            blocks_out.push('b');
            push_u32(&mut blocks_out, bb.0);
            blocks_out.push_str(":\n");
            phis_out.clear();
            body_out.clear();
            for node in &block.insts {
                if matches!(
                    node.inst,
                    Inst::ConstInt { .. }
                        | Inst::ConstFloat { .. }
                        | Inst::ConstNull
                        | Inst::ConstAddr { .. }
                ) {
                    continue;
                }
                if let Inst::Phi { .. } = &node.inst {
                    self.emit_inst(
                        &mut phis_out,
                        &mut allocas,
                        func,
                        bb,
                        node,
                        &value_repr,
                        &mut dbg_scope,
                    )?;
                } else {
                    self.emit_inst(
                        &mut body_out,
                        &mut allocas,
                        func,
                        bb,
                        node,
                        &value_repr,
                        &mut dbg_scope,
                    )?;
                }
            }
            self.emit_term(
                &mut body_out,
                &mut allocas,
                func,
                &sig.ret,
                &block.term,
                &value_repr,
                dbg_scope.as_ref(),
            )?;
            blocks_out.push_str(&phis_out);
            if rpo_idx == 0 {
                alloca_insert_pos = Some(blocks_out.len());
                blocks_out.push_str(&entry_prologue);
            }
            blocks_out.push_str(&body_out);
        }

        if let Some(pos) = alloca_insert_pos {
            out.push_str(&blocks_out[..pos]);
            out.push_str(&allocas);
            out.push_str(&blocks_out[pos..]);
        } else {
            out.push_str(&blocks_out);
        }
        out.push_str("}\n\n");

        if let (Some(dwarf), Some(scope)) = (self.dwarf.as_mut(), dbg_scope) {
            dwarf.finish_function(scope);
        }
        Ok(())
    }

    fn val_str(&self, vals: &[Option<ValRepr>], val: ValueId) -> String {
        let mut s = String::new();
        write_val(&mut s, vals, val);
        s
    }

    #[inline]
    fn val_ty_id(&self, func: &SsaFunction, val: ValueId) -> TypeId {
        func.values
            .get(val.0)
            .map(|d| d.ty)
            .unwrap_or(SsaTypeTable::VOID)
    }

    #[inline]
    fn dbg_loc_id(
        &mut self,
        scope: Option<&DebugFnScope>,
        loc: Option<&utiny_ir::ssa::inst::DebugLoc>,
    ) -> Option<u32> {
        match (self.dwarf.as_mut(), scope) {
            (Some(dwarf), Some(s)) => Some(dwarf.location(s, loc)),
            _ => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_inst(
        &mut self,
        out: &mut String,
        allocas: &mut String,
        func: &SsaFunction,
        cur_bb: BlockId,
        node: &InstNode,
        vals: &[Option<ValRepr>],
        dbg_scope: &mut Option<DebugFnScope>,
    ) -> DiagnosticResult<()> {
        let dbg_id = self.dbg_loc_id(dbg_scope.as_ref(), node.debug_loc.as_ref());
        let dbg = DbgSuffix(dbg_id);

        match &node.inst {
            Inst::ConstInt { .. }
            | Inst::ConstFloat { .. }
            | Inst::ConstNull
            | Inst::ConstAddr { .. } => {}
            Inst::BinOp { op, lhs, rhs } => {
                let res_ty = self.ty_str(node.result_ty);
                out.push_str("  ");
                write_val(out, vals, node.result);
                out.push_str(" = ");
                out.push_str(binop_str(*op));
                out.push(' ');
                out.push_str(res_ty);
                out.push(' ');
                write_val(out, vals, *lhs);
                out.push_str(", ");
                write_val(out, vals, *rhs);
                write_dbg(out, dbg_id);
                out.push('\n');
            }
            Inst::UnaryOp { op, operand } => {
                let res_ty = self.ty_str(node.result_ty);
                out.push_str("  ");
                write_val(out, vals, node.result);
                match op {
                    UnaryOp::FNeg => {
                        out.push_str(" = fneg ");
                        out.push_str(res_ty);
                        out.push(' ');
                        write_val(out, vals, *operand);
                    }
                    UnaryOp::BitNot => {
                        out.push_str(" = xor ");
                        out.push_str(res_ty);
                        out.push(' ');
                        write_val(out, vals, *operand);
                        out.push_str(", -1");
                    }
                }
                write_dbg(out, dbg_id);
                out.push('\n');
            }
            Inst::ICmp { pred, lhs, rhs } => {
                let ty = self.ty_str(self.val_ty_id(func, *lhs));
                out.push_str("  ");
                write_val(out, vals, node.result);
                out.push_str(" = icmp ");
                out.push_str(icmp_str(*pred));
                out.push(' ');
                out.push_str(ty);
                out.push(' ');
                write_val(out, vals, *lhs);
                out.push_str(", ");
                write_val(out, vals, *rhs);
                write_dbg(out, dbg_id);
                out.push('\n');
            }
            Inst::FCmp { pred, lhs, rhs } => {
                let ty = self.ty_str(self.val_ty_id(func, *lhs));
                out.push_str("  ");
                write_val(out, vals, node.result);
                out.push_str(" = fcmp ");
                out.push_str(fcmp_str(*pred));
                out.push(' ');
                out.push_str(ty);
                out.push(' ');
                write_val(out, vals, *lhs);
                out.push_str(", ");
                write_val(out, vals, *rhs);
                write_dbg(out, dbg_id);
                out.push('\n');
            }
            Inst::Select {
                cond,
                then_val,
                else_val,
            } => {
                let res_ty = self.ty_str(node.result_ty);
                out.push_str("  ");
                write_val(out, vals, node.result);
                out.push_str(" = select i1 ");
                write_val(out, vals, *cond);
                out.push_str(", ");
                out.push_str(res_ty);
                out.push(' ');
                write_val(out, vals, *then_val);
                out.push_str(", ");
                out.push_str(res_ty);
                out.push(' ');
                write_val(out, vals, *else_val);
                write_dbg(out, dbg_id);
                out.push('\n');
            }
            Inst::Trunc { val, to } => {
                self.emit_cast(out, node.result, "trunc", func, *val, *to, vals, dbg_id)
            }
            Inst::ZExt { val, to } => {
                self.emit_cast(out, node.result, "zext", func, *val, *to, vals, dbg_id)
            }
            Inst::SExt { val, to } => {
                self.emit_cast(out, node.result, "sext", func, *val, *to, vals, dbg_id)
            }
            Inst::FpCast { op, val, to } => self.emit_cast(
                out,
                node.result,
                fpcast_str(*op),
                func,
                *val,
                *to,
                vals,
                dbg_id,
            ),
            Inst::PtrToInt { val, to } => {
                self.emit_cast(out, node.result, "ptrtoint", func, *val, *to, vals, dbg_id)
            }
            Inst::IntToPtr { val, to } => {
                self.emit_cast(out, node.result, "inttoptr", func, *val, *to, vals, dbg_id)
            }
            Inst::BitCast { val, to } => {
                let from_id = self.val_ty_id(func, *val);
                if self.data.types.size_of(&self.target, from_id)
                    != self.data.types.size_of(&self.target, *to)
                {
                    return Err(backend_codegen_error(
                        "E-NATIVE-UNSUPPORTED-TYPE",
                        format!(
                            "BitCast size mismatch for target `{}` between t{} and t{}",
                            self.target.triple, from_id.0, to.0
                        ),
                        "ensure the module was verified for the emitted target triple",
                    ));
                }
                let from_ty = self.ty_str(from_id);
                let to_ty = self.ty_str(*to);
                if from_id == SsaTypeTable::PTR && self.data.types.is_int(*to) {
                    out.push_str("  ");
                    write_val(out, vals, node.result);
                    out.push_str(" = ptrtoint ptr ");
                    write_val(out, vals, *val);
                    out.push_str(" to ");
                    out.push_str(to_ty);
                    write_dbg(out, dbg_id);
                    out.push('\n');
                } else if self.data.types.is_int(from_id) && *to == SsaTypeTable::PTR {
                    out.push_str("  ");
                    write_val(out, vals, node.result);
                    out.push_str(" = inttoptr ");
                    out.push_str(from_ty);
                    out.push(' ');
                    write_val(out, vals, *val);
                    out.push_str(" to ptr");
                    write_dbg(out, dbg_id);
                    out.push('\n');
                } else if is_aggregate(&self.data.types, from_id)
                    || is_aggregate(&self.data.types, *to)
                {
                    let align = self
                        .effective_type_align(from_id)
                        .max(self.effective_type_align(*to));
                    let from_ty_s = from_ty.to_owned();
                    let to_ty_s = to_ty.to_owned();
                    let slot = self.next_tmp();
                    allocas.push_str("  ");
                    allocas.push_str(&slot);
                    allocas.push_str(" = alloca ");
                    allocas.push_str(&from_ty_s);
                    allocas.push_str(", align ");
                    push_u128(allocas, u128::from(align));
                    allocas.push('\n');
                    out.push_str("  store ");
                    out.push_str(&from_ty_s);
                    out.push(' ');
                    write_val(out, vals, *val);
                    out.push_str(", ptr ");
                    out.push_str(&slot);
                    out.push_str(", align ");
                    push_u128(out, u128::from(align));
                    write_dbg(out, dbg_id);
                    out.push('\n');
                    out.push_str("  ");
                    write_val(out, vals, node.result);
                    out.push_str(" = load ");
                    out.push_str(&to_ty_s);
                    out.push_str(", ptr ");
                    out.push_str(&slot);
                    out.push_str(", align ");
                    push_u128(out, u128::from(align));
                    write_dbg(out, dbg_id);
                    out.push('\n');
                } else {
                    if scalar_bit_width(&self.data.types, &self.target, from_id)
                        != scalar_bit_width(&self.data.types, &self.target, *to)
                    {
                        return Err(backend_codegen_error(
                            "E-NATIVE-UNSUPPORTED-INST",
                            format!(
                                "scalar BitCast bit-width mismatch between t{} and t{}",
                                from_id.0, to.0
                            ),
                            "use Trunc/ZExt/SExt for unequal-width integer casts",
                        ));
                    }
                    out.push_str("  ");
                    write_val(out, vals, node.result);
                    out.push_str(" = bitcast ");
                    out.push_str(from_ty);
                    out.push(' ');
                    write_val(out, vals, *val);
                    out.push_str(" to ");
                    out.push_str(to_ty);
                    write_dbg(out, dbg_id);
                    out.push('\n');
                }
            }
            Inst::Alloca { ty, align, count } => {
                let alloc_ty = self.ty_str(*ty);
                let eff_align = if *align > 0 {
                    *align
                } else {
                    self.data.types.align_of(&self.target, *ty).unwrap_or(1) as u32
                };
                if let Some(cnt) = count {
                    let cnt_ty = self.ty_str(self.val_ty_id(func, *cnt));
                    out.push_str("  ");
                    write_val(out, vals, node.result);
                    out.push_str(" = alloca ");
                    out.push_str(alloc_ty);
                    out.push_str(", ");
                    out.push_str(cnt_ty);
                    out.push(' ');
                    write_val(out, vals, *cnt);
                    out.push_str(", align ");
                    push_u32(out, eff_align);
                    write_dbg(out, dbg_id);
                    out.push('\n');
                } else {
                    // Omit body debug_loc on hoisted entry allocas so stepping doesn't jump to prologue.
                    allocas.push_str("  ");
                    write_val(allocas, vals, node.result);
                    allocas.push_str(" = alloca ");
                    allocas.push_str(alloc_ty);
                    allocas.push_str(", align ");
                    push_u32(allocas, eff_align);
                    allocas.push('\n');
                }
                if self.dwarf.is_some() && dbg_scope.is_some() {
                    let res = self.val_str(vals, node.result);
                    let (var_id, loc_id) = {
                        let dwarf = self.dwarf.as_mut().expect("dwarf");
                        let scope = dbg_scope.as_mut().expect("scope");
                        let var_id = dwarf.add_local_alloca(
                            scope,
                            &format!("v{}", node.result.0),
                            *ty,
                            node.debug_loc.as_ref(),
                            &self.data.types,
                            &self.target,
                        );
                        let loc_id = dwarf.location(scope, node.debug_loc.as_ref());
                        (var_id, loc_id)
                    };
                    self.insert_intrinsic(
                        "declare void @llvm.dbg.declare(metadata, metadata, metadata)",
                    );
                    let _ = writeln!(
                        out,
                        "  call void @llvm.dbg.declare(metadata ptr {res}, metadata !{var_id}, metadata !DIExpression()), !dbg !{loc_id}"
                    );
                }
            }
            Inst::Load {
                ptr,
                ty,
                align,
                volatile,
                atomic,
            } => {
                let lty = self.ty_str(*ty);
                let eff_align = effective_align(&self.data.types, &self.target, *ty, *align);
                out.push_str("  ");
                write_val(out, vals, node.result);
                if let Some(ord) = atomic {
                    out.push_str(" = load atomic");
                    if *volatile {
                        out.push_str(" volatile");
                    }
                    out.push(' ');
                    out.push_str(lty);
                    out.push_str(", ptr ");
                    write_val(out, vals, *ptr);
                    out.push(' ');
                    out.push_str(ordering_str(*ord));
                } else {
                    out.push_str(" = load");
                    if *volatile {
                        out.push_str(" volatile");
                    }
                    out.push(' ');
                    out.push_str(lty);
                    out.push_str(", ptr ");
                    write_val(out, vals, *ptr);
                }
                out.push_str(", align ");
                push_u32(out, eff_align);
                write_dbg(out, dbg_id);
                out.push('\n');
            }
            Inst::Store {
                ptr,
                val,
                align,
                volatile,
                atomic,
            } => {
                let vty_id = self.val_ty_id(func, *val);
                let vty = self.ty_str(vty_id);
                let eff_align = effective_align(&self.data.types, &self.target, vty_id, *align);
                if let Some(ord) = atomic {
                    out.push_str("  store atomic");
                    if *volatile {
                        out.push_str(" volatile");
                    }
                    out.push(' ');
                    out.push_str(vty);
                    out.push(' ');
                    write_val(out, vals, *val);
                    out.push_str(", ptr ");
                    write_val(out, vals, *ptr);
                    out.push(' ');
                    out.push_str(ordering_str(*ord));
                } else {
                    out.push_str("  store");
                    if *volatile {
                        out.push_str(" volatile");
                    }
                    out.push(' ');
                    out.push_str(vty);
                    out.push(' ');
                    write_val(out, vals, *val);
                    out.push_str(", ptr ");
                    write_val(out, vals, *ptr);
                }
                out.push_str(", align ");
                push_u32(out, eff_align);
                write_dbg(out, dbg_id);
                out.push('\n');
            }
            Inst::AtomicRmw {
                op,
                ptr,
                val,
                ordering,
            } => {
                let res = self.val_str(vals, node.result);
                let res_ty = self.ty_str(node.result_ty);
                let p = self.val_str(vals, *ptr);
                let v = self.val_str(vals, *val);
                let align = effective_align(&self.data.types, &self.target, node.result_ty, 0);
                let _ = writeln!(
                    out,
                    "  {res} = atomicrmw {} ptr {p}, {res_ty} {v} {}, align {align}{dbg}",
                    rmw_str(*op),
                    ordering_str(*ordering)
                );
            }
            Inst::CmpXchg {
                ptr,
                expected,
                new_val,
                success,
                failure,
            } => {
                let res = self.val_str(vals, node.result);
                let res_ty = self.ty_str(node.result_ty);
                let p = self.val_str(vals, *ptr);
                let e = self.val_str(vals, *expected);
                let nv = self.val_str(vals, *new_val);
                let ety_id = self.val_ty_id(func, *expected);
                let ety = self.ty_str(ety_id);
                let align = effective_align(&self.data.types, &self.target, ety_id, 0);
                let needs_wrap = self.struct_names.contains_key(&node.result_ty)
                    || matches!(
                        self.data.types.get(node.result_ty),
                        Some(SsaType::Struct { packed: true, .. })
                    );
                if needs_wrap {
                    let res_ty_s = res_ty.to_owned();
                    let ety_s = ety.to_owned();
                    let raw = self.next_tmp();
                    let v0 = self.next_tmp();
                    let v1 = self.next_tmp();
                    let tmp = self.next_tmp();
                    let _ = writeln!(
                        out,
                        "  {raw} = cmpxchg ptr {p}, {ety_s} {e}, {ety_s} {nv} {} {}, align {align}{dbg}",
                        ordering_str(*success),
                        ordering_str(*failure)
                    );
                    let _ = writeln!(out, "  {v0} = extractvalue {{ {ety_s}, i1 }} {raw}, 0{dbg}");
                    let _ = writeln!(out, "  {v1} = extractvalue {{ {ety_s}, i1 }} {raw}, 1{dbg}");
                    let _ = writeln!(
                        out,
                        "  {tmp} = insertvalue {res_ty_s} poison, {ety_s} {v0}, 0{dbg}"
                    );
                    let _ = writeln!(
                        out,
                        "  {res} = insertvalue {res_ty_s} {tmp}, i1 {v1}, 1{dbg}"
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "  {res} = cmpxchg ptr {p}, {ety} {e}, {ety} {nv} {} {}, align {align}{dbg}",
                        ordering_str(*success),
                        ordering_str(*failure)
                    );
                }
            }
            Inst::Fence { ordering } => {
                if *ordering == AtomicOrdering::Relaxed {
                    return Err(backend_codegen_error(
                        "E-NATIVE-UNSUPPORTED-INST",
                        "LLVM fence cannot use Relaxed ordering",
                        "use Acquire, Release, AcqRel, or SeqCst",
                    ));
                }
                let _ = writeln!(out, "  fence {}{dbg}", ordering_str(*ordering));
            }
            Inst::Gep {
                base,
                base_ty,
                indices,
            } => {
                let bty = self.ty_str(*base_ty);
                out.push_str("  ");
                write_val(out, vals, node.result);
                out.push_str(" = getelementptr ");
                out.push_str(bty);
                out.push_str(", ptr ");
                write_val(out, vals, *base);
                if matches!(indices.first(), Some(GepIndex::Field(_))) {
                    out.push_str(", i32 0");
                }
                for idx in indices {
                    out.push_str(", ");
                    match idx {
                        GepIndex::Field(f) => {
                            out.push_str("i32 ");
                            push_u32(out, *f);
                        }
                        GepIndex::Elem(v) => {
                            out.push_str(self.ty_str(self.val_ty_id(func, *v)));
                            out.push(' ');
                            write_val(out, vals, *v);
                        }
                    }
                }
                write_dbg(out, dbg_id);
                out.push('\n');
            }
            Inst::ExtractValue {
                agg,
                agg_ty,
                indices,
            } => {
                let aty = self.ty_str(*agg_ty);
                out.push_str("  ");
                write_val(out, vals, node.result);
                out.push_str(" = extractvalue ");
                out.push_str(aty);
                out.push(' ');
                write_val(out, vals, *agg);
                for &idx in indices {
                    out.push_str(", ");
                    push_u32(out, idx);
                }
                write_dbg(out, dbg_id);
                out.push('\n');
            }
            Inst::InsertValue {
                agg,
                agg_ty,
                val,
                indices,
            } => {
                let aty = self.ty_str(*agg_ty);
                let vty = self.ty_str(self.val_ty_id(func, *val));
                out.push_str("  ");
                write_val(out, vals, node.result);
                out.push_str(" = insertvalue ");
                out.push_str(aty);
                out.push(' ');
                write_val(out, vals, *agg);
                out.push_str(", ");
                out.push_str(vty);
                out.push(' ');
                write_val(out, vals, *val);
                for &idx in indices {
                    out.push_str(", ");
                    push_u32(out, idx);
                }
                write_dbg(out, dbg_id);
                out.push('\n');
            }
            Inst::Memcpy {
                dst,
                src,
                len,
                volatile,
                allow_overlap,
            } => {
                let ptr_bits = u16::from(self.target.pointer_width) * 8;
                let intrinsic = if *allow_overlap {
                    match ptr_bits {
                        64 => self.insert_intrinsic(
                            "declare void @llvm.memmove.p0.p0.i64(ptr writeonly, ptr readonly, i64, i1 immarg)",
                        ),
                        32 => self.insert_intrinsic(
                            "declare void @llvm.memmove.p0.p0.i32(ptr writeonly, ptr readonly, i32, i1 immarg)",
                        ),
                        _ => {
                            let decl = format!(
                                "declare void @llvm.memmove.p0.p0.i{ptr_bits}(ptr writeonly, ptr readonly, i{ptr_bits}, i1 immarg)"
                            );
                            self.insert_intrinsic(&decl);
                        }
                    }
                    "memmove"
                } else {
                    match ptr_bits {
                        64 => self.insert_intrinsic(
                            "declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly, ptr noalias readonly, i64, i1 immarg)",
                        ),
                        32 => self.insert_intrinsic(
                            "declare void @llvm.memcpy.p0.p0.i32(ptr noalias writeonly, ptr noalias readonly, i32, i1 immarg)",
                        ),
                        _ => {
                            let decl = format!(
                                "declare void @llvm.memcpy.p0.p0.i{ptr_bits}(ptr noalias writeonly, ptr noalias readonly, i{ptr_bits}, i1 immarg)"
                            );
                            self.insert_intrinsic(&decl);
                        }
                    }
                    "memcpy"
                };
                let coerced_len = self.coerce_int_width(out, func, *len, ptr_bits, vals, dbg_id);
                out.push_str("  call void @llvm.");
                out.push_str(intrinsic);
                out.push_str(".p0.p0.i");
                push_u32(out, u32::from(ptr_bits));
                out.push_str("(ptr ");
                write_val(out, vals, *dst);
                out.push_str(", ptr ");
                write_val(out, vals, *src);
                out.push_str(", i");
                push_u32(out, u32::from(ptr_bits));
                out.push(' ');
                match coerced_len.as_deref() {
                    Some(tmp) => out.push_str(tmp),
                    None => write_val(out, vals, *len),
                }
                out.push_str(if *volatile {
                    ", i1 true)"
                } else {
                    ", i1 false)"
                });
                write_dbg(out, dbg_id);
                out.push('\n');
            }
            Inst::Memset {
                dst,
                val,
                len,
                volatile,
            } => {
                let ptr_bits = u16::from(self.target.pointer_width) * 8;
                match ptr_bits {
                    64 => self.insert_intrinsic(
                        "declare void @llvm.memset.p0.i64(ptr writeonly, i8, i64, i1 immarg)",
                    ),
                    32 => self.insert_intrinsic(
                        "declare void @llvm.memset.p0.i32(ptr writeonly, i8, i32, i1 immarg)",
                    ),
                    _ => {
                        let decl = format!(
                            "declare void @llvm.memset.p0.i{ptr_bits}(ptr writeonly, i8, i{ptr_bits}, i1 immarg)"
                        );
                        self.insert_intrinsic(&decl);
                    }
                }
                let coerced_len = self.coerce_int_width(out, func, *len, ptr_bits, vals, dbg_id);
                out.push_str("  call void @llvm.memset.p0.i");
                push_u32(out, u32::from(ptr_bits));
                out.push_str("(ptr ");
                write_val(out, vals, *dst);
                out.push_str(", i8 ");
                write_val(out, vals, *val);
                out.push_str(", i");
                push_u32(out, u32::from(ptr_bits));
                out.push(' ');
                match coerced_len.as_deref() {
                    Some(tmp) => out.push_str(tmp),
                    None => write_val(out, vals, *len),
                }
                out.push_str(if *volatile {
                    ", i1 true)"
                } else {
                    ", i1 false)"
                });
                write_dbg(out, dbg_id);
                out.push('\n');
            }
            Inst::Call { callee, args } => {
                let Some(target_fn) = self.data.functions.get(callee.0) else {
                    return Err(backend_codegen_error(
                        "E-NATIVE-UNSUPPORTED-INST",
                        format!("dangling callee f{}", callee.0),
                        "ensure the module passed verify_ssa",
                    ));
                };
                let ptys: Vec<TypeId> = target_fn.params.iter().map(|p| p.ty).collect();
                let paligns: Vec<Option<u32>> =
                    target_fn.params.iter().map(|p| p.byval_align).collect();
                let sig = self.classify_fn_sig(
                    target_fn.calling_conv,
                    &ptys,
                    &paligns,
                    target_fn.ret_ty,
                    target_fn.variadic,
                )?;
                let callee_name = llvm_global_name(&target_fn.name);
                self.emit_call_site(
                    out,
                    allocas,
                    func,
                    target_fn.calling_conv,
                    &sig,
                    &callee_name,
                    args,
                    node.result,
                    node.result_ty,
                    vals,
                    dbg,
                )?;
            }
            Inst::CallIndirect { callee, sig, args } => {
                let Some(SsaType::Func {
                    params,
                    ret,
                    variadic,
                }) = self.data.types.get(*sig)
                else {
                    return Err(backend_codegen_error(
                        "E-NATIVE-UNSUPPORTED-TYPE",
                        format!("CallIndirect signature t{} is not a Func type", sig.0),
                        "ensure the module passed verify_ssa",
                    ));
                };
                let fn_sig = self.classify_fn_sig(CallingConv::C, params, &[], *ret, *variadic)?;
                let callee_val = self.val_str(vals, *callee);
                self.emit_call_site(
                    out,
                    allocas,
                    func,
                    CallingConv::C,
                    &fn_sig,
                    &callee_val,
                    args,
                    node.result,
                    node.result_ty,
                    vals,
                    dbg,
                )?;
            }
            Inst::Phi { incoming } => {
                let res_ty = self.ty_str(node.result_ty);
                out.push_str("  ");
                write_val(out, vals, node.result);
                out.push_str(" = phi ");
                out.push_str(res_ty);
                out.push(' ');
                let mut first = true;
                for &(pred, v) in incoming {
                    let count = func
                        .blocks
                        .get(pred.0)
                        .map(|b| term_emitted_edge_count(&b.term, cur_bb))
                        .filter(|&c| c > 0)
                        .unwrap_or(1);
                    for _ in 0..count {
                        if !first {
                            out.push_str(", ");
                        }
                        first = false;
                        out.push_str("[ ");
                        write_val(out, vals, v);
                        out.push_str(", %b");
                        push_u32(out, pred.0);
                        out.push_str(" ]");
                    }
                }
                write_dbg(out, dbg_id);
                out.push('\n');
            }
            Inst::VaCtl { op, ap, src } => {
                let ap_v = self.val_str(vals, *ap);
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
            }
            Inst::VaArg { ap, ty } => {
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
                                let _ = writeln!(
                                    out,
                                    "  {ovf_p} = getelementptr i8, ptr {ap_v}, i64 8{dbg}"
                                );
                                let _ =
                                    writeln!(out, "  {ovf} = load ptr, ptr {ovf_p}, align 8{dbg}");
                                let _ = writeln!(out, "  {ovf_i} = ptrtoint ptr {ovf} to i64{dbg}");
                                let _ = writeln!(out, "  {ovf_a} = add i64 {ovf_i}, 15{dbg}");
                                let _ = writeln!(out, "  {ovf_m} = and i64 {ovf_a}, -16{dbg}");
                                let _ =
                                    writeln!(out, "  {aligned} = inttoptr i64 {ovf_m} to ptr{dbg}");
                                let _ = writeln!(
                                    out,
                                    "  {next_ovf} = getelementptr i8, ptr {aligned}, i64 16{dbg}"
                                );
                                let _ = writeln!(
                                    out,
                                    "  store ptr {next_ovf}, ptr {ovf_p}, align 8{dbg}"
                                );
                                let _ = writeln!(
                                    out,
                                    "  {res} = load {arg_ty}, ptr {aligned}, align 16{dbg}"
                                );
                            }
                            Some(SsaType::Float(_)) => {
                                self.va_arg_fp_helper = true;
                                let vp = self.next_tmp();
                                let _ = writeln!(
                                    out,
                                    "  {vp} = call ptr @__utiny_va_arg_x86_64_fp(ptr {ap_v}, i64 8, i64 8){dbg}"
                                );
                                let _ = writeln!(
                                    out,
                                    "  {res} = load {arg_ty}, ptr {vp}, align 1{dbg}"
                                );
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
                                let _ = writeln!(
                                    out,
                                    "  {res} = load {arg_ty}, ptr {slot}, align 16{dbg}"
                                );
                            }
                            _ => {
                                self.va_arg_gp_helper = true;
                                let vp = self.next_tmp();
                                let _ = writeln!(
                                    out,
                                    "  {vp} = call ptr @__utiny_va_arg_x86_64_gp(ptr {ap_v}, i64 8, i64 8){dbg}"
                                );
                                let _ = writeln!(
                                    out,
                                    "  {res} = load {arg_ty}, ptr {vp}, align 1{dbg}"
                                );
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
                        let _ =
                            writeln!(out, "  {res} = load {arg_ty}, ptr {slot}, align {al}{dbg}");
                    } else if aapcs64_linux {
                        let layout_opt = flatten_ssa_layout(
                            &self.data.types,
                            &self.data.abi_layouts,
                            &self.target,
                            *ty,
                        );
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
                                let _ = writeln!(
                                    out,
                                    "  {res} = load {arg_ty}, ptr {slot}, align {al}{dbg}"
                                );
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
                                let _ = writeln!(
                                    out,
                                    "  {res} = load {arg_ty}, ptr {slot}, align {al}{dbg}"
                                );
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
                                let _ = writeln!(
                                    out,
                                    "  {res} = load {arg_ty}, ptr {ind}, align {al}{dbg}"
                                );
                            }
                        }
                    } else if sysv_x64 {
                        let eff_al = al.max(8);
                        let layout_opt = flatten_ssa_layout(
                            &self.data.types,
                            &self.data.abi_layouts,
                            &self.target,
                            *ty,
                        );
                        let mode = layout_opt
                            .as_ref()
                            .and_then(|layout| classify_aggregate(&self.target, layout).ok())
                            .map(|plan| plan.mode)
                            .unwrap_or(ArgPassMode::Indirect);
                        match mode {
                            ArgPassMode::Direct(classes)
                                if classes == [AbiClass::Integer]
                                    || classes == [AbiClass::Float] =>
                            {
                                self.intrinsics.insert(
                                    "declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly, ptr noalias readonly, i64, i1 immarg)"
                                        .to_owned(),
                                );
                                let dst_off = layout_opt
                                    .as_ref()
                                    .and_then(|layout| {
                                        direct_chunks(
                                            CcId::Sysv64,
                                            sz,
                                            &classes,
                                            &layout.fields,
                                            false,
                                        )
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
                                let _ = writeln!(
                                    out,
                                    "  {res} = load {arg_ty}, ptr {slot}, align {al}{dbg}"
                                );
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
                                let _ = writeln!(
                                    out,
                                    "  {res} = load {arg_ty}, ptr {slot}, align {al}{dbg}"
                                );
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
                                    let _ = writeln!(
                                        out,
                                        "  {ovf} = load ptr, ptr {ovf_p}, align 8{dbg}"
                                    );
                                    let _ =
                                        writeln!(out, "  {ovf_i} = ptrtoint ptr {ovf} to i64{dbg}");
                                    let _ = writeln!(
                                        out,
                                        "  {ovf_a} = add i64 {ovf_i}, {}{dbg}",
                                        eff_al - 1
                                    );
                                    let _ = writeln!(
                                        out,
                                        "  {ovf_m} = and i64 {ovf_a}, -{eff_al}{dbg}"
                                    );
                                    let _ = writeln!(
                                        out,
                                        "  {aligned} = inttoptr i64 {ovf_m} to ptr{dbg}"
                                    );
                                    aligned
                                } else {
                                    let _ = writeln!(
                                        out,
                                        "  {ovf_p} = getelementptr i8, ptr {ap_v}, i64 8{dbg}"
                                    );
                                    let _ = writeln!(
                                        out,
                                        "  {ovf} = load ptr, ptr {ovf_p}, align 8{dbg}"
                                    );
                                    ovf
                                };
                                let next_ovf = self.next_tmp();
                                let _ = writeln!(
                                    out,
                                    "  {next_ovf} = getelementptr i8, ptr {src}, i64 {step}{dbg}"
                                );
                                let _ = writeln!(
                                    out,
                                    "  store ptr {next_ovf}, ptr {ovf_p}, align 8{dbg}"
                                );
                                let _ = writeln!(
                                    out,
                                    "  {res} = load {arg_ty}, ptr {src}, align {al}{dbg}"
                                );
                            }
                        }
                    } else if sz <= 8 {
                        let slot_al = al.max(8);
                        let slot = self.next_tmp();
                        let raw = self.next_tmp();
                        let _ = writeln!(allocas, "  {slot} = alloca i64, align {slot_al}");
                        let _ = writeln!(out, "  {raw} = va_arg ptr {ap_v}, i64{dbg}");
                        let _ = writeln!(out, "  store i64 {raw}, ptr {slot}, align 8{dbg}");
                        let _ =
                            writeln!(out, "  {res} = load {arg_ty}, ptr {slot}, align {al}{dbg}");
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
                        let _ =
                            writeln!(out, "  {res} = load {arg_ty}, ptr {slot}, align {al}{dbg}");
                    }
                }
            }
            Inst::InlineAsm(asm) => {
                let res_ty = self.ty_str(node.result_ty);
                let assign = if node.result_ty == SsaTypeTable::VOID {
                    String::new()
                } else {
                    format!("{} = ", self.val_str(vals, node.result))
                };
                let expr = self.format_inline_asm(asm, vals);
                let _ = writeln!(out, "  {assign}call {res_ty} {expr}{dbg}");
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_call_arg(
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
    fn emit_call_site(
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

    #[allow(clippy::too_many_arguments)]
    fn emit_term(
        &mut self,
        out: &mut String,
        allocas: &mut String,
        func: &SsaFunction,
        ret_abi: &RetAbi,
        term: &Term,
        vals: &[Option<ValRepr>],
        dbg_scope: Option<&DebugFnScope>,
    ) -> DiagnosticResult<()> {
        let dbg_id = self.dbg_loc_id(dbg_scope, None);
        let dbg = DbgSuffix(dbg_id);
        match term {
            Term::Br(bb) => {
                out.push_str("  br label %b");
                push_u32(out, bb.0);
                write_dbg(out, dbg_id);
                out.push('\n');
            }
            Term::CondBr {
                cond,
                then_bb,
                else_bb,
            } => {
                out.push_str("  br i1 ");
                write_val(out, vals, *cond);
                out.push_str(", label %b");
                push_u32(out, then_bb.0);
                out.push_str(", label %b");
                push_u32(out, else_bb.0);
                write_dbg(out, dbg_id);
                out.push('\n');
            }
            Term::Switch {
                scrutinee,
                default_bb,
                cases,
            } => {
                let st = self.ty_str(self.val_ty_id(func, *scrutinee));
                out.push_str("  switch ");
                out.push_str(st);
                out.push(' ');
                write_val(out, vals, *scrutinee);
                out.push_str(", label %b");
                push_u32(out, default_bb.0);
                out.push_str(" [");
                for &(val, bb) in cases {
                    if bb == *default_bb {
                        continue;
                    }
                    out.push(' ');
                    out.push_str(st);
                    out.push(' ');
                    push_u128(out, val);
                    out.push_str(", label %b");
                    push_u32(out, bb.0);
                }
                out.push_str(" ]");
                write_dbg(out, dbg_id);
                out.push('\n');
            }
            Term::CallBr {
                asm,
                ret_ty,
                result,
                normal,
                indirect,
            } => {
                let rty = self.ty_str(*ret_ty);
                let assign = if *ret_ty == SsaTypeTable::VOID {
                    String::new()
                } else {
                    format!("{} = ", self.val_str(vals, *result))
                };
                let expr = self.format_inline_asm(asm, vals);
                let ind: Vec<String> = indirect
                    .iter()
                    .map(|b: &BlockId| format!("label %b{}", b.0))
                    .collect();
                let _ = writeln!(
                    out,
                    "  {assign}callbr {rty} {expr} to label %b{} [{}]{dbg}",
                    normal.0,
                    ind.join(", ")
                );
            }
            Term::Ret(None) => {
                out.push_str("  ret void");
                write_dbg(out, dbg_id);
                out.push('\n');
            }
            Term::Ret(Some(val)) => {
                let vty_id = self.val_ty_id(func, *val);
                let align = self.effective_type_align(vty_id);
                match ret_abi {
                    RetAbi::Void | RetAbi::Empty => {
                        out.push_str("  ret void");
                        write_dbg(out, dbg_id);
                        out.push('\n');
                    }
                    RetAbi::Direct { llvm_ty } => {
                        out.push_str("  ret ");
                        out.push_str(llvm_ty);
                        out.push(' ');
                        write_val(out, vals, *val);
                        write_dbg(out, dbg_id);
                        out.push('\n');
                    }
                    RetAbi::Indirect {
                        agg_llvm,
                        align: s_align,
                    } => {
                        let v = self.val_str(vals, *val);
                        let _ = writeln!(
                            out,
                            "  store {agg_llvm} {v}, ptr %__sret, align {s_align}{dbg}"
                        );
                        out.push_str("  ret void");
                        write_dbg(out, dbg_id);
                        out.push('\n');
                    }
                    RetAbi::DirectScalar { llvm_ty } | RetAbi::Hfa { llvm_ty } => {
                        let v = self.val_str(vals, *val);
                        let slot = self.next_tmp();
                        let vty = self.ty_str(vty_id);
                        let _ = writeln!(allocas, "  {slot} = alloca {vty}, align {align}");
                        let _ = writeln!(out, "  store {vty} {v}, ptr {slot}, align {align}{dbg}");
                        let loaded = self.next_tmp();
                        let _ =
                            writeln!(out, "  {loaded} = load {llvm_ty}, ptr {slot}, align 1{dbg}");
                        let _ = writeln!(out, "  ret {llvm_ty} {loaded}{dbg}");
                    }
                    RetAbi::Split {
                        chunks,
                        ret_llvm,
                        buf_bytes,
                        agg_size,
                    } => {
                        let v = self.val_str(vals, *val);
                        let slot = self.next_tmp();
                        let vty = self.ty_str(vty_id);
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
                            let _ = writeln!(allocas, "  {slot} = alloca {vty}, align {align}");
                        }
                        let _ = writeln!(out, "  store {vty} {v}, ptr {slot}, align {align}{dbg}");
                        let mut loaded_chunks = Vec::with_capacity(chunks.len());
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
                            let _ = writeln!(
                                out,
                                "  {loaded} = load {cty}, ptr {ptr_tmp}, align 1{dbg}"
                            );
                            loaded_chunks.push((cty.as_str(), loaded));
                        }
                        if loaded_chunks.len() == 1 {
                            let (cty, lv) = &loaded_chunks[0];
                            let _ = writeln!(out, "  ret {cty} {lv}{dbg}");
                        } else {
                            let mut acc = "poison".to_owned();
                            for (ci, (cty, lv)) in loaded_chunks.iter().enumerate() {
                                let next = self.next_tmp();
                                let _ = writeln!(
                                    out,
                                    "  {next} = insertvalue {ret_llvm} {acc}, {cty} {lv}, {ci}{dbg}"
                                );
                                acc = next;
                            }
                            let _ = writeln!(out, "  ret {ret_llvm} {acc}{dbg}");
                        }
                    }
                }
            }
            Term::Unreachable => {
                out.push_str("  unreachable");
                write_dbg(out, dbg_id);
                out.push('\n');
            }
            Term::Trap(code) => {
                let _ = code_label(*code);
                self.insert_intrinsic("declare void @llvm.trap()");
                let _ = writeln!(out, "  call void @llvm.trap(){dbg}");
                out.push_str("  unreachable");
                write_dbg(out, dbg_id);
                out.push('\n');
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_cast(
        &self,
        out: &mut String,
        res: ValueId,
        op: &str,
        func: &SsaFunction,
        val: ValueId,
        to: TypeId,
        vals: &[Option<ValRepr>],
        dbg_id: Option<u32>,
    ) {
        let from_ty = self.ty_str(self.val_ty_id(func, val));
        let to_ty = self.ty_str(to);
        out.push_str("  ");
        write_val(out, vals, res);
        out.push_str(" = ");
        out.push_str(op);
        out.push(' ');
        out.push_str(from_ty);
        out.push(' ');
        write_val(out, vals, val);
        out.push_str(" to ");
        out.push_str(to_ty);
        write_dbg(out, dbg_id);
        out.push('\n');
    }

    fn coerce_int_width(
        &mut self,
        out: &mut String,
        func: &SsaFunction,
        val: ValueId,
        target_bits: u16,
        vals: &[Option<ValRepr>],
        dbg_id: Option<u32>,
    ) -> Option<String> {
        let cur_bits = self
            .data
            .types
            .int_bits(self.val_ty_id(func, val))
            .unwrap_or(target_bits);
        if cur_bits == target_bits {
            return None;
        }
        let tmp = self.next_tmp();
        let op = if cur_bits < target_bits {
            "zext"
        } else {
            "trunc"
        };
        out.push_str("  ");
        out.push_str(&tmp);
        out.push_str(" = ");
        out.push_str(op);
        out.push_str(" i");
        push_u32(out, u32::from(cur_bits));
        out.push(' ');
        write_val(out, vals, val);
        out.push_str(" to i");
        push_u32(out, u32::from(target_bits));
        write_dbg(out, dbg_id);
        out.push('\n');
        Some(tmp)
    }

    fn format_inline_asm(&self, asm: &InlineAsmPayload, vals: &[Option<ValRepr>]) -> String {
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

fn term_emitted_edge_count(term: &Term, target: BlockId) -> usize {
    match term {
        Term::Br(b) => usize::from(*b == target),
        Term::CondBr {
            then_bb, else_bb, ..
        } => usize::from(*then_bb == target) + usize::from(*else_bb == target),
        Term::Switch {
            default_bb, cases, ..
        } => {
            usize::from(*default_bb == target)
                + cases
                    .iter()
                    .filter(|&&(_, bb)| bb != *default_bb && bb == target)
                    .count()
        }
        Term::CallBr {
            normal, indirect, ..
        } => usize::from(*normal == target) + indirect.iter().filter(|&&b| b == target).count(),
        Term::Ret(_) | Term::Trap(_) | Term::Unreachable => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::DbgSuffix;

    #[test]
    fn test_v2_w7_p2_dbg_suffix_display() {
        assert_eq!(DbgSuffix(None).to_string(), "");
        assert_eq!(DbgSuffix(Some(42)).to_string(), ", !dbg !42");
    }
}

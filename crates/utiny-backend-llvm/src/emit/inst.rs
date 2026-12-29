//! LLVM 18 function declaration, body, instruction, call-site, terminator, and inline-asm emission.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use utiny_abi::{AbiClass, ArgPassMode, CcId, ScalarAbiKind, classify_aggregate};
use utiny_base::diagnostic::DiagnosticResult;
use utiny_ir::ssa::arena::{BlockId, FuncId, SymbolRef, TypeId, ValueId};
use utiny_ir::ssa::inst::{
    AsmDialect, AtomicOrdering, CallingConv, GepIndex, InlineAsmPayload, Inst, InstNode, Linkage,
    Term, UnaryOp, VaOp,
};
use utiny_ir::ssa::module::SsaFunction;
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
    mask_bits, ordering_str, rmw_str, scalar_bit_width, sext_bits,
};
use crate::spi::backend_codegen_error;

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
            let _ = writeln!(out, "declare ptr @{}(i32 immarg)", func.name);
            let _ = writeln!(out);
            return Ok(());
        }
        if func.name == "llvm.stacksave.p0" {
            let _ = writeln!(out, "declare ptr @llvm.stacksave.p0()");
            let _ = writeln!(out);
            return Ok(());
        }
        if func.name == "llvm.stackrestore.p0" {
            let _ = writeln!(out, "declare void @llvm.stackrestore.p0(ptr)");
            let _ = writeln!(out);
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
        let _ = writeln!(
            out,
            "declare {link}{dso}{vis}{cc}{ret} {}({params}){nr}",
            llvm_global_name(&func.name)
        );
        let _ = writeln!(out);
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
        let raw_param_names: Vec<String> =
            (0..func.params.len()).map(|i| format!("%__p{i}")).collect();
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
            "define {link}{dso}{vis}{cc}{ret} {}({params}){san}{nr}{sec}{dbg_attr} {{",
            llvm_global_name(&func.name)
        );

        let cfg = SsaCfg::build(func);
        let mut value_repr: BTreeMap<ValueId, String> = BTreeMap::new();
        let mut const_ints: BTreeMap<ValueId, (u32, u128)> = BTreeMap::new();
        self.cur_const_exprs.clear();
        let mut allocas = String::new();
        let mut entry_prologue = String::new();

        // Pre-populate constant value representations and empty-aggregate call results.
        for (_, block) in func.blocks.iter() {
            for node in &block.insts {
                match &node.inst {
                    Inst::ConstInt { ty, value } => {
                        let repr = format!("{value}");
                        value_repr.insert(node.result, repr.clone());
                        self.cur_const_exprs.insert(node.result, repr);
                        if let Some(SsaType::Int { bits }) = self.data.types.get(*ty) {
                            const_ints.insert(node.result, (u32::from(*bits), *value));
                        }
                    }
                    Inst::ConstFloat { ty, bits } => {
                        value_repr.insert(
                            node.result,
                            format_float_const(&self.data.types, *ty, *bits),
                        );
                    }
                    Inst::ConstNull => {
                        value_repr.insert(node.result, "null".to_owned());
                        self.cur_const_exprs.insert(node.result, "null".to_owned());
                    }
                    Inst::ConstAddr { sym } => {
                        let repr = self.sym_name(*sym);
                        value_repr.insert(node.result, repr.clone());
                        self.cur_const_exprs.insert(node.result, repr);
                    }
                    other if self.call_returns_empty_agg(other, node.result_ty) => {
                        value_repr.insert(node.result, "zeroinitializer".to_owned());
                    }
                    _ => {}
                }
            }
        }
        // Fold derived constant expressions (GEPs and scalar casts) for inline asm immediates.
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
                            if let (Some(&(from_bits, raw)), Some(SsaType::Int { bits: to_bits })) =
                                (const_ints.get(val), self.data.types.get(*to))
                            {
                                let v = mask_bits(raw, from_bits);
                                const_ints.insert(node.result, (u32::from(*to_bits), v));
                                Some(format!("{v}"))
                            } else {
                                None
                            }
                        }
                        Inst::SExt { val, to } => {
                            if let (Some(&(from_bits, raw)), Some(SsaType::Int { bits: to_bits })) =
                                (const_ints.get(val), self.data.types.get(*to))
                            {
                                let v = mask_bits(sext_bits(raw, from_bits), u32::from(*to_bits));
                                const_ints.insert(node.result, (u32::from(*to_bits), v));
                                Some(format!("{v}"))
                            } else {
                                None
                            }
                        }
                        Inst::Trunc { val, to } => {
                            if let (Some(&(_, raw)), Some(SsaType::Int { bits: to_bits })) =
                                (const_ints.get(val), self.data.types.get(*to))
                            {
                                let v = mask_bits(raw, u32::from(*to_bits));
                                const_ints.insert(node.result, (u32::from(*to_bits), v));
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

        // Unmarshal incoming ABI parameters into SSA value representations.
        for (idx, param) in func.params.iter().enumerate() {
            let pabi = &sig.params[idx];
            let ssa_ty = self.ty_str(param.ty);
            let align = self.effective_type_align(param.ty);
            match pabi {
                ParamAbi::Direct { .. } => {
                    value_repr.insert(param.value, raw_param_names[idx].clone());
                }
                ParamAbi::Empty => {
                    value_repr.insert(param.value, "zeroinitializer".to_owned());
                }
                ParamAbi::Indirect { align: p_align, .. } => {
                    let v = format!("%v{}", param.value.0);
                    let eff_align = (*p_align).max(align);
                    let _ = writeln!(
                        entry_prologue,
                        "  {v} = load {ssa_ty}, ptr {}, align {eff_align}",
                        raw_param_names[idx]
                    );
                    value_repr.insert(param.value, v);
                }
                ParamAbi::DirectScalar { llvm_ty } | ParamAbi::Hfa { llvm_ty } => {
                    let slot = self.next_tmp();
                    let _ = writeln!(allocas, "  {slot} = alloca {ssa_ty}, align {align}");
                    let _ = writeln!(
                        entry_prologue,
                        "  store {llvm_ty} {}, ptr {slot}, align 1",
                        raw_param_names[idx]
                    );
                    let v = format!("%v{}", param.value.0);
                    let _ = writeln!(
                        entry_prologue,
                        "  {v} = load {ssa_ty}, ptr {slot}, align {align}"
                    );
                    value_repr.insert(param.value, v);
                }
                ParamAbi::Split {
                    chunks,
                    buf_bytes,
                    agg_size,
                } => {
                    let slot = self.next_tmp();
                    if buf_bytes > agg_size {
                        let slot_align = align.max(8);
                        let _ = writeln!(
                            allocas,
                            "  {slot} = alloca [{buf_bytes} x i8], align {slot_align}"
                        );
                    } else {
                        let _ = writeln!(allocas, "  {slot} = alloca {ssa_ty}, align {align}");
                    }
                    for (ci, (off, cty)) in chunks.iter().enumerate() {
                        let ptr_tmp = if *off == 0 {
                            slot.clone()
                        } else {
                            let gep = self.next_tmp();
                            let _ = writeln!(
                                entry_prologue,
                                "  {gep} = getelementptr i8, ptr {slot}, i64 {off}"
                            );
                            gep
                        };
                        let _ = writeln!(
                            entry_prologue,
                            "  store {cty} {}_c{ci}, ptr {ptr_tmp}, align 1",
                            raw_param_names[idx]
                        );
                    }
                    let v = format!("%v{}", param.value.0);
                    let _ = writeln!(
                        entry_prologue,
                        "  {v} = load {ssa_ty}, ptr {slot}, align {align}"
                    );
                    value_repr.insert(param.value, v);
                }
            }
        }

        let mut dbg_scope = dbg_scope;
        if let (Some(dwarf), Some(scope)) = (self.dwarf.as_mut(), dbg_scope.as_ref()) {
            let entry_loc = dwarf.location(scope, None);
            for (idx, var_id) in &scope.param_vars {
                let param = &func.params[*idx];
                if let Some(repr) = value_repr.get(&param.value) {
                    self.intrinsics.insert(
                        "declare void @llvm.dbg.value(metadata, metadata, metadata)".to_owned(),
                    );
                    let pty = self.ty_str(param.ty);
                    let _ = writeln!(
                        entry_prologue,
                        "  call void @llvm.dbg.value(metadata {pty} {repr}, metadata !{var_id}, metadata !DIExpression()), !dbg !{entry_loc}"
                    );
                }
            }
        }

        // Map all remaining non-constant instruction and CallBr results ahead of block emission.
        for (_, block) in func.blocks.iter() {
            for node in &block.insts {
                if !value_repr.contains_key(&node.result) && node.result_ty != SsaTypeTable::VOID {
                    value_repr.insert(node.result, format!("%v{}", node.result.0));
                }
            }
            if let Term::CallBr { result, ret_ty, .. } = &block.term {
                if *ret_ty != SsaTypeTable::VOID {
                    value_repr.insert(*result, format!("%v{}", result.0));
                }
            }
        }

        let mut blocks_out = String::new();
        let mut alloca_insert_pos: Option<usize> = None;
        for (rpo_idx, &bb) in cfg.rpo.iter().enumerate() {
            let Some(block) = func.blocks.get(bb.0) else {
                continue;
            };
            let _ = writeln!(blocks_out, "b{}:", bb.0);
            let mut phis_out = String::new();
            let mut body_out = String::new();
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
                        node,
                        &value_repr,
                        &mut dbg_scope,
                    )?;
                } else {
                    self.emit_inst(
                        &mut body_out,
                        &mut allocas,
                        func,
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
            blocks_out.insert_str(pos, &allocas);
        }
        out.push_str(&blocks_out);
        let _ = writeln!(out, "}}");
        let _ = writeln!(out);

        if let (Some(dwarf), Some(scope)) = (self.dwarf.as_mut(), dbg_scope) {
            dwarf.finish_function(scope);
        }
        Ok(())
    }

    fn val_str(&self, map: &BTreeMap<ValueId, String>, val: ValueId) -> String {
        map.get(&val)
            .cloned()
            .unwrap_or_else(|| format!("%v{}", val.0))
    }

    fn val_ty_id(&self, func: &SsaFunction, val: ValueId) -> TypeId {
        func.values
            .get(val.0)
            .map(|d| d.ty)
            .unwrap_or(SsaTypeTable::VOID)
    }

    fn dbg_suffix(
        &mut self,
        scope: Option<&DebugFnScope>,
        loc: Option<&utiny_ir::ssa::inst::DebugLoc>,
    ) -> String {
        match (self.dwarf.as_mut(), scope) {
            (Some(dwarf), Some(s)) => {
                let id = dwarf.location(s, loc);
                format!(", !dbg !{id}")
            }
            _ => String::new(),
        }
    }

    fn emit_inst(
        &mut self,
        out: &mut String,
        allocas: &mut String,
        func: &SsaFunction,
        node: &InstNode,
        vals: &BTreeMap<ValueId, String>,
        dbg_scope: &mut Option<DebugFnScope>,
    ) -> DiagnosticResult<()> {
        let res = self.val_str(vals, node.result);
        let res_ty = self.ty_str(node.result_ty);
        let dbg = self.dbg_suffix(dbg_scope.as_ref(), node.debug_loc.as_ref());

        match &node.inst {
            Inst::ConstInt { .. }
            | Inst::ConstFloat { .. }
            | Inst::ConstNull
            | Inst::ConstAddr { .. } => {}
            Inst::BinOp { op, lhs, rhs } => {
                let op_str = binop_str(*op);
                let l = self.val_str(vals, *lhs);
                let r = self.val_str(vals, *rhs);
                let _ = writeln!(out, "  {res} = {op_str} {res_ty} {l}, {r}{dbg}");
            }
            Inst::UnaryOp { op, operand } => {
                let v = self.val_str(vals, *operand);
                match op {
                    UnaryOp::FNeg => {
                        let _ = writeln!(out, "  {res} = fneg {res_ty} {v}{dbg}");
                    }
                    UnaryOp::BitNot => {
                        let _ = writeln!(out, "  {res} = xor {res_ty} {v}, -1{dbg}");
                    }
                }
            }
            Inst::ICmp { pred, lhs, rhs } => {
                let ty = self.ty_str(self.val_ty_id(func, *lhs));
                let l = self.val_str(vals, *lhs);
                let r = self.val_str(vals, *rhs);
                let _ = writeln!(out, "  {res} = icmp {} {ty} {l}, {r}{dbg}", icmp_str(*pred));
            }
            Inst::FCmp { pred, lhs, rhs } => {
                let ty = self.ty_str(self.val_ty_id(func, *lhs));
                let l = self.val_str(vals, *lhs);
                let r = self.val_str(vals, *rhs);
                let _ = writeln!(out, "  {res} = fcmp {} {ty} {l}, {r}{dbg}", fcmp_str(*pred));
            }
            Inst::Select {
                cond,
                then_val,
                else_val,
            } => {
                let c = self.val_str(vals, *cond);
                let tv = self.val_str(vals, *then_val);
                let ev = self.val_str(vals, *else_val);
                let _ = writeln!(
                    out,
                    "  {res} = select i1 {c}, {res_ty} {tv}, {res_ty} {ev}{dbg}"
                );
            }
            Inst::Trunc { val, to } => {
                self.emit_cast(out, &res, "trunc", func, *val, *to, vals, &dbg)
            }
            Inst::ZExt { val, to } => {
                self.emit_cast(out, &res, "zext", func, *val, *to, vals, &dbg)
            }
            Inst::SExt { val, to } => {
                self.emit_cast(out, &res, "sext", func, *val, *to, vals, &dbg)
            }
            Inst::FpCast { op, val, to } => {
                self.emit_cast(out, &res, fpcast_str(*op), func, *val, *to, vals, &dbg)
            }
            Inst::PtrToInt { val, to } => {
                self.emit_cast(out, &res, "ptrtoint", func, *val, *to, vals, &dbg)
            }
            Inst::IntToPtr { val, to } => {
                self.emit_cast(out, &res, "inttoptr", func, *val, *to, vals, &dbg)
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
                let v = self.val_str(vals, *val);
                if from_id == SsaTypeTable::PTR && self.data.types.is_int(*to) {
                    let _ = writeln!(out, "  {res} = ptrtoint ptr {v} to {to_ty}{dbg}");
                } else if self.data.types.is_int(from_id) && *to == SsaTypeTable::PTR {
                    let _ = writeln!(out, "  {res} = inttoptr {from_ty} {v} to ptr{dbg}");
                } else if is_aggregate(&self.data.types, from_id)
                    || is_aggregate(&self.data.types, *to)
                {
                    let align = self
                        .effective_type_align(from_id)
                        .max(self.effective_type_align(*to));
                    let slot = self.next_tmp();
                    let _ = writeln!(allocas, "  {slot} = alloca {from_ty}, align {align}");
                    let _ = writeln!(out, "  store {from_ty} {v}, ptr {slot}, align {align}{dbg}");
                    let _ = writeln!(
                        out,
                        "  {res} = load {to_ty}, ptr {slot}, align {align}{dbg}"
                    );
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
                    let _ = writeln!(out, "  {res} = bitcast {from_ty} {v} to {to_ty}{dbg}");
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
                    let cnt_v = self.val_str(vals, *cnt);
                    let _ = writeln!(
                        out,
                        "  {res} = alloca {alloc_ty}, {cnt_ty} {cnt_v}, align {eff_align}{dbg}"
                    );
                } else {
                    // Omit body debug_loc on hoisted entry allocas so stepping doesn't jump to prologue.
                    let _ = writeln!(allocas, "  {res} = alloca {alloc_ty}, align {eff_align}");
                }
                if let (Some(dwarf), Some(scope)) = (self.dwarf.as_mut(), dbg_scope.as_mut()) {
                    let var_id = dwarf.add_local_alloca(
                        scope,
                        &format!("v{}", node.result.0),
                        *ty,
                        node.debug_loc.as_ref(),
                        &self.data.types,
                        &self.target,
                    );
                    let loc_id = dwarf.location(scope, node.debug_loc.as_ref());
                    self.intrinsics.insert(
                        "declare void @llvm.dbg.declare(metadata, metadata, metadata)".to_owned(),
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
                let p = self.val_str(vals, *ptr);
                let lty = self.ty_str(*ty);
                let vol = if *volatile { " volatile" } else { "" };
                let eff_align = effective_align(&self.data.types, &self.target, *ty, *align);
                if let Some(ord) = atomic {
                    let _ = writeln!(
                        out,
                        "  {res} = load atomic{vol} {lty}, ptr {p} {}, align {eff_align}{dbg}",
                        ordering_str(*ord)
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "  {res} = load{vol} {lty}, ptr {p}, align {eff_align}{dbg}"
                    );
                }
            }
            Inst::Store {
                ptr,
                val,
                align,
                volatile,
                atomic,
            } => {
                let p = self.val_str(vals, *ptr);
                let v = self.val_str(vals, *val);
                let vty_id = self.val_ty_id(func, *val);
                let vty = self.ty_str(vty_id);
                let vol = if *volatile { " volatile" } else { "" };
                let eff_align = effective_align(&self.data.types, &self.target, vty_id, *align);
                if let Some(ord) = atomic {
                    let _ = writeln!(
                        out,
                        "  store atomic{vol} {vty} {v}, ptr {p} {}, align {eff_align}{dbg}",
                        ordering_str(*ord)
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "  store{vol} {vty} {v}, ptr {p}, align {eff_align}{dbg}"
                    );
                }
            }
            Inst::AtomicRmw {
                op,
                ptr,
                val,
                ordering,
            } => {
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
                    let raw = self.next_tmp();
                    let v0 = self.next_tmp();
                    let v1 = self.next_tmp();
                    let tmp = self.next_tmp();
                    let _ = writeln!(
                        out,
                        "  {raw} = cmpxchg ptr {p}, {ety} {e}, {ety} {nv} {} {}, align {align}{dbg}",
                        ordering_str(*success),
                        ordering_str(*failure)
                    );
                    let _ = writeln!(out, "  {v0} = extractvalue {{ {ety}, i1 }} {raw}, 0{dbg}");
                    let _ = writeln!(out, "  {v1} = extractvalue {{ {ety}, i1 }} {raw}, 1{dbg}");
                    let _ = writeln!(
                        out,
                        "  {tmp} = insertvalue {res_ty} poison, {ety} {v0}, 0{dbg}"
                    );
                    let _ = writeln!(out, "  {res} = insertvalue {res_ty} {tmp}, i1 {v1}, 1{dbg}");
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
                let b = self.val_str(vals, *base);
                let bty = self.ty_str(*base_ty);
                let mut idx_parts = Vec::with_capacity(indices.len() + 1);
                if matches!(indices.first(), Some(GepIndex::Field(_))) {
                    idx_parts.push("i32 0".to_owned());
                }
                for idx in indices {
                    match idx {
                        GepIndex::Field(f) => idx_parts.push(format!("i32 {f}")),
                        GepIndex::Elem(v) => {
                            let vty = self.ty_str(self.val_ty_id(func, *v));
                            idx_parts.push(format!("{vty} {}", self.val_str(vals, *v)));
                        }
                    }
                }
                let _ = writeln!(
                    out,
                    "  {res} = getelementptr {bty}, ptr {b}, {}{dbg}",
                    idx_parts.join(", ")
                );
            }
            Inst::ExtractValue {
                agg,
                agg_ty,
                indices,
            } => {
                let a = self.val_str(vals, *agg);
                let aty = self.ty_str(*agg_ty);
                let idxs: Vec<String> = indices.iter().map(u32::to_string).collect();
                let _ = writeln!(
                    out,
                    "  {res} = extractvalue {aty} {a}, {}{dbg}",
                    idxs.join(", ")
                );
            }
            Inst::InsertValue {
                agg,
                agg_ty,
                val,
                indices,
            } => {
                let a = self.val_str(vals, *agg);
                let aty = self.ty_str(*agg_ty);
                let v = self.val_str(vals, *val);
                let vty = self.ty_str(self.val_ty_id(func, *val));
                let idxs: Vec<String> = indices.iter().map(u32::to_string).collect();
                let _ = writeln!(
                    out,
                    "  {res} = insertvalue {aty} {a}, {vty} {v}, {}{dbg}",
                    idxs.join(", ")
                );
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
                    self.intrinsics.insert(format!(
                        "declare void @llvm.memmove.p0.p0.i{ptr_bits}(ptr writeonly, ptr readonly, i{ptr_bits}, i1 immarg)"
                    ));
                    "memmove"
                } else {
                    self.intrinsics.insert(format!(
                        "declare void @llvm.memcpy.p0.p0.i{ptr_bits}(ptr noalias writeonly, ptr noalias readonly, i{ptr_bits}, i1 immarg)"
                    ));
                    "memcpy"
                };
                let len_v = self.coerce_int_width(out, func, *len, ptr_bits, vals, &dbg);
                let d = self.val_str(vals, *dst);
                let s = self.val_str(vals, *src);
                let _ = writeln!(
                    out,
                    "  call void @llvm.{intrinsic}.p0.p0.i{ptr_bits}(ptr {d}, ptr {s}, i{ptr_bits} {len_v}, i1 {volatile}){dbg}"
                );
            }
            Inst::Memset {
                dst,
                val,
                len,
                volatile,
            } => {
                let ptr_bits = u16::from(self.target.pointer_width) * 8;
                self.intrinsics.insert(format!(
                    "declare void @llvm.memset.p0.i{ptr_bits}(ptr writeonly, i8, i{ptr_bits}, i1 immarg)"
                ));
                let len_v = self.coerce_int_width(out, func, *len, ptr_bits, vals, &dbg);
                let d = self.val_str(vals, *dst);
                let v = self.val_str(vals, *val);
                let _ = writeln!(
                    out,
                    "  call void @llvm.memset.p0.i{ptr_bits}(ptr {d}, i8 {v}, i{ptr_bits} {len_v}, i1 {volatile}){dbg}"
                );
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
                    &dbg,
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
                    &dbg,
                )?;
            }
            Inst::Phi { incoming } => {
                let parts: Vec<String> = incoming
                    .iter()
                    .map(|(pred, v)| format!("[ {}, %b{} ]", self.val_str(vals, *v), pred.0))
                    .collect();
                let _ = writeln!(out, "  {res} = phi {res_ty} {}{dbg}", parts.join(", "));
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
                let ap_v = self.val_str(vals, *ap);
                let arg_ty = self.ty_str(*ty);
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
                let assign = if node.result_ty == SsaTypeTable::VOID {
                    String::new()
                } else {
                    format!("{res} = ")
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
        call_args: &mut Vec<String>,
        arg_ty_id: TypeId,
        arg_llvm: &str,
        arg_repr: &str,
        pabi: &ParamAbi,
        dbg: &str,
    ) {
        let align = self.effective_type_align(arg_ty_id);
        match pabi {
            ParamAbi::Empty => {}
            ParamAbi::Direct { .. } => call_args.push(format!("{arg_llvm} {arg_repr}")),
            ParamAbi::Indirect {
                agg_llvm,
                byval,
                align: p_align,
            } => {
                let slot = self.next_tmp();
                let eff_align = (*p_align).max(align);
                let _ = writeln!(allocas, "  {slot} = alloca {agg_llvm}, align {eff_align}");
                let _ = writeln!(
                    out,
                    "  store {agg_llvm} {arg_repr}, ptr {slot}, align {eff_align}{dbg}"
                );
                if *byval {
                    call_args.push(format!("ptr byval({agg_llvm}) align {p_align} {slot}"));
                } else {
                    call_args.push(format!("ptr {slot}"));
                }
            }
            ParamAbi::DirectScalar { llvm_ty } | ParamAbi::Hfa { llvm_ty } => {
                let slot = self.next_tmp();
                let _ = writeln!(allocas, "  {slot} = alloca {arg_llvm}, align {align}");
                let _ = writeln!(
                    out,
                    "  store {arg_llvm} {arg_repr}, ptr {slot}, align {align}{dbg}"
                );
                let loaded = self.next_tmp();
                let _ = writeln!(out, "  {loaded} = load {llvm_ty}, ptr {slot}, align 1{dbg}");
                call_args.push(format!("{llvm_ty} {loaded}"));
            }
            ParamAbi::Split {
                chunks,
                buf_bytes,
                agg_size,
            } => {
                let slot = self.next_tmp();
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
                    let _ = writeln!(allocas, "  {slot} = alloca {arg_llvm}, align {align}");
                }
                let _ = writeln!(
                    out,
                    "  store {arg_llvm} {arg_repr}, ptr {slot}, align {align}{dbg}"
                );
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
                    call_args.push(format!("{cty} {loaded}"));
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
        vals: &BTreeMap<ValueId, String>,
        dbg: &str,
    ) -> DiagnosticResult<()> {
        let mut call_args = Vec::new();
        let mut sret_slot = None;
        if let RetAbi::Indirect { agg_llvm, align } = &sig.ret {
            let slot = self.next_tmp();
            let _ = writeln!(allocas, "  {slot} = alloca {agg_llvm}, align {align}");
            call_args.push(format!("ptr sret({agg_llvm}) align {align} {slot}"));
            sret_slot = Some((slot, agg_llvm.clone(), *align));
        }

        let mut rem_gpr = sig.rem_gpr;
        let mut rem_xmm = sig.rem_xmm;
        let is_sysv64 = Self::uses_c_abi(cc) && self.target.cc_id == CcId::Sysv64;
        for (idx, &arg) in args.iter().enumerate() {
            let arg_ty_id = self.val_ty_id(func, arg);
            let arg_llvm = self.ty_str(arg_ty_id);
            let arg_repr = self.val_str(vals, arg);
            if let Some(pabi) = sig.params.get(idx) {
                self.emit_call_arg(
                    out,
                    allocas,
                    &mut call_args,
                    arg_ty_id,
                    &arg_llvm,
                    &arg_repr,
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
                    arg_ty_id,
                    &arg_llvm,
                    &arg_repr,
                    &extra_abi,
                    dbg,
                );
            } else {
                if is_sysv64 {
                    consume_sysv64_scalar(&self.data.types, arg_ty_id, &mut rem_gpr, &mut rem_xmm);
                }
                call_args.push(format!("{arg_llvm} {arg_repr}"));
            }
        }

        let ret_llvm = self.sig_ret_llvm(sig);
        let sig_suffix = if sig.variadic {
            format!(" ({})", self.sig_param_types_only(sig).join(", "))
        } else {
            String::new()
        };
        let cc_str = cc_prefix(cc);
        let res_repr = self.val_str(vals, result);
        let res_ssa_ty = self.ty_str(result_ty);
        match &sig.ret {
            RetAbi::Void | RetAbi::Empty => {
                let _ = writeln!(
                    out,
                    "  call {cc_str}void{sig_suffix} {callee_repr}({}){dbg}",
                    call_args.join(", ")
                );
            }
            RetAbi::Indirect { .. } => {
                let (slot, agg_llvm, align) = sret_slot.expect("sret slot allocated");
                let _ = writeln!(
                    out,
                    "  call {cc_str}void{sig_suffix} {callee_repr}({}){dbg}",
                    call_args.join(", ")
                );
                let _ = writeln!(
                    out,
                    "  {res_repr} = load {agg_llvm}, ptr {slot}, align {align}{dbg}"
                );
            }
            RetAbi::Direct { .. } => {
                let _ = writeln!(
                    out,
                    "  {res_repr} = call {cc_str}{ret_llvm}{sig_suffix} {callee_repr}({}){dbg}",
                    call_args.join(", ")
                );
            }
            RetAbi::DirectScalar { llvm_ty } | RetAbi::Hfa { llvm_ty } => {
                let raw = self.next_tmp();
                let align = self.effective_type_align(result_ty);
                let slot = self.next_tmp();
                let _ = writeln!(allocas, "  {slot} = alloca {res_ssa_ty}, align {align}");
                let _ = writeln!(
                    out,
                    "  {raw} = call {cc_str}{llvm_ty}{sig_suffix} {callee_repr}({}){dbg}",
                    call_args.join(", ")
                );
                let _ = writeln!(out, "  store {llvm_ty} {raw}, ptr {slot}, align 1{dbg}");
                let _ = writeln!(
                    out,
                    "  {res_repr} = load {res_ssa_ty}, ptr {slot}, align {align}{dbg}"
                );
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
                    "  {raw} = call {cc_str}{ret_llvm}{sig_suffix} {callee_repr}({}){dbg}",
                    call_args.join(", ")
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
                let _ = writeln!(
                    out,
                    "  {res_repr} = load {res_ssa_ty}, ptr {slot}, align {align}{dbg}"
                );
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
        vals: &BTreeMap<ValueId, String>,
        dbg_scope: Option<&DebugFnScope>,
    ) -> DiagnosticResult<()> {
        let dbg = self.dbg_suffix(dbg_scope, None);
        match term {
            Term::Br(bb) => {
                let _ = writeln!(out, "  br label %b{}{dbg}", bb.0);
            }
            Term::CondBr {
                cond,
                then_bb,
                else_bb,
            } => {
                let c = self.val_str(vals, *cond);
                let _ = writeln!(
                    out,
                    "  br i1 {c}, label %b{}, label %b{}{dbg}",
                    then_bb.0, else_bb.0
                );
            }
            Term::Switch {
                scrutinee,
                default_bb,
                cases,
            } => {
                let st = self.ty_str(self.val_ty_id(func, *scrutinee));
                let sv = self.val_str(vals, *scrutinee);
                let mut entries = String::new();
                for (val, bb) in cases {
                    let _ = write!(entries, " {st} {val}, label %b{}", bb.0);
                }
                let _ = writeln!(
                    out,
                    "  switch {st} {sv}, label %b{} [{entries} ]{dbg}",
                    default_bb.0
                );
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
                let _ = writeln!(out, "  ret void{dbg}");
            }
            Term::Ret(Some(val)) => {
                let v = self.val_str(vals, *val);
                let vty_id = self.val_ty_id(func, *val);
                let vty = self.ty_str(vty_id);
                let align = self.effective_type_align(vty_id);
                match ret_abi {
                    RetAbi::Void | RetAbi::Empty => {
                        let _ = writeln!(out, "  ret void{dbg}");
                    }
                    RetAbi::Direct { llvm_ty } => {
                        let _ = writeln!(out, "  ret {llvm_ty} {v}{dbg}");
                    }
                    RetAbi::Indirect {
                        agg_llvm,
                        align: s_align,
                    } => {
                        let _ = writeln!(
                            out,
                            "  store {agg_llvm} {v}, ptr %__sret, align {s_align}{dbg}"
                        );
                        let _ = writeln!(out, "  ret void{dbg}");
                    }
                    RetAbi::DirectScalar { llvm_ty } | RetAbi::Hfa { llvm_ty } => {
                        let slot = self.next_tmp();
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
                        let slot = self.next_tmp();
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
                let _ = writeln!(out, "  unreachable{dbg}");
            }
            Term::Trap(code) => {
                let _ = code_label(*code);
                self.intrinsics
                    .insert("declare void @llvm.trap()".to_owned());
                let _ = writeln!(out, "  call void @llvm.trap(){dbg}");
                let _ = writeln!(out, "  unreachable{dbg}");
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_cast(
        &self,
        out: &mut String,
        res: &str,
        op: &str,
        func: &SsaFunction,
        val: ValueId,
        to: TypeId,
        vals: &BTreeMap<ValueId, String>,
        dbg: &str,
    ) {
        let from_ty = self.ty_str(self.val_ty_id(func, val));
        let to_ty = self.ty_str(to);
        let v = self.val_str(vals, val);
        let _ = writeln!(out, "  {res} = {op} {from_ty} {v} to {to_ty}{dbg}");
    }

    fn coerce_int_width(
        &mut self,
        out: &mut String,
        func: &SsaFunction,
        val: ValueId,
        target_bits: u16,
        vals: &BTreeMap<ValueId, String>,
        dbg: &str,
    ) -> String {
        let repr = self.val_str(vals, val);
        let cur_bits = self
            .data
            .types
            .int_bits(self.val_ty_id(func, val))
            .unwrap_or(target_bits);
        if cur_bits == target_bits {
            return repr;
        }
        let tmp = self.next_tmp();
        let op = if cur_bits < target_bits {
            "zext"
        } else {
            "trunc"
        };
        let _ = writeln!(
            out,
            "  {tmp} = {op} i{cur_bits} {repr} to i{target_bits}{dbg}"
        );
        tmp
    }

    fn format_inline_asm(
        &self,
        asm: &InlineAsmPayload,
        vals: &BTreeMap<ValueId, String>,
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

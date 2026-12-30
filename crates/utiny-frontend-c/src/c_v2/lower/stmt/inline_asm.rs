//! Global/local register asm lowering, inline assembly statements, `callbr`, and GCC template translation.

use std::collections::BTreeMap;

use utiny_base::diagnostic::SourceSpan;
use utiny_ir::ssa::{
    AsmDialect, AtomicOrdering, InlineAsmPayload, Inst, SsaType, SsaTypeTable, Term,
    TypeId as SsaTypeId, ValueId, ValueKind,
};

use crate::c_v2::sema::SymbolStorage;
use crate::c_v2::types::TypeId as CTypeId;
use crate::c_v2::{AsmStmt, Expr, ExprKind};

use super::super::{BlockIdAlias, FuncLower, LValue, RValue, unwrap_paren};

impl<'a, 'b> FuncLower<'a, 'b> {
    pub(in crate::c_v2::lower) fn lookup_global_reg(
        &self,
        expr: &Expr,
    ) -> Option<(String, CTypeId)> {
        let inner = unwrap_paren(expr);
        let ExprKind::Ident(name) = &inner.kind else {
            return None;
        };
        if let Some(sid) = self.ml.checked.expr_symbol(inner.expr_id) {
            return self.ml.global_reg_vars.get(&sid).cloned();
        }
        self.ml.file_global_regs.get(name).cloned()
    }

    fn is_asm_int_or_ptr(&self, ty: SsaTypeId) -> bool {
        ty == SsaTypeTable::PTR || self.ml.type_cache.is_int(ty)
    }

    pub(in crate::c_v2::lower) fn lower_global_reg_read(
        &mut self,
        reg: &str,
        c_ty: CTypeId,
        span: &SourceSpan,
    ) -> RValue {
        let ssa_ty = self.ml.lower_value_type(c_ty);
        let payload = InlineAsmPayload {
            template: "/* empty */".to_owned(),
            constraints: format!("={{{reg}}}"),
            args: Vec::new(),
            arg_types: Vec::new(),
            arg_elem_types: Vec::new(),
            side_effects: false,
            align_stack: false,
            dialect: AsmDialect::Att,
        };
        let val = self.emit(ssa_ty, Inst::InlineAsm(payload), Some(span));
        RValue { val, c_ty, ssa_ty }
    }

    pub(in crate::c_v2::lower) fn lower_global_reg_write(
        &mut self,
        reg: &str,
        c_ty: CTypeId,
        val: RValue,
        span: &SourceSpan,
    ) -> RValue {
        let ssa_ty = self.ml.lower_value_type(c_ty);
        let cast_val = self.cast_to_ssa(val, c_ty, ssa_ty, Some(span));
        let payload = InlineAsmPayload {
            template: "/* empty */".to_owned(),
            constraints: format!("{{{reg}}}"),
            args: vec![cast_val],
            arg_types: vec![ssa_ty],
            arg_elem_types: vec![None],
            side_effects: true,
            align_stack: false,
            dialect: AsmDialect::Att,
        };
        self.emit(SsaTypeTable::VOID, Inst::InlineAsm(payload), Some(span));
        RValue {
            val: cast_val,
            c_ty,
            ssa_ty,
        }
    }

    fn local_asm_reg(&self, expr: &Expr) -> Option<&str> {
        let inner = unwrap_paren(expr);
        if !matches!(inner.kind, ExprKind::Ident(_)) {
            return None;
        }
        let sid = self.ml.checked.expr_symbol(inner.expr_id)?;
        let sym = self.ml.checked.symbols.get(sid.0 as usize)?;
        if sym.is_file_scope && sym.storage != SymbolStorage::Register {
            return None;
        }
        sym.asm_label
            .as_deref()
            .map(|r| r.trim_start_matches('%'))
            .filter(|r| !r.is_empty())
    }

    pub(super) fn lower_asm_stmt(&mut self, asm: &AsmStmt) {
        enum TiedRwInput {
            LValue {
                target_llvm: usize,
                lv: LValue,
                span: SourceSpan,
            },
            GlobalReg {
                target_llvm: usize,
                reg: String,
                c_ty: CTypeId,
                span: SourceSpan,
            },
        }

        if asm.template.trim().is_empty()
            && !asm.is_goto
            && asm.outputs.is_empty()
            && asm.inputs.is_empty()
        {
            // Pure compiler barrier like `asm volatile("" ::: "memory")`.
            self.emit(
                SsaTypeTable::VOID,
                Inst::Fence {
                    ordering: AtomicOrdering::AcqRel,
                },
                Some(&asm.span),
            );
            return;
        }
        let raw_template = if asm.template.trim().is_empty() {
            "/* empty */"
        } else {
            asm.template.as_str()
        };

        let num_out = asm.outputs.len();
        let num_in = asm.inputs.len();
        let num_lbl = asm.goto_labels.len();
        let mut gcc_to_llvm: Vec<usize> = vec![0; num_out + num_in + num_lbl];
        let mut name_to_llvm: BTreeMap<String, usize> = BTreeMap::new();

        let mut ret_constraints: Vec<String> = Vec::new();
        let mut out_lvs: Vec<Option<LValue>> = Vec::new();
        let mut out_global_regs: Vec<Option<(String, CTypeId, bool)>> = Vec::new();
        let mut out_tys: Vec<SsaTypeId> = Vec::new();

        // Collect synthesized tied inputs from `+` read-write outputs.
        let mut tied_rw_inputs: Vec<TiedRwInput> = Vec::new();
        let mut out_value_tys: BTreeMap<usize, SsaTypeId> = BTreeMap::new();

        // Pass 1: register-only return outputs get LLVM indices 0..ret_out_count.
        // Bound register variables (local or file-scope global) also stay in Pass 1
        // unless the constraint is pure memory.
        let arch = self.ml.config.target.arch;
        let mut is_indirect_out = vec![false; num_out];
        let mut out_llvm_idx = vec![0usize; num_out];
        for (i, out) in asm.outputs.iter().enumerate() {
            let trimmed = out.constraint.trim();
            let bound_reg = self.local_asm_reg(&out.expr).map(str::to_owned);
            let route_indirect = output_allows_mem_constraint(trimmed)
                && (bound_reg.is_none() || is_pure_mem_constraint(trimmed));
            if route_indirect {
                is_indirect_out[i] = true;
            } else {
                let llvm_idx = ret_constraints.len();
                out_llvm_idx[i] = llvm_idx;
                gcc_to_llvm[i] = llvm_idx;
                if let Some(n) = &out.name {
                    name_to_llvm.insert(n.clone(), llvm_idx);
                }
                let is_rw = trimmed.starts_with('+');
                let rewritten = if let Some(rest) = trimmed.strip_prefix('+') {
                    format!("={rest}")
                } else if trimmed.starts_with('=') {
                    trimmed.to_owned()
                } else {
                    format!("={trimmed}")
                };
                let bound = apply_local_asm_reg(&rewritten, bound_reg.as_deref());
                let translated = translate_asm_constraint(&bound, arch);
                let global_reg = self.lookup_global_reg(&out.expr);
                let already_bound = global_reg
                    .as_ref()
                    .is_some_and(|(reg, _)| translated.contains(&format!("{{{reg}}}")));
                ret_constraints.push(translated);
                let lv = self.try_lower_lvalue(&out.expr);
                let c_ty = self.ml.checked.expr_type(out.expr.expr_id);
                let ty = self.ml.lower_value_type(c_ty);
                out_tys.push(ty);
                out_value_tys.insert(llvm_idx, ty);
                if is_rw {
                    if let Some(lv_ref) = lv.clone() {
                        tied_rw_inputs.push(TiedRwInput::LValue {
                            target_llvm: llvm_idx,
                            lv: lv_ref,
                            span: out.span.clone(),
                        });
                    } else if let Some((reg, g_c_ty)) = global_reg.clone() {
                        tied_rw_inputs.push(TiedRwInput::GlobalReg {
                            target_llvm: llvm_idx,
                            reg,
                            c_ty: g_c_ty,
                            span: out.span.clone(),
                        });
                    }
                }
                out_lvs.push(lv);
                out_global_regs.push(global_reg.map(|(reg, g_c_ty)| (reg, g_c_ty, already_bound)));
            }
        }

        let ret_out_count = ret_constraints.len();
        let mut arg_constraints: Vec<String> = Vec::new();
        let mut args: Vec<ValueId> = Vec::new();
        let mut arg_types: Vec<SsaTypeId> = Vec::new();
        let mut arg_elem_types: Vec<Option<SsaTypeId>> = Vec::new();

        // Pass 2: indirect memory and mixed register+memory outputs become leading pointer args (`=*...`).
        for (i, out) in asm.outputs.iter().enumerate() {
            if !is_indirect_out[i] {
                continue;
            }
            let trimmed = out.constraint.trim();
            let is_rw = trimmed.starts_with('+');
            let is_pure_mem = is_pure_mem_constraint(trimmed);
            let llvm_idx = ret_out_count + args.len();
            out_llvm_idx[i] = llvm_idx;
            gcc_to_llvm[i] = llvm_idx;
            if let Some(n) = &out.name {
                name_to_llvm.insert(n.clone(), llvm_idx);
            }
            let (ptr, elem_c_ty, lv_opt) = if let Some(lv) = self.try_lower_lvalue(&out.expr) {
                (lv.ptr, lv.c_ty, Some(lv))
            } else {
                let c_ty = self.ml.checked.expr_type(out.expr.expr_id);
                let ssa_ty = self.ml.lower_value_type(c_ty);
                (
                    self.emit_entry_alloca(ssa_ty, self.ml.c_alignof(c_ty)),
                    c_ty,
                    None,
                )
            };
            let elem_ssa_ty = self.ml.lower_value_type(elem_c_ty);
            let elem_opt = self
                .ml
                .type_cache
                .is_sized(elem_ssa_ty)
                .then_some(elem_ssa_ty);
            out_value_tys.insert(llvm_idx, elem_ssa_ty);
            let rewritten = if let Some(rest) = trimmed.strip_prefix('+') {
                format!("={rest}")
            } else if trimmed.starts_with('=') {
                trimmed.to_owned()
            } else {
                format!("={trimmed}")
            };
            let bound = if is_pure_mem {
                rewritten
            } else {
                apply_local_asm_reg(&rewritten, self.local_asm_reg(&out.expr))
            };
            let translated = translate_asm_constraint(&bound, arch);
            let llvm_constraint = if let Some(rest) = translated.strip_prefix('=') {
                if rest.starts_with('*') {
                    translated
                } else {
                    format!("=*{rest}")
                }
            } else {
                format!("=*{translated}")
            };
            arg_constraints.push(llvm_constraint);
            args.push(ptr);
            arg_types.push(SsaTypeTable::PTR);
            arg_elem_types.push(elem_opt);
            if is_rw && !is_pure_mem {
                if let Some(lv_ref) = lv_opt {
                    tied_rw_inputs.push(TiedRwInput::LValue {
                        target_llvm: llvm_idx,
                        lv: lv_ref,
                        span: out.span.clone(),
                    });
                }
            }
        }

        // Pre-scan explicit tied inputs so all tied operands (Pass 3 & Pass 4) and the
        // return slot share the widest integer/pointer type.
        for inp in &asm.inputs {
            let trimmed = inp.constraint.trim();
            if is_pure_mem_constraint(trimmed) {
                continue;
            }
            if let Some(tied) = parse_tied_constraint_ref(trimmed) {
                let target_llvm = match tied {
                    TiedRef::Index(gi) => out_llvm_idx.get(gi).copied().unwrap_or(gi),
                    TiedRef::Name(ref n) => match name_to_llvm.get(n).copied() {
                        Some(idx) => idx,
                        None => continue,
                    },
                };
                if target_llvm < ret_out_count {
                    let inp_ssa_ty = self
                        .ml
                        .lower_value_type(self.ml.checked.expr_type(inp.expr.expr_id));
                    let cur_out_ty = out_tys[target_llvm];
                    if self.is_asm_int_or_ptr(inp_ssa_ty) && self.is_asm_int_or_ptr(cur_out_ty) {
                        let inp_sz = self
                            .ml
                            .type_cache
                            .size_of(&self.ml.config.target, inp_ssa_ty);
                        let out_sz = self
                            .ml
                            .type_cache
                            .size_of(&self.ml.config.target, cur_out_ty);
                        if inp_sz.is_some() && out_sz.is_some() && inp_sz > out_sz {
                            out_tys[target_llvm] = inp_ssa_ty;
                            out_value_tys.insert(target_llvm, inp_ssa_ty);
                        }
                    }
                }
            }
        }

        // Pass 3: explicit inputs.
        for (i, inp) in asm.inputs.iter().enumerate() {
            let g_idx = num_out + i;
            let llvm_idx = ret_out_count + args.len();
            gcc_to_llvm[g_idx] = llvm_idx;
            if let Some(n) = &inp.name {
                name_to_llvm.insert(n.clone(), llvm_idx);
            }
            let trimmed = inp.constraint.trim();
            if is_pure_mem_constraint(trimmed) {
                let (ptr, elem_c_ty) = if let Some(lv) = self.try_lower_lvalue(&inp.expr) {
                    (lv.ptr, lv.c_ty)
                } else {
                    let rv = self.lower_expr_rvalue(&inp.expr);
                    let slot = self.emit_entry_alloca(rv.ssa_ty, self.ml.c_alignof(rv.c_ty));
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Store {
                            ptr: slot,
                            val: rv.val,
                            align: self.ml.c_alignof(rv.c_ty),
                            volatile: false,
                            atomic: None,
                        },
                        Some(&inp.span),
                    );
                    (slot, rv.c_ty)
                };
                let elem_ssa_ty = self.ml.lower_value_type(elem_c_ty);
                let elem_opt = self
                    .ml
                    .type_cache
                    .is_sized(elem_ssa_ty)
                    .then_some(elem_ssa_ty);
                arg_constraints.push("*m".to_owned());
                args.push(ptr);
                arg_types.push(SsaTypeTable::PTR);
                arg_elem_types.push(elem_opt);
            } else if let Some(tied) = parse_tied_constraint_ref(trimmed) {
                let target_llvm = match tied {
                    TiedRef::Index(gi) => out_llvm_idx
                        .get(gi)
                        .copied()
                        .or_else(|| gcc_to_llvm.get(gi).copied())
                        .unwrap_or(gi),
                    TiedRef::Name(ref n) => name_to_llvm.get(n).copied().unwrap_or(0),
                };
                let rv = self.lower_expr_rvalue(&inp.expr);
                let (val, val_ty) = if let Some(&target_ty) = out_value_tys.get(&target_llvm) {
                    let cast_val = self.cast_to_ssa(
                        rv,
                        self.ml.checked.expr_type(inp.expr.expr_id),
                        target_ty,
                        Some(&inp.span),
                    );
                    (cast_val, target_ty)
                } else {
                    (rv.val, rv.ssa_ty)
                };
                arg_constraints.push(target_llvm.to_string());
                args.push(val);
                arg_types.push(val_ty);
                arg_elem_types.push(None);
            } else {
                let rv = self.lower_expr_rvalue(&inp.expr);
                let bound = apply_local_asm_reg(trimmed, self.local_asm_reg(&inp.expr));
                arg_constraints.push(translate_asm_constraint(&bound, arch));
                args.push(rv.val);
                arg_types.push(rv.ssa_ty);
                arg_elem_types.push(None);
            }
        }

        // Pass 4: synthesized tied inputs for `+r` read-write outputs (appended after explicit inputs
        // so explicit GCC operand indices never shift).
        for tied in tied_rw_inputs {
            let (target_llvm, rv, span) = match tied {
                TiedRwInput::LValue {
                    target_llvm,
                    lv,
                    span,
                } => {
                    let rv = self.load_from_lvalue(&lv, &span);
                    (target_llvm, rv, span)
                }
                TiedRwInput::GlobalReg {
                    target_llvm,
                    reg,
                    c_ty,
                    span,
                } => {
                    let rv = self.lower_global_reg_read(&reg, c_ty, &span);
                    (target_llvm, rv, span)
                }
            };
            let (val, val_ty) = if target_llvm < ret_out_count
                && let Some(&target_ty) = out_value_tys.get(&target_llvm)
                && rv.ssa_ty != target_ty
            {
                let cast_val = self.cast_to_ssa(rv, rv.c_ty, target_ty, Some(&span));
                (cast_val, target_ty)
            } else {
                (rv.val, rv.ssa_ty)
            };
            arg_constraints.push(target_llvm.to_string());
            args.push(val);
            arg_types.push(val_ty);
            arg_elem_types.push(None);
        }

        // Pass 5: `asm goto` labels get indices right after outputs and all args.
        for (i, lbl) in asm.goto_labels.iter().enumerate() {
            let g_idx = num_out + num_in + i;
            let llvm_idx = ret_out_count + args.len() + i;
            gcc_to_llvm[g_idx] = llvm_idx;
            name_to_llvm.insert(lbl.clone(), llvm_idx);
        }

        let mut constraints: Vec<String> = ret_constraints;
        constraints.extend(arg_constraints);
        if asm.is_goto {
            for _ in &asm.goto_labels {
                constraints.push("!i".to_owned());
            }
        }
        for clob in &asm.clobbers {
            constraints.push(format!("~{{{clob}}}"));
        }

        let is_basic_asm = asm.outputs.is_empty()
            && asm.inputs.is_empty()
            && asm.clobbers.is_empty()
            && !asm.is_goto
            && asm.goto_labels.is_empty();
        let template = if is_basic_asm {
            raw_template.replace('$', "$$")
        } else {
            translate_gcc_asm_template(raw_template, &gcc_to_llvm, &name_to_llvm)
        };

        let payload = InlineAsmPayload {
            template,
            constraints: constraints.join(","),
            args,
            arg_types,
            arg_elem_types,
            side_effects: asm.is_volatile || asm.outputs.is_empty() || asm.is_goto,
            align_stack: false,
            dialect: AsmDialect::Att,
        };

        let ret_ty = match out_tys.len() {
            0 => SsaTypeTable::VOID,
            1 => out_tys[0],
            _ => self.ml.intern_type(SsaType::Struct {
                name: None,
                fields: out_tys.clone(),
                packed: false,
            }),
        };

        if asm.is_goto {
            let indirect: Vec<BlockIdAlias> = asm
                .goto_labels
                .iter()
                .map(|lbl| self.resolve_label_with_depth(lbl).0)
                .collect();
            let normal = self.new_block("asm.normal");
            self.ensure_open_block();
            let call_bb = self.cur_bb;
            let result = self
                .fb
                .alloc_value(ret_ty, ValueKind::CallBrResult { block: call_bb });
            self.terminate(Term::CallBr {
                asm: payload,
                ret_ty,
                result,
                normal,
                indirect,
            });
            self.switch_to_block(normal);
            self.store_asm_outputs(
                result,
                ret_ty,
                &out_lvs,
                &out_global_regs,
                &out_tys,
                &asm.span,
            );
            return;
        }

        let res = self.emit(ret_ty, Inst::InlineAsm(payload), Some(&asm.span));
        self.store_asm_outputs(res, ret_ty, &out_lvs, &out_global_regs, &out_tys, &asm.span);
    }

    fn convert_asm_output_val(
        &mut self,
        val: ValueId,
        src_ty: SsaTypeId,
        dst_ty: SsaTypeId,
        span: &SourceSpan,
    ) -> ValueId {
        if src_ty == dst_ty {
            return val;
        }
        if src_ty == SsaTypeTable::PTR && self.ml.type_cache.is_int(dst_ty) {
            let as_int = self.emit(
                self.ml.ptr_int_ty,
                Inst::PtrToInt {
                    val,
                    to: self.ml.ptr_int_ty,
                },
                Some(span),
            );
            return if dst_ty != self.ml.ptr_int_ty {
                self.cast_int(as_int, self.ml.ptr_int_ty, dst_ty, false, Some(span))
            } else {
                as_int
            };
        }
        if self.ml.type_cache.is_int(src_ty) && self.ml.type_cache.is_int(dst_ty) {
            return self.cast_int(val, src_ty, dst_ty, false, Some(span));
        }
        if self.ml.type_cache.is_int(src_ty) && dst_ty == SsaTypeTable::PTR {
            let as_ptr_int = if src_ty != self.ml.ptr_int_ty {
                self.cast_int(val, src_ty, self.ml.ptr_int_ty, false, Some(span))
            } else {
                val
            };
            return self.emit(
                SsaTypeTable::PTR,
                Inst::IntToPtr {
                    val: as_ptr_int,
                    to: SsaTypeTable::PTR,
                },
                Some(span),
            );
        }
        val
    }

    fn store_asm_outputs(
        &mut self,
        res: ValueId,
        ret_ty: SsaTypeId,
        out_lvs: &[Option<LValue>],
        out_global_regs: &[Option<(String, CTypeId, bool)>],
        out_tys: &[SsaTypeId],
        span: &SourceSpan,
    ) {
        if out_lvs.len() == 1 {
            if let Some(lv) = &out_lvs[0] {
                let dst_ssa_ty = self.ml.lower_value_type(lv.c_ty);
                let store_val = self.convert_asm_output_val(res, out_tys[0], dst_ssa_ty, span);
                self.emit(
                    SsaTypeTable::VOID,
                    Inst::Store {
                        ptr: lv.ptr,
                        val: store_val,
                        align: lv.align,
                        volatile: lv.is_volatile,
                        atomic: None,
                    },
                    Some(span),
                );
            } else if let Some((reg, g_c_ty, false)) = &out_global_regs[0] {
                let dst_ssa_ty = self.ml.lower_value_type(*g_c_ty);
                let store_val = self.convert_asm_output_val(res, out_tys[0], dst_ssa_ty, span);
                self.lower_global_reg_write(
                    reg,
                    *g_c_ty,
                    RValue {
                        val: store_val,
                        c_ty: *g_c_ty,
                        ssa_ty: dst_ssa_ty,
                    },
                    span,
                );
            }
        } else if out_lvs.len() > 1 {
            for (i, lv_opt) in out_lvs.iter().enumerate() {
                if let Some(lv) = lv_opt {
                    let ev = self.emit(
                        out_tys[i],
                        Inst::ExtractValue {
                            agg: res,
                            agg_ty: ret_ty,
                            indices: vec![i as u32],
                        },
                        Some(span),
                    );
                    let dst_ssa_ty = self.ml.lower_value_type(lv.c_ty);
                    let store_val = self.convert_asm_output_val(ev, out_tys[i], dst_ssa_ty, span);
                    self.emit(
                        SsaTypeTable::VOID,
                        Inst::Store {
                            ptr: lv.ptr,
                            val: store_val,
                            align: lv.align,
                            volatile: lv.is_volatile,
                            atomic: None,
                        },
                        Some(span),
                    );
                } else if let Some((reg, g_c_ty, false)) = &out_global_regs[i] {
                    let ev = self.emit(
                        out_tys[i],
                        Inst::ExtractValue {
                            agg: res,
                            agg_ty: ret_ty,
                            indices: vec![i as u32],
                        },
                        Some(span),
                    );
                    let dst_ssa_ty = self.ml.lower_value_type(*g_c_ty);
                    let store_val = self.convert_asm_output_val(ev, out_tys[i], dst_ssa_ty, span);
                    self.lower_global_reg_write(
                        reg,
                        *g_c_ty,
                        RValue {
                            val: store_val,
                            c_ty: *g_c_ty,
                            ssa_ty: dst_ssa_ty,
                        },
                        span,
                    );
                }
            }
        }
    }
}

/// Returns `true` when a GCC constraint string describes a pure indirect memory operand
/// (e.g. `"m"`, `"=m"`, `"+m"`, `"=o"`, `"Q"`, `"V"` without register alternatives).
fn is_pure_mem_constraint(constraint: &str) -> bool {
    let mut saw_mem = false;
    let mut saw_other = false;
    let mut chars = constraint.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '=' | '+' | '&' | '%' | '#' | '*' => {}
            '{' => {
                // Register name constraint like `{rax}`.
                saw_other = true;
                for ch in chars.by_ref() {
                    if ch == '}' {
                        break;
                    }
                }
            }
            'm' | 'o' | 'V' | 'Q' => saw_mem = true,
            ',' => {}
            _ => saw_other = true,
        }
    }
    saw_mem && !saw_other
}

/// Returns `true` when a GCC output constraint allows a memory operand (pure memory
/// constraints, mixed register+memory such as `"=rm"`/`"+rm"`/`"=qm"`/`"=&rm"`, or `"=g"`),
/// skipping `=@cc*` flag outputs, `{...}` register names, and 2-char `Y*`/`W*` specs.
fn output_allows_mem_constraint(constraint: &str) -> bool {
    if is_pure_mem_constraint(constraint) {
        return true;
    }
    for alt in constraint.split(',') {
        let trimmed = alt.trim();
        let prefix_len = trimmed
            .bytes()
            .take_while(|b| matches!(b, b'=' | b'+' | b'&' | b'%' | b'*' | b'#' | b'?' | b'!'))
            .count();
        let body = &trimmed[prefix_len..];
        if let Some(cc_cond) = body.strip_prefix("@cc")
            && !cc_cond.is_empty()
            && cc_cond.bytes().all(|b| b.is_ascii_alphabetic())
        {
            continue;
        }
        let mut chars = body.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '{' => {
                    for inner in chars.by_ref() {
                        if inner == '}' {
                            break;
                        }
                    }
                }
                'Y' | 'W' => {
                    let _ = chars.next();
                }
                'm' | 'o' | 'V' | '<' | '>' | 'g' => return true,
                _ => {}
            }
        }
    }
    false
}

fn apply_local_asm_reg(constraint: &str, reg: Option<&str>) -> String {
    let Some(r) = reg else {
        return constraint.to_owned();
    };
    let trimmed = constraint.trim();
    let prefix_len = trimmed
        .bytes()
        .take_while(|b| matches!(b, b'=' | b'+' | b'&' | b'%' | b'*' | b'#' | b'?' | b'!'))
        .count();
    let (prefix, body) = trimmed.split_at(prefix_len);
    if body.is_empty()
        || body.starts_with('{')
        || body.starts_with("@cc")
        || is_pure_mem_constraint(body)
        || parse_tied_constraint_ref(body).is_some()
        || body.chars().all(|c| {
            matches!(
                c,
                'i' | 'I' | 'n' | 'N' | 'e' | 'E' | 's' | 'X' | 'p' | 'K' | 'M' | 'O' | 'J' | 'L'
            )
        })
        || !body
            .chars()
            .any(|c| matches!(c, 'r' | 'q' | 'Q' | 'R' | 'l' | 'g'))
    {
        return constraint.to_owned();
    }
    format!("{prefix}{{{r}}}")
}

/// Translates GCC constraints to LLVM syntax across all targets (`'g'` -> `"imr"`
/// uniformly for inputs and indirect outputs), joins comma-separated multi-alternative
/// constraints with `"|"`, and maps x86_64 fixed register constraints to `{reg}`,
/// while preserving prefix modifiers (`=`, `+`, `&`, `%`, `*`, `#`, `?`, `!`),
/// `{...}` register specs, `=@cc*` flag-output constraints, and 2-char `Y*`/`W*` x86 constraints.
fn translate_asm_constraint(constraint: &str, arch: &str) -> String {
    let is_x86 = arch == "x86_64";
    let is_output_first = {
        let t = constraint.trim_start();
        t.starts_with('=') || t.starts_with('+')
    };
    let mut parts = Vec::new();
    for (idx, alt) in constraint.split(',').enumerate() {
        let mut trimmed = alt.trim();
        if idx > 0 && is_output_first {
            trimmed = trimmed.trim_start_matches(['=', '+']);
        }
        let prefix_len = trimmed
            .bytes()
            .take_while(|b| matches!(b, b'=' | b'+' | b'&' | b'%' | b'*' | b'#' | b'?' | b'!'))
            .count();
        let (prefix, body) = trimmed.split_at(prefix_len);
        if is_x86
            && let Some(cc_cond) = body.strip_prefix("@cc")
            && !cc_cond.is_empty()
            && cc_cond.bytes().all(|b| b.is_ascii_alphabetic())
        {
            parts.push(format!("{prefix}{{{body}}}"));
            continue;
        }
        let mut out = String::with_capacity(trimmed.len() + 8);
        out.push_str(prefix);
        let mut chars = body.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '{' => {
                    out.push('{');
                    for inner in chars.by_ref() {
                        out.push(inner);
                        if inner == '}' {
                            break;
                        }
                    }
                }
                'Y' | 'W' => {
                    out.push(ch);
                    if let Some(next) = chars.next() {
                        out.push(next);
                    }
                }
                'g' => out.push_str("imr"),
                'a' if is_x86 => out.push_str("{ax}"),
                'b' if is_x86 => out.push_str("{bx}"),
                'c' if is_x86 => out.push_str("{cx}"),
                'd' if is_x86 => out.push_str("{dx}"),
                'S' if is_x86 => out.push_str("{si}"),
                'D' if is_x86 => out.push_str("{di}"),
                't' if is_x86 => out.push_str("{st}"),
                'u' if is_x86 => out.push_str("{st(1)}"),
                other => out.push(other),
            }
        }
        parts.push(out);
    }
    parts.join("|")
}

/// Parses a pure numeric or `[name]` tied-operand constraint reference.
fn parse_tied_constraint_ref(constraint: &str) -> Option<TiedRef> {
    let s = constraint.trim();
    if let Some(inner) = s.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
        if !inner.is_empty() {
            return Some(TiedRef::Name(inner.to_owned()));
        }
    }
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
        return s.parse::<usize>().ok().map(TiedRef::Index);
    }
    None
}

enum TiedRef {
    Index(usize),
    Name(String),
}

/// Translates GCC inline asm template escapes to LLVM inline asm syntax.
///
/// Escapes literal `$` -> `$$`, handles `%%reg` -> `%reg`, `%=` -> `${:uid}`,
/// `%{` / `%}` / `%|` -> literal `{` / `}` / `|`, dialect `{a|b}` -> `$(a$|b$)`,
/// `%[name]` -> `$<idx>`, `%lN` / `%l[name]` -> `${<idx>:l}`,
/// `%<mod>N` / `%<mod>[name]` -> `${<idx>:<mod>}`, and `%N` -> `$<idx>`.
fn translate_gcc_asm_template(
    template: &str,
    gcc_to_llvm: &[usize],
    name_to_llvm: &BTreeMap<String, usize>,
) -> String {
    let bytes = template.as_bytes();
    let mut out = String::with_capacity(template.len() + 16);
    let mut dialect_depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            out.push_str("$$");
            i += 1;
            continue;
        }
        if bytes[i] == b'{' {
            dialect_depth += 1;
            out.push_str("$(");
            i += 1;
            continue;
        }
        if bytes[i] == b'|' && dialect_depth > 0 {
            out.push_str("$|");
            i += 1;
            continue;
        }
        if bytes[i] == b'}' && dialect_depth > 0 {
            dialect_depth -= 1;
            out.push_str("$)");
            i += 1;
            continue;
        }
        if bytes[i] != b'%' || i + 1 >= bytes.len() {
            out.push(bytes[i] as char);
            i += 1;
            continue;
        }
        let next = bytes[i + 1];
        if next == b'%' {
            out.push('%');
            i += 2;
            continue;
        }
        if next == b'=' {
            out.push_str("${:uid}");
            i += 2;
            continue;
        }
        if matches!(next, b'{' | b'}' | b'|') {
            out.push(next as char);
            i += 2;
            continue;
        }
        if next == b'[' {
            if let Some(end) = template[i + 2..].find(']') {
                let name = &template[i + 2..i + 2 + end];
                if let Some(&idx) = name_to_llvm.get(name) {
                    out.push('$');
                    out.push_str(&idx.to_string());
                    i += 2 + end + 1;
                    continue;
                }
            }
            out.push('%');
            i += 1;
            continue;
        }
        if next.is_ascii_digit() {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if let Ok(g_idx) = template[i + 1..j].parse::<usize>() {
                let l_idx = gcc_to_llvm.get(g_idx).copied().unwrap_or(g_idx);
                out.push('$');
                out.push_str(&l_idx.to_string());
                i = j;
                continue;
            }
        }
        // Modifier letter followed by `[name]` or digits (e.g. `%l1`, `%l[lbl]`, `%w0`, `%b0`, `%k0`, `%q0`, `%c0`).
        if next.is_ascii_alphabetic() && i + 2 < bytes.len() {
            let mod_ch = next as char;
            let after = bytes[i + 2];
            if after == b'[' {
                if let Some(end) = template[i + 3..].find(']') {
                    let name = &template[i + 3..i + 3 + end];
                    if let Some(&idx) = name_to_llvm.get(name) {
                        out.push_str(&format!("${{{idx}:{mod_ch}}}"));
                        i += 3 + end + 1;
                        continue;
                    }
                }
            } else if after.is_ascii_digit() {
                let mut j = i + 2;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if let Ok(g_idx) = template[i + 2..j].parse::<usize>() {
                    let l_idx = gcc_to_llvm.get(g_idx).copied().unwrap_or(g_idx);
                    out.push_str(&format!("${{{l_idx}:{mod_ch}}}"));
                    i = j;
                    continue;
                }
            }
        }
        out.push('%');
        i += 1;
    }
    out
}

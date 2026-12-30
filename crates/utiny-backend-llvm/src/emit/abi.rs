//! Target ABI classification, signature lowering, and varargs helper emission.

use std::collections::BTreeMap;

use utiny_abi::{
    AbiClass, ArgPassMode, CcId, FieldLayout, ScalarAbiKind, TargetSpec, TypeLayout,
    classify_aggregate,
};
use utiny_base::diagnostic::DiagnosticResult;
use utiny_ir::ssa::arena::TypeId;
use utiny_ir::ssa::inst::CallingConv;
use utiny_ir::ssa::types::{FloatKind, SsaType, SsaTypeTable};

use crate::emit::ModuleEmitter;
use crate::emit::fmt::is_aggregate;
use crate::spi::backend_codegen_error;

#[derive(Debug, Clone)]
pub(super) enum ParamAbi {
    Direct {
        llvm_ty: String,
    },
    Empty,
    DirectScalar {
        llvm_ty: String,
    },
    Hfa {
        llvm_ty: String,
    },
    Split {
        chunks: Vec<(u64, String)>,
        buf_bytes: u64,
        agg_size: u64,
    },
    Indirect {
        agg_llvm: String,
        byval: bool,
        align: u64,
    },
}

#[derive(Debug, Clone)]
pub(super) enum RetAbi {
    Void,
    Direct {
        llvm_ty: String,
    },
    Empty,
    DirectScalar {
        llvm_ty: String,
    },
    Hfa {
        llvm_ty: String,
    },
    Split {
        chunks: Vec<(u64, String)>,
        ret_llvm: String,
        buf_bytes: u64,
        agg_size: u64,
    },
    Indirect {
        agg_llvm: String,
        align: u64,
    },
}

#[derive(Debug, Clone)]
pub(super) struct FnAbiSig {
    pub(super) ret: RetAbi,
    pub(super) params: Vec<ParamAbi>,
    pub(super) variadic: bool,
    pub(super) rem_gpr: usize,
    pub(super) rem_xmm: usize,
}

impl<'a> ModuleEmitter<'a> {
    pub(super) fn uses_c_abi(cc: CallingConv) -> bool {
        matches!(cc, CallingConv::C | CallingConv::Wasm)
    }

    pub(super) fn effective_type_align(&self, ty: TypeId) -> u64 {
        if let Some(layout) = self.data.abi_layouts.get(&ty) {
            return layout.align.max(1);
        }
        self.data
            .types
            .align_of(&self.target, ty)
            .unwrap_or(1)
            .max(1)
    }

    pub(super) fn classify_fn_sig(
        &self,
        cc: CallingConv,
        params: &[TypeId],
        param_aligns: &[Option<u32>],
        ret_ty: TypeId,
        variadic: bool,
    ) -> DiagnosticResult<FnAbiSig> {
        let use_c_abi = Self::uses_c_abi(cc);
        let ret = if ret_ty == SsaTypeTable::VOID {
            RetAbi::Void
        } else if use_c_abi && is_aggregate(&self.data.types, ret_ty) {
            self.classify_ret_agg(ret_ty)?
        } else {
            RetAbi::Direct {
                llvm_ty: self.ty_str(ret_ty).to_owned(),
            }
        };
        let mut rem_gpr: usize = if matches!(ret, RetAbi::Indirect { .. }) {
            5
        } else {
            6
        };
        let mut rem_xmm: usize = 8;
        let is_sysv64 = use_c_abi && self.target.cc_id == CcId::Sysv64;
        let mut pabis = Vec::with_capacity(params.len());
        for (idx, &pty) in params.iter().enumerate() {
            let explicit_align = param_aligns.get(idx).copied().flatten();
            if use_c_abi && is_aggregate(&self.data.types, pty) {
                pabis.push(self.classify_param_agg(
                    pty,
                    explicit_align,
                    &mut rem_gpr,
                    &mut rem_xmm,
                )?);
            } else {
                if is_sysv64 {
                    consume_sysv64_scalar(&self.data.types, pty, &mut rem_gpr, &mut rem_xmm);
                }
                pabis.push(ParamAbi::Direct {
                    llvm_ty: self.ty_str(pty).to_owned(),
                });
            }
        }
        Ok(FnAbiSig {
            ret,
            params: pabis,
            variadic,
            rem_gpr,
            rem_xmm,
        })
    }

    pub(super) fn classify_param_agg(
        &self,
        ty: TypeId,
        explicit_align: Option<u32>,
        rem_gpr: &mut usize,
        rem_xmm: &mut usize,
    ) -> DiagnosticResult<ParamAbi> {
        let layout = flatten_ssa_layout(&self.data.types, &self.data.abi_layouts, &self.target, ty)
            .ok_or_else(|| {
                backend_codegen_error(
                    "E-ABI-CC-UNSUPPORTED",
                    format!("cannot compute ABI layout for aggregate t{}", ty.0),
                    "pass large or unsupported aggregates by pointer",
                )
            })?;
        let agg_llvm = self.ty_str(ty).to_owned();
        let default_min_align = if self.target.is_wasm() { 4 } else { 8 };
        let byval_align = layout
            .align
            .max(u64::from(explicit_align.unwrap_or(0)))
            .max(default_min_align);
        if layout.align > 16 || explicit_align.is_some_and(|a| a > 16) {
            return Ok(ParamAbi::Indirect {
                agg_llvm,
                byval: !matches!(self.target.cc_id, CcId::Aapcs64),
                align: byval_align,
            });
        }
        let plan = classify_aggregate(&self.target, &layout).map_err(|e| {
            backend_codegen_error(
                "E-ABI-CC-UNSUPPORTED",
                e.to_string(),
                "pass over-aligned aggregates by pointer",
            )
        })?;
        let is_sysv64 = self.target.cc_id == CcId::Sysv64;
        Ok(match plan.mode {
            ArgPassMode::Empty => ParamAbi::Empty,
            ArgPassMode::DirectScalar(k) => {
                if is_sysv64 {
                    let (need_gpr, need_xmm) = match k {
                        ScalarAbiKind::Float(_) => (0, 1),
                        ScalarAbiKind::Int(bits) if bits > 64 => {
                            (usize::from(bits).div_ceil(64), 0)
                        }
                        ScalarAbiKind::Int(_) | ScalarAbiKind::Pointer => (1, 0),
                    };
                    if need_gpr > *rem_gpr || need_xmm > *rem_xmm {
                        return Ok(ParamAbi::Indirect {
                            agg_llvm,
                            byval: true,
                            align: byval_align,
                        });
                    }
                    *rem_gpr -= need_gpr;
                    *rem_xmm -= need_xmm;
                }
                ParamAbi::DirectScalar {
                    llvm_ty: scalar_llvm(k).to_owned(),
                }
            }
            ArgPassMode::Hfa { elem, count } => ParamAbi::Hfa {
                llvm_ty: format!("[{count} x {}]", scalar_llvm(elem)),
            },
            ArgPassMode::Direct(classes) => {
                if is_sysv64 {
                    let need_gpr = classes
                        .iter()
                        .filter(|c| matches!(c, AbiClass::Integer))
                        .count();
                    let need_xmm = classes
                        .iter()
                        .filter(|c| matches!(c, AbiClass::Float))
                        .count();
                    if need_gpr > *rem_gpr || need_xmm > *rem_xmm {
                        return Ok(ParamAbi::Indirect {
                            agg_llvm,
                            byval: true,
                            align: byval_align,
                        });
                    }
                    *rem_gpr -= need_gpr;
                    *rem_xmm -= need_xmm;
                }
                let (buf_bytes, chunks) = direct_chunks(
                    self.target.cc_id,
                    layout.size,
                    &classes,
                    &layout.fields,
                    false,
                );
                ParamAbi::Split {
                    chunks,
                    buf_bytes,
                    agg_size: layout.size,
                }
            }
            ArgPassMode::Indirect => ParamAbi::Indirect {
                agg_llvm,
                byval: !matches!(self.target.cc_id, CcId::Aapcs64),
                align: byval_align,
            },
        })
    }

    fn classify_ret_agg(&self, ty: TypeId) -> DiagnosticResult<RetAbi> {
        let layout = flatten_ssa_layout(&self.data.types, &self.data.abi_layouts, &self.target, ty)
            .ok_or_else(|| {
                backend_codegen_error(
                    "E-ABI-CC-UNSUPPORTED",
                    format!("cannot compute ABI layout for aggregate return t{}", ty.0),
                    "return large or unsupported aggregates via out-pointer",
                )
            })?;
        let agg_llvm = self.ty_str(ty).to_owned();
        if layout.align > 16 {
            return Ok(RetAbi::Indirect {
                agg_llvm,
                align: layout.align.max(1),
            });
        }
        let plan = classify_aggregate(&self.target, &layout).map_err(|e| {
            backend_codegen_error(
                "E-ABI-CC-UNSUPPORTED",
                e.to_string(),
                "return over-aligned aggregates via out-pointer",
            )
        })?;
        Ok(match plan.mode {
            ArgPassMode::Empty => RetAbi::Empty,
            ArgPassMode::DirectScalar(k) => RetAbi::DirectScalar {
                llvm_ty: scalar_llvm(k).to_owned(),
            },
            ArgPassMode::Hfa { elem, count } => RetAbi::Hfa {
                llvm_ty: format!("[{count} x {}]", scalar_llvm(elem)),
            },
            ArgPassMode::Direct(classes) => {
                let (buf_bytes, chunks) = direct_chunks(
                    self.target.cc_id,
                    layout.size,
                    &classes,
                    &layout.fields,
                    true,
                );
                let ret_llvm = if chunks.len() == 1 {
                    chunks[0].1.clone()
                } else {
                    let parts: Vec<&str> = chunks.iter().map(|(_, t)| t.as_str()).collect();
                    format!("{{ {} }}", parts.join(", "))
                };
                RetAbi::Split {
                    chunks,
                    ret_llvm,
                    buf_bytes,
                    agg_size: layout.size,
                }
            }
            ArgPassMode::Indirect => RetAbi::Indirect {
                agg_llvm,
                // Never over-align sret slots beyond the aggregate's real alignment.
                align: layout.align.max(1),
            },
        })
    }

    pub(super) fn sig_ret_llvm(&self, sig: &FnAbiSig) -> String {
        match &sig.ret {
            RetAbi::Void | RetAbi::Empty | RetAbi::Indirect { .. } => "void".to_owned(),
            RetAbi::Direct { llvm_ty }
            | RetAbi::DirectScalar { llvm_ty }
            | RetAbi::Hfa { llvm_ty } => llvm_ty.clone(),
            RetAbi::Split { ret_llvm, .. } => ret_llvm.clone(),
        }
    }

    pub(super) fn sig_param_types_llvm(
        &self,
        sig: &FnAbiSig,
        names: Option<&[String]>,
    ) -> Vec<String> {
        let mut out = Vec::new();
        if let RetAbi::Indirect { agg_llvm, align } = &sig.ret {
            if names.is_some() {
                out.push(format!("ptr sret({agg_llvm}) align {align} %__sret"));
            } else {
                out.push(format!("ptr sret({agg_llvm}) align {align}"));
            }
        }
        for (idx, pabi) in sig.params.iter().enumerate() {
            let base_name = names.and_then(|ns| ns.get(idx)).map(String::as_str);
            match pabi {
                ParamAbi::Empty => {}
                ParamAbi::Direct { llvm_ty }
                | ParamAbi::DirectScalar { llvm_ty }
                | ParamAbi::Hfa { llvm_ty } => {
                    if let Some(n) = base_name {
                        out.push(format!("{llvm_ty} {n}"));
                    } else {
                        out.push(llvm_ty.clone());
                    }
                }
                ParamAbi::Split { chunks, .. } => {
                    for (ci, (_, cty)) in chunks.iter().enumerate() {
                        if let Some(n) = base_name {
                            out.push(format!("{cty} {n}_c{ci}"));
                        } else {
                            out.push(cty.clone());
                        }
                    }
                }
                ParamAbi::Indirect {
                    agg_llvm,
                    byval,
                    align,
                } => {
                    let attr = if *byval {
                        format!("ptr byval({agg_llvm}) align {align}")
                    } else {
                        "ptr".to_owned()
                    };
                    if let Some(n) = base_name {
                        out.push(format!("{attr} {n}"));
                    } else {
                        out.push(attr);
                    }
                }
            }
        }
        if sig.variadic {
            out.push("...".to_owned());
        }
        out
    }

    /// Bare parameter type list with NO parameter attributes (required in LLVM call function types).
    pub(super) fn sig_param_types_only(&self, sig: &FnAbiSig) -> Vec<String> {
        let mut out = Vec::new();
        if matches!(sig.ret, RetAbi::Indirect { .. }) {
            out.push("ptr".to_owned());
        }
        for pabi in &sig.params {
            match pabi {
                ParamAbi::Empty => {}
                ParamAbi::Direct { llvm_ty }
                | ParamAbi::DirectScalar { llvm_ty }
                | ParamAbi::Hfa { llvm_ty } => out.push(llvm_ty.clone()),
                ParamAbi::Split { chunks, .. } => {
                    for (_, cty) in chunks {
                        out.push(cty.clone());
                    }
                }
                ParamAbi::Indirect { .. } => out.push("ptr".to_owned()),
            }
        }
        if sig.variadic {
            out.push("...".to_owned());
        }
        out
    }

    pub(super) fn emit_va_arg_helpers(&self, out: &mut String) {
        if self.va_arg_agg16_helper {
            out.push_str(
                "define private void @__utiny_va_arg_x86_64_agg16(ptr %ap, ptr %out, i64 %sz, i64 %align) {\n\
entry:\n\
  %gp_off = load i32, ptr %ap, align 4\n\
  %in_reg = icmp ule i32 %gp_off, 32\n\
  br i1 %in_reg, label %from_reg, label %from_ovf\n\
from_reg:\n\
  %rsa_p = getelementptr i8, ptr %ap, i64 16\n\
  %rsa = load ptr, ptr %rsa_p, align 8\n\
  %gp_ext = zext i32 %gp_off to i64\n\
  %reg_src = getelementptr i8, ptr %rsa, i64 %gp_ext\n\
  %gp_next = add i32 %gp_off, 16\n\
  store i32 %gp_next, ptr %ap, align 4\n\
  br label %copy\n\
from_ovf:\n\
  %ovf_p = getelementptr i8, ptr %ap, i64 8\n\
  %ovf_raw = load ptr, ptr %ovf_p, align 8\n\
  %ovf_i = ptrtoint ptr %ovf_raw to i64\n\
  %al_m1 = add i64 %align, -1\n\
  %ovf_a = add i64 %ovf_i, %al_m1\n\
  %neg_al = sub i64 0, %align\n\
  %ovf_m = and i64 %ovf_a, %neg_al\n\
  %ovf_src = inttoptr i64 %ovf_m to ptr\n\
  %step_a = add i64 %sz, 7\n\
  %step = and i64 %step_a, -8\n\
  %ovf_next = getelementptr i8, ptr %ovf_src, i64 %step\n\
  store ptr %ovf_next, ptr %ovf_p, align 8\n\
  br label %copy\n\
copy:\n\
  %src = phi ptr [ %reg_src, %from_reg ], [ %ovf_src, %from_ovf ]\n\
  call void @llvm.memcpy.p0.p0.i64(ptr align 1 %out, ptr align 1 %src, i64 %sz, i1 false)\n\
  ret void\n\
}\n\n",
            );
        }
        if self.va_arg_fp16_helper {
            out.push_str(
                "define private void @__utiny_va_arg_x86_64_fp16(ptr %ap, ptr %out, i64 %sz, i64 %align) {\n\
entry:\n\
  %fp_off_p = getelementptr i8, ptr %ap, i64 4\n\
  %fp_off = load i32, ptr %fp_off_p, align 4\n\
  %in_reg = icmp ule i32 %fp_off, 144\n\
  br i1 %in_reg, label %from_reg, label %from_ovf\n\
from_reg:\n\
  %rsa_p = getelementptr i8, ptr %ap, i64 16\n\
  %rsa = load ptr, ptr %rsa_p, align 8\n\
  %fp_ext = zext i32 %fp_off to i64\n\
  %src0 = getelementptr i8, ptr %rsa, i64 %fp_ext\n\
  %src1 = getelementptr i8, ptr %src0, i64 16\n\
  %out1 = getelementptr i8, ptr %out, i64 8\n\
  %tail = sub i64 %sz, 8\n\
  call void @llvm.memcpy.p0.p0.i64(ptr align 1 %out, ptr align 1 %src0, i64 8, i1 false)\n\
  call void @llvm.memcpy.p0.p0.i64(ptr align 1 %out1, ptr align 1 %src1, i64 %tail, i1 false)\n\
  %fp_next = add i32 %fp_off, 32\n\
  store i32 %fp_next, ptr %fp_off_p, align 4\n\
  ret void\n\
from_ovf:\n\
  %ovf_p = getelementptr i8, ptr %ap, i64 8\n\
  %ovf_raw = load ptr, ptr %ovf_p, align 8\n\
  %ovf_i = ptrtoint ptr %ovf_raw to i64\n\
  %al_m1 = add i64 %align, -1\n\
  %ovf_a = add i64 %ovf_i, %al_m1\n\
  %neg_al = sub i64 0, %align\n\
  %ovf_m = and i64 %ovf_a, %neg_al\n\
  %ovf_src = inttoptr i64 %ovf_m to ptr\n\
  %step_a = add i64 %sz, 7\n\
  %step = and i64 %step_a, -8\n\
  %ovf_next = getelementptr i8, ptr %ovf_src, i64 %step\n\
  store ptr %ovf_next, ptr %ovf_p, align 8\n\
  call void @llvm.memcpy.p0.p0.i64(ptr align 1 %out, ptr align 1 %ovf_src, i64 %sz, i1 false)\n\
  ret void\n\
}\n\n",
            );
        }
        if self.va_arg_gp_fp_helper {
            out.push_str(
                "define private void @__utiny_va_arg_x86_64_gp_fp(ptr %ap, ptr %out, i64 %sz, i64 %align) {\n\
entry:\n\
  %gp_off = load i32, ptr %ap, align 4\n\
  %fp_off_p = getelementptr i8, ptr %ap, i64 4\n\
  %fp_off = load i32, ptr %fp_off_p, align 4\n\
  %in_gp = icmp ule i32 %gp_off, 40\n\
  %in_fp = icmp ule i32 %fp_off, 160\n\
  %in_reg = and i1 %in_gp, %in_fp\n\
  br i1 %in_reg, label %from_reg, label %from_ovf\n\
from_reg:\n\
  %rsa_p = getelementptr i8, ptr %ap, i64 16\n\
  %rsa = load ptr, ptr %rsa_p, align 8\n\
  %gp_ext = zext i32 %gp_off to i64\n\
  %fp_ext = zext i32 %fp_off to i64\n\
  %src0 = getelementptr i8, ptr %rsa, i64 %gp_ext\n\
  %src1 = getelementptr i8, ptr %rsa, i64 %fp_ext\n\
  %out1 = getelementptr i8, ptr %out, i64 8\n\
  %tail = sub i64 %sz, 8\n\
  call void @llvm.memcpy.p0.p0.i64(ptr align 1 %out, ptr align 1 %src0, i64 8, i1 false)\n\
  call void @llvm.memcpy.p0.p0.i64(ptr align 1 %out1, ptr align 1 %src1, i64 %tail, i1 false)\n\
  %gp_next = add i32 %gp_off, 8\n\
  %fp_next = add i32 %fp_off, 16\n\
  store i32 %gp_next, ptr %ap, align 4\n\
  store i32 %fp_next, ptr %fp_off_p, align 4\n\
  ret void\n\
from_ovf:\n\
  %ovf_p = getelementptr i8, ptr %ap, i64 8\n\
  %ovf_raw = load ptr, ptr %ovf_p, align 8\n\
  %ovf_i = ptrtoint ptr %ovf_raw to i64\n\
  %al_m1 = add i64 %align, -1\n\
  %ovf_a = add i64 %ovf_i, %al_m1\n\
  %neg_al = sub i64 0, %align\n\
  %ovf_m = and i64 %ovf_a, %neg_al\n\
  %ovf_src = inttoptr i64 %ovf_m to ptr\n\
  %step_a = add i64 %sz, 7\n\
  %step = and i64 %step_a, -8\n\
  %ovf_next = getelementptr i8, ptr %ovf_src, i64 %step\n\
  store ptr %ovf_next, ptr %ovf_p, align 8\n\
  call void @llvm.memcpy.p0.p0.i64(ptr align 1 %out, ptr align 1 %ovf_src, i64 %sz, i1 false)\n\
  ret void\n\
}\n\n",
            );
        }
        if self.va_arg_fp_gp_helper {
            out.push_str(
                "define private void @__utiny_va_arg_x86_64_fp_gp(ptr %ap, ptr %out, i64 %sz, i64 %align) {\n\
entry:\n\
  %gp_off = load i32, ptr %ap, align 4\n\
  %fp_off_p = getelementptr i8, ptr %ap, i64 4\n\
  %fp_off = load i32, ptr %fp_off_p, align 4\n\
  %in_gp = icmp ule i32 %gp_off, 40\n\
  %in_fp = icmp ule i32 %fp_off, 160\n\
  %in_reg = and i1 %in_gp, %in_fp\n\
  br i1 %in_reg, label %from_reg, label %from_ovf\n\
from_reg:\n\
  %rsa_p = getelementptr i8, ptr %ap, i64 16\n\
  %rsa = load ptr, ptr %rsa_p, align 8\n\
  %gp_ext = zext i32 %gp_off to i64\n\
  %fp_ext = zext i32 %fp_off to i64\n\
  %src0 = getelementptr i8, ptr %rsa, i64 %fp_ext\n\
  %src1 = getelementptr i8, ptr %rsa, i64 %gp_ext\n\
  %out1 = getelementptr i8, ptr %out, i64 8\n\
  %tail = sub i64 %sz, 8\n\
  call void @llvm.memcpy.p0.p0.i64(ptr align 1 %out, ptr align 1 %src0, i64 8, i1 false)\n\
  call void @llvm.memcpy.p0.p0.i64(ptr align 1 %out1, ptr align 1 %src1, i64 %tail, i1 false)\n\
  %gp_next = add i32 %gp_off, 8\n\
  %fp_next = add i32 %fp_off, 16\n\
  store i32 %gp_next, ptr %ap, align 4\n\
  store i32 %fp_next, ptr %fp_off_p, align 4\n\
  ret void\n\
from_ovf:\n\
  %ovf_p = getelementptr i8, ptr %ap, i64 8\n\
  %ovf_raw = load ptr, ptr %ovf_p, align 8\n\
  %ovf_i = ptrtoint ptr %ovf_raw to i64\n\
  %al_m1 = add i64 %align, -1\n\
  %ovf_a = add i64 %ovf_i, %al_m1\n\
  %neg_al = sub i64 0, %align\n\
  %ovf_m = and i64 %ovf_a, %neg_al\n\
  %ovf_src = inttoptr i64 %ovf_m to ptr\n\
  %step_a = add i64 %sz, 7\n\
  %step = and i64 %step_a, -8\n\
  %ovf_next = getelementptr i8, ptr %ovf_src, i64 %step\n\
  store ptr %ovf_next, ptr %ovf_p, align 8\n\
  call void @llvm.memcpy.p0.p0.i64(ptr align 1 %out, ptr align 1 %ovf_src, i64 %sz, i1 false)\n\
  ret void\n\
}\n\n",
            );
        }
        if self.va_arg_gp_helper {
            out.push_str(
                "define private ptr @__utiny_va_arg_x86_64_gp(ptr %ap, i64 %sz, i64 %align) {\n\
entry:\n\
  %gp_off = load i32, ptr %ap, align 4\n\
  %in_reg = icmp ule i32 %gp_off, 40\n\
  br i1 %in_reg, label %from_reg, label %from_ovf\n\
from_reg:\n\
  %rsa_p = getelementptr i8, ptr %ap, i64 16\n\
  %rsa = load ptr, ptr %rsa_p, align 8\n\
  %gp_ext = zext i32 %gp_off to i64\n\
  %reg_src = getelementptr i8, ptr %rsa, i64 %gp_ext\n\
  %gp_next = add i32 %gp_off, 8\n\
  store i32 %gp_next, ptr %ap, align 4\n\
  ret ptr %reg_src\n\
from_ovf:\n\
  %ovf_p = getelementptr i8, ptr %ap, i64 8\n\
  %ovf_raw = load ptr, ptr %ovf_p, align 8\n\
  %ovf_i = ptrtoint ptr %ovf_raw to i64\n\
  %al_m1 = add i64 %align, -1\n\
  %ovf_a = add i64 %ovf_i, %al_m1\n\
  %neg_al = sub i64 0, %align\n\
  %ovf_m = and i64 %ovf_a, %neg_al\n\
  %ovf_src = inttoptr i64 %ovf_m to ptr\n\
  %step_a = add i64 %sz, 7\n\
  %step = and i64 %step_a, -8\n\
  %ovf_next = getelementptr i8, ptr %ovf_src, i64 %step\n\
  store ptr %ovf_next, ptr %ovf_p, align 8\n\
  ret ptr %ovf_src\n\
}\n\n",
            );
        }
        if self.va_arg_fp_helper {
            out.push_str(
                "define private ptr @__utiny_va_arg_x86_64_fp(ptr %ap, i64 %sz, i64 %align) {\n\
entry:\n\
  %fp_off_p = getelementptr i8, ptr %ap, i64 4\n\
  %fp_off = load i32, ptr %fp_off_p, align 4\n\
  %in_reg = icmp ule i32 %fp_off, 160\n\
  br i1 %in_reg, label %from_reg, label %from_ovf\n\
from_reg:\n\
  %rsa_p = getelementptr i8, ptr %ap, i64 16\n\
  %rsa = load ptr, ptr %rsa_p, align 8\n\
  %fp_ext = zext i32 %fp_off to i64\n\
  %reg_src = getelementptr i8, ptr %rsa, i64 %fp_ext\n\
  %fp_next = add i32 %fp_off, 16\n\
  store i32 %fp_next, ptr %fp_off_p, align 4\n\
  ret ptr %reg_src\n\
from_ovf:\n\
  %ovf_p = getelementptr i8, ptr %ap, i64 8\n\
  %ovf_raw = load ptr, ptr %ovf_p, align 8\n\
  %ovf_i = ptrtoint ptr %ovf_raw to i64\n\
  %al_m1 = add i64 %align, -1\n\
  %ovf_a = add i64 %ovf_i, %al_m1\n\
  %neg_al = sub i64 0, %align\n\
  %ovf_m = and i64 %ovf_a, %neg_al\n\
  %ovf_src = inttoptr i64 %ovf_m to ptr\n\
  %step_a = add i64 %sz, 7\n\
  %step = and i64 %step_a, -8\n\
  %ovf_next = getelementptr i8, ptr %ovf_src, i64 %step\n\
  store ptr %ovf_next, ptr %ovf_p, align 8\n\
  ret ptr %ovf_src\n\
}\n\n",
            );
        }
        if self.va_arg_gp_off_helper {
            out.push_str(
                "define private void @__utiny_va_arg_x86_64_gp_off(ptr %ap, ptr %out, i64 %sz, i64 %align, i64 %dst_off) {\n\
entry:\n\
  %gp_off = load i32, ptr %ap, align 4\n\
  %in_reg = icmp ule i32 %gp_off, 40\n\
  br i1 %in_reg, label %from_reg, label %from_ovf\n\
from_reg:\n\
  %rsa_p = getelementptr i8, ptr %ap, i64 16\n\
  %rsa = load ptr, ptr %rsa_p, align 8\n\
  %gp_ext = zext i32 %gp_off to i64\n\
  %reg_src = getelementptr i8, ptr %rsa, i64 %gp_ext\n\
  %gp_next = add i32 %gp_off, 8\n\
  store i32 %gp_next, ptr %ap, align 4\n\
  %dst_p = getelementptr i8, ptr %out, i64 %dst_off\n\
  %rem = sub i64 %sz, %dst_off\n\
  %over = icmp ugt i64 %rem, 8\n\
  %copy_sz = select i1 %over, i64 8, i64 %rem\n\
  call void @llvm.memcpy.p0.p0.i64(ptr align 1 %dst_p, ptr align 1 %reg_src, i64 %copy_sz, i1 false)\n\
  ret void\n\
from_ovf:\n\
  %ovf_p = getelementptr i8, ptr %ap, i64 8\n\
  %ovf_raw = load ptr, ptr %ovf_p, align 8\n\
  %ovf_i = ptrtoint ptr %ovf_raw to i64\n\
  %al_m1 = add i64 %align, -1\n\
  %ovf_a = add i64 %ovf_i, %al_m1\n\
  %neg_al = sub i64 0, %align\n\
  %ovf_m = and i64 %ovf_a, %neg_al\n\
  %ovf_src = inttoptr i64 %ovf_m to ptr\n\
  %step_a = add i64 %sz, 7\n\
  %step = and i64 %step_a, -8\n\
  %ovf_next = getelementptr i8, ptr %ovf_src, i64 %step\n\
  store ptr %ovf_next, ptr %ovf_p, align 8\n\
  call void @llvm.memcpy.p0.p0.i64(ptr align 1 %out, ptr align 1 %ovf_src, i64 %sz, i1 false)\n\
  ret void\n\
}\n\n",
            );
        }
        if self.va_arg_fp_off_helper {
            out.push_str(
                "define private void @__utiny_va_arg_x86_64_fp_off(ptr %ap, ptr %out, i64 %sz, i64 %align, i64 %dst_off) {\n\
entry:\n\
  %fp_off_p = getelementptr i8, ptr %ap, i64 4\n\
  %fp_off = load i32, ptr %fp_off_p, align 4\n\
  %in_reg = icmp ule i32 %fp_off, 160\n\
  br i1 %in_reg, label %from_reg, label %from_ovf\n\
from_reg:\n\
  %rsa_p = getelementptr i8, ptr %ap, i64 16\n\
  %rsa = load ptr, ptr %rsa_p, align 8\n\
  %fp_ext = zext i32 %fp_off to i64\n\
  %reg_src = getelementptr i8, ptr %rsa, i64 %fp_ext\n\
  %fp_next = add i32 %fp_off, 16\n\
  store i32 %fp_next, ptr %fp_off_p, align 4\n\
  %dst_p = getelementptr i8, ptr %out, i64 %dst_off\n\
  %rem = sub i64 %sz, %dst_off\n\
  %over = icmp ugt i64 %rem, 8\n\
  %copy_sz = select i1 %over, i64 8, i64 %rem\n\
  call void @llvm.memcpy.p0.p0.i64(ptr align 1 %dst_p, ptr align 1 %reg_src, i64 %copy_sz, i1 false)\n\
  ret void\n\
from_ovf:\n\
  %ovf_p = getelementptr i8, ptr %ap, i64 8\n\
  %ovf_raw = load ptr, ptr %ovf_p, align 8\n\
  %ovf_i = ptrtoint ptr %ovf_raw to i64\n\
  %al_m1 = add i64 %align, -1\n\
  %ovf_a = add i64 %ovf_i, %al_m1\n\
  %neg_al = sub i64 0, %align\n\
  %ovf_m = and i64 %ovf_a, %neg_al\n\
  %ovf_src = inttoptr i64 %ovf_m to ptr\n\
  %step_a = add i64 %sz, 7\n\
  %step = and i64 %step_a, -8\n\
  %ovf_next = getelementptr i8, ptr %ovf_src, i64 %step\n\
  store ptr %ovf_next, ptr %ovf_p, align 8\n\
  call void @llvm.memcpy.p0.p0.i64(ptr align 1 %out, ptr align 1 %ovf_src, i64 %sz, i1 false)\n\
  ret void\n\
}\n\n",
            );
        }
        if self.va_arg_aapcs64_gp_helper {
            out.push_str(
                "define private ptr @__utiny_va_arg_aapcs64_gp(ptr %ap, i64 %sz, i64 %align) {\n\
entry:\n\
  %step_a = add i64 %sz, 7\n\
  %step = and i64 %step_a, -8\n\
  %gr_offs_p = getelementptr i8, ptr %ap, i64 24\n\
  %gr_offs = load i32, ptr %gr_offs_p, align 4\n\
  %has_reg = icmp slt i32 %gr_offs, 0\n\
  br i1 %has_reg, label %check_reg, label %from_stack\n\
check_reg:\n\
  %al32 = trunc i64 %align to i32\n\
  %al32_m1 = add i32 %al32, -1\n\
  %neg_al32 = sub i32 0, %al32\n\
  %gr_a = add i32 %gr_offs, %al32_m1\n\
  %gr_al = and i32 %gr_a, %neg_al32\n\
  %step32 = trunc i64 %step to i32\n\
  %gr_next = add i32 %gr_al, %step32\n\
  store i32 %gr_next, ptr %gr_offs_p, align 4\n\
  %fits = icmp sle i32 %gr_next, 0\n\
  br i1 %fits, label %from_reg, label %from_stack\n\
from_reg:\n\
  %gr_top_p = getelementptr i8, ptr %ap, i64 8\n\
  %gr_top = load ptr, ptr %gr_top_p, align 8\n\
  %gr_ext = sext i32 %gr_al to i64\n\
  %reg_src = getelementptr i8, ptr %gr_top, i64 %gr_ext\n\
  ret ptr %reg_src\n\
from_stack:\n\
  %ovf_raw = load ptr, ptr %ap, align 8\n\
  %ovf_i = ptrtoint ptr %ovf_raw to i64\n\
  %al_m1 = add i64 %align, -1\n\
  %ovf_a = add i64 %ovf_i, %al_m1\n\
  %neg_al = sub i64 0, %align\n\
  %ovf_m = and i64 %ovf_a, %neg_al\n\
  %ovf_src = inttoptr i64 %ovf_m to ptr\n\
  %ovf_next = getelementptr i8, ptr %ovf_src, i64 %step\n\
  store ptr %ovf_next, ptr %ap, align 8\n\
  ret ptr %ovf_src\n\
}\n\n",
            );
        }
        if self.va_arg_aapcs64_fp_helper {
            out.push_str(
                "define private ptr @__utiny_va_arg_aapcs64_fp(ptr %ap, i64 %align) {\n\
entry:\n\
  %vr_offs_p = getelementptr i8, ptr %ap, i64 28\n\
  %vr_offs = load i32, ptr %vr_offs_p, align 4\n\
  %has_reg = icmp slt i32 %vr_offs, 0\n\
  br i1 %has_reg, label %check_reg, label %from_stack\n\
check_reg:\n\
  %vr_next = add i32 %vr_offs, 16\n\
  store i32 %vr_next, ptr %vr_offs_p, align 4\n\
  %fits = icmp sle i32 %vr_next, 0\n\
  br i1 %fits, label %from_reg, label %from_stack\n\
from_reg:\n\
  %vr_top_p = getelementptr i8, ptr %ap, i64 16\n\
  %vr_top = load ptr, ptr %vr_top_p, align 8\n\
  %vr_ext = sext i32 %vr_offs to i64\n\
  %reg_src = getelementptr i8, ptr %vr_top, i64 %vr_ext\n\
  ret ptr %reg_src\n\
from_stack:\n\
  %ovf_raw = load ptr, ptr %ap, align 8\n\
  %ovf_i = ptrtoint ptr %ovf_raw to i64\n\
  %al_m1 = add i64 %align, -1\n\
  %ovf_a = add i64 %ovf_i, %al_m1\n\
  %neg_al = sub i64 0, %align\n\
  %ovf_m = and i64 %ovf_a, %neg_al\n\
  %ovf_src = inttoptr i64 %ovf_m to ptr\n\
  %ovf_next = getelementptr i8, ptr %ovf_src, i64 %align\n\
  store ptr %ovf_next, ptr %ap, align 8\n\
  ret ptr %ovf_src\n\
}\n\n",
            );
        }
        if self.va_arg_aapcs64_hfa_helper {
            out.push_str(
                "define private void @__utiny_va_arg_aapcs64_hfa(ptr %ap, ptr %out, i64 %elem_sz, i64 %count) {\n\
entry:\n\
  %vr_offs_p = getelementptr i8, ptr %ap, i64 28\n\
  %vr_offs = load i32, ptr %vr_offs_p, align 4\n\
  %has_reg = icmp slt i32 %vr_offs, 0\n\
  br i1 %has_reg, label %check_reg, label %from_stack\n\
check_reg:\n\
  %n_i32 = trunc i64 %count to i32\n\
  %vr_sz = mul i32 %n_i32, 16\n\
  %vr_next = add i32 %vr_offs, %vr_sz\n\
  store i32 %vr_next, ptr %vr_offs_p, align 4\n\
  %fits = icmp sle i32 %vr_next, 0\n\
  br i1 %fits, label %from_reg, label %from_stack\n\
from_reg:\n\
  %vr_top_p = getelementptr i8, ptr %ap, i64 16\n\
  %vr_top = load ptr, ptr %vr_top_p, align 8\n\
  %vr_ext = sext i32 %vr_offs to i64\n\
  %base = getelementptr i8, ptr %vr_top, i64 %vr_ext\n\
  br label %loop\n\
loop:\n\
  %idx = phi i64 [ 0, %from_reg ], [ %idx_next, %loop ]\n\
  %src_off = mul i64 %idx, 16\n\
  %dst_off = mul i64 %idx, %elem_sz\n\
  %sp = getelementptr i8, ptr %base, i64 %src_off\n\
  %dp = getelementptr i8, ptr %out, i64 %dst_off\n\
  call void @llvm.memcpy.p0.p0.i64(ptr align 1 %dp, ptr align 1 %sp, i64 %elem_sz, i1 false)\n\
  %idx_next = add i64 %idx, 1\n\
  %more = icmp ult i64 %idx_next, %count\n\
  br i1 %more, label %loop, label %done\n\
done:\n\
  ret void\n\
from_stack:\n\
  %raw_sz = mul i64 %elem_sz, %count\n\
  %step_a = add i64 %raw_sz, 7\n\
  %step = and i64 %step_a, -8\n\
  %ovf = load ptr, ptr %ap, align 8\n\
  %ovf_next = getelementptr i8, ptr %ovf, i64 %step\n\
  store ptr %ovf_next, ptr %ap, align 8\n\
  call void @llvm.memcpy.p0.p0.i64(ptr align 1 %out, ptr align 1 %ovf, i64 %raw_sz, i1 false)\n\
  ret void\n\
}\n\n",
            );
        }
    }
}

pub(super) fn flatten_ssa_layout(
    tt: &SsaTypeTable,
    abi_layouts: &BTreeMap<TypeId, TypeLayout>,
    target: &TargetSpec,
    ty: TypeId,
) -> Option<TypeLayout> {
    if let Some(layout) = abi_layouts.get(&ty) {
        return Some(layout.clone());
    }
    let size = tt.size_of(target, ty)?;
    let align = tt.align_of(target, ty)?;
    if size > 32 {
        return Some(TypeLayout {
            size,
            align,
            fields: Vec::new(),
        });
    }
    let mut fields = Vec::new();
    if !collect_flat_fields(tt, target, ty, 0, &mut fields) {
        return None;
    }
    Some(TypeLayout {
        size,
        align,
        fields,
    })
}

fn collect_flat_fields(
    tt: &SsaTypeTable,
    target: &TargetSpec,
    ty: TypeId,
    base_offset: u64,
    out: &mut Vec<FieldLayout>,
) -> bool {
    if tt.size_of(target, ty) == Some(0) {
        return true;
    }
    if out.len() > 64 {
        return false;
    }
    match tt.get(ty) {
        Some(SsaType::Int { bits }) => {
            if let Some(size) = tt.size_of(target, ty) {
                out.push(FieldLayout {
                    offset: base_offset,
                    size,
                    kind: ScalarAbiKind::Int(*bits),
                });
            }
            true
        }
        Some(SsaType::Float(kind)) => {
            let bits = match kind {
                FloatKind::F32 => 32,
                FloatKind::F64 => 64,
                FloatKind::F80 => 80,
            };
            if let Some(size) = tt.size_of(target, ty) {
                out.push(FieldLayout {
                    offset: base_offset,
                    size,
                    kind: ScalarAbiKind::Float(bits),
                });
            }
            true
        }
        Some(SsaType::Ptr) => {
            out.push(FieldLayout {
                offset: base_offset,
                size: u64::from(target.pointer_width),
                kind: ScalarAbiKind::Pointer,
            });
            true
        }
        Some(SsaType::Struct { fields, .. }) => {
            for (idx, &fty) in fields.iter().enumerate() {
                let Some(off) = tt.field_offset(target, ty, idx) else {
                    return false;
                };
                if !collect_flat_fields(tt, target, fty, base_offset + off, out) {
                    return false;
                }
            }
            true
        }
        Some(SsaType::Array { elem, len }) => {
            let Some(stride) = tt.size_of(target, *elem) else {
                return false;
            };
            if stride == 0 {
                return true;
            }
            if *len > 64 {
                return false;
            }
            for i in 0..*len {
                if !collect_flat_fields(tt, target, *elem, base_offset + i * stride, out) {
                    return false;
                }
            }
            true
        }
        _ => false,
    }
}

pub(super) fn consume_sysv64_scalar(
    types: &SsaTypeTable,
    ty: TypeId,
    rem_gpr: &mut usize,
    rem_xmm: &mut usize,
) {
    match types.get(ty) {
        Some(SsaType::Float(FloatKind::F80)) => {}
        Some(SsaType::Float(_)) => *rem_xmm = rem_xmm.saturating_sub(1),
        Some(SsaType::Int { bits }) => {
            let need = if *bits > 64 {
                usize::from(*bits).div_ceil(64)
            } else {
                1
            };
            if need <= *rem_gpr {
                *rem_gpr -= need;
            }
        }
        Some(SsaType::Ptr) => *rem_gpr = rem_gpr.saturating_sub(1),
        _ => {}
    }
}

pub(super) fn direct_chunks(
    cc: CcId,
    size: u64,
    classes: &[AbiClass],
    fields: &[FieldLayout],
    is_ret: bool,
) -> (u64, Vec<(u64, String)>) {
    match cc {
        CcId::Sysv64 => {
            let n_chunks = usize::try_from(size.div_ceil(8)).unwrap_or(0);
            let mut active_offs: Vec<u64> = Vec::with_capacity(classes.len());
            for eb in 0..n_chunks {
                let off = (eb as u64) * 8;
                if fields
                    .iter()
                    .any(|f| f.offset < off + 8 && f.offset + f.size.max(1) > off)
                {
                    active_offs.push(off);
                }
            }
            if active_offs.len() != classes.len() {
                active_offs = (0..classes.len()).map(|i| (i as u64) * 8).collect();
            }
            let chunks = classes
                .iter()
                .zip(active_offs)
                .map(|(cls, off)| {
                    let overlapping: Vec<&FieldLayout> = fields
                        .iter()
                        .filter(|f| f.offset < off + 8 && f.offset + f.size.max(1) > off)
                        .collect();
                    let occ_end = overlapping
                        .iter()
                        .map(|f| (f.offset + f.size).min(off + 8) - off)
                        .max()
                        .unwrap_or_else(|| size.saturating_sub(off).min(8))
                        .max(1);
                    let slot_bytes = size.saturating_sub(off).clamp(1, 8);
                    let llvm = match cls {
                        AbiClass::Float if occ_end <= 4 => "float".to_owned(),
                        AbiClass::Float
                            if !overlapping.is_empty()
                                && overlapping
                                    .iter()
                                    .all(|f| f.kind == ScalarAbiKind::Float(32)) =>
                        {
                            "<2 x float>".to_owned()
                        }
                        AbiClass::Float => "double".to_owned(),
                        AbiClass::Integer | AbiClass::Memory => {
                            let bytes = if occ_end <= 4 { occ_end } else { slot_bytes };
                            int_chunk_llvm(bytes).to_owned()
                        }
                    };
                    (off, llvm)
                })
                .collect();
            (size, chunks)
        }
        CcId::Aapcs64 => {
            if size <= 8 {
                if is_ret {
                    (size, vec![(0, int_chunk_llvm(size).to_owned())])
                } else {
                    (size.max(8), vec![(0, "i64".to_owned())])
                }
            } else {
                (16, vec![(0, "[2 x i64]".to_owned())])
            }
        }
        CcId::WasmAbi => (size, Vec::new()),
    }
}

fn int_chunk_llvm(bytes: u64) -> &'static str {
    match bytes {
        1 => "i8",
        2 => "i16",
        3 => "i24",
        4 => "i32",
        5 => "i40",
        6 => "i48",
        7 => "i56",
        _ => "i64",
    }
}

fn scalar_llvm(kind: ScalarAbiKind) -> &'static str {
    match kind {
        ScalarAbiKind::Int(1) => "i1",
        ScalarAbiKind::Int(8) => "i8",
        ScalarAbiKind::Int(16) => "i16",
        ScalarAbiKind::Int(32) => "i32",
        ScalarAbiKind::Int(128) => "i128",
        ScalarAbiKind::Int(_) => "i64",
        ScalarAbiKind::Float(32) => "float",
        ScalarAbiKind::Float(_) => "double",
        ScalarAbiKind::Pointer => "ptr",
    }
}

pub(super) fn effective_align(
    tt: &SsaTypeTable,
    target: &TargetSpec,
    ty: TypeId,
    explicit: u32,
) -> u32 {
    if explicit > 0 {
        explicit
    } else {
        tt.align_of(target, ty).unwrap_or(1).max(1) as u32
    }
}

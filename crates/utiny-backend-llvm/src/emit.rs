//! Direct LLVM 18 textual IR emitter consuming strictly `SsaModule<Verified>`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use utiny_abi::{
    AbiClass, ArgPassMode, CcId, FieldLayout, ScalarAbiKind, TargetSpec, TypeLayout,
    classify_aggregate,
};
use utiny_base::diagnostic::{DiagnosticLimits, DiagnosticResult};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_ir::ssa::arena::{BlockId, FuncId, GlobalId, SymbolRef, TypeId, ValueId};
use utiny_ir::ssa::inst::{
    AsmDialect, AtomicOrdering, AtomicRmwOp, BinOp, CallingConv, FCmpPred, FpCastOp, GepIndex,
    ICmpPred, InlineAsmPayload, Inst, InstNode, Linkage, Term, TrapCode, UnaryOp, VaOp,
};
use utiny_ir::ssa::module::{
    GlobalData, GlobalInit, SsaFunction, SsaModule, SsaModuleData, SymbolVisibility, Verified,
};
use utiny_ir::ssa::types::{FloatKind, SsaType, SsaTypeTable};
use utiny_ir::ssa::verify::SsaCfg;
use utiny_ir::ssa::visitor::{IrVisitor, walk_function, walk_global};

use crate::dwarf::{DebugFnScope, DwarfEmitter};
use crate::spi::{
    EmitOpts, EmittedUnit, backend_codegen_error, backend_config_error, validate_sanitizers,
};

struct RefCollector {
    syms: BTreeSet<SymbolRef>,
}

impl IrVisitor for RefCollector {
    fn visit_func_ref(&mut self, func: FuncId) {
        self.syms.insert(SymbolRef::Func(func));
    }

    fn visit_global_ref(&mut self, global: GlobalId) {
        self.syms.insert(SymbolRef::Global(global));
    }
}

fn collect_asm_tokens(text: &str, out: &mut BTreeSet<String>) {
    for tok in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.')) {
        if !tok.is_empty() {
            out.insert(tok.to_owned());
        }
    }
}

fn collect_referenced_symbols(data: &SsaModuleData) -> (BTreeSet<SymbolRef>, BTreeSet<String>) {
    let mut collector = RefCollector {
        syms: BTreeSet::new(),
    };
    let mut asm_tokens = BTreeSet::new();
    for asm in &data.module_asm {
        collect_asm_tokens(asm, &mut asm_tokens);
    }
    for (_, g) in data.globals.iter() {
        if !matches!(g.linkage, Linkage::ExternDecl | Linkage::ExternWeak) {
            walk_global(&mut collector, g);
        }
    }
    for (_, func) in data.functions.iter() {
        if !func.is_declaration {
            walk_function(&mut collector, func);
            for (_, block) in func.blocks.iter() {
                for node in &block.insts {
                    if let Inst::InlineAsm(asm) = &node.inst {
                        collect_asm_tokens(&asm.template, &mut asm_tokens);
                    }
                }
                if let Term::CallBr { asm, .. } = &block.term {
                    collect_asm_tokens(&asm.template, &mut asm_tokens);
                }
            }
        }
    }
    for alias in &data.aliases {
        collector.syms.insert(alias.target);
    }
    for &sym in &data.used_symbols {
        collector.syms.insert(sym);
    }
    (collector.syms, asm_tokens)
}

/// Emits deterministic LLVM 18 textual IR from a verified SSA module.
pub fn emit_ssa_module(
    module: &SsaModule<Verified>,
    opts: &EmitOpts,
) -> Result<EmittedUnit, DiagnosticBag> {
    let mut bag = DiagnosticBag::new(DiagnosticLimits::default());
    let triple_str = opts
        .target_triple
        .as_deref()
        .unwrap_or_else(|| module.target_triple());
    let Some(target) = TargetSpec::from_triple(triple_str) else {
        bag.push(*backend_config_error(
            "E-ABI-TARGET-UNSUPPORTED",
            format!("target triple `{triple_str}` is not supported"),
            "use x86_64-unknown-linux-gnu, aarch64-unknown-linux-gnu, aarch64-apple-darwin, or wasm32-unknown-unknown",
        ));
        return Err(bag);
    };
    let sanitizers = match validate_sanitizers(&opts.sanitizers) {
        Ok(s) => s,
        Err(d) => {
            bag.push(*d);
            return Err(bag);
        }
    };
    let codegen_flags =
        match utiny_base::workspace_model::validate_codegen_flags(&opts.codegen_flags) {
            Ok(f) => f,
            Err(d) => {
                bag.push(*d);
                return Err(bag);
            }
        };
    let code_model_kernel = codegen_flags.iter().any(|f| f == "-mcmodel=kernel");
    let no_red_zone = codegen_flags.iter().any(|f| f == "-mno-red-zone");
    let dso_local =
        code_model_kernel || utiny_base::workspace_model::codegen_flags_disable_pic(&codegen_flags);

    let data = module.data();
    let (referenced_syms, asm_tokens) = collect_referenced_symbols(data);
    let struct_names = build_struct_llvm_names(&data.types);
    let source_file = data.source_file.as_deref().unwrap_or(&data.module_id);
    let dwarf = opts.debug.then(|| DwarfEmitter::new(source_file));
    let mut ctx = ModuleEmitter {
        data,
        target,
        struct_names,
        sanitizers,
        dso_local,
        no_red_zone,
        referenced_syms,
        asm_tokens,
        cur_const_exprs: BTreeMap::new(),
        dwarf,
        intrinsics: BTreeSet::new(),
        va_arg_agg16_helper: false,
        va_arg_fp16_helper: false,
        va_arg_gp_fp_helper: false,
        va_arg_fp_gp_helper: false,
        va_arg_gp_helper: false,
        va_arg_fp_helper: false,
        va_arg_gp_off_helper: false,
        va_arg_fp_off_helper: false,
        va_arg_aapcs64_gp_helper: false,
        va_arg_aapcs64_fp_helper: false,
        va_arg_aapcs64_hfa_helper: false,
        scratch_seq: 0,
    };

    let alias_names: BTreeSet<&str> = data.aliases.iter().map(|a| a.name.as_str()).collect();
    let mut body = String::new();
    ctx.emit_struct_typedefs(&mut body);
    ctx.emit_globals(&mut body, &alias_names, &mut bag);
    if bag.has_errors() {
        return Err(bag);
    }
    let mut fn_body = String::new();
    for (raw_id, func) in data.functions.iter() {
        if func.is_declaration && alias_names.contains(func.name.as_str()) {
            continue;
        }
        let res = if func.is_declaration {
            ctx.emit_declaration(&mut fn_body, FuncId(raw_id), func)
        } else {
            ctx.emit_definition(&mut fn_body, FuncId(raw_id), func)
        };
        if let Err(d) = res {
            bag.push(*d);
        }
    }
    if let Err(d) = ctx.emit_aliases(&mut fn_body) {
        bag.push(*d);
    }
    ctx.emit_compiler_used(&mut fn_body);
    if bag.has_errors() {
        return Err(bag);
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "source_filename = \"{}\"",
        escape_llvm_str(source_file.as_bytes())
    );
    let _ = writeln!(out, "target datalayout = \"{}\"", target.datalayout);
    let _ = writeln!(out, "target triple = \"{}\"", target.triple);
    for asm in &data.module_asm {
        let _ = writeln!(out, "module asm \"{}\"", escape_llvm_str(asm.as_bytes()));
    }
    let _ = writeln!(out);
    ctx.emit_intrinsics(&mut out);
    out.push_str(&body);
    out.push_str(&fn_body);

    let mut extra_flags = Vec::new();
    let no_pic = utiny_base::workspace_model::codegen_flags_disable_pic(&codegen_flags);
    let pie_level = if no_pic {
        0
    } else {
        utiny_base::workspace_model::codegen_flags_pie_level(&codegen_flags)
    };
    let explicit_pic = !no_pic
        && codegen_flags
            .iter()
            .any(|f| matches!(f.as_str(), "-fPIC" | "-fpic" | "-fPIE" | "-fpie"));
    let emit_pic_flag = (opts.pic || explicit_pic) && !no_pic;
    if let Some(dwarf) = &mut ctx.dwarf {
        if emit_pic_flag {
            let pic_id = dwarf.alloc_id();
            dwarf.insert_node(pic_id, "!{i32 8, !\"PIC Level\", i32 2}".to_owned());
            extra_flags.push(pic_id);
        }
        if pie_level > 0 {
            let pie_id = dwarf.alloc_id();
            dwarf.insert_node(
                pie_id,
                format!("!{{i32 7, !\"PIE Level\", i32 {pie_level}}}"),
            );
            extra_flags.push(pie_id);
        }
        if code_model_kernel {
            let cm_id = dwarf.alloc_id();
            dwarf.insert_node(cm_id, "!{i32 1, !\"Code Model\", i32 2}".to_owned());
            extra_flags.push(cm_id);
        }
        dwarf.emit_metadata_footer(&mut out, &extra_flags);
    } else if emit_pic_flag || pie_level > 0 || code_model_kernel {
        let mut nodes = Vec::new();
        let mut refs = Vec::new();
        if emit_pic_flag {
            refs.push(format!("!{}", nodes.len()));
            nodes.push("!{i32 8, !\"PIC Level\", i32 2}".to_owned());
        }
        if pie_level > 0 {
            refs.push(format!("!{}", nodes.len()));
            nodes.push(format!("!{{i32 7, !\"PIE Level\", i32 {pie_level}}}"));
        }
        if code_model_kernel {
            refs.push(format!("!{}", nodes.len()));
            nodes.push("!{i32 1, !\"Code Model\", i32 2}".to_owned());
        }
        let _ = writeln!(out, "!llvm.module.flags = !{{{}}}", refs.join(", "));
        for (i, node) in nodes.iter().enumerate() {
            let _ = writeln!(out, "!{i} = {node}");
        }
    }

    Ok(EmittedUnit {
        backend_id: "llvm-ir-v3",
        target,
        llvm_ir: out,
        warnings: Vec::new(),
    })
}

#[derive(Debug, Clone)]
enum ParamAbi {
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
enum RetAbi {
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
struct FnAbiSig {
    ret: RetAbi,
    params: Vec<ParamAbi>,
    variadic: bool,
    rem_gpr: usize,
    rem_xmm: usize,
}

struct ModuleEmitter<'a> {
    data: &'a SsaModuleData,
    target: TargetSpec,
    struct_names: BTreeMap<TypeId, String>,
    sanitizers: Vec<String>,
    dso_local: bool,
    no_red_zone: bool,
    referenced_syms: BTreeSet<SymbolRef>,
    asm_tokens: BTreeSet<String>,
    cur_const_exprs: BTreeMap<ValueId, String>,
    dwarf: Option<DwarfEmitter>,
    intrinsics: BTreeSet<String>,
    va_arg_agg16_helper: bool,
    va_arg_fp16_helper: bool,
    va_arg_gp_fp_helper: bool,
    va_arg_fp_gp_helper: bool,
    va_arg_gp_helper: bool,
    va_arg_fp_helper: bool,
    va_arg_gp_off_helper: bool,
    va_arg_fp_off_helper: bool,
    va_arg_aapcs64_gp_helper: bool,
    va_arg_aapcs64_fp_helper: bool,
    va_arg_aapcs64_hfa_helper: bool,
    scratch_seq: u32,
}

impl<'a> ModuleEmitter<'a> {
    fn next_tmp(&mut self) -> String {
        let id = self.scratch_seq;
        self.scratch_seq += 1;
        format!("%t_abi_{id}")
    }

    fn ty_str(&self, ty: TypeId) -> String {
        match self.data.types.get(ty) {
            Some(SsaType::Void) => "void".to_owned(),
            Some(SsaType::Int { bits }) => format!("i{bits}"),
            Some(SsaType::Float(FloatKind::F32)) => "float".to_owned(),
            Some(SsaType::Float(FloatKind::F64)) => "double".to_owned(),
            Some(SsaType::Float(FloatKind::F80)) => "x86_fp80".to_owned(),
            Some(SsaType::Ptr) => "ptr".to_owned(),
            Some(SsaType::Array { elem, len }) => format!("[{len} x {}]", self.ty_str(*elem)),
            Some(SsaType::Struct { fields, packed, .. }) => {
                if let Some(name) = self.struct_names.get(&ty) {
                    format!("%{name}")
                } else {
                    let inner: Vec<String> = fields.iter().map(|&f| self.ty_str(f)).collect();
                    if *packed {
                        format!("<{{ {} }}>", inner.join(", "))
                    } else {
                        format!("{{ {} }}", inner.join(", "))
                    }
                }
            }
            Some(SsaType::Func { .. }) | None => "ptr".to_owned(),
        }
    }

    fn sym_name(&self, sym: SymbolRef) -> String {
        match sym {
            SymbolRef::Global(id) => self
                .data
                .globals
                .get(id.0)
                .map(|g| llvm_global_name(&g.name))
                .unwrap_or_else(|| format!("@g{}", id.0)),
            SymbolRef::Func(id) => self
                .data
                .functions
                .get(id.0)
                .map(|f| llvm_global_name(&f.name))
                .unwrap_or_else(|| format!("@f{}", id.0)),
        }
    }

    fn emit_struct_typedefs(&self, out: &mut String) {
        let mut any = false;
        for (&ty_id, name) in &self.struct_names {
            if let Some(SsaType::Struct { fields, packed, .. }) = self.data.types.get(ty_id) {
                let inner: Vec<String> = fields.iter().map(|&f| self.ty_str(f)).collect();
                if *packed {
                    let _ = writeln!(out, "%{name} = type <{{ {} }}>", inner.join(", "));
                } else {
                    let _ = writeln!(out, "%{name} = type {{ {} }}", inner.join(", "));
                }
                any = true;
            }
        }
        if any {
            let _ = writeln!(out);
        }
    }

    fn emit_globals(
        &self,
        out: &mut String,
        alias_names: &BTreeSet<&str>,
        bag: &mut DiagnosticBag,
    ) {
        let mut any = false;
        for (raw_id, g) in self.data.globals.iter() {
            if matches!(g.linkage, Linkage::ExternDecl | Linkage::ExternWeak)
                && alias_names.contains(g.name.as_str())
            {
                continue;
            }
            any = true;
            if let Err(d) = self.emit_one_global(out, GlobalId(raw_id), g) {
                bag.push(*d);
            }
        }
        if any {
            let _ = writeln!(out);
        }
    }

    fn is_extern_referenced(&self, sym: SymbolRef, name: &str) -> bool {
        self.referenced_syms.contains(&sym) || self.asm_tokens.contains(name)
    }

    fn emit_one_global(
        &self,
        out: &mut String,
        global_id: GlobalId,
        g: &GlobalData,
    ) -> DiagnosticResult<()> {
        let name = llvm_global_name(&g.name);
        let ty = self.ty_str(g.ty);
        let kind = if g.is_const { "constant" } else { "global" };
        let link = match g.linkage {
            Linkage::External => "",
            Linkage::Internal => "internal ",
            Linkage::Weak => "weak ",
            Linkage::ExternDecl => "external ",
            Linkage::ExternWeak => "extern_weak ",
        };
        let sec = g
            .section
            .as_deref()
            .map(|s| format!(", section \"{}\"", escape_llvm_str(s.as_bytes())))
            .unwrap_or_default();
        let align_val = if g.align > 0 {
            g.align
        } else {
            self.data.types.align_of(&self.target, g.ty).unwrap_or(1) as u32
        };
        let dso = if self.dso_local && matches!(g.linkage, Linkage::External | Linkage::ExternDecl)
        {
            "dso_local "
        } else {
            ""
        };
        let is_extern = matches!(g.linkage, Linkage::ExternDecl | Linkage::ExternWeak);
        let vis = if is_extern && !self.is_extern_referenced(SymbolRef::Global(global_id), &g.name)
        {
            ""
        } else {
            llvm_vis_prefix(
                g.linkage,
                self.data.symbol_visibility(SymbolRef::Global(global_id)),
            )
        };
        if is_extern {
            let _ = writeln!(
                out,
                "{name} = {link}{dso}{vis}{kind} {ty}{sec}, align {align_val}"
            );
        } else {
            let init = self.format_global_init(g.ty, &g.init)?;
            let _ = writeln!(
                out,
                "{name} = {link}{dso}{vis}{kind} {ty} {init}{sec}, align {align_val}"
            );
        }
        Ok(())
    }

    fn emit_aliases(&self, out: &mut String) -> DiagnosticResult<()> {
        if self.data.aliases.is_empty() {
            return Ok(());
        }
        for alias in &self.data.aliases {
            let link = match alias.linkage {
                Linkage::External => "",
                Linkage::Weak => "weak ",
                Linkage::Internal => "internal ",
                other => {
                    return Err(backend_codegen_error(
                        "E-NATIVE-UNSUPPORTED-TYPE",
                        format!("invalid alias linkage {other:?} on `{}`", alias.name),
                        "use External, Weak, or Internal linkage for SymbolAlias",
                    ));
                }
            };
            let vis = llvm_vis_prefix(alias.linkage, self.data.alias_visibility(&alias.name));
            let aname = llvm_global_name(&alias.name);
            match alias.target {
                SymbolRef::Func(fid) => {
                    let target = self.data.functions.get(fid.0).ok_or_else(|| {
                        backend_codegen_error(
                            "E-NATIVE-UNSUPPORTED-TYPE",
                            format!(
                                "alias `{}` references missing FuncId f{}",
                                alias.name, fid.0
                            ),
                            "verify SSA module before emitting LLVM IR",
                        )
                    })?;
                    let param_tys: Vec<TypeId> = target.params.iter().map(|p| p.ty).collect();
                    let param_aligns: Vec<Option<u32>> =
                        target.params.iter().map(|p| p.byval_align).collect();
                    let sig = self.classify_fn_sig(
                        target.calling_conv,
                        &param_tys,
                        &param_aligns,
                        target.ret_ty,
                        target.variadic,
                    )?;
                    let ret = self.sig_ret_llvm(&sig);
                    let params = self.sig_param_types_only(&sig).join(", ");
                    let tname = llvm_global_name(&target.name);
                    let _ = writeln!(
                        out,
                        "{aname} = {link}{vis}alias {ret} ({params}), ptr {tname}"
                    );
                }
                SymbolRef::Global(gid) => {
                    let target = self.data.globals.get(gid.0).ok_or_else(|| {
                        backend_codegen_error(
                            "E-NATIVE-UNSUPPORTED-TYPE",
                            format!(
                                "alias `{}` references missing GlobalId g{}",
                                alias.name, gid.0
                            ),
                            "verify SSA module before emitting LLVM IR",
                        )
                    })?;
                    let ty = self.ty_str(target.ty);
                    let tname = llvm_global_name(&target.name);
                    let _ = writeln!(out, "{aname} = {link}{vis}alias {ty}, ptr {tname}");
                }
            }
        }
        let _ = writeln!(out);
        Ok(())
    }

    fn emit_compiler_used(&self, out: &mut String) {
        if self.data.used_symbols.is_empty() {
            return;
        }
        let mut seen: BTreeSet<SymbolRef> = BTreeSet::new();
        let mut elems: Vec<String> = Vec::new();
        for &sym in &self.data.used_symbols {
            if !seen.insert(sym) {
                continue;
            }
            let name_opt = match sym {
                SymbolRef::Global(gid) => self
                    .data
                    .globals
                    .get(gid.0)
                    .filter(|g| {
                        !matches!(g.init, GlobalInit::Extern)
                            && !matches!(g.linkage, Linkage::ExternDecl | Linkage::ExternWeak)
                    })
                    .map(|g| g.name.as_str()),
                SymbolRef::Func(fid) => self
                    .data
                    .functions
                    .get(fid.0)
                    .filter(|f| !f.is_declaration)
                    .map(|f| f.name.as_str()),
            };
            if let Some(name) = name_opt {
                elems.push(format!("ptr {}", llvm_global_name(name)));
            }
        }
        if !elems.is_empty() {
            let _ = writeln!(
                out,
                "@llvm.compiler.used = appending global [{} x ptr] [{}], section \"llvm.metadata\"",
                elems.len(),
                elems.join(", ")
            );
            let _ = writeln!(out);
        }
    }

    fn format_global_init(&self, ty: TypeId, init: &GlobalInit) -> DiagnosticResult<String> {
        Ok(match init {
            GlobalInit::ZeroInit => "zeroinitializer".to_owned(),
            GlobalInit::Bytes(bytes) => format!("c\"{}\"", escape_llvm_str(bytes)),
            GlobalInit::Int { ty: gty, value } => {
                if *gty == SsaTypeTable::PTR || ty == SsaTypeTable::PTR {
                    let ptr_bits = u16::from(self.target.pointer_width) * 8;
                    if *value == 0 {
                        "null".to_owned()
                    } else {
                        format!("inttoptr (i{ptr_bits} {value} to ptr)")
                    }
                } else {
                    format!("{value}")
                }
            }
            GlobalInit::Float { ty: fty, bits } => {
                format_float_const(&self.data.types, *fty, *bits)
            }
            GlobalInit::SymbolAddr(sym) => {
                let name = self.sym_name(*sym);
                if let Some(bits) = self.data.types.int_bits(ty) {
                    format!("ptrtoint (ptr {name} to i{bits})")
                } else {
                    name
                }
            }
            GlobalInit::SymbolOffset { sym, offset } => {
                let name = self.sym_name(*sym);
                let ptr_expr = if *offset == 0 {
                    name
                } else {
                    format!("getelementptr (i8, ptr {name}, i64 {offset})")
                };
                if let Some(bits) = self.data.types.int_bits(ty) {
                    format!("ptrtoint (ptr {ptr_expr} to i{bits})")
                } else {
                    ptr_expr
                }
            }
            GlobalInit::Aggregate(items) => match self.data.types.get(ty) {
                Some(SsaType::Array { elem, .. }) => {
                    let ety = self.ty_str(*elem);
                    let mut parts = Vec::with_capacity(items.len());
                    for item in items {
                        parts.push(format!("{ety} {}", self.format_global_init(*elem, item)?));
                    }
                    format!("[ {} ]", parts.join(", "))
                }
                Some(SsaType::Struct { fields, packed, .. }) => {
                    let mut parts = Vec::with_capacity(items.len());
                    for (&fty, item) in fields.iter().zip(items.iter()) {
                        parts.push(format!(
                            "{} {}",
                            self.ty_str(fty),
                            self.format_global_init(fty, item)?
                        ));
                    }
                    if *packed {
                        format!("<{{ {} }}>", parts.join(", "))
                    } else {
                        format!("{{ {} }}", parts.join(", "))
                    }
                }
                _ => {
                    return Err(backend_codegen_error(
                        "E-NATIVE-UNSUPPORTED-TYPE",
                        format!("aggregate initializer on non-aggregate type t{}", ty.0),
                        "ensure global type matches initializer",
                    ));
                }
            },
            GlobalInit::Extern => {
                return Err(backend_codegen_error(
                    "E-NATIVE-UNSUPPORTED-TYPE",
                    "GlobalInit::Extern cannot be rendered as a concrete initializer",
                    "use Linkage::ExternDecl for external globals",
                ));
            }
        })
    }

    fn emit_intrinsics(&self, out: &mut String) {
        if !self.intrinsics.is_empty() {
            for decl in &self.intrinsics {
                let _ = writeln!(out, "{decl}");
            }
            let _ = writeln!(out);
        }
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

    fn uses_c_abi(cc: CallingConv) -> bool {
        matches!(cc, CallingConv::C | CallingConv::Wasm)
    }

    fn effective_type_align(&self, ty: TypeId) -> u64 {
        if let Some(layout) = self.data.abi_layouts.get(&ty) {
            return layout.align.max(1);
        }
        self.data
            .types
            .align_of(&self.target, ty)
            .unwrap_or(1)
            .max(1)
    }

    fn classify_fn_sig(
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
                llvm_ty: self.ty_str(ret_ty),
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
                    llvm_ty: self.ty_str(pty),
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

    fn classify_param_agg(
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
        let agg_llvm = self.ty_str(ty);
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
        let agg_llvm = self.ty_str(ty);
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

    fn sig_ret_llvm(&self, sig: &FnAbiSig) -> String {
        match &sig.ret {
            RetAbi::Void | RetAbi::Empty | RetAbi::Indirect { .. } => "void".to_owned(),
            RetAbi::Direct { llvm_ty }
            | RetAbi::DirectScalar { llvm_ty }
            | RetAbi::Hfa { llvm_ty } => llvm_ty.clone(),
            RetAbi::Split { ret_llvm, .. } => ret_llvm.clone(),
        }
    }

    fn sig_param_types_llvm(&self, sig: &FnAbiSig, names: Option<&[String]>) -> Vec<String> {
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
    fn sig_param_types_only(&self, sig: &FnAbiSig) -> Vec<String> {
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

    fn emit_declaration(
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

    fn emit_definition(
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

fn asm_constraint_allows_imm(raw: &str) -> bool {
    let c = raw.trim();
    if c.is_empty()
        || c.starts_with('=')
        || c.starts_with('*')
        || c.starts_with('~')
        || c.starts_with('!')
        || c.bytes().all(|b| b.is_ascii_digit())
    {
        return false;
    }
    let mut in_brace = false;
    for ch in c.chars() {
        match ch {
            '{' => in_brace = true,
            '}' => in_brace = false,
            _ if !in_brace
                && matches!(
                    ch,
                    'i' | 'n'
                        | 's'
                        | 'I'
                        | 'J'
                        | 'K'
                        | 'L'
                        | 'M'
                        | 'N'
                        | 'O'
                        | 'e'
                        | 'E'
                        | 'p'
                        | 'X'
                        | 'g'
                ) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn mask_bits(val: u128, bits: u32) -> u128 {
    if bits == 0 {
        0
    } else if bits >= 128 {
        val
    } else {
        val & ((1u128 << bits) - 1)
    }
}

fn sext_bits(val: u128, from_bits: u32) -> u128 {
    let raw = mask_bits(val, from_bits);
    if from_bits == 0 || from_bits >= 128 {
        raw
    } else if ((raw >> (from_bits - 1)) & 1) != 0 {
        raw | !((1u128 << from_bits) - 1)
    } else {
        raw
    }
}

fn build_struct_llvm_names(tt: &SsaTypeTable) -> BTreeMap<TypeId, String> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for (_, ty) in tt.iter() {
        if let SsaType::Struct {
            name: Some(name), ..
        } = ty
        {
            *counts.entry(name.clone()).or_insert(0) += 1;
        }
    }
    let mut used: BTreeSet<String> = BTreeSet::new();
    let mut out = BTreeMap::new();
    for (id, ty) in tt.iter() {
        if let SsaType::Struct {
            name: Some(name), ..
        } = ty
        {
            let base = if counts.get(name).copied().unwrap_or(0) == 1 {
                name.clone()
            } else {
                format!("{name}.t{}", id.0)
            };
            let chosen = if used.insert(base.clone()) {
                base
            } else {
                let mut suffix = 0_u32;
                loop {
                    let alt = format!("{base}.t{}_{suffix}", id.0);
                    if used.insert(alt.clone()) {
                        break alt;
                    }
                    suffix += 1;
                }
            };
            out.insert(id, llvm_ident_inner(&chosen));
        }
    }
    out
}

fn is_aggregate(tt: &SsaTypeTable, ty: TypeId) -> bool {
    matches!(
        tt.get(ty),
        Some(SsaType::Struct { .. } | SsaType::Array { .. })
    )
}

fn scalar_bit_width(tt: &SsaTypeTable, target: &TargetSpec, ty: TypeId) -> Option<u16> {
    match tt.get(ty)? {
        SsaType::Int { bits } => Some(*bits),
        SsaType::Float(FloatKind::F32) => Some(32),
        SsaType::Float(FloatKind::F64) => Some(64),
        SsaType::Float(FloatKind::F80) => Some(80),
        SsaType::Ptr => Some(u16::from(target.pointer_width) * 8),
        _ => None,
    }
}

fn flatten_ssa_layout(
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

fn consume_sysv64_scalar(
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

fn direct_chunks(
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

fn effective_align(tt: &SsaTypeTable, target: &TargetSpec, ty: TypeId, explicit: u32) -> u32 {
    if explicit > 0 {
        explicit
    } else {
        tt.align_of(target, ty).unwrap_or(1).max(1) as u32
    }
}

fn llvm_vis_prefix(linkage: Linkage, vis: SymbolVisibility) -> &'static str {
    if linkage == Linkage::Internal {
        return "";
    }
    match vis {
        SymbolVisibility::Default => "",
        SymbolVisibility::Hidden => "hidden ",
        SymbolVisibility::Protected => "protected ",
    }
}

fn cc_prefix(cc: CallingConv) -> &'static str {
    match cc {
        CallingConv::C | CallingConv::Wasm => "",
        CallingConv::Fast => "fastcc ",
    }
}

fn binop_str(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "add",
        BinOp::Sub => "sub",
        BinOp::Mul => "mul",
        BinOp::SDiv => "sdiv",
        BinOp::UDiv => "udiv",
        BinOp::SRem => "srem",
        BinOp::URem => "urem",
        BinOp::And => "and",
        BinOp::Or => "or",
        BinOp::Xor => "xor",
        BinOp::Shl => "shl",
        BinOp::LShr => "lshr",
        BinOp::AShr => "ashr",
        BinOp::FAdd => "fadd",
        BinOp::FSub => "fsub",
        BinOp::FMul => "fmul",
        BinOp::FDiv => "fdiv",
        BinOp::FRem => "frem",
    }
}

fn icmp_str(pred: ICmpPred) -> &'static str {
    match pred {
        ICmpPred::Eq => "eq",
        ICmpPred::Ne => "ne",
        ICmpPred::Slt => "slt",
        ICmpPred::Sle => "sle",
        ICmpPred::Sgt => "sgt",
        ICmpPred::Sge => "sge",
        ICmpPred::Ult => "ult",
        ICmpPred::Ule => "ule",
        ICmpPred::Ugt => "ugt",
        ICmpPred::Uge => "uge",
    }
}

fn fcmp_str(pred: FCmpPred) -> &'static str {
    match pred {
        FCmpPred::Oeq => "oeq",
        FCmpPred::One => "one",
        FCmpPred::Olt => "olt",
        FCmpPred::Ole => "ole",
        FCmpPred::Ogt => "ogt",
        FCmpPred::Oge => "oge",
        FCmpPred::Une => "une",
        FCmpPred::Ord => "ord",
        FCmpPred::Uno => "uno",
    }
}

fn fpcast_str(op: FpCastOp) -> &'static str {
    match op {
        FpCastOp::FpTrunc => "fptrunc",
        FpCastOp::FpExt => "fpext",
        FpCastOp::SIToFp => "sitofp",
        FpCastOp::UIToFp => "uitofp",
        FpCastOp::FpToSI => "fptosi",
        FpCastOp::FpToUI => "fptoui",
    }
}

fn ordering_str(ord: AtomicOrdering) -> &'static str {
    match ord {
        AtomicOrdering::Relaxed => "monotonic",
        AtomicOrdering::Acquire => "acquire",
        AtomicOrdering::Release => "release",
        AtomicOrdering::AcqRel => "acq_rel",
        AtomicOrdering::SeqCst => "seq_cst",
    }
}

fn rmw_str(op: AtomicRmwOp) -> &'static str {
    match op {
        AtomicRmwOp::Xchg => "xchg",
        AtomicRmwOp::Add => "add",
        AtomicRmwOp::Sub => "sub",
        AtomicRmwOp::And => "and",
        AtomicRmwOp::Or => "or",
        AtomicRmwOp::Xor => "xor",
        AtomicRmwOp::Min => "min",
        AtomicRmwOp::Max => "max",
        AtomicRmwOp::UMin => "umin",
        AtomicRmwOp::UMax => "umax",
    }
}

fn code_label(code: TrapCode) -> &'static str {
    match code {
        TrapCode::Unreachable => "unreachable",
        TrapCode::DivByZero => "div_by_zero",
        TrapCode::IntOverflow => "int_overflow",
        TrapCode::NullDeref => "null_deref",
        TrapCode::BoundsCheck => "bounds_check",
        TrapCode::ExplicitTrap => "explicit_trap",
    }
}

fn format_float_const(tt: &SsaTypeTable, ty: TypeId, bits: u128) -> String {
    match tt.get(ty) {
        Some(SsaType::Float(FloatKind::F32)) => {
            let f = f32::from_bits(bits as u32);
            let d = if f.is_nan() {
                f64::from_bits(0x7FF8_0000_0000_0000)
            } else {
                f as f64
            };
            format!("0x{:016X}", d.to_bits())
        }
        Some(SsaType::Float(FloatKind::F80)) => {
            format!("0xK{:020X}", bits & ((1u128 << 80) - 1))
        }
        _ => format!("0x{:016X}", bits as u64),
    }
}

fn llvm_ident_inner(name: &str) -> String {
    let bare = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '$' | '-'))
        && !name.as_bytes()[0].is_ascii_digit();
    if bare {
        name.to_owned()
    } else {
        format!("\"{}\"", escape_llvm_str(name.as_bytes()))
    }
}

fn llvm_global_name(name: &str) -> String {
    format!("@{}", llvm_ident_inner(name))
}

fn escape_llvm_str(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        match b {
            0x20..=0x21 | 0x23..=0x5b | 0x5d..=0x7e => out.push(b as char),
            _ => {
                let _ = write!(out, "\\{b:02X}");
            }
        }
    }
    out
}

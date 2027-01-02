//! Direct LLVM 18 textual IR emitter consuming strictly `SsaModule<Verified>`.

mod abi;
mod call_va;
mod fmt;
mod inst;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use utiny_abi::TargetSpec;
use utiny_base::diagnostic::{DiagnosticLimits, DiagnosticResult};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_ir::ssa::arena::{FuncId, GlobalId, SymbolRef, TypeId, ValueId};
use utiny_ir::ssa::inst::{Inst, Linkage, Term};
use utiny_ir::ssa::module::{GlobalData, GlobalInit, SsaModule, SsaModuleData, Verified};
use utiny_ir::ssa::types::{FloatKind, SsaType, SsaTypeTable};
use utiny_ir::ssa::visitor::{IrVisitor, walk_function, walk_global};

use crate::dwarf::DwarfEmitter;
use crate::emit::fmt::{
    build_struct_llvm_names, escape_llvm_str, format_float_const, llvm_global_name, llvm_vis_prefix,
};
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

fn collect_asm_tokens<'a>(text: &'a str, out: &mut BTreeSet<&'a str>) {
    for tok in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.')) {
        if !tok.is_empty() {
            out.insert(tok);
        }
    }
}

fn collect_referenced_symbols(data: &SsaModuleData) -> (BTreeSet<SymbolRef>, BTreeSet<&str>) {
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
    if !data.linker_used_symbols.is_empty() {
        for (gid, g) in data.globals.iter() {
            if data.linker_used_symbols.contains(g.name.as_str()) {
                collector.syms.insert(SymbolRef::Global(GlobalId(gid)));
            }
        }
        for (fid, f) in data.functions.iter() {
            if data.linker_used_symbols.contains(f.name.as_str()) {
                collector.syms.insert(SymbolRef::Func(FuncId(fid)));
            }
        }
    }
    (collector.syms, asm_tokens)
}

fn format_ssa_type(
    tt: &SsaTypeTable,
    struct_names: &BTreeMap<TypeId, String>,
    cache: &mut [Option<String>],
    ty: TypeId,
) -> String {
    if let Some(Some(hit)) = cache.get(ty.0 as usize) {
        return hit.clone();
    }
    let s = match tt.get(ty) {
        Some(SsaType::Void) => "void".to_owned(),
        Some(SsaType::Int { bits }) => format!("i{bits}"),
        Some(SsaType::Float(FloatKind::F32)) => "float".to_owned(),
        Some(SsaType::Float(FloatKind::F64)) => "double".to_owned(),
        Some(SsaType::Float(FloatKind::F80)) => "x86_fp80".to_owned(),
        Some(SsaType::Ptr) => "ptr".to_owned(),
        Some(SsaType::Array { elem, len }) => {
            let e = format_ssa_type(tt, struct_names, cache, *elem);
            format!("[{len} x {e}]")
        }
        Some(SsaType::Struct { fields, packed, .. }) => {
            if let Some(name) = struct_names.get(&ty) {
                format!("%{name}")
            } else {
                let mut out = String::with_capacity(fields.len() * 6 + 6);
                out.push_str(if *packed { "<{ " } else { "{ " });
                for (i, &f) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    let fs = format_ssa_type(tt, struct_names, cache, f);
                    out.push_str(&fs);
                }
                out.push_str(if *packed { " }>" } else { " }" });
                out
            }
        }
        Some(SsaType::Func { .. }) | None => "ptr".to_owned(),
    };
    if let Some(slot) = cache.get_mut(ty.0 as usize) {
        *slot = Some(s.clone());
    }
    s
}

fn build_ty_strs(tt: &SsaTypeTable, struct_names: &BTreeMap<TypeId, String>) -> Vec<String> {
    let n = tt.len();
    let mut cache: Vec<Option<String>> = vec![None; n];
    for raw_id in 0..n {
        if cache[raw_id].is_none() {
            let _ = format_ssa_type(tt, struct_names, &mut cache, TypeId(raw_id as u32));
        }
    }
    cache
        .into_iter()
        .map(|o| o.unwrap_or_else(|| "ptr".to_owned()))
        .collect()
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
    let ty_strs = build_ty_strs(&data.types, &struct_names);
    let source_file = data.source_file.as_deref().unwrap_or(&data.module_id);
    let dwarf = opts.debug.then(|| DwarfEmitter::new(source_file));
    let mut ctx = ModuleEmitter {
        data,
        target,
        struct_names,
        ty_strs,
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
    let est_globals = ctx.struct_names.len() * 64 + data.globals.len() * 96;
    let mut body = String::with_capacity(est_globals);
    ctx.emit_struct_typedefs(&mut body);
    ctx.emit_globals(&mut body, &alias_names, &mut bag);
    if bag.has_errors() {
        return Err(bag);
    }
    let est_insts: usize = data
        .functions
        .iter()
        .map(|(_, f)| {
            if f.is_declaration {
                64
            } else {
                f.blocks.iter().map(|(_, b)| b.insts.len() * 44 + 48).sum()
            }
        })
        .sum();
    let mut fn_body = String::with_capacity(est_insts);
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

    let mut out = String::with_capacity(body.len() + fn_body.len() + 512);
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

struct ModuleEmitter<'a> {
    data: &'a SsaModuleData,
    target: TargetSpec,
    struct_names: BTreeMap<TypeId, String>,
    ty_strs: Vec<String>,
    sanitizers: Vec<String>,
    dso_local: bool,
    no_red_zone: bool,
    referenced_syms: BTreeSet<SymbolRef>,
    asm_tokens: BTreeSet<&'a str>,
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
        let mut s = String::with_capacity(14);
        s.push_str("%t_abi_");
        crate::emit::fmt::push_u32(&mut s, id);
        s
    }

    #[inline]
    fn insert_intrinsic(&mut self, decl: &str) {
        if !self.intrinsics.contains(decl) {
            self.intrinsics.insert(decl.to_owned());
        }
    }

    #[inline]
    fn ty_str(&self, ty: TypeId) -> &str {
        self.ty_strs
            .get(ty.0 as usize)
            .map(String::as_str)
            .unwrap_or("ptr")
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
                out.push('%');
                out.push_str(name);
                out.push_str(if *packed { " = type <{ " } else { " = type { " });
                for (i, &f) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(self.ty_str(f));
                }
                out.push_str(if *packed { " }>\n" } else { " }\n" });
                any = true;
            }
        }
        if any {
            out.push('\n');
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
        let tls = if self.data.is_global_thread_local(global_id) {
            "thread_local "
        } else {
            ""
        };
        if is_extern {
            let _ = writeln!(
                out,
                "{name} = {link}{dso}{vis}{tls}{kind} {ty}{sec}, align {align_val}"
            );
        } else {
            let init = self.format_global_init(g.ty, &g.init)?;
            let _ = writeln!(
                out,
                "{name} = {link}{dso}{vis}{tls}{kind} {ty} {init}{sec}, align {align_val}"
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
        if !self.data.linker_used_symbols.is_empty() {
            let mut seen_names: BTreeSet<&str> = BTreeSet::new();
            let mut elems: Vec<String> = Vec::new();
            for name in &self.data.linker_used_symbols {
                let exists_concrete = self.data.globals.iter().any(|(_, g)| {
                    g.name == *name
                        && !matches!(g.init, GlobalInit::Extern)
                        && !matches!(g.linkage, Linkage::ExternDecl | Linkage::ExternWeak)
                }) || self
                    .data
                    .functions
                    .iter()
                    .any(|(_, f)| f.name == *name && !f.is_declaration)
                    || self.data.aliases.iter().any(|a| a.name == *name);
                if exists_concrete && seen_names.insert(name.as_str()) {
                    elems.push(format!("ptr {}", llvm_global_name(name)));
                }
            }
            if !elems.is_empty() {
                let _ = writeln!(
                    out,
                    "@llvm.used = appending global [{} x ptr] [{}], section \"llvm.metadata\"",
                    elems.len(),
                    elems.join(", ")
                );
                let _ = writeln!(out);
            }
        }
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
        self.emit_va_arg_helpers(out);
    }
}

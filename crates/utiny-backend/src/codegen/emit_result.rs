use super::*;

// ============================================================================
// Public entry points
// ============================================================================

pub struct EmitResult {
    pub text: String,
}

pub fn emit_program(program: &VerifiedIrV2, opts: &CodegenOptions) -> DiagnosticResult<String> {
    let ir = program.program();
    let profile = program.language_profile();
    let entry_policy = lookup_profile(profile)
        .map(|d| d.entry_policy)
        .unwrap_or(EntrySignaturePolicy::I32Return);
    let mut em = Emitter::new(&ir.type_table, opts, entry_policy);
    // Whole-program native-external imports (AC-NATIVE-07): populate the import
    // table so `CallExtern` sites (native library symbols) resolve to extern
    // `declare`s for the downstream native linker.
    em.module_imports = ir
        .extern_imports
        .iter()
        .map(|i| (i.symbol.clone(), i.params.clone(), i.results.clone()))
        .collect();
    em.scan_closures(ir)?;
    // A whole-program build that promises C ABI exports emits the same wrappers
    // and visibility discipline as a standalone module object (ABI-CC-05).
    if !ir.exports.is_empty() {
        em.plan_program_export_wrappers(ir);
        em.abi_module = true;
    }
    let mut out = String::new();
    em.emit_header(&mut out, &ir.snapshot_id);
    // Emit extern `declare`s for native-external imports so the native linker can
    // resolve them via `-L DIR -l LIB`.
    if !ir.extern_imports.is_empty() {
        for imp in &ir.extern_imports {
            let sig =
                abi_aggregate::extern_sig(&ir.type_table, &em.triple, &imp.params, &imp.results)?;
            let _ = writeln!(
                out,
                "declare {} {}({})",
                sig.ret,
                llvm_name(&imp.symbol),
                sig.params.join(", ")
            );
        }
        let _ = writeln!(out);
    }
    em.emit_runtime_decls(&mut out);
    for (idx, f) in ir.functions.iter().enumerate() {
        em.emit_function(&mut out, ir, idx, f)?;
    }
    if !ir.exports.is_empty() {
        em.emit_program_export_wrappers(&mut out, ir)?;
    }
    em.emit_entry_wrapper(&mut out, ir)?;
    em.emit_spawn_stubs(&mut out);
    em.emit_itables(&mut out, ir)?;
    // Interface deep-eq + dynamic-call dispatchers are emitted unconditionally
    // (emit_itables early-returns when there are no interfaces, so these must run
    // at the top level to avoid missing `@utiny_dyn_call_dispatch` / `__eq_<N>`).
    em.emit_iface_deep_eq(&mut out, ir)?;
    em.emit_dyn_call_dispatch(&mut out, ir)?;
    em.emit_string_globals(&mut out);
    em.emit_global_cells(&mut out);
    em.emit_dwarf_footer(&mut out);
    Ok(out)
}

pub fn emit_module(module: &VerifiedModuleIrV2, opts: &CodegenOptions) -> DiagnosticResult<String> {
    let m = module.module();
    let entry_policy = lookup_profile(&m.language_profile)
        .map(|d| d.entry_policy)
        .unwrap_or(EntrySignaturePolicy::I32Return);
    let mut em = Emitter::new(&m.local_type_table, opts, entry_policy);
    let program_view = ProgramIrV2 {
        target: m.target.clone(),
        snapshot_id: m.snapshot_id.clone(),
        data_model_version: m.data_model_version.clone(),
        type_rules_version: m.type_rules_version.clone(),
        numeric_semantics_version: m.numeric_semantics_version.clone(),
        type_table_digest: String::new(),
        aggregate_layout_digest: String::new(),
        lazy_functions: BTreeMap::new(),
        type_table: m.local_type_table.clone(),
        functions: m.functions.clone(),
        itables: m.itables.clone(),
        extern_imports: Vec::new(),
        exports: Default::default(),
        asm_units: m.asm_units.clone(),
    };
    // N-01b (AC-NATIVE-12): an entry-less module cannot run the
    // `__utiny_globals_init` chain, so its constant init segments become
    // static initializers on the module-level cells and the init functions
    // are absorbed. The linked whole-program path keeps the runtime chain.
    let gdefs = crate::pipeline::global_defs_fn::resolve_global_defs(module)?;
    {
        let mut ty_lower = TyLower::new(&m.local_type_table);
        let cell_tys: std::collections::BTreeMap<String, TypeId> = gdefs
            .defs
            .iter()
            .chain(gdefs.lits.iter())
            .map(|d| (d.name.clone(), d.content_ty))
            .collect();
        for d in &gdefs.defs {
            if let Some(k) = &d.init {
                let text = render_llvm_init(
                    &mut ty_lower,
                    &m.local_type_table,
                    &cell_tys,
                    d.content_ty,
                    k,
                    &mut em,
                    false,
                )?;
                em.global_cell_inits.insert(d.name.clone(), text);
            }
        }
        // String-literal backing buffers: private constant byte objects.
        for lit in &gdefs.lits {
            let Some(crate::pipeline::global_defs_fn::GlobalConst::Agg(items)) = &lit.init else {
                continue;
            };
            let mut bytes = Vec::with_capacity(items.len());
            for it in items {
                if let crate::pipeline::global_defs_fn::GlobalConst::Scalar { bits, .. } = it {
                    bytes.push(*bits as u8);
                }
            }
            let line = format!(
                "@\"utiny.g.{}\" = private global [{} x i8] c\"{}\", align 1",
                lit.name,
                bytes.len(),
                crate::codegen::escape_llvm_string(&bytes)
            );
            em.global_cells.insert(lit.name.clone(), line);
        }
    }
    let absorbed = gdefs.absorbed.clone();
    // Record module imports so `CallExtern { import_idx }` resolves to the extern symbol.
    em.module_imports = m
        .imports
        .iter()
        .map(|i| (i.symbol.clone(), i.params.clone(), i.results.clone()))
        .collect();
    em.scan_closures(&program_view)?;
    // ABI-SYM-06: the module export surface must not declare one public C
    // symbol twice, or plan_export_wrappers emits duplicate wrapper and
    // .utiny_internal definitions (SPEC-ABI-001 6.4).
    crate::abi_symbol_collision::ensure_unique_public_exports(std::slice::from_ref(module))?;
    em.plan_export_wrappers(module);
    em.abi_module = true;
    let mut out = String::new();
    em.emit_header(&mut out, &m.module_id);
    for imp in &m.imports {
        let sig =
            abi_aggregate::extern_sig(&m.local_type_table, &em.triple, &imp.params, &imp.results)?;
        let _ = writeln!(
            out,
            "declare {} {}({})",
            sig.ret,
            llvm_name(&imp.symbol),
            sig.params.join(", ")
        );
    }
    let _ = writeln!(out);
    em.emit_runtime_decls(&mut out);
    for (idx, f) in m.functions.iter().enumerate() {
        if absorbed.contains(&f.name) {
            continue;
        }
        em.emit_function(&mut out, &program_view, idx, f)?;
    }
    em.emit_export_wrappers(&mut out, module, &program_view)?;
    em.emit_iface_deep_eq(&mut out, &program_view)?;
    em.emit_dyn_call_dispatch(&mut out, &program_view)?;
    em.emit_string_globals(&mut out);
    em.emit_global_cells(&mut out);
    em.emit_dwarf_footer(&mut out);
    Ok(out)
}

/// N-01b (AC-NATIVE-12): renders one static initializer into LLVM constant
/// text for a cell whose content type is `content_ty`.
fn render_llvm_init(
    ty_lower: &mut TyLower,
    table: &TypeTable,
    cell_tys: &std::collections::BTreeMap<String, TypeId>,
    content_ty: TypeId,
    k: &crate::pipeline::global_defs_fn::GlobalConst,
    em: &mut Emitter,
    typed: bool,
) -> DiagnosticResult<String> {
    use crate::pipeline::global_defs_fn::GlobalConst;
    match k {
        GlobalConst::Null => Ok("zeroinitializer".to_owned()),
        GlobalConst::Scalar { ty, bits } => {
            let ty_text = ty_lower.ty(*ty)?;
            if typed {
                Ok(format!("{ty_text} {bits}"))
            } else {
                Ok(format!("{bits}"))
            }
        }
        GlobalConst::Float { ty, bits } => {
            let value = crate::pipeline::global_defs_fn::float_value(table, *ty, *bits);
            if typed {
                Ok(format!("{} {value:e}", ty_lower.ty(*ty)?))
            } else {
                Ok(format!("{value:e}"))
            }
        }
        GlobalConst::Str(bytes) => {
            let id = em.intern_string(bytes);
            if typed {
                Ok(format!("ptr @\"str{id}\""))
            } else {
                Ok(format!("@\"str{id}\""))
            }
        }
        GlobalConst::Agg(items) => {
            let resolved = table.unwrap_named(content_ty);
            match table.get(resolved) {
                Some(TypeKind::Array { elem, len }) => {
                    let mut parts = Vec::with_capacity(items.len());
                    for item in items {
                        // Array elements always carry their type in LLVM.
                        parts.push(render_llvm_init(
                            ty_lower, table, cell_tys, *elem, item, em, true,
                        )?);
                    }
                    if typed {
                        let et = ty_lower.ty(*elem)?;
                        Ok(format!("[{len} x {et}] [{}]", parts.join(", ")))
                    } else {
                        Ok(format!("[{}]", parts.join(", ")))
                    }
                }
                _ => Err(native_codegen_error(
                    "E-NATIVE-UNSUPPORTED-INST",
                    "an aggregate initializer over a non-array cell",
                    "keep the global initializer scalar or an array constant",
                )),
            }
        }
        GlobalConst::PtrCell { base, elem_offset } => {
            // The referenced cell's own content type decides the step type:
            // an array cell steps by its element, a scalar cell by itself.
            let base_ty = cell_tys.get(base).copied().unwrap_or(content_ty);
            let resolved = table.unwrap_named(base_ty);
            let step_ty = match table.get(resolved) {
                Some(TypeKind::Array { elem, .. }) => *elem,
                Some(TypeKind::Pointer { target, .. }) => *target,
                _ => base_ty,
            };
            let et = ty_lower.ty(step_ty)?;
            let gep = format!("getelementptr ({et}, ptr @\"utiny.g.{base}\", i64 {elem_offset})");
            if typed {
                Ok(format!("ptr {gep}"))
            } else {
                Ok(gep)
            }
        }
    }
}

// ============================================================================
// Type lowering
// ============================================================================

pub(super) struct TyLower<'a> {
    pub(super) table: &'a TypeTable,
    pub(super) cache: BTreeMap<TypeId, String>,
}

impl<'a> TyLower<'a> {
    pub(super) fn new(table: &'a TypeTable) -> Self {
        Self {
            table,
            cache: BTreeMap::new(),
        }
    }

    pub(super) fn kind(&self, ty: TypeId) -> DiagnosticResult<&'a TypeKind> {
        self.table
            .get(self.table.unwrap_named(ty))
            .ok_or_else(|| native_codegen_error("E-IR-TYPE-ID", "type id out of bounds", ""))
    }

    pub(super) fn resolved(&self, ty: TypeId) -> TypeId {
        self.table.unwrap_named(ty)
    }

    pub(super) fn ty(&mut self, ty: TypeId) -> DiagnosticResult<String> {
        if let Some(c) = self.cache.get(&ty) {
            return Ok(c.clone());
        }
        let resolved = self.resolved(ty);
        if resolved != ty {
            let inner = self.ty(resolved)?;
            self.cache.insert(ty, inner.clone());
            return Ok(inner);
        }
        let text = match self.kind(ty)? {
            TypeKind::Unit => "void".to_owned(),
            TypeKind::Bool => "i1".to_owned(),
            TypeKind::Int { width, .. } => match width {
                IntWidth::I8 => "i8".to_owned(),
                IntWidth::I16 => "i16".to_owned(),
                IntWidth::I32 => "i32".to_owned(),
                IntWidth::I64 => "i64".to_owned(),
            },
            TypeKind::Float { width } => match width {
                FloatWidth::F32 => "float".to_owned(),
                FloatWidth::F64 => "double".to_owned(),
            },
            TypeKind::Complex { elem } => match elem {
                FloatWidth::F32 => "{float, float}".to_owned(),
                FloatWidth::F64 => "{double, double}".to_owned(),
            },
            TypeKind::String => "{ptr, i64}".to_owned(),
            TypeKind::Slice { .. } => "{ptr, i64, i64}".to_owned(),
            TypeKind::Array { elem, len } => {
                let e = self.ty(*elem)?;
                format!("[{len} x {e}]")
            }
            TypeKind::Struct { fields, size, .. } => {
                if fields.iter().any(|f| f.bitfield.is_some()) {
                    format!("[{size} x i8]")
                } else {
                    let mut parts = Vec::with_capacity(fields.len());
                    for f in fields {
                        parts.push(self.ty(f.ty)?);
                    }
                    format!("{{{}}}", parts.join(", "))
                }
            }
            TypeKind::Union { size, .. } => format!("[{size} x i8]"),
            TypeKind::Enum { underlying, .. } => self.ty(*underlying)?,
            TypeKind::Pointer { .. } => "ptr".to_owned(),
            TypeKind::Func { is_closure, .. } => {
                if *is_closure {
                    "{ptr, ptr}".to_owned()
                } else {
                    "ptr".to_owned()
                }
            }
            TypeKind::Named { .. } => unreachable!("named resolved above"),
            TypeKind::Map { .. } => "ptr".to_owned(),
            TypeKind::Interface { .. } => "{ptr, ptr}".to_owned(),
            TypeKind::Chan { .. } => "ptr".to_owned(),
            TypeKind::Rc { .. } | TypeKind::RefCell { .. } => "ptr".to_owned(),
            TypeKind::TaggedEnum { .. } => {
                let size = self.size_of(ty);
                format!("[{size} x i8]")
            }
            // ADR-017 §2.2: boxed dynamic value = opaque pointer to a heap
            // `utiny_dyn_t` tagged union managed by `libutiny_rt_poly`.
            TypeKind::DynValue => "ptr".to_owned(),
        };
        self.cache.insert(ty, text.clone());
        Ok(text)
    }

    pub(super) fn ret_ty(&mut self, results: &[TypeId]) -> DiagnosticResult<String> {
        match results.len() {
            0 => Ok("void".to_owned()),
            1 => self.ty(results[0]),
            _ => {
                let mut parts = Vec::with_capacity(results.len());
                for &r in results {
                    parts.push(self.ty(r)?);
                }
                Ok(format!("{{{}}}", parts.join(", ")))
            }
        }
    }

    pub(super) fn int_bits_signed(&self, ty: TypeId) -> DiagnosticResult<(u8, bool)> {
        match self.kind(ty)? {
            TypeKind::Int { width, signed } => Ok((width.bits(), *signed)),
            TypeKind::Bool => Ok((1, false)),
            TypeKind::Enum { underlying, .. } => self.int_bits_signed(*underlying),
            _ => Err(native_codegen_error(
                "E-IR-TYPE",
                "expected integer type",
                "",
            )),
        }
    }

    pub(super) fn size_of(&self, ty: TypeId) -> u64 {
        self.table.size_of(ty).unwrap_or(1)
    }

    pub(super) fn align_of(&self, ty: TypeId) -> u64 {
        self.table.align_of(ty).unwrap_or(1)
    }
}

// ============================================================================
// Closure analysis
// ============================================================================

#[derive(Default)]
pub(super) struct ClosurePlan {
    /// Functions whose declared `params[0]` IS the captured env pointer (Go closure literals).
    pub(super) expects_env: BTreeSet<usize>,
    /// Functions needing a `$clo` env-compatible trampoline (Go plain func values).
    pub(super) trampoline: BTreeSet<usize>,
}

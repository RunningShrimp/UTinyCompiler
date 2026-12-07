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
    let mut out = String::new();
    em.emit_header(&mut out, &ir.snapshot_id);
    // Emit extern `declare`s for native-external imports so the native linker can
    // resolve them via `-L DIR -l LIB`.
    if !ir.extern_imports.is_empty() {
        let mut ctx = TyLower::new(&ir.type_table);
        for imp in &ir.extern_imports {
            let lowered_ret = ctx.ret_ty(&imp.results)?;
            let ret = abi_cc::ret_decl(&ir.type_table, &imp.results, &lowered_ret);
            let mut params = Vec::with_capacity(imp.params.len());
            for &p in &imp.params {
                let lowered = ctx.ty(p)?;
                params.push(abi_cc::typed(&ir.type_table, p, &lowered));
            }
            let _ = writeln!(
                out,
                "declare {} {}({})",
                ret,
                llvm_name(&imp.symbol),
                params.join(", ")
            );
        }
        let _ = writeln!(out);
    }
    em.emit_runtime_decls(&mut out);
    for (idx, f) in ir.functions.iter().enumerate() {
        em.emit_function(&mut out, ir, idx, f)?;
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
        type_table: m.local_type_table.clone(),
        functions: m.functions.clone(),
        itables: m.itables.clone(),
        extern_imports: Vec::new(),
    };
    // Record module imports so `CallExtern { import_idx }` resolves to the extern symbol.
    em.module_imports = m
        .imports
        .iter()
        .map(|i| (i.symbol.clone(), i.params.clone(), i.results.clone()))
        .collect();
    em.scan_closures(&program_view)?;
    let mut out = String::new();
    em.emit_header(&mut out, &m.module_id);
    for imp in &m.imports {
        let mut ctx = TyLower::new(&m.local_type_table);
        let lowered_ret = ctx.ret_ty(&imp.results)?;
        let ret = abi_cc::ret_decl(&m.local_type_table, &imp.results, &lowered_ret);
        let mut params = Vec::with_capacity(imp.params.len());
        for &p in &imp.params {
            let lowered = ctx.ty(p)?;
            params.push(abi_cc::typed(&m.local_type_table, p, &lowered));
        }
        let _ = writeln!(
            out,
            "declare {} {}({})",
            ret,
            llvm_name(&imp.symbol),
            params.join(", ")
        );
    }
    let _ = writeln!(out);
    em.emit_runtime_decls(&mut out);
    for (idx, f) in m.functions.iter().enumerate() {
        em.emit_function(&mut out, &program_view, idx, f)?;
    }
    em.emit_iface_deep_eq(&mut out, &program_view)?;
    em.emit_dyn_call_dispatch(&mut out, &program_view)?;
    em.emit_string_globals(&mut out);
    em.emit_dwarf_footer(&mut out);
    Ok(out)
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

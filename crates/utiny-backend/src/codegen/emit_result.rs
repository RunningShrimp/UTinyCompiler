use super::llvm_flex_guard_fn::{reject_flex_agg, reject_struct_byte_ptr};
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
        GlobalConst::UnionInit { .. } => {
            // N-03c: the llvm-ir route has no union aggregate lowering (the
            // c11-emit renderer owns designated union initializers). Keep the
            // documented refusal instead of silently initializing the first
            // member.
            Err(native_codegen_error(
                "E-NATIVE-UNSUPPORTED-INST",
                "a designated union member initializer",
                "use the c11-emit backend for entry-less objects with union initializers",
            ))
        }
        GlobalConst::FlexAgg { .. } => reject_flex_agg(),
        GlobalConst::FnAddr { name } => {
            // N-03 (2026-12-18): the address of a module function in
            // an initializer constant tree; the llvm-ir unlinked route
            // emits functions under their LIR names.
            let sym = format!("@{name}");
            Ok(if typed { format!("ptr {sym}") } else { sym })
        }
        GlobalConst::PtrCell { base, elem_offset } => {
            reject_struct_byte_ptr(table, cell_tys, base, *elem_offset)?;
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

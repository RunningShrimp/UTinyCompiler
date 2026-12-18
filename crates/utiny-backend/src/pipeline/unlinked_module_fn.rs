//! Unlinked per-module emission (`SPEC-NATIVE-001` AC-NATIVE-12, N-01
//! 2026-12-18): when no module exports the entry symbol, `--emit obj|llvm-ir|c11`
//! publishes the single verified module directly instead of linking a whole
//! program. The module's public exports carry their C ABI names through
//! `emit_module`'s export wrappers, and unresolved imports stay undefined
//! symbols for the downstream linker. Several modules cannot share one `--out`
//! path: deterministic usage error (`E-NATIVE-OBJ-MULTI-MODULE`).

use std::fs;
use std::path::Path;

use utiny_core::diagnostic::DiagnosticResult;
use utiny_ir::v2::VerifiedModuleIrV2;

use crate::spi::{
    CodegenBackend, CodegenOptions, EmitKind, PipelineInput, native_codegen_error,
    native_config_error,
};

use super::module_object_cache_fn::cached_module_object;
use super::native_build_options::{
    NativeBuildInfo, NativeBuildOptions, discover_driver, verify_lir_module,
};
use super::offline_info_fn::offline_info;
use super::toolchain_forms_fn::write_artifact;

pub fn build_native_unlinked_modules(
    modules: &[VerifiedModuleIrV2],
    out_path: &Path,
    emit: EmitKind,
    opts: &NativeBuildOptions,
    backend: &dyn CodegenBackend,
) -> DiagnosticResult<NativeBuildInfo> {
    if !backend.supports_emit(emit) {
        return Err(native_codegen_error(
            "E-NATIVE-EMIT-UNSUPPORTED",
            format!(
                "backend `{}` does not support emit form `{}`",
                backend.descriptor().backend_id,
                emit.as_str()
            ),
            "pick an emit form the backend lists in `BackendDescriptor::supported_emits`",
        ));
    }
    let mut sorted: Vec<&VerifiedModuleIrV2> = modules.iter().collect();
    sorted.sort_by(|a, b| a.module().module_id.cmp(&b.module().module_id));
    if sorted.len() != 1 {
        return Err(native_config_error(
            "E-NATIVE-OBJ-MULTI-MODULE",
            format!(
                "`--emit {}` without an entry symbol supports exactly one module, but this project has {} modules",
                emit.as_str(),
                sorted.len()
            ),
            "compile each translation unit from its own manifest, or provide an entry symbol to link the whole program",
        ));
    }
    let module = sorted[0];
    let cg_opts = CodegenOptions {
        debug: opts.debug,
        safety_checks: opts.safety_checks,
        opt_level: opts.opt_level,
        sources: opts.sources.clone(),
        target_triple: opts.target_triple.clone(),
    };
    match backend.pipeline_input() {
        PipelineInput::VerifiedIrV2 => {
            emit_verified_module(module, out_path, emit, &cg_opts, opts, backend)
        }
        PipelineInput::Lir => emit_lir_module(module, out_path, emit, &cg_opts, opts),
    }
}

/// The verified-IR-v2 route: per-module `.ll` text, then either the offline
/// text form or the cached per-module object.
fn emit_verified_module(
    module: &VerifiedModuleIrV2,
    out_path: &Path,
    emit: EmitKind,
    cg_opts: &CodegenOptions,
    opts: &NativeBuildOptions,
    backend: &dyn CodegenBackend,
) -> DiagnosticResult<NativeBuildInfo> {
    let text = backend
        .compile_module_ir(module, backend.text_emit(), cg_opts)?
        .text;
    if emit == backend.text_emit() {
        write_artifact(out_path, text.as_bytes(), backend.text_emit().as_str())?;
        return Ok(offline_info(out_path, emit, text, true));
    }
    // The only remaining form for a verified-IR backend is the raw object.
    let driver = discover_driver(opts)?;
    let obj_dir = object_cache_dir(opts)?;
    let (obj, _) = cached_module_object(
        backend.descriptor().backend_id,
        &driver,
        module,
        opts,
        &obj_dir,
        || driver.compile_ll_text_to_object(&text, opts.opt_level, opts.debug),
    )?;
    write_artifact(out_path, &obj, "object")?;
    Ok(NativeBuildInfo {
        exe_path: out_path.to_path_buf(),
        llvm_ir: text,
        runtime_archives: Vec::new(),
        zero_runtime: true,
        toolchain_fingerprint: driver.fingerprint().to_owned(),
        artifact_path: out_path.to_path_buf(),
        emit,
    })
}

/// The LIR route: wrap the single verified module into a whole-program IR,
/// verify it (`verify_ir_v2`, AC-NATIVE-03), lower to SSA, run the middle-end,
/// and emit C11 text (`--emit c11`) or the compiled object (`--emit obj`).
fn emit_lir_module(
    module: &VerifiedModuleIrV2,
    out_path: &Path,
    emit: EmitKind,
    cg_opts: &CodegenOptions,
    opts: &NativeBuildOptions,
) -> DiagnosticResult<NativeBuildInfo> {
    let c_text = module_c_text(module, cg_opts)?;
    if emit == EmitKind::C11 {
        write_artifact(out_path, c_text.as_bytes(), "c11")?;
        return Ok(offline_info(out_path, emit, String::new(), true));
    }
    let driver = discover_driver(opts)?;
    let obj = driver.compile_c_text_to_object(&c_text, opts.opt_level, opts.debug)?;
    write_artifact(out_path, &obj, "object")?;
    Ok(NativeBuildInfo {
        exe_path: out_path.to_path_buf(),
        llvm_ir: String::new(),
        runtime_archives: Vec::new(),
        zero_runtime: true,
        toolchain_fingerprint: driver.fingerprint().to_owned(),
        artifact_path: out_path.to_path_buf(),
        emit,
    })
}

/// Lowers the single verified module to SSA LIR (module-level entry, see
/// `lower_ir_functions`), runs the middle-end and re-verifies the SSA — the
/// same optimize + LIR-verify chain the whole-program LIR route uses
/// (AC-NATIVE-03).
fn module_c_text(
    module: &VerifiedModuleIrV2,
    cg_opts: &CodegenOptions,
) -> DiagnosticResult<String> {
    let m = module.module();
    let mut functions = utiny_lir::lower::lower_ir_functions(
        &m.functions,
        &m.imports,
        &m.local_type_table,
        &m.itables,
    )?;
    utiny_lir::passes::optimize(&mut functions, cg_opts.opt_level, cg_opts.safety_checks)?;
    verify_lir_module(&functions)?;
    // Whole-program builds reach the LIR backend through the compile_lir SPI;
    // the entry-less unlinked text additionally needs the exported C ABI names
    // and the static global definitions, which the SPI has no channel for, so
    // the pipeline calls the c11-emit emitter directly (both live in this
    // crate, N-01/N-01b 2026-12-18).
    let exported: std::collections::BTreeSet<String> = m
        .exports
        .iter()
        .filter(|e| e.is_public && !e.is_hidden)
        .map(|e| e.symbol.clone())
        .collect();
    let mut gdefs = crate::pipeline::global_defs_fn::resolve_global_defs(module)?;
    // N-04 (2026-12-18): fold the source storage class into the data
    // definitions — see `data_exports_fn` for why this applies on the
    // entry-less C route only (llvm-ir keeps its documented cell-naming gap,
    // linked routes keep the runtime init chain).
    crate::pipeline::global_defs_fn::apply_data_exports(&mut gdefs, &m.data_exports);
    // N-03c: extern-address thunks (`__utiny_thunk_<extern>`) give the VM a
    // unique local address for an extern function. The entry-less object must
    // reference the extern symbol directly — clang emits no trampoline — so
    // the emission drops the thunks, renders their addresses as the extern's
    // own name and declares the extern from the thunk's own signature. The
    // VM and the linked whole-program routes keep the thunks.
    let thunk_targets: Vec<(String, String)> = functions
        .iter()
        .filter(|f| f.name.starts_with("__utiny_thunk_"))
        .map(|f| {
            (
                f.name.clone(),
                f.name.trim_start_matches("__utiny_thunk_").to_owned(),
            )
        })
        .collect();
    // N-03: the emitted C name of every module function — exported functions
    // keep their LIR name, module-internal helpers stay positional. Global
    // definitions that store a function address must use the same mapping as
    // the emitted function definitions.
    let mut fn_names: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();
    let mut positional = 0usize;
    for f in functions.iter() {
        if f.name.starts_with("__utiny_thunk_") {
            continue;
        }
        let cname = if exported.contains(&f.name) {
            f.name.clone()
        } else {
            crate::c11::emit::fn_name(positional)
        };
        positional += 1;
        fn_names.insert(f.name.clone(), cname);
    }
    for (thunk, ext) in &thunk_targets {
        fn_names.insert(thunk.clone(), ext.clone());
    }
    // The extern declarations precede the data definitions so the address
    // initializers (`&extern_fn`) see a declared name.
    let mut global_defs: Vec<String> = thunk_targets
        .iter()
        .filter_map(|(thunk, ext)| {
            let tf = functions.iter().find(|f| &f.name == thunk)?;
            let params = if tf.params.is_empty() {
                "void".to_owned()
            } else {
                tf.params
                    .iter()
                    .map(|t| crate::c11::emit::types::c_type(*t))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let ret = tf
                .results
                .first()
                .map(|t| crate::c11::emit::types::c_type(*t))
                .unwrap_or_else(|| "void");
            Some(format!("extern {ret} {ext}({params});"))
        })
        .collect();
    global_defs.extend(crate::pipeline::global_defs_fn::render_module_data_defs(
        &m.local_type_table,
        &gdefs,
        &fn_names,
    )?);
    // N-01d: names referenced by module code but absent from the init
    // segments are extern-only declarations (C11 6.9.2) — the emitted C must
    // declare them `extern` so the object carries an undefined reference
    // instead of inventing a definition; the definition lives in another TU.
    // N-03: function-address references (`GlobalCell` of a function) are
    // skipped — functions are declared by the emitter's prototypes and the
    // forward declarations, never as `extern` objects.
    let defined: std::collections::BTreeSet<String> = gdefs
        .defs
        .iter()
        .chain(gdefs.lits.iter())
        .map(|d| d.name.clone())
        .collect();
    let mut seen_extern = std::collections::BTreeSet::new();
    for f in &m.functions {
        if f.name.starts_with("__utiny_globals_init") {
            continue;
        }
        for blk in &f.blocks {
            for inst in &blk.instructions {
                if let utiny_ir::v2::InstructionV2::GlobalCell { name, ptr_ty, .. } = inst {
                    if defined.contains(name) || !seen_extern.insert(name.clone()) {
                        continue;
                    }
                    if crate::pipeline::global_defs_fn::is_function_pointee(
                        &m.local_type_table,
                        *ptr_ty,
                    ) {
                        continue;
                    }
                    let (base, suffix) =
                        crate::pipeline::global_defs_fn::c_pointee(&m.local_type_table, *ptr_ty)?;
                    global_defs.push(format!("extern {base} {name}{suffix};"));
                }
            }
        }
    }
    let emitted: Vec<_> = functions
        .into_iter()
        .filter(|f| !f.name.starts_with("__utiny_thunk_"))
        .collect();
    crate::c11::emit_lir_module_to_c11_unlinked(
        &emitted,
        cg_opts,
        &exported,
        &global_defs,
        &gdefs.absorbed,
    )
}

fn object_cache_dir(opts: &NativeBuildOptions) -> DiagnosticResult<std::path::PathBuf> {
    let obj_dir = opts.cache_dir.join("v4").join("obj");
    fs::create_dir_all(&obj_dir).map_err(|e| {
        crate::spi::native_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!(
                "failed to create object cache dir `{}`: {e}",
                obj_dir.display()
            ),
            "check cache directory permissions",
        )
    })?;
    Ok(obj_dir)
}

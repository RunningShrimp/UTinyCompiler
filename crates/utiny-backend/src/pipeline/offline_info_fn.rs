use super::*;

/// The build info of a pure text form: nothing was compiled, linked or archived.
pub(super) fn offline_info(
    out_path: &Path,
    emit: EmitKind,
    text: String,
    zero_runtime: bool,
) -> NativeBuildInfo {
    NativeBuildInfo {
        exe_path: out_path.to_path_buf(),
        llvm_ir: text,
        runtime_archives: Vec::new(),
        zero_runtime,
        toolchain_fingerprint: String::new(),
        artifact_path: out_path.to_path_buf(),
        emit,
    }
}

// ============================================================================
// Per-module native pipeline (Phase 1 M3-e part B, AC-NATIVE-08)
// ============================================================================

/// Builds a verified multi-module project into a native executable by compiling
/// each module to its own cached `.o` and linking them (per-module Early Cutoff).
///
/// Determinism & Early Cutoff (AC-NATIVE-08):
/// - Modules are compiled in canonical `module_id` sorted order;
/// - Each module's `.o` is cached at `<cache>/v4/obj/mod_<key>.o`, where `key`
///   binds `(module_ir_digest, backend_id, target_triple, opt_level, debug,
///   safety_checks, toolchain_fingerprint)`. A module-private edit changes only
///   that module's digest → only that `.o` is recompiled; unchanged modules hit
///   the cache and are reused byte-for-byte;
/// - Global symbols (`utiny_dyn_call_dispatch` / `__eq_<N>` / itables) are emitted
///   with `private` linkage inside each module, so per-module objects link without
///   duplicate-symbol conflicts (each module is self-contained).
pub fn build_native_modular(
    modules: &[utiny_ir::v2::VerifiedModuleIrV2],
    entry_symbol: &str,
    out_path: &Path,
    opts: &NativeBuildOptions,
) -> DiagnosticResult<NativeBuildInfo> {
    use sha2::{Digest, Sha256};
    use utiny_ir::v2::link_modules_v2;

    // 1. Link the whole program (mandatory verify) for runtime scanning + glue.
    let mut sorted: Vec<&utiny_ir::v2::VerifiedModuleIrV2> = modules.iter().collect();
    sorted.sort_by(|a, b| a.module().module_id.cmp(&b.module().module_id));
    let first = sorted.first().ok_or_else(|| {
        crate::spi::native_config_error("E-LINK-ENTRY", "no modules provided", "")
    })?;
    let profile = first.module().language_profile.clone();
    let target = first.module().target.clone();
    let snapshot = first.module().snapshot_id.clone();
    let program = link_modules_v2(&profile, &target, &snapshot, entry_symbol, modules, &[])?;

    // 2. Runtime component scan on the linked whole program.
    let comps = required_components(program.program(), opts.safety_checks);
    let zero_runtime = comps.is_empty();

    let sanitizers = crate::spi::validate_sanitizers(&opts.sanitizers)?;
    let san_csv = sanitizers.join(",");

    // 3. Toolchain driver + runtime archives.
    let driver = ToolchainDriver::discover(ToolchainOptions {
        cc_override: opts.cc_override.clone(),
        linker_override: opts.linker_override.clone(),
        sysroot: opts.sysroot.clone(),
        target_triple_override: opts.target_triple.clone(),
    })?;
    let mut runtime_archives: Vec<PathBuf> = Vec::new();
    for comp in &comps {
        let path = driver.ensure_runtime_object(
            *comp,
            &opts.cache_dir,
            opts.opt_level,
            opts.safety_checks,
            &sanitizers,
        )?;
        runtime_archives.push(path);
    }

    // 4. Per-module .o with Early Cutoff caching.
    let cg_opts = CodegenOptions {
        debug: opts.debug,
        safety_checks: opts.safety_checks,
        opt_level: opts.opt_level,
        sources: opts.sources.clone(),
        target_triple: opts.target_triple.clone(),
        sanitizers: sanitizers.clone(),
    };
    let obj_dir = opts.cache_dir.join("v4").join("obj");
    std::fs::create_dir_all(&obj_dir).map_err(|e| {
        crate::spi::native_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!(
                "failed to create object cache dir `{}`: {e}",
                obj_dir.display()
            ),
            "check cache directory permissions",
        )
    })?;
    let mut obj_bytes: Vec<Vec<u8>> = Vec::with_capacity(sorted.len());
    let mut ll_concat = String::new();
    for m in &sorted {
        let module = m.module();
        // module_ir_digest covers the FULL module (private bodies included), so a
        // private edit changes the key while an unchanged module keeps it.
        let module_bytes = serde_json::to_vec(module).expect("ModuleIrV2 serializable for digest");
        let module_digest = format!("{:x}", Sha256::digest(&module_bytes));
        let key_material = format!(
            "{module_digest}|llvm-ir|{}|{}|{}|{}|{}|san={san_csv}",
            driver.target_triple(),
            opts.opt_level,
            opts.debug,
            opts.safety_checks,
            driver.fingerprint()
        );
        let key = format!("{:x}", Sha256::digest(key_material.as_bytes()));
        let obj_path = obj_dir.join(format!("mod_{key}.o"));
        let bytes = if obj_path.is_file() {
            std::fs::read(&obj_path).map_err(|e| {
                crate::spi::native_codegen_error(
                    "E-NATIVE-TOOLCHAIN-FAILED",
                    format!("failed to read cached object `{}`: {e}", obj_path.display()),
                    "check cache directory permissions",
                )
            })?
        } else {
            let ll = codegen::emit_module(m, &cg_opts)?;
            ll_concat.push_str(&ll);
            let obj =
                driver.compile_ll_text_to_object(&ll, opts.opt_level, opts.debug, &sanitizers)?;
            let tmp = obj_dir.join(format!(".mod_{key}.o.tmp"));
            std::fs::write(&tmp, &obj).map_err(|e| {
                crate::spi::native_codegen_error(
                    "E-NATIVE-TOOLCHAIN-FAILED",
                    format!("failed to write object `{}`: {e}", tmp.display()),
                    "check cache directory permissions",
                )
            })?;
            std::fs::rename(&tmp, &obj_path).map_err(|e| {
                crate::spi::native_codegen_error(
                    "E-NATIVE-TOOLCHAIN-FAILED",
                    format!("failed to publish object `{}`: {e}", obj_path.display()),
                    "check cache directory permissions",
                )
            })?;
            obj
        };
        obj_bytes.push(bytes);
    }

    // 5. Link all module .o + runtime into the final executable.
    driver.link_executable(
        &obj_bytes,
        &runtime_archives,
        out_path,
        &opts.cache_dir,
        opts.debug,
        &opts.link_dirs,
        &opts.link_libs,
        &sanitizers,
    )?;

    Ok(NativeBuildInfo {
        exe_path: out_path.to_path_buf(),
        llvm_ir: ll_concat,
        runtime_archives,
        zero_runtime,
        toolchain_fingerprint: driver.fingerprint().to_owned(),
        artifact_path: out_path.to_path_buf(),
        emit: EmitKind::Executable,
    })
}

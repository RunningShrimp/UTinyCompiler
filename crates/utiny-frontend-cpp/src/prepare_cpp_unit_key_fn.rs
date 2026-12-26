use super::*;

pub(crate) fn prepare_cpp_unit_key(
    ws: &WorkspaceSnapshot,
    module: &ModuleSnapshot,
    dep_interfaces: &BTreeMap<String, String>,
) -> Result<UnitCacheInput, DiagnosticBag> {
    let (_, header_map) = cpp_header_map(ws);
    let mut inc_dirs = ws.include_dirs.clone();
    inc_dirs.extend(module.include_dirs.iter().cloned());
    let defs = cpp_defines(ws, module);

    let mut expanded_digests = Vec::with_capacity(module.files.len());
    let mut key_buf = Vec::new();
    key_buf.extend_from_slice(b"utiny.cpp20.unit.key.v1\0");
    key_buf.extend_from_slice(module.module_id.as_bytes());
    key_buf.push(0);

    let mut bag = DiagnosticBag::default();
    for fpath in &module.files {
        let Some(cf) = ws.snapshot.files.iter().find(|f| f.logical_path == *fpath) else {
            bag.push_boxed(Diagnostic::project_config(
                "E-PROJECT-MISSING-FILE",
                format!("module file missing from workspace snapshot: {fpath}"),
                "ensure all module files are captured in workspace snapshot",
            ));
            continue;
        };
        let Ok(src) = std::str::from_utf8(&cf.bytes) else {
            bag.push_boxed(Diagnostic::project_config(
                "E-INPUT-UTF8",
                format!("source file is not valid UTF-8: {fpath}"),
                "save source files as UTF-8",
            ));
            continue;
        };
        let unsupported = check_unsupported_includes(src, fpath, &mut bag);
        if unsupported {
            continue;
        }
        let (unit_opt, ubag) = utiny_frontend_cpreproc::preprocess_unit_bag_with_mode_and_forced(
            fpath,
            src,
            &header_map,
            &inc_dirs,
            &defs,
            utiny_frontend_cpreproc::CStandardMode::C23,
            &ws.forced_includes,
            Default::default(),
        );
        bag.merge(ubag);
        if let Some(unit) = unit_opt {
            let d = digest_bytes(unit.expanded.as_bytes());
            key_buf.extend_from_slice(fpath.as_bytes());
            key_buf.push(b':');
            key_buf.extend_from_slice(d.as_bytes());
            key_buf.push(b'\n');
            expanded_digests.push(d);
        }
    }
    if bag.has_errors() {
        return Err(bag);
    }
    for (k, v) in &defs {
        key_buf.extend_from_slice(b"D:");
        key_buf.extend_from_slice(k.as_bytes());
        key_buf.push(b'=');
        key_buf.extend_from_slice(v.as_bytes());
        key_buf.push(b'\n');
    }
    for inc in &inc_dirs {
        key_buf.extend_from_slice(b"I:");
        key_buf.extend_from_slice(inc.as_bytes());
        key_buf.push(b'\n');
    }
    for fi in &ws.forced_includes {
        key_buf.extend_from_slice(b"FI:");
        key_buf.extend_from_slice(fi.as_bytes());
        key_buf.push(b'\n');
    }
    for diag in bag.items() {
        key_buf.extend_from_slice(b"W:");
        if let Ok(encoded) = utiny_base::serde_json::to_vec(diag) {
            key_buf.extend_from_slice(&encoded);
        } else {
            key_buf.extend_from_slice(diag.code.as_bytes());
            key_buf.push(b':');
            key_buf.extend_from_slice(diag.severity.as_bytes());
            key_buf.push(b':');
            key_buf.extend_from_slice(diag.message.as_bytes());
        }
        key_buf.push(b'\n');
    }
    for (dep_id, dep_iface) in dep_interfaces {
        key_buf.extend_from_slice(b"dep:");
        key_buf.extend_from_slice(dep_id.as_bytes());
        key_buf.push(b'=');
        key_buf.extend_from_slice(dep_iface.as_bytes());
        key_buf.push(b'\n');
    }
    let source_digest = if expanded_digests.len() == 1 {
        expanded_digests.remove(0)
    } else {
        digest_bytes(&key_buf)
    };
    Ok(UnitCacheInput {
        source_digest,
        cache_key_material: key_buf,
    })
}

pub(crate) fn compile_cpp_unit(ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
    let (_, header_map) = cpp_header_map(ctx.workspace);
    let mut inc_dirs = ctx.workspace.include_dirs.clone();
    inc_dirs.extend(ctx.module.include_dirs.iter().cloned());
    let defs = cpp_defines(ctx.workspace, ctx.module);

    let mut bag = DiagnosticBag::new(ctx.limits);
    let mut preprocessed_units = Vec::with_capacity(ctx.module.files.len());
    let mut digest_material = Vec::new();
    let mut single_digest: Option<String> = None;

    for fpath in &ctx.module.files {
        let Some(cf) = ctx
            .workspace
            .snapshot
            .files
            .iter()
            .find(|f| f.logical_path == *fpath)
        else {
            bag.push_boxed(Diagnostic::project_config(
                "E-PROJECT-MISSING-FILE",
                format!("module file missing from workspace snapshot: {fpath}"),
                "ensure all module files are captured in workspace snapshot",
            ));
            continue;
        };
        let Ok(src) = std::str::from_utf8(&cf.bytes) else {
            bag.push_boxed(Diagnostic::project_config(
                "E-INPUT-UTF8",
                format!("source file is not valid UTF-8: {fpath}"),
                "save source files as UTF-8",
            ));
            continue;
        };
        let unsupported = check_unsupported_includes(src, fpath, &mut bag);
        if unsupported {
            continue;
        }
        let (unit_opt, ubag) = utiny_frontend_cpreproc::preprocess_unit_bag_with_mode_and_forced(
            fpath,
            src,
            &header_map,
            &inc_dirs,
            &defs,
            utiny_frontend_cpreproc::CStandardMode::C23,
            &ctx.workspace.forced_includes,
            ctx.limits,
        );
        bag.merge(ubag);
        if let Some(unit) = unit_opt {
            let d = digest_bytes(unit.expanded.as_bytes());
            digest_material.extend_from_slice(fpath.as_bytes());
            digest_material.push(b':');
            digest_material.extend_from_slice(d.as_bytes());
            digest_material.push(b'\n');
            if ctx.module.files.len() == 1 {
                single_digest = Some(d);
            }
            preprocessed_units.push((fpath.clone(), unit));
        }
    }

    let source_digest = single_digest.unwrap_or_else(|| digest_bytes(&digest_material));
    if bag.has_errors() {
        return FrontendUnitOutput {
            module_id: ctx.module.module_id.clone(),
            source_digest,
            interface_digest: String::new(),
            module_ir: None,
            facts: AnalysisFacts::default(),
            diagnostics: bag,
        };
    }

    let mut facts = AnalysisFacts::default();
    // Template instantiation recurses up to MAX_TEMPLATE_DEPTH (64) levels of
    // sema frames; on 2 MiB worker/test stacks that can overflow, so run the
    // frontend pipeline on a dedicated large-stack thread (rustc-style).
    let tu_inputs: Vec<(String, String)> = preprocessed_units
        .iter()
        .map(|(p, u)| (p.clone(), u.expanded.clone()))
        .collect();
    let module_id = ctx.module.module_id.clone();
    let (mod_opt, mut compile_bag) = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(64 * 1024 * 1024)
            .spawn_scoped(scope, || {
                lower::compile_tu_module_bag(
                    &module_id,
                    &tu_inputs,
                    ctx.target,
                    ctx.snapshot_id,
                    ctx.limits,
                    CPP20_PROFILE,
                )
            })
            .expect("spawn cpp20 frontend thread")
            .join()
            .unwrap_or_else(|e| std::panic::resume_unwind(e))
    });
    compile_bag.map_diagnostics(|d| {
        if let Some(ref primary) = d.primary {
            if let Some((_, unit)) = preprocessed_units.iter().find(|(p, _)| p == &primary.file) {
                utiny_frontend_cpreproc::attach_preproc_provenance(d, unit);
            }
        }
    });
    bag.merge(compile_bag);

    let interface_digest = mod_opt
        .as_ref()
        .map(|m| m.interface_digest.clone())
        .unwrap_or_default();
    let _ = &mut facts;

    FrontendUnitOutput {
        module_id: ctx.module.module_id.clone(),
        source_digest,
        interface_digest,
        module_ir: mod_opt,
        facts,
        diagnostics: bag,
    }
}

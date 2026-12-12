use super::import_spec::is_remote_module_path;
use super::*;

/// Multi-error variant of `prepare_multi_package_go1` collecting package/import/cycle/visibility
/// diagnostics into a `DiagnosticBag` and recording original source span maps for rewritten files.
pub fn prepare_multi_package_go1_bag(
    ws: &WorkspaceSnapshot,
    allow_virtual_stdlib: bool,
    limits: DiagnosticLimits,
) -> (Option<MultiPackagePlan>, DiagnosticBag) {
    let (mut headers, mut bag) = scan_workspace_go_packages_bag(ws, limits);
    let mut virtual_files: BTreeMap<String, CapturedFile> = BTreeMap::new();
    for f in &ws.snapshot.files {
        virtual_files.insert(f.logical_path.clone(), f.clone());
    }

    if allow_virtual_stdlib {
        let mut pending: Vec<String> = headers
            .values()
            .flat_map(|h| h.imports.iter().map(|i| i.path.clone()))
            .collect();
        while let Some(path) = pending.pop() {
            if headers.contains_key(&path) {
                continue;
            }
            if let Some(src) = utiny_stdlib::virtual_go_stdlib_source(&path) {
                let vfile = format!("__stdlib/{path}.go");
                let Ok(toks) = tokenize(src, &vfile) else {
                    continue;
                };
                let Ok((pkg_name, imps)) = parse_pkg_and_imports(&toks, &vfile) else {
                    continue;
                };
                for imp in &imps {
                    if !headers.contains_key(&imp.path) {
                        pending.push(imp.path.clone());
                    }
                }
                let bytes = src.as_bytes().to_vec();
                let digest = digest_bytes(&bytes);
                virtual_files.insert(
                    vfile.clone(),
                    CapturedFile {
                        logical_path: vfile.clone(),
                        bytes,
                        digest,
                    },
                );
                headers.insert(
                    path.clone(),
                    PackageHeader {
                        module_id: path,
                        package_name: pkg_name,
                        imports: imps,
                        files: vec![vfile],
                    },
                );
            }
        }
    }

    let local_mods: BTreeSet<String> = headers.keys().cloned().collect();
    let mut edges: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut imports_by_mod: BTreeMap<String, Vec<ImportSpec>> = BTreeMap::new();
    let mut stdlib_imports = BTreeSet::new();

    for (mid, hdr) in &headers {
        let mut deps = Vec::new();
        for imp in &hdr.imports {
            if local_mods.contains(&imp.path) {
                deps.push(imp.path.clone());
                if is_known_virtual_go_stdlib(&imp.path) {
                    stdlib_imports.insert(imp.path.clone());
                }
            } else if is_known_virtual_go_stdlib(&imp.path) {
                bag.push_boxed(utiny_frontend_spi::unsupported_feature(
                    &imp.file,
                    imp.span.clone(),
                    "stdlib.virtual_go1",
                    &format!(
                        "Go virtual stdlib package {:?} requires stdlib enabled",
                        imp.path
                    ),
                    "enable stdlib in workspace manifest or use go1/0.3",
                ));
            } else if is_unsupported_host_go_stdlib(&imp.path) {
                bag.push_boxed(utiny_frontend_spi::unsupported_feature(
                    &imp.file,
                    imp.span.clone(),
                    "stdlib.host_excluded",
                    &format!(
                        "host-dependent Go package {:?} is outside deterministic VM scope",
                        imp.path
                    ),
                    "use deterministic virtual stdlib packages only",
                ));
            } else if ws
                .module_path
                .as_deref()
                .is_some_and(|mp| imp.path == mp || imp.path.starts_with(&format!("{mp}/")))
            {
                let mut err = go1_error(
                    &imp.file,
                    imp.span.clone(),
                    "E-IMPORT-NOT-FOUND",
                    "import",
                    format!("workspace package {:?} not found", imp.path),
                );
                err.anchor = Some(format!("pkg:{mid}/import:{}", imp.path));
                bag.push_boxed(err);
            } else if is_remote_module_path(&imp.path) {
                let mut err = go1_error(
                    &imp.file,
                    imp.span.clone(),
                    "E-IMPORT-EXTERNAL-UNSUPPORTED",
                    "import",
                    format!(
                        "external remote import {:?} is not present in local workspace",
                        imp.path
                    ),
                );
                err.anchor = Some(format!("pkg:{mid}/import:{}", imp.path));
                bag.push_boxed(err);
            } else {
                let mut err = go1_error(
                    &imp.file,
                    imp.span.clone(),
                    "E-IMPORT-STDLIB-UNSUPPORTED",
                    "import",
                    format!(
                        "Go standard-library package {:?} is not implemented in the deterministic VM",
                        imp.path
                    ),
                );
                err.anchor = Some(format!("pkg:{mid}/import:{}", imp.path));
                bag.push_boxed(err);
            }
        }
        deps.sort();
        deps.dedup();
        edges.insert(mid.clone(), deps);
        imports_by_mod.insert(mid.clone(), hdr.imports.clone());
    }

    let cycles = find_cycles(&local_mods, &edges);
    for cycle in &cycles {
        let cycle_str = cycle.join(" -> ");
        let first_mod = &cycle[0];
        let (cfile, cspan) = headers[first_mod]
            .imports
            .first()
            .map(|i| (i.file.as_str(), i.span.clone()))
            .unwrap_or(("go.mod", 0..0));
        let mut err = go1_error(
            cfile,
            cspan,
            "E-DEP-CYCLE",
            "import",
            format!("import cycle not allowed: {cycle_str}"),
        );
        err.anchor = Some(format!("cycle:{cycle_str}"));
        bag.push_boxed(err);
    }

    if bag.has_errors() {
        return (None, bag);
    }

    let topo_layers = topo_layers_deps_first(&local_mods, &edges);
    let topo_order: Vec<String> = topo_layers.iter().flatten().cloned().collect();
    let file_map: BTreeMap<&str, &CapturedFile> =
        virtual_files.iter().map(|(k, f)| (k.as_str(), f)).collect();
    let mod_prefix: BTreeMap<String, String> = topo_order
        .iter()
        .enumerate()
        .map(|(idx, mid)| (mid.clone(), format!("__utpkg{idx}_")))
        .collect();

    let mut pkg_decls: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut pkg_init_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut package_interfaces: BTreeMap<String, (String, String)> = BTreeMap::new();
    for mid in &topo_order {
        let mut syms = BTreeSet::new();
        let mut init_cnt = 0_usize;
        let mut src_buf = Vec::new();
        let mut iface_buf = Vec::new();
        iface_buf.extend_from_slice(b"utiny.go1.iface.v1:");
        iface_buf.extend_from_slice(headers[mid].package_name.as_bytes());
        iface_buf.push(b'\n');
        for fpath in &headers[mid].files {
            let cf = file_map[fpath.as_str()];
            src_buf.extend_from_slice(fpath.as_bytes());
            src_buf.push(b':');
            src_buf.extend_from_slice(cf.digest.as_bytes());
            src_buf.push(b'\n');
            let src = std::str::from_utf8(&cf.bytes).expect("utf8");
            if let Ok(toks) = tokenize(src, fpath) {
                collect_top_level_decls(&toks, &mut syms, &mut init_cnt);
                if headers[mid].package_name != "main" {
                    collect_exported_interface(&toks, &mut iface_buf);
                }
            }
        }
        pkg_decls.insert(mid.clone(), syms);
        pkg_init_counts.insert(mid.clone(), init_cnt);
        if !stdlib_imports.contains(mid) {
            package_interfaces.insert(
                mid.clone(),
                (digest_bytes(&src_buf), digest_bytes(&iface_buf)),
            );
        }
    }

    let mut all_inits: Vec<String> = Vec::new();
    for mid in &topo_order {
        let cnt = pkg_init_counts[mid];
        let pref = &mod_prefix[mid];
        for k in 0..cnt {
            all_inits.push(format!("{pref}init_{k}"));
        }
    }

    let mut merged_files = Vec::new();
    let mut span_maps = BTreeMap::new();
    for wave in &topo_layers {
        for mid in wave {
            let hdr = &headers[mid];
            let is_main_pkg = hdr.package_name == "main";
            let my_prefix = &mod_prefix[mid];
            let my_syms = &pkg_decls[mid];
            let mut init_counter = 0_usize;
            for fpath in &hdr.files {
                let src = std::str::from_utf8(&file_map[fpath.as_str()].bytes).expect("utf8");
                let toks = match tokenize(src, fpath) {
                    Ok(t) => t,
                    Err(err) => {
                        bag.push_boxed(err);
                        continue;
                    }
                };
                match rewrite_go_file(
                    fpath,
                    src,
                    &toks,
                    is_main_pkg,
                    my_prefix,
                    my_syms,
                    &headers,
                    &mod_prefix,
                    &pkg_decls,
                    &mut init_counter,
                    if is_main_pkg { &all_inits } else { &[] },
                ) {
                    Ok((rewritten, smap)) => {
                        if !smap.is_empty() {
                            span_maps.insert(fpath.clone(), smap);
                        }
                        let bytes = rewritten.into_bytes();
                        let digest = digest_bytes(&bytes);
                        merged_files.push(CapturedFile {
                            logical_path: fpath.clone(),
                            bytes,
                            digest,
                        });
                    }
                    Err(err) => {
                        bag.push_boxed(err);
                    }
                }
            }
        }
    }

    if bag.has_errors() {
        return (None, bag);
    }

    (
        Some(MultiPackagePlan {
            topo_order,
            topo_layers,
            imports_by_mod,
            stdlib_imports,
            package_interfaces,
            merged_files,
            span_maps,
        }),
        bag,
    )
}

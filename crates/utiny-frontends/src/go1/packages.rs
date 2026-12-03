use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use utiny_core::diagnostic::{Diagnostic, DiagnosticLimits, DiagnosticResult, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::source::{CapturedFile, digest_bytes};
use utiny_core::workspace::WorkspaceSnapshot;

use super::{Token, go1_error, is_identifier, tokenize, tokenize_bag};

#[derive(Debug, Clone)]
pub struct ImportSpec {
    pub alias: Option<String>, // Some(".") = dot, Some("_") = blank, Some(name) = alias, None = default pkg name
    pub path: String,
    pub file: String,
    pub span: Range<usize>,
}

#[derive(Debug, Clone)]
pub struct PackageHeader {
    pub module_id: String,
    pub package_name: String,
    pub imports: Vec<ImportSpec>,
    pub files: Vec<String>,
}

pub type SpanMap = Vec<(Range<usize>, Range<usize>)>;

#[derive(Debug, Clone)]
pub struct MultiPackagePlan {
    pub topo_order: Vec<String>,
    pub topo_layers: Vec<Vec<String>>,
    pub imports_by_mod: BTreeMap<String, Vec<ImportSpec>>,
    pub stdlib_imports: BTreeSet<String>,
    /// Per-package `(source_digest, exported_interface_digest)` for Early Cutoff tracking.
    pub package_interfaces: BTreeMap<String, (String, String)>,
    pub merged_files: Vec<CapturedFile>,
    /// Optional per-file token span mappings `(rewritten_range, original_range)` for rewritten files.
    pub span_maps: BTreeMap<String, SpanMap>,
}

pub fn is_known_virtual_go_stdlib(path: &str) -> bool {
    matches!(
        path,
        "errors"
            | "cmp"
            | "math"
            | "strings"
            | "bytes"
            | "strconv"
            | "sort"
            | "slices"
            | "maps"
            | "unicode/utf8"
            | "fmt"
    )
}

pub fn is_unsupported_host_go_stdlib(path: &str) -> bool {
    matches!(
        path,
        "os" | "net"
            | "net/http"
            | "time"
            | "os/exec"
            | "syscall"
            | "runtime"
            | "io/fs"
            | "path/filepath"
    ) || path.starts_with("net/")
        || path.starts_with("os/")
}

/// Scans imports of every package in a `WorkspaceSnapshot` without running full compilation.
/// Used by both `go1/0.3` multi-package compilation and `utiny graph`.
pub fn scan_workspace_go_packages(
    ws: &WorkspaceSnapshot,
) -> DiagnosticResult<BTreeMap<String, PackageHeader>> {
    let (headers, bag) = scan_workspace_go_packages_bag(ws, DiagnosticLimits::default());
    if let Some(err) = bag.items().iter().find(|d| d.is_error()).cloned() {
        return Err(Box::new(err));
    }
    Ok(headers)
}

/// Prepares a multi-package `go1/0.3` workspace into deterministic topologically ordered
/// package-mangled sources (checking export visibility, import cycles, and `init()` ordering).
pub fn prepare_multi_package_go1(
    ws: &WorkspaceSnapshot,
    allow_virtual_stdlib: bool,
) -> DiagnosticResult<MultiPackagePlan> {
    let (plan, bag) =
        prepare_multi_package_go1_bag(ws, allow_virtual_stdlib, DiagnosticLimits::default());
    if let Some(err) = bag.items().iter().find(|d| d.is_error()).cloned() {
        return Err(Box::new(err));
    }
    Ok(plan.expect("successful Go1 multi-package preparation yields plan"))
}

/// Multi-error variant of `scan_workspace_go_packages` that collects diagnostics into a `DiagnosticBag`.
pub fn scan_workspace_go_packages_bag(
    ws: &WorkspaceSnapshot,
    limits: DiagnosticLimits,
) -> (BTreeMap<String, PackageHeader>, DiagnosticBag) {
    let mut bag = DiagnosticBag::new(limits);
    let mut recovery_steps = bag.limits().max_recovery_steps;
    let file_map: BTreeMap<&str, &CapturedFile> = ws
        .snapshot
        .files
        .iter()
        .map(|f| (f.logical_path.as_str(), f))
        .collect();
    let mut headers = BTreeMap::new();
    for m in &ws.modules {
        let mut pkg_name: Option<String> = None;
        let mut imports = Vec::new();
        for fpath in &m.files {
            let Some(cf) = file_map.get(fpath.as_str()) else {
                continue;
            };
            let Ok(src) = std::str::from_utf8(&cf.bytes) else {
                bag.push_boxed(Diagnostic::project_config(
                    "E-INPUT-UTF8",
                    format!("source file is not valid UTF-8: {fpath}"),
                    "save Go source files as UTF-8",
                ));
                continue;
            };
            let toks = tokenize_bag(src, fpath, &mut bag, &mut recovery_steps);
            match parse_pkg_and_imports(&toks, fpath) {
                Ok((pname, file_imports)) => {
                    if let Some(ref prev) = pkg_name {
                        if prev != &pname {
                            bag.push_boxed(go1_error(
                                fpath,
                                0..0,
                                "E-GO1-PACKAGE",
                                "bind",
                                format!(
                                    "directory contains conflicting package names {prev:?} and {pname:?}"
                                ),
                            ));
                        }
                    } else {
                        pkg_name = Some(pname);
                    }
                    imports.extend(file_imports);
                }
                Err(err) => {
                    bag.push_boxed(err);
                }
            }
        }
        headers.insert(
            m.module_id.clone(),
            PackageHeader {
                module_id: m.module_id.clone(),
                package_name: pkg_name.unwrap_or_else(|| "main".to_owned()),
                imports,
                files: m.files.clone(),
            },
        );
    }
    (headers, bag)
}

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
            if let Some(src) = crate::stdlib::virtual_go_stdlib_source(&path) {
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
                bag.push_boxed(crate::unsupported_feature(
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
                bag.push_boxed(crate::unsupported_feature(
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
            } else {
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

/// Remaps rewritten-file byte spans in a diagnostic back to original source byte offsets.
pub fn remap_diagnostic_spans(diag: &mut Diagnostic, span_maps: &BTreeMap<String, SpanMap>) {
    let map_range = |file: &str, start: usize, end: usize| -> Option<(usize, usize)> {
        let entries = span_maps.get(file)?;
        if entries.is_empty() {
            return None;
        }
        let mut orig_start = None;
        let mut orig_end = None;
        for (rw, orig) in entries {
            if rw.end > start && rw.start < end.max(start + 1) {
                orig_start = Some(orig_start.map_or(orig.start, |cur: usize| cur.min(orig.start)));
                orig_end = Some(orig_end.map_or(orig.end, |cur: usize| cur.max(orig.end)));
            }
        }
        orig_start.zip(orig_end)
    };
    if let Some(primary) = diag.primary.as_deref_mut() {
        if let Some((s, e)) = map_range(&primary.file, primary.start, primary.end) {
            primary.start = s;
            primary.end = e;
        }
    }
    for rel in diag.related.iter_mut() {
        if let Some((s, e)) = map_range(&rel.file, rel.start, rel.end) {
            rel.start = s;
            rel.end = e;
        }
    }
}

/// Appends canonical exported-only API declarations (signatures/types/consts/vars, excluding
/// function bodies and unexported symbols) into `out` to compute a stable `InterfaceDigest`.
fn collect_exported_interface(toks: &[Token<'_>], out: &mut Vec<u8>) {
    let mut i = 0;
    let mut depth = 0usize;
    while i < toks.len() {
        let t = toks[i].text;
        if t == "{" {
            depth += 1;
            i += 1;
            continue;
        }
        if t == "}" {
            depth = depth.saturating_sub(1);
            i += 1;
            continue;
        }
        if depth != 0 {
            i += 1;
            continue;
        }
        match t {
            "func" => {
                let sig_start = i;
                let mut j = i + 1;
                if toks.get(j).map(|x| x.text) == Some("(") {
                    let mut p = 0usize;
                    while j < toks.len() {
                        if toks[j].text == "(" {
                            p += 1;
                        } else if toks[j].text == ")" {
                            p -= 1;
                            if p == 0 {
                                j += 1;
                                break;
                            }
                        }
                        j += 1;
                    }
                }
                let is_pub = toks
                    .get(j)
                    .is_some_and(|x| is_identifier(x.text) && is_exported(x.text));
                // Advance to body `{` or `;`
                let mut sig_end = j;
                while sig_end < toks.len() && toks[sig_end].text != "{" && toks[sig_end].text != ";"
                {
                    sig_end += 1;
                }
                if is_pub {
                    for tok in &toks[sig_start..sig_end] {
                        out.extend_from_slice(tok.text.as_bytes());
                        out.push(b' ');
                    }
                    out.push(b'\n');
                }
                i = sig_end;
                continue;
            }
            "type" => {
                let start = i;
                let is_pub = toks
                    .get(i + 1)
                    .is_some_and(|x| is_identifier(x.text) && is_exported(x.text));
                let mut j = i + 1;
                let mut d = 0usize;
                while j < toks.len() {
                    if matches!(toks[j].text, "{" | "(" | "[") {
                        d += 1;
                    } else if matches!(toks[j].text, "}" | ")" | "]") {
                        d = d.saturating_sub(1);
                    } else if toks[j].text == ";" && d == 0 {
                        j += 1;
                        break;
                    }
                    j += 1;
                }
                if is_pub {
                    for tok in &toks[start..j] {
                        out.extend_from_slice(tok.text.as_bytes());
                        out.push(b' ');
                    }
                    out.push(b'\n');
                }
                i = j;
                continue;
            }
            "const" | "var" => {
                let start = i;
                let mut j = i + 1;
                let mut has_pub = false;
                if toks.get(j).map(|x| x.text) == Some("(") {
                    let mut d = 0usize;
                    while j < toks.len() {
                        if toks[j].text == "(" {
                            d += 1;
                        } else if toks[j].text == ")" {
                            d = d.saturating_sub(1);
                            if d == 0 {
                                j += 1;
                                break;
                            }
                        } else if d == 1 && is_identifier(toks[j].text) && is_exported(toks[j].text)
                        {
                            has_pub = true;
                        }
                        j += 1;
                    }
                } else {
                    if toks
                        .get(j)
                        .is_some_and(|x| is_identifier(x.text) && is_exported(x.text))
                    {
                        has_pub = true;
                    }
                    while j < toks.len() && toks[j].text != ";" {
                        j += 1;
                    }
                }
                if has_pub {
                    for tok in &toks[start..j] {
                        out.extend_from_slice(tok.text.as_bytes());
                        out.push(b' ');
                    }
                    out.push(b'\n');
                }
                i = j;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
}

fn parse_pkg_and_imports(
    toks: &[Token<'_>],
    file: &str,
) -> DiagnosticResult<(String, Vec<ImportSpec>)> {
    let mut i = 0;
    while i < toks.len() && toks[i].text == ";" {
        i += 1;
    }
    if toks.get(i).map(|t| t.text) != Some("package") {
        return Err(go1_error(
            file,
            0..0,
            "E-GO1-SYNTAX",
            "parse",
            "expected package declaration",
        ));
    }
    let Some(name_tok) = toks.get(i + 1) else {
        return Err(go1_error(
            file,
            0..0,
            "E-GO1-SYNTAX",
            "parse",
            "expected package name",
        ));
    };
    let pkg_name = name_tok.text.to_owned();
    i += 2;
    if toks.get(i).map(|t| t.text) == Some(";") {
        i += 1;
    }
    let mut imports = Vec::new();
    while i < toks.len() {
        if toks[i].text == ";" {
            i += 1;
            continue;
        }
        if toks[i].text != "import" {
            break;
        }
        i += 1;
        if toks.get(i).map(|t| t.text) == Some("(") {
            i += 1;
            while i < toks.len() && toks[i].text != ")" {
                if toks[i].text == ";" {
                    i += 1;
                    continue;
                }
                let (spec, next_i) = parse_one_import(toks, i, file)?;
                imports.push(spec);
                i = next_i;
                if toks.get(i).map(|t| t.text) == Some(";") {
                    i += 1;
                }
            }
            if toks.get(i).map(|t| t.text) == Some(")") {
                i += 1;
            }
        } else {
            let (spec, next_i) = parse_one_import(toks, i, file)?;
            imports.push(spec);
            i = next_i;
        }
        if toks.get(i).map(|t| t.text) == Some(";") {
            i += 1;
        }
    }
    Ok((pkg_name, imports))
}

fn parse_one_import(
    toks: &[Token<'_>],
    mut i: usize,
    file: &str,
) -> DiagnosticResult<(ImportSpec, usize)> {
    let mut alias = None;
    if let Some(t) = toks.get(i) {
        if t.text == "." || t.text == "_" || (!t.text.starts_with('"') && !t.text.starts_with('`'))
        {
            alias = Some(t.text.to_owned());
            i += 1;
        }
    }
    let Some(path_tok) = toks.get(i) else {
        return Err(go1_error(
            file,
            0..0,
            "E-GO1-SYNTAX",
            "parse",
            "expected import path string",
        ));
    };
    let path = path_tok
        .text
        .trim_matches(|c| c == '"' || c == '`')
        .to_owned();
    Ok((
        ImportSpec {
            alias,
            path,
            file: file.to_owned(),
            span: path_tok.span.clone(),
        },
        i + 1,
    ))
}

fn collect_top_level_decls(toks: &[Token<'_>], syms: &mut BTreeSet<String>, init_cnt: &mut usize) {
    let mut i = 0;
    let mut depth = 0_usize;
    while i < toks.len() {
        match toks[i].text {
            "{" => depth += 1,
            "}" => depth = depth.saturating_sub(1),
            "func" if depth == 0 => {
                if toks.get(i + 1).is_some_and(|t| t.text != "(") {
                    if let Some(n) = toks.get(i + 1) {
                        if n.text == "init" {
                            *init_cnt += 1;
                        } else if is_identifier(n.text) {
                            syms.insert(n.text.to_owned());
                        }
                    }
                }
            }
            "type" if depth == 0 => {
                if toks.get(i + 1).map(|t| t.text) == Some("(") {
                    let mut j = i + 2;
                    let mut pdepth = 1usize;
                    let mut at_stmt_start = true;
                    while j < toks.len() && pdepth > 0 {
                        match toks[j].text {
                            "(" => pdepth += 1,
                            ")" => {
                                pdepth -= 1;
                                if pdepth == 0 {
                                    break;
                                }
                            }
                            ";" if pdepth == 1 => at_stmt_start = true,
                            t if pdepth == 1 && at_stmt_start && is_identifier(t) => {
                                if t != "_" {
                                    syms.insert(t.to_owned());
                                }
                                at_stmt_start = false;
                            }
                            _ => {}
                        }
                        j += 1;
                    }
                    i = j;
                } else if let Some(n) = toks.get(i + 1) {
                    if is_identifier(n.text) {
                        syms.insert(n.text.to_owned());
                    }
                }
            }
            "const" | "var" if depth == 0 => {
                if toks.get(i + 1).map(|t| t.text) == Some("(") {
                    let mut j = i + 2;
                    let mut pdepth = 1usize;
                    let mut at_stmt_start = true;
                    while j < toks.len() && pdepth > 0 {
                        match toks[j].text {
                            "(" => pdepth += 1,
                            ")" => {
                                pdepth -= 1;
                                if pdepth == 0 {
                                    break;
                                }
                            }
                            ";" if pdepth == 1 => at_stmt_start = true,
                            t if pdepth == 1 && at_stmt_start && is_identifier(t) => {
                                if t != "_" {
                                    syms.insert(t.to_owned());
                                }
                                at_stmt_start = false;
                            }
                            _ => {}
                        }
                        j += 1;
                    }
                    i = j;
                } else if let Some(n) = toks.get(i + 1) {
                    if is_identifier(n.text) && n.text != "_" {
                        syms.insert(n.text.to_owned());
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
}

#[allow(clippy::too_many_arguments)]
fn rewrite_go_file(
    file: &str,
    original_source: &str,
    toks: &[Token<'_>],
    is_main_pkg: bool,
    my_prefix: &str,
    my_syms: &BTreeSet<String>,
    headers: &BTreeMap<String, PackageHeader>,
    mod_prefix: &BTreeMap<String, String>,
    pkg_decls: &BTreeMap<String, BTreeSet<String>>,
    init_counter: &mut usize,
    main_inits: &[String],
) -> DiagnosticResult<(String, SpanMap)> {
    // Parse imports for THIS file specifically so alias/dot scopes are file-local per Go spec
    let (_, file_imports) = parse_pkg_and_imports(toks, file)?;
    let has_init_fn = toks
        .windows(2)
        .any(|w| w[0].text == "func" && w[1].text == "init");
    if is_main_pkg && file_imports.is_empty() && main_inits.is_empty() && !has_init_fn {
        return Ok((original_source.to_owned(), Vec::new()));
    }
    let mut span_map: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    let mut alias_to_mod: BTreeMap<String, String> = BTreeMap::new();
    let mut dot_mods: Vec<String> = Vec::new();
    let mut used_aliases: BTreeSet<String> = BTreeSet::new();
    let mut used_dot_mods: BTreeSet<String> = BTreeSet::new();
    for imp in &file_imports {
        if !headers.contains_key(&imp.path) {
            continue;
        }
        match imp.alias.as_deref() {
            Some("_") => {}
            Some(".") => dot_mods.push(imp.path.clone()),
            Some(a) => {
                alias_to_mod.insert(a.to_owned(), imp.path.clone());
            }
            None => {
                alias_to_mod.insert(headers[&imp.path].package_name.clone(), imp.path.clone());
            }
        }
    }

    // Advance past `package <name>;` and all `import ...;` declarations
    let mut i = 0;
    while i < toks.len() && toks[i].text == ";" {
        i += 1;
    }
    if toks.get(i).map(|t| t.text) == Some("package") {
        i += 2;
        if toks.get(i).map(|t| t.text) == Some(";") {
            i += 1;
        }
    }
    while i < toks.len() {
        if toks[i].text == ";" {
            i += 1;
            continue;
        }
        if toks[i].text != "import" {
            break;
        }
        i += 1;
        if toks.get(i).map(|t| t.text) == Some("(") {
            i += 1;
            while i < toks.len() && toks[i].text != ")" {
                i += 1;
            }
            if toks.get(i).map(|t| t.text) == Some(")") {
                i += 1;
            }
        } else {
            // optional alias + path
            if toks
                .get(i)
                .is_some_and(|t| !t.text.starts_with('"') && !t.text.starts_with('`'))
            {
                i += 1;
            }
            if i < toks.len() {
                i += 1;
            }
        }
        if toks.get(i).map(|t| t.text) == Some(";") {
            i += 1;
        }
    }

    let mut out = String::from("package main\n");
    let mut brace_depth = 0_usize;
    let mut prev_text = "";
    let mut in_main_header = false;
    let mut in_case_clause = false;

    while i < toks.len() {
        let tok = &toks[i];
        if tok.text == ";" {
            if tok.span.start < tok.span.end {
                out.push_str("; ");
            } else {
                out.push('\n');
            }
            prev_text = ";";
            i += 1;
            continue;
        }

        // Handle `pkg_alias . Symbol` cross-package references
        if let Some(target_mod) = alias_to_mod.get(tok.text) {
            if toks.get(i + 1).map(|t| t.text) == Some(".") {
                if let Some(sym_tok) = toks.get(i + 2) {
                    used_aliases.insert(tok.text.to_owned());
                    if !is_exported(sym_tok.text) {
                        return Err(go1_error(
                            file,
                            tok.span.start..sym_tok.span.end,
                            "E-IMPORT-UNEXPORTED",
                            "type_check",
                            format!(
                                "cannot refer to unexported name {}.{}",
                                tok.text, sym_tok.text
                            ),
                        ));
                    }
                    let tpref = &mod_prefix[target_mod];
                    if !pkg_decls[target_mod].contains(sym_tok.text) {
                        return Err(go1_error(
                            file,
                            tok.span.start..sym_tok.span.end,
                            "E-GO1-BIND",
                            "bind",
                            format!("undefined symbol {}.{}", tok.text, sym_tok.text),
                        ));
                    }
                    let rw_start = out.len();
                    out.push_str(tpref);
                    out.push_str(sym_tok.text);
                    let rw_end = out.len();
                    span_map.push((rw_start..rw_end, tok.span.start..sym_tok.span.end));
                    out.push(' ');
                    prev_text = sym_tok.text;
                    i += 3;
                    continue;
                }
            }
        }

        // Handle `func init()` -> unique `__utpkgX_init_k()`
        if brace_depth == 0 && prev_text == "func" && tok.text == "init" {
            let k = *init_counter;
            *init_counter += 1;
            let rw_start = out.len();
            out.push_str(&format!("{my_prefix}init_{k}"));
            let rw_end = out.len();
            span_map.push((rw_start..rw_end, tok.span.clone()));
            out.push(' ');
            prev_text = tok.text;
            i += 1;
            continue;
        }

        if brace_depth == 0 && prev_text == "func" && is_main_pkg && tok.text == "main" {
            in_main_header = true;
            let rw_start = out.len();
            out.push_str("main");
            let rw_end = out.len();
            span_map.push((rw_start..rw_end, tok.span.clone()));
            out.push(' ');
            prev_text = "main";
            i += 1;
            continue;
        }

        if tok.text == "{" {
            brace_depth += 1;
            let rw_start = out.len();
            out.push('{');
            let rw_end = out.len();
            span_map.push((rw_start..rw_end, tok.span.clone()));
            out.push(' ');
            if in_main_header && brace_depth == 1 {
                in_main_header = false;
                for init_fn in main_inits {
                    out.push_str(init_fn);
                    out.push_str("(); ");
                }
            }
            prev_text = "{";
            i += 1;
            continue;
        }
        if tok.text == "}" {
            brace_depth = brace_depth.saturating_sub(1);
            let rw_start = out.len();
            out.push('}');
            let rw_end = out.len();
            span_map.push((rw_start..rw_end, tok.span.clone()));
            out.push(' ');
            prev_text = "}";
            i += 1;
            continue;
        }

        // Rename local package-level symbols (avoiding struct fields after `.` and keyed field `Name:`)
        if tok.text == "case" {
            in_case_clause = true;
        } else if tok.text == ":" {
            in_case_clause = false;
        }
        let is_selector_rhs = prev_text == ".";
        let is_struct_key = !in_case_clause
            && prev_text != "["
            && toks.get(i + 1).map(|t| t.text) == Some(":")
            && brace_depth > 0;
        let is_method_name = brace_depth == 0
            && prev_text == ")"
            && toks.get(i + 1).is_some_and(|t| matches!(t.text, "(" | "["));
        if !is_selector_rhs && !is_struct_key && !is_method_name && is_identifier(tok.text) {
            let is_keep_main = is_main_pkg && tok.text == "main";
            if !is_keep_main && my_syms.contains(tok.text) {
                let rw_start = out.len();
                // Keep non-mangled for main package symbols except init so existing entry tests (`run`) work directly!
                if !is_main_pkg {
                    out.push_str(my_prefix);
                }
                out.push_str(tok.text);
                let rw_end = out.len();
                span_map.push((rw_start..rw_end, tok.span.clone()));
                out.push(' ');
                prev_text = tok.text;
                i += 1;
                continue;
            }
            // Dot-imported exported symbols
            let mut resolved_dot = false;
            for dm in &dot_mods {
                if is_exported(tok.text) && pkg_decls[dm].contains(tok.text) {
                    used_dot_mods.insert(dm.clone());
                    let rw_start = out.len();
                    out.push_str(&mod_prefix[dm]);
                    out.push_str(tok.text);
                    let rw_end = out.len();
                    span_map.push((rw_start..rw_end, tok.span.clone()));
                    out.push(' ');
                    resolved_dot = true;
                    break;
                }
            }
            if resolved_dot {
                prev_text = tok.text;
                i += 1;
                continue;
            }
        }

        let rw_start = out.len();
        out.push_str(tok.text);
        let rw_end = out.len();
        span_map.push((rw_start..rw_end, tok.span.clone()));
        if !matches!(tok.text, "." | "(" | "[" | "&" | "*" | "!" | "^" | "<-") {
            out.push(' ');
        }
        prev_text = tok.text;
        i += 1;
    }
    // Go language spec: unused non-blank imports are compile errors (skip virtual __stdlib/)
    if !file.starts_with("__stdlib/") {
        for imp in &file_imports {
            if !headers.contains_key(&imp.path) {
                continue;
            }
            let is_used = match imp.alias.as_deref() {
                Some("_") => true,
                Some(".") => used_dot_mods.contains(&imp.path),
                Some(a) => used_aliases.contains(a),
                None => used_aliases.contains(&headers[&imp.path].package_name),
            };
            if !is_used {
                let mut err = go1_error(
                    file,
                    imp.span.clone(),
                    "E-GO1-UNUSED-IMPORT",
                    "import",
                    format!("imported and not used: {:?}", imp.path),
                );
                err.anchor = Some(format!("import:{}", imp.path));
                *err.help = vec![format!(
                    "remove the unused import or use a blank import `_ {:?}` if only side effects are needed",
                    imp.path
                )];
                return Err(err);
            }
        }
    }
    Ok((out, span_map))
}

fn is_exported(name: &str) -> bool {
    name.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
}

pub fn find_cycles(
    nodes: &BTreeSet<String>,
    edges: &BTreeMap<String, Vec<String>>,
) -> Vec<Vec<String>> {
    struct Tarjan<'a> {
        edges: &'a BTreeMap<String, Vec<String>>,
        index: usize,
        indices: BTreeMap<String, usize>,
        lowlink: BTreeMap<String, usize>,
        stack: Vec<String>,
        on_stack: BTreeSet<String>,
        cycles: Vec<Vec<String>>,
    }
    impl<'a> Tarjan<'a> {
        fn strongconnect(&mut self, v: &str) {
            self.indices.insert(v.to_owned(), self.index);
            self.lowlink.insert(v.to_owned(), self.index);
            self.index += 1;
            self.stack.push(v.to_owned());
            self.on_stack.insert(v.to_owned());

            if let Some(neighbors) = self.edges.get(v) {
                for w in neighbors {
                    if !self.indices.contains_key(w) {
                        self.strongconnect(w);
                        let lw = self.lowlink[w];
                        let lv = self.lowlink[v];
                        self.lowlink.insert(v.to_owned(), lv.min(lw));
                    } else if self.on_stack.contains(w) {
                        let iw = self.indices[w];
                        let lv = self.lowlink[v];
                        self.lowlink.insert(v.to_owned(), lv.min(iw));
                    }
                }
            }

            if self.lowlink[v] == self.indices[v] {
                let mut scc = Vec::new();
                while let Some(w) = self.stack.pop() {
                    self.on_stack.remove(&w);
                    let done = w == v;
                    scc.push(w);
                    if done {
                        break;
                    }
                }
                let is_self_loop = scc.len() == 1
                    && self
                        .edges
                        .get(&scc[0])
                        .is_some_and(|ns| ns.contains(&scc[0]));
                if scc.len() > 1 || is_self_loop {
                    scc.sort();
                    scc.push(scc[0].clone());
                    self.cycles.push(scc);
                }
            }
        }
    }

    let mut tj = Tarjan {
        edges,
        index: 0,
        indices: BTreeMap::new(),
        lowlink: BTreeMap::new(),
        stack: Vec::new(),
        on_stack: BTreeSet::new(),
        cycles: Vec::new(),
    };
    for n in nodes {
        if !tj.indices.contains_key(n) {
            tj.strongconnect(n);
        }
    }
    tj.cycles.sort();
    tj.cycles
}

/// Kahn layered topological sort where dependencies appear in earlier layers (layer 0 = leaves).
pub fn topo_layers_deps_first(
    nodes: &BTreeSet<String>,
    edges: &BTreeMap<String, Vec<String>>,
) -> Vec<Vec<String>> {
    // out_deg[u] = number of dependencies of u not yet placed
    let mut rem_deps: BTreeMap<String, usize> = BTreeMap::new();
    let mut rev_dependents: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for n in nodes {
        let deps: Vec<String> = edges
            .get(n)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|d| nodes.contains(d) && d != n)
            .collect();
        rem_deps.insert(n.clone(), deps.len());
        for d in deps {
            rev_dependents.entry(d).or_default().push(n.clone());
        }
    }
    let mut layers = Vec::new();
    let mut placed = BTreeSet::new();
    loop {
        let mut wave: Vec<String> = rem_deps
            .iter()
            .filter(|(n, deg)| **deg == 0 && !placed.contains(*n))
            .map(|(n, _)| n.clone())
            .collect();
        if wave.is_empty() {
            break;
        }
        wave.sort();
        for u in &wave {
            placed.insert(u.clone());
            if let Some(dependents) = rev_dependents.get(u) {
                for dep in dependents {
                    if let Some(c) = rem_deps.get_mut(dep) {
                        *c = c.saturating_sub(1);
                    }
                }
            }
        }
        layers.push(wave);
    }
    layers
}

pub fn make_source_span(file: &str, span: Range<usize>) -> SourceSpan {
    SourceSpan {
        file: file.to_owned(),
        start: span.start,
        end: span.end,
    }
}

use super::*;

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

/// True when the import path's first segment contains a dot, which by Go module
/// convention identifies a remote module (e.g. `github.com/x/y`). Standard-library
/// paths (`crypto/md5`, `sync`) never carry a domain segment.
pub fn is_remote_module_path(path: &str) -> bool {
    path.split('/').next().is_some_and(|seg| seg.contains('.'))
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

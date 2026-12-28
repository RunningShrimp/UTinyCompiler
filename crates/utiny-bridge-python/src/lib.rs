//! Thin upstream CPython 3.12+ bridge with Tier-1 SSA IR v3 AOT lowering
//! (`CompilationMode::NativeBridge`).

pub mod ast_bridge;
pub mod diagnostics;
pub mod ssa_lower;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::diagnostic_explain::ExplainRule;
use utiny_base::hash::Sha256Builder;
use utiny_base::source::digest_bytes;
use utiny_base::workspace_model::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_NATIVE, WorkspaceSnapshot,
};
use utiny_frontend_spi::profiles::LANG_PYTHON;
use utiny_frontend_spi::spi::{
    BridgeAbiSurface, BridgeCompileContext, BridgeCompileOutput, CompilationMode,
    DiagnosticCatalog, FrontendDependencyGraph, FrontendGraphEdge, FrontendGraphNode,
    FrontendMetadata, LanguageFrontend, UpstreamBridge, WorkspaceDiscoverer,
};

pub struct PythonBridgeFrontend;

pub type PythonFrontend = PythonBridgeFrontend;
pub type Py3Frontend = PythonBridgeFrontend;

impl FrontendMetadata for PythonBridgeFrontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: LANG_PYTHON.to_owned(),
            language_family: LANG_PYTHON.to_owned(),
            target: TARGET_NATIVE.to_owned(),
            ir_version: IrVersion::V3,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: Vec::new(),
            source_extensions: vec![".py".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: false,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::NativeBridge
    }
}

impl WorkspaceDiscoverer for PythonBridgeFrontend {
    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        let mut nodes: BTreeSet<FrontendGraphNode> = BTreeSet::new();
        let mut edges: BTreeSet<FrontendGraphEdge> = BTreeSet::new();
        let mut module_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();

        let known_files: BTreeSet<String> = ws
            .snapshot
            .files
            .iter()
            .filter(|f| f.logical_path.ends_with(".py"))
            .map(|f| normalize_slash(&f.logical_path))
            .collect();
        let mut file_to_mod: BTreeMap<String, &str> = BTreeMap::new();
        for m in &ws.modules {
            module_deps.entry(m.module_id.clone()).or_default();
            for f in &m.files {
                file_to_mod.insert(normalize_slash(f), m.module_id.as_str());
            }
        }

        for captured in &ws.snapshot.files {
            if !captured.logical_path.ends_with(".py") {
                continue;
            }
            let Ok(src) = std::str::from_utf8(&captured.bytes) else {
                continue;
            };
            let norm_path = normalize_slash(&captured.logical_path);
            let from_id = format!("file:{norm_path}");
            let owner_mod = file_to_mod.get(&norm_path).copied();
            for imp in scan_python_imports(src) {
                let resolved = resolve_workspace_import(&norm_path, &imp, &known_files);
                if let Some(target_file) = resolved {
                    if let (Some(src_mod), Some(dst_mod)) =
                        (owner_mod, file_to_mod.get(&target_file).copied())
                    {
                        if src_mod != dst_mod {
                            let list = module_deps.entry(src_mod.to_owned()).or_default();
                            if !list.iter().any(|x| x == dst_mod) {
                                list.push(dst_mod.to_owned());
                                list.sort();
                            }
                        }
                    }
                    edges.insert(FrontendGraphEdge {
                        from: from_id.clone(),
                        to: format!("file:{target_file}"),
                        kind: "import",
                        source: None,
                    });
                } else {
                    let root_name = if imp.level > 0 {
                        imp.module.clone().unwrap_or_default()
                    } else {
                        imp.module
                            .as_deref()
                            .unwrap_or("")
                            .split('.')
                            .next()
                            .unwrap_or("")
                            .to_owned()
                    };
                    if root_name.is_empty() || root_name == "__future__" {
                        continue;
                    }
                    let id = format!("py_import:{root_name}");
                    nodes.insert(FrontendGraphNode {
                        id: id.clone(),
                        kind: "import",
                        label: root_name,
                        path: None,
                        module_id: owner_mod.map(str::to_owned),
                    });
                    edges.insert(FrontendGraphEdge {
                        from: from_id.clone(),
                        to: id,
                        kind: "import",
                        source: None,
                    });
                }
            }
        }

        Ok(FrontendDependencyGraph {
            extra_nodes: nodes.into_iter().collect(),
            extra_edges: edges.into_iter().collect(),
            module_deps,
        })
    }
}

impl DiagnosticCatalog for PythonBridgeFrontend {
    fn explain_rules(&self) -> Vec<ExplainRule> {
        diagnostics::python_bridge_explain_rules()
    }
}

impl UpstreamBridge for PythonBridgeFrontend {
    fn compile_bridge(&self, ctx: &BridgeCompileContext<'_>) -> BridgeCompileOutput {
        compile_python_bridge(ctx)
    }
}

impl LanguageFrontend for PythonBridgeFrontend {
    fn as_upstream_bridge(&self) -> Option<&dyn UpstreamBridge> {
        Some(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScannedImport {
    pub(crate) level: usize,
    pub(crate) module: Option<String>,
    pub(crate) names: Vec<String>,
}

pub(crate) fn normalize_slash(path: &str) -> String {
    path.replace('\\', "/")
}

/// Offline, zero-subprocess scanner for Python `import X` / `from X import Y`
/// statements that skips `#` comments and single/triple-quoted string literals.
pub(crate) fn scan_python_imports(src: &str) -> Vec<ScannedImport> {
    let mut out = Vec::new();
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut at_line_start = true;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            i += 1;
            at_line_start = true;
            continue;
        }
        if b == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'\'' || b == b'"' {
            i = skip_py_string(bytes, i);
            at_line_start = false;
            continue;
        }
        if at_line_start {
            if b == b' ' || b == b'\t' || b == b'\r' {
                i += 1;
                continue;
            }
            at_line_start = false;
            let rest = &src[i..];
            if let Some(after) = rest.strip_prefix("import").filter(|r| is_ws_start(r)) {
                let stmt_end = scan_logical_line_end(bytes, i);
                let slice = strip_py_comments(&src[i + 6..stmt_end]);
                let _ = after;
                for part in slice.split(',') {
                    let mod_name = part.split_whitespace().next().unwrap_or("").trim();
                    if is_dotted_ident(mod_name) {
                        out.push(ScannedImport {
                            level: 0,
                            module: Some(mod_name.to_owned()),
                            names: Vec::new(),
                        });
                    }
                }
                i = stmt_end;
                continue;
            }
            if let Some(after) = rest.strip_prefix("from").filter(|r| is_ws_start(r)) {
                let stmt_end = scan_logical_line_end(bytes, i);
                let _ = after;
                let stmt = strip_py_comments(&src[i + 4..stmt_end]);
                if let Some((lhs, rhs)) = split_import_kw(&stmt) {
                    let lhs = lhs.trim();
                    let level = lhs.chars().take_while(|&c| c == '.').count();
                    let mod_part = lhs[level..].trim();
                    let module = if mod_part.is_empty() {
                        None
                    } else if is_dotted_ident(mod_part) {
                        Some(mod_part.to_owned())
                    } else {
                        i = stmt_end;
                        continue;
                    };
                    let rhs_clean = rhs.trim().trim_start_matches('(').trim_end_matches(')');
                    let mut names = Vec::new();
                    for item in rhs_clean.split(',') {
                        let nm = item.split_whitespace().next().unwrap_or("").trim();
                        if !nm.is_empty() && (nm == "*" || is_simple_ident(nm)) {
                            names.push(nm.to_owned());
                        }
                    }
                    out.push(ScannedImport {
                        level,
                        module,
                        names,
                    });
                }
                i = stmt_end;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn is_ws_start(s: &str) -> bool {
    s.starts_with([' ', '\t'])
}

fn is_simple_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_dotted_ident(s: &str) -> bool {
    !s.is_empty() && s.split('.').all(is_simple_ident)
}

fn skip_py_string(bytes: &[u8], start: usize) -> usize {
    let q = bytes[start];
    let triple = start + 2 < bytes.len() && bytes[start + 1] == q && bytes[start + 2] == q;
    let mut i = if triple { start + 3 } else { start + 1 };
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if triple {
            if i + 2 < bytes.len() && bytes[i] == q && bytes[i + 1] == q && bytes[i + 2] == q {
                return i + 3;
            }
        } else if bytes[i] == q || bytes[i] == b'\n' {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn scan_logical_line_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    let mut depth = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'\'' | b'"' => {
                i = skip_py_string(bytes, i);
                continue;
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b'\\' if i + 1 < bytes.len() && bytes[i + 1] == b'\n' => {
                i += 2;
                continue;
            }
            b';' if depth == 0 => return i,
            b'\n' if depth == 0 => return i,
            _ => {}
        }
        i += 1;
    }
    bytes.len()
}

fn strip_py_comments(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'\'' || b == b'"' {
            let end = skip_py_string(bytes, i);
            out.push_str(&s[i..end]);
            i = end;
            continue;
        }
        let ch = s[i..].chars().next().expect("valid utf8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn split_import_kw(s: &str) -> Option<(&str, &str)> {
    let kw = "import";
    let bytes = s.as_bytes();
    let mut offset = 0usize;
    while let Some(rel) = s[offset..].find(kw) {
        let pos = offset + rel;
        let end = pos + kw.len();
        let prev_ok = pos == 0 || matches!(bytes[pos - 1], b' ' | b'\t' | b'\r' | b'\n' | b'.');
        let next_ok =
            end < bytes.len() && matches!(bytes[end], b' ' | b'\t' | b'\r' | b'\n' | b'(');
        if prev_ok && next_ok {
            return Some((&s[..pos], &s[end..]));
        }
        offset = pos + 1;
    }
    None
}

pub(crate) fn resolve_workspace_import(
    from_file: &str,
    imp: &ScannedImport,
    known_files: &BTreeSet<String>,
) -> Option<String> {
    let mut candidates = Vec::new();
    if imp.level > 0 {
        let mut dir = Path::new(from_file).parent();
        for _ in 1..imp.level {
            dir = dir.and_then(Path::parent);
        }
        let base = dir
            .map(|p| normalize_slash(&p.to_string_lossy()))
            .unwrap_or_default();
        if let Some(ref m) = imp.module {
            let rel = m.replace('.', "/");
            let prefix = if base.is_empty() {
                rel
            } else {
                format!("{base}/{rel}")
            };
            candidates.push(format!("{prefix}.py"));
            candidates.push(format!("{prefix}/__init__.py"));
            for nm in &imp.names {
                if nm != "*" {
                    candidates.push(format!("{prefix}/{nm}.py"));
                    candidates.push(format!("{prefix}/{nm}/__init__.py"));
                }
            }
        } else {
            for nm in &imp.names {
                if nm != "*" {
                    let prefix = if base.is_empty() {
                        nm.clone()
                    } else {
                        format!("{base}/{nm}")
                    };
                    candidates.push(format!("{prefix}.py"));
                    candidates.push(format!("{prefix}/__init__.py"));
                }
            }
        }
    } else if let Some(ref m) = imp.module {
        let rel = m.replace('.', "/");
        candidates.push(format!("{rel}.py"));
        candidates.push(format!("{rel}/__init__.py"));
        for nm in &imp.names {
            if nm != "*" {
                candidates.push(format!("{rel}/{nm}.py"));
                candidates.push(format!("{rel}/{nm}/__init__.py"));
            }
        }
        if let Some(parent) = Path::new(from_file).parent() {
            let base = normalize_slash(&parent.to_string_lossy());
            if !base.is_empty() {
                candidates.push(format!("{base}/{rel}.py"));
                candidates.push(format!("{base}/{rel}/__init__.py"));
            }
        }
    }
    candidates.into_iter().find(|c| known_files.contains(c))
}

fn compile_python_bridge(ctx: &BridgeCompileContext<'_>) -> BridgeCompileOutput {
    let mut bag = DiagnosticBag::new(ctx.limits);
    let mut hasher = Sha256Builder::new();
    let mut py_files: Vec<(String, String)> = Vec::new();
    for path in &ctx.module.files {
        if !path.ends_with(".py") {
            continue;
        }
        let norm = normalize_slash(path);
        if let Some(cap) = ctx
            .workspace
            .snapshot
            .files
            .iter()
            .find(|f| normalize_slash(&f.logical_path) == norm)
        {
            match std::str::from_utf8(&cap.bytes) {
                Ok(text) => {
                    hasher.field(&norm);
                    hasher.field(text);
                    py_files.push((norm, text.to_owned()));
                }
                Err(_) => {
                    bag.push_boxed(utiny_base::diagnostic::Diagnostic::user_source_with_span(
                        "E-PY-LEX",
                        "lex",
                        format!("Python source `{norm}` is not valid UTF-8"),
                        utiny_base::diagnostic::SourceSpan {
                            file: norm.clone(),
                            start: 0,
                            end: 0,
                        },
                        "save Python source files using UTF-8 encoding",
                    ));
                }
            }
        }
    }
    py_files.sort_by(|a, b| a.0.cmp(&b.0));
    let source_digest = hasher.finish_prefixed();

    let mut all_ws_py: Vec<(String, String)> = ctx
        .workspace
        .snapshot
        .files
        .iter()
        .filter(|f| f.logical_path.ends_with(".py"))
        .filter_map(|f| {
            std::str::from_utf8(&f.bytes)
                .ok()
                .map(|s| (normalize_slash(&f.logical_path), s.to_owned()))
        })
        .collect();
    all_ws_py.sort_by(|a, b| a.0.cmp(&b.0));

    let empty_surface = BridgeAbiSurface {
        module_id: ctx.module.module_id.clone(),
        language_profile: LANG_PYTHON.to_owned(),
        exports: Vec::new(),
        imports: Vec::new(),
        has_entry_main: false,
    };

    if bag.has_errors() {
        return BridgeCompileOutput {
            module_id: ctx.module.module_id.clone(),
            source_digest,
            interface_digest: String::new(),
            ssa_modules: Vec::new(),
            artifacts: Vec::new(),
            abi_surface: empty_surface,
            extra_link_libs: Vec::new(),
            extra_link_args: Vec::new(),
            diagnostics: bag,
        };
    }

    let analysis = ast_bridge::parse_and_analyze_module(&py_files, &all_ws_py, &mut bag);
    let mut ssa_modules = Vec::new();
    let mut extra_link_libs = Vec::new();
    let mut extra_link_args = Vec::new();
    let mut has_entry_main = false;

    if !bag.has_errors() {
        if let Some(parsed) = analysis {
            let lowered =
                ssa_lower::lower_python_module(ctx, &py_files, &all_ws_py, &parsed, &mut bag);
            ssa_modules = lowered.ssa_modules;
            extra_link_libs = lowered.extra_link_libs;
            extra_link_args = lowered.extra_link_args;
            has_entry_main = lowered.has_entry_main;
        }
    }

    let interface_digest = if !ssa_modules.is_empty() {
        let mut ih = Sha256Builder::new();
        for m in &ssa_modules {
            for (_, f) in m.functions().iter() {
                if !f.is_declaration
                    && matches!(
                        f.linkage,
                        utiny_ir::ssa::Linkage::External | utiny_ir::ssa::Linkage::Weak
                    )
                {
                    ih.field(&f.name);
                }
            }
        }
        ih.finish_prefixed()
    } else {
        digest_bytes(source_digest.as_bytes())
    };

    BridgeCompileOutput {
        module_id: ctx.module.module_id.clone(),
        source_digest,
        interface_digest,
        ssa_modules,
        artifacts: Vec::new(),
        abi_surface: BridgeAbiSurface {
            module_id: ctx.module.module_id.clone(),
            language_profile: LANG_PYTHON.to_owned(),
            exports: Vec::new(),
            imports: Vec::new(),
            has_entry_main,
        },
        extra_link_libs,
        extra_link_args,
        diagnostics: bag,
    }
}

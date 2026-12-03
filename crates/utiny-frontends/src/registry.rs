//! Thread-safe `FrontendRegistry` and built-in C/Go frontend adapters (`SPEC-SPI-001`, `ADR-014`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use utiny_core::diagnostic::{
    Applicability, Diagnostic, DiagnosticResult, DiagnosticSuggestion, SourceSpan,
    SuggestionBuilder,
};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::diagnostic_explain::{ExplainExample, ExplainRule};
use utiny_core::project::{
    C0_PROFILE, C11_PROFILE, C11_V3_PROFILE, C23_V4_PROFILE, EntrySignaturePolicy, GO0_PROFILE,
    GO1_27_V4_PROFILE, GO1_PROFILE, GO1_V3_PROFILE, IrVersion, ProfileDescriptor, ProjectInput,
    TARGET, TARGET_VM64_V2, register_profile_descriptor,
};
use utiny_core::source::{Snapshot, digest_bytes};
use utiny_core::workspace::{ModuleSnapshot, WorkspaceSnapshot};
use utiny_ir::v2::VerifiedLibraryArchive;

use crate::c0;
use crate::c11;
use crate::facts::AnalysisFacts;
use crate::go0;
use crate::go1;
use crate::spi::{
    CompilationMode, FrontendDependencyGraph, FrontendGraphEdge, FrontendGraphNode,
    FrontendProgram, FrontendProjectOutput, FrontendUnitOutput, LanguageFrontend,
    ProjectCompileContext, UnitCacheInput, UnitCompileContext, UnitGranularity,
};
use crate::{BodyCache, BodyCacheV2, LexCache};

pub struct FrontendRegistry {
    frontends: BTreeMap<String, Arc<dyn LanguageFrontend>>,
}

impl Default for FrontendRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for FrontendRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let keys: Vec<&str> = self.frontends.keys().map(String::as_str).collect();
        f.debug_struct("FrontendRegistry")
            .field("profiles", &keys)
            .finish()
    }
}

impl FrontendRegistry {
    pub fn new() -> Self {
        Self {
            frontends: BTreeMap::new(),
        }
    }

    pub fn register(&mut self, frontend: Arc<dyn LanguageFrontend>) -> DiagnosticResult<()> {
        let desc = frontend.descriptor();
        if self.frontends.contains_key(&desc.profile) {
            return Err(Diagnostic::project_config(
                "E-SPI-DUPLICATE-PROFILE",
                format!("language profile is already registered: {}", desc.profile),
                "register each language profile with a unique profile identifier",
            ));
        }
        register_profile_descriptor(desc.clone());
        self.frontends.insert(desc.profile, frontend);
        Ok(())
    }

    pub fn get(&self, profile: &str) -> Option<&Arc<dyn LanguageFrontend>> {
        self.frontends.get(profile)
    }

    pub fn profiles(&self) -> Vec<&str> {
        self.frontends.keys().map(String::as_str).collect()
    }

    pub fn all_explain_rules(&self) -> Vec<ExplainRule> {
        let mut by_id: BTreeMap<String, ExplainRule> = BTreeMap::new();
        for frontend in self.frontends.values() {
            for rule in frontend.explain_rules() {
                by_id
                    .entry(rule.explain_id.clone())
                    .and_modify(|existing| {
                        for p in &rule.applicable_profiles {
                            if !existing.applicable_profiles.contains(p) {
                                existing.applicable_profiles.push(p.clone());
                            }
                        }
                        existing.applicable_profiles.sort();
                    })
                    .or_insert(rule);
            }
        }
        by_id.into_values().collect()
    }

    pub fn discover_root(&self, root: &Path) -> Option<DiagnosticResult<ProjectInput>> {
        for frontend in self.frontends.values() {
            if let Some(res) = frontend.discover_workspace(root) {
                return Some(res);
            }
        }
        None
    }

    pub fn builtin() -> &'static Self {
        static BUILTIN: OnceLock<FrontendRegistry> = OnceLock::new();
        BUILTIN.get_or_init(|| {
            let mut reg = FrontendRegistry::new();
            let builtins: Vec<Arc<dyn LanguageFrontend>> = vec![
                Arc::new(C0Frontend),
                Arc::new(Go0Frontend),
                Arc::new(C11V2Frontend),
                Arc::new(Go1V2Frontend),
                Arc::new(C11V3Frontend),
                Arc::new(Go1V3Frontend),
                Arc::new(C23V4Frontend),
                Arc::new(Go127V4Frontend),
                Arc::new(crate::minilang::MiniLangFrontend),
                Arc::new(crate::py3::Py3Frontend),
                Arc::new(crate::cpp20::Cpp20Frontend),
                Arc::new(crate::rust2024::Rust2024Frontend),
            ];
            for frontend in builtins {
                reg.register(frontend)
                    .expect("built-in profiles must have unique identifiers");
            }
            reg
        })
    }
}

pub fn ensure_builtin_registered() {
    let _ = FrontendRegistry::builtin();
}

fn empty_module_deps(ws: &WorkspaceSnapshot) -> FrontendDependencyGraph {
    let mut module_deps = BTreeMap::new();
    for m in &ws.modules {
        module_deps.entry(m.module_id.clone()).or_default();
    }
    FrontendDependencyGraph {
        extra_nodes: Vec::new(),
        extra_edges: Vec::new(),
        module_deps,
    }
}

fn c11_header_map(ws: &WorkspaceSnapshot) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let virtual_headers = if ws.stdlib {
        crate::stdlib::virtual_c11_headers()
    } else {
        BTreeMap::new()
    };
    let mut header_map = virtual_headers.clone();
    for h in &ws.headers {
        if let Ok(s) = std::str::from_utf8(&h.bytes) {
            header_map.insert(h.logical_path.clone(), s.to_owned());
        }
    }
    (virtual_headers, header_map)
}

fn extract_c11_dependencies(
    ws: &WorkspaceSnapshot,
) -> Result<FrontendDependencyGraph, DiagnosticBag> {
    extract_c_dependencies_with_mode(ws, c11::CStandardMode::C11)
}

fn extract_c_dependencies_with_mode(
    ws: &WorkspaceSnapshot,
    mode: c11::CStandardMode,
) -> Result<FrontendDependencyGraph, DiagnosticBag> {
    let mut node_set: BTreeSet<FrontendGraphNode> = BTreeSet::new();
    let mut edge_set: BTreeSet<FrontendGraphEdge> = BTreeSet::new();
    let mut module_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();

    let (virtual_headers, header_map) = c11_header_map(ws);
    for h in &ws.headers {
        node_set.insert(FrontendGraphNode {
            id: format!("header:{}", h.logical_path),
            kind: "header",
            label: h.logical_path.clone(),
            path: Some(h.logical_path.clone()),
            module_id: None,
        });
    }
    let file_map: BTreeMap<&str, &str> = ws
        .snapshot
        .files
        .iter()
        .filter_map(|f| {
            std::str::from_utf8(&f.bytes)
                .ok()
                .map(|s| (f.logical_path.as_str(), s))
        })
        .collect();
    for m in &ws.modules {
        let mut inc_dirs = m.include_dirs.clone();
        inc_dirs.extend(ws.include_dirs.iter().cloned());
        let mut defs = ws.defines.clone();
        defs.extend(m.defines.clone());
        for f in &m.files {
            if let Some(&src) = file_map.get(f.as_str()) {
                if let Ok(unit) = c11::preproc::preprocess_unit_with_mode(
                    f,
                    src,
                    &header_map,
                    &inc_dirs,
                    &defs,
                    mode,
                ) {
                    for (from_f, to_h) in unit.include_edges {
                        let from_id = if virtual_headers.contains_key(&from_f) {
                            format!("stdlib:{from_f}")
                        } else if header_map.contains_key(&from_f) {
                            format!("header:{from_f}")
                        } else {
                            format!("file:{from_f}")
                        };
                        let is_virtual = virtual_headers.contains_key(&to_h)
                            && !ws.headers.iter().any(|h| h.logical_path == to_h);
                        let to_id = if is_virtual {
                            format!("stdlib:{to_h}")
                        } else {
                            format!("header:{to_h}")
                        };
                        node_set.insert(FrontendGraphNode {
                            id: to_id.clone(),
                            kind: if is_virtual { "stdlib" } else { "header" },
                            label: to_h.clone(),
                            path: if is_virtual { None } else { Some(to_h) },
                            module_id: None,
                        });
                        edge_set.insert(FrontendGraphEdge {
                            from: from_id,
                            to: to_id,
                            kind: if is_virtual {
                                "links_stdlib"
                            } else {
                                "includes"
                            },
                            source: None,
                        });
                    }
                }
            }
        }
        module_deps.entry(m.module_id.clone()).or_default();
    }

    Ok(FrontendDependencyGraph {
        extra_nodes: node_set.into_iter().collect(),
        extra_edges: edge_set.into_iter().collect(),
        module_deps,
    })
}

fn extract_go1_dependencies(
    ws: &WorkspaceSnapshot,
) -> Result<FrontendDependencyGraph, DiagnosticBag> {
    let mut node_set: BTreeSet<FrontendGraphNode> = BTreeSet::new();
    let mut edge_set: BTreeSet<FrontendGraphEdge> = BTreeSet::new();
    let mut module_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mod_nodes: BTreeSet<String> = ws.modules.iter().map(|m| m.module_id.clone()).collect();

    let (headers, bag) = go1::packages::scan_workspace_go_packages_bag(ws, Default::default());
    if bag.has_errors() {
        return Err(bag);
    }

    for (mid, hdr) in &headers {
        let mut deps = Vec::new();
        for imp in &hdr.imports {
            let sp = Some(SourceSpan {
                file: imp.file.clone(),
                start: imp.span.start,
                end: imp.span.end,
            });
            if mod_nodes.contains(&imp.path) {
                deps.push(imp.path.clone());
                edge_set.insert(FrontendGraphEdge {
                    from: mid.clone(),
                    to: imp.path.clone(),
                    kind: "imports",
                    source: sp,
                });
            } else if go1::packages::is_known_virtual_go_stdlib(&imp.path) {
                let sid = format!("stdlib:{}", imp.path);
                node_set.insert(FrontendGraphNode {
                    id: sid.clone(),
                    kind: "stdlib",
                    label: imp.path.clone(),
                    path: None,
                    module_id: None,
                });
                edge_set.insert(FrontendGraphEdge {
                    from: mid.clone(),
                    to: sid,
                    kind: "links_stdlib",
                    source: sp,
                });
            }
        }
        deps.sort();
        deps.dedup();
        module_deps.insert(mid.clone(), deps);
    }

    Ok(FrontendDependencyGraph {
        extra_nodes: node_set.into_iter().collect(),
        extra_edges: edge_set.into_iter().collect(),
        module_deps,
    })
}

fn build_c_semicolon_suggestion(
    diagnostic: &Diagnostic,
    snapshot: &Snapshot,
) -> Option<DiagnosticSuggestion> {
    if diagnostic.constraint_id.as_deref() != Some("syntax.return_semicolon") {
        return None;
    }
    let span = diagnostic.primary.as_ref()?;
    let original = snapshot
        .files
        .iter()
        .find(|f| f.logical_path == span.file)
        .and_then(|f| f.bytes.get(span.start..span.end))?;
    if original != b"}" {
        return None;
    }
    SuggestionBuilder::single_edit(
        snapshot,
        &span.file,
        span.start,
        span.start,
        ";",
        Applicability::MachineApplicable,
        "insert missing `;`",
    )
}

fn is_go_convertible_numeric(name: &str) -> bool {
    matches!(
        name,
        "int"
            | "uint"
            | "uintptr"
            | "int8"
            | "int16"
            | "int32"
            | "int64"
            | "uint8"
            | "uint16"
            | "uint32"
            | "uint64"
            | "float32"
            | "float64"
    )
}

fn build_go1_v3_suggestion(
    diagnostic: &Diagnostic,
    snapshot: &Snapshot,
) -> Option<DiagnosticSuggestion> {
    if diagnostic.code != "E-TYPE-ASSIGN" {
        return None;
    }
    let expected = diagnostic.expected.as_deref().and_then(|v| v.as_str())?;
    let actual = diagnostic.actual.as_deref().and_then(|v| v.as_str())?;
    if !is_go_convertible_numeric(expected) || !is_go_convertible_numeric(actual) {
        return None;
    }
    let span = diagnostic.primary.as_ref()?;
    let file = snapshot
        .files
        .iter()
        .find(|f| f.logical_path == span.file)?;
    let expr_bytes = file.bytes.get(span.start..span.end)?;
    let expr_text = std::str::from_utf8(expr_bytes).ok()?;
    if expr_text.is_empty() {
        return None;
    }
    let replacement = format!("{expected}({expr_text})");
    SuggestionBuilder::single_edit(
        snapshot,
        &span.file,
        span.start,
        span.end,
        replacement.clone(),
        Applicability::MachineApplicable,
        format!("convert explicitly: `{replacement}`"),
    )
}

// ============================================================================
// 1. C0Frontend (`c0-safe/0.1`)
// ============================================================================

pub struct C0Frontend;

impl LanguageFrontend for C0Frontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: C0_PROFILE.to_owned(),
            language_family: "c".to_owned(),
            target: TARGET.to_owned(),
            ir_version: IrVersion::V1,
            supports_workspace_manifest: false,
            allow_inserted_lex_spans: false,
            header_extensions: Vec::new(),
            source_extensions: vec![".c0".to_owned(), ".c".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: false,
            supports_parallel_modules: false,
            supports_multi_error_recovery: false,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::WholeProjectV1
    }

    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        Ok(empty_module_deps(ws))
    }

    fn compile_project(&self, ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
        let mut facts = AnalysisFacts::default();
        let res = c0::compile_with_cache(
            &ctx.workspace.snapshot.files,
            ctx.target,
            ctx.snapshot_id,
            ctx.require_entry,
            ctx.collect_facts.then_some(&mut facts),
            ctx.lex_cache
                .as_mut()
                .map(|c| &mut **c as &mut dyn LexCache),
            ctx.body_cache_v1
                .as_mut()
                .map(|c| &mut **c as &mut dyn BodyCache),
        );
        match res {
            Ok(prog) => FrontendProjectOutput {
                program: prog.map_or(FrontendProgram::None, FrontendProgram::V1),
                facts,
                diagnostics: DiagnosticBag::new(ctx.limits),
                package_interfaces: BTreeMap::new(),
            },
            Err(diag) => {
                let mut bag = DiagnosticBag::new(ctx.limits);
                bag.push_boxed(diag);
                FrontendProjectOutput {
                    program: FrontendProgram::None,
                    facts,
                    diagnostics: bag,
                    package_interfaces: BTreeMap::new(),
                }
            }
        }
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        vec![
            ExplainRule {
                explain_id: "syntax.return_semicolon".to_owned(),
                code: "E-C0-SYNTAX".to_owned(),
                category: "user_source".to_owned(),
                stage: "parse".to_owned(),
                summary: "C0 return statement requires a trailing semicolon".to_owned(),
                rule: "C0 requires a semicolon at the end of a return statement".to_owned(),
                applicable_profiles: vec![C0_PROFILE.to_owned()],
                examples: vec![ExplainExample {
                    bad: "int answer(void) { return 6 }".to_owned(),
                    good: "int answer(void) { return 6; }".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-C0-CALL-TYPE".to_owned(),
                code: "E-C0-CALL-TYPE".to_owned(),
                category: "user_source".to_owned(),
                stage: "type_check".to_owned(),
                summary: "C0 call argument mismatch".to_owned(),
                rule: "argument count and types must match the function declaration".to_owned(),
                applicable_profiles: vec![C0_PROFILE.to_owned()],
                examples: Vec::new(),
            },
            ExplainRule {
                explain_id: "E-C0-DECLARATION".to_owned(),
                code: "E-C0-DECLARATION".to_owned(),
                category: "user_source".to_owned(),
                stage: "type_check".to_owned(),
                summary: "Undeclared function or identifier in C0 translation unit".to_owned(),
                rule:
                    "a function call must use a declaration visible in the current translation unit"
                        .to_owned(),
                applicable_profiles: vec![C0_PROFILE.to_owned()],
                examples: vec![ExplainExample {
                    bad: "int main(void) { return answer(); }".to_owned(),
                    good: "int answer(void); int main(void) { return answer(); }".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "type.argument".to_owned(),
                code: "E-C0-CALL-TYPE".to_owned(),
                category: "user_source".to_owned(),
                stage: "type_check".to_owned(),
                summary: "Call argument type mismatch".to_owned(),
                rule: "argument types must match the parameter type".to_owned(),
                applicable_profiles: vec![C0_PROFILE.to_owned()],
                examples: vec![ExplainExample {
                    bad: "take(true)".to_owned(),
                    good: "take(1)".to_owned(),
                    note: None,
                }],
            },
        ]
    }

    fn build_suggestion(
        &self,
        diagnostic: &Diagnostic,
        snapshot: &Snapshot,
    ) -> Option<DiagnosticSuggestion> {
        build_c_semicolon_suggestion(diagnostic, snapshot)
    }
}

// ============================================================================
// 2. Go0Frontend (`go0/0.1`)
// ============================================================================

pub struct Go0Frontend;

impl LanguageFrontend for Go0Frontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: GO0_PROFILE.to_owned(),
            language_family: "go".to_owned(),
            target: TARGET.to_owned(),
            ir_version: IrVersion::V1,
            supports_workspace_manifest: false,
            allow_inserted_lex_spans: true,
            header_extensions: Vec::new(),
            source_extensions: vec![".go0".to_owned(), ".go".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: false,
            supports_parallel_modules: false,
            supports_multi_error_recovery: false,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::WholeProjectV1
    }

    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        Ok(empty_module_deps(ws))
    }

    fn compile_project(&self, ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
        let mut facts = AnalysisFacts::default();
        let res = go0::compile_with_cache(
            &ctx.workspace.snapshot.files,
            ctx.target,
            ctx.snapshot_id,
            ctx.require_entry,
            ctx.collect_facts.then_some(&mut facts),
            ctx.lex_cache
                .as_mut()
                .map(|c| &mut **c as &mut dyn LexCache),
            ctx.body_cache_v1
                .as_mut()
                .map(|c| &mut **c as &mut dyn BodyCache),
        );
        match res {
            Ok(prog) => FrontendProjectOutput {
                program: prog.map_or(FrontendProgram::None, FrontendProgram::V1),
                facts,
                diagnostics: DiagnosticBag::new(ctx.limits),
                package_interfaces: BTreeMap::new(),
            },
            Err(diag) => {
                let mut bag = DiagnosticBag::new(ctx.limits);
                bag.push_boxed(diag);
                FrontendProjectOutput {
                    program: FrontendProgram::None,
                    facts,
                    diagnostics: bag,
                    package_interfaces: BTreeMap::new(),
                }
            }
        }
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        vec![
            ExplainRule {
                explain_id: "E-GO0-CALL-TYPE".to_owned(),
                code: "E-GO0-CALL-TYPE".to_owned(),
                category: "user_source".to_owned(),
                stage: "type_check".to_owned(),
                summary: "Go0 call argument type mismatch".to_owned(),
                rule: "argument types must match the parameter type".to_owned(),
                applicable_profiles: vec![GO0_PROFILE.to_owned()],
                examples: Vec::new(),
            },
            ExplainRule {
                explain_id: "type.argument".to_owned(),
                code: "E-GO0-CALL-TYPE".to_owned(),
                category: "user_source".to_owned(),
                stage: "type_check".to_owned(),
                summary: "Call argument type mismatch".to_owned(),
                rule: "argument types must match the parameter type".to_owned(),
                applicable_profiles: vec![GO0_PROFILE.to_owned()],
                examples: vec![ExplainExample {
                    bad: "take(true)".to_owned(),
                    good: "take(1)".to_owned(),
                    note: None,
                }],
            },
        ]
    }
}

// ============================================================================
// 3. C11V2Frontend (`c11/0.2`)
// ============================================================================

pub struct C11V2Frontend;

impl LanguageFrontend for C11V2Frontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: C11_PROFILE.to_owned(),
            language_family: "c".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: false,
            allow_inserted_lex_spans: false,
            header_extensions: Vec::new(),
            source_extensions: vec![".c".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: false,
            supports_parallel_modules: false,
            supports_multi_error_recovery: true,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::WholeProjectV2
    }

    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        extract_c11_dependencies(ws)
    }

    fn compile_project(&self, ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
        let mut facts = AnalysisFacts::default();
        let (prog, bag) = c11::compile_with_cache_bag(
            &ctx.workspace.snapshot.files,
            ctx.target,
            ctx.snapshot_id,
            ctx.require_entry,
            ctx.collect_facts.then_some(&mut facts),
            ctx.lex_cache
                .as_mut()
                .map(|c| &mut **c as &mut dyn LexCache),
            ctx.body_cache_v2
                .as_mut()
                .map(|c| &mut **c as &mut dyn BodyCacheV2),
            ctx.limits,
        );
        FrontendProjectOutput {
            program: prog.map_or(FrontendProgram::None, FrontendProgram::V2),
            facts,
            diagnostics: bag,
            package_interfaces: BTreeMap::new(),
        }
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        c11_explain_rules(C11_PROFILE)
    }

    fn build_suggestion(
        &self,
        diagnostic: &Diagnostic,
        snapshot: &Snapshot,
    ) -> Option<DiagnosticSuggestion> {
        build_c_semicolon_suggestion(diagnostic, snapshot)
    }
}

// ============================================================================
// 4. Go1V2Frontend (`go1/0.2`)
// ============================================================================

pub struct Go1V2Frontend;

impl LanguageFrontend for Go1V2Frontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: GO1_PROFILE.to_owned(),
            language_family: "go".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: false,
            allow_inserted_lex_spans: true,
            header_extensions: Vec::new(),
            source_extensions: vec![".go".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: false,
            supports_parallel_modules: false,
            supports_multi_error_recovery: true,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::WholeProjectV2
    }

    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        extract_go1_dependencies(ws)
    }

    fn compile_project(&self, ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
        let mut facts = AnalysisFacts::default();
        let (prog, bag) = go1::compile_with_cache_bag(
            &ctx.workspace.snapshot.files,
            ctx.target,
            ctx.snapshot_id,
            ctx.require_entry,
            ctx.collect_facts.then_some(&mut facts),
            ctx.lex_cache
                .as_mut()
                .map(|c| &mut **c as &mut dyn LexCache),
            ctx.body_cache_v2
                .as_mut()
                .map(|c| &mut **c as &mut dyn BodyCacheV2),
            ctx.limits,
        );
        FrontendProjectOutput {
            program: prog.map_or(FrontendProgram::None, FrontendProgram::V2),
            facts,
            diagnostics: bag,
            package_interfaces: BTreeMap::new(),
        }
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        go1_explain_rules(GO1_PROFILE)
    }
}

fn prepare_c_unit_key(
    ws: &WorkspaceSnapshot,
    module: &ModuleSnapshot,
    dep_interfaces: &BTreeMap<String, String>,
    mode: c11::CStandardMode,
    key_prefix: &[u8],
) -> Result<UnitCacheInput, DiagnosticBag> {
    let (_, header_map) = c11_header_map(ws);
    let mut inc_dirs = ws.include_dirs.clone();
    inc_dirs.extend(module.include_dirs.iter().cloned());
    let mut defs = ws.defines.clone();
    defs.extend(module.defines.clone());

    let mut expanded_digests = Vec::with_capacity(module.files.len());
    let mut key_buf = Vec::new();
    key_buf.extend_from_slice(key_prefix);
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
        let (unit_opt, ubag) = c11::preproc::preprocess_unit_bag_with_mode(
            fpath,
            src,
            &header_map,
            &inc_dirs,
            &defs,
            mode,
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

fn compile_c_unit(
    ctx: &UnitCompileContext<'_>,
    mode: c11::CStandardMode,
    profile: &str,
) -> FrontendUnitOutput {
    let (_, header_map) = c11_header_map(ctx.workspace);
    let mut inc_dirs = ctx.workspace.include_dirs.clone();
    inc_dirs.extend(ctx.module.include_dirs.iter().cloned());
    let mut defs = ctx.workspace.defines.clone();
    defs.extend(ctx.module.defines.clone());

    let mut bag = DiagnosticBag::new(ctx.limits);
    let mut preprocessed_units = Vec::with_capacity(ctx.module.files.len());
    let mut expanded_pairs: Vec<(String, String)> = Vec::with_capacity(ctx.module.files.len());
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
        let (unit_opt, ubag) = c11::preproc::preprocess_unit_bag_with_mode(
            fpath,
            src,
            &header_map,
            &inc_dirs,
            &defs,
            mode,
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
            expanded_pairs.push((fpath.clone(), unit.expanded.clone()));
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
    let (mod_opt, mut compile_bag) = c11::compile_tu_module_with_mode_bag(
        &ctx.module.module_id,
        &expanded_pairs,
        ctx.target,
        ctx.snapshot_id,
        ctx.collect_facts.then_some(&mut facts),
        ctx.limits,
        mode,
        profile,
    );
    compile_bag.map_diagnostics(|d| {
        if let Some(ref primary) = d.primary {
            if let Some((_, unit)) = preprocessed_units.iter().find(|(p, _)| p == &primary.file) {
                c11::preproc::attach_preproc_provenance(d, unit);
            }
        }
    });
    bag.merge(compile_bag);

    let interface_digest = mod_opt
        .as_ref()
        .map(|m| m.interface_digest.clone())
        .unwrap_or_default();

    FrontendUnitOutput {
        module_id: ctx.module.module_id.clone(),
        source_digest,
        interface_digest,
        module_ir: mod_opt,
        facts,
        diagnostics: bag,
    }
}

fn compile_go_workspace_project(
    ctx: &mut ProjectCompileContext<'_>,
    mode: go1::GoStandardMode,
) -> FrontendProjectOutput {
    let mut facts = AnalysisFacts::default();
    let (plan_opt, mut bag) = go1::packages::prepare_multi_package_go1_bag(
        ctx.workspace,
        ctx.workspace.stdlib,
        ctx.limits,
    );
    let Some(plan) = plan_opt else {
        return FrontendProjectOutput {
            program: FrontendProgram::None,
            facts,
            diagnostics: bag,
            package_interfaces: BTreeMap::new(),
        };
    };

    if let Some(body_cache) = ctx.body_cache_v2.as_deref_mut() {
        body_cache.register_synthetic_files(&plan.merged_files);
    }
    let (prog, mut compile_bag) = go1::compile_merged_workspace_with_mode_bag(
        &plan.merged_files,
        ctx.target,
        ctx.snapshot_id,
        ctx.require_entry,
        ctx.collect_facts.then_some(&mut facts),
        ctx.lex_cache
            .as_mut()
            .map(|c| &mut **c as &mut dyn LexCache),
        ctx.body_cache_v2
            .as_mut()
            .map(|c| &mut **c as &mut dyn BodyCacheV2),
        mode,
        ctx.limits,
    );

    if !plan.span_maps.is_empty() {
        compile_bag.map_diagnostics(|d| {
            go1::packages::remap_diagnostic_spans(d, &plan.span_maps);
        });
    }
    bag.merge(compile_bag);

    FrontendProjectOutput {
        program: prog.map_or(FrontendProgram::None, FrontendProgram::V2),
        facts,
        diagnostics: bag,
        package_interfaces: plan.package_interfaces,
    }
}

// ============================================================================
// 5. C11V3Frontend (`c11/0.3`)
// ============================================================================

pub struct C11V3Frontend;

impl LanguageFrontend for C11V3Frontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: C11_V3_PROFILE.to_owned(),
            language_family: "c".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: vec![".h".to_owned()],
            source_extensions: vec![".c".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: true,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::ModularV2
    }

    fn discover_workspace(&self, root: &Path) -> Option<DiagnosticResult<ProjectInput>> {
        let cc = root.join("compile_commands.json");
        if cc.is_file() {
            Some(ProjectInput::from_compile_commands(root.to_path_buf(), cc))
        } else {
            None
        }
    }

    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        extract_c11_dependencies(ws)
    }

    fn unit_granularity(&self) -> UnitGranularity {
        UnitGranularity::PerFile
    }

    fn prepare_unit_key(
        &self,
        ws: &WorkspaceSnapshot,
        module: &ModuleSnapshot,
        dep_interfaces: &BTreeMap<String, String>,
    ) -> Result<UnitCacheInput, DiagnosticBag> {
        prepare_c_unit_key(
            ws,
            module,
            dep_interfaces,
            c11::CStandardMode::C11,
            b"utiny.c11.v3.unit.key.v1\0",
        )
    }

    fn compile_unit(&self, ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
        compile_c_unit(ctx, c11::CStandardMode::C11, C11_V3_PROFILE)
    }

    fn stdlib_archives(&self, ws: &WorkspaceSnapshot) -> Vec<&'static VerifiedLibraryArchive> {
        if ws.stdlib {
            vec![crate::stdlib::c11_stdlib_archive()]
        } else {
            Vec::new()
        }
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        let mut rules = c11_explain_rules(C11_V3_PROFILE);
        rules.extend([
            ExplainRule {
                explain_id: "E-PP-INCLUDE-NOT-FOUND".to_owned(),
                code: "E-PP-INCLUDE-NOT-FOUND".to_owned(),
                category: "user_source".to_owned(),
                stage: "preprocess".to_owned(),
                summary: "C11 preprocessor header file not found".to_owned(),
                rule: "#include target must exist in relative path, configured include_dirs, or virtual stdlib headers".to_owned(),
                applicable_profiles: vec![C11_V3_PROFILE.to_owned()],
                examples: Vec::new(),
            },
            ExplainRule {
                explain_id: "E-PP-DEPTH".to_owned(),
                code: "E-PP-DEPTH".to_owned(),
                category: "user_source".to_owned(),
                stage: "preprocess".to_owned(),
                summary: "C11 preprocessor include or macro depth exceeded".to_owned(),
                rule: "include and macro expansion nesting is bounded to prevent infinite recursion".to_owned(),
                applicable_profiles: vec![C11_V3_PROFILE.to_owned()],
                examples: Vec::new(),
            },
        ]);
        rules
    }

    fn build_suggestion(
        &self,
        diagnostic: &Diagnostic,
        snapshot: &Snapshot,
    ) -> Option<DiagnosticSuggestion> {
        build_c_semicolon_suggestion(diagnostic, snapshot)
    }
}

// ============================================================================
// 6. Go1V3Frontend (`go1/0.3`)
// ============================================================================

pub struct Go1V3Frontend;

impl LanguageFrontend for Go1V3Frontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: GO1_V3_PROFILE.to_owned(),
            language_family: "go".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: true,
            header_extensions: Vec::new(),
            source_extensions: vec![".go".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: true,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::WholeProjectV2
    }

    fn discover_workspace(&self, root: &Path) -> Option<DiagnosticResult<ProjectInput>> {
        let gomod = root.join("go.mod");
        if gomod.is_file() {
            Some(ProjectInput::from_go_mod_root(root.to_path_buf()))
        } else {
            None
        }
    }

    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        extract_go1_dependencies(ws)
    }

    fn compile_project(&self, ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
        compile_go_workspace_project(ctx, go1::GoStandardMode::Go1_22)
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        let mut rules = go1_explain_rules(GO1_V3_PROFILE);
        rules.extend([
            ExplainRule {
                explain_id: "E-IMPORT-UNEXPORTED".to_owned(),
                code: "E-IMPORT-UNEXPORTED".to_owned(),
                category: "user_source".to_owned(),
                stage: "type_check".to_owned(),
                summary: "Cannot reference unexported Go package symbol".to_owned(),
                rule: "cross-package references in Go must start with an ASCII uppercase letter"
                    .to_owned(),
                applicable_profiles: vec![GO1_V3_PROFILE.to_owned()],
                examples: Vec::new(),
            },
            ExplainRule {
                explain_id: "E-DEP-CYCLE".to_owned(),
                code: "E-DEP-CYCLE".to_owned(),
                category: "user_source".to_owned(),
                stage: "import".to_owned(),
                summary: "Circular package import cycle".to_owned(),
                rule: "Go packages must form an acyclic dependency graph".to_owned(),
                applicable_profiles: vec![GO1_V3_PROFILE.to_owned()],
                examples: Vec::new(),
            },
        ]);
        rules
    }

    fn build_suggestion(
        &self,
        diagnostic: &Diagnostic,
        snapshot: &Snapshot,
    ) -> Option<DiagnosticSuggestion> {
        build_go1_v3_suggestion(diagnostic, snapshot)
    }
}

// ============================================================================
// 7. C23V4Frontend (`c23/0.4` — ISO/IEC 9899:2024)
// ============================================================================

pub struct C23V4Frontend;

impl LanguageFrontend for C23V4Frontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: C23_V4_PROFILE.to_owned(),
            language_family: "c".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: vec![".h".to_owned()],
            source_extensions: vec![".c".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: true,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::ModularV2
    }

    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        extract_c_dependencies_with_mode(ws, c11::CStandardMode::C23)
    }

    fn unit_granularity(&self) -> UnitGranularity {
        UnitGranularity::PerFile
    }

    fn prepare_unit_key(
        &self,
        ws: &WorkspaceSnapshot,
        module: &ModuleSnapshot,
        dep_interfaces: &BTreeMap<String, String>,
    ) -> Result<UnitCacheInput, DiagnosticBag> {
        prepare_c_unit_key(
            ws,
            module,
            dep_interfaces,
            c11::CStandardMode::C23,
            b"utiny.c23.v4.unit.key.v1\0",
        )
    }

    fn compile_unit(&self, ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
        compile_c_unit(ctx, c11::CStandardMode::C23, C23_V4_PROFILE)
    }

    fn stdlib_archives(&self, ws: &WorkspaceSnapshot) -> Vec<&'static VerifiedLibraryArchive> {
        if ws.stdlib {
            vec![crate::stdlib::c11_stdlib_archive()]
        } else {
            Vec::new()
        }
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        c11_explain_rules(C23_V4_PROFILE)
    }

    fn build_suggestion(
        &self,
        diagnostic: &Diagnostic,
        snapshot: &Snapshot,
    ) -> Option<DiagnosticSuggestion> {
        build_c_semicolon_suggestion(diagnostic, snapshot)
    }
}

// ============================================================================
// 8. Go127V4Frontend (`go1.27/0.4` — Go 1.27 Specification)
// ============================================================================

pub struct Go127V4Frontend;

impl LanguageFrontend for Go127V4Frontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: GO1_27_V4_PROFILE.to_owned(),
            language_family: "go".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: true,
            header_extensions: Vec::new(),
            source_extensions: vec![".go".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: true,
            supports_parallel_modules: true,
            supports_multi_error_recovery: true,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::WholeProjectV2
    }

    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        extract_go1_dependencies(ws)
    }

    fn compile_project(&self, ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
        compile_go_workspace_project(ctx, go1::GoStandardMode::Go1_27)
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        go1_explain_rules(GO1_27_V4_PROFILE)
    }

    fn build_suggestion(
        &self,
        diagnostic: &Diagnostic,
        snapshot: &Snapshot,
    ) -> Option<DiagnosticSuggestion> {
        build_go1_v3_suggestion(diagnostic, snapshot)
    }
}

fn c11_explain_rules(profile: &str) -> Vec<ExplainRule> {
    vec![
        ExplainRule {
            explain_id: "E-C11-DECLARATION".to_owned(),
            code: "E-C11-DECLARATION".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Undeclared identifier or function in C11".to_owned(),
            rule: "identifiers and functions must be declared before use in C11".to_owned(),
            applicable_profiles: vec![profile.to_owned()],
            examples: vec![ExplainExample {
                bad: "int main(void) { return missing; }".to_owned(),
                good: "int main(void) { int x = 0; return x; }".to_owned(),
                note: None,
            }],
        },
        ExplainRule {
            explain_id: "E-TYPE-ASSIGN".to_owned(),
            code: "E-TYPE-ASSIGN".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Incompatible type assignment".to_owned(),
            rule: "assigned expression type must be compatible with the target type".to_owned(),
            applicable_profiles: vec![profile.to_owned()],
            examples: vec![ExplainExample {
                bad: "struct S { int x; }; int main(void) { struct S s = {1}; int n = s; return n; }".to_owned(),
                good: "struct S { int x; }; int main(void) { struct S s = {1}; int n = s.x; return n; }".to_owned(),
                note: None,
            }],
        },
        ExplainRule {
            explain_id: "type.argument.exact".to_owned(),
            code: "E-TYPE-ARGUMENT".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Argument type mismatch".to_owned(),
            rule: "argument types must match parameter types".to_owned(),
            applicable_profiles: vec![profile.to_owned()],
            examples: Vec::new(),
        },
        ExplainRule {
            explain_id: "E-TYPE-ARGUMENT".to_owned(),
            code: "E-TYPE-ARGUMENT".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Argument type mismatch".to_owned(),
            rule: "argument types must match parameter types".to_owned(),
            applicable_profiles: vec![profile.to_owned()],
            examples: Vec::new(),
        },
    ]
}

fn go1_explain_rules(profile: &str) -> Vec<ExplainRule> {
    vec![
        ExplainRule {
            explain_id: "type.assign.exact".to_owned(),
            code: "E-TYPE-ASSIGN".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Go requires exact type equality on assignment".to_owned(),
            rule: "go1 requires exact type equality on assignment and performs no implicit numeric conversion".to_owned(),
            applicable_profiles: vec![profile.to_owned()],
            examples: vec![ExplainExample {
                bad: "var a int32 = 1; var b float32 = a".to_owned(),
                good: "var a int32 = 1; var b float32 = float32(a)".to_owned(),
                note: None,
            }],
        },
        ExplainRule {
            explain_id: "E-TYPE-ASSIGN".to_owned(),
            code: "E-TYPE-ASSIGN".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Go assignment type mismatch".to_owned(),
            rule: "go1 requires exact type equality on assignment and performs no implicit numeric conversion".to_owned(),
            applicable_profiles: vec![profile.to_owned()],
            examples: vec![ExplainExample {
                bad: "var a int32 = 1; var b float32 = a".to_owned(),
                good: "var a int32 = 1; var b float32 = float32(a)".to_owned(),
                note: None,
            }],
        },
        ExplainRule {
            explain_id: "type.argument.exact".to_owned(),
            code: "E-TYPE-ARGUMENT".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Go call argument type mismatch".to_owned(),
            rule: "argument types must exactly match parameter types in Go".to_owned(),
            applicable_profiles: vec![profile.to_owned()],
            examples: Vec::new(),
        },
        ExplainRule {
            explain_id: "E-TYPE-ARGUMENT".to_owned(),
            code: "E-TYPE-ARGUMENT".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Go call argument type mismatch".to_owned(),
            rule: "argument types must exactly match parameter types in Go".to_owned(),
            applicable_profiles: vec![profile.to_owned()],
            examples: Vec::new(),
        },
        ExplainRule {
            explain_id: "type.conversion.go_explicit".to_owned(),
            code: "E-TYPE-CONVERSION".to_owned(),
            category: "user_source".to_owned(),
            stage: "type_check".to_owned(),
            summary: "Go explicit conversion rule".to_owned(),
            rule: "explicit Go conversions T(x) are supported between numeric types and complex widths; bool cannot convert to numeric".to_owned(),
            applicable_profiles: vec![profile.to_owned()],
            examples: vec![ExplainExample {
                bad: "var b bool = true; var x int = int(b)".to_owned(),
                good: "var x int = 1".to_owned(),
                note: None,
            }],
        },
    ]
}

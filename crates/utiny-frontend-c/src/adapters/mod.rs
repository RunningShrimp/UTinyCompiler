//! Built-in C frontend adapters (`c11/0.2`, `c11/0.3`, `c23/0.4`,
//! `c11-native/0.5`) unified behind parameterized helpers (`SPEC-SPI-001`, `ADR-014`).

use crate::c11;
use std::collections::{BTreeMap, BTreeSet};
use utiny_base::diagnostic::{Applicability, Diagnostic, DiagnosticSuggestion, SuggestionBuilder};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::diagnostic_explain::{ExplainExample, ExplainRule};
use utiny_base::source::{Snapshot, digest_bytes};
use utiny_base::workspace_model::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_NATIVE,
};
use utiny_base::workspace_model::{ModuleSnapshot, WorkspaceSnapshot};
use utiny_frontend_cpreproc::CStandardMode;
use utiny_frontend_spi::facts::AnalysisFacts;
use utiny_frontend_spi::profiles::{
    C11_NATIVE_V5_PROFILE, C11_PROFILE, C11_V3_PROFILE, C23_V4_PROFILE,
};
use utiny_frontend_spi::spi::{
    CompilationMode, FrontendDependencyGraph, FrontendGraphEdge, FrontendGraphNode,
    FrontendProgram, FrontendProjectOutput, FrontendUnitOutput, LanguageFrontend,
    ProjectCompileContext, UnitCacheInput, UnitCompileContext, UnitGranularity,
};
use utiny_frontend_spi::{BodyCacheV2, LexCache};
use utiny_ir::v2::VerifiedLibraryArchive;

pub struct C11V2Frontend;
pub struct C11V3Frontend;
pub struct C23V4Frontend;
pub struct C11NativeFrontend;

struct CAdapterConfig {
    profile: &'static str,
    mode: CompilationMode,
    std_mode: CStandardMode,
    unit_key_prefix: &'static [u8],
    workspace_manifest: bool,
    stdlib: bool,
    parallel_modules: bool,
    extra_explain: ExtraCExplain,
}

#[derive(Clone, Copy)]
enum ExtraCExplain {
    None,
    PreprocV3,
    NativeAsm,
}

const C11_V2_CFG: CAdapterConfig = CAdapterConfig {
    profile: C11_PROFILE,
    mode: CompilationMode::WholeProjectV2,
    std_mode: CStandardMode::C11,
    unit_key_prefix: b"",
    workspace_manifest: false,
    stdlib: false,
    parallel_modules: false,
    extra_explain: ExtraCExplain::None,
};

const C11_V3_CFG: CAdapterConfig = CAdapterConfig {
    profile: C11_V3_PROFILE,
    mode: CompilationMode::ModularV2,
    std_mode: CStandardMode::C11,
    unit_key_prefix: b"utiny.c11.v3.unit.key.v1\0",
    workspace_manifest: true,
    stdlib: true,
    parallel_modules: true,
    extra_explain: ExtraCExplain::PreprocV3,
};

const C23_V4_CFG: CAdapterConfig = CAdapterConfig {
    profile: C23_V4_PROFILE,
    mode: CompilationMode::ModularV2,
    std_mode: CStandardMode::C23,
    unit_key_prefix: b"utiny.c23.v4.unit.key.v1\0",
    workspace_manifest: true,
    stdlib: true,
    parallel_modules: true,
    extra_explain: ExtraCExplain::None,
};

// User ruling 2026-12-14: the native profile accepts `asm`/`__asm__`/
// `asm_inline` statements so real kernel headers pass the utiny frontend and
// mid end. Every asm block stays an opaque IR leaf (`llvm-ir` refuses it as
// E-NATIVE-ASM pending Wave 2 LLVM InlineAsm/CallBr lowering).
const C11_NATIVE_CFG: CAdapterConfig = CAdapterConfig {
    profile: C11_NATIVE_V5_PROFILE,
    mode: CompilationMode::ModularV2,
    std_mode: CStandardMode::C11Native,
    unit_key_prefix: b"utiny.c11.native.v5.unit.key.v1\0",
    workspace_manifest: true,
    stdlib: true,
    parallel_modules: true,
    extra_explain: ExtraCExplain::NativeAsm,
};

macro_rules! impl_c_frontend {
    ($ty:ident, $cfg:expr) => {
        impl LanguageFrontend for $ty {
            fn descriptor(&self) -> ProfileDescriptor {
                c_descriptor(&$cfg)
            }

            fn compilation_mode(&self) -> CompilationMode {
                $cfg.mode
            }

            fn extract_dependencies(
                &self,
                ws: &WorkspaceSnapshot,
            ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
                extract_c_dependencies_with_mode(ws, $cfg.std_mode)
            }

            fn compile_project(
                &self,
                ctx: &mut ProjectCompileContext<'_>,
            ) -> FrontendProjectOutput {
                if $cfg.mode == CompilationMode::WholeProjectV2 {
                    compile_c_whole_project(ctx)
                } else {
                    FrontendProjectOutput {
                        program: FrontendProgram::None,
                        facts: AnalysisFacts::default(),
                        diagnostics: DiagnosticBag::default(),
                        package_interfaces: BTreeMap::new(),
                    }
                }
            }

            fn unit_granularity(&self) -> UnitGranularity {
                if $cfg.mode == CompilationMode::ModularV2 {
                    UnitGranularity::PerFile
                } else {
                    UnitGranularity::PerModule
                }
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
                    $cfg.std_mode,
                    $cfg.unit_key_prefix,
                )
            }

            fn compile_unit(&self, ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
                compile_c_unit(ctx, $cfg.std_mode, $cfg.profile)
            }

            fn stdlib_archives(
                &self,
                ws: &WorkspaceSnapshot,
            ) -> Vec<&'static VerifiedLibraryArchive> {
                if $cfg.stdlib && ws.stdlib {
                    vec![crate::c11::stdlib_archive::c11_stdlib_archive()]
                } else {
                    Vec::new()
                }
            }

            fn explain_rules(&self) -> Vec<ExplainRule> {
                c_explain_rules_for($cfg.profile, $cfg.extra_explain)
            }

            fn build_suggestion(
                &self,
                diagnostic: &Diagnostic,
                snapshot: &Snapshot,
            ) -> Option<DiagnosticSuggestion> {
                build_c_semicolon_suggestion(diagnostic, snapshot)
            }
        }
    };
}

impl_c_frontend!(C11V2Frontend, C11_V2_CFG);
impl_c_frontend!(C11V3Frontend, C11_V3_CFG);
impl_c_frontend!(C23V4Frontend, C23_V4_CFG);
impl_c_frontend!(C11NativeFrontend, C11_NATIVE_CFG);

fn c_descriptor(cfg: &CAdapterConfig) -> ProfileDescriptor {
    ProfileDescriptor {
        profile: cfg.profile.to_owned(),
        language_family: "c".to_owned(),
        target: TARGET_NATIVE.to_owned(),
        ir_version: IrVersion::V2,
        supports_workspace_manifest: cfg.workspace_manifest,
        allow_inserted_lex_spans: false,
        header_extensions: if cfg.workspace_manifest {
            vec![".h".to_owned()]
        } else {
            Vec::new()
        },
        source_extensions: vec![".c".to_owned()],
        entry_policy: EntrySignaturePolicy::I32Return,
        supports_stdlib: cfg.stdlib,
        supports_parallel_modules: cfg.parallel_modules,
        supports_multi_error_recovery: true,
    }
}

fn compile_c_whole_project(ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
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

fn c11_header_map(ws: &WorkspaceSnapshot) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let virtual_headers = if ws.stdlib {
        utiny_stdlib::virtual_c11_headers()
    } else {
        BTreeMap::new()
    };
    let mut header_map = virtual_headers.clone();
    for h in &ws.headers {
        if let Ok(s) = std::str::from_utf8(&h.bytes) {
            header_map.insert(h.logical_path.clone(), s.to_owned());
        }
    }
    // Single-translation-unit idiom: `#include "impl.c"` inlines a sibling
    // module source as plain text (clang semantics; expat's xmltok.c).
    for m in &ws.modules {
        for f in &m.files {
            let logical = match &m.dir {
                Some(d) if !d.is_empty() => format!("{d}/{f}"),
                _ => f.clone(),
            };
            if let Some(entry) = ws.snapshot.files.iter().find(|c| c.logical_path == logical) {
                if let Ok(s) = std::str::from_utf8(&entry.bytes) {
                    header_map.insert(logical, s.to_owned());
                }
            }
        }
    }
    (virtual_headers, header_map)
}

fn collect_inlined_units(ws: &WorkspaceSnapshot, profile: &str) -> BTreeSet<String> {
    let mut sibling_files: BTreeSet<String> = BTreeSet::new();
    for m in &ws.modules {
        if m.language_profile == profile {
            for f in &m.files {
                sibling_files.insert(f.clone());
            }
        }
    }
    let mut inlined_units: BTreeSet<String> = BTreeSet::new();
    for fpath in &sibling_files {
        if !fpath.ends_with(".c") {
            continue;
        }
        let Some(cf) = ws.snapshot.files.iter().find(|f| f.logical_path == *fpath) else {
            continue;
        };
        let Ok(src) = std::str::from_utf8(&cf.bytes) else {
            continue;
        };
        for line in src.lines() {
            let Some(rest) = line.trim().strip_prefix('#') else {
                continue;
            };
            let rest = rest.trim_start();
            if !rest.starts_with("include") {
                continue;
            }
            if let Some(target) = rest
                .trim_start_matches("include")
                .trim_start()
                .strip_prefix('"')
                .and_then(|s| s.split('"').next())
            {
                if target.ends_with(".c") {
                    if let Some(full) = sibling_files
                        .iter()
                        .find(|f| f.as_str() == target || f.ends_with(&format!("/{target}")))
                    {
                        inlined_units.insert(full.clone());
                    }
                }
            }
        }
    }
    inlined_units
}

fn extract_c_dependencies_with_mode(
    ws: &WorkspaceSnapshot,
    mode: CStandardMode,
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
                if let Ok(unit) = utiny_frontend_cpreproc::preprocess_unit_with_mode(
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

fn prepare_c_unit_key(
    ws: &WorkspaceSnapshot,
    module: &ModuleSnapshot,
    dep_interfaces: &BTreeMap<String, String>,
    mode: CStandardMode,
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
        let (unit_opt, ubag) = utiny_frontend_cpreproc::preprocess_unit_bag_with_mode_and_forced(
            fpath,
            src,
            &header_map,
            &inc_dirs,
            &defs,
            mode,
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

fn compile_c_unit(
    ctx: &UnitCompileContext<'_>,
    mode: CStandardMode,
    profile: &str,
) -> FrontendUnitOutput {
    let (_, header_map) = c11_header_map(ctx.workspace);
    let mut inc_dirs = ctx.workspace.include_dirs.clone();
    inc_dirs.extend(ctx.module.include_dirs.iter().cloned());
    let mut defs = ctx.workspace.defines.clone();
    defs.extend(ctx.module.defines.clone());

    let mut bag = DiagnosticBag::new(ctx.limits);
    let inlined_units = collect_inlined_units(ctx.workspace, ctx.module.language_profile.as_str());
    let mut preprocessed_units = Vec::with_capacity(ctx.module.files.len());
    let mut expanded_pairs: Vec<(String, String)> = Vec::with_capacity(ctx.module.files.len());
    let mut digest_material = Vec::new();
    let mut single_digest: Option<String> = None;

    for fpath in &ctx.module.files {
        if inlined_units.contains(fpath) {
            continue;
        }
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
        let (unit_opt, ubag) = utiny_frontend_cpreproc::preprocess_unit_bag_with_mode_and_forced(
            fpath,
            src,
            &header_map,
            &inc_dirs,
            &defs,
            mode,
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
                utiny_frontend_cpreproc::attach_preproc_provenance(d, unit);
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

fn c_explain_rules_for(profile: &str, extra: ExtraCExplain) -> Vec<ExplainRule> {
    let mut rules = vec![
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
    ];
    match extra {
        ExtraCExplain::None => {}
        ExtraCExplain::PreprocV3 => rules.extend([
            ExplainRule {
                explain_id: "E-PP-INCLUDE-NOT-FOUND".to_owned(),
                code: "E-PP-INCLUDE-NOT-FOUND".to_owned(),
                category: "user_source".to_owned(),
                stage: "preprocess".to_owned(),
                summary: "C11 preprocessor header file not found".to_owned(),
                rule: "#include target must exist in relative path, configured include_dirs, or virtual stdlib headers".to_owned(),
                applicable_profiles: vec![profile.to_owned()],
                examples: Vec::new(),
            },
            ExplainRule {
                explain_id: "E-PP-DEPTH".to_owned(),
                code: "E-PP-DEPTH".to_owned(),
                category: "user_source".to_owned(),
                stage: "preprocess".to_owned(),
                summary: "C11 preprocessor include or macro depth exceeded".to_owned(),
                rule: "include and macro expansion nesting is bounded to prevent infinite recursion".to_owned(),
                applicable_profiles: vec![profile.to_owned()],
                examples: Vec::new(),
            },
        ]),
        ExtraCExplain::NativeAsm => rules.extend([
            ExplainRule {
                explain_id: "E-C11-ASM-GOTO".to_owned(),
                code: "E-C11-ASM-GOTO".to_owned(),
                category: "user_source".to_owned(),
                stage: "parse".to_owned(),
                summary: "`asm goto` is not supported".to_owned(),
                rule: "`asm goto` transfers control out of the asm statement, which the native IR cannot model yet".to_owned(),
                applicable_profiles: vec![profile.to_owned()],
                examples: vec![ExplainExample {
                    bad: "int main(void) {\n\tasm volatile goto(\"jmp %l0\" : : : : out);\n\treturn 7;\nout:\n\treturn 8;\n}".to_owned(),
                    good: "int main(void) {\n\tasm volatile(\"nop\"); // plain asm without labels is accepted\n\treturn 8; // express the exit path in ordinary C control flow\n}".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-PP-INCLUDE-NOT-FOUND".to_owned(),
                code: "E-PP-INCLUDE-NOT-FOUND".to_owned(),
                category: "user_source".to_owned(),
                stage: "preprocess".to_owned(),
                summary: "C preprocessor header file not found".to_owned(),
                rule: "#include target must exist in relative path, configured include_dirs, or virtual stdlib headers".to_owned(),
                applicable_profiles: vec![profile.to_owned()],
                examples: Vec::new(),
            },
        ]),
    }
    rules
}

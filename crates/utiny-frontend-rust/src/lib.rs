//! Rust 2024 (`rust2024/0.1`) language frontend: lexer -> macro expansion -> parser ->
//! module/visibility resolution -> type/trait/exhaustiveness checking -> ownership & borrow
//! checking -> deterministic Drop/TaggedEnum/Rc/RefCell IR v2 lowering (`SPEC-RUST-001`).

pub mod ast;
pub mod borrowck;
pub mod exhaustiveness;
pub mod explain;
pub mod lexer;
pub mod lower;
pub mod macro_expand;
pub mod parser;
pub mod prelude;
pub mod sema;
pub mod types;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use utiny_core::diagnostic::{Diagnostic, DiagnosticResult, SourceSpan};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::diagnostic_explain::ExplainRule;
use utiny_core::project::{
    EntrySignaturePolicy, IrVersion, ProfileDescriptor, ProjectInput, RUST2024_PROFILE,
    TARGET_VM64_V2,
};
use utiny_core::workspace::WorkspaceSnapshot;

use utiny_frontend_spi::facts::AnalysisFacts;
use utiny_frontend_spi::spi::{
    CompilationMode, FrontendDependencyGraph, FrontendGraphEdge, FrontendGraphNode,
    FrontendProgram, FrontendProjectOutput, LanguageFrontend, ProjectCompileContext,
};

use sema::{CrateRoot, RustSourceFile, Sema};

/// Rust 2024 language frontend (`WholeProjectV2`).
pub struct Rust2024Frontend;

impl LanguageFrontend for Rust2024Frontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: RUST2024_PROFILE.to_owned(),
            language_family: "rust".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: Vec::new(),
            source_extensions: vec![".rs".to_owned()],
            entry_policy: EntrySignaturePolicy::UnitReturn,
            supports_stdlib: true,
            // WholeProjectV2 mode: `--jobs N` parallelism is handled inside the
            // frontend, not via the driver's v3 module-parallel pipeline.
            supports_parallel_modules: false,
            supports_multi_error_recovery: true,
        }
    }

    fn compilation_mode(&self) -> CompilationMode {
        CompilationMode::WholeProjectV2
    }

    fn discover_workspace(&self, root: &Path) -> Option<DiagnosticResult<ProjectInput>> {
        let cargo = root.join("Cargo.toml");
        if cargo.is_file() {
            Some(ProjectInput::from_cargo_root(root.to_path_buf()))
        } else {
            None
        }
    }

    fn extract_dependencies(
        &self,
        ws: &WorkspaceSnapshot,
    ) -> Result<FrontendDependencyGraph, DiagnosticBag> {
        extract_rust_dependencies(ws)
    }

    fn compile_project(&self, ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
        compile_rust_project(ctx)
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        explain::rust2024_explain_rules()
    }
}

// ============================================================================
// Dependency extraction for `utiny graph`
// ============================================================================

fn extract_rust_dependencies(
    ws: &WorkspaceSnapshot,
) -> Result<FrontendDependencyGraph, DiagnosticBag> {
    let mut node_set: BTreeSet<FrontendGraphNode> = BTreeSet::new();
    let mut edge_set: BTreeSet<FrontendGraphEdge> = BTreeSet::new();
    let mut module_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();

    let files: Vec<RustSourceFile> = ws
        .snapshot
        .files
        .iter()
        .filter_map(|f| {
            std::str::from_utf8(&f.bytes).ok().map(|s| RustSourceFile {
                logical_path: f.logical_path.clone(),
                text: s.to_owned(),
            })
        })
        .collect();
    let module_ids: Vec<String> = ws.modules.iter().map(|m| m.module_id.clone()).collect();
    let crates = sema::plan_crates(&files, &module_ids);

    let mut bag = DiagnosticBag::new(utiny_core::diagnostic::DiagnosticLimits::default());
    for krate in &crates {
        let mut shared_macros = BTreeMap::new();
        let mut crate_files: Vec<&RustSourceFile> = files
            .iter()
            .filter(|f| sema::file_module_path(krate, &f.logical_path).is_some())
            .collect();
        crate_files.sort_by(|a, b| a.logical_path.cmp(&b.logical_path));
        node_set.insert(FrontendGraphNode {
            id: krate.name.clone(),
            kind: "module",
            label: krate.name.clone(),
            path: Some(krate.root_file.clone()),
            module_id: Some(krate.name.clone()),
        });
        for f in crate_files {
            node_set.insert(FrontendGraphNode {
                id: format!("file:{}", f.logical_path),
                kind: "file",
                label: f.logical_path.clone(),
                path: Some(f.logical_path.clone()),
                module_id: Some(krate.name.clone()),
            });
            let tokens = lexer::lex_file(&f.logical_path, &f.text, &mut bag);
            let expanded = macro_expand::expand_macros(tokens, &mut shared_macros, &mut bag);
            // Lightweight edge scan over use/mod declarations (no full parse needed: parse and
            // recover silently for graph purposes).
            let ast = parser::parse_file(
                &f.logical_path,
                expanded,
                utiny_core::diagnostic::DiagnosticLimits::default(),
                &mut DiagnosticBag::new(utiny_core::diagnostic::DiagnosticLimits::default()),
            );
            for item in &ast.items {
                match &item.kind {
                    ast::ItemKind::Mod { name, items } => {
                        if items.is_none() {
                            for cand in [
                                format!("{}/{name}.rs", krate.src_dir),
                                format!("{}/{name}/mod.rs", krate.src_dir),
                            ] {
                                if files.iter().any(|x| x.logical_path == cand) {
                                    edge_set.insert(FrontendGraphEdge {
                                        from: format!("file:{}", f.logical_path),
                                        to: format!("file:{cand}"),
                                        kind: "imports",
                                        source: Some(item.span.clone()),
                                    });
                                }
                            }
                        }
                    }
                    ast::ItemKind::Use(tree) => {
                        let first = tree.prefix.first().cloned().unwrap_or_default();
                        if utiny_stdlib::rust2024_stdlib::is_virtual_std_root(&first) {
                            let sid = format!("stdlib:{first}");
                            node_set.insert(FrontendGraphNode {
                                id: sid.clone(),
                                kind: "stdlib",
                                label: first.clone(),
                                path: None,
                                module_id: None,
                            });
                            edge_set.insert(FrontendGraphEdge {
                                from: format!("file:{}", f.logical_path),
                                to: sid,
                                kind: "links_stdlib",
                                source: Some(tree.span.clone()),
                            });
                        } else if first != "crate" && first != "self" && first != "super" {
                            for other in &crates {
                                if other.name == first {
                                    edge_set.insert(FrontendGraphEdge {
                                        from: krate.name.clone(),
                                        to: other.name.clone(),
                                        kind: "imports",
                                        source: Some(tree.span.clone()),
                                    });
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        module_deps.entry(krate.name.clone()).or_default();
    }
    // Cross-crate deps from crate name references.
    let mut sorted_deps: Vec<String> = edge_set
        .iter()
        .filter(|e| e.kind == "imports" && !e.from.starts_with("file:"))
        .map(|e| e.to.clone())
        .collect();
    sorted_deps.sort();
    sorted_deps.dedup();
    for e in &edge_set {
        if e.kind == "imports" && !e.from.starts_with("file:") {
            module_deps
                .entry(e.from.clone())
                .or_default()
                .push(e.to.clone());
        }
    }
    for deps in module_deps.values_mut() {
        deps.sort();
        deps.dedup();
    }

    Ok(FrontendDependencyGraph {
        extra_nodes: node_set.into_iter().collect(),
        extra_edges: edge_set.into_iter().collect(),
        module_deps,
    })
}

// ============================================================================
// Whole-project compilation pipeline
// ============================================================================

/// Whole-project compilation pipeline (public for test harnesses).
pub fn compile_rust_project(ctx: &mut ProjectCompileContext<'_>) -> FrontendProjectOutput {
    let mut facts = AnalysisFacts::default();
    let mut bag = DiagnosticBag::new(ctx.limits);
    let empty = FrontendProjectOutput {
        program: FrontendProgram::None,
        facts: facts.clone(),
        diagnostics: DiagnosticBag::new(ctx.limits),
        package_interfaces: BTreeMap::new(),
    };

    // 1. Gather sources (sorted for determinism) + inject the virtual std prelude.
    let mut files: Vec<RustSourceFile> = ctx
        .workspace
        .snapshot
        .files
        .iter()
        .filter_map(|f| {
            std::str::from_utf8(&f.bytes).ok().map(|s| RustSourceFile {
                logical_path: f.logical_path.clone(),
                text: s.to_owned(),
            })
        })
        .collect();
    files.sort_by(|a, b| a.logical_path.cmp(&b.logical_path));
    if files.is_empty() {
        bag.push_boxed(Diagnostic::project_config(
            "E-PROJECT-EMPTY-MANIFEST",
            "project manifest contains no Rust source files",
            "list at least one `.rs` source file",
        ));
        return FrontendProjectOutput {
            diagnostics: bag,
            ..empty
        };
    }
    files.push(RustSourceFile {
        logical_path: "__prelude__/std.rs".to_owned(),
        text: prelude::RUST2024_PRELUDE_SRC.to_owned(),
    });

    // 2. Lex + macro expand + parse per crate.
    let module_ids: Vec<String> = ctx
        .workspace
        .modules
        .iter()
        .map(|m| m.module_id.clone())
        .collect();
    let mut crates = sema::plan_crates(&files[..files.len() - 1], &module_ids);
    crates.push(CrateRoot {
        name: sema::PRELUDE_MOD[0].to_owned(),
        root_file: "__prelude__/std.rs".to_owned(),
        src_dir: "__prelude__".to_owned(),
        is_lib: true,
    });
    let mut asts: BTreeMap<String, ast::CrateFile> = BTreeMap::new();
    for krate in &crates {
        let mut shared_macros = BTreeMap::new();
        let mut crate_files: Vec<&RustSourceFile> = files
            .iter()
            .filter(|f| sema::file_module_path(krate, &f.logical_path).is_some())
            .collect();
        crate_files.sort_by(|a, b| a.logical_path.cmp(&b.logical_path));
        // Root file first so `macro_rules!` in roots precede module files.
        crate_files.sort_by_key(|f| usize::from(f.logical_path != krate.root_file));
        for f in crate_files {
            if asts.contains_key(&f.logical_path) {
                continue;
            }
            let tokens = lexer::lex_file(&f.logical_path, &f.text, &mut bag);
            let expanded = macro_expand::expand_macros(tokens, &mut shared_macros, &mut bag);
            let ast = parser::parse_file(&f.logical_path, expanded, ctx.limits, &mut bag);
            asts.insert(f.logical_path.clone(), ast);
        }
    }
    if bag.has_errors() {
        return FrontendProjectOutput {
            diagnostics: bag,
            ..empty
        };
    }

    // 3. Module structure, declarations, use resolution.
    let mut sema = Sema::new(&mut bag, ctx.limits);
    sema.build_modules(&crates, asts);
    if sema.has_errors() {
        return FrontendProjectOutput {
            diagnostics: bag,
            ..empty
        };
    }

    // 4. Trait validation + body checks + borrow checking.
    sema.validate_traits();
    sema.check_all_bodies();
    if sema.has_errors() {
        return FrontendProjectOutput {
            diagnostics: bag,
            ..empty
        };
    }
    sema.borrowck_all();
    if sema.has_errors() {
        return FrontendProjectOutput {
            diagnostics: bag,
            ..empty
        };
    }

    // 5. Entry point requirement.
    if ctx.require_entry && sema.prog.main_fn.is_none() {
        sema.push_diag(err_entry_missing(&sema));
        return FrontendProjectOutput {
            diagnostics: bag,
            ..empty
        };
    }

    // 6. Lower to IR v2.
    let prog = std::mem::take(&mut sema.prog);
    let had_errors = sema.has_errors();
    drop(sema);
    let program = if had_errors {
        None
    } else {
        match lower::lower_program(
            &prog,
            ctx.target,
            ctx.snapshot_id,
            ctx.require_entry,
            &mut bag,
        ) {
            Ok(p) => Some(p),
            Err(d) => {
                bag.push_boxed(d);
                None
            }
        }
    };

    FrontendProjectOutput {
        program: program.map_or(FrontendProgram::None, FrontendProgram::V2),
        facts: std::mem::take(&mut facts),
        diagnostics: bag,
        package_interfaces: BTreeMap::new(),
    }
}

fn err_entry_missing(sema: &Sema) -> Box<Diagnostic> {
    let file = sema
        .crates
        .first()
        .map(|c| c.root_file.clone())
        .unwrap_or_else(|| "src/main.rs".to_owned());
    let mut d = Diagnostic::project_config(
        "E-RUST-BIND",
        "no `main` function found in the crate root",
        "define `fn main()` in `src/main.rs` or the crate root",
    );
    d.category = "user_source".to_owned();
    d.stage = "type_check".to_owned();
    d.primary = Some(Box::new(SourceSpan {
        file,
        start: 0,
        end: 0,
    }));
    d
}

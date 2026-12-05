use super::*;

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

pub(crate) fn err_entry_missing(sema: &Sema) -> Box<Diagnostic> {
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

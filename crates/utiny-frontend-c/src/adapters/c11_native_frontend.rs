use super::*;

// ============================================================================
// 8. C11NativeFrontend (`c11-native/0.5` — GNU inline assembly acceptance)
// ============================================================================
// User ruling 2026-12-14: the native profile accepts `asm`/`__asm__`/
// `asm_inline` statements so real kernel headers pass the utiny frontend and
// mid end. Every asm block stays an opaque IR leaf: the VM refuses it
// (E-VM-ASM) and only the `c11-emit` backend prints it for the downstream
// native compiler. Anti-cheating boundary unchanged: the whole utiny
// frontend/mid-end still runs on every translation unit.

pub struct C11NativeFrontend;

impl LanguageFrontend for C11NativeFrontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: C11_NATIVE_V5_PROFILE.to_owned(),
            language_family: "c".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: vec![".h".to_owned()],
            source_extensions: vec![".c".to_owned()],
            entry_policy: EntrySignaturePolicy::AnyScalarOrUnit,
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
        extract_c_dependencies_with_mode(ws, utiny_frontend_cpreproc::CStandardMode::C11Native)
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
            utiny_frontend_cpreproc::CStandardMode::C11Native,
            b"utiny.c11.native.v5.unit.key.v1\0",
        )
    }

    fn compile_unit(&self, ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
        compile_c_unit(
            ctx,
            utiny_frontend_cpreproc::CStandardMode::C11Native,
            C11_NATIVE_V5_PROFILE,
        )
    }

    fn stdlib_archives(&self, ws: &WorkspaceSnapshot) -> Vec<&'static VerifiedLibraryArchive> {
        if ws.stdlib {
            vec![crate::c11::stdlib_archive::c11_stdlib_archive()]
        } else {
            Vec::new()
        }
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        let mut rules = c11_explain_rules(C11_NATIVE_V5_PROFILE);
        rules.extend([
            ExplainRule {
                explain_id: "E-C11-ASM-GOTO".to_owned(),
                code: "E-C11-ASM-GOTO".to_owned(),
                category: "user_source".to_owned(),
                stage: "lower".to_owned(),
                summary: "`asm goto` cannot be emitted as C: a target or fallthrough block carries a phi, or a label collides with the generated block label `utiny_bb<N>`".to_owned(),
                rule: "the c11-emit backend emits `asm goto` as a GNU `__asm__ [__volatile__] goto(...)` statement with the source label table as its fifth section and an explicit `goto` to the fallthrough block; every target block and the fallthrough block must be free of `LirInst::Phi` (phi copies cannot be placed on the asm jump edge), and no source label may be shaped like `utiny_bb<digits>` because C gives labels their own namespace and the emitter generates `utiny_bb<N>` labels".to_owned(),
                applicable_profiles: vec![C11_NATIVE_V5_PROFILE.to_owned()],
                examples: vec![ExplainExample {
                    bad: "int f(void) {\n\tasm goto(\"jmp %l[utiny_bb5]\" : : : : utiny_bb5);\n\treturn 7;\nutiny_bb5:\n\treturn 8;\n}".to_owned(),
                    good: "int f(void) {\n\tasm goto(\"jmp %l[l_done]\" : : : : l_done);\n\treturn 7;\nl_done:\n\treturn 8;\n}".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-C11-ASM-GOTO-LABEL".to_owned(),
                code: "E-C11-ASM-GOTO-LABEL".to_owned(),
                category: "user_source".to_owned(),
                stage: "type_check".to_owned(),
                summary: "`asm goto` label is not defined in this function".to_owned(),
                rule: "every identifier in an `asm goto` label table must be bound by a labeled statement in the same function".to_owned(),
                applicable_profiles: vec![C11_NATIVE_V5_PROFILE.to_owned()],
                examples: vec![ExplainExample {
                    bad: "int f(void) {\n\tasm goto(\"jmp %l[ghost];\" : : : : ghost);\n\treturn 0;\n}".to_owned(),
                    good: "int f(void) {\n\tasm goto(\"jmp %l[out];\" : : : : out);\n\treturn 0;\nout:\n\treturn 1;\n}".to_owned(),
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
                applicable_profiles: vec![C11_NATIVE_V5_PROFILE.to_owned()],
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

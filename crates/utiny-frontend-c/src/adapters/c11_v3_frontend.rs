use super::*;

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
            utiny_frontend_cpreproc::CStandardMode::C11,
            b"utiny.c11.v3.unit.key.v1\0",
        )
    }

    fn compile_unit(&self, ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
        compile_c_unit(
            ctx,
            utiny_frontend_cpreproc::CStandardMode::C11,
            C11_V3_PROFILE,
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
        extract_c_dependencies_with_mode(ws, utiny_frontend_cpreproc::CStandardMode::C23)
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
            utiny_frontend_cpreproc::CStandardMode::C23,
            b"utiny.c23.v4.unit.key.v1\0",
        )
    }

    fn compile_unit(&self, ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
        compile_c_unit(
            ctx,
            utiny_frontend_cpreproc::CStandardMode::C23,
            C23_V4_PROFILE,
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

pub(super) fn c11_explain_rules(profile: &str) -> Vec<ExplainRule> {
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

use super::*;

mod dependencies;
mod rules;
mod suggestions;
mod unit_key;

impl LanguageFrontend for MiniLangFrontend {
    fn descriptor(&self) -> ProfileDescriptor {
        ProfileDescriptor {
            profile: MINILANG_PROFILE.to_owned(),
            language_family: "minilang".to_owned(),
            target: TARGET_VM64_V2.to_owned(),
            ir_version: IrVersion::V2,
            supports_workspace_manifest: true,
            allow_inserted_lex_spans: false,
            header_extensions: Vec::new(),
            source_extensions: vec![".mlang".to_owned()],
            entry_policy: EntrySignaturePolicy::I32Return,
            supports_stdlib: false,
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
        dependencies::extract_dependencies(ws)
    }

    fn unit_granularity(&self) -> UnitGranularity {
        UnitGranularity::PerModule
    }

    fn prepare_unit_key(
        &self,
        ws: &WorkspaceSnapshot,
        module: &ModuleSnapshot,
        dep_interfaces: &BTreeMap<String, String>,
    ) -> Result<UnitCacheInput, DiagnosticBag> {
        unit_key::prepare_unit_key(ws, module, dep_interfaces)
    }

    fn compile_unit(&self, ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
        check_lower::compile_module(ctx)
    }

    fn entry_symbol(&self) -> &'static str {
        "main"
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        rules::explain_rules()
    }

    fn build_suggestion(
        &self,
        diagnostic: &Diagnostic,
        snapshot: &Snapshot,
    ) -> Option<DiagnosticSuggestion> {
        suggestions::build_suggestion(diagnostic, snapshot)
    }
}

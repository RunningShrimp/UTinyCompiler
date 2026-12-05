//! Reference third language `minilang/0.1` implementing `LanguageFrontend` SPI
//! with zero modifications to `utiny-core`, `utiny-ir`, `utiny-driver`, or `utiny-cli`
//! (`SPEC-SPI-001`, `ADR-014`).

use std::collections::{BTreeMap, BTreeSet};

use utiny_core::diagnostic::{
    Applicability, Diagnostic, DiagnosticSuggestion, SourceSpan, SuggestionBuilder,
};
use utiny_core::diagnostic_bag::DiagnosticBag;
use utiny_core::diagnostic_explain::{ExplainExample, ExplainRule};
use utiny_core::project::{EntrySignaturePolicy, IrVersion, ProfileDescriptor, TARGET_VM64_V2};
use utiny_core::source::{Snapshot, digest_bytes};
use utiny_core::workspace::{ModuleSnapshot, WorkspaceSnapshot};

use utiny_frontend_spi::spi::{
    CompilationMode, FrontendDependencyGraph, FrontendGraphEdge, FrontendUnitOutput,
    LanguageFrontend, UnitCacheInput, UnitCompileContext, UnitGranularity,
};

mod ast;
mod check_lower;
mod lexer;
mod parser;

pub const MINILANG_PROFILE: &str = "minilang/0.1";

pub struct MiniLangFrontend;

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
        let mod_nodes: BTreeSet<&str> = ws.modules.iter().map(|m| m.module_id.as_str()).collect();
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

        let mut edge_set: BTreeSet<FrontendGraphEdge> = BTreeSet::new();
        let mut module_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();

        for m in &ws.modules {
            let mut deps = Vec::new();
            for fpath in &m.files {
                if let Some(&src) = file_map.get(fpath.as_str()) {
                    for (imported, span) in lexer::scan_imports(fpath, src) {
                        if mod_nodes.contains(imported.as_str()) {
                            deps.push(imported.clone());
                            edge_set.insert(FrontendGraphEdge {
                                from: m.module_id.clone(),
                                to: imported,
                                kind: "imports",
                                source: Some(SourceSpan {
                                    file: fpath.clone(),
                                    start: span.start,
                                    end: span.end,
                                }),
                            });
                        }
                    }
                }
            }
            deps.sort();
            deps.dedup();
            module_deps.insert(m.module_id.clone(), deps);
        }

        Ok(FrontendDependencyGraph {
            extra_nodes: Vec::new(),
            extra_edges: edge_set.into_iter().collect(),
            module_deps,
        })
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
        let mut key_buf = Vec::new();
        key_buf.extend_from_slice(b"utiny.minilang.v01.unit.key.v1\0");
        key_buf.extend_from_slice(module.module_id.as_bytes());
        key_buf.push(0);

        let mut sorted_files = module.files.clone();
        sorted_files.sort();

        let mut file_digests = Vec::with_capacity(sorted_files.len());
        let mut bag = DiagnosticBag::default();
        for fpath in &sorted_files {
            let Some(cf) = ws.snapshot.files.iter().find(|f| f.logical_path == *fpath) else {
                bag.push_boxed(Diagnostic::project_config(
                    "E-PROJECT-MISSING-FILE",
                    format!("module file missing from workspace snapshot: {fpath}"),
                    "ensure all module files are captured in workspace snapshot",
                ));
                continue;
            };
            if std::str::from_utf8(&cf.bytes).is_err() {
                bag.push_boxed(Diagnostic::project_config(
                    "E-INPUT-UTF8",
                    format!("source file is not valid UTF-8: {fpath}"),
                    "save source files as UTF-8",
                ));
                continue;
            }
            key_buf.extend_from_slice(b"file:");
            key_buf.extend_from_slice(fpath.as_bytes());
            key_buf.push(b'=');
            key_buf.extend_from_slice(cf.digest.as_bytes());
            key_buf.push(b'\n');
            file_digests.push(cf.digest.clone());
        }
        if bag.has_errors() {
            return Err(bag);
        }

        let source_digest = if file_digests.len() == 1 {
            file_digests.remove(0)
        } else {
            digest_bytes(&key_buf)
        };

        // Include sorted direct dependency InterfaceDigests so private upstream body changes
        // preserve identical downstream cache keys (Early Cutoff).
        for (dep_id, dep_iface) in dep_interfaces {
            key_buf.extend_from_slice(b"dep:");
            key_buf.extend_from_slice(dep_id.as_bytes());
            key_buf.push(b'=');
            key_buf.extend_from_slice(dep_iface.as_bytes());
            key_buf.push(b'\n');
        }

        Ok(UnitCacheInput {
            source_digest,
            cache_key_material: key_buf,
        })
    }

    fn compile_unit(&self, ctx: &UnitCompileContext<'_>) -> FrontendUnitOutput {
        check_lower::compile_module(ctx)
    }

    fn entry_symbol(&self) -> &'static str {
        "main"
    }

    fn explain_rules(&self) -> Vec<ExplainRule> {
        let profile = vec![MINILANG_PROFILE.to_owned()];
        vec![
            ExplainRule {
                explain_id: "E-MINILANG-SYNTAX".to_owned(),
                code: "E-MINILANG-SYNTAX".to_owned(),
                category: "user_source".to_owned(),
                stage: "parse".to_owned(),
                summary: "MiniLang syntax or lexical error".to_owned(),
                rule: "source files must conform to the minilang/0.1 grammar and terminate statements with `;`".to_owned(),
                applicable_profiles: profile.clone(),
                examples: vec![ExplainExample {
                    bad: "fn main() -> i32 { let x: i32 = 1 return x; }".to_owned(),
                    good: "fn main() -> i32 { let x: i32 = 1; return x; }".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-MINILANG-BIND".to_owned(),
                code: "E-MINILANG-BIND".to_owned(),
                category: "user_source".to_owned(),
                stage: "bind".to_owned(),
                summary: "Undefined or duplicate MiniLang symbol".to_owned(),
                rule: "variables, functions, parameters, and structs must be uniquely declared before use".to_owned(),
                applicable_profiles: profile.clone(),
                examples: vec![ExplainExample {
                    bad: "fn main() -> i32 { return missing; }".to_owned(),
                    good: "fn main() -> i32 { let x: i32 = 0; return x; }".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-MINILANG-TYPE-ASSIGN".to_owned(),
                code: "E-MINILANG-TYPE-ASSIGN".to_owned(),
                category: "user_source".to_owned(),
                stage: "type_check".to_owned(),
                summary: "MiniLang assignment or binding type mismatch".to_owned(),
                rule: "minilang/0.1 requires exact type equality on `let` initialization and assignment; numeric conversions must be written explicitly (`i32(x)`, `i64(x)`, `f64(x)`)".to_owned(),
                applicable_profiles: profile.clone(),
                examples: vec![ExplainExample {
                    bad: "let a: i32 = 1; let x: f64 = a;".to_owned(),
                    good: "let a: i32 = 1; let x: f64 = f64(a);".to_owned(),
                    note: Some("use explicit conversion i32(x), i64(x), or f64(x)".to_owned()),
                }],
            },
            ExplainRule {
                explain_id: "E-MINILANG-TYPE-ARG".to_owned(),
                code: "E-MINILANG-TYPE-ARG".to_owned(),
                category: "user_source".to_owned(),
                stage: "type_check".to_owned(),
                summary: "MiniLang function call argument count or type mismatch".to_owned(),
                rule: "call arguments must match the callee's declared arity and exact parameter types".to_owned(),
                applicable_profiles: profile.clone(),
                examples: vec![ExplainExample {
                    bad: "take(true)".to_owned(),
                    good: "take(1)".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-MINILANG-TYPE-OP".to_owned(),
                code: "E-MINILANG-TYPE-OP".to_owned(),
                category: "user_source".to_owned(),
                stage: "type_check".to_owned(),
                summary: "Invalid operand or condition type for MiniLang operator".to_owned(),
                rule: "arithmetic, comparison, logical, conversion, and branch/loop condition expressions require operands of compatible types".to_owned(),
                applicable_profiles: profile.clone(),
                examples: vec![ExplainExample {
                    bad: "if 1 { return 0; }".to_owned(),
                    good: "if true { return 0; }".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-MINILANG-TYPE-RETURN".to_owned(),
                code: "E-MINILANG-TYPE-RETURN".to_owned(),
                category: "user_source".to_owned(),
                stage: "type_check".to_owned(),
                summary: "MiniLang return expression type mismatches function signature".to_owned(),
                rule: "every `return expr;` statement must produce a value matching the enclosing function's declared return type".to_owned(),
                applicable_profiles: profile.clone(),
                examples: vec![ExplainExample {
                    bad: "fn f() -> i32 { return true; }".to_owned(),
                    good: "fn f() -> i32 { return 1; }".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-MINILANG-TYPE-FIELD".to_owned(),
                code: "E-MINILANG-TYPE-FIELD".to_owned(),
                category: "user_source".to_owned(),
                stage: "type_check".to_owned(),
                summary: "Invalid MiniLang struct field, literal, or recursive struct layout".to_owned(),
                rule: "struct fields must be non-recursive, uniquely named, completely initialized in struct literals, and accessed only on struct values".to_owned(),
                applicable_profiles: profile.clone(),
                examples: vec![ExplainExample {
                    bad: "struct P { x: i32 } fn f() -> i32 { let p: P = P { x: 1 }; return p.y; }".to_owned(),
                    good: "struct P { x: i32 } fn f() -> i32 { let p: P = P { x: 1 }; return p.x; }".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-MINILANG-IMPORT".to_owned(),
                code: "E-MINILANG-IMPORT".to_owned(),
                category: "user_source".to_owned(),
                stage: "import".to_owned(),
                summary: "Unknown or unimported MiniLang module".to_owned(),
                rule: "cross-module references `mod::sym` require an `import mod;` declaration referring to a module declared in the workspace".to_owned(),
                applicable_profiles: profile.clone(),
                examples: vec![ExplainExample {
                    bad: "fn main() -> i32 { return missing::f(); }".to_owned(),
                    good: "import util; fn main() -> i32 { return util::f(); }".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-MINILANG-UNEXPORTED".to_owned(),
                code: "E-MINILANG-UNEXPORTED".to_owned(),
                category: "user_source".to_owned(),
                stage: "type_check".to_owned(),
                summary: "Reference to private non-`pub` MiniLang item in another module".to_owned(),
                rule: "only items declared with `pub fn` or `pub struct` are visible across MiniLang module boundaries".to_owned(),
                applicable_profiles: profile.clone(),
                examples: vec![ExplainExample {
                    bad: "fn helper() -> i32 { return 1; } // called as util::helper()".to_owned(),
                    good: "pub fn helper() -> i32 { return 1; }".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-MINILANG-RETURN".to_owned(),
                code: "E-MINILANG-RETURN".to_owned(),
                category: "user_source".to_owned(),
                stage: "type_check".to_owned(),
                summary: "MiniLang function does not return on all control-flow paths".to_owned(),
                rule: "every control-flow path through a MiniLang function body must terminate with a `return` statement".to_owned(),
                applicable_profiles: profile.clone(),
                examples: vec![ExplainExample {
                    bad: "fn f(c: bool) -> i32 { if c { return 1; } }".to_owned(),
                    good: "fn f(c: bool) -> i32 { if c { return 1; } return 0; }".to_owned(),
                    note: None,
                }],
            },
            ExplainRule {
                explain_id: "E-MINILANG-ENTRY".to_owned(),
                code: "E-MINILANG-ENTRY".to_owned(),
                category: "user_source".to_owned(),
                stage: "bind".to_owned(),
                summary: "Invalid MiniLang `main` entry point signature".to_owned(),
                rule: "executable minilang/0.1 programs require `fn main() -> i32` (or `pub fn main() -> i32`) with no parameters".to_owned(),
                applicable_profiles: profile,
                examples: vec![ExplainExample {
                    bad: "pub fn main(x: i32) -> f64 { return f64(x); }".to_owned(),
                    good: "pub fn main() -> i32 { return 0; }".to_owned(),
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
        let span = diagnostic.primary.as_ref()?;

        if diagnostic.constraint_id.as_deref() == Some("minilang.syntax.semicolon") {
            return SuggestionBuilder::single_edit(
                snapshot,
                &span.file,
                span.start,
                span.start,
                ";",
                Applicability::MachineApplicable,
                "insert missing `;`",
            );
        }

        if diagnostic.code == "E-MINILANG-TYPE-ASSIGN" {
            let expected = diagnostic.expected.as_deref().and_then(|v| v.as_str())?;
            let actual = diagnostic.actual.as_deref().and_then(|v| v.as_str())?;
            if expected == actual || !is_minilang_numeric(expected) || !is_minilang_numeric(actual)
            {
                return None;
            }
            let expr_bytes = snapshot
                .files
                .iter()
                .find(|f| f.logical_path == span.file)
                .and_then(|f| f.bytes.get(span.start..span.end))?;
            let expr_text = std::str::from_utf8(expr_bytes).ok()?;
            if expr_text.trim().is_empty() || expr_text.contains('\n') {
                return None;
            }
            let replacement = format!("{expected}({expr_text})");
            return SuggestionBuilder::single_edit(
                snapshot,
                &span.file,
                span.start,
                span.end,
                replacement.clone(),
                Applicability::MachineApplicable,
                format!("convert explicitly: `{replacement}`"),
            );
        }

        None
    }
}

fn is_minilang_numeric(name: &str) -> bool {
    matches!(name, "i32" | "i64" | "f64")
}

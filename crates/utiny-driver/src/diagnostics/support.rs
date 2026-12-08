use super::*;

pub(super) const ALL_PROFILES: &[&str] = &["*"];
pub(super) const C0_PROFILES: &[&str] = &["c0-safe/0.1"];
pub(super) const GO0_PROFILES: &[&str] = &["go0/0.1"];
pub(super) const C11_PROFILES: &[&str] = &["c11/0.2", "c11/0.3", "c23/0.4"];
pub(super) const C11_V3_PROFILES: &[&str] = &["c11/0.3", "c11/0.2", "c23/0.4"];
pub(super) const C23_PROFILES: &[&str] = &["c23/0.4"];
pub(super) const GO1_PROFILES: &[&str] = &["go1/0.2", "go1/0.3", "go1.27/0.4"];
pub(super) const GO1_V3_PROFILES: &[&str] = &["go1/0.3", "go1/0.2", "go1.27/0.4"];
pub(super) const GO127_PROFILES: &[&str] = &["go1.27/0.4"];
pub(super) const V2_ALL_PROFILES: &[&str] = &[
    "c11/0.2",
    "c11/0.3",
    "c23/0.4",
    "go1/0.2",
    "go1/0.3",
    "go1.27/0.4",
];
pub(super) const GO1_C11_ARG_PROFILES: &[&str] = &[
    "go1/0.2",
    "c11/0.2",
    "go1/0.3",
    "c11/0.3",
    "c23/0.4",
    "go1.27/0.4",
];

#[allow(dead_code)]
pub(super) struct RuleMeta<'a> {
    pub(super) category: &'a str,
    pub(super) stage: &'a str,
    pub(super) profiles: &'a [&'a str],
    pub(super) action_kind: &'a str,
    pub(super) action_target: &'a str,
}

fn default_example_for_code(code: &str, stage: &str, summary: &str, rule: &str) -> ExplainExample {
    match code {
        c if c.starts_with("E-ARTIFACT-") => ExplainExample {
            bad: format!("utiny run --artifact corrupted.utir   // triggers {c}"),
            good: "utiny build --manifest project.json --out app.utir && utiny run --artifact app.utir".to_owned(),
            note: Some(rule.to_owned()),
        },
        c if c.starts_with("E-PROJECT-") || c.starts_with("E-MANIFEST-") || c.starts_with("E-INPUT-") => {
            ExplainExample {
                bad: format!("// invalid project.json / workspace input triggering {c}"),
                good: "{\"language_profile\":\"c11/0.3\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"]}".to_owned(),
                note: Some(rule.to_owned()),
            }
        }
        c if c.starts_with("E-IR-") || c.starts_with("E-MOD-") => ExplainExample {
            bad: format!("// malformed IR or module payload failing verifier ({c})"),
            good: "// emit verified IR via `utiny build` before passing to `utiny run`".to_owned(),
            note: Some(rule.to_owned()),
        },
        c if c.starts_with("E-VM-") => ExplainExample {
            bad: format!("// runtime operation violating deterministic VM safety ({c}: {summary})"),
            good: "// guard operands/bounds/budgets before executing the operation".to_owned(),
            note: Some(rule.to_owned()),
        },
        c if c.starts_with("E-LINK-") => ExplainExample {
            bad: format!("// mismatched, duplicate, or missing symbol across linked modules ({c})"),
            good: "// align declarations and definitions across translation units before linking".to_owned(),
            note: Some(rule.to_owned()),
        },
        c if c.starts_with("E-PP-") => ExplainExample {
            bad: format!("#include \"missing.h\"   // preprocessor error ({c})"),
            good: "#include \"valid.h\"     // valid directive within configured include_dirs".to_owned(),
            note: Some(rule.to_owned()),
        },
        c if c.starts_with("E-IMPORT-") || c == "E-DEP-CYCLE" => ExplainExample {
            bad: format!("import \"invalid/or/cyclic/pkg\"   // {c}"),
            good: "import \"example.com/app/util\"   // acyclic local or virtual stdlib package".to_owned(),
            note: Some(rule.to_owned()),
        },
        c if c.starts_with("E-GO0-") || c.starts_with("E-GO1-") => ExplainExample {
            bad: format!("// Go source violating {stage} rule ({c}: {summary})"),
            good: "package main\nfunc main() {} // conforms to Go language profile rules".to_owned(),
            note: Some(rule.to_owned()),
        },
        c if c.starts_with("E-C0-") || c.starts_with("E-C11-") || c.starts_with("E-C23-") || c.starts_with("W-C23-") => {
            ExplainExample {
                bad: format!("// C source violating {stage} rule ({c}: {summary})"),
                good: "int main(void) { return 0; } // conforms to C language profile rules".to_owned(),
                note: Some(rule.to_owned()),
            }
        }
        c if c.starts_with("E-ABI-") || c.starts_with("W-ABI-") => ExplainExample {
            bad: format!(
                "// C source, manifest, or artifact violating the utiny.abi.v1 {stage} rule ({c}: {summary})"
            ),
            good: "// conform to utiny.abi.v1: share one ABI identity, match signatures and layouts on both sides, and export only C-grammar symbols".to_owned(),
            note: Some(rule.to_owned()),
        },
        c => ExplainExample {
            bad: format!("// source or invocation triggering {c}: {summary}"),
            good: format!("// satisfy rule: {rule}"),
            note: None,
        },
    }
}

fn register_rule(
    registry: &mut ExplainRegistry,
    code: &str,
    summary: &str,
    rule: &str,
    meta: &RuleMeta<'_>,
) {
    registry.register(ExplainRule {
        explain_id: code.to_owned(),
        code: code.to_owned(),
        category: meta.category.to_owned(),
        stage: meta.stage.to_owned(),
        summary: summary.to_owned(),
        rule: rule.to_owned(),
        applicable_profiles: meta.profiles.iter().map(|p| (*p).to_owned()).collect(),
        examples: vec![default_example_for_code(code, meta.stage, summary, rule)],
    });
}

/// Registers a uniform family of `(code, summary, rule)` entries sharing category/stage/profiles/action.
pub(super) fn register_uniform_family(
    registry: &mut ExplainRegistry,
    meta: RuleMeta<'_>,
    entries: &[(&str, &str, &str)],
) {
    for &(code, summary, rule) in entries {
        register_rule(registry, code, summary, rule, &meta);
    }
}

/// Registers a language family of `(code, stage, summary, rule, action_target)` entries.
pub(super) fn register_lang_family(
    registry: &mut ExplainRegistry,
    profiles: &[&str],
    entries: &[(&str, &str, &str, &str, &str)],
) {
    for &(code, stage, summary, rule, target) in entries {
        let meta = RuleMeta {
            category: "user_source",
            stage,
            profiles,
            action_kind: "inspect",
            action_target: target,
        };
        register_rule(registry, code, summary, rule, &meta);
    }
}

/// Registers general entries of `(code, category, stage, summary, rule, profiles, action_kind, action_target)`.
pub(super) type GeneralRuleRow = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static str,
    &'static str,
);

pub(super) fn register_general(registry: &mut ExplainRegistry, entries: &[GeneralRuleRow]) {
    for &(code, category, stage, summary, rule, profiles, action_kind, action_target) in entries {
        let meta = RuleMeta {
            category,
            stage,
            profiles,
            action_kind,
            action_target,
        };
        register_rule(registry, code, summary, rule, &meta);
    }
}

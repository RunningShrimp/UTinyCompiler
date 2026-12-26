use super::*;

// 12. Cross-profile constraint IDs
pub(super) fn add_constraint_rules(reg: &mut ExplainRegistry) {
    let constraint_rules: &[(&str, &str, &str, &str, &str, &str)] = &[
        (
            "type.call",
            "E-GO1-TYPE",
            "user_source",
            "type_check",
            "call arity and argument types must match callee",
            "every call argument must match the corresponding parameter type declared by the callee",
        ),
        (
            "decl.function",
            "E-C11-DECLARATION",
            "user_source",
            "bind",
            "called function must have a visible declaration",
            "a function must be declared or prototyped in scope before it is called",
        ),
        (
            "decl.parameter",
            "E-C11-CALL-TYPE",
            "user_source",
            "type_check",
            "call arguments must match parameter list",
            "argument count and types must match the declared function parameters",
        ),
        (
            "return.paths",
            "E-C11-RETURN",
            "user_source",
            "type_check",
            "all control-flow paths must return a value",
            "every reachable control-flow path in a value-returning function must end with a return statement",
        ),
        (
            "operator.conditions",
            "E-TYPE-OPERATOR",
            "user_source",
            "type_check",
            "branch and loop conditions must satisfy boolean rules",
            "conditional expressions in `if` and `for` statements must have valid condition type for the language profile",
        ),
        (
            "project.file_scope",
            "E-GO1-PACKAGE",
            "user_source",
            "bind",
            "files in a compilation unit must share package scope",
            "all files in a Go package unit must declare the same package name",
        ),
        (
            "entry.executable",
            "E-C11-ENTRY",
            "user_source",
            "bind",
            "executable builds require a valid main entry point",
            "building an executable artifact requires a valid `main` entry function matching the profile entry policy",
        ),
        (
            "stdlib.host_excluded",
            "E-IMPORT-EXTERNAL-UNSUPPORTED",
            "unsupported_feature",
            "import",
            "host-dependent stdlib packages are excluded",
            "host OS, filesystem, and network packages are excluded from deterministic virtual stdlib execution",
        ),
    ];
    for &(id, code, category, stage, summary, rule) in constraint_rules {
        reg.register(ExplainRule {
            explain_id: id.to_owned(),
            code: code.to_owned(),
            category: category.to_owned(),
            stage: stage.to_owned(),
            summary: summary.to_owned(),
            rule: rule.to_owned(),
            applicable_profiles: vec!["*".to_owned()],
            examples: Vec::new(),
        });
    }
}

use super::*;

pub(super) fn const_overflow(
    file: &str,
    span: Range<usize>,
    target: &GoType,
    env: &GoTypeEnv,
) -> Box<Diagnostic> {
    let name = env.display_name(target);
    let mut diag = go1_error(
        file,
        span,
        "E-CHECK-CONST-OVERFLOW",
        "type_check",
        format!("constant cannot be represented as {name}"),
    );
    diag.expected = Some(Box::new(name.into()));
    diag.constraint_id = Some("go1/0.2.const.representable".to_owned());
    diag
}

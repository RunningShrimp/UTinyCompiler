use super::*;

/// ABI-CC-07: IR v2 cannot express a variadic signature, so a C definition
/// with "..." must never be lowered as a fixed-arity function.
pub(super) fn reject_variadic_definitions(definitions: &[FunctionDecl], bag: &mut DiagnosticBag) {
    for def in definitions {
        if !def.signature.is_variadic {
            continue;
        }
        let mut err = c11_error(
            &def.file,
            def.span.clone(),
            "E-ABI-VARARGS-UNSUPPORTED",
            "link",
            format!(
                "variadic function '{}' cannot be lowered: IR v2 cannot express varargs \
                 (ABI-CC-07); declare a fixed-arity signature and forward individual arguments",
                def.signature.name
            ),
        );
        err.anchor = Some(format!("fn:{}/varargs", def.signature.name));
        err.help
            .push("only fixed-arity functions cross utiny.abi.v1".to_owned());
        bag.push_boxed(err);
    }
}

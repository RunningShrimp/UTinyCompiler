use super::*;

/// ABI-CC-07: IR v2 cannot express a variadic signature, so a C definition
/// with "..." that consumes the variable tail (va_start) must never be
/// lowered. Kernel fallback stubs (`static inline void f(...) { }`) never
/// touch the tail and lower soundly as fixed-arity functions.
pub(super) fn reject_variadic_definitions(definitions: &[FunctionDecl], bag: &mut DiagnosticBag) {
    for def in definitions {
        if !def.signature.is_variadic {
            continue;
        }
        let consumes_varargs = def.body.as_deref().is_some_and(|body| {
            body.iter().any(|t| {
                matches!(
                    &t.kind,
                    TokenKind::Ident(name) if matches!(name.as_str(), "va_start" | "va_arg" | "va_copy")
                )
            })
        });
        if !consumes_varargs {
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

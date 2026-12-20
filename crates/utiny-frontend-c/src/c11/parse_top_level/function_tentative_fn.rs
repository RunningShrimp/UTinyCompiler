//! r14 card 8: `extern typeof(func) name;` declares a function (C11
//! 6.7.6.3): the variable-declaration parser still records the signature for
//! `visible`, but the declaration must also surface as a body-less
//! FunctionDecl so `all_signatures`/extern imports/thunks include it (kernel
//! `DECLARE_STATIC_CALL` emits `extern typeof(*apic->__cb) __SCT__...;`).
use super::*;

impl DeclParser {
    pub(super) fn build_tentative_function(
        &self,
        name: &str,
        ty: &C11Type,
        span: Range<usize>,
        is_static: bool,
        unit_log: usize,
        visible_upto: usize,
    ) -> Option<FunctionDecl> {
        let C11Type::FuncPtr {
            params,
            return_type: ret,
            is_variadic,
        } = ty
        else {
            return None;
        };
        Some(FunctionDecl {
            signature: Signature {
                name: name.to_owned(),
                params: params.clone(),
                return_type: (**ret).clone(),
                is_variadic: *is_variadic,
            },
            params: params
                .iter()
                .map(|param_ty| Parameter {
                    name: String::new(),
                    ty: param_ty.clone(),
                    quals: Qualifiers::default(),
                    span: span.clone(),
                    maybe_unused: false,
                })
                .collect(),
            body: None,
            body_span: None,
            span,
            file: self.file.clone(),
            unit_log,
            visible_upto,
            is_static,
            attrs: C23Attrs::default(),
        })
    }
}

use super::*;
use crate::ast::VarInit;

/// Namespace-scope global initializers: check each stored `raw_init` after
/// all bodies are checked (so callee and global references resolve), then
/// store the CheckedExpr for the lower lane's per-entry materialization
/// (N-37 layer 2). Single-element Direct/Brace forms keep the first element
/// as the stored initializer.
pub(crate) fn check_global_inits(sema: &mut Sema) {
    let jobs: Vec<(String, VarInit, Span)> = sema
        .global_vars
        .iter()
        .filter_map(|(n, gv)| {
            gv.raw_init
                .clone()
                .map(|ri| (n.clone(), ri, gv.span.clone()))
        })
        .collect();
    for (name, init, span) in jobs {
        let mut ck = Ck {
            s: sema,
            scopes: vec![BTreeMap::new()],
            aliases: vec![BTreeMap::new()],
            ret_ty: CppType::Void,
            ret_span: span.clone(),
            fn_label: format!("global-init:{name}"),
            this_class: None,
            this_const: false,
            terminated: false,
            unreachable_warned: false,
            loop_depth: 0,
            switch_stack: Vec::new(),
            lambdas: Vec::new(),
            tsubst: BTreeMap::new(),
            tsubst_types: BTreeMap::new(),
            generic_lambda_vars: BTreeMap::new(),
        };
        let checked = match &init {
            VarInit::Assign(e) => ck.expr(e),
            VarInit::Direct(es) | VarInit::Brace(es) => {
                let mut out = None;
                for e in es {
                    let c = ck.expr(e);
                    if out.is_none() {
                        out = Some(c);
                    }
                }
                match out {
                    Some(c) => c,
                    None => continue,
                }
            }
        };
        if let Some(gv) = ck.s.global_vars.get_mut(&name) {
            gv.init_expr = Some(checked);
        }
    }
}

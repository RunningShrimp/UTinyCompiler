use super::*;

pub(super) fn check_function(
    sema: &mut Sema,
    mangled: &str,
    decl: &FuncDecl,
    method: Option<(&str, usize)>,
    tsubst: BTreeMap<String, TemplateArgVal>,
    friend_of: Option<&str>,
) {
    let prev_tsubst = std::mem::replace(&mut sema.current_tsubst, tsubst.clone());
    let (ret_ty, is_ctor, is_dtor, owner, display, is_public) = match method {
        Some((cname, midx)) => {
            let mi = sema
                .classes
                .get(cname)
                .and_then(|c| c.methods.get(midx))
                .cloned();
            match mi {
                Some(mi) => {
                    // C++ vague-linkage rules: in-class definitions, defaulted or
                    // implicit special members, `inline`, and template
                    // instantiations may be emitted in multiple TUs — export
                    // them as module-private so the linker sees no duplicates.
                    let vague_linkage = mi.is_inline
                        || mi.is_defaulted
                        || decl.qualifier_path.is_empty()
                        || !tsubst.is_empty();
                    (
                        mi.ret_type,
                        mi.is_ctor,
                        mi.is_dtor,
                        Some(cname.to_owned()),
                        mi.display_sig,
                        matches!(mi.access, super::super::ast::Access::Public) && !vague_linkage,
                    )
                }
                None => {
                    sema.current_tsubst = prev_tsubst;
                    return;
                }
            }
        }
        None => {
            let ret = decl
                .return_type
                .as_ref()
                .map(|t| sema.resolve_type(t))
                .unwrap_or(CppType::Void);
            (ret, false, false, None, String::new(), true)
        }
    };
    let owner = owner.or_else(|| friend_of.map(|s| s.to_owned()));
    let prev_class = std::mem::replace(&mut sema.current_class, owner.clone());
    // Declared types of non-type template params (function template, or the
    // primary class template when checking a method of an instantiation).
    let mut tsubst_types: BTreeMap<String, CppType> = BTreeMap::new();
    for tp in &decl.template_params {
        if let super::super::ast::TemplateParam::NonType { ty, name, .. } = tp {
            let t = sema.resolve_type(ty);
            tsubst_types.insert(name.clone(), t);
        }
    }
    if let Some(cname) = &owner {
        let base = cname.split('<').next().unwrap_or(cname).trim().to_owned();
        if let Some(defs) = sema.class_templates.get(&base).cloned() {
            if let Some(primary) = defs
                .iter()
                .find(|d| d.decl.partial_spec_args.is_none())
                .or_else(|| defs.first())
            {
                for tp in &primary.decl.template_params {
                    if let super::super::ast::TemplateParam::NonType { ty, name, .. } = tp {
                        let t = sema.resolve_type(ty);
                        tsubst_types.insert(name.clone(), t);
                    }
                }
            }
        }
    }
    let mut ck = Ck {
        s: sema,
        scopes: vec![BTreeMap::new()],
        aliases: vec![BTreeMap::new()],
        ret_ty: ret_ty.clone(),
        ret_span: decl.name_span.clone(),
        fn_label: if display.is_empty() {
            mangled.to_owned()
        } else {
            display
        },
        this_class: owner.clone(),
        this_const: decl.is_const,
        terminated: false,
        unreachable_warned: false,
        loop_depth: 0,
        switch_stack: Vec::new(),
        lambdas: Vec::new(),
        tsubst,
        tsubst_types,
        generic_lambda_vars: BTreeMap::new(),
    };
    let mut params: Vec<CheckedParam> = Vec::new();
    if let Some(cname) = &owner {
        let this_ty = CppType::Pointer {
            pointee: Box::new(CppType::Class(cname.clone())),
            is_const: decl.is_const,
        };
        params.push(CheckedParam {
            name: "this".to_owned(),
            ty: this_ty.clone(),
            is_const: false,
            is_this: true,
            span: decl.span.clone(),
        });
        ck.declare(
            "this",
            VInfo {
                ty: this_ty,
                is_const: true,
                span: decl.span.clone(),
                ever_read: true,
                init: true,
                moved: false,
                maybe_unused: true,
                has_dtor: false,
                known_null: false,
                is_param: true,
            },
        );
    }
    for p in &decl.params {
        let mut ty = ck.s.resolve_type(&p.ty);
        ty = substitute_tparam(&ty, &ck.tsubst);
        let name = p.name.clone().unwrap_or_default();
        // param dtor tracking is not wired yet; the old `… && false` guard
        // (flagged as a logic bug by clippy 1.85) kept this permanently false.
        let has_dtor = false;
        if !name.is_empty()
            && !ck.declare(
                &name,
                VInfo {
                    ty: ty.clone(),
                    is_const: p.ty.is_const,
                    span: p.span.clone(),
                    ever_read: false,
                    init: true,
                    moved: false,
                    maybe_unused: p.is_maybe_unused,
                    has_dtor,
                    known_null: false,
                    is_param: true,
                },
            )
        {
            ck.err(
                "E-CPP-REDEF",
                &p.span,
                format!("duplicate parameter name '{name}'"),
                "rename one of the parameters",
            );
        }
        params.push(CheckedParam {
            name,
            ty,
            is_const: p.ty.is_const,
            is_this: false,
            span: p.span.clone(),
        });
    }
    // N-33 [dcl.fct.default]: publish checked parameter defaults.
    ck.fill_param_defaults(decl, method);
    let mut body = Vec::new();
    let mut base_inits = Vec::new();
    let mut field_inits = Vec::new();
    let mut dtor_fields = Vec::new();
    let mut dtor_bases = Vec::new();
    if let FuncBody::Block(stmts) = &decl.body {
        if is_ctor {
            let cname = owner.clone().unwrap_or_default();
            let (bi, fi) = ck.ctor_inits(&cname, decl);
            base_inits = bi;
            field_inits = fi;
        }
        if is_dtor {
            let cname = owner.clone().unwrap_or_default();
            let (df, db) = ck.dtor_chains(&cname);
            dtor_fields = df;
            dtor_bases = db;
        }
        for stmt in stmts {
            let st = ck.stmt(stmt);
            if matches!(stmt, Stmt::StructuredBinding { .. }) {
                if let CheckedStmt::Block(inner, _) = st {
                    body.extend(inner);
                    continue;
                }
            }
            // Multi-declarator declarations (`int a = 1, b = 2;`) declare all variables
            // in the function scope: flatten the declaration-group block so the
            // declarators are not popped out of scope by the block's RAII scoping.
            if matches!(stmt, Stmt::VarDecl(..)) {
                if let CheckedStmt::Block(inner, _) = st {
                    body.extend(inner);
                    continue;
                }
            }
            body.push(st);
        }
        if !is_ctor && !is_dtor && ck.ret_ty != CppType::Void && !ck.terminated {
            let simple = ck.fn_label.clone();
            let is_main = simple == "main" || simple == "int main()";
            if !is_main {
                ck.err_rel(
                    "E-CPP-MISSING-RETURN",
                    &decl.span,
                    format!(
                        "non-void function '{}' may reach the end without returning a value",
                        ck.fn_label
                    ),
                    "add a `return` statement on every control path",
                    vec![RelatedSpan::new(
                        ck.s.file.to_owned(),
                        ck.ret_span.start,
                        ck.ret_span.end,
                        "return type declared here".to_owned(),
                    )],
                );
            }
        }
        // Unused parameter + local warnings (function scope).
        let scope = ck.scopes.pop().unwrap_or_default();
        let unused_params: Vec<(String, Span)> = scope
            .iter()
            .filter(|(n, v)| {
                v.is_param && !v.ever_read && !v.maybe_unused && !n.starts_with('_') && *n != "this"
            })
            .map(|(n, v)| (n.clone(), v.span.clone()))
            .collect();
        for (name, span) in unused_params {
            ck.warn(
                "W-CPP-UNUSED-PARAM",
                &span,
                format!("unused parameter '{name}'"),
                "omit the parameter name or mark it `[[maybe_unused]]`",
            );
        }
        let unused_locals: Vec<(String, Span)> = scope
            .iter()
            .filter(|(n, v)| {
                !v.is_param
                    && !v.ever_read
                    && !v.maybe_unused
                    && !v.has_dtor
                    && !n.starts_with('_')
                    && !v.ty.is_ref()
            })
            .map(|(n, v)| (n.clone(), v.span.clone()))
            .collect();
        for (name, span) in unused_locals {
            ck.warn(
                "W-CPP-UNUSED-LOCAL",
                &span,
                format!("unused local variable '{name}'"),
                "remove it or mark it `[[maybe_unused]]`",
            );
        }
    }
    if ck.s.checked_func_mangled.insert(mangled.to_owned()) {
        ck.s.checked_funcs.push(CheckedFunc {
            mangled: mangled.to_owned(),
            display_name: ck.fn_label.clone(),
            params,
            ret_type: ck.ret_ty.clone(),
            is_public,
            is_defined: true,
            is_ctor,
            is_dtor,
            owner_class: owner,
            ctor_base_inits: base_inits,
            ctor_field_inits: field_inits,
            dtor_field_dtors: dtor_fields,
            dtor_base_dtors: dtor_bases,
            body,
            span: decl.span.clone(),
        });
    }
    ck.s.checked_lambdas.append(&mut ck.lambdas);
    ck.s.current_class = prev_class;
    ck.s.current_tsubst = prev_tsubst;
}

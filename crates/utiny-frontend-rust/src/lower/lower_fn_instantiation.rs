use super::*;

impl Lowerer {
    pub(super) fn lower_fn_instantiation(
        &mut self,
        fid: FnId,
        args: &[Ty],
        bag: &mut DiagnosticBag,
    ) {
        let name = mangle_fn(&self.prog, fid, args);
        let Some(&idx) = self.cx.fn_index.get(&name) else {
            return;
        };
        if !self.cx.fns[idx].blocks.is_empty() {
            return;
        }
        let fdef = self.prog.fns[fid].clone();
        let subst = super::super::types::make_subst(&fdef.type_params, args);
        let out = if fdef.type_params.is_empty() {
            None
        } else {
            let mut out = BodyOut::default();
            let mut sub = subst.clone();
            if let Some(st) = &fdef.owner_self_ty {
                sub.insert("Self".to_owned(), st.clone());
            }
            let mut silent_bag =
                DiagnosticBag::new(utiny_core::diagnostic::DiagnosticLimits::default());
            let mut ck = FnChecker::new(
                &self.prog,
                &mut out,
                &mut silent_bag,
                fid,
                sub,
                fdef.owner_self_ty.clone(),
                true,
            );
            ck.check_body();
            Some(out)
        };
        let ir = {
            let (prog, cx) = (&self.prog, &mut self.cx);
            let mut fl = FnLower::new(prog, cx, &fdef, &subst, out, bag);
            fl.lower()
        };
        // The entry function must be named exactly `main` for the IR verifier.
        let name = if self.prog.main_fn == Some(fid) && args.is_empty() {
            "main".to_owned()
        } else {
            name
        };
        self.cx.fns[idx] = FunctionIrV2 { name, ..ir };
    }

    pub(super) fn lower_default_method_spec(
        &mut self,
        idx: usize,
        tid: TraitId,
        method: &str,
        self_ty: &Ty,
        bag: &mut DiagnosticBag,
    ) {
        // Locate the default body on the trait or its supertraits.
        let mut owner = tid;
        let msig = loop {
            let tdef = &self.prog.traits[owner];
            if let Some(m) = tdef.methods.iter().find(|m| m.name == method) {
                break m.clone();
            }
            let mut next = None;
            for (sid, _) in &tdef.supertraits {
                let sdef = &self.prog.traits[*sid];
                if sdef.methods.iter().any(|m| m.name == method) {
                    next = Some(*sid);
                    break;
                }
                if sdef.supertraits.iter().any(|(x, _)| {
                    self.prog.traits[*x]
                        .methods
                        .iter()
                        .any(|m| m.name == method)
                }) {
                    next = Some(*sid);
                    break;
                }
            }
            match next {
                Some(s) => owner = s,
                None => return,
            }
        };
        let ast_fn = msig.ast_fn.clone();
        let self_param_ty = if msig.self_by_value {
            self_ty.clone()
        } else {
            Ty::Ref {
                mutable: msig.self_mut,
                lifetime: None,
                inner: Box::new(self_ty.clone()),
            }
        };
        let mut param_names = Vec::new();
        let mut param_muts = Vec::new();
        let mut param_tys = Vec::new();
        let mut param_spans = Vec::new();
        let mut ast_params = Vec::new();
        for p in &ast_fn.params {
            param_names.push(super::super::sema::pattern_name_of(&p.pat));
            param_muts.push(super::super::sema::pattern_is_mut_of(&p.pat));
            param_spans.push(p.span.clone());
            ast_params.push(p.pat.clone());
            if p.is_self {
                param_tys.push(self_param_ty.clone());
            } else {
                param_tys.push(Ty::Infer);
            }
        }
        for (i, t) in msig.param_tys.iter().enumerate() {
            let pos = i + usize::from(msig.has_self);
            if pos < param_tys.len() {
                param_tys[pos] = t.clone();
            }
        }
        let fid = self.prog.fns.len();
        let synth = FnDef {
            id: fid,
            name: format!("__default_{method}"),
            qualified_name: self.cx.fns[idx].name.clone(),
            module: self.prog.traits[owner].module.clone(),
            vis: super::super::ast::Visibility::Private,
            owner_impl: None,
            owner_self_ty: Some(self_ty.clone()),
            owner_trait_id: Some(owner),
            type_params: Vec::new(),
            lifetime_params: Vec::new(),
            trait_bounds: Vec::new(),
            has_self: msig.has_self,
            self_mut: msig.self_mut,
            self_by_value: msig.self_by_value,
            param_names,
            param_muts,
            param_tys,
            param_spans,
            ret_ty: msig.ret_ty.clone(),
            ret_span: None,
            sig_span: msig.span.clone(),
            span: msig.span.clone(),
            body: msig.default_body.clone(),
            ast_params,
            generics: super::super::ast::Generics::empty(),
        };
        self.prog.fns.push(synth);
        let mut subst = BTreeMap::new();
        subst.insert("Self".to_owned(), self_ty.clone());
        let mut out = BodyOut::default();
        {
            let mut silent_bag =
                DiagnosticBag::new(utiny_core::diagnostic::DiagnosticLimits::default());
            let mut ck = FnChecker::new(
                &self.prog,
                &mut out,
                &mut silent_bag,
                fid,
                subst.clone(),
                Some(self_ty.clone()),
                true,
            );
            ck.check_body();
        }
        let fdef = self.prog.fns[fid].clone();
        let ir = {
            let (prog, cx) = (&self.prog, &mut self.cx);
            let mut fl = FnLower::new(prog, cx, &fdef, &subst, Some(out), bag);
            fl.lower()
        };
        let name = self.cx.fns[idx].name.clone();
        self.cx.fns[idx] = FunctionIrV2 { name, ..ir };
    }
}

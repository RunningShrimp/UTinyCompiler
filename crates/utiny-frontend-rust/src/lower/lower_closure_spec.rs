use super::*;

impl Lowerer {
    pub(super) fn lower_closure_spec(
        &mut self,
        idx: usize,
        expr: &Expr,
        closure_ty: &Ty,
        module: &[String],
        bag: &mut DiagnosticBag,
    ) {
        let Some(spec) = self.cx.closure_specs.get(&idx).cloned() else {
            return;
        };
        let ExprKind::Closure {
            is_move,
            params,
            ret_ty,
            body,
        } = &expr.kind
        else {
            return;
        };
        let (clo_params, clo_ret) = match closure_ty {
            Ty::Closure { params, ret, .. } => (params.clone(), (**ret).clone()),
            _ => (Vec::new(), Ty::Unit),
        };
        // Build a synthetic FnDef for the closure body.
        let fid = self.prog.fns.len();
        let mut param_names = vec!["__env".to_owned()];
        let mut param_muts = vec![false];
        let mut param_tys = vec![Ty::Ref {
            mutable: false,
            lifetime: None,
            inner: Box::new(Ty::Infer),
        }];
        let mut param_spans = vec![expr.span.clone()];
        let mut ast_params = vec![Pattern {
            kind: PatternKind::Wildcard,
            span: expr.span.clone(),
        }];
        for (pat, _ann, pspan) in params {
            param_names.push(super::super::sema::pattern_name_of(pat));
            param_muts.push(super::super::sema::pattern_is_mut_of(pat));
            param_tys.push(Ty::Infer);
            param_spans.push(pspan.clone());
            ast_params.push(pat.clone());
        }
        // Param types from the closure type (skip env at index 0).
        for (i, pt) in clo_params.iter().enumerate() {
            param_tys[i + 1] = pt.clone();
        }
        let declared_ret = ret_ty
            .as_ref()
            .map(|_| clo_ret.clone())
            .unwrap_or_else(|| clo_ret.clone());
        let body_block = Block {
            stmts: Vec::new(),
            tail: Some(Box::new((**body).clone())),
            span: expr.span.clone(),
        };
        let fdef = FnDef {
            id: fid,
            name: self.cx.fns[idx].name.clone(),
            qualified_name: self.cx.fns[idx].name.clone(),
            module: module.to_vec(),
            vis: super::super::ast::Visibility::Private,
            owner_impl: None,
            owner_self_ty: None,
            owner_trait_id: None,
            type_params: Vec::new(),
            lifetime_params: Vec::new(),
            trait_bounds: Vec::new(),
            has_self: false,
            self_mut: false,
            self_by_value: false,
            param_names,
            param_muts,
            param_tys,
            param_spans,
            ret_ty: declared_ret.clone(),
            ret_span: None,
            sig_span: expr.span.clone(),
            span: expr.span.clone(),
            body: Some(body_block),
            ast_params,
            generics: super::super::ast::Generics::empty(),
        };
        self.prog.fns.push(fdef);
        // Check the body with captured names pre-seeded in scope.
        let mut out = BodyOut::default();
        {
            let mut silent_bag =
                DiagnosticBag::new(utiny_core::diagnostic::DiagnosticLimits::default());
            let mut ck = FnChecker::new(
                &self.prog,
                &mut out,
                &mut silent_bag,
                fid,
                BTreeMap::new(),
                None,
                true,
            );
            for (name, _fi, fty) in &spec.captures {
                let lid = ck.locals.len();
                ck.locals.push((
                    name.clone(),
                    LocalInfo {
                        ty: fty.clone(),
                        mutable: true,
                        decl_span: expr.span.clone(),
                        ever_read: true,
                        ever_mutated: false,
                        mut_span: None,
                        init_span: None,
                    },
                ));
                if let Some(top) = ck.scopes.root_mut() {
                    top.insert(name.clone(), lid);
                }
            }
            ck.check_body();
            let _ = is_move;
        }
        let fdef = self.prog.fns[fid].clone();
        let ir = {
            let (prog, cx) = (&self.prog, &mut self.cx);
            let mut fl = FnLower::new(prog, cx, &fdef, &BTreeMap::new(), Some(out), bag);
            fl.env = Some(EnvLayout {
                captures: spec
                    .captures
                    .iter()
                    .map(|(n, fi, t)| (n.clone(), (*fi, t.clone())))
                    .collect(),
                env_struct_ty: spec.env_struct_ty,
                env_ptr_ty: spec.env_ptr_ty,
            });
            fl.lower()
        };
        let name = self.cx.fns[idx].name.clone();
        self.cx.fns[idx] = FunctionIrV2 { name, ..ir };
    }

    pub(super) fn finish(self) -> ProgramIrV2 {
        let type_table_digest = self.cx.table.digest();
        let aggregate_layout_digest = self.cx.table.aggregate_layout_digest();
        ProgramIrV2 {
            target: self.target,
            snapshot_id: self.snapshot_id,
            data_model_version: utiny_core::numerics::DATA_MODEL_VERSION.to_owned(),
            type_rules_version: utiny_core::numerics::TYPE_RULES_VERSION.to_owned(),
            numeric_semantics_version: utiny_core::numerics::NUMERIC_SEMANTICS_VERSION.to_owned(),
            type_table_digest,
            aggregate_layout_digest,
            type_table: self.cx.table,
            functions: self.cx.fns,
            itables: self.cx.itables,
            extern_imports: Vec::new(),
            exports: Default::default(),
            lazy_functions: BTreeMap::new(),
            asm_units: Vec::new(),
        }
    }
}

impl Cx {
    pub(super) fn alloc_fn(&mut self, name: String) -> usize {
        let idx = self.fns.len();
        self.fn_index.insert(name.clone(), idx);
        self.fns.push(FunctionIrV2 {
            name,
            params: Vec::new(),
            results: Vec::new(),
            entry: 0,
            blocks: Vec::new(),
        });
        idx
    }

    /// Function index for a (fn, type args) instantiation; body lowered from the queue.
    pub(super) fn fn_index_for(&mut self, prog: &CheckedCrate, fid: FnId, args: &[Ty]) -> usize {
        let name = mangle_fn(prog, fid, args);
        if let Some(&idx) = self.fn_index.get(&name) {
            return idx;
        }
        let idx = self.alloc_fn(name);
        let key = (fid, args.to_vec());
        if self.queued.insert(key.clone()) {
            self.queue.push(key);
        }
        idx
    }

    pub(super) fn register_itable(
        &mut self,
        iface_ty: TypeId,
        concrete_ty: TypeId,
        methods: Vec<usize>,
    ) -> usize {
        if let Some(idx) = self
            .itables
            .iter()
            .position(|it| it.interface_ty == iface_ty && it.concrete_ty == concrete_ty)
        {
            return idx;
        }
        let idx = self.itables.len();
        self.itables.push(ITableDef {
            interface_ty: iface_ty,
            concrete_ty,
            methods,
        });
        idx
    }

    // ------------------------------------------------------------------
    // Type mapping
    // ------------------------------------------------------------------

    pub fn ty_id(&mut self, prog: &CheckedCrate, ty: &Ty) -> TypeId {
        let ty = ty.resolve_defaults().strip_lifetimes();
        if let Some(&id) = self.ty_ids.get(&ty) {
            return id;
        }
        // Recursive nominal types (e.g. `enum Expr { Add(Box<Expr>) }`) require a
        // placeholder pre-registration to break the cycle.
        let nominal = matches!(
            ty,
            Ty::Struct { .. } | Ty::Enum { .. } | Ty::Option(_) | Ty::Result(_, _) | Ty::Tuple(_)
        );
        if nominal {
            let placeholder = self.table.push_raw(TypeKind::Bool);
            self.ty_ids.insert(ty.clone(), placeholder);
            let id = self.map_ty(prog, &ty);
            if id != placeholder {
                let kind = self.table.get(id).cloned().unwrap_or(TypeKind::Bool);
                self.table.set_entry(placeholder, kind);
                self.ty_ids.insert(ty, placeholder);
                return placeholder;
            }
            return id;
        }
        let id = self.map_ty(prog, &ty);
        self.ty_ids.insert(ty, id);
        id
    }
}

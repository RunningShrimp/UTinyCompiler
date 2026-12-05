use super::*;

// ============================================================================
// Post-registration validation: trait impl completeness, bound resolution
// ============================================================================

impl<'a> Sema<'a> {
    /// Validates trait impls (missing methods/assoc types/signature mismatch) and
    /// resolves `trait_id`s inside fn bound tables.
    pub fn validate_traits(&mut self) {
        // Resolve trait ids for fn bounds.
        let mut all_bounds: Vec<(usize, Vec<TraitBoundInfo>)> = Vec::new();
        for f in &self.prog.fns {
            all_bounds.push((f.id, f.trait_bounds.clone()));
        }
        for (fid, bounds) in all_bounds {
            let resolved: Vec<TraitBoundInfo> = bounds
                .into_iter()
                .map(|mut b| {
                    b.trait_id = self.find_trait_by_name(&b.trait_name);
                    b
                })
                .collect();
            self.prog.fns[fid].trait_bounds = resolved;
        }
        // Validate impls.
        for imp in self.prog.impls.clone() {
            let Some(tid) = imp.trait_id else {
                continue;
            };
            let tdef = self.prog.traits[tid].clone();
            // Supertrait requirement: self_ty must implement every supertrait.
            for (sid, sspan) in &tdef.supertraits {
                if !self.prog.implements_trait_id(&imp.self_ty, *sid) {
                    let mut d = err_span(
                        "E-RUST-TRAIT-BOUND",
                        "type_check",
                        format!(
                            "the trait bound `{}: {}` is not satisfied (required by supertrait of `{}`)",
                            imp.self_ty.display_in(&self.prog),
                            self.prog.traits[*sid].name,
                            tdef.name
                        ),
                        &imp.span,
                        format!(
                            "implement `{}` for `{}` as well",
                            self.prog.traits[*sid].name,
                            imp.self_ty.display_in(&self.prog)
                        ),
                    );
                    d.related.push(RelatedSpan::new(
                        sspan.file.clone(),
                        sspan.start,
                        sspan.end,
                        "supertrait requirement declared here",
                    ));
                    self.bag.push_boxed(d);
                }
            }
            // Required methods.
            let subst = make_subst(&tdef.type_params, &generic_args_of(&imp.self_ty));
            for m in &tdef.methods {
                if m.default_body.is_some() {
                    continue;
                }
                let Some(&impl_fn) = imp.methods.get(&m.name) else {
                    let mut d = err_span(
                        "E-RUST-TRAIT-MISSING-METHOD",
                        "type_check",
                        format!("not all trait items implemented, missing: `{}`", m.name),
                        &imp.span,
                        format!("implement the missing method `{}`", m.name),
                    );
                    d.related.push(RelatedSpan::new(
                        m.span.file.clone(),
                        m.span.start,
                        m.span.end,
                        format!("required method `{}` declared here", m.name),
                    ));
                    self.bag.push_boxed(d);
                    continue;
                };
                let fdef = &self.prog.fns[impl_fn];
                let resolve_assoc = |t: &Ty| -> Ty {
                    match t {
                        Ty::AssocType { base, name } if matches!(base.as_ref(), Ty::TypeParam(n) if n == "Self") => {
                            imp.assoc_types
                                .get(name)
                                .cloned()
                                .unwrap_or_else(|| t.clone())
                        }
                        _ => t.clone(),
                    }
                };
                let want_params: Vec<Ty> = m
                    .param_tys
                    .iter()
                    .map(|t| resolve_assoc(&t.subst(&subst)))
                    .collect();
                let want_ret = resolve_assoc(&m.ret_ty.subst(&subst));
                let self_offset = usize::from(fdef.has_self);
                let got_params: Vec<Ty> = fdef.param_tys[self_offset..]
                    .iter()
                    .map(|t| t.strip_lifetimes())
                    .collect();
                let want_stripped: Vec<Ty> =
                    want_params.iter().map(|t| t.strip_lifetimes()).collect();
                if got_params != want_stripped
                    || fdef.ret_ty.strip_lifetimes() != want_ret.strip_lifetimes()
                {
                    let mut d = err_span(
                        "E-RUST-TRAIT-MISSING-METHOD",
                        "type_check",
                        format!(
                            "method `{}` has an incompatible signature for trait `{}`",
                            m.name, tdef.name
                        ),
                        &fdef.sig_span,
                        "match the trait method declaration exactly",
                    );
                    d.related.push(RelatedSpan::new(
                        m.span.file.clone(),
                        m.span.start,
                        m.span.end,
                        format!("trait method `{}` declared here", m.name),
                    ));
                    self.bag.push_boxed(d);
                }
            }
            // Required associated types.
            for (aname, aspan) in &tdef.assoc_types {
                if !imp.assoc_types.contains_key(aname) {
                    let mut d = err_span(
                        "E-RUST-TRAIT-MISSING-METHOD",
                        "type_check",
                        format!(
                            "not all trait items implemented, missing associated type: `{aname}`"
                        ),
                        &imp.span,
                        format!("add `type {aname} = ...;` to the impl"),
                    );
                    d.related.push(RelatedSpan::new(
                        aspan.file.clone(),
                        aspan.start,
                        aspan.end,
                        format!("associated type `{aname}` declared here"),
                    ));
                    self.bag.push_boxed(d);
                }
            }
        }
    }
}

pub(super) fn generic_args_of(ty: &Ty) -> Vec<Ty> {
    match ty {
        Ty::Struct { args, .. } | Ty::Enum { args, .. } | Ty::DynTrait { args, .. } => args.clone(),
        _ => Vec::new(),
    }
}

// ============================================================================
// Function body checker
// ============================================================================

/// Per-local binding information tracked while checking a function body.
#[derive(Debug, Clone)]
pub struct LocalInfo {
    pub ty: Ty,
    pub mutable: bool,
    pub decl_span: SourceSpan,
    pub ever_read: bool,
    pub ever_mutated: bool,
    pub mut_span: Option<SourceSpan>,
    /// Span of the initializing expression (for inference refinement of cell types).
    pub init_span: Option<(String, usize, usize)>,
}

/// Body-check output (merged into `CheckedCrate` or kept local for silent rechecks).
#[derive(Debug, Default)]
pub struct BodyOut {
    pub expr_types: BTreeMap<(String, usize, usize), Ty>,
    pub calls: BTreeMap<(String, usize, usize), Callee>,
    pub bind_types: BTreeMap<(String, usize, usize), Ty>,
    pub coercions: BTreeMap<(String, usize, usize), (Ty, Ty)>,
    pub locals: Vec<(String, LocalInfo)>,
    pub used_imports: BTreeSet<(ModPath, String)>,
    /// `Type::default()` call sites -> resolved Self type (for inference without annotation).
    pub default_ctor_tys: BTreeMap<(String, usize, usize), Ty>,
}

/// Function body type checker (used for sema-time checks and silent generic instantiation).
pub struct FnChecker<'a> {
    pub prog: &'a CheckedCrate,
    pub out: &'a mut BodyOut,
    pub bag: &'a mut DiagnosticBag,
    pub fn_id: FnId,
    pub module: ModPath,
    pub subst: BTreeMap<String, Ty>,
    pub self_ty: Option<Ty>,
    pub scopes: Vec<BTreeMap<String, usize>>,
    pub locals: Vec<(String, LocalInfo)>,
    /// Path-expression sites referencing locals, for final type consistency.
    pub path_refs: Vec<((String, usize, usize), usize)>,
    pub ret_ty: Ty,
    pub diverges: bool,
    pub silent: bool,
    pub loop_depth: usize,
}

impl<'a> FnChecker<'a> {
    pub fn new(
        prog: &'a CheckedCrate,
        out: &'a mut BodyOut,
        bag: &'a mut DiagnosticBag,
        fn_id: FnId,
        subst: BTreeMap<String, Ty>,
        self_ty: Option<Ty>,
        silent: bool,
    ) -> Self {
        let fdef = &prog.fns[fn_id];
        let ret_ty = fdef.ret_ty.subst(&subst);
        Self {
            prog,
            out,
            bag,
            fn_id,
            module: fdef.module.clone(),
            subst,
            self_ty,
            scopes: vec![BTreeMap::new()],
            locals: Vec::new(),
            path_refs: Vec::new(),
            ret_ty,
            diverges: false,
            silent,
            loop_depth: 0,
        }
    }

    pub fn fdef(&self) -> &FnDef {
        &self.prog.fns[self.fn_id]
    }

    pub fn error(&mut self, d: Box<Diagnostic>) {
        if !self.silent {
            self.bag.push_boxed(d);
        }
    }

    pub fn record_ty(&mut self, span: &SourceSpan, ty: &Ty) {
        self.out.expr_types.insert(span_key(span), ty.clone());
    }

    pub fn record_call(&mut self, span: &SourceSpan, callee: Callee) {
        self.out.calls.insert(span_key(span), callee);
    }

    pub fn subst_ty(&self, ty: &Ty) -> Ty {
        ty.subst(&self.subst)
    }

    pub fn push_scope(&mut self) {
        self.scopes.push(BTreeMap::new());
    }

    pub fn pop_scope(&mut self) {
        if self.scopes.len() > 1 {
            self.scopes.pop();
        }
    }

    pub fn declare(&mut self, name: &str, info: LocalInfo) -> usize {
        let id = self.locals.len();
        self.locals.push((name.to_owned(), info));
        if let Some(top) = self.scopes.last_mut() {
            top.insert(name.to_owned(), id);
        }
        id
    }
}

use super::*;

pub(super) fn discover_class_sites(
    stmts: &[Stmt],
    module_idx: usize,
    counter: &mut usize,
    next_cid: &mut u32,
    out: &mut BTreeMap<(usize, usize), ClassSite>,
) {
    for s in stmts {
        match &s.kind {
            StmtKind::ClassDef(cd) => {
                let cid = *next_cid;
                *next_cid += 1;
                *counter += 1;
                out.insert(
                    (module_idx, cd.name_span.start),
                    ClassSite {
                        cid,
                        alloc_index: 0,
                    },
                );
                discover_class_sites(&cd.body, module_idx, counter, next_cid, out);
            }
            StmtKind::FunctionDef(fd) => {
                discover_class_sites(&fd.body, module_idx, counter, next_cid, out);
            }
            StmtKind::For { body, orelse, .. } | StmtKind::While { body, orelse, .. } => {
                discover_class_sites(body, module_idx, counter, next_cid, out);
                discover_class_sites(orelse, module_idx, counter, next_cid, out);
            }
            StmtKind::If { body, orelse, .. } => {
                discover_class_sites(body, module_idx, counter, next_cid, out);
                discover_class_sites(orelse, module_idx, counter, next_cid, out);
            }
            StmtKind::With { body, .. } => {
                discover_class_sites(body, module_idx, counter, next_cid, out);
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } => {
                discover_class_sites(body, module_idx, counter, next_cid, out);
                for h in handlers {
                    discover_class_sites(&h.body, module_idx, counter, next_cid, out);
                }
                discover_class_sites(orelse, module_idx, counter, next_cid, out);
                discover_class_sites(finalbody, module_idx, counter, next_cid, out);
            }
            _ => {}
        }
    }
}

// ============================================================================
// Scope analysis
// ============================================================================

/// Per-site raw scope facts: (locals, declared globals, own free-variable candidates).
pub(super) type SiteFacts = (BTreeSet<String>, BTreeSet<String>, BTreeSet<String>);

pub(super) fn analyze_site_facts(site: &FnSite<'_>) -> SiteFacts {
    let mut facts = FuncFacts::new();
    match &site.body {
        FnBody::Def(fd) => {
            collect_stmt_facts(&fd.body, &mut facts, false);
        }
        FnBody::Lambda(_, body) => {
            collect_expr_reads(body, &mut facts.reads);
        }
        FnBody::GenExp(elt, generators) => {
            for g in generators.iter() {
                collect_expr_reads(&g.iter, &mut facts.reads);
                for c in &g.ifs {
                    collect_expr_reads(c, &mut facts.reads);
                }
                collect_target_names(&g.target, &mut facts.assigned);
            }
            collect_expr_reads(elt, &mut facts.reads);
        }
    }
    for g in &facts.globals {
        facts.assigned.remove(g);
    }
    for n in &facts.nonlocals {
        facts.assigned.remove(n);
    }
    let mut locals: BTreeSet<String> = facts.assigned.clone();
    let params = param_layout_of(site);
    for p in &params.canonical {
        locals.insert(p.clone());
    }
    let own_free: BTreeSet<String> = facts
        .reads
        .iter()
        .chain(facts.nonlocals.iter())
        .filter(|n| !locals.contains(*n) && !facts.globals.contains(*n))
        .cloned()
        .collect();
    (locals, facts.globals, own_free)
}

pub(super) fn param_layout_of(site: &FnSite<'_>) -> ParamLayout {
    let mut params = ParamLayout::default();
    match &site.body {
        FnBody::Def(fd) => build_param_layout(&fd.args, &mut params),
        FnBody::Lambda(args, _) => build_param_layout(args, &mut params),
        FnBody::GenExp(..) => {}
    }
    params
}

pub(super) fn finalize_site_scope(
    sites: &[FnSite<'_>],
    idx: usize,
    facts_per_site: &[SiteFacts],
    free_sets: &[BTreeSet<String>],
    final_captured: &[Vec<String>],
) -> ScopeInfo {
    let site = &sites[idx];
    let (locals, globals, _) = &facts_per_site[idx];
    let params = param_layout_of(site);
    let mut scope = ScopeInfo {
        globals: globals.clone(),
        params: params.clone(),
        ..ScopeInfo::default()
    };
    // Resolve free names against ancestor FINAL cell layouts (nearest scope wins).
    if site.parent.is_some() {
        let mut resolved: BTreeSet<String> = BTreeSet::new();
        let mut remaining = free_sets[idx].clone();
        let mut cur = site.parent;
        while let Some(pidx) = cur {
            let (plocals, _, _) = &facts_per_site[pidx];
            let pcells = &final_captured[pidx];
            let mut next_remaining = BTreeSet::new();
            for name in &remaining {
                if plocals.contains(name) || pcells.contains(name) {
                    resolved.insert(name.clone());
                } else {
                    next_remaining.insert(name.clone());
                }
            }
            remaining = next_remaining;
            cur = sites[pidx].parent;
        }
        scope.captured = resolved.into_iter().collect();
    }
    // Cell layout: [globals, registry, builtins, (defs), (kwdefs), captured..., params..., locals...]
    let mut idx_counter = 3usize;
    if params.has_defaults {
        idx_counter += 1;
    }
    if params.has_kw_defaults {
        idx_counter += 1;
    }
    for name in &scope.captured {
        scope.cell_index.insert(name.clone(), idx_counter);
        idx_counter += 1;
    }
    let param_set: BTreeSet<String> = params.canonical.iter().cloned().collect();
    for name in &params.canonical {
        scope.cell_index.insert(name.clone(), idx_counter);
        idx_counter += 1;
    }
    let mut other_locals: Vec<String> = locals
        .iter()
        .filter(|n| !param_set.contains(*n) && !scope.captured.contains(*n))
        .cloned()
        .collect();
    other_locals.sort();
    for name in other_locals {
        scope.cell_index.insert(name, idx_counter);
        idx_counter += 1;
    }
    if site.is_generator {
        idx_counter += GEN_TEMP_CELLS;
    }
    scope.n_cells = idx_counter;
    scope
}

pub(super) const GEN_TEMP_CELLS: usize = 48;

pub(super) fn build_param_layout(args: &Arguments, out: &mut ParamLayout) {
    out.posonly = args.posonlyargs.len();
    out.pos_names = args.all_positional().map(|a| a.name.clone()).collect();
    out.n_defaults = args.defaults.len();
    out.kwonly_names = args.kwonlyargs.iter().map(|a| a.name.clone()).collect();
    out.has_vararg = args.vararg.is_some();
    out.has_kwarg = args.kwarg.is_some();
    out.has_defaults = !args.defaults.is_empty();
    out.has_kw_defaults = args.kw_defaults.iter().any(Option::is_some);
    out.canonical = out.pos_names.clone();
    if let Some(v) = &args.vararg {
        out.canonical.push(v.name.clone());
    }
    out.canonical.extend(out.kwonly_names.iter().cloned());
    if let Some(k) = &args.kwarg {
        out.canonical.push(k.name.clone());
    }
    out.simple = out.n_defaults == 0
        && out.kwonly_names.is_empty()
        && !out.has_vararg
        && !out.has_kwarg
        && out.posonly == 0;
}

// ============================================================================
// Emission context
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Temp {
    Ir(usize),
    Cell(usize),
}

pub(super) struct GenState {
    pub(super) gen_local: usize,
    pub(super) args_local: usize,
    pub(super) next_yield: usize,
    pub(super) resume_blocks: Vec<usize>,
    pub(super) temp_next: usize,
    pub(super) temp_free: Vec<usize>,
}

pub(super) struct FnCtx<'a> {
    pub(super) prog: &'a ProgView,
    pub(super) fb: FnBuilder,
    pub(super) types: PyIrTypes,
    pub(super) ptr_ptr_dyn: TypeId,
    pub(super) packet_ty: TypeId,
    pub(super) env_local: usize,
    pub(super) env_ptr_ty: TypeId,
    pub(super) env_n_cells: usize,
    pub(super) cell_index: BTreeMap<String, usize>,
    pub(super) globals: BTreeSet<String>,
    pub(super) class_mode: Option<Temp>,
    pub(super) enclosing_class: Option<String>,
    pub(super) self_name: Option<String>,
    pub(super) module_idx: usize,
    pub(super) site_key: i64,
    pub(super) loop_stack: Vec<(usize, usize, usize)>,
    pub(super) finally_stack: Vec<&'a [Stmt]>,
    pub(super) gstate: Option<GenState>,
    pub(super) cur_file: String,
    pub(super) cur_span: Span,
}

impl<'a> FnCtx<'a> {
    pub(super) fn sp(&self) -> SourceSpan {
        SourceSpan {
            file: self.cur_file.clone(),
            start: self.cur_span.start,
            end: self.cur_span.end,
        }
    }

    pub(super) fn null_const(&mut self) -> Temp {
        let t = self.temp_alloc();
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Null,
        });
        self.t_store(t);
        t
    }

    pub(super) fn str_const(&mut self, s: &str) -> Temp {
        let t = self.temp_alloc();
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::Str(s.as_bytes().to_vec()),
        });
        self.t_store(t);
        t
    }

    pub(super) fn int_const(&mut self, v: i64) -> Temp {
        let t = self.temp_alloc();
        self.fb.emit(InstructionV2::DynConst {
            lit: DynLiteral::BigInt(v.to_string()),
        });
        self.t_store(t);
        t
    }
}

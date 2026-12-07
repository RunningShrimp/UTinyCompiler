use super::*;

/// Whole-program lowering driver.
pub fn lower_program(
    prog: &CheckedCrate,
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
    bag: &mut DiagnosticBag,
) -> Result<ProgramIrV2, Box<Diagnostic>> {
    let mut lw = Lowerer::new(prog.clone(), target, snapshot_id);
    lw.plan_instantiations(require_entry, bag);
    lw.lower_all(bag)?;
    Ok(lw.finish())
}

/// Mangled IR function name for a (possibly generic) fn instantiation.
pub(super) fn mangle_fn(prog: &CheckedCrate, fid: FnId, args: &[Ty]) -> String {
    let f = &prog.fns[fid];
    if args.is_empty() {
        return f.qualified_name.clone();
    }
    let arg_names: Vec<String> = args.iter().map(|t| t.display_in(prog)).collect();
    format!("{}#<{}>", f.qualified_name, arg_names.join(","))
}

pub(super) fn dummy_span() -> SourceSpan {
    SourceSpan {
        file: "__ir__".to_owned(),
        start: 0,
        end: 0,
    }
}

// ============================================================================
// Lowerer: type table, function arena, itables
// ============================================================================

/// Mutable lowering context (everything except the program under compilation).
pub struct Cx {
    pub table: TypeTable,
    pub ty_ids: BTreeMap<Ty, TypeId>,
    pub fns: Vec<FunctionIrV2>,
    pub fn_index: BTreeMap<String, usize>,
    pub itables: Vec<ITableDef>,
    pub queue: Vec<(FnId, Vec<Ty>)>,
    pub queued: BTreeSet<(FnId, Vec<Ty>)>,
    pub trait_default_fns: BTreeMap<(TraitId, String, Ty), usize>,
    pub closure_fns: BTreeMap<(String, usize, usize), (usize, Ty)>,
    pub iter_fns: BTreeMap<String, usize>,
    pub drop_thunks: BTreeMap<Ty, usize>,
    pub drop_glues: BTreeMap<Ty, usize>,
    pub drop_val_glues: BTreeMap<Ty, usize>,
    pub debug_fns: BTreeMap<Ty, usize>,
    pub cmp_fns: BTreeMap<Ty, usize>,
    pub eq_fns: BTreeMap<Ty, usize>,
    /// Synthetic fn bodies to lower after the current FnLower session finishes.
    pub pending_synth: Vec<SynthSpec>,
    /// Closure capture layouts for deferred closure lowering.
    pub closure_specs: BTreeMap<usize, ClosureSpec>,
}

/// Capture layout for a synthesized closure function.
#[derive(Debug, Clone)]
pub struct ClosureSpec {
    pub captures: Vec<(String, usize, Ty)>,
    pub env_struct_ty: TypeId,
    pub env_ptr_ty: TypeId,
}

/// A deferred synthetic function body (closure or trait-default instantiation).
#[allow(clippy::large_enum_variant)]
pub enum SynthSpec {
    Closure {
        idx: usize,
        expr: Expr,
        closure_ty: Ty,
        module: Vec<String>,
    },
    DefaultMethod {
        idx: usize,
        trait_id: TraitId,
        method: String,
        self_ty: Ty,
    },
}

pub struct Lowerer {
    pub prog: CheckedCrate,
    pub cx: Cx,
    pub target: String,
    pub snapshot_id: String,
}

impl Lowerer {
    pub fn new(prog: CheckedCrate, target: &str, snapshot_id: &str) -> Self {
        Self {
            prog,
            cx: Cx {
                table: TypeTable::new_v2(),
                ty_ids: BTreeMap::new(),
                fns: Vec::new(),
                fn_index: BTreeMap::new(),
                itables: Vec::new(),
                queue: Vec::new(),
                queued: BTreeSet::new(),
                trait_default_fns: BTreeMap::new(),
                closure_fns: BTreeMap::new(),
                iter_fns: BTreeMap::new(),
                drop_thunks: BTreeMap::new(),
                drop_glues: BTreeMap::new(),
                drop_val_glues: BTreeMap::new(),
                debug_fns: BTreeMap::new(),
                cmp_fns: BTreeMap::new(),
                eq_fns: BTreeMap::new(),
                pending_synth: Vec::new(),
                closure_specs: BTreeMap::new(),
            },
            target: target.to_owned(),
            snapshot_id: snapshot_id.to_owned(),
        }
    }

    // ------------------------------------------------------------------
    // Instantiation planning
    // ------------------------------------------------------------------

    fn plan_instantiations(&mut self, require_entry: bool, _bag: &mut DiagnosticBag) {
        // main is always allocated first so the entry occupies function index 0.
        if let Some(main) = self.prog.main_fn {
            self.request_fn(main, Vec::new());
        }
        let _ = require_entry;
        // Only `main` and non-prelude functions are lowered eagerly. Prelude
        // functions are still available to sema for method resolution, but an
        // unreferenced one must not reach IR: the prelude carries String and
        // closure types that LIR cannot lower yet, and dead prelude bodies would
        // make every minimal Rust program fail Phase 2 lowering. Called prelude
        // functions are queued on demand by the call lowering itself.
        let fns: Vec<FnId> = self
            .prog
            .fns
            .iter()
            .filter(|f| {
                f.body.is_some()
                    && f.type_params.is_empty()
                    && !f.qualified_name.starts_with("__rust_prelude__::")
            })
            .map(|f| f.id)
            .collect();
        for fid in fns {
            self.request_fn(fid, Vec::new());
        }
        let coercions: Vec<(TraitId, Ty)> = self.prog.dyn_coercions.iter().cloned().collect();
        for (tid, ty) in coercions {
            let iface_ty = self.cx.ty_id(
                &self.prog,
                &Ty::DynTrait {
                    trait_id: tid,
                    args: Vec::new(),
                },
            );
            let concrete_ty = self.cx.ty_id(&self.prog, &ty);
            let methods = self.trait_method_set(tid);
            let mut fn_indices = Vec::new();
            for m in &methods {
                let idx = self.trait_method_fn(tid, &m.name, &ty);
                fn_indices.push(idx);
            }
            self.cx.register_itable(iface_ty, concrete_ty, fn_indices);
        }
    }

    fn request_fn(&mut self, fid: FnId, args: Vec<Ty>) {
        self.cx.fn_index_for(&self.prog, fid, &args);
    }

    /// Sorted, deduplicated method set of a trait including supertraits.
    fn trait_method_set(&self, tid: TraitId) -> Vec<TraitMethodSig> {
        let mut map: BTreeMap<String, TraitMethodSig> = BTreeMap::new();
        self.collect_trait_methods(tid, &mut map);
        map.into_values().collect()
    }

    fn collect_trait_methods(&self, tid: TraitId, out: &mut BTreeMap<String, TraitMethodSig>) {
        let tdef = &self.prog.traits[tid];
        for m in &tdef.methods {
            out.entry(m.name.clone()).or_insert_with(|| m.clone());
        }
        for (sid, _) in &tdef.supertraits {
            self.collect_trait_methods(*sid, out);
        }
    }

    /// Resolves (trait, method) for `self_ty` to a concrete function index.
    fn trait_method_fn(&mut self, tid: TraitId, method: &str, self_ty: &Ty) -> usize {
        if let Some(imp) = self.prog.find_trait_impl(self_ty, tid) {
            if let Some(&fid) = imp.methods.get(method) {
                let args = infer_impl_args(&self.prog, imp, self_ty);
                return self.cx.fn_index_for(&self.prog, fid, &args);
            }
        }
        let key = (tid, method.to_owned(), self_ty.clone());
        if let Some(&idx) = self.cx.trait_default_fns.get(&key) {
            return idx;
        }
        // Allocate a placeholder; the body is synthesized and lowered after the
        // current FnLower session (prog must be mutated to append the synthetic fn).
        let name = format!(
            "__synth_default_{}_{}_{}",
            tid,
            method,
            self.cx.pending_synth.len()
        );
        let idx = self.cx.alloc_fn(name);
        self.cx.trait_default_fns.insert(key, idx);
        self.cx.pending_synth.push(SynthSpec::DefaultMethod {
            idx,
            trait_id: tid,
            method: method.to_owned(),
            self_ty: self_ty.clone(),
        });
        idx
    }

    // ------------------------------------------------------------------
    // Driver: drain instantiation + synthesis queues
    // ------------------------------------------------------------------

    fn lower_all(&mut self, bag: &mut DiagnosticBag) -> Result<(), Box<Diagnostic>> {
        // main first (function index 0 must be the entry).
        if let Some(main) = self.prog.main_fn {
            let idx = self.cx.fn_index_for(&self.prog, main, &[]);
            debug_assert_eq!(idx, 0, "main must be lowered at function index 0");
        } else if self.cx.fns.is_empty() {
            // No entry (check-only sessions): reserve slot 0 with a stub main.
            let stub = self.cx.alloc_fn("main".to_owned());
            debug_assert_eq!(stub, 0);
            self.cx.fns[stub].blocks = vec![BlockIrV2 {
                instructions: Vec::new(),
                terminator: TerminatorV2::Return { count: 0 },
            }];
        }
        loop {
            while let Some((fid, args)) = self.cx.queue.pop() {
                self.lower_fn_instantiation(fid, &args, bag);
            }
            if self.cx.pending_synth.is_empty() {
                break;
            }
            let pending: Vec<SynthSpec> = std::mem::take(&mut self.cx.pending_synth);
            for spec in pending {
                match spec {
                    SynthSpec::Closure {
                        idx,
                        expr,
                        closure_ty,
                        module,
                    } => {
                        self.lower_closure_spec(idx, &expr, &closure_ty, &module, bag);
                    }
                    SynthSpec::DefaultMethod {
                        idx,
                        trait_id,
                        method,
                        self_ty,
                    } => {
                        self.lower_default_method_spec(idx, trait_id, &method, &self_ty, bag);
                    }
                }
            }
        }
        Ok(())
    }
}

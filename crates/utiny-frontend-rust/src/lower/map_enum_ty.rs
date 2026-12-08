use super::*;
use utiny_frontends_common::ScopeStack;

impl Cx {
    pub(super) fn map_enum_ty(&mut self, prog: &CheckedCrate, id: EnumId, args: &[Ty]) -> TypeId {
        let edef = &prog.enums[id];
        let name = if args.is_empty() {
            format!("enum.{}.{}", edef.module.join("::"), edef.name)
        } else {
            let an: Vec<String> = args.iter().map(|t| t.display_in(prog)).collect();
            format!(
                "enum.{}.{}#<{}>",
                edef.module.join("::"),
                edef.name,
                an.join(",")
            )
        };
        let subst = super::super::types::make_subst(&edef.type_params, args);
        let variants: Vec<TaggedVariantDef> = edef
            .variants
            .iter()
            .map(|v| {
                let payload: Vec<TypeId> = v
                    .fields
                    .iter()
                    .map(|(_, ft)| ft.subst(&subst))
                    .filter(|ft| !matches!(ft, Ty::Unit))
                    .map(|ft| self.ty_id(prog, &ft))
                    .collect();
                TaggedVariantDef {
                    name: v.name.clone(),
                    tag: v.tag,
                    payload,
                }
            })
            .collect();
        self.table.intern(TypeKind::TaggedEnum {
            nominal_id: NominalId {
                profile: "rust2024/0.1".to_owned(),
                file: edef.span.file.clone(),
                name: name.clone(),
                def_digest: name,
            },
            variants,
        })
    }

    pub(super) fn map_iface_ty(&mut self, prog: &CheckedCrate, tid: TraitId) -> TypeId {
        let mut map: BTreeMap<String, TraitMethodSig> = BTreeMap::new();
        collect_trait_methods_pub(prog, tid, &mut map);
        let methods: Vec<TraitMethodSig> = map.into_values().collect();
        let mut sigs = Vec::new();
        for m in &methods {
            let params: Vec<TypeId> = m.param_tys.iter().map(|t| self.ty_id(prog, t)).collect();
            let results: Vec<TypeId> = if matches!(m.ret_ty, Ty::Unit) {
                Vec::new()
            } else {
                vec![self.ty_id(prog, &m.ret_ty)]
            };
            sigs.push(InterfaceMethodSig {
                name: m.name.clone(),
                params,
                results,
            });
        }
        self.table.intern(TypeKind::Interface {
            nominal_id: Some(NominalId {
                profile: "rust2024/0.1".to_owned(),
                file: prog.traits[tid].span.file.clone(),
                name: format!("dyn {}", prog.traits[tid].name),
                def_digest: format!("dyn.{tid}"),
            }),
            methods: sigs,
        })
    }
}

pub(super) fn collect_trait_methods_pub(
    prog: &CheckedCrate,
    tid: TraitId,
    out: &mut BTreeMap<String, TraitMethodSig>,
) {
    let tdef = &prog.traits[tid];
    for m in &tdef.methods {
        out.entry(m.name.clone()).or_insert_with(|| m.clone());
    }
    for (sid, _) in &tdef.supertraits {
        collect_trait_methods_pub(prog, *sid, out);
    }
}

pub(super) fn infer_impl_args(_prog: &CheckedCrate, imp: &ImplDef, concrete: &Ty) -> Vec<Ty> {
    let mut bindings = BTreeMap::new();
    super::super::types::collect_type_bindings(
        &imp.self_ty,
        concrete,
        &imp.type_params,
        &mut bindings,
    );
    imp.type_params
        .iter()
        .map(|p| bindings.get(p).cloned().unwrap_or(Ty::Infer))
        .collect()
}

// ============================================================================
// FnLower: per-function IR generation
// ============================================================================

/// Environment layout for a synthesized closure function.
#[derive(Debug, Clone)]
pub struct EnvLayout {
    /// Captured variable name -> (field index, front-end type of cell content).
    pub captures: BTreeMap<String, (usize, Ty)>,
    pub env_struct_ty: TypeId,
    pub env_ptr_ty: TypeId,
}

/// Per-function lowering context.
pub struct FnLower<'p, 'x> {
    pub(super) prog: &'p CheckedCrate,
    pub(super) cx: &'x mut Cx,
    pub(super) fdef: &'p FnDef,
    pub(super) subst: BTreeMap<String, Ty>,
    out: Option<BodyOut>,
    _bag: &'x mut DiagnosticBag,
    pub(super) blocks: Vec<BlockIrV2>,
    cur: usize,
    pub(super) next_slot: usize,
    pub(super) scopes: ScopeStack<usize>,
    pub(super) slot_front_tys: Vec<Ty>,
    pub(super) slot_ptr_tyids: Vec<TypeId>,
    pub(super) flag_slots: BTreeMap<usize, usize>,
    pub(super) drop_tys: BTreeMap<usize, Ty>,
    pub(super) ret_slot: Option<usize>,
    pub(super) ret_block: usize,
    pub(super) loop_stack: Vec<(usize, usize)>,
    pub(super) env: Option<EnvLayout>,
    pub(super) empty_iface_ty: TypeId,
    pub(super) rec_depth: usize,
}

pub(super) type Inst = InstructionV2;

impl<'p, 'x> FnLower<'p, 'x> {
    pub fn new(
        prog: &'p CheckedCrate,
        cx: &'x mut Cx,
        fdef: &'p FnDef,
        subst: &BTreeMap<String, Ty>,
        out: Option<BodyOut>,
        bag: &'x mut DiagnosticBag,
    ) -> Self {
        let empty_iface_ty = cx.table.intern(TypeKind::Interface {
            nominal_id: None,
            methods: Vec::new(),
        });
        Self {
            prog,
            cx,
            fdef,
            subst: subst.clone(),
            out,
            _bag: bag,
            blocks: Vec::new(),
            cur: 0,
            next_slot: fdef.param_tys.len(),
            scopes: ScopeStack::from_scope(BTreeMap::new()),
            slot_front_tys: vec![Ty::Unit; fdef.param_tys.len()],
            slot_ptr_tyids: vec![TypeId(0); fdef.param_tys.len()],
            flag_slots: BTreeMap::new(),
            drop_tys: BTreeMap::new(),
            ret_slot: None,
            ret_block: 0,
            loop_stack: Vec::new(),
            env: None,
            empty_iface_ty,
            rec_depth: 0,
        }
    }

    // ------------------------------------------------------------------
    // Basic builders
    // ------------------------------------------------------------------

    pub(super) fn new_block(&mut self) -> usize {
        self.blocks.push(BlockIrV2 {
            instructions: Vec::new(),
            terminator: TerminatorV2::Return { count: 0 },
        });
        self.blocks.len() - 1
    }

    pub(super) fn emit(&mut self, inst: Inst) {
        self.blocks[self.cur].instructions.push(inst);
    }

    pub(super) fn term(&mut self, t: TerminatorV2) {
        self.blocks[self.cur].terminator = t;
    }

    pub(super) fn jump(&mut self, target: usize) {
        self.term(TerminatorV2::Jump { target });
    }

    pub(super) fn branch(&mut self, if_true: usize, if_false: usize) {
        self.term(TerminatorV2::Branch { if_true, if_false });
    }

    pub(super) fn set_block(&mut self, b: usize) {
        self.cur = b;
    }

    pub(super) fn ty_id(&mut self, ty: &Ty) -> TypeId {
        self.cx.ty_id(self.prog, ty)
    }

    pub(super) fn ptr_ty_id(&mut self, ty: &Ty) -> TypeId {
        let target = self.ty_id(ty);
        self.cx.table.intern(TypeKind::Pointer {
            target,
            qualifiers: Default::default(),
            allow_arithmetic: false,
        })
    }

    /// Front-end type of an expression (from the per-instantiation check or program records).
    pub(super) fn expr_ty(&self, expr: &Expr) -> Ty {
        let key = span_key_pub(&expr.span);
        if let Some(out) = &self.out {
            if let Some(t) = out.expr_types.get(&key) {
                return t.subst(&self.subst).resolve_defaults().strip_lifetimes();
            }
        }
        self.prog
            .expr_types
            .get(&key)
            .cloned()
            .unwrap_or(Ty::Infer)
            .subst(&self.subst)
            .resolve_defaults()
            .strip_lifetimes()
    }

    pub(super) fn call_target(&self, span: &SourceSpan) -> Option<Callee> {
        let key = span_key_pub(span);
        if let Some(out) = &self.out {
            if let Some(c) = out.calls.get(&key) {
                return Some(c.clone());
            }
        }
        self.prog.calls.get(&key).cloned()
    }

    pub(super) fn coercion_of(&self, span: &SourceSpan) -> Option<(Ty, Ty)> {
        let key = span_key_pub(span);
        if let Some(out) = &self.out {
            if let Some((s, t)) = out.coercions.get(&key) {
                return Some((
                    s.subst(&self.subst).resolve_defaults().strip_lifetimes(),
                    t.subst(&self.subst).resolve_defaults().strip_lifetimes(),
                ));
            }
        }
        self.prog.coercions.get(&key).map(|(s, t)| {
            (
                s.subst(&self.subst).resolve_defaults().strip_lifetimes(),
                t.subst(&self.subst).resolve_defaults().strip_lifetimes(),
            )
        })
    }

    /// Declares a new IR local slot holding a POINTER to a memory cell of `ty`.
    pub(super) fn new_cell_slot(&mut self, ty: &Ty) -> usize {
        let slot = self.next_slot;
        self.next_slot += 1;
        let ptr_ty = self.ptr_ty_id(ty);
        self.slot_front_tys.push(ty.clone());
        self.slot_ptr_tyids.push(ptr_ty);
        self.emit(Inst::Local(slot, ptr_ty));
        slot
    }
}

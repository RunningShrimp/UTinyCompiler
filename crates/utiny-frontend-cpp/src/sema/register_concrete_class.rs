use super::*;

impl<'a> Sema<'a> {
    pub fn register_concrete_class(
        &mut self,
        qname: &str,
        cd: &ClassDecl,
        tsubst: &BTreeMap<String, TemplateArgVal>,
    ) {
        if cd.is_forward_decl {
            if !self.classes.contains_key(qname) {
                let mut ancestors = BTreeSet::new();
                ancestors.insert(qname.to_owned());
                self.classes.insert(
                    qname.to_owned(),
                    ClassInfo {
                        qualified_name: qname.to_owned(),
                        is_final: cd.is_final,
                        is_complete: false,
                        stl_kind: None,
                        bases: Vec::new(),
                        all_ancestors: ancestors,
                        fields: Vec::new(),
                        methods: Vec::new(),
                        friends: BTreeSet::new(),
                        is_polymorphic: false,
                        has_own_vptr: false,
                        vtable: Vec::new(),
                        needs_dtor: false,
                        dtor_mangled: None,
                        abstract_methods: Vec::new(),
                        span: cd.span.clone(),
                    },
                );
            }
            return;
        }

        if let Some(existing) = self.classes.get(qname) {
            if existing.is_complete {
                self.emit_error_with_related(
                    "E-CPP-REDEF",
                    cd.name_span.clone(),
                    format!("redefinition of class '{qname}'"),
                    "remove the duplicate class definition",
                    vec![RelatedSpan::new(
                        self.file.to_owned(),
                        existing.span.start,
                        existing.span.end,
                        format!("previous definition of '{qname}' here"),
                    )],
                );
                return;
            }
        }

        // Insert shell early for self-referential pointers (`Node* next;`)
        let mut all_ancestors = BTreeSet::new();
        all_ancestors.insert(qname.to_owned());
        self.classes.insert(
            qname.to_owned(),
            ClassInfo {
                qualified_name: qname.to_owned(),
                is_final: cd.is_final,
                is_complete: false,
                stl_kind: None,
                bases: Vec::new(),
                all_ancestors: all_ancestors.clone(),
                fields: Vec::new(),
                methods: Vec::new(),
                friends: BTreeSet::new(),
                is_polymorphic: false,
                has_own_vptr: false,
                vtable: Vec::new(),
                needs_dtor: false,
                dtor_mangled: None,
                abstract_methods: Vec::new(),
                span: cd.span.clone(),
            },
        );

        let prev_class = self.current_class.replace(qname.to_owned());
        let prev_tsubst = std::mem::replace(&mut self.current_tsubst, tsubst.clone());

        // 1. Nested types / enums / aliases / friends first so fields and methods can reference them
        let mut friends = BTreeSet::new();
        for m in &cd.members {
            match m {
                ClassMember::Friend { class_name, .. } => {
                    friends.insert(class_name.clone());
                    friends.insert(self.qualify(class_name));
                }
                ClassMember::NestedItem { item, .. } => {
                    self.current_ns.push(cd.name.clone());
                    self.collect_item(item);
                    self.current_ns.pop();
                }
                _ => {}
            }
        }

        // 2. Resolve base classes & check `final` / `virtual` base inheritance
        let mut bases = Vec::new();
        let mut is_polymorphic = false;
        let mut vtable: Vec<VTableSlot> = Vec::new();
        let mut next_field_idx = 0_usize;

        for bspec in &cd.bases {
            if bspec.is_virtual {
                self.emit_unsupported(
                    bspec.span.clone(),
                    "virtual_base_inheritance",
                    "virtual base inheritance (diamond virtual base layout) is outside deterministic VM scope",
                );
                continue;
            }
            let bty = self.resolve_type(&bspec.ty);
            let CppType::Class(bname) = bty else {
                self.emit_error(
                    "E-CPP-BIND",
                    bspec.span.clone(),
                    format!("base specifier '{}' does not name a class", bty.display()),
                    "inherit only from a defined class or struct",
                );
                continue;
            };
            if let Some(binfo) = self.classes.get(&bname).cloned() {
                if binfo.is_final {
                    self.emit_error_with_related(
                        "E-CPP-FINAL-OVERRIDE",
                        bspec.span.clone(),
                        format!("cannot inherit from `final` class '{bname}'"),
                        "remove `final` from the base class or avoid inheriting from it",
                        vec![RelatedSpan::new(
                            self.file.to_owned(),
                            binfo.span.start,
                            binfo.span.end,
                            format!("'{bname}' declared `final` here"),
                        )],
                    );
                }
                for anc in &binfo.all_ancestors {
                    all_ancestors.insert(anc.clone());
                }
                if binfo.is_polymorphic {
                    is_polymorphic = true;
                }
                let b_vslots = binfo.vtable.clone();
                if bases.is_empty() && binfo.is_polymorphic {
                    vtable = b_vslots.clone();
                }
                bases.push(BaseSubobject {
                    base_class: bname,
                    access: bspec.access,
                    field_idx: next_field_idx,
                    byte_offset: 0,
                    vtable_slots: b_vslots,
                });
                next_field_idx += 1;
            } else {
                self.emit_error(
                    "E-CPP-BIND",
                    bspec.span.clone(),
                    format!("base class '{bname}' is not defined"),
                    "define the base class before inheriting from it",
                );
            }
        }

        // Check if this class declares any virtual methods of its own
        let has_declared_virtual = cd.members.iter().any(|m| {
            matches!(
                m,
                ClassMember::Method { func, .. } if func.is_virtual || func.is_pure_virtual
            )
        });
        if has_declared_virtual {
            is_polymorphic = true;
        }
        let primary_base_has_vptr = bases
            .first()
            .and_then(|b| self.classes.get(&b.base_class))
            .is_some_and(|bi| bi.is_polymorphic);
        let has_own_vptr = is_polymorphic && !primary_base_has_vptr;
        if has_own_vptr {
            // Reserve field 0 for `__vptr` and shift base subobject indices by +1!
            for b in &mut bases {
                b.field_idx += 1;
            }
            next_field_idx += 1;
        }

        // 3. Collect fields (instance + static constexpr)
        let mut fields = Vec::new();
        let mut seen_fields = BTreeSet::new();
        for m in &cd.members {
            if let ClassMember::Field { decl, access } = m {
                if !seen_fields.insert(decl.name.clone()) {
                    self.emit_error(
                        "E-CPP-REDEF",
                        decl.name_span.clone(),
                        format!("duplicate member '{}' in class '{qname}'", decl.name),
                        "rename one of the duplicate class members",
                    );
                    continue;
                }
                let fty = self.resolve_type(&decl.ty);
                if decl.is_static {
                    let cv = match &decl.init {
                        Some(VarInit::Assign(e)) => self.eval_const_expr(e),
                        Some(VarInit::Brace(es)) | Some(VarInit::Direct(es)) if es.len() == 1 => {
                            self.eval_const_expr(&es[0])
                        }
                        _ => None,
                    };
                    if let Some(v) = cv {
                        self.static_class_consts
                            .insert((qname.to_owned(), decl.name.clone()), v);
                    } else if decl.is_constexpr {
                        self.emit_error(
                            "E-CPP-CONSTEXPR",
                            decl.span.clone(),
                            format!(
                                "static constexpr member '{}::{}' is not a constant expression",
                                qname, decl.name
                            ),
                            "initialize with a compile-time constant expression",
                        );
                    }
                    continue;
                }
                let has_default = decl.init.is_some();
                let fidx = next_field_idx;
                next_field_idx += 1;
                fields.push(FieldInfo {
                    name: decl.name.clone(),
                    ty: fty,
                    is_const: decl.ty.is_const || decl.is_constexpr,
                    is_static: false,
                    is_mutable: decl.is_mutable,
                    access: *access,
                    has_default_init: has_default,
                    default_init: None,
                    field_idx: fidx,
                    span: decl.span.clone(),
                });
            }
        }

        // 4. Collect methods, build/update vtables, check `override` & `final`!
        let mut methods = Vec::new();
        let mut has_user_ctor = false;
        let mut has_user_dtor = false;
        let mut dtor_mangled: Option<String> = None;

        for m in &cd.members {
            let ClassMember::Method { func, access } = m else {
                continue;
            };
            if !func.template_params.is_empty() {
                let mname = match &func.name {
                    FuncName::Ident(n) => format!("{qname}::{n}"),
                    _ => format!("{qname}::__op"),
                };
                self.func_templates
                    .entry(mname)
                    .or_default()
                    .push(FuncTemplateDef {
                        namespace: self.current_ns.clone(),
                        owner_class: Some(qname.to_owned()),
                        decl: func.clone(),
                    });
                continue;
            }
            let (mname, op_kind, is_ctor, is_dtor) = match &func.name {
                FuncName::Ident(n) => (n.clone(), None, false, false),
                FuncName::Constructor(_) => ("__ctor".to_owned(), None, true, false),
                FuncName::Destructor(_) => ("__dtor".to_owned(), None, false, true),
                FuncName::Operator(op) => (format!("operator{op:?}"), Some(*op), false, false),
                FuncName::Conversion(ty) => {
                    let rt = self.resolve_type(ty);
                    (format!("operator {}", rt.display()), None, false, false)
                }
            };
            if is_ctor {
                has_user_ctor = true;
            }
            if is_dtor {
                has_user_dtor = true;
            }

            let mut param_types = Vec::with_capacity(func.params.len());
            let mut min_args = 0;
            for (idx, p) in func.params.iter().enumerate() {
                param_types.push(self.resolve_type(&p.ty));
                if p.default.is_none() {
                    min_args = idx + 1;
                }
            }
            let ret_type = if is_ctor || is_dtor {
                CppType::Void
            } else {
                func.return_type
                    .as_ref()
                    .map(|t| self.resolve_type(t))
                    .unwrap_or(CppType::Void)
            };
            let full_mname = format!("{qname}::{mname}");
            let mangled = mangle_function(
                &full_mname,
                &param_types,
                func.is_const,
                false,
                false,
                self.file,
            );
            let ps_disp: Vec<String> = param_types.iter().map(CppType::display).collect();
            let display_sig = if is_ctor {
                format!("{}({})", cd.name, ps_disp.join(", "))
            } else if is_dtor {
                format!("~{}()", cd.name)
            } else {
                format!(
                    "{} {}::{}({}){}",
                    ret_type.display(),
                    cd.name,
                    mname,
                    ps_disp.join(", "),
                    if func.is_const { " const" } else { "" }
                )
            };

            // Virtual / override / final resolution against primary + secondary base vtables
            let mut vtable_slot: Option<usize> = None;
            let mut matched_base_virtual = false;
            let mut is_virtual = func.is_virtual || func.is_pure_virtual;

            // Check primary vtable
            for slot in &mut vtable {
                let matches = if is_dtor {
                    slot.is_dtor
                } else {
                    !slot.is_dtor
                        && slot.method_name == mname
                        && slot.param_types == param_types
                        && slot.is_const == func.is_const
                };
                if matches {
                    matched_base_virtual = true;
                    is_virtual = true;
                    if slot.is_final {
                        self.emit_error_with_related(
                            "E-CPP-FINAL-OVERRIDE",
                            func.name_span.clone(),
                            format!(
                                "cannot override `final` virtual method '{}'",
                                slot.method_name
                            ),
                            "remove `final` from the base method or do not override it",
                            vec![RelatedSpan::new(
                                self.file.to_owned(),
                                slot.decl_span.start,
                                slot.decl_span.end,
                                "base `final` method declared here",
                            )],
                        );
                    }
                    if !func.is_pure_virtual {
                        slot.impl_mangled = Some(mangled.clone());
                    }
                    if func.is_final {
                        slot.is_final = true;
                    }
                    vtable_slot = Some(slot.slot_idx);
                    break;
                }
            }

            // Also update secondary base subobject vtables (for multiple interface inheritance!)
            for base in bases.iter_mut().skip(1) {
                for slot in &mut base.vtable_slots {
                    let matches = if is_dtor {
                        slot.is_dtor
                    } else {
                        !slot.is_dtor
                            && slot.method_name == mname
                            && slot.param_types == param_types
                            && slot.is_const == func.is_const
                    };
                    if matches {
                        matched_base_virtual = true;
                        is_virtual = true;
                        if slot.is_final {
                            self.emit_error_with_related(
                                "E-CPP-FINAL-OVERRIDE",
                                func.name_span.clone(),
                                format!(
                                    "cannot override `final` virtual method '{}'",
                                    slot.method_name
                                ),
                                "remove `final` from the base method or do not override it",
                                vec![RelatedSpan::new(
                                    self.file.to_owned(),
                                    slot.decl_span.start,
                                    slot.decl_span.end,
                                    "base `final` method declared here",
                                )],
                            );
                        }
                        if !func.is_pure_virtual {
                            slot.impl_mangled = Some(mangled.clone());
                        }
                        if func.is_final {
                            slot.is_final = true;
                        }
                    }
                }
            }

            // Check `override` mismatch!
            if func.is_override && !matched_base_virtual {
                let mut rels = Vec::new();
                for slot in &vtable {
                    if slot.method_name == mname {
                        let bps: Vec<String> =
                            slot.param_types.iter().map(CppType::display).collect();
                        rels.push(RelatedSpan::new(
                            self.file.to_owned(),
                            slot.decl_span.start,
                            slot.decl_span.end,
                            format!(
                                "base virtual candidate: {}::{}({}){}",
                                slot.defining_class,
                                slot.method_name,
                                bps.join(", "),
                                if slot.is_const { " const" } else { "" }
                            ),
                        ));
                    }
                }
                self.emit_error_with_related(
                    "E-CPP-OVERRIDE-MISMATCH",
                    func.name_span.clone(),
                    format!(
                        "method '{}' marked `override` does not override any base virtual method",
                        mname
                    ),
                    "match the base virtual method's parameter types and const qualifier",
                    rels,
                );
            }

            // New virtual slot if virtual and not already overriding a primary slot
            if is_virtual && vtable_slot.is_none() && !is_ctor {
                let sidx = vtable.len();
                vtable.push(VTableSlot {
                    slot_idx: sidx,
                    method_name: mname.clone(),
                    is_dtor,
                    param_types: param_types.clone(),
                    ret_type: ret_type.clone(),
                    is_const: func.is_const,
                    defining_class: qname.to_owned(),
                    impl_mangled: if func.is_pure_virtual {
                        None
                    } else {
                        Some(mangled.clone())
                    },
                    is_final: func.is_final,
                    decl_span: func.name_span.clone(),
                });
                vtable_slot = Some(sidx);
            }

            if is_dtor {
                dtor_mangled = Some(mangled.clone());
            }

            let midx = methods.len();
            let has_body = matches!(func.body, FuncBody::Block(_) | FuncBody::Defaulted);
            methods.push(MethodInfo {
                name: mname,
                op_kind,
                is_ctor,
                is_dtor,
                is_static: func.is_static,
                is_const: func.is_const,
                is_virtual,
                is_pure_virtual: func.is_pure_virtual,
                is_final: func.is_final,
                is_deleted: matches!(func.body, FuncBody::Deleted),
                is_defaulted: matches!(func.body, FuncBody::Defaulted),
                is_explicit: func.is_explicit,
                is_inline: func.is_inline,
                access: *access,
                params: param_types,
                min_args,
                default_args: Vec::new(),
                ret_type,
                mangled: mangled.clone(),
                display_sig,
                vtable_slot,
                owner_class: qname.to_owned(),
                span: func.span.clone(),
            });

            if has_body {
                self.pending_method_bodies.push(PendingMethodBody {
                    class_name: qname.to_owned(),
                    method_idx: midx,
                    decl: func.clone(),
                    namespace: self.current_ns.clone(),
                    tsubst: tsubst.clone(),
                });
            }
        }

        // Determine abstract methods (any primary or secondary vtable slot still None!)
        let mut abstract_methods = Vec::new();
        for slot in &vtable {
            if slot.impl_mangled.is_none() {
                abstract_methods.push((
                    format!("{}::{}", slot.defining_class, slot.method_name),
                    slot.decl_span.clone(),
                ));
            }
        }
        for base in bases.iter().skip(1) {
            for slot in &base.vtable_slots {
                if slot.impl_mangled.is_none() {
                    abstract_methods.push((
                        format!("{}::{}", slot.defining_class, slot.method_name),
                        slot.decl_span.clone(),
                    ));
                }
            }
        }

        // Check if destructor is needed (user dtor, base needs dtor, or field needs dtor)
        let any_base_dtor = bases.iter().any(|b| {
            self.classes
                .get(&b.base_class)
                .is_some_and(|bi| bi.needs_dtor)
        });
        let any_field_dtor = fields.iter().any(|f| self.type_needs_dtor(&f.ty));
        let needs_dtor = has_user_dtor || any_base_dtor || any_field_dtor;
        if needs_dtor && dtor_mangled.is_none() {
            let synth_mangled = mangle_function(
                &format!("{qname}::__dtor"),
                &[],
                false,
                false,
                false,
                self.file,
            );
            dtor_mangled = Some(synth_mangled.clone());
            // Update virtual dtor slot in vtable if base had virtual dtor!
            let mut vslot = None;
            for slot in &mut vtable {
                if slot.is_dtor {
                    slot.impl_mangled = Some(synth_mangled.clone());
                    vslot = Some(slot.slot_idx);
                }
            }
            let midx = methods.len();
            methods.push(MethodInfo {
                name: "__dtor".to_owned(),
                op_kind: None,
                is_ctor: false,
                is_dtor: true,
                is_static: false,
                is_const: false,
                is_virtual: vslot.is_some(),
                is_pure_virtual: false,
                is_final: false,
                is_deleted: false,
                is_defaulted: true,
                is_explicit: false,
                is_inline: true,
                access: Access::Public,
                params: Vec::new(),
                min_args: 0,
                default_args: Vec::new(),
                ret_type: CppType::Void,
                mangled: synth_mangled,
                display_sig: format!("~{}()", cd.name),
                vtable_slot: vslot,
                owner_class: qname.to_owned(),
                span: cd.span.clone(),
            });
            self.pending_method_bodies.push(PendingMethodBody {
                class_name: qname.to_owned(),
                method_idx: midx,
                decl: FuncDecl {
                    template_params: Vec::new(),
                    qualifier_path: Vec::new(),
                    name: FuncName::Destructor(cd.name.clone()),
                    return_type: None,
                    params: Vec::new(),
                    is_const: false,
                    is_virtual: vslot.is_some(),
                    is_override: false,
                    is_final: false,
                    is_pure_virtual: false,
                    is_static: false,
                    is_inline: true,
                    is_constexpr: false,
                    is_explicit: false,
                    is_noexcept: true,
                    is_extern_c: false,
                    ctor_inits: Vec::new(),
                    body: FuncBody::Defaulted,
                    name_span: cd.name_span.clone(),
                    span: cd.span.clone(),
                },
                namespace: self.current_ns.clone(),
                tsubst: tsubst.clone(),
            });
        }

        // Synthesize default constructor if no user ctor declared
        if !has_user_ctor {
            let synth_ctor_mangled = mangle_function(
                &format!("{qname}::__ctor"),
                &[],
                false,
                false,
                false,
                self.file,
            );
            let midx = methods.len();
            methods.push(MethodInfo {
                name: "__ctor".to_owned(),
                op_kind: None,
                is_ctor: true,
                is_dtor: false,
                is_static: false,
                is_const: false,
                is_virtual: false,
                is_pure_virtual: false,
                is_final: false,
                is_deleted: false,
                is_defaulted: true,
                is_explicit: false,
                is_inline: true,
                access: Access::Public,
                params: Vec::new(),
                min_args: 0,
                default_args: Vec::new(),
                ret_type: CppType::Void,
                mangled: synth_ctor_mangled,
                display_sig: format!("{}()", cd.name),
                vtable_slot: None,
                owner_class: qname.to_owned(),
                span: cd.span.clone(),
            });
            self.pending_method_bodies.push(PendingMethodBody {
                class_name: qname.to_owned(),
                method_idx: midx,
                decl: FuncDecl {
                    template_params: Vec::new(),
                    qualifier_path: Vec::new(),
                    name: FuncName::Constructor(cd.name.clone()),
                    return_type: None,
                    params: Vec::new(),
                    is_const: false,
                    is_virtual: false,
                    is_override: false,
                    is_final: false,
                    is_pure_virtual: false,
                    is_static: false,
                    is_inline: true,
                    is_constexpr: false,
                    is_explicit: false,
                    is_noexcept: false,
                    is_extern_c: false,
                    ctor_inits: Vec::new(),
                    body: FuncBody::Defaulted,
                    name_span: cd.name_span.clone(),
                    span: cd.span.clone(),
                },
                namespace: self.current_ns.clone(),
                tsubst: tsubst.clone(),
            });
        }

        self.classes.insert(
            qname.to_owned(),
            ClassInfo {
                qualified_name: qname.to_owned(),
                is_final: cd.is_final,
                is_complete: true,
                stl_kind: None,
                bases,
                all_ancestors,
                fields,
                methods,
                friends,
                is_polymorphic,
                has_own_vptr,
                vtable,
                needs_dtor,
                dtor_mangled,
                abstract_methods,
                span: cd.span.clone(),
            },
        );

        // Evaluate default field initializers now that class fields are registered
        for m in &cd.members {
            if let ClassMember::Field { decl, .. } = m {
                if !decl.is_static {
                    if let Some(ref init) = decl.init {
                        let expr_opt = match init {
                            VarInit::Assign(e) => Some(e.clone()),
                            VarInit::Brace(es) | VarInit::Direct(es) if es.len() == 1 => {
                                Some(es[0].clone())
                            }
                            _ => None,
                        };
                        if let Some(expr) = expr_opt {
                            let ce = self.check_standalone_expr(&expr);
                            if let Some(ci) = self.classes.get_mut(qname) {
                                if let Some(fi) = ci.fields.iter_mut().find(|f| f.name == decl.name)
                                {
                                    fi.default_init = Some(ce);
                                }
                            }
                        }
                    }
                }
            }
        }

        self.current_class = prev_class;
        self.current_tsubst = prev_tsubst;
    }
}

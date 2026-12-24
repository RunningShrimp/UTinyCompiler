use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Allocate and register a local that needs no cell. Returns whether the
    /// local is live: false when it was bound as poisoned instead.
    pub(super) fn declare_plain_local(
        &mut self,
        name: String,
        ty: C11Type,
        quals: Qualifiers,
        span: Range<usize>,
        is_static_local: bool,
        is_constexpr_local: bool,
    ) -> C11Result<bool> {
        // R2-02 rework: mutable static scalars also need program-lifetime
        // storage; route them through the cell path, which binds a unique
        // GlobalCell instead of a fresh per-call stack slot. Static const
        // scalars keep the plain value-semantics path (their initializer is
        // a constant expression, so per-call replay is idempotent).
        if is_static_local && !quals.is_const {
            return self.declare_cell_local(name, ty, quals, span, true);
        }
        let mut registered = false;
        let slot = if is_static_local {
            self.alloc_persistent_slot(&ty, span.clone())?
        } else {
            self.alloc_local_slot(&ty, span.clone())?
        };
        let mut poisoned_fp: Option<Option<String>> = None;
        let mut decl_origins: Vec<ValueOrigin> = Vec::new();
        let mut has_init = false;
        let mut init_is_null = false;
        let mut null_sp: Option<Range<usize>> = None;
        let mut init_fact = ValueFact::Unknown;
        let mut early_registered = false;
        if self.consume_sym("=") {
            has_init = true;
            // C11 6.2.1p7: the declarator is in scope at the end of its own
            // declarator, so `typeof(self)` in the initializer sees this local
            // (modpost `__get_unaligned_t`: `(typeof(__pptr))(ptr)`).
            let mirrored_parse = self.mirror_pending_type(&name, &ty);
            let init = self.parse_initializer();
            self.restore_pending_type(&name, mirrored_parse);
            let init = init?;
            if is_constexpr_local {
                let is_const_ok = match &init {
                    InitItem::Expr(e) => {
                        e.const_int_value(self.env).is_some() || matches!(e, Expr::FloatLit(..))
                    }
                    _ => true,
                };
                if !is_const_ok {
                    return Err(c11_error(
                        self.file,
                        span.clone(),
                        "E-C23-CONSTEXPR",
                        "type_check",
                        "constexpr local initializer must be a compile-time constant expression",
                    ));
                }
                if let InitItem::Expr(e) = &init {
                    if let Some(cv) = e.const_int_value(self.env) {
                        self.env
                            .constexpr_vals
                            .insert(name.clone(), (ty.clone(), cv));
                    }
                }
            }
            if let InitItem::Expr(ref e) = init {
                if matches!(ty, C11Type::Pointer { .. }) && self.is_null_ptr_const(e) {
                    init_is_null = true;
                    null_sp = Some(e.span());
                }
            }
            // C11 6.2.1p7: the declarator is in scope from the end of its
            // declarator, so an initializer may take the address of the
            // object being declared (`LIST_HEAD(sync_list)` expands to
            // `{ &(sync_list), &(sync_list) }`). Bind it before lowering the
            // initializer; the final init/null state is installed below.
            self.register_local(
                name.clone(),
                slot,
                ty.clone(),
                quals,
                false,
                is_static_local,
                InitState::Uninitialized,
                false,
                None,
                span.clone(),
            )?;
            early_registered = true;
            let mirrored = self.mirror_pending_type(&name, &ty);
            let lowered = self.lower_initializer(&init, &ty, &span);
            self.restore_pending_type(&name, mirrored);
            match lowered {
                Ok(()) => {
                    if let Some(root) = self.last_poison_root.clone() {
                        self.poison_local_symbol(&name, &root);
                        poisoned_fp = Some(Some(root));
                    } else if let InitItem::Expr(ref e) = init {
                        if !self.in_dead_state() {
                            self.record_flag_implication(&name, e);
                            init_fact = self.assigned_value_fact(&name, e, &ty);
                        }
                    }
                }
                Err(mut err) if self.in_recovery_mode() => {
                    if err.anchor.is_none() {
                        err.anchor = Some(format!("fn:{}/var:{name}", self.function));
                    }
                    err.related.push(
                        RelatedSpan::new(self.file, span.start, span.end, "variable declared here")
                            .with_kind("declaration"),
                    );
                    let fp = self.push_diag(err);
                    self.poison_local_symbol(&name, &fp);
                    poisoned_fp = Some(Some(fp));
                }
                Err(mut err) => {
                    if err.anchor.is_none() {
                        err.anchor = Some(format!("fn:{}/var:{name}", self.function));
                    }
                    return Err(err);
                }
            }
            if poisoned_fp.is_none() && !self.in_dead_state() {
                decl_origins = self.declaration_origins(&name, &ty, &init, init_is_null);
            }
        } else {
            if is_constexpr_local {
                return Err(c11_error(
                    self.file,
                    span.clone(),
                    "E-C23-CONSTEXPR",
                    "type_check",
                    "constexpr local declaration requires a constant initializer",
                ));
            }
            let ir_ty = self.env.intern_ir(&ty);
            self.emit(InstructionV2::ZeroInit(ir_ty));
        }
        if let Some(root) = poisoned_fp {
            self.bind_poisoned_local(name, span, root);
        } else {
            self.emit(InstructionV2::StoreLocal(slot));
            let is_agg = matches!(
                ty,
                C11Type::Array(..) | C11Type::Struct(_) | C11Type::Union(_)
            );
            let init_state = if has_init || is_static_local || is_agg {
                InitState::Initialized
            } else {
                InitState::Uninitialized
            };
            registered = true;
            if early_registered {
                if !self.in_dead_state()
                    && let Some(loc) = self.find_local_mut(&name)
                {
                    loc.init = init_state;
                    loc.definitely_null = init_is_null;
                    loc.null_assign_span = null_sp;
                    loc.value_fact = if init_state == InitState::Initialized {
                        init_fact
                    } else {
                        ValueFact::Unknown
                    };
                    loc.origins = std::mem::take(&mut decl_origins);
                }
            } else {
                self.register_local(
                    name.clone(),
                    slot,
                    ty,
                    quals,
                    false,
                    is_static_local,
                    init_state,
                    init_is_null,
                    null_sp,
                    span,
                )?;
                if !self.in_dead_state()
                    && let Some(loc) = self.find_local_mut(&name)
                {
                    loc.origins = std::mem::take(&mut decl_origins);
                }
            }
        }
        Ok(registered)
    }
}

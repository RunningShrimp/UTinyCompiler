use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Allocate and register a local that needs a cell (it is addressed, or it
    /// holds a union or array). Returns whether the local is live: false when
    /// it was bound as poisoned instead of being registered.
    pub(super) fn declare_cell_local(
        &mut self,
        name: String,
        ty: C11Type,
        quals: Qualifiers,
        span: Range<usize>,
        is_static_local: bool,
    ) -> C11Result<bool> {
        let mut registered = false;
        let cell_ptr_ty = C11Type::Pointer {
            target: Box::new(ty.clone()),
            quals: Qualifiers::default(),
        };
        let cell_ptr_ir = self.env.intern_ir(&cell_ptr_ty);
        let slot = if is_static_local {
            self.alloc_persistent_slot(&cell_ptr_ty, span.clone())?
        } else {
            self.alloc_local_slot(&cell_ptr_ty, span.clone())?
        };
        if is_static_local && quals.is_const {
            self.emit(InstructionV2::HeapAllocAt {
                ptr_ty: cell_ptr_ir,
                count_on_stack: false,
                source: self.span(&span),
            });
        } else if is_static_local {
            // R2-02 rework: a mutable static local gets unique
            // program-lifetime storage. GlobalCell is zero-filled on
            // first reference and shared across calls, so the variable keeps
            // its value between invocations (cJSON `static char
            // version[15]`). The name embeds the enclosing function to avoid
            // collisions between static locals of different functions.
            // Initializers on mutable static locals are handled below by
            // declare_static_local_with_init (W4-B2 B1): the store becomes a
            // one-shot guarded sequence instead of a per-call replay.
            let unique_name = format!("__utiny_sl_{}_{}", self.function, name);
            self.emit(InstructionV2::GlobalCell {
                name: unique_name,
                ptr_ty: cell_ptr_ir,
                source: self.span(&span),
            });
        } else {
            self.emit(InstructionV2::StackAllocAt {
                ptr_ty: cell_ptr_ir,
                count_on_stack: false,
                readonly: false,
                source: self.span(&span),
            });
        }
        self.emit(InstructionV2::StoreLocal(slot));
        let mut poisoned_fp: Option<Option<String>> = None;
        let mut has_init = false;
        let mut init_is_null = false;
        let mut null_sp: Option<Range<usize>> = None;
        let mut init_fact = ValueFact::Unknown;
        let mut early_registered = false;
        if self.consume_sym("=") {
            has_init = true;
            let init = self.parse_initializer()?;
            if let InitItem::Expr(ref e) = init {
                if matches!(ty, C11Type::Pointer { .. }) && self.is_null_ptr_const(e) {
                    init_is_null = true;
                    null_sp = Some(e.span());
                }
            }
            // C11 6.2.1p7: the local is in scope in its own initializer
            // (kernel `LIST_HEAD(sync_list)` takes `&sync_list`). The cell
            // pointer slot is already initialized above; install the local
            // now and finalize its init/null state after the store.
            self.register_local(
                name.clone(),
                slot,
                ty.clone(),
                quals,
                true,
                is_static_local,
                InitState::Uninitialized,
                false,
                None,
                span.clone(),
            )?;
            early_registered = true;
            if is_static_local && !quals.is_const {
                // W4-B2 B1 (ISO C11 6.2.4p4): the initializer of a mutable
                // static local must run exactly once — a per-call replay
                // would discard mutations made by earlier calls. The shared
                // GlobalCell above gives program-lifetime storage;
                // declare_static_local_with_init wraps the store in a
                // one-shot guard sequence and validates the constant
                // expression.
                poisoned_fp = self.declare_static_local_with_init(
                    name.clone(),
                    &init,
                    &ty,
                    quals,
                    span.clone(),
                    slot,
                )?;
            } else {
                let init_slot = self.alloc_slot(&ty, span.clone())?;
                let mirrored = self.mirror_pending_type(&name, &ty);
                let lowered = self.lower_initializer(&init, &ty, &span);
                self.restore_pending_type(&name, mirrored);
                match lowered {
                    Ok(()) => {
                        if let Some(root) = self.last_poison_root.clone() {
                            self.poison_local_symbol(&name, &root);
                            poisoned_fp = Some(Some(root));
                        } else {
                            // r14 card 1: lower the initializer into a temp
                            // first. A branchy initializer (ternary, logical,
                            // statement expression) ends the block, which would
                            // strand a cell pointer pushed before it on the
                            // block's operand stack (E-IR-SHAPE).
                            self.emit(InstructionV2::StoreLocal(init_slot));
                            self.emit(InstructionV2::LoadLocal(slot));
                            self.emit(InstructionV2::LoadLocal(init_slot));
                            self.emit(InstructionV2::StorePtrAt {
                                ptr_ty: cell_ptr_ir,
                                volatile: quals.is_volatile,
                                atomic: quals.is_atomic,
                                source: self.span(&span),
                            });
                            if let InitItem::Expr(ref e) = init {
                                if !self.in_dead_state() {
                                    init_fact = self.assigned_value_fact(&name, e, &ty);
                                }
                            }
                        }
                    }
                    Err(mut err) if self.in_recovery_mode() => {
                        if err.anchor.is_none() {
                            err.anchor = Some(format!("fn:{}/var:{name}", self.function));
                        }
                        err.related.push(
                            RelatedSpan::new(
                                self.file,
                                span.start,
                                span.end,
                                "variable declared here",
                            )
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
            }
        }
        if let Some(root) = poisoned_fp {
            self.bind_poisoned_local(name, span, root);
        } else {
            if quals.is_const {
                self.emit(InstructionV2::LoadLocal(slot));
                self.emit(InstructionV2::MarkReadonly {
                    ptr_ty: cell_ptr_ir,
                });
            }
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
                }
            } else {
                self.register_local(
                    name,
                    slot,
                    ty,
                    quals,
                    true,
                    is_static_local,
                    init_state,
                    init_is_null,
                    null_sp,
                    span,
                )?;
            }
        }
        Ok(registered)
    }
}

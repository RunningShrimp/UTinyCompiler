use super::*;

impl<'a> BodyLowerer<'a, '_, '_> {
    /// Mutable static local with a constant initializer (W4-B2 B1, ISO C11
    /// 6.2.4p4): the object has static storage duration, so its initializer
    /// is applied EXACTLY ONCE and mutations persist across calls — which is
    /// why neither the per-call replay of automatic locals nor the zero-fill
    /// of an uninitialized `GlobalCell` suffices. The shared `GlobalCell`
    /// from `declare_cell_local` provides program-lifetime storage; a second
    /// zero-filled guard cell `__utiny_sl_init_<fn>_<name>` turns the
    /// initializer store into a one-shot sequence on the first call of the
    /// declaring function (re-entrant calls before the sequence completes
    /// re-run a constant, side-effect-free store, so the final value is the
    /// initializer either way).
    /// Returns the poison fingerprint state for the declaration (`None` when
    /// the local stays live), mirroring `declare_cell_local`'s recovery
    /// contract.
    pub(super) fn declare_static_local_with_init(
        &mut self,
        name: String,
        init: &InitItem,
        ty: &C11Type,
        quals: Qualifiers,
        span: Range<usize>,
        cell_slot: usize,
    ) -> C11Result<Option<Option<String>>> {
        // C11 6.6/6.7.9p3: initializers of objects with static storage
        // duration must be constant expressions. Non-constant ones get a
        // clear diagnostic instead of a silent miscompilation.
        if !self.is_const_static_initializer(init) {
            let err = c11_error(
                self.file,
                span.clone(),
                "E-C11-STATIC-INIT",
                "type_check",
                format!(
                    "initializer of static local '{name}' is not a compile-time constant expression (C11 6.2.4p4)"
                ),
            );
            if self.in_recovery_mode() {
                let fp = self.push_diag(err);
                self.poison_local_symbol(&name, &fp);
                return Ok(Some(Some(fp)));
            }
            return Err(err);
        }
        let cell_ptr_ty = C11Type::Pointer {
            target: Box::new(ty.clone()),
            quals: Qualifiers::default(),
        };
        let cell_ptr_ir = self.env.intern_ir(&cell_ptr_ty);
        let guard_scalar_ty = C11Type::Int;
        let guard_ptr_ty = C11Type::Pointer {
            target: Box::new(guard_scalar_ty.clone()),
            quals: Qualifiers::default(),
        };
        let guard_ptr_ir = self.env.intern_ir(&guard_ptr_ty);
        let guard_scalar_ir = self.env.intern_ir(&guard_scalar_ty);
        let guard_slot = self.alloc_slot(&guard_ptr_ty, span.clone())?;
        self.emit(InstructionV2::GlobalCell {
            name: format!("__utiny_sl_init_{}_{}", self.function, name),
            ptr_ty: guard_ptr_ir,
            source: self.span(&span),
        });
        self.emit(InstructionV2::StoreLocal(guard_slot));
        // `*guard == 0` → run the one-shot store sequence.
        self.emit(InstructionV2::LoadLocal(guard_slot));
        self.emit(InstructionV2::LoadPtrAt {
            ptr_ty: guard_ptr_ir,
            volatile: false,
            atomic: false,
            source: self.span(&span),
        });
        self.emit(InstructionV2::ConstInt {
            ty: guard_scalar_ir,
            bits: 0,
        });
        self.emit(InstructionV2::CompareAt {
            ty: guard_scalar_ir,
            op: CompareOpV2::Eq,
            source: self.span(&span),
        });
        let init_blk = self.new_block();
        let done_blk = self.new_block();
        self.end(TerminatorV2::Branch {
            if_true: init_blk,
            if_false: done_blk,
        });
        self.current = Some(init_blk);
        self.emit(InstructionV2::LoadLocal(cell_slot));
        let mirrored = self.mirror_pending_type(&name, ty);
        let lowered = self.lower_initializer(init, ty, &span);
        self.restore_pending_type(&name, mirrored);
        match lowered {
            Ok(()) => {
                self.emit(InstructionV2::StorePtrAt {
                    ptr_ty: cell_ptr_ir,
                    volatile: quals.is_volatile,
                    atomic: quals.is_atomic,
                    source: self.span(&span),
                });
                self.emit(InstructionV2::LoadLocal(guard_slot));
                self.emit(InstructionV2::ConstInt {
                    ty: guard_scalar_ir,
                    bits: 1,
                });
                self.emit(InstructionV2::StorePtrAt {
                    ptr_ty: guard_ptr_ir,
                    volatile: false,
                    atomic: false,
                    source: self.span(&span),
                });
                self.end(TerminatorV2::Jump { target: done_blk });
                self.current = Some(done_blk);
                if let Some(root) = self.last_poison_root.clone() {
                    self.poison_local_symbol(&name, &root);
                    Ok(Some(Some(root)))
                } else {
                    Ok(None)
                }
            }
            Err(mut err) if self.in_recovery_mode() => {
                self.end(TerminatorV2::Jump { target: done_blk });
                self.current = Some(done_blk);
                if err.anchor.is_none() {
                    err.anchor = Some(format!("fn:{}/var:{name}", self.function));
                }
                err.related.push(
                    RelatedSpan::new(self.file, span.start, span.end, "variable declared here")
                        .with_kind("declaration"),
                );
                let fp = self.push_diag(err);
                self.poison_local_symbol(&name, &fp);
                Ok(Some(Some(fp)))
            }
            Err(mut err) => {
                if err.anchor.is_none() {
                    err.anchor = Some(format!("fn:{}/var:{name}", self.function));
                }
                Err(err)
            }
        }
    }

    /// C11 6.6 constant-expression check for a static local initializer:
    /// arithmetic/`sizeof`/`alignof` constants, string literals, null
    /// pointer constants, enum constants, address constants (`&lvalue`
    /// rooted at a file-scope object, global array/function decay, constant
    /// offset arithmetic on those), casts of those, and list initializers
    /// whose every element qualifies. Anything with a side effect or a
    /// runtime read (scalar global reads, function calls, `*p`, non-constant
    /// subscripts) is rejected.
    pub(super) fn is_const_static_initializer(&mut self, init: &InitItem) -> bool {
        match init {
            InitItem::Expr(e) => self.const_expr_kind(e).is_some(),
            InitItem::List(items, _) => items
                .iter()
                .all(|(_, item)| self.is_const_static_initializer(item)),
        }
    }

    /// `Some(())` for an arithmetic constant expression or an address
    /// constant, `None` otherwise.
    fn const_expr_kind(&mut self, e: &Expr) -> Option<()> {
        match e {
            // K-11-F (2026-12-18): a GNU bit-count builtin with a single
            // literal operand is an arithmetic constant expression here
            // too: the shared W5-F table folds it and the body lowering
            // emits the folded `int`. `clz(0)`/`ctz(0)` (undefined in C)
            // stay rejected in constant contexts, like clang.
            Expr::Call(callee, args, _) => match callee.as_ref() {
                Expr::Var(name, _) if args.len() == 1 => match args.first() {
                    Some(Expr::IntLit(_, value, _)) => {
                        crate::c11::parse_const_unary_fn::fold_literal_bitop(name, *value)
                            .is_some()
                            .then_some(())
                    }
                    _ => None,
                },
                _ => None,
            },
            Expr::IntLit(..)
            | Expr::FloatLit(..)
            | Expr::BoolLit(..)
            | Expr::StringLit(..)
            | Expr::Null(..)
            | Expr::Nullptr(..) => Some(()),
            Expr::SizeofType(..) | Expr::AlignofType(..) => e.const_int_value(self.env).map(|_| ()),
            // `sizeof(expr)` / `alignof`-style operands: sizes of any
            // operand whose type and length are fully static (ARRAY_SIZE
            // macro in video-vga.c's `static int mode_count[]`).
            Expr::SizeofValue(inner, sp) => self.eval_sizeof_expr(inner, sp).ok().map(|_| ()),
            Expr::AlignofValue(inner, sp) => self.eval_alignof_expr(inner, sp).ok().map(|_| ()),
            // Enum constants are integer constant expressions (C11 6.6p8).
            Expr::Var(vname, _) => {
                if self
                    .env
                    .enums
                    .iter()
                    .any(|ed| ed.variants.iter().any(|(vn, _)| vn == vname))
                {
                    return Some(());
                }
                // Address constant: decay of a file-scope array or a
                // function designator. A scalar global read is NOT a
                // constant expression (C11 6.6) — `static long c = gv;`
                // must stay rejected.
                (self.is_static_aggregate_global(vname)
                    || self.visible.contains_key(vname.as_str())
                    || self.symbols.indices.contains_key(vname.as_str()))
                .then_some(())
            }
            Expr::AddrOf(inner, _) => {
                // `&lvalue` rooted at a file-scope object: `&global`,
                // `&global.field`, `&global[i]` with a constant subscript.
                let mut root = inner.as_ref();
                loop {
                    match root {
                        Expr::Index(base, idx, _) => {
                            self.const_int_value_with_sizeof(idx)?;
                            root = base;
                        }
                        Expr::Field(base, _, _) | Expr::Arrow(base, _, _) => root = base,
                        Expr::Var(vname, _) => {
                            break (self.is_static_aggregate_global(vname)
                                || self.is_scalar_global(vname)
                                || self
                                    .find_local(vname)
                                    .is_some_and(|l| l.is_static_or_global))
                            .then_some(());
                        }
                        _ => break None,
                    }
                }
            }
            Expr::Cast(_, inner, _) => self.const_expr_kind(inner),
            Expr::Unary(_, inner, _) => self.const_expr_kind(inner),
            Expr::Binary(op, l, r, _) => {
                if self.const_expr_kind(l).is_none() || self.const_expr_kind(r).is_none() {
                    return None;
                }
                if matches!(op, BinOp::Add | BinOp::Sub) {
                    // Integer arithmetic or pointer ± constant offset
                    // (`base + 1` address constants in video-vga.c's
                    // `static struct mode_info *mode_lists[]`).
                    Some(())
                } else {
                    self.const_int_value_with_sizeof(e).map(|_| ())
                }
            }
            Expr::CompoundLiteral(_, item, _) => {
                self.is_const_static_initializer(item).then_some(())
            }
            Expr::Ternary(c, t, f, _) => {
                self.const_int_value_with_sizeof(c)?;
                self.const_expr_kind(t)?;
                self.const_expr_kind(f)
            }
            Expr::CondOmitted(a, b, _) => {
                self.const_int_value_with_sizeof(a)?;
                self.const_expr_kind(b)
            }
            _ => None,
        }
    }

    /// Whether `name` is a file-scope variable of array or function type
    /// (array decay / function designator yield address constants).
    fn is_static_aggregate_global(&self, name: &str) -> bool {
        self.symbols.globals.iter().any(|gv| {
            gv.name == name && matches!(gv.ty, C11Type::Array(..) | C11Type::FuncPtr { .. })
        })
    }

    fn is_scalar_global(&self, name: &str) -> bool {
        self.symbols.globals.iter().any(|gv| gv.name == name)
    }
}

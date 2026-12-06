use super::*;

impl<'u> Lowerer<'u> {
    pub(super) fn lower_stl_unique_ptr(
        &mut self,
        fb: &mut FnBuilder,
        op: &StlCallOp,
        args: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        match op {
            StlCallOp::UniqueNull(inner) => {
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::ConstNull(pt));
            }
            StlCallOp::UniqueMake(inner, dtor) => {
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::HeapAllocAt {
                    ptr_ty: pt,
                    count_on_stack: false,
                    source: self.sp(),
                });
                let slot = fb.alloc_local(pt);
                fb.emit(InstructionV2::Local(slot, pt));
                fb.emit(InstructionV2::StoreLocal(slot));
                // Construct with args (ctor call or direct value)
                if let CppType::Class(cn) = inner {
                    if self.unit.classes.contains_key(cn) {
                        let ctor = if args.is_empty() {
                            self.default_ctor(cn)
                        } else {
                            None
                        };
                        if let Some(cm) = ctor {
                            fb.emit(InstructionV2::LoadLocal(slot));
                            self.lower_call_args(fb, &cm, args, bag);
                            match self.call_target(&cm) {
                                CallTarget::Direct(idx) => {
                                    fb.emit(InstructionV2::CallDirect { function: idx })
                                }
                                CallTarget::Extern(idx) => {
                                    fb.emit(InstructionV2::CallExtern { import_idx: idx })
                                }
                            }
                        } else if !args.is_empty() {
                            // try ctor with args
                            let ctor_name = self.find_ctor_mangled(cn, args.len());
                            fb.emit(InstructionV2::LoadLocal(slot));
                            if let Some(cm) = &ctor_name {
                                self.lower_call_args(fb, cm, args, bag);
                            } else {
                                for a in args {
                                    self.lower_expr(fb, a, bag);
                                }
                            }
                            if let Some(cm) = ctor_name {
                                match self.call_target(&cm) {
                                    CallTarget::Direct(idx) => {
                                        fb.emit(InstructionV2::CallDirect { function: idx })
                                    }
                                    CallTarget::Extern(idx) => {
                                        fb.emit(InstructionV2::CallExtern { import_idx: idx })
                                    }
                                }
                            }
                        }
                        self.emit_vptr_setup_for_var(fb, cn, slot);
                    } else if !args.is_empty() {
                        fb.emit(InstructionV2::LoadLocal(slot));
                        self.lower_expr(fb, &args[0], bag);
                        fb.emit(InstructionV2::StorePtrAt {
                            ptr_ty: pt,
                            volatile: false,
                            atomic: false,
                            source: self.sp(),
                        });
                    }
                } else if !args.is_empty() {
                    fb.emit(InstructionV2::LoadLocal(slot));
                    self.lower_expr(fb, &args[0], bag);
                    fb.emit(InstructionV2::StorePtrAt {
                        ptr_ty: pt,
                        volatile: false,
                        atomic: false,
                        source: self.sp(),
                    });
                }
                let _ = dtor;
                fb.emit(InstructionV2::LoadLocal(slot));
            }
            StlCallOp::UniqueGet(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let _ = inner;
            }
            StlCallOp::UniqueDeref(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::LoadPtrAt {
                    ptr_ty: pt,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
            StlCallOp::UniqueRelease(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let _ = inner;
            }
            StlCallOp::UniqueReset(inner, _) => {
                self.lower_expr(fb, &args[0], bag);
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let tmp = fb.alloc_local(pt);
                fb.emit(InstructionV2::Local(tmp, pt));
                fb.emit(InstructionV2::StoreLocal(tmp));
                fb.emit(InstructionV2::ConstNull(pt));
                self.lower_store(fb, &args[0], bag);
                fb.emit(InstructionV2::LoadLocal(tmp));
            }
            StlCallOp::UniqueBool(inner) => {
                self.lower_expr(fb, &args[0], bag);
                let it = self.ty(inner);
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                fb.emit(InstructionV2::ConstNull(pt));
                fb.emit(InstructionV2::CompareAt {
                    ty: pt,
                    op: CompareOpV2::Ne,
                    source: self.sp(),
                });
            }
            StlCallOp::UniqueUpcast {
                from_elem,
                to_elem,
                base_field_path,
            } => {
                self.lower_expr(fb, &args[0], bag);
                let mut cur = match from_elem {
                    CppType::Class(n) => n.clone(),
                    _ => return,
                };
                for fidx in base_field_path {
                    let cur_ir = self.ty(&CppType::Class(cur.clone()));
                    let cp = self.table.intern(TypeKind::Pointer {
                        target: cur_ir,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    let next = self
                        .unit
                        .classes
                        .get(&cur)
                        .and_then(|c| c.bases.iter().find(|b| b.field_idx == *fidx))
                        .map(|b| b.base_class.clone())
                        .unwrap_or_else(|| match to_elem {
                            CppType::Class(n) => n.clone(),
                            _ => cur.clone(),
                        });
                    let next_ir = self.ty(&CppType::Class(next.clone()));
                    let out = self.table.intern(TypeKind::Pointer {
                        target: next_ir,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    fb.emit(InstructionV2::FieldPtr {
                        ptr_ty: cp,
                        field_idx: *fidx,
                        out_ptr_ty: out,
                    });
                    cur = next;
                }
            }
            _ => unreachable!("unique_ptr STL operations are dispatched from lower_stl_op"),
        }
    }
}

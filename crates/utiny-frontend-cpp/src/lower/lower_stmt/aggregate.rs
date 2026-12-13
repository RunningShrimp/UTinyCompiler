use super::*;
use crate::types::CheckedVarDecl;

impl<'u> Lowerer<'u> {
    pub(super) fn lower_var_init_aggregate(
        &mut self,
        fb: &mut FnBuilder,
        pt: TypeId,
        slot: usize,
        vd: &CheckedVarDecl,
        elems: &[CheckedExpr],
        bag: &mut DiagnosticBag,
    ) {
        // Struct aggregate: per-field store (array fields get
        // element-wise stores; arrays are never stack values).
        // std::array lowers to a plain IR array: element-wise.
        let struct_ci = match &vd.ty {
            CppType::Class(cn) => self
                .unit
                .classes
                .get(cn)
                .filter(|ci| !matches!(ci.stl_kind, Some(StlKind::Array(_, _))))
                .cloned(),
            _ => None,
        };
        if let Some(ci) = struct_ci {
            let struct_ptr = pt;
            for (i, e) in elems.iter().enumerate() {
                let Some(f) = ci.fields.get(i) else { break };
                let fty_ir = self.ty(&f.ty);
                let fptr = self.table.intern(TypeKind::Pointer {
                    target: fty_ir,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                if let CheckedExprKind::InitList(inner) = &e.kind {
                    // Array field: element-wise store
                    if let CppType::Array { elem, .. } = &f.ty {
                        let elem_ir = self.ty(elem);
                        let ep = self.table.intern(TypeKind::Pointer {
                            target: elem_ir,
                            qualifiers: Qualifiers::default(),
                            allow_arithmetic: true,
                        });
                        let i64t = self.table.i64_id();
                        for (j, el) in inner.iter().enumerate() {
                            fb.emit(InstructionV2::LoadLocal(slot));
                            fb.emit(InstructionV2::FieldPtr {
                                ptr_ty: struct_ptr,
                                field_idx: f.field_idx,
                                out_ptr_ty: fptr,
                            });
                            // Decay ptr-to-array to ptr-to-elem
                            fb.emit(InstructionV2::CastAt {
                                from: fptr,
                                to: ep,
                                mode: CastMode::PtrToPtr,
                                source: self.sp(),
                            });
                            fb.emit(InstructionV2::ConstInt {
                                ty: i64t,
                                bits: j as u64,
                            });
                            fb.emit(InstructionV2::PtrAddAt {
                                ptr_ty: ep,
                                source: self.sp(),
                            });
                            self.lower_expr(fb, el, bag);
                            fb.emit(InstructionV2::StorePtrAt {
                                ptr_ty: ep,
                                volatile: false,
                                atomic: false,
                                source: self.sp(),
                            });
                        }
                        continue;
                    }
                }
                fb.emit(InstructionV2::LoadLocal(slot));
                fb.emit(InstructionV2::FieldPtr {
                    ptr_ty: struct_ptr,
                    field_idx: f.field_idx,
                    out_ptr_ty: fptr,
                });
                if f.ty.is_ref() {
                    // Reference member: bind by address (C++ [dcl.init.ref]) —
                    // the member aliases the initializer object, so store the
                    // initializer's address, widening qualifiers if needed
                    // (int* -> const int*).
                    self.lower_addr_of(fb, e, bag);
                    let elem_ir = self.ty(&e.ty.strip_ref().clone());
                    let addr_ty = self.table.intern(TypeKind::Pointer {
                        target: elem_ir,
                        qualifiers: Qualifiers::default(),
                        allow_arithmetic: true,
                    });
                    if addr_ty != fty_ir {
                        fb.emit(InstructionV2::CastAt {
                            from: addr_ty,
                            to: fty_ir,
                            mode: CastMode::PtrToPtr,
                            source: self.sp(),
                        });
                    }
                } else {
                    self.lower_expr(fb, e, bag);
                }
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: fptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
        } else {
            // C array / std::array aggregate init: element-wise
            // store (decay ptr-to-array to ptr-to-elem first).
            for (i, e) in elems.iter().enumerate() {
                let elem_ty = self.ty(&e.ty);
                let elem_ptr = self.table.intern(TypeKind::Pointer {
                    target: elem_ty,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let i64t = self.table.i64_id();
                fb.emit(InstructionV2::LoadLocal(slot));
                fb.emit(InstructionV2::CastAt {
                    from: pt,
                    to: elem_ptr,
                    mode: CastMode::PtrToPtr,
                    source: self.sp(),
                });
                fb.emit(InstructionV2::ConstInt {
                    ty: i64t,
                    bits: i as u64,
                });
                fb.emit(InstructionV2::PtrAddAt {
                    ptr_ty: elem_ptr,
                    source: self.sp(),
                });
                self.lower_expr(fb, e, bag);
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: elem_ptr,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            }
        }
    }

    pub(super) fn lower_var_default_init(
        &mut self,
        fb: &mut FnBuilder,
        pt: TypeId,
        slot: usize,
        vd: &CheckedVarDecl,
        _bag: &mut DiagnosticBag,
    ) {
        // Default init for class types: call default ctor if any
        if let CppType::Class(cn) = &vd.ty {
            // STL value types need real default values (nil
            // maps/slices would fault on first use).
            let stl = self.unit.classes.get(cn).and_then(|ci| ci.stl_kind.clone());
            let mut stl_initialized = false;
            match &stl {
                Some(StlKind::Map(k, v)) | Some(StlKind::UnorderedMap(k, v)) => {
                    let kt = self.ty(k);
                    let vt = self.ty(v);
                    let map_ty = self.table.intern(TypeKind::Map { key: kt, value: vt });
                    fb.emit(InstructionV2::LoadLocal(slot));
                    fb.emit(InstructionV2::MapMake { map_ty });
                    stl_initialized = true;
                }
                Some(StlKind::Vector(elem)) => {
                    let et = self.ty(elem);
                    let slice_ty = self.table.intern(TypeKind::Slice { elem: et });
                    let i64t = self.table.i64_id();
                    fb.emit(InstructionV2::LoadLocal(slot));
                    fb.emit(InstructionV2::ConstInt { ty: i64t, bits: 0 });
                    fb.emit(InstructionV2::SliceMakeAt {
                        slice_ty,
                        has_cap: false,
                        source: self.sp(),
                    });
                    stl_initialized = true;
                }
                Some(StlKind::String) | Some(StlKind::StringView) => {
                    fb.emit(InstructionV2::LoadLocal(slot));
                    fb.emit(InstructionV2::ConstString(Vec::new()));
                    stl_initialized = true;
                }
                Some(StlKind::Optional(_)) => {
                    let opt_ty = self.class_ty(cn);
                    fb.emit(InstructionV2::LoadLocal(slot));
                    fb.emit(InstructionV2::MakeTaggedEnum {
                        ty: opt_ty,
                        variant_idx: 0,
                    });
                    stl_initialized = true;
                }
                _ => {}
            }
            if stl_initialized {
                fb.emit(InstructionV2::StorePtrAt {
                    ptr_ty: pt,
                    volatile: false,
                    atomic: false,
                    source: self.sp(),
                });
            } else {
                let ctor = self.default_ctor(cn);
                if let Some(cm) = ctor {
                    fb.emit(InstructionV2::LoadLocal(slot));
                    match self.call_target(&cm) {
                        CallTarget::Direct(idx) => {
                            fb.emit(InstructionV2::CallDirect { function: idx })
                        }
                        CallTarget::Extern(idx) => {
                            fb.emit(InstructionV2::CallExtern { import_idx: idx })
                        }
                    }
                }
                self.emit_vptr_setup_for_var(fb, cn, slot);
            }
        }
    }
}

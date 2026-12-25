use super::*;
impl<'u> Lowerer<'u> {
    pub(super) fn class_ty(&mut self, cn: &str) -> TypeId {
        // STL classes have dedicated IR shapes
        if let Some(ci) = self.unit.classes.get(cn) {
            if let Some(kind) = &ci.stl_kind {
                return self.stl_ty(kind, cn);
            }
        }
        if let Some(l) = self.layouts.get(cn) {
            return l.ir_ty;
        }
        if self.building_classes.contains(cn) {
            // Cyclic class graph (a member fn-ptr references the class itself,
            // e.g. `using handler = void (*)(S&)` inside `S<T>`): the in-flight
            // expansion supplies the canonical layout when it completes, and a
            // fn-ptr param slot only needs *a* type id, not the full layout.
            return self.table.unit_id();
        }
        self.building_classes.insert(cn.to_owned());
        let ir = self.build_class_layout(cn);
        self.building_classes.remove(cn);
        ir
    }
    fn stl_ty(&mut self, kind: &StlKind, cn: &str) -> TypeId {
        match kind {
            StlKind::String | StlKind::StringView => self.table.string_id(),
            StlKind::Vector(elem) => {
                let e = self.ty(elem);
                self.table.intern(TypeKind::Slice { elem: e })
            }
            StlKind::Array(elem, n) => {
                let e = self.ty(elem);
                self.table.intern(TypeKind::Array { elem: e, len: *n })
            }
            StlKind::Map(k, v) | StlKind::UnorderedMap(k, v) => {
                let kt = self.ty(k);
                let vt = self.ty(v);
                self.table.intern(TypeKind::Map { key: kt, value: vt })
            }
            StlKind::Pair(a, b) => {
                let at = self.ty(a);
                let bt = self.ty(b);
                let (size, align, offsets) = self.layout_fields(&[at, bt]);
                self.table.intern(TypeKind::Struct {
                    nominal_id: self.nominal(CLASS_PREFIX, cn),
                    fields: vec![
                        StructFieldDef {
                            name: "first".to_owned(),
                            ty: at,
                            byte_offset: offsets[0],
                            bitfield: None,
                            embedded: false,
                        },
                        StructFieldDef {
                            name: "second".to_owned(),
                            ty: bt,
                            byte_offset: offsets[1],
                            bitfield: None,
                            embedded: false,
                        },
                    ],
                    size,
                    align,
                    has_flex_array: false,
                    flex_member: None,
                })
            }
            StlKind::Optional(inner) => {
                let it = self.ty(inner);
                self.table.intern(TypeKind::TaggedEnum {
                    nominal_id: self.nominal(CLASS_PREFIX, cn),
                    variants: vec![
                        TaggedVariantDef {
                            name: "None".to_owned(),
                            tag: 0,
                            payload: vec![],
                        },
                        TaggedVariantDef {
                            name: "Some".to_owned(),
                            tag: 1,
                            payload: vec![it],
                        },
                    ],
                })
            }
            StlKind::UniquePtr(inner) => {
                let it = self.ty(inner);
                self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                })
            }
            StlKind::SharedPtr(inner) => {
                let it = self.ty(inner);
                let ctrl = self.shared_ctrl_ty();
                let pt = self.table.intern(TypeKind::Pointer {
                    target: it,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let cp = self.table.intern(TypeKind::Pointer {
                    target: ctrl,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                });
                let (size, align, offsets) = self.layout_fields(&[pt, cp]);
                self.table.intern(TypeKind::Struct {
                    nominal_id: self.nominal(CLASS_PREFIX, cn),
                    fields: vec![
                        StructFieldDef {
                            name: "ptr".to_owned(),
                            ty: pt,
                            byte_offset: offsets[0],
                            bitfield: None,
                            embedded: false,
                        },
                        StructFieldDef {
                            name: "ctrl".to_owned(),
                            ty: cp,
                            byte_offset: offsets[1],
                            bitfield: None,
                            embedded: false,
                        },
                    ],
                    size,
                    align,
                    has_flex_array: false,
                    flex_member: None,
                })
            }
            StlKind::OStringStream => {
                let s = self.table.string_id();
                let (size, align, offsets) = self.layout_fields(&[s]);
                self.table.intern(TypeKind::Struct {
                    nominal_id: self.nominal(CLASS_PREFIX, "std::ostringstream"),
                    fields: vec![StructFieldDef {
                        name: "buf".to_owned(),
                        ty: s,
                        byte_offset: offsets[0],
                        bitfield: None,
                        embedded: false,
                    }],
                    size,
                    align,
                    has_flex_array: false,
                    flex_member: None,
                })
            }
            StlKind::OStream { .. } => self.table.i64_id(),
            StlKind::NulloptT => self.table.unit_id(),
            StlKind::VectorIter(elem) | StlKind::ArrayIter(elem, _) => {
                let e = self.ty(elem);
                let s = self.table.intern(TypeKind::Slice { elem: e });
                let i = self.table.i64_id();
                let (size, align, offsets) = self.layout_fields(&[s, i]);
                self.table.intern(TypeKind::Struct {
                    nominal_id: self.nominal(CLASS_PREFIX, cn),
                    fields: vec![
                        StructFieldDef {
                            name: "s".to_owned(),
                            ty: s,
                            byte_offset: offsets[0],
                            bitfield: None,
                            embedded: false,
                        },
                        StructFieldDef {
                            name: "i".to_owned(),
                            ty: i,
                            byte_offset: offsets[1],
                            bitfield: None,
                            embedded: false,
                        },
                    ],
                    size,
                    align,
                    has_flex_array: false,
                    flex_member: None,
                })
            }
            StlKind::MapIter(k, v) => {
                let _ = self.ty(k);
                let _ = self.ty(v);
                let pair_cn = format!("std::pair<{}, {}>", k.display(), v.display());
                let pair_ty = self.class_ty(&pair_cn);
                let ks = self.table.intern(TypeKind::Slice { elem: pair_ty });
                let i = self.table.i64_id();
                let (size, align, offsets) = self.layout_fields(&[ks, i]);
                self.table.intern(TypeKind::Struct {
                    nominal_id: self.nominal(CLASS_PREFIX, cn),
                    fields: vec![
                        StructFieldDef {
                            name: "s".to_owned(),
                            ty: ks,
                            byte_offset: offsets[0],
                            bitfield: None,
                            embedded: false,
                        },
                        StructFieldDef {
                            name: "i".to_owned(),
                            ty: i,
                            byte_offset: offsets[1],
                            bitfield: None,
                            embedded: false,
                        },
                    ],
                    size,
                    align,
                    has_flex_array: false,
                    flex_member: None,
                })
            }
            StlKind::StringIter => {
                let s = self.table.string_id();
                let i = self.table.i64_id();
                let (size, align, offsets) = self.layout_fields(&[s, i]);
                self.table.intern(TypeKind::Struct {
                    nominal_id: self.nominal(CLASS_PREFIX, "std::string::iterator"),
                    fields: vec![
                        StructFieldDef {
                            name: "s".to_owned(),
                            ty: s,
                            byte_offset: offsets[0],
                            bitfield: None,
                            embedded: false,
                        },
                        StructFieldDef {
                            name: "i".to_owned(),
                            ty: i,
                            byte_offset: offsets[1],
                            bitfield: None,
                            embedded: false,
                        },
                    ],
                    size,
                    align,
                    has_flex_array: false,
                    flex_member: None,
                })
            }
            StlKind::BackInsertIter(elem) => {
                let e = self.ty(elem);
                let s = self.table.intern(TypeKind::Slice { elem: e });
                self.table.intern(TypeKind::Pointer {
                    target: s,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                })
            }
            StlKind::InitializerList(inner) => self.ty(inner),
        }
    }

    pub(super) fn shared_ctrl_ty(&mut self) -> TypeId {
        let strong = self.table.i64_id();
        let i8t = self.table.i8_id();
        let obj = self.table.intern(TypeKind::Pointer {
            target: i8t,
            qualifiers: Qualifiers::default(),
            allow_arithmetic: true,
        });
        let dtor_fn = self.table.intern(TypeKind::Func {
            params: vec![obj],
            results: Vec::new(),
            is_closure: false,
        });
        let (size, align, offsets) = self.layout_fields(&[strong, obj, dtor_fn]);
        self.table.intern(TypeKind::Struct {
            nominal_id: self.nominal(CLASS_PREFIX, "__shared_ctrl"),
            fields: vec![
                StructFieldDef {
                    name: "strong".to_owned(),
                    ty: strong,
                    byte_offset: offsets[0],
                    bitfield: None,
                    embedded: false,
                },
                StructFieldDef {
                    name: "obj".to_owned(),
                    ty: obj,
                    byte_offset: offsets[1],
                    bitfield: None,
                    embedded: false,
                },
                StructFieldDef {
                    name: "dtor".to_owned(),
                    ty: dtor_fn,
                    byte_offset: offsets[2],
                    bitfield: None,
                    embedded: false,
                },
            ],
            size,
            align,
            has_flex_array: false,
            flex_member: None,
        })
    }
}

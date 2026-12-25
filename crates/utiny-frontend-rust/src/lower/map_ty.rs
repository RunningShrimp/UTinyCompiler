use super::*;

impl Cx {
    pub(super) fn map_ty(&mut self, prog: &CheckedCrate, ty: &Ty) -> TypeId {
        match ty {
            Ty::Unit | Ty::Never => self.table.unit_id(),
            Ty::Bool => self.table.bool_id(),
            Ty::Char => self.table.i32_id(),
            Ty::Int(kind) => self.table.int_id(
                match kind {
                    super::super::types::IntKind::I8 => IntWidth::I8,
                    super::super::types::IntKind::I16 => IntWidth::I16,
                    super::super::types::IntKind::I32 => IntWidth::I32,
                    super::super::types::IntKind::I64 | super::super::types::IntKind::Isize => {
                        IntWidth::I64
                    }
                    super::super::types::IntKind::U8 => IntWidth::I8,
                    super::super::types::IntKind::U16 => IntWidth::I16,
                    super::super::types::IntKind::U32 => IntWidth::I32,
                    super::super::types::IntKind::U64 | super::super::types::IntKind::Usize => {
                        IntWidth::I64
                    }
                },
                kind.is_signed(),
            ),
            Ty::IntVar => self.table.i32_id(),
            Ty::Float(super::super::types::FloatKind::F32) => self.table.f32_id(),
            Ty::Float(super::super::types::FloatKind::F64) | Ty::FloatVar => self.table.f64_id(),
            Ty::Str | Ty::String => self.table.string_id(),
            Ty::Ref { inner, .. } => match inner.as_ref() {
                Ty::Str => self.table.string_id(),
                Ty::Slice(_) => self.ty_id(prog, inner),
                // `&dyn Trait` IS the interface value (fat pointer), not a thin pointer.
                Ty::DynTrait { .. } => self.ty_id(prog, inner),
                // `&Vec<T>` is a borrow of the vector (pointer to the slice value in its
                // cell), distinct from the slice view `&[T]`.
                Ty::Vec(_) => {
                    let target = self.ty_id(prog, inner);
                    self.table.intern(TypeKind::Pointer {
                        target,
                        qualifiers: Default::default(),
                        allow_arithmetic: false,
                    })
                }
                other => {
                    let target = self.ty_id(prog, other);
                    self.table.intern(TypeKind::Pointer {
                        target,
                        qualifiers: Default::default(),
                        allow_arithmetic: false,
                    })
                }
            },
            Ty::Slice(elem) | Ty::Vec(elem) => {
                let e = self.ty_id(prog, elem);
                self.table.intern(TypeKind::Slice { elem: e })
            }
            Ty::Array { elem, len } => {
                let e = self.ty_id(prog, elem);
                self.table.intern(TypeKind::Array {
                    elem: e,
                    len: *len as u64,
                })
            }
            Ty::Tuple(elems) => {
                let ids: Vec<TypeId> = elems.iter().map(|t| self.ty_id(prog, t)).collect();
                let name = format!(
                    "__tuple{}",
                    ids.iter()
                        .map(|i| i.0.to_string())
                        .collect::<Vec<_>>()
                        .join("_")
                );
                self.make_struct_type(&name, &ids)
            }
            Ty::Struct { id, args } => self.map_struct_ty(prog, *id, args),
            Ty::Enum { id, args } => self.map_enum_ty(prog, *id, args),
            Ty::Option(inner) => {
                let t = self.ty_id_non_unit(prog, inner);
                let name = format!("__option{}", t.0);
                self.make_tagged_enum(&name, &[("Some", vec![t]), ("None", vec![])])
            }
            Ty::Result(ok, err) => {
                let t = self.ty_id_non_unit(prog, ok);
                let e = self.ty_id_non_unit(prog, err);
                let name = format!("__result{}_{}", t.0, e.0);
                self.make_tagged_enum(&name, &[("Ok", vec![t]), ("Err", vec![e])])
            }
            Ty::Box(inner) => {
                // `Box<dyn Trait>` IS the interface value (fat pointer), not a thin pointer.
                if matches!(inner.as_ref(), Ty::DynTrait { .. }) {
                    return self.ty_id(prog, inner);
                }
                let t = self.ty_id(prog, inner);
                self.table.intern(TypeKind::Pointer {
                    target: t,
                    qualifiers: Default::default(),
                    allow_arithmetic: false,
                })
            }
            Ty::Rc(inner) => {
                let e = self.ty_id(prog, inner);
                self.table.intern(TypeKind::Rc { elem: e })
            }
            Ty::RefCell(inner) => {
                let e = self.ty_id(prog, inner);
                self.table.intern(TypeKind::RefCell { elem: e })
            }
            Ty::RefGuard { elem, .. } => {
                // Guards are represented at runtime as the borrow pointer.
                let t = self.ty_id(prog, elem);
                self.table.intern(TypeKind::Pointer {
                    target: t,
                    qualifiers: Default::default(),
                    allow_arithmetic: false,
                })
            }
            Ty::BTreeMap(k, v) | Ty::HashMap(k, v) => {
                let k = self.ty_id(prog, k);
                let v = self.ty_id(prog, v);
                self.table.intern(TypeKind::Map { key: k, value: v })
            }
            Ty::MapEntry { is_btree, key, val } => {
                let map_front = if *is_btree {
                    Ty::BTreeMap(key.clone(), val.clone())
                } else {
                    Ty::HashMap(key.clone(), val.clone())
                };
                let map_id = self.ty_id(prog, &map_front);
                let key_id = self.ty_id(prog, key);
                self.make_struct_type(
                    &format!("__entry{}_{}", map_id.0, key_id.0),
                    &[map_id, key_id],
                )
            }
            Ty::DynTrait { trait_id, .. } => self.map_iface_ty(prog, *trait_id),
            Ty::FnPtr { params, ret } | Ty::Closure { params, ret, .. } => {
                let ps: Vec<TypeId> = params.iter().map(|t| self.ty_id(prog, t)).collect();
                let rs: Vec<TypeId> = if matches!(ret.as_ref(), Ty::Unit) {
                    Vec::new()
                } else {
                    vec![self.ty_id(prog, ret)]
                };
                let is_closure = matches!(ty, Ty::Closure { .. });
                self.table.intern(TypeKind::Func {
                    params: ps,
                    results: rs,
                    is_closure,
                })
            }
            Ty::Iter { item, .. } => {
                let opt = self.ty_id(prog, &Ty::Option(item.clone()));
                self.table.intern(TypeKind::Func {
                    params: Vec::new(),
                    results: vec![opt],
                    is_closure: true,
                })
            }
            Ty::Range { .. }
            | Ty::Formatter
            | Ty::TypeParam(_)
            | Ty::AssocType { .. }
            | Ty::Infer
            | Ty::Error => self.table.i32_id(),
        }
    }

    /// Maps a type, replacing `()` payloads with `bool` (IR forbids unit payloads).
    fn ty_id_non_unit(&mut self, prog: &CheckedCrate, ty: &Ty) -> TypeId {
        let t = ty.resolve_defaults().strip_lifetimes();
        if matches!(t, Ty::Unit) {
            self.table.bool_id()
        } else {
            self.ty_id(prog, &t)
        }
    }

    pub(super) fn make_struct_type(&mut self, name: &str, field_ids: &[TypeId]) -> TypeId {
        let mut fields = Vec::new();
        let mut offset = 0u64;
        let mut align = 1u64;
        for (i, &fid) in field_ids.iter().enumerate() {
            let falign = self.table.align_of(fid).unwrap_or(8).max(1);
            offset = offset.div_ceil(falign) * falign;
            fields.push(StructFieldDef {
                name: format!("_{i}"),
                ty: fid,
                byte_offset: offset,
                bitfield: None,
                embedded: false,
            });
            offset += self.table.size_of(fid).unwrap_or(8);
            align = align.max(falign);
        }
        let size = offset.div_ceil(align) * align;
        self.table.intern(TypeKind::Struct {
            nominal_id: NominalId {
                profile: "rust2024/0.1".to_owned(),
                file: String::new(),
                name: name.to_owned(),
                def_digest: name.to_owned(),
            },
            fields,
            size,
            align,
            has_flex_array: false,
            flex_member: None,
        })
    }

    fn make_tagged_enum(&mut self, name: &str, variants: &[(&str, Vec<TypeId>)]) -> TypeId {
        let variants: Vec<TaggedVariantDef> = variants
            .iter()
            .enumerate()
            .map(|(i, (vname, payload))| TaggedVariantDef {
                name: (*vname).to_owned(),
                tag: i as u32,
                payload: payload.clone(),
            })
            .collect();
        self.table.intern(TypeKind::TaggedEnum {
            nominal_id: NominalId {
                profile: "rust2024/0.1".to_owned(),
                file: String::new(),
                name: name.to_owned(),
                def_digest: name.to_owned(),
            },
            variants,
        })
    }

    fn map_struct_ty(&mut self, prog: &CheckedCrate, id: StructId, args: &[Ty]) -> TypeId {
        let sdef = &prog.structs[id];
        let name = if args.is_empty() {
            format!("struct.{}.{}", sdef.module.join("::"), sdef.name)
        } else {
            let an: Vec<String> = args.iter().map(|t| t.display_in(prog)).collect();
            format!(
                "struct.{}.{}#<{}>",
                sdef.module.join("::"),
                sdef.name,
                an.join(",")
            )
        };
        let subst = super::super::types::make_subst(&sdef.type_params, args);
        let field_tys: Vec<Ty> = sdef.fields.iter().map(|f| f.ty.subst(&subst)).collect();
        let mut field_ids = Vec::new();
        let mut field_names = Vec::new();
        for (i, ft) in field_tys.iter().enumerate() {
            if matches!(ft, Ty::Unit) {
                continue;
            }
            field_ids.push(self.ty_id(prog, ft));
            field_names.push(sdef.fields[i].name.clone());
        }
        let mut fields = Vec::new();
        let mut offset = 0u64;
        let mut align = 1u64;
        for (i, &fid) in field_ids.iter().enumerate() {
            let falign = self.table.align_of(fid).unwrap_or(8).max(1);
            offset = offset.div_ceil(falign) * falign;
            fields.push(StructFieldDef {
                name: field_names[i].clone(),
                ty: fid,
                byte_offset: offset,
                bitfield: None,
                embedded: false,
            });
            offset += self.table.size_of(fid).unwrap_or(8);
            align = align.max(falign);
        }
        let size = offset.div_ceil(align) * align;
        self.table.intern(TypeKind::Struct {
            nominal_id: NominalId {
                profile: "rust2024/0.1".to_owned(),
                file: sdef.span.file.clone(),
                name: name.clone(),
                def_digest: name,
            },
            fields,
            size,
            align,
            has_flex_array: false,
            flex_member: None,
        })
    }
}

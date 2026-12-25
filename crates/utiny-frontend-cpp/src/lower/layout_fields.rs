use super::*;

impl<'u> Lowerer<'u> {
    /// Computes (size, align, byte_offsets) for a list of field types.
    pub(super) fn layout_fields(&self, tys: &[TypeId]) -> (u64, u64, Vec<u64>) {
        let mut off = 0u64;
        let mut max_align = 1u64;
        let mut offsets = Vec::with_capacity(tys.len());
        for &t in tys {
            let a = self.table.align_of(t).unwrap_or(8).max(1);
            let s = self.table.size_of(t).unwrap_or(8).max(1);
            off = off.div_ceil(a) * a;
            offsets.push(off);
            off += s;
            max_align = max_align.max(a);
        }
        let size = off.div_ceil(max_align) * max_align;
        (size, max_align, offsets)
    }

    pub(super) fn build_class_layout(&mut self, cn: &str) -> TypeId {
        let Some(ci) = self.unit.classes.get(cn) else {
            return self.table.unit_id();
        };
        let ci = ci.clone();
        // Interface types for polymorphic classes (vtable views)
        let mut vptr_paths: Vec<(Vec<usize>, TypeId, String)> = Vec::new();
        let mut field_tys: Vec<(usize, TypeId, String)> = Vec::new();
        if ci.is_polymorphic && ci.has_own_vptr {
            let iface = self.iface_ty_for(cn);
            field_tys.push((0, iface, "__vptr".to_owned()));
        }
        for b in &ci.bases {
            let bt = self.class_ty(&b.base_class);
            field_tys.push((b.field_idx, bt, format!("__base_{}", b.base_class)));
        }
        for f in &ci.fields {
            if f.is_static {
                continue;
            }
            let ft = self.ty(&f.ty);
            field_tys.push((f.field_idx, ft, f.name.clone()));
        }
        field_tys.sort_by_key(|(i, _, _)| *i);
        let ordered: Vec<(usize, TypeId, String)> = field_tys;
        let tys: Vec<TypeId> = ordered.iter().map(|(_, t, _)| *t).collect();
        let (size, align, offsets) = self.layout_fields(&tys);
        let fields: Vec<StructFieldDef> = ordered
            .iter()
            .zip(&offsets)
            .map(|((_, t, n), off)| StructFieldDef {
                name: n.clone(),
                ty: *t,
                byte_offset: *off,
                bitfield: None,
                embedded: false,
            })
            .collect();
        let nominal = self.nominal(CLASS_PREFIX, cn);
        let ir_ty = self.table.intern(TypeKind::Struct {
            nominal_id: nominal,
            fields,
            size,
            align,
            has_flex_array: false,
            flex_member: None,
        });
        // vptr paths for construction
        if ci.is_polymorphic {
            if ci.has_own_vptr {
                let iface = self.iface_ty_for(cn);
                vptr_paths.push((Vec::new(), iface, cn.to_owned()));
            }
            for b in &ci.bases {
                if self
                    .unit
                    .classes
                    .get(&b.base_class)
                    .is_some_and(|bc| bc.is_polymorphic)
                {
                    let iface = self.iface_ty_for(&b.base_class);
                    let mut path = vec![b.field_idx];
                    // If the base itself has a primary polymorphic base, the vptr
                    // is nested deeper; find it recursively.
                    let sub = self.primary_vptr_path(&b.base_class);
                    path.extend(sub);
                    vptr_paths.push((path, iface, b.base_class.clone()));
                }
            }
        }
        let layout = ClassLayout {
            fields: ordered.iter().map(|(i, t, _)| (*i, *t)).collect(),
            ir_ty,
            vptr_paths,
        };
        self.layouts.insert(cn.to_owned(), layout);
        ir_ty
    }

    /// Path to the primary vptr field inside a polymorphic class (empty = own field 0).
    pub(super) fn primary_vptr_path(&self, cn: &str) -> Vec<usize> {
        let mut path = Vec::new();
        let mut cur = cn.to_owned();
        let mut depth = 0;
        loop {
            depth += 1;
            if depth > 32 {
                break;
            }
            let Some(ci) = self.unit.classes.get(&cur) else {
                break;
            };
            if ci.has_own_vptr && ci.is_polymorphic {
                break;
            }
            if let Some(first_base) = ci.bases.first() {
                if self
                    .unit
                    .classes
                    .get(&first_base.base_class)
                    .is_some_and(|bc| bc.is_polymorphic)
                {
                    path.push(first_base.field_idx);
                    cur = first_base.base_class.clone();
                    continue;
                }
            }
            break;
        }
        path
    }

    /// Slot indices of a class's vtable in strictly name-sorted order (verifier requirement).
    pub(super) fn sorted_slot_order(&self, cn: &str) -> Vec<usize> {
        let mut order: Vec<usize> = self
            .unit
            .classes
            .get(cn)
            .map(|ci| (0..ci.vtable.len()).collect())
            .unwrap_or_default();
        if let Some(ci) = self.unit.classes.get(cn) {
            order.sort_by(|&a, &b| ci.vtable[a].method_name.cmp(&ci.vtable[b].method_name));
        }
        order
    }

    /// The vtable interface type for a polymorphic class (methods = its vtable slots).
    pub(super) fn iface_ty_for(&mut self, cn: &str) -> TypeId {
        if let Some(t) = self.iface_tys.get(cn) {
            return *t;
        }
        let order = self.sorted_slot_order(cn);
        let methods: Vec<InterfaceMethodSig> = self
            .unit
            .classes
            .get(cn)
            .map(|ci| {
                order
                    .iter()
                    .map(|&si| {
                        let slot = &ci.vtable[si];
                        let params: Vec<TypeId> =
                            slot.param_types.iter().map(|p| self.ty(p)).collect();
                        let ret = self.ty(&slot.ret_type);
                        InterfaceMethodSig {
                            name: slot.method_name.clone(),
                            params,
                            results: if matches!(slot.ret_type, CppType::Void) {
                                Vec::new()
                            } else {
                                vec![ret]
                            },
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        // Structural identity: interfaces with the same method set unify across
        // the class hierarchy (a base subobject's vptr field is typed by the root).
        let t = self.table.intern(TypeKind::Interface {
            nominal_id: None,
            methods,
        });
        self.iface_tys.insert(cn.to_owned(), t);
        t
    }
}

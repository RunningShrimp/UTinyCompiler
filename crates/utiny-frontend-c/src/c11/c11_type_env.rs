use super::*;

impl C11TypeEnv {
    pub(crate) fn new() -> Self {
        Self::new_with_mode(CStandardMode::C11)
    }

    pub(crate) fn new_with_mode(mode: CStandardMode) -> Self {
        let mut typedefs = BTreeMap::new();
        if mode == CStandardMode::C11Native {
            // linux/stdarg.h: `typedef __builtin_va_list va_list;` — the GNU
            // builtin names the same pointer type the virtual stdarg.h
            // spells `void *`.
            typedefs.insert(
                "__builtin_va_list".to_owned(),
                C11Type::Pointer {
                    target: Box::new(C11Type::Void),
                    quals: Qualifiers::default(),
                },
            );
        }
        Self {
            mode,
            table: TypeTable::new_v2(),
            structs: Vec::new(),
            struct_by_name: BTreeMap::new(),
            unions: Vec::new(),
            union_by_name: BTreeMap::new(),
            enums: Vec::new(),
            enum_by_name: BTreeMap::new(),
            enum_consts: BTreeMap::new(),
            parsing_local_decl: false,
            constexpr_vals: BTreeMap::new(),
            global_var_types: BTreeMap::new(),
            fn_signatures: BTreeMap::new(),
            fn_attrs: BTreeMap::new(),
            typedefs,
            parsing_typedef: false,
            local_type_scopes: vec![BTreeMap::new()],
            local_typedef_scopes: vec![BTreeMap::new()],
            block_extern_fns: BTreeMap::new(),
        }
    }

    /// Resolves a direct or anonymous-member-promoted field path starting from a `struct` or `union`.
    /// Each step is `(is_union, aggregate_id, field_idx, field_ty)`.
    pub(crate) fn resolve_member_path(
        &self,
        is_union: bool,
        agg_id: usize,
        field_name: &str,
    ) -> Option<Vec<(bool, usize, usize, C11Type)>> {
        if !is_union {
            let def = &self.structs[agg_id];
            if let Some((idx, f)) = def
                .fields
                .iter()
                .enumerate()
                .find(|(_, f)| !f.is_anonymous && f.name == field_name)
            {
                return Some(vec![(false, agg_id, idx, f.ty.clone())]);
            }
            for (idx, f) in def.fields.iter().enumerate() {
                if !f.is_anonymous {
                    continue;
                }
                let sub = match f.ty {
                    C11Type::Struct(sub_id) => self.resolve_member_path(false, sub_id, field_name),
                    C11Type::Union(sub_id) => self.resolve_member_path(true, sub_id, field_name),
                    _ => None,
                };
                if let Some(mut rest) = sub {
                    let mut path = Vec::with_capacity(1 + rest.len());
                    path.push((false, agg_id, idx, f.ty.clone()));
                    path.append(&mut rest);
                    return Some(path);
                }
            }
            None
        } else {
            let def = &self.unions[agg_id];
            if let Some((idx, (_, ty))) = def.fields.iter().enumerate().find(|(idx, (n, _))| {
                !def.anon_flags.get(*idx).copied().unwrap_or(false) && n == field_name
            }) {
                return Some(vec![(true, agg_id, idx, ty.clone())]);
            }
            for (idx, (_, ty)) in def.fields.iter().enumerate() {
                if !def.anon_flags.get(idx).copied().unwrap_or(false) {
                    continue;
                }
                let sub = match ty {
                    C11Type::Struct(sub_id) => self.resolve_member_path(false, *sub_id, field_name),
                    C11Type::Union(sub_id) => self.resolve_member_path(true, *sub_id, field_name),
                    _ => None,
                };
                if let Some(mut rest) = sub {
                    let mut path = Vec::with_capacity(1 + rest.len());
                    path.push((true, agg_id, idx, ty.clone()));
                    path.append(&mut rest);
                    return Some(path);
                }
            }
            None
        }
    }

    /// `offsetof(T, m)` as a compile-time constant (C11 7.19). Walks the
    pub(crate) fn display_name(&self, ty: &C11Type) -> String {
        match ty {
            C11Type::Void => "void".to_owned(),
            C11Type::Bool => "_Bool".to_owned(),
            C11Type::Char => "char".to_owned(),
            C11Type::SChar => "signed char".to_owned(),
            C11Type::UChar => "unsigned char".to_owned(),
            C11Type::Short => "short".to_owned(),
            C11Type::UShort => "unsigned short".to_owned(),
            C11Type::Int => "int".to_owned(),
            C11Type::UInt => "unsigned int".to_owned(),
            C11Type::Long => "long".to_owned(),
            C11Type::ULong => "unsigned long".to_owned(),
            C11Type::LongLong => "long long".to_owned(),
            C11Type::ULongLong => "unsigned long long".to_owned(),
            C11Type::Int128 => "__int128".to_owned(),
            C11Type::UInt128 => "unsigned __int128".to_owned(),
            C11Type::Float => "float".to_owned(),
            C11Type::Double => "double".to_owned(),
            C11Type::LongDouble => "long double".to_owned(),
            C11Type::FloatComplex => "float _Complex".to_owned(),
            C11Type::DoubleComplex => "double _Complex".to_owned(),
            C11Type::LongDoubleComplex => "long double _Complex".to_owned(),
            C11Type::Array(elem, len) => format!("{}[{len}]", self.display_name(elem)),
            C11Type::Vla(elem) => format!("{}[*]", self.display_name(elem)),
            C11Type::Struct(id) => format!("struct {}", self.structs[*id].name),
            C11Type::Union(id) => format!("union {}", self.unions[*id].name),
            C11Type::Enum(id) => format!("enum {}", self.enums[*id].name),
            C11Type::Pointer { target, quals } => {
                let prefix = if quals.is_const { "const " } else { "" };
                format!("{prefix}{}*", self.display_name(target))
            }
            C11Type::FuncPtr {
                params,
                return_type,
            } => {
                let ps: Vec<String> = params.iter().map(|p| self.display_name(p)).collect();
                format!("{} (*)({})", self.display_name(return_type), ps.join(", "))
            }
            C11Type::Nullptr => "nullptr_t".to_owned(),
            C11Type::BitInt { bits, signed } => {
                if *signed {
                    format!("_BitInt({bits})")
                } else {
                    format!("unsigned _BitInt({bits})")
                }
            }
            C11Type::Aligned(inner, _) => self.display_name(inner),
            C11Type::Error => "<error>".to_owned(),
        }
    }

    pub(crate) fn intern_ir(&mut self, ty: &C11Type) -> TypeId {
        match ty {
            C11Type::Void => self.table.unit_id(),
            C11Type::Bool => self.table.bool_id(),
            C11Type::Char | C11Type::SChar => self.table.i8_id(),
            C11Type::UChar => self.table.u8_id(),
            C11Type::Short => self.table.i16_id(),
            C11Type::UShort => self.table.u16_id(),
            C11Type::Int => self.table.i32_id(),
            C11Type::UInt => self.table.u32_id(),
            C11Type::Long | C11Type::LongLong => self.table.i64_id(),
            C11Type::ULong | C11Type::ULongLong => self.table.u64_id(),
            // GNU 128-bit ints have no VM-wide 128-bit carrier yet; follow
            // the BitInt precedent and intern the 64-bit approximation.
            C11Type::Int128 => self.table.i64_id(),
            C11Type::UInt128 => self.table.u64_id(),
            C11Type::BitInt { signed: true, .. } => self.table.i64_id(),
            C11Type::BitInt { signed: false, .. } => self.table.u64_id(),
            C11Type::Nullptr => {
                let void_id = self.table.unit_id();
                self.table.intern(TypeKind::Pointer {
                    target: void_id,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: false,
                })
            }
            C11Type::Float => self.table.f32_id(),
            C11Type::Double | C11Type::LongDouble => self.table.f64_id(),
            C11Type::FloatComplex => self.table.complex64_id(),
            C11Type::DoubleComplex | C11Type::LongDoubleComplex => self.table.complex128_id(),
            C11Type::Array(elem, len) => {
                let elem_id = self.intern_ir(elem);
                self.table.intern(TypeKind::Array {
                    elem: elem_id,
                    len: *len,
                })
            }
            C11Type::Struct(id) => self.structs[*id].ir_id,
            C11Type::Union(id) => self.unions[*id].ir_id,
            C11Type::Enum(id) => self.enums[*id].ir_id,
            C11Type::Pointer { target, quals } => {
                let target_id = self.intern_ir(target);
                let allow_arith = !matches!(**target, C11Type::Void);
                self.table.intern(TypeKind::Pointer {
                    target: target_id,
                    qualifiers: *quals,
                    allow_arithmetic: allow_arith,
                })
            }
            C11Type::Vla(elem) => {
                let elem_id = self.intern_ir(elem);
                self.table.intern(TypeKind::Pointer {
                    target: elem_id,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: true,
                })
            }
            C11Type::FuncPtr {
                params,
                return_type,
            } => {
                let p_ids = params.iter().map(|p| self.intern_ir(p)).collect();
                let r_ids = if **return_type == C11Type::Void {
                    Vec::new()
                } else {
                    vec![self.intern_ir(return_type)]
                };
                self.table.intern(TypeKind::Func {
                    params: p_ids,
                    results: r_ids,
                    is_closure: false,
                })
            }
            C11Type::Aligned(inner, _) => self.intern_ir(inner),
            C11Type::Error => self.table.unit_id(),
        }
    }

    pub(crate) fn ptr_ir_for(&mut self, target: &C11Type, quals: Qualifiers) -> TypeId {
        let p = C11Type::Pointer {
            target: Box::new(target.clone()),
            quals,
        };
        self.intern_ir(&p)
    }

    pub(crate) fn size_and_align(&self, ty: &C11Type) -> Option<(u64, u64)> {
        Some(match ty {
            C11Type::Void | C11Type::Vla(_) => return None,
            C11Type::Bool | C11Type::Char | C11Type::SChar | C11Type::UChar => (1, 1),
            C11Type::Short | C11Type::UShort => (2, 2),
            C11Type::Int | C11Type::UInt | C11Type::Float => (4, 4),
            C11Type::Long
            | C11Type::ULong
            | C11Type::LongLong
            | C11Type::ULongLong
            | C11Type::Double
            | C11Type::LongDouble
            | C11Type::Pointer { .. }
            | C11Type::FuncPtr { .. }
            | C11Type::Nullptr => (8, 8),
            // GCC: __int128 is 16 bytes, 16-byte aligned on x86-64 LP64.
            C11Type::Int128 | C11Type::UInt128 => (16, 16),
            C11Type::BitInt { bits, .. } => {
                let bytes = u64::from(*bits).div_ceil(8).next_power_of_two().clamp(1, 8);
                (bytes, bytes)
            }
            C11Type::FloatComplex => (8, 4),
            C11Type::DoubleComplex | C11Type::LongDoubleComplex => (16, 8),
            C11Type::Array(elem, len) => {
                let (es, ea) = self.size_and_align(elem)?;
                // Array stride rounds up to the element alignment (aligned
                // typedef arrays); no change for sizes that already fit.
                (align_up(es, ea).checked_mul(*len)?, ea)
            }
            C11Type::Aligned(inner, aligned) => {
                let (inner_size, inner_align) = self.size_and_align(inner)?;
                (inner_size, (*aligned).max(inner_align))
            }
            C11Type::Struct(id) => {
                let s = &self.structs[*id];
                if !s.complete {
                    return None;
                }
                (s.size, s.align)
            }
            C11Type::Union(id) => {
                let u = &self.unions[*id];
                (u.size, u.align)
            }
            C11Type::Enum(id) => self.size_and_align(&self.enums[*id].underlying)?,
            C11Type::Error => (0, 1),
        })
    }

    pub(crate) fn unwrap_enum<'a>(&'a self, ty: &'a C11Type) -> &'a C11Type {
        match ty {
            C11Type::Enum(id) => &self.enums[*id].underlying,
            other => other,
        }
    }
}

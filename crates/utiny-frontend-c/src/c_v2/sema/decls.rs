//! Attribute parsing, types/records/enums, declarators, symbol merging, initializers, and function definitions.

use std::collections::{BTreeMap, BTreeSet};

use utiny_base::diagnostic::{Diagnostic, SourceSpan};
use utiny_frontend_kit::diag::{bind_error, type_error};

use crate::c_v2::types::{CTypeArena, CTypeKind, EnumId, FieldLayoutInput, RecordId, TypeId};
use crate::c_v2::{
    AlignSpec, AttrArg, BinaryOp, CAttr, DeclSpecs, Declaration, Declarator, DerivedDecl, EnumDef,
    Expr, ExprKind, FieldDecl, FuncDef, InitDeclarator, Initializer, ParamList, RecordDef,
    RecordItem, StorageClass, TypeName, TypeQualifiers, TypeSpec, TypeofArg, UnaryOp,
};

use super::const_eval::string_code_unit_count;
use super::{
    AttrInfo, ConstVal, MAX_SEMA_DEPTH, Sema, SymbolId, SymbolInfo, SymbolKind, SymbolStorage,
    TagId, TentativeEntry, Visibility,
};

impl<'a> Sema<'a> {
    // ========================================================================
    // Attribute parsing
    // ========================================================================

    fn parse_attrs(&mut self, attrs: &[CAttr]) -> AttrInfo {
        let mut info = AttrInfo::default();
        for attr in attrs {
            match attr.name.as_str() {
                "packed" => info.packed = true,
                "transparent_union" => info.transparent_union = true,
                "noreturn" => info.noreturn = true,
                "weak" => info.weak = true,
                "used" => info.used = true,
                "unused" | "maybe_unused" => info.unused = true,
                "nodiscard" | "warn_unused_result" => info.nodiscard = true,
                "deprecated" => info.deprecated = true,
                "gnu_inline" => info.gnu_inline = true,
                "constructor" => info.constructor = true,
                "destructor" => info.destructor = true,
                "visibility" => {
                    if let Some(AttrArg::Str(s)) = attr.args.first() {
                        info.visibility = match s.as_str() {
                            "hidden" | "internal" => Some(Visibility::Hidden),
                            "protected" => Some(Visibility::Protected),
                            "default" => Some(Visibility::Default),
                            _ => info.visibility,
                        };
                    }
                }
                "section" => {
                    if let Some(AttrArg::Str(s)) = attr.args.first() {
                        info.section = Some(s.clone());
                    }
                }
                "alias" => {
                    if let Some(AttrArg::Str(s)) = attr.args.first() {
                        info.alias_target = Some(s.clone());
                    }
                }
                "cleanup" => {
                    if let Some(AttrArg::Ident(name)) = attr.args.first() {
                        info.cleanup_fn = Some((name.clone(), attr.span.clone()));
                    }
                }
                "mode" => {
                    if let Some(AttrArg::Ident(m)) = attr.args.first() {
                        info.mode = Some(m.clone());
                    }
                }
                "aligned" | "align" => {
                    let align = match attr.args.first() {
                        Some(AttrArg::Int(v)) => Some(*v as u64),
                        Some(AttrArg::Expr(e)) => self.eval_const_expr(e).and_then(|v| v.as_u64()),
                        None => Some(16),
                        _ => None,
                    };
                    if let Some(a) = align {
                        if a > 0 && a.is_power_of_two() {
                            info.min_align = info.min_align.max(a);
                        }
                    }
                }
                _ => {}
            }
        }
        info
    }

    fn merge_attr_info(a: &mut AttrInfo, b: AttrInfo) {
        a.packed |= b.packed;
        a.transparent_union |= b.transparent_union;
        a.noreturn |= b.noreturn;
        a.weak |= b.weak;
        a.used |= b.used;
        a.unused |= b.unused;
        a.nodiscard |= b.nodiscard;
        a.deprecated |= b.deprecated;
        a.gnu_inline |= b.gnu_inline;
        a.constructor |= b.constructor;
        a.destructor |= b.destructor;
        if b.visibility.is_some() {
            a.visibility = b.visibility;
        }
        if b.section.is_some() {
            a.section = b.section;
        }
        if b.alias_target.is_some() {
            a.alias_target = b.alias_target;
        }
        if b.cleanup_fn.is_some() {
            a.cleanup_fn = b.cleanup_fn;
        }
        if b.mode.is_some() {
            a.mode = b.mode;
        }
        a.min_align = a.min_align.max(b.min_align);
    }

    fn eval_align_specs(&mut self, aligns: &[AlignSpec]) -> u64 {
        let mut max_align = 0u64;
        for spec in aligns {
            let a = match spec {
                AlignSpec::Type(tn) => {
                    let ty = self.resolve_type_name(tn);
                    self.types.alignof(ty).unwrap_or(0)
                }
                AlignSpec::Expr(e) => self
                    .eval_const_expr(e)
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
            };
            if a > 0 && a.is_power_of_two() {
                max_align = max_align.max(a);
            }
        }
        max_align
    }

    // ========================================================================
    // Types, records, enums, declarators
    // ========================================================================

    fn apply_qualifiers_checked(
        &mut self,
        base: TypeId,
        q: TypeQualifiers,
        span: &SourceSpan,
    ) -> TypeId {
        let mut ty = base;
        if q.is_restrict {
            if !self.types.is_ptr(ty) && !matches!(self.types.get(ty).kind, CTypeKind::Error) {
                self.diags.push_boxed(type_error(
                    "E-TYPE-RESTRICT-NON-PTR",
                    "`restrict` requires a pointer type",
                    span.clone(),
                    "remove `restrict` or declare a pointer type",
                ));
            } else {
                ty = self.types.qualify(ty, false, false, true);
            }
        }
        if q.is_const || q.is_volatile {
            ty = self.types.qualify(ty, q.is_const, q.is_volatile, false);
        }
        if q.is_atomic {
            let kind = self.types.get(ty).kind.clone();
            if matches!(kind, CTypeKind::Array { .. } | CTypeKind::Func { .. }) {
                self.diags.push_boxed(type_error(
                    "E-TYPE-ATOMIC-INVALID",
                    "`_Atomic` cannot qualify an array or function type",
                    span.clone(),
                    "apply `_Atomic` to a scalar, struct, union, or pointer type",
                ));
            } else if !matches!(kind, CTypeKind::Error) {
                let mut ct = self.types.get(ty).clone();
                ct.is_atomic = true;
                ty = self.types.intern(ct);
            }
        }
        ty
    }

    fn resolve_decl_specs(&mut self, specs: &DeclSpecs, allow_auto_type: bool) -> (TypeId, bool) {
        if !self.enter_depth(&specs.span) {
            return (CTypeArena::ERROR, false);
        }
        let res = self.resolve_decl_specs_inner(specs, allow_auto_type);
        self.leave_depth();
        res
    }

    fn resolve_decl_specs_inner(
        &mut self,
        specs: &DeclSpecs,
        allow_auto_type: bool,
    ) -> (TypeId, bool) {
        let mut has_void = false;
        let mut has_char = false;
        let mut has_short = false;
        let mut has_int = false;
        let mut long_count = 0u8;
        let mut has_float = false;
        let mut has_double = false;
        let mut has_signed = false;
        let mut has_unsigned = false;
        let mut has_bool = false;
        let mut has_complex = false;
        let mut has_int128 = false;
        let mut has_float128 = false;
        let mut has_auto_type = false;
        let mut explicit_ty: Option<TypeId> = None;

        for ts in &specs.type_specs {
            match ts {
                TypeSpec::Void => has_void = true,
                TypeSpec::Char => has_char = true,
                TypeSpec::Short => has_short = true,
                TypeSpec::Int => has_int = true,
                TypeSpec::Long => long_count = long_count.saturating_add(1),
                TypeSpec::Float | TypeSpec::Float32 => has_float = true,
                TypeSpec::Double | TypeSpec::Float64 | TypeSpec::Float32x => has_double = true,
                TypeSpec::Float16 | TypeSpec::Decimal32 => has_float = true,
                TypeSpec::Decimal64 => has_double = true,
                TypeSpec::Float128 | TypeSpec::Float64x | TypeSpec::Decimal128 => {
                    has_float128 = true
                }
                TypeSpec::Signed => has_signed = true,
                TypeSpec::Unsigned => has_unsigned = true,
                TypeSpec::Bool => has_bool = true,
                TypeSpec::Complex | TypeSpec::Imaginary => has_complex = true,
                TypeSpec::Int128 => has_int128 = true,
                TypeSpec::AutoType => has_auto_type = true,
                TypeSpec::BitInt(expr) => {
                    let bits = self
                        .eval_const_expr(expr)
                        .and_then(|v| v.as_u64())
                        .unwrap_or(32)
                        .max(1) as u32;
                    explicit_ty = Some(self.types.bit_int(bits, !has_unsigned));
                }
                TypeSpec::AtomicType(tn) => {
                    let inner = self.resolve_type_name(tn);
                    let q = TypeQualifiers {
                        is_atomic: true,
                        ..Default::default()
                    };
                    explicit_ty = Some(self.apply_qualifiers_checked(inner, q, &specs.span));
                }
                TypeSpec::Typeof(arg, unqual) => {
                    let raw_ty = match arg.as_ref() {
                        TypeofArg::Type(tn) => self.resolve_type_name(tn),
                        TypeofArg::Expr(e) => self.with_unevaluated(|s| s.check_expr_raw(e)),
                    };
                    explicit_ty = Some(if *unqual {
                        self.types.unqual(raw_ty)
                    } else {
                        raw_ty
                    });
                }
                TypeSpec::Record(rec) => {
                    let rid = self.check_record_def(rec);
                    explicit_ty = Some(self.types.record_type(rid));
                }
                TypeSpec::Enum(en) => {
                    let eid = self.check_enum_def(en);
                    explicit_ty = Some(self.types.enum_type(eid));
                }
                TypeSpec::TypedefName(name) => {
                    if let Some(&sym_id) = self.sym_scopes.lookup(name) {
                        let sym = &self.symbols[sym_id.0 as usize];
                        if sym.kind == SymbolKind::Typedef {
                            explicit_ty = Some(sym.ty);
                        } else {
                            self.emit_type_error(
                                format!("`{name}` does not name a type"),
                                specs.span.clone(),
                                "check that this identifier is a typedef name",
                            );
                            explicit_ty = Some(CTypeArena::ERROR);
                        }
                    } else {
                        self.emit_type_error(
                            format!("unknown type name `{name}`"),
                            specs.span.clone(),
                            "declare the typedef before using it",
                        );
                        explicit_ty = Some(CTypeArena::ERROR);
                    }
                }
            }
        }

        if has_signed && has_unsigned {
            self.emit_type_error(
                "cannot combine `signed` and `unsigned` type specifiers",
                specs.span.clone(),
                "specify at most one of `signed` or `unsigned`",
            );
        }
        if long_count > 2 {
            self.emit_type_error(
                "type specifier `long` specified more than twice",
                specs.span.clone(),
                "use at most `long long`",
            );
        }
        let base = if let Some(ty) = explicit_ty {
            if matches!(ts_bit_int(&specs.type_specs), Some(true)) && has_unsigned {
                if let CTypeKind::BitInt { bits, .. } = self.types.get(ty).kind {
                    self.types.bit_int(bits, false)
                } else {
                    ty
                }
            } else {
                ty
            }
        } else if has_auto_type && allow_auto_type {
            CTypeArena::ERROR
        } else if has_void {
            CTypeArena::VOID
        } else if has_bool {
            CTypeArena::BOOL
        } else if has_char {
            if has_signed {
                CTypeArena::SCHAR
            } else if has_unsigned {
                CTypeArena::UCHAR
            } else {
                CTypeArena::CHAR
            }
        } else if has_int128 {
            if has_unsigned {
                CTypeArena::UINT128
            } else {
                CTypeArena::INT128
            }
        } else if has_float128 {
            if has_complex {
                CTypeArena::COMPLEX_LONG_DOUBLE
            } else {
                CTypeArena::FLOAT128
            }
        } else if has_double {
            if long_count >= 1 {
                if has_complex {
                    CTypeArena::COMPLEX_LONG_DOUBLE
                } else {
                    CTypeArena::LONG_DOUBLE
                }
            } else if has_complex {
                CTypeArena::COMPLEX_DOUBLE
            } else {
                CTypeArena::DOUBLE
            }
        } else if has_float {
            if has_complex {
                CTypeArena::COMPLEX_FLOAT
            } else {
                CTypeArena::FLOAT
            }
        } else if has_short {
            if has_unsigned {
                CTypeArena::USHORT
            } else {
                CTypeArena::SHORT
            }
        } else if long_count >= 2 {
            if has_unsigned {
                CTypeArena::ULLONG
            } else {
                CTypeArena::LLONG
            }
        } else if long_count == 1 {
            if has_unsigned {
                CTypeArena::ULONG
            } else {
                CTypeArena::LONG
            }
        } else if has_unsigned {
            CTypeArena::UINT
        } else if has_signed || has_int {
            CTypeArena::INT
        } else {
            // Implicit int (C89 / K&R headers) or missing specifier
            CTypeArena::INT
        };

        let qualified = self.apply_qualifiers_checked(base, specs.quals, &specs.span);
        (qualified, has_auto_type)
    }

    fn resolve_declarator_type(
        &mut self,
        base: TypeId,
        decl: Option<&Declarator>,
        is_param: bool,
    ) -> TypeId {
        let Some(d) = decl else {
            return if is_param {
                match self.types.get(base).kind.clone() {
                    CTypeKind::Array { elem, .. } => self.types.ptr_to(elem),
                    CTypeKind::Func { .. } => self.types.ptr_to(base),
                    _ => base,
                }
            } else {
                base
            };
        };
        if !self.enter_depth(&d.span) {
            return CTypeArena::ERROR;
        }
        // `derived` is ordered inside-out (first applies directly to identifier).
        // Apply from outermost to innermost to construct the C type.
        let mut ty = base;
        let mut derived_depth = 0usize;
        for step in d.derived.iter().rev() {
            derived_depth += 1;
            if derived_depth > MAX_SEMA_DEPTH {
                self.diags.push_boxed(bind_error(
                    "E-C-DEPTH-01",
                    format!("declarator nesting depth exceeded maximum ({MAX_SEMA_DEPTH})"),
                    d.span.clone(),
                    "simplify deeply nested pointer/array/function declarators",
                ));
                self.leave_depth();
                return CTypeArena::ERROR;
            }
            match step {
                DerivedDecl::Pointer(q, _) => {
                    let ptr = self.types.ptr_to(ty);
                    ty = self.apply_qualifiers_checked(ptr, *q, &d.span);
                }
                DerivedDecl::Array(arr) => {
                    self.reject_opaque_builtin(ty, "array element", &d.span);
                    let len = if let Some(sz_expr) = &arr.size {
                        let cv = self.eval_const_expr(sz_expr).and_then(|v| v.as_u64());
                        if cv.is_none() {
                            let _ = self.check_expr_decayed(sz_expr);
                        }
                        cv
                    } else {
                        None
                    };
                    ty = self.types.array_of(ty, len);
                }
                DerivedDecl::Func(plist) => {
                    ty = self.resolve_func_type(ty, plist, &d.span);
                }
                DerivedDecl::IdentList(names) => {
                    let params = vec![CTypeArena::INT; names.len()];
                    ty = self.types.func_type(ty, params, false);
                }
            }
        }
        self.leave_depth();
        if is_param {
            match self.types.get(ty).kind.clone() {
                CTypeKind::Array { elem, .. } => self.types.ptr_to(elem),
                CTypeKind::Func { .. } => self.types.ptr_to(ty),
                _ => ty,
            }
        } else {
            ty
        }
    }

    fn resolve_func_type(&mut self, ret: TypeId, plist: &ParamList, span: &SourceSpan) -> TypeId {
        if !self.enter_depth(span) {
            return CTypeArena::ERROR;
        }
        if plist.params.is_empty() {
            self.leave_depth();
            return self.types.func_type(ret, Vec::new(), plist.variadic);
        }
        // `(void)` denotes zero parameters in C.
        if plist.params.len() == 1
            && plist.params[0].declarator.is_none()
            && plist.params[0].specs.type_specs == [TypeSpec::Void]
        {
            self.leave_depth();
            return self.types.func_type(ret, Vec::new(), false);
        }
        self.sym_scopes.push();
        let mut param_tys = Vec::with_capacity(plist.params.len());
        for p in &plist.params {
            let (pbase, _) = self.resolve_decl_specs(&p.specs, false);
            let pty = self.resolve_declarator_type(pbase, p.declarator.as_ref(), true);
            param_tys.push(pty);
            if let Some(pname) = p.declarator.as_ref().and_then(|d| d.name.as_deref()) {
                let pid = self.alloc_symbol(SymbolInfo {
                    id: SymbolId(0),
                    name: pname.to_owned(),
                    kind: SymbolKind::Param,
                    ty: pty,
                    storage: SymbolStorage::Auto,
                    is_file_scope: false,
                    is_defined: false,
                    is_tentative: false,
                    is_inline: false,
                    is_gnu_inline: false,
                    is_noreturn: false,
                    is_thread_local: false,
                    is_weak: false,
                    is_used: false,
                    is_unused: true,
                    is_constructor: false,
                    is_destructor: false,
                    visibility: Visibility::Default,
                    section: None,
                    alias_target: None,
                    cleanup_fn: None,
                    asm_label: None,
                    min_align: 0,
                    const_val: None,
                    referenced: true,
                    span: p.span.clone(),
                });
                self.sym_scopes.define(pname.to_owned(), pid);
            }
        }
        self.sym_scopes.pop();
        self.leave_depth();
        self.types.func_type(ret, param_tys, plist.variadic)
    }

    pub(super) fn resolve_type_name(&mut self, tn: &TypeName) -> TypeId {
        if !self.enter_depth(&tn.span) {
            return CTypeArena::ERROR;
        }
        let (base, _) = self.resolve_decl_specs(&tn.specs, false);
        let mut ty = self.resolve_declarator_type(base, tn.declarator.as_ref(), false);
        let attrs = self.parse_attrs(&tn.specs.attrs);
        if let Some(mode) = attrs.mode.as_deref() {
            if let Some(mapped) = self.types.apply_mode_attr(ty, mode) {
                ty = mapped;
            }
        }
        if let Some(slot) = self.type_name_types.get_mut(tn.type_name_id) {
            *slot = ty;
        }
        self.leave_depth();
        ty
    }

    fn check_record_def(&mut self, rec: &RecordDef) -> RecordId {
        let is_def = rec.items.is_some();
        let mut duplicate_def = false;
        let rid = if let Some(tag) = &rec.tag {
            let existing = if is_def {
                self.tag_scopes.lookup_in_current(tag).copied()
            } else {
                self.tag_scopes.lookup(tag).copied()
            };
            match existing {
                Some(TagId::Record(existing_rid)) => {
                    if self.types.record(existing_rid).kind != rec.kind {
                        self.emit_type_error(
                            format!("`{tag}` defined as a different kind of tag"),
                            rec.span.clone(),
                            "use matching `struct`/`union` tag keywords",
                        );
                    } else if is_def && self.types.record(existing_rid).complete {
                        self.emit_type_error(
                            format!("redefinition of `{tag}`"),
                            rec.span.clone(),
                            "remove the duplicate struct/union definition",
                        );
                        duplicate_def = true;
                    }
                    existing_rid
                }
                Some(TagId::Enum(_)) => {
                    self.emit_type_error(
                        format!("`{tag}` redeclared as a different kind of tag"),
                        rec.span.clone(),
                        "rename the tag to avoid colliding with the enum",
                    );
                    self.types.define_record(Some(tag.clone()), rec.kind)
                }
                None => {
                    let new_rid = self.types.define_record(Some(tag.clone()), rec.kind);
                    self.tag_scopes.define(tag.clone(), TagId::Record(new_rid));
                    new_rid
                }
            }
        } else {
            self.types.define_record(None, rec.kind)
        };

        if let Some(slot) = self.record_ids.get_mut(rec.record_id) {
            *slot = Some(rid);
        }

        if let Some(items) = &rec.items {
            if duplicate_def {
                return rid;
            }
            if !self.enter_depth(&rec.span) {
                return rid;
            }
            let attr_info = self.parse_attrs(&rec.attrs);
            let pack_align = self.pack_for_record(rec.record_id);
            let mut field_inputs = Vec::new();
            let mut has_any_field_decl = false;

            for item in items {
                match item {
                    RecordItem::StaticAssert(sa) => self.check_static_assert(sa),
                    RecordItem::Field(field) => {
                        has_any_field_decl = true;
                        self.collect_record_field(field, &mut field_inputs);
                    }
                }
            }

            if !has_any_field_decl && !self.config.standard.is_gnu() {
                self.diags.push_boxed(type_error(
                    "E-TYPE-EMPTY-STRUCT",
                    "empty struct/union is not permitted in strict ISO C",
                    rec.span.clone(),
                    "add at least one member or compile in GNU mode",
                ));
            } else {
                let is_struct = self.types.record(rid).kind == crate::c_v2::RecordKind::Struct;
                let mut seen_names: BTreeSet<String> = BTreeSet::new();
                let mut named_count = 0usize;
                let total_fields = field_inputs.len();
                for (idx, fi) in field_inputs.iter().enumerate() {
                    if let Some(ref fname) = fi.name {
                        if !seen_names.insert(fname.clone()) {
                            self.diags.push_boxed(type_error(
                                "E-TYPE-STRUCT-FIELD",
                                format!("duplicate member `{fname}` in struct/union"),
                                rec.span.clone(),
                                "rename or remove the duplicate member",
                            ));
                        }
                        named_count += 1;
                    }
                    let unqual_ty = self.types.unqual(fi.ty);
                    if let Some(bw) = fi.bit_width {
                        let max_bits = match self.types.get(unqual_ty).kind {
                            CTypeKind::Bool => 1u64,
                            _ => self.types.sizeof(fi.ty).unwrap_or(0).saturating_mul(8),
                        };
                        if max_bits == 0 || u64::from(bw) > max_bits {
                            self.diags.push_boxed(type_error(
                                "E-TYPE-BITFIELD",
                                format!(
                                    "bit-field width {bw} exceeds backing type width {max_bits}"
                                ),
                                rec.span.clone(),
                                format!("use a bit-field width <= {max_bits}"),
                            ));
                        }
                    }
                    let is_fam = matches!(
                        self.types.get(unqual_ty).kind,
                        CTypeKind::Array { len: None, .. }
                    );
                    if is_fam {
                        let valid_fam = is_struct && idx + 1 == total_fields && named_count >= 2;
                        if !valid_fam && !self.config.standard.is_gnu() {
                            self.diags.push_boxed(type_error(
                                "E-TYPE-FLEX-ARRAY",
                                "flexible array member must be the last member of a struct with at least one named member",
                                rec.span.clone(),
                                "place the flexible array member last after at least one named member",
                            ));
                        }
                    } else if !matches!(self.types.get(fi.ty).kind, CTypeKind::Error)
                        && !self.types.is_complete(fi.ty)
                    {
                        self.diags.push_boxed(type_error(
                            "E-TYPE-STRUCT-FIELD",
                            "struct/union member has incomplete type",
                            rec.span.clone(),
                            "use a complete member type or a pointer to an incomplete type",
                        ));
                    }
                }
            }

            self.types.set_record_body_with_pack(
                rid,
                field_inputs,
                attr_info.packed,
                attr_info.min_align,
                attr_info.transparent_union,
                pack_align,
            );
            const MAX_AGGREGATE_BYTES: u64 = 16 * 1024 * 1024;
            let rec_size = self.types.record(rid).size;
            if rec_size > MAX_AGGREGATE_BYTES {
                self.diags.push_boxed(Diagnostic::user_source_with_span(
                    "E-IR-AGGREGATE-SIZE",
                    "type_check",
                    format!(
                        "by-value aggregate exceeds the 16 MiB ({MAX_AGGREGATE_BYTES}-byte) limit (got {rec_size} bytes)"
                    ),
                    rec.span.clone(),
                    "allocate large buffers dynamically on the heap or reduce the array/struct size below 16 MiB",
                ));
            }
            self.leave_depth();
        }

        rid
    }

    fn collect_record_field(&mut self, field: &FieldDecl, out: &mut Vec<FieldLayoutInput>) {
        let (base_ty, _) = self.resolve_decl_specs(&field.specs, false);
        let mut spec_attrs = self.parse_attrs(&field.specs.attrs);
        let field_decl_attrs = self.parse_attrs(&field.attrs);
        Self::merge_attr_info(&mut spec_attrs, field_decl_attrs);
        let spec_align = self.eval_align_specs(&field.specs.aligns);
        spec_attrs.min_align = spec_attrs.min_align.max(spec_align);

        if field.declarators.is_empty() {
            // Only untagged struct/union specifiers declare anonymous members (C11 §6.7.2.1p13).
            if let CTypeKind::Record(rid) = self.types.get(base_ty).kind {
                if self.types.record(rid).tag.is_none() {
                    out.push(FieldLayoutInput {
                        name: None,
                        ty: base_ty,
                        bit_width: None,
                        min_align: spec_attrs.min_align,
                        packed: spec_attrs.packed,
                    });
                }
            }
            return;
        }

        for fd in &field.declarators {
            let mut fty = self.resolve_declarator_type(base_ty, fd.declarator.as_ref(), false);
            let mut fattrs = AttrInfo::default();
            Self::merge_attr_info(&mut fattrs, self.parse_attrs(&field.specs.attrs));
            Self::merge_attr_info(&mut fattrs, self.parse_attrs(&field.attrs));
            if let Some(d) = &fd.declarator {
                Self::merge_attr_info(&mut fattrs, self.parse_attrs(&d.attrs));
            }
            Self::merge_attr_info(&mut fattrs, self.parse_attrs(&fd.attrs));
            fattrs.min_align = fattrs.min_align.max(spec_align);

            if let Some(mode) = fattrs.mode.as_deref() {
                if let Some(mapped) = self.types.apply_mode_attr(fty, mode) {
                    fty = mapped;
                }
            }
            let name = fd.declarator.as_ref().and_then(|d| d.name.clone());
            let bit_width = fd
                .bit_width
                .as_ref()
                .and_then(|bw| self.eval_const_expr(bw))
                .and_then(|v| v.as_u64())
                .map(|w| w as u32);
            out.push(FieldLayoutInput {
                name,
                ty: fty,
                bit_width,
                min_align: fattrs.min_align,
                packed: fattrs.packed,
            });
        }
    }

    fn check_enum_def(&mut self, en: &EnumDef) -> EnumId {
        let is_def = en.variants.is_some();
        let mut duplicate_def = false;
        let eid = if let Some(tag) = &en.tag {
            let existing = if is_def {
                self.tag_scopes.lookup_in_current(tag).copied()
            } else {
                self.tag_scopes.lookup(tag).copied()
            };
            match existing {
                Some(TagId::Enum(existing_eid)) => {
                    if is_def && self.types.enum_info(existing_eid).complete {
                        self.emit_type_error(
                            format!("redefinition of enum `{tag}`"),
                            en.span.clone(),
                            "remove the duplicate enum definition",
                        );
                        duplicate_def = true;
                    }
                    existing_eid
                }
                Some(TagId::Record(_)) => {
                    self.emit_type_error(
                        format!("`{tag}` redeclared as a different kind of tag"),
                        en.span.clone(),
                        "rename the enum tag",
                    );
                    self.types.define_enum(Some(tag.clone()), CTypeArena::INT)
                }
                None => {
                    let new_eid = self.types.define_enum(Some(tag.clone()), CTypeArena::INT);
                    self.tag_scopes.define(tag.clone(), TagId::Enum(new_eid));
                    new_eid
                }
            }
        } else {
            self.types.define_enum(None, CTypeArena::INT)
        };

        if let Some(slot) = self.enum_ids.get_mut(en.enum_id) {
            *slot = Some(eid);
        }

        let explicit_underlying = en
            .underlying
            .as_deref()
            .map(|tn| self.resolve_type_name(tn));

        if let Some(variants) = &en.variants {
            if duplicate_def {
                return eid;
            }
            let attr_info = self.parse_attrs(&en.attrs);
            let mut next_val: i128 = 0;
            let mut min_v: i128 = 0;
            let mut max_v: i128 = 0;
            let mut first = true;
            let mut map = BTreeMap::new();

            for v in variants {
                let (val, explicit_ty) = if let Some(expr) = &v.value {
                    match self.eval_const_typed(expr) {
                        Some((cv, cty)) => {
                            let iv = match cv {
                                ConstVal::Int(i) => i,
                                ConstVal::UInt(u) => u as i128,
                                ConstVal::Float(_) => next_val,
                            };
                            (iv, Some(cty))
                        }
                        None => {
                            self.emit_sema_error(
                                format!(
                                    "enumerator value for `{}` is not an integer constant",
                                    v.name
                                ),
                                expr.span.clone(),
                                "use an integer constant expression",
                            );
                            (next_val, None)
                        }
                    }
                } else {
                    (next_val, None)
                };
                if first {
                    min_v = val;
                    max_v = val;
                    first = false;
                } else {
                    min_v = min_v.min(val);
                    max_v = max_v.max(val);
                }
                map.insert(v.name.clone(), val);
                next_val = val.saturating_add(1);

                // ISO C11 §6.7.2.2p3: enumerators enter scope immediately so subsequent
                // enumerators may reference them (e.g. `enum { A = 1, B = A + 1 }`).
                let const_ty = if let Some(u) = explicit_underlying {
                    u
                } else if val >= i128::from(i32::MIN) && val <= i128::from(i32::MAX) {
                    CTypeArena::INT
                } else if let Some(ety) = explicit_ty {
                    if self.types.is_int(ety) && self.types.int_rank(ety) >= 4 {
                        ety
                    } else {
                        self.pick_default_enum_type(val, val)
                    }
                } else {
                    self.pick_default_enum_type(val, val)
                };
                let sym_id = self.alloc_symbol(SymbolInfo {
                    id: SymbolId(0),
                    name: v.name.clone(),
                    kind: SymbolKind::EnumConst,
                    ty: const_ty,
                    storage: SymbolStorage::Static,
                    is_file_scope: self.is_file_scope(),
                    is_defined: true,
                    is_tentative: false,
                    is_inline: false,
                    is_gnu_inline: false,
                    is_noreturn: false,
                    is_thread_local: false,
                    is_weak: false,
                    is_used: false,
                    is_unused: true,
                    is_constructor: false,
                    is_destructor: false,
                    visibility: self.current_visibility(),
                    section: None,
                    alias_target: None,
                    cleanup_fn: None,
                    asm_label: None,
                    min_align: 0,
                    const_val: Some(val),
                    referenced: false,
                    span: v.span.clone(),
                });
                self.sym_scopes.define(v.name.clone(), sym_id);
            }

            let underlying = if let Some(u) = explicit_underlying {
                u
            } else if attr_info.packed {
                self.pick_packed_enum_type(min_v, max_v)
            } else {
                self.pick_default_enum_type(min_v, max_v)
            };

            let info = self.types.enum_mut(eid);
            info.underlying = underlying;
            info.variants = map;
            info.complete = true;
        } else if let Some(u) = explicit_underlying {
            self.types.enum_mut(eid).underlying = u;
        }

        eid
    }

    fn pick_packed_enum_type(&self, min_v: i128, max_v: i128) -> TypeId {
        if min_v >= 0 {
            if max_v <= i128::from(u8::MAX) {
                CTypeArena::UCHAR
            } else if max_v <= i128::from(u16::MAX) {
                CTypeArena::USHORT
            } else if max_v <= i128::from(u32::MAX) {
                CTypeArena::UINT
            } else if max_v <= i128::from(u64::MAX) {
                if self.config.target.pointer_width >= 8 {
                    CTypeArena::ULONG
                } else {
                    CTypeArena::ULLONG
                }
            } else {
                CTypeArena::UINT128
            }
        } else if min_v >= i128::from(i8::MIN) && max_v <= i128::from(i8::MAX) {
            CTypeArena::SCHAR
        } else if min_v >= i128::from(i16::MIN) && max_v <= i128::from(i16::MAX) {
            CTypeArena::SHORT
        } else if min_v >= i128::from(i32::MIN) && max_v <= i128::from(i32::MAX) {
            CTypeArena::INT
        } else if min_v >= i128::from(i64::MIN) && max_v <= i128::from(i64::MAX) {
            if self.config.target.pointer_width >= 8 {
                CTypeArena::LONG
            } else {
                CTypeArena::LLONG
            }
        } else {
            CTypeArena::INT128
        }
    }

    fn pick_default_enum_type(&self, min_v: i128, max_v: i128) -> TypeId {
        if min_v >= i128::from(i32::MIN) && max_v <= i128::from(i32::MAX) {
            CTypeArena::INT
        } else if min_v >= 0 && max_v <= i128::from(u32::MAX) {
            CTypeArena::UINT
        } else if min_v >= i128::from(i64::MIN) && max_v <= i128::from(i64::MAX) {
            if self.config.target.pointer_width >= 8 {
                CTypeArena::LONG
            } else {
                CTypeArena::LLONG
            }
        } else if min_v >= 0 && max_v <= i128::from(u64::MAX) {
            if self.config.target.pointer_width >= 8 {
                CTypeArena::ULONG
            } else {
                CTypeArena::ULLONG
            }
        } else if min_v >= 0 {
            CTypeArena::UINT128
        } else {
            CTypeArena::INT128
        }
    }

    // ========================================================================
    // Declarations & symbol merging
    // ========================================================================

    fn extract_storage(specs: &DeclSpecs, is_file_scope: bool) -> (SymbolStorage, bool) {
        let mut storage = if is_file_scope {
            SymbolStorage::Extern
        } else {
            SymbolStorage::Auto
        };
        let mut explicit = false;
        let mut tls = false;
        for sc in &specs.storage {
            match sc {
                StorageClass::Typedef => {
                    storage = SymbolStorage::Typedef;
                    explicit = true;
                }
                StorageClass::Static => {
                    storage = SymbolStorage::Static;
                    explicit = true;
                }
                StorageClass::Extern => {
                    storage = SymbolStorage::Extern;
                    explicit = true;
                }
                StorageClass::Register => {
                    storage = SymbolStorage::Register;
                    explicit = true;
                }
                StorageClass::Auto => {
                    storage = SymbolStorage::Auto;
                    explicit = true;
                }
                StorageClass::ThreadLocal => tls = true,
                StorageClass::Constexpr => {}
            }
        }
        // Distinguish implicit file-scope tentative definition (no `extern` keyword)
        // from explicit `extern` declaration by keeping `Extern` only when explicitly written.
        let eff = if is_file_scope && !explicit {
            SymbolStorage::Auto
        } else {
            storage
        };
        (eff, tls)
    }

    pub(super) fn check_declaration(&mut self, decl: &Declaration, is_file_scope: bool) {
        let (base_ty, is_auto_type) = self.resolve_decl_specs(&decl.specs, !is_file_scope);
        let (storage, is_tls) = Self::extract_storage(&decl.specs, is_file_scope);
        let spec_attrs = self.parse_attrs(&decl.specs.attrs);
        let spec_align = self.eval_align_specs(&decl.specs.aligns);

        let mut first_sym = None;
        let mut all_syms = Vec::with_capacity(decl.declarators.len());
        for (decl_idx, id_decl) in decl.declarators.iter().enumerate() {
            let sym_id = self.check_init_declarator(
                decl,
                id_decl,
                base_ty,
                is_auto_type,
                storage,
                is_tls,
                &spec_attrs,
                spec_align,
                is_file_scope,
            );
            if let Some(sid) = sym_id {
                if self
                    .fn_pure_written_decls
                    .contains(&(decl.decl_id as u32, decl_idx))
                {
                    self.fn_pure_written_or_addr_taken.insert(sid);
                }
            }
            if first_sym.is_none() {
                first_sym = sym_id;
            }
            all_syms.push(sym_id);
        }
        if !all_syms.is_empty() {
            self.init_decl_symbols.insert(decl.decl_id as u32, all_syms);
        }
        if let Some(slot) = self.decl_symbols.get_mut(decl.decl_id) {
            *slot = first_sym;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_init_declarator(
        &mut self,
        decl: &Declaration,
        id_decl: &InitDeclarator,
        base_ty: TypeId,
        is_auto_type: bool,
        storage: SymbolStorage,
        is_tls: bool,
        spec_attrs: &AttrInfo,
        spec_align: u64,
        is_file_scope: bool,
    ) -> Option<SymbolId> {
        let name = id_decl.declarator.name.clone()?;
        let mut attrs = AttrInfo::default();
        Self::merge_attr_info(&mut attrs, self.parse_attrs(&decl.specs.attrs));
        Self::merge_attr_info(&mut attrs, self.parse_attrs(&id_decl.declarator.attrs));
        for (idx, step) in id_decl.declarator.derived.iter().enumerate() {
            match step {
                DerivedDecl::Array(arr) => {
                    Self::merge_attr_info(&mut attrs, self.parse_attrs(&arr.attrs));
                }
                DerivedDecl::Pointer(_, pattrs) => {
                    let has_later_func = id_decl.declarator.derived[idx + 1..]
                        .iter()
                        .any(|d| matches!(d, DerivedDecl::Func(_) | DerivedDecl::IdentList(_)));
                    if has_later_func {
                        if matches!(
                            id_decl.declarator.derived.first(),
                            Some(DerivedDecl::Func(_) | DerivedDecl::IdentList(_))
                        ) {
                            continue;
                        }
                        let mut p_info = self.parse_attrs(pattrs);
                        p_info.noreturn = false;
                        Self::merge_attr_info(&mut attrs, p_info);
                    } else {
                        Self::merge_attr_info(&mut attrs, self.parse_attrs(pattrs));
                    }
                }
                _ => {}
            }
        }
        Self::merge_attr_info(&mut attrs, self.parse_attrs(&id_decl.attrs));
        attrs.min_align = attrs.min_align.max(spec_align).max(spec_attrs.min_align);

        let mut ty = self.resolve_declarator_type(base_ty, Some(&id_decl.declarator), false);
        if let Some(mode) = attrs.mode.as_deref() {
            if let Some(mapped) = self.types.apply_mode_attr(ty, mode) {
                ty = mapped;
            }
        }

        if is_auto_type {
            if let Some(Initializer::Expr(init_expr)) = &id_decl.init {
                let it = self.check_expr_decayed(init_expr);
                ty = self.types.unqual(it);
            } else {
                self.emit_type_error(
                    format!("`__auto_type` variable `{name}` requires a single initializer"),
                    id_decl.declarator.span.clone(),
                    "provide an initializer expression",
                );
            }
        }

        let is_func = matches!(self.types.get(ty).kind, CTypeKind::Func { .. });
        let kind = if storage == SymbolStorage::Typedef {
            SymbolKind::Typedef
        } else if is_func {
            SymbolKind::Func
        } else {
            SymbolKind::Var
        };
        if kind == SymbolKind::Var && storage != SymbolStorage::Extern {
            self.reject_opaque_builtin(ty, &format!("variable `{name}`"), &id_decl.declarator.span);
        }

        // Validate GNU `cleanup(fn)` attribute on variables.
        let mut cleanup_name = None;
        if kind == SymbolKind::Var {
            if let Some((cb_name, cb_span)) = &attrs.cleanup_fn {
                if is_file_scope
                    || storage == SymbolStorage::Static
                    || storage == SymbolStorage::Extern
                {
                    self.emit_sema_error(
                        format!("`cleanup` attribute ignored on non-automatic variable `{name}`"),
                        cb_span.clone(),
                        "only automatic local variables may use `__attribute__((cleanup(...)))`",
                    );
                } else {
                    match self.sym_scopes.lookup(cb_name).copied() {
                        Some(cb_id) if self.symbols[cb_id.0 as usize].kind == SymbolKind::Func => {
                            self.symbols[cb_id.0 as usize].referenced = true;
                            cleanup_name = Some(cb_name.clone());
                        }
                        Some(_) => {
                            self.emit_sema_error(
                                format!("`cleanup` target `{cb_name}` is not a function"),
                                cb_span.clone(),
                                "specify a function taking a pointer to the variable type",
                            );
                        }
                        None => {
                            self.emit_sema_error(
                                format!("undeclared `cleanup` function `{cb_name}`"),
                                cb_span.clone(),
                                "declare the cleanup callback before referencing it",
                            );
                        }
                    }
                }
            }
        }

        let is_constexpr = decl.specs.storage.contains(&StorageClass::Constexpr);
        let is_tentative = is_file_scope
            && kind == SymbolKind::Var
            && id_decl.init.is_none()
            && storage != SymbolStorage::Extern
            && !is_func
            && matches!(
                self.types.get(ty).kind,
                CTypeKind::Record(_) | CTypeKind::Array { len: None, .. }
            );
        let is_defined = (kind == SymbolKind::Typedef)
            || (kind == SymbolKind::Var && id_decl.init.is_some())
            || (kind == SymbolKind::Var
                && is_file_scope
                && storage != SymbolStorage::Extern
                && !is_tentative)
            || (kind == SymbolKind::Var && !is_file_scope && storage != SymbolStorage::Extern);

        let visibility = attrs
            .visibility
            .unwrap_or_else(|| self.current_visibility());
        let asm_label = id_decl
            .asm_label
            .as_ref()
            .map(|s| String::from_utf8_lossy(&s.bytes).into_owned());

        // C11 §6.2.1p7: a variable declarator is in scope before its initializer.
        let is_gnu_self_init = self.config.standard.is_gnu()
            && !is_file_scope
            && !is_constexpr
            && kind == SymbolKind::Var
            && storage != SymbolStorage::Static
            && storage != SymbolStorage::Extern
            && matches!(&id_decl.init, Some(Initializer::Expr(e)) if {
                let mut cur = e;
                while let ExprKind::Paren(inner) = &cur.kind {
                    cur = inner;
                }
                matches!(&cur.kind, ExprKind::Ident(rhs_name) if rhs_name == &name)
            });

        let pre_sym_id = if !is_auto_type && kind == SymbolKind::Var {
            let id = self.define_or_merge_symbol(SymbolInfo {
                id: SymbolId(0),
                name: name.clone(),
                kind,
                ty,
                storage,
                is_file_scope,
                is_defined,
                is_tentative,
                is_inline: decl.specs.func_specs.is_inline,
                is_gnu_inline: attrs.gnu_inline,
                is_noreturn: decl.specs.func_specs.is_noreturn || attrs.noreturn,
                is_thread_local: is_tls,
                is_weak: attrs.weak,
                is_used: attrs.used,
                is_unused: attrs.unused,
                is_constructor: attrs.constructor,
                is_destructor: attrs.destructor,
                visibility,
                section: attrs.section.clone(),
                alias_target: attrs.alias_target.clone(),
                cleanup_fn: cleanup_name.clone(),
                asm_label: asm_label.clone(),
                min_align: attrs.min_align,
                const_val: None,
                referenced: false,
                span: id_decl.declarator.span.clone(),
            });
            if is_gnu_self_init && self.in_function {
                self.initialized_locals.insert(id);
            }
            Some(id)
        } else {
            None
        };

        let mut constexpr_val: Option<i128> = None;
        let mut init_is_null_ptr = false;
        // Handle initializer checking and array size completion.
        let mut init_failed = false;
        if let Some(init) = &id_decl.init {
            if is_file_scope {
                if let CTypeKind::Record(rid) = self.types.get(ty).kind {
                    if !self.types.record(rid).complete {
                        self.emit_type_error(
                            format!("variable `{name}` has incomplete type"),
                            id_decl.declarator.span.clone(),
                            "complete the struct/union definition before initializing it",
                        );
                        init_failed = true;
                    }
                }
            }
            if !is_auto_type && !init_failed {
                let init_target_ty = if let Some(id) = pre_sym_id {
                    self.symbols[id.0 as usize].ty
                } else {
                    ty
                };
                let (completed, ok) =
                    self.check_initializer(init_target_ty, init, &id_decl.declarator.span, &name);
                ty = completed;
                if !ok {
                    init_failed = true;
                }
            }
            if let Initializer::Expr(e) = init {
                if self.types.is_ptr(ty) && self.is_null_ptr_const(e) {
                    init_is_null_ptr = true;
                }
                if is_constexpr && !init_failed {
                    match self.eval_const_expr(e) {
                        Some(cv) => {
                            constexpr_val = cv.as_i128();
                        }
                        None => {
                            self.diags.push_boxed(type_error(
                                "E-C23-CONSTEXPR",
                                format!(
                                    "`constexpr` variable `{name}` initializer is not a constant expression"
                                ),
                                e.span.clone(),
                                "initialize `constexpr` objects with a compile-time constant expression",
                            ));
                            init_failed = true;
                        }
                    }
                }
            } else if is_constexpr {
                self.diags.push_boxed(type_error(
                    "E-C23-CONSTEXPR",
                    format!(
                        "`constexpr` variable `{name}` initializer is not a constant expression"
                    ),
                    id_decl.declarator.span.clone(),
                    "initialize `constexpr` objects with a compile-time constant expression",
                ));
                init_failed = true;
            }
        }

        let sym_id = if let Some(id) = pre_sym_id {
            if matches!(
                self.types.get(self.symbols[id.0 as usize].ty).kind,
                CTypeKind::Array { len: None, .. }
            ) && self.symbols[id.0 as usize].ty != ty
            {
                self.symbols[id.0 as usize].ty = ty;
            }
            if constexpr_val.is_some() {
                self.symbols[id.0 as usize].const_val = constexpr_val;
            }
            id
        } else {
            self.define_or_merge_symbol(SymbolInfo {
                id: SymbolId(0),
                name: name.clone(),
                kind,
                ty,
                storage,
                is_file_scope,
                is_defined,
                is_tentative,
                is_inline: decl.specs.func_specs.is_inline,
                is_gnu_inline: attrs.gnu_inline,
                is_noreturn: decl.specs.func_specs.is_noreturn || attrs.noreturn,
                is_thread_local: is_tls,
                is_weak: attrs.weak,
                is_used: attrs.used,
                is_unused: attrs.unused,
                is_constructor: attrs.constructor,
                is_destructor: attrs.destructor,
                visibility,
                section: attrs.section,
                alias_target: attrs.alias_target,
                cleanup_fn: cleanup_name,
                asm_label,
                min_align: attrs.min_align,
                const_val: constexpr_val,
                referenced: false,
                span: id_decl.declarator.span.clone(),
            })
        };

        if is_constexpr {
            self.constexpr_syms.insert(sym_id);
        }
        if attrs.nodiscard {
            self.nodiscard_syms.insert(sym_id);
        }
        if attrs.deprecated {
            self.deprecated_syms.insert(sym_id);
        }

        if is_tentative {
            self.tentative_spans
                .insert(sym_id, id_decl.declarator.span.clone());
            self.pending_tentative.push(TentativeEntry {
                sym_id,
                span: id_decl.declarator.span.clone(),
            });
        }

        if init_failed && !is_file_scope {
            self.poisoned_locals.insert(sym_id);
        }
        if !is_file_scope
            && kind == SymbolKind::Var
            && storage != SymbolStorage::Extern
            && self.in_function
        {
            self.current_fn_locals.push(sym_id);
            if id_decl.init.is_some()
                || storage == SymbolStorage::Static
                || matches!(
                    self.types.get(ty).kind,
                    CTypeKind::Array { .. } | CTypeKind::Record(_)
                )
            {
                self.initialized_locals.insert(sym_id);
            }
            if id_decl.init.is_some() {
                self.written_locals.insert(sym_id);
                if let Some(Initializer::Expr(init_e)) = &id_decl.init {
                    self.record_const_local(sym_id, init_e, ty);
                } else {
                    self.const_locals.remove(&sym_id);
                }
            }
            if init_is_null_ptr {
                self.null_ptr_locals.insert(sym_id);
            }
        }

        Some(sym_id)
    }

    fn define_or_merge_symbol(&mut self, incoming: SymbolInfo) -> SymbolId {
        self.define_or_merge_symbol_inner(incoming, false)
    }

    fn define_or_merge_symbol_at_file_scope(&mut self, mut incoming: SymbolInfo) -> SymbolId {
        incoming.is_file_scope = true;
        self.define_or_merge_symbol_inner(incoming, true)
    }

    fn define_or_merge_symbol_inner(
        &mut self,
        incoming: SymbolInfo,
        force_file_scope: bool,
    ) -> SymbolId {
        let name = incoming.name.clone();
        let is_block_extern = !force_file_scope
            && !incoming.is_file_scope
            && incoming.storage == SymbolStorage::Extern;
        let existing_id = if force_file_scope {
            self.sym_scopes.root().and_then(|r| r.get(&name).copied())
        } else if incoming.is_file_scope {
            self.sym_scopes.lookup_in_current(&name).copied()
        } else if is_block_extern {
            self.sym_scopes.root().and_then(|r| r.get(&name).copied())
        } else {
            None
        };

        if let Some(eid) = existing_id {
            let ex = self.symbols[eid.0 as usize].clone();
            // Conflicting symbol kinds (e.g. function vs variable, typedef vs variable).
            if ex.kind != incoming.kind {
                self.emit_type_error(
                    format!("redefinition of `{name}` as a different kind of symbol"),
                    incoming.span.clone(),
                    "rename one of the conflicting declarations",
                );
                if is_block_extern {
                    self.sym_scopes.define(name, eid);
                }
                return eid;
            }
            // Typedef redeclarations must have compatible types (C11 §6.7p3).
            if ex.kind == SymbolKind::Typedef {
                if !self.types.types_compatible(ex.ty, incoming.ty)
                    && !matches!(self.types.get(ex.ty).kind, CTypeKind::Error)
                    && !matches!(self.types.get(incoming.ty).kind, CTypeKind::Error)
                {
                    self.emit_type_error(
                        format!("typedef redefinition with different types for `{name}`"),
                        incoming.span.clone(),
                        "ensure duplicate typedefs refer to compatible types",
                    );
                }
                return eid;
            }
            if matches!(ex.kind, SymbolKind::Var | SymbolKind::Func) {
                let merged_ty = self.merge_types(ex.ty, incoming.ty, &incoming.span, &name);
                if is_block_extern {
                    self.symbols[eid.0 as usize].ty = merged_ty;
                    self.sym_scopes.define(name, eid);
                    return eid;
                }
                // ISO C11 §6.2.2p4 / §6.2.2p7: `static` after non-static declaration is invalid.
                if ex.storage != SymbolStorage::Static && incoming.storage == SymbolStorage::Static
                {
                    self.emit_type_error(
                        format!("static declaration of `{name}` follows non-static declaration"),
                        incoming.span.clone(),
                        "add `static` to the earlier declaration or remove it here",
                    );
                }
                let sym = &mut self.symbols[eid.0 as usize];
                sym.ty = merged_ty;
                if incoming.is_defined {
                    sym.is_defined = true;
                    sym.is_tentative = false;
                } else if incoming.is_tentative && !sym.is_defined {
                    sym.is_tentative = true;
                    sym.span = incoming.span.clone();
                }
                sym.is_inline |= incoming.is_inline;
                sym.is_gnu_inline |= incoming.is_gnu_inline;
                sym.is_noreturn |= incoming.is_noreturn;
                sym.is_thread_local |= incoming.is_thread_local;
                sym.is_weak |= incoming.is_weak;
                sym.is_used |= incoming.is_used;
                sym.is_unused |= incoming.is_unused;
                sym.is_constructor |= incoming.is_constructor;
                sym.is_destructor |= incoming.is_destructor;
                if incoming.visibility != Visibility::Default {
                    sym.visibility = incoming.visibility;
                }
                if incoming.section.is_some() {
                    sym.section = incoming.section;
                }
                if incoming.alias_target.is_some() {
                    sym.alias_target = incoming.alias_target;
                }
                if incoming.asm_label.is_some() {
                    sym.asm_label = incoming.asm_label;
                }
                sym.min_align = sym.min_align.max(incoming.min_align);
                return eid;
            }
        }

        let id = self.alloc_symbol(incoming);
        if force_file_scope {
            if let Some(root) = self.sym_scopes.root_mut() {
                root.insert(name, id);
            }
        } else {
            self.sym_scopes.define(name, id);
        }
        id
    }

    fn merge_types(&mut self, a: TypeId, b: TypeId, span: &SourceSpan, name: &str) -> TypeId {
        if a == b || matches!(self.types.get(a).kind, CTypeKind::Error) {
            return b;
        }
        if matches!(self.types.get(b).kind, CTypeKind::Error) {
            return a;
        }
        match (
            self.types.get(a).kind.clone(),
            self.types.get(b).kind.clone(),
        ) {
            (CTypeKind::Array { elem: ea, len: la }, CTypeKind::Array { elem: eb, len: lb }) => {
                if self.types.types_compatible(ea, eb) {
                    let len = la.or(lb);
                    self.types.array_of(ea, len)
                } else {
                    self.emit_type_error(
                        format!("conflicting array types for `{name}`"),
                        span.clone(),
                        "ensure all declarations have compatible element types",
                    );
                    b
                }
            }
            (
                CTypeKind::Func {
                    ret: ra,
                    params: pa,
                    variadic: va,
                },
                CTypeKind::Func {
                    ret: rb,
                    params: pb,
                    variadic: vb,
                },
            ) => {
                if pa.is_empty() && !va && !pb.is_empty() {
                    return self.types.func_type(rb, pb, vb);
                }
                if pb.is_empty() && !vb && !pa.is_empty() {
                    return self.types.func_type(ra, pa, va);
                }
                if self.types.types_compatible(a, b) {
                    a
                } else {
                    self.emit_type_error(
                        format!("conflicting types for function `{name}`"),
                        span.clone(),
                        "match the prototype parameter and return types",
                    );
                    a
                }
            }
            _ => {
                if self.types.types_compatible(a, b) {
                    a
                } else {
                    self.emit_type_error(
                        format!("conflicting types for `{name}`"),
                        span.clone(),
                        "ensure all declarations of this symbol have compatible types",
                    );
                    a
                }
            }
        }
    }

    pub(super) fn check_initializer(
        &mut self,
        target_ty: TypeId,
        init: &Initializer,
        span: &SourceSpan,
        name: &str,
    ) -> (TypeId, bool) {
        if !self.enter_depth(span) {
            return (target_ty, false);
        }
        let res = self.check_initializer_inner(target_ty, init, span, name);
        self.leave_depth();
        res
    }

    fn check_initializer_inner(
        &mut self,
        target_ty: TypeId,
        init: &Initializer,
        _span: &SourceSpan,
        _name: &str,
    ) -> (TypeId, bool) {
        match init {
            Initializer::Expr(expr) => {
                if let (CTypeKind::Array { elem, len: None }, ExprKind::Str(parts)) =
                    (self.types.get(target_ty).kind.clone(), &expr.kind)
                {
                    let total_units = string_code_unit_count(parts);
                    let ty = self.types.array_of(elem, Some(total_units + 1));
                    let _ = self.check_expr_raw(expr);
                    return (ty, true);
                }
                let rhs_ty = self.check_expr_decayed(expr);
                let ok = self.check_assignable(target_ty, rhs_ty, expr, &expr.span);
                if (self.types.is_int(rhs_ty) || self.types.is_float(rhs_ty))
                    && !self.const_values.contains_key(&(expr.expr_id as u32))
                {
                    if let Some((val, _)) = self.eval_const_inner(expr) {
                        self.const_values.insert(expr.expr_id as u32, val);
                    }
                }
                (target_ty, ok)
            }
            Initializer::List(items, _) => {
                // Handle `char s[] = { "hello" };` (braced string literal for incomplete array).
                if let CTypeKind::Array { elem, len: None } = self.types.get(target_ty).kind.clone()
                {
                    if items.len() == 1 && items[0].designators.is_empty() {
                        if let Initializer::Expr(expr) = &items[0].init {
                            if let ExprKind::Str(parts) = &expr.kind {
                                if self.types.is_int(elem) {
                                    let total_units = string_code_unit_count(parts);
                                    let ty = self.types.array_of(elem, Some(total_units + 1));
                                    let _ = self.check_expr_raw(expr);
                                    return (ty, true);
                                }
                            }
                        }
                    }
                }

                let mut max_idx = 0u64;
                let mut cur_idx = 0u64;
                let mut cur_field_idx = 0usize;
                let mut all_ok = true;
                let is_array = matches!(self.types.get(target_ty).kind, CTypeKind::Array { .. });

                for item in items {
                    let elem_ty = if !item.designators.is_empty() {
                        let mut active_ty = target_ty;
                        let mut designator_ok = true;
                        for (di, des) in item.designators.iter().enumerate() {
                            match des {
                                crate::c_v2::Designator::Index(idx_e, dspan) => {
                                    match self.eval_const_expr(idx_e) {
                                        Some(cv) => {
                                            if let Some(iv) = cv.as_i128() {
                                                if iv < 0 {
                                                    self.emit_type_error(
                                                        "array designator index must be non-negative",
                                                        dspan.clone(),
                                                        "use a non-negative integer constant index",
                                                    );
                                                    designator_ok = false;
                                                    all_ok = false;
                                                } else {
                                                    let u = iv as u64;
                                                    if di == 0 {
                                                        cur_idx = u;
                                                    }
                                                }
                                            } else {
                                                designator_ok = false;
                                                all_ok = false;
                                            }
                                        }
                                        None => {
                                            designator_ok = false;
                                            all_ok = false;
                                        }
                                    }
                                    active_ty = match self.types.get(active_ty).kind.clone() {
                                        CTypeKind::Array { elem, .. } => elem,
                                        _ => CTypeArena::ERROR,
                                    };
                                }
                                crate::c_v2::Designator::IndexRange(lo_e, hi_e, dspan) => {
                                    let lo_v = self.eval_const_expr(lo_e).and_then(|v| v.as_i128());
                                    let hi_v = self.eval_const_expr(hi_e).and_then(|v| v.as_i128());
                                    match (lo_v, hi_v) {
                                        (Some(lo), Some(hi)) if lo >= 0 && hi >= lo => {
                                            if di == 0 {
                                                cur_idx = hi as u64;
                                            }
                                        }
                                        _ => {
                                            self.emit_type_error(
                                                "invalid array designator range",
                                                dspan.clone(),
                                                "ensure range bounds are non-negative with lo <= hi",
                                            );
                                            designator_ok = false;
                                            all_ok = false;
                                        }
                                    }
                                    active_ty = match self.types.get(active_ty).kind.clone() {
                                        CTypeKind::Array { elem, .. } => elem,
                                        _ => CTypeArena::ERROR,
                                    };
                                }
                                crate::c_v2::Designator::Field(fname, dspan) => {
                                    if let CTypeKind::Record(rid) = self.types.get(active_ty).kind {
                                        if let Some(found) = self.types.lookup_field(rid, fname) {
                                            if di == 0 {
                                                if let Some(&top_idx) = found.path.first() {
                                                    cur_field_idx = top_idx;
                                                }
                                            }
                                            active_ty = found.ty;
                                        } else {
                                            if self.types.record(rid).complete {
                                                self.emit_type_error(
                                                    format!("record has no member named `{fname}`"),
                                                    dspan.clone(),
                                                    "check the field name on the struct/union",
                                                );
                                            }
                                            active_ty = CTypeArena::ERROR;
                                            designator_ok = false;
                                            all_ok = false;
                                        }
                                    } else {
                                        self.emit_type_error(
                                            format!("field designator `.{fname}` used on non-record type"),
                                            dspan.clone(),
                                            "use a field designator only on a struct or union",
                                        );
                                        active_ty = CTypeArena::ERROR;
                                        designator_ok = false;
                                        all_ok = false;
                                    }
                                }
                            }
                        }
                        if designator_ok {
                            active_ty
                        } else {
                            CTypeArena::ERROR
                        }
                    } else {
                        match self.types.get(target_ty).kind.clone() {
                            CTypeKind::Array { elem, .. } => elem,
                            CTypeKind::Record(rid) => {
                                let fields = self.types.record(rid).fields.clone();
                                if cur_field_idx < fields.len() {
                                    fields[cur_field_idx].ty
                                } else {
                                    CTypeArena::ERROR
                                }
                            }
                            _ => target_ty,
                        }
                    };

                    match &item.init {
                        Initializer::Expr(e) => {
                            let rhs_ty = self.check_expr_decayed(e);
                            let elem_is_record =
                                matches!(self.types.get(elem_ty).kind, CTypeKind::Record(_));
                            let rhs_is_record =
                                matches!(self.types.get(rhs_ty).kind, CTypeKind::Record(_));
                            // Allow brace elision for scalar initializing a record member,
                            // but always reject mismatched records or record-to-scalar.
                            if !(elem_is_record && !rhs_is_record)
                                && !self.check_assignable(elem_ty, rhs_ty, e, &e.span)
                            {
                                all_ok = false;
                            }
                        }
                        Initializer::List(..) => {
                            let (_, ok) =
                                self.check_initializer(elem_ty, &item.init, &item.span, "");
                            all_ok &= ok;
                        }
                    }

                    if is_array {
                        if let CTypeKind::Array {
                            elem,
                            len: Some(arr_len),
                        } = self.types.get(target_ty).kind
                        {
                            let elem_u = self.types.unqual(elem);
                            let is_braced = matches!(item.init, Initializer::List(..));
                            let elem_is_agg = matches!(
                                self.types.get(elem_u).kind,
                                CTypeKind::Array { .. } | CTypeKind::Record(_)
                            );
                            if cur_idx >= arr_len && (is_braced || !elem_is_agg) {
                                self.diags.push_boxed(type_error(
                                    "E-TYPE-ARRAY-INIT",
                                    format!(
                                        "excess elements in array initializer (array length is {arr_len})"
                                    ),
                                    item.span.clone(),
                                    format!(
                                        "provide at most {arr_len} element(s) or omit the array bound"
                                    ),
                                ));
                                all_ok = false;
                            }
                        }
                        match cur_idx.checked_add(1) {
                            Some(next) => {
                                cur_idx = next;
                                max_idx = max_idx.max(next);
                            }
                            None => {
                                self.emit_type_error(
                                    "array designator index overflows addressable array size",
                                    item.span.clone(),
                                    "use a smaller array index constant",
                                );
                                max_idx = u64::MAX;
                                all_ok = false;
                            }
                        }
                    } else if let CTypeKind::Record(rid) = self.types.get(target_ty).kind {
                        if self.types.record(rid).kind == crate::c_v2::RecordKind::Struct {
                            cur_field_idx = cur_field_idx.saturating_add(1);
                        }
                    }
                }
                if let CTypeKind::Array { elem, len: None } = self.types.get(target_ty).kind.clone()
                {
                    (self.types.array_of(elem, Some(max_idx.max(1))), all_ok)
                } else {
                    (target_ty, all_ok)
                }
            }
        }
    }

    pub(super) fn resolve_label_key(&self, name: &str) -> String {
        for scope in self.local_label_scopes.iter().rev() {
            if let Some(key) = scope.get(name) {
                return key.clone();
            }
        }
        name.to_owned()
    }

    fn eval_null_ptr_int_const(&mut self, expr: &Expr, depth: usize) -> Option<(ConstVal, TypeId)> {
        if depth > MAX_SEMA_DEPTH {
            return None;
        }
        let next = depth + 1;
        match &expr.kind {
            ExprKind::Paren(inner) => self.eval_null_ptr_int_const(inner, next),
            ExprKind::Int(lit) => {
                let ty = self.int_lit_type(lit);
                Some((self.cast_const_val(ConstVal::UInt(lit.value), ty), ty))
            }
            ExprKind::Char(ch) => Some(self.char_lit_val(ch)),
            ExprKind::Bool(b) => Some((ConstVal::Int(i128::from(*b)), CTypeArena::BOOL)),
            ExprKind::Ident(name) => {
                let sym_id = self.sym_scopes.lookup(name).copied()?;
                let sym = &self.symbols[sym_id.0 as usize];
                if sym.kind == SymbolKind::EnumConst || self.constexpr_syms.contains(&sym_id) {
                    let ty = sym.ty;
                    if !self.types.is_int(ty) {
                        return None;
                    }
                    let raw = sym.const_val?;
                    Some((self.cast_const_val(ConstVal::Int(raw), ty), ty))
                } else {
                    None
                }
            }
            ExprKind::SizeofType(tn) => {
                let ty = self.type_name_types.get(tn.type_name_id).copied()?;
                if matches!(self.types.get(ty).kind, CTypeKind::Error) {
                    return None;
                }
                let sz = self.sizeof_for_expr(ty)?;
                Some((ConstVal::UInt(u128::from(sz)), self.size_t_type()))
            }
            ExprKind::SizeofExpr(_)
            | ExprKind::AlignofExpr(_)
            | ExprKind::AlignofType(_)
            | ExprKind::Offsetof(..)
            | ExprKind::TypesCompatibleP(..) => {
                let cv = self.const_values.get(&(expr.expr_id as u32)).copied()?;
                Some((cv, self.size_t_type()))
            }
            ExprKind::Cast(tn, inner) => {
                let raw_t = self.type_name_types.get(tn.type_name_id).copied()?;
                let ty = self.types.unqual(raw_t);
                if !self.types.is_int(ty) {
                    return None;
                }
                let (v, _) = self.eval_null_ptr_int_const(inner, next)?;
                Some((self.cast_const_val(v, ty), ty))
            }
            ExprKind::Unary(op, inner) => {
                let (v, ty) = self.eval_null_ptr_int_const(inner, next)?;
                if !self.types.is_int(ty) {
                    return None;
                }
                let pty = self.types.int_promote(ty);
                let cv = self.cast_const_val(v, pty);
                let res = match op {
                    UnaryOp::Plus => cv,
                    UnaryOp::Minus => match cv {
                        ConstVal::Int(i) => ConstVal::Int(i.wrapping_neg()),
                        ConstVal::UInt(u) => ConstVal::UInt(u.wrapping_neg()),
                        ConstVal::Float(_) => return None,
                    },
                    UnaryOp::BitNot => match cv {
                        ConstVal::Int(i) => ConstVal::Int(!i),
                        ConstVal::UInt(u) => ConstVal::UInt(!u),
                        ConstVal::Float(_) => return None,
                    },
                    UnaryOp::LogNot => {
                        return Some((
                            ConstVal::Int(i128::from(!cv.is_nonzero())),
                            CTypeArena::INT,
                        ));
                    }
                    _ => return None,
                };
                Some((self.cast_const_val(res, pty), pty))
            }
            ExprKind::Binary(op, lhs, rhs) => {
                let (lv, lt) = self.eval_null_ptr_int_const(lhs, next)?;
                if !self.types.is_int(lt) {
                    return None;
                }
                if *op == BinaryOp::LogAnd {
                    if !lv.is_nonzero() {
                        return Some((ConstVal::Int(0), CTypeArena::INT));
                    }
                    let (rv, rt) = self.eval_null_ptr_int_const(rhs, next)?;
                    if !self.types.is_int(rt) {
                        return None;
                    }
                    return Some((ConstVal::Int(i128::from(rv.is_nonzero())), CTypeArena::INT));
                }
                if *op == BinaryOp::LogOr {
                    if lv.is_nonzero() {
                        return Some((ConstVal::Int(1), CTypeArena::INT));
                    }
                    let (rv, rt) = self.eval_null_ptr_int_const(rhs, next)?;
                    if !self.types.is_int(rt) {
                        return None;
                    }
                    return Some((ConstVal::Int(i128::from(rv.is_nonzero())), CTypeArena::INT));
                }
                let (rv, rt) = self.eval_null_ptr_int_const(rhs, next)?;
                if !self.types.is_int(rt) {
                    return None;
                }
                let common = self.types.usual_arith(lt, rt);
                let l = self.cast_const_val(lv, common).as_i128()?;
                let r = self.cast_const_val(rv, common).as_i128()?;
                let val = match op {
                    BinaryOp::Add => l.wrapping_add(r),
                    BinaryOp::Sub => l.wrapping_sub(r),
                    BinaryOp::Mul => l.wrapping_mul(r),
                    BinaryOp::Div => (r != 0).then(|| l.wrapping_div(r))?,
                    BinaryOp::Rem => (r != 0).then(|| l.wrapping_rem(r))?,
                    BinaryOp::BitAnd => l & r,
                    BinaryOp::BitOr => l | r,
                    BinaryOp::BitXor => l ^ r,
                    BinaryOp::Shl => {
                        let res_ty = self.types.int_promote(lt);
                        let ll = self.cast_const_val(lv, res_ty).as_u128()?;
                        let sh = rv.as_u128()?;
                        let bits = self.types.int_bit_width(res_ty);
                        let v = if sh >= u128::from(bits) {
                            0
                        } else {
                            ll.wrapping_shl(sh as u32)
                        };
                        return Some((self.cast_const_val(ConstVal::UInt(v), res_ty), res_ty));
                    }
                    BinaryOp::Shr => {
                        let res_ty = self.types.int_promote(lt);
                        let sh = rv.as_u128()?;
                        let bits = self.types.int_bit_width(res_ty);
                        let signed = self.types.is_signed_int(res_ty);
                        let v = if sh >= u128::from(bits) {
                            if signed && self.cast_const_val(lv, res_ty).as_i128()? < 0 {
                                ConstVal::Int(-1)
                            } else {
                                ConstVal::Int(0)
                            }
                        } else if signed {
                            ConstVal::Int(self.cast_const_val(lv, res_ty).as_i128()? >> (sh as u32))
                        } else {
                            ConstVal::UInt(
                                self.cast_const_val(lv, res_ty).as_u128()? >> (sh as u32),
                            )
                        };
                        return Some((self.cast_const_val(v, res_ty), res_ty));
                    }
                    BinaryOp::Eq => {
                        return Some((ConstVal::Int(i128::from(l == r)), CTypeArena::INT));
                    }
                    BinaryOp::Ne => {
                        return Some((ConstVal::Int(i128::from(l != r)), CTypeArena::INT));
                    }
                    BinaryOp::Lt => {
                        return Some((ConstVal::Int(i128::from(l < r)), CTypeArena::INT));
                    }
                    BinaryOp::Le => {
                        return Some((ConstVal::Int(i128::from(l <= r)), CTypeArena::INT));
                    }
                    BinaryOp::Gt => {
                        return Some((ConstVal::Int(i128::from(l > r)), CTypeArena::INT));
                    }
                    BinaryOp::Ge => {
                        return Some((ConstVal::Int(i128::from(l >= r)), CTypeArena::INT));
                    }
                    BinaryOp::LogAnd | BinaryOp::LogOr => return None,
                };
                Some((self.cast_const_val(ConstVal::Int(val), common), common))
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                let (cv, _) = self.eval_null_ptr_int_const(cond, next)?;
                if cv.is_nonzero() {
                    match then_expr {
                        Some(t) => self.eval_null_ptr_int_const(t, next),
                        None => Some((cv, CTypeArena::INT)),
                    }
                } else {
                    self.eval_null_ptr_int_const(else_expr, next)
                }
            }
            _ => None,
        }
    }

    pub(super) fn is_null_ptr_const(&mut self, expr: &Expr) -> bool {
        if !self.enter_depth(&expr.span) {
            return false;
        }
        let res = match &expr.kind {
            ExprKind::Nullptr => true,
            ExprKind::Int(i) => i.value == 0,
            ExprKind::Paren(inner) => self.is_null_ptr_const(inner),
            ExprKind::Cast(tn, inner) => {
                let raw_t = self.resolve_type_name(tn);
                let t = self.types.unqual(raw_t);
                if matches!(self.types.get(t).kind, CTypeKind::Ptr(p) if matches!(self.types.get(p).kind, CTypeKind::Void))
                {
                    self.is_null_ptr_const(inner)
                } else if self.types.is_int(t) {
                    self.eval_null_ptr_int_const(expr, 0)
                        .is_some_and(|(v, _)| v.as_i128() == Some(0))
                } else {
                    false
                }
            }
            _ => self
                .eval_null_ptr_int_const(expr, 0)
                .is_some_and(|(v, ty)| self.types.is_int(ty) && v.as_i128() == Some(0)),
        };
        self.leave_depth();
        res
    }

    pub(super) fn check_assignable(
        &mut self,
        lhs_ty: TypeId,
        rhs_ty: TypeId,
        rhs_expr: &Expr,
        span: &SourceSpan,
    ) -> bool {
        if matches!(self.types.get(lhs_ty).kind, CTypeKind::Error)
            || matches!(self.types.get(rhs_ty).kind, CTypeKind::Error)
        {
            return true;
        }
        if self.reject_opaque_builtin(lhs_ty, "assignment or return", span)
            || self.reject_opaque_builtin(rhs_ty, "assignment or return", span)
        {
            return false;
        }
        let lk = self.types.get(lhs_ty).kind.clone();
        let rk = self.types.get(rhs_ty).kind.clone();
        let mut inner_rhs = rhs_expr;
        while let ExprKind::Paren(e) = &inner_rhs.kind {
            inner_rhs = e;
        }
        if matches!(inner_rhs.kind, ExprKind::Nullptr)
            && !matches!(lk, CTypeKind::Ptr(_) | CTypeKind::Bool)
            && self.config.standard.is_c23()
        {
            self.emit_type_error(
                "cannot implicitly convert `nullptr` to non-pointer type",
                span.clone(),
                "assign `nullptr` only to pointer types or `nullptr_t`",
            );
            return false;
        }
        match (&lk, &rk) {
            (CTypeKind::Ptr(lp), CTypeKind::Ptr(rp)) => {
                if !matches!(inner_rhs.kind, ExprKind::Str(_)) {
                    let l_ty = self.types.get(*lp);
                    let r_ty = self.types.get(*rp);
                    let discards_const = r_ty.is_const && !l_ty.is_const;
                    let discards_volatile = r_ty.is_volatile && !l_ty.is_volatile;
                    if discards_const || discards_volatile {
                        let qual = if discards_const && discards_volatile {
                            "const volatile"
                        } else if discards_const {
                            "const"
                        } else {
                            "volatile"
                        };
                        self.diags.push_boxed(type_error(
                            "E-TYPE-QUALIFIER-DISCARD",
                            format!(
                                "implicit pointer conversion discards `{qual}` qualifier from target type"
                            ),
                            span.clone(),
                            format!("preserve `{qual}` on the destination pointer type or cast explicitly"),
                        ));
                        return false;
                    }
                }
                true
            }
            (CTypeKind::Record(la), CTypeKind::Record(rb)) => {
                if la == rb {
                    return true;
                }
                if self.types.is_transparent_union(*la) {
                    let fields = self.types.record(*la).fields.clone();
                    let rhs_u = self.types.unqual(rhs_ty);
                    if fields.iter().any(|f| {
                        let f_u = self.types.unqual(f.ty);
                        self.types.types_compatible(f_u, rhs_u)
                    }) {
                        return true;
                    }
                }
                self.emit_type_error(
                    "incompatible record types in assignment or initialization",
                    span.clone(),
                    "assign values of the same struct/union type",
                );
                false
            }
            (CTypeKind::Record(la), _) => {
                if self.types.is_transparent_union(*la) {
                    let fields = self.types.record(*la).fields.clone();
                    if fields.iter().any(|f| {
                        self.types.is_ptr(f.ty) && self.types.is_ptr(rhs_ty)
                            || self.types.is_int(f.ty) && self.types.is_int(rhs_ty)
                            || self.is_null_ptr_const(rhs_expr)
                    }) {
                        return true;
                    }
                }
                self.emit_type_error(
                    "cannot assign scalar value to record type",
                    span.clone(),
                    "use a value or compound initializer of the record type",
                );
                false
            }
            (_, CTypeKind::Record(_)) => {
                self.emit_type_error(
                    "cannot assign record value to scalar type",
                    span.clone(),
                    "extract a scalar field from the struct/union",
                );
                false
            }
            _ => {
                let lhs_unqual = self.types.unqual(lhs_ty);
                if self.types.is_int(lhs_ty)
                    && !matches!(self.types.get(lhs_unqual).kind, CTypeKind::Bool)
                {
                    let lhs_bits = self.types.sizeof(lhs_ty).unwrap_or(0) * 8;
                    if self.types.is_float(rhs_ty) && self.eval_const_expr_quiet(rhs_expr).is_none()
                    {
                        self.emit_warning(
                            "W-C11-IMPLICIT-NARROWING",
                            "implicit conversion from floating-point to integer truncates fractional part",
                            span.clone(),
                            "add an explicit cast if truncation is intended",
                        );
                    } else if self.types.is_int(rhs_ty)
                        && self.eval_const_expr_quiet(rhs_expr).is_none()
                    {
                        let rhs_bits = self.types.sizeof(rhs_ty).unwrap_or(0) * 8;
                        if rhs_bits > lhs_bits && lhs_bits > 0 {
                            self.emit_warning(
                                "W-C11-IMPLICIT-NARROWING",
                                format!(
                                    "implicit narrowing conversion from {rhs_bits}-bit integer to {lhs_bits}-bit integer"
                                ),
                                span.clone(),
                                "add an explicit cast if truncation is intended",
                            );
                        }
                    }
                }
                true
            }
        }
    }

    // ========================================================================
    // Function definitions & statements
    // ========================================================================

    pub(super) fn check_func_def(&mut self, fdef: &FuncDef) {
        let (base_ret, _) = self.resolve_decl_specs(&fdef.specs, false);
        let mut attrs = AttrInfo::default();
        Self::merge_attr_info(&mut attrs, self.parse_attrs(&fdef.specs.attrs));
        Self::merge_attr_info(&mut attrs, self.parse_attrs(&fdef.declarator.attrs));
        for (idx, step) in fdef.declarator.derived.iter().enumerate() {
            if let DerivedDecl::Pointer(_, pattrs) = step {
                let has_later_func = fdef.declarator.derived[idx + 1..]
                    .iter()
                    .any(|d| matches!(d, DerivedDecl::Func(_) | DerivedDecl::IdentList(_)));
                if !has_later_func {
                    Self::merge_attr_info(&mut attrs, self.parse_attrs(pattrs));
                }
            }
        }
        let name = fdef
            .declarator
            .name
            .clone()
            .unwrap_or_else(|| "<anon>".to_owned());
        let (storage, is_tls) = Self::extract_storage(&fdef.specs, true);
        let visibility = attrs
            .visibility
            .unwrap_or_else(|| self.current_visibility());

        let prev_ret = self.current_ret_type;
        let prev_main = self.current_fn_is_main;
        let prev_params = std::mem::take(&mut self.current_fn_params);
        let prev_locals = std::mem::take(&mut self.current_fn_locals);
        let prev_in_fn = self.in_function;
        let prev_break_stack = std::mem::take(&mut self.break_stack);
        let prev_const_locals = std::mem::take(&mut self.const_locals);
        let prev_addr_taken = std::mem::take(&mut self.addr_taken_locals);
        let prev_initialized_locals = std::mem::take(&mut self.initialized_locals);
        let prev_read_locals = std::mem::take(&mut self.read_locals);
        let prev_written_locals = std::mem::take(&mut self.written_locals);
        let prev_null_ptr_locals = std::mem::take(&mut self.null_ptr_locals);
        let prev_poisoned_locals = std::mem::take(&mut self.poisoned_locals);
        let prev_pure_written_decls = std::mem::take(&mut self.fn_pure_written_decls);
        let prev_pure_written_syms = std::mem::take(&mut self.fn_pure_written_or_addr_taken);
        let prev_has_goto = std::mem::replace(&mut self.fn_has_goto, false);
        let prev_seen_label = std::mem::replace(&mut self.seen_label_in_fn, false);
        let prev_reachable_labels = std::mem::take(&mut self.reachable_labels);
        let prev_has_addr_label = std::mem::replace(&mut self.fn_has_addr_label, false);
        let prev_label_goto_edges = std::mem::take(&mut self.label_goto_edges);
        let prev_local_label_scopes = std::mem::take(&mut self.local_label_scopes);
        let prev_next_local_label_id = std::mem::replace(&mut self.next_local_label_id, 0);
        let prev_active_label_edges = std::mem::take(&mut self.active_label_edges);
        let prev_entering_term = self.entering_after_terminated;
        let prev_uneval_depth = self.unevaluated_depth;
        self.entering_after_terminated = false;
        self.unevaluated_depth = 0;
        self.current_fn_is_main = name == "main";
        self.in_function = true;

        // Push function prototype + body scope ONCE before resolving parameters so that
        // parameter tags do not leak into file scope and `#pragma pack` advances once.
        self.sym_scopes.push();
        self.tag_scopes.push();

        let mut param_sym_ids: Vec<SymbolId> = Vec::new();
        let mut func_ty = base_ret;
        let mut derived_depth = 0usize;
        for (idx, step) in fdef.declarator.derived.iter().enumerate().rev() {
            derived_depth += 1;
            if derived_depth > MAX_SEMA_DEPTH {
                self.diags.push_boxed(bind_error(
                    "E-C-DEPTH-01",
                    format!("declarator nesting depth exceeded maximum ({MAX_SEMA_DEPTH})"),
                    fdef.declarator.span.clone(),
                    "simplify deeply nested declarators",
                ));
                func_ty = CTypeArena::ERROR;
                break;
            }
            match step {
                DerivedDecl::Pointer(q, _) => {
                    let ptr = self.types.ptr_to(func_ty);
                    func_ty = self.apply_qualifiers_checked(ptr, *q, &fdef.declarator.span);
                }
                DerivedDecl::Array(arr) => {
                    self.reject_opaque_builtin(func_ty, "array element", &fdef.declarator.span);
                    let len = if let Some(sz_expr) = &arr.size {
                        self.eval_const_expr(sz_expr).and_then(|v| v.as_u64())
                    } else {
                        None
                    };
                    func_ty = self.types.array_of(func_ty, len);
                }
                DerivedDecl::Func(plist) if idx == 0 => {
                    if plist.params.is_empty() {
                        func_ty = self.types.func_type(func_ty, Vec::new(), plist.variadic);
                    } else if plist.params.len() == 1
                        && plist.params[0].declarator.is_none()
                        && plist.params[0].specs.type_specs == [TypeSpec::Void]
                    {
                        func_ty = self.types.func_type(func_ty, Vec::new(), false);
                    } else {
                        let mut param_tys = Vec::with_capacity(plist.params.len());
                        for p in &plist.params {
                            let (pb, _) = self.resolve_decl_specs(&p.specs, false);
                            let pty = self.resolve_declarator_type(pb, p.declarator.as_ref(), true);
                            param_tys.push(pty);

                            let mut pattrs = AttrInfo::default();
                            Self::merge_attr_info(&mut pattrs, self.parse_attrs(&p.specs.attrs));
                            Self::merge_attr_info(&mut pattrs, self.parse_attrs(&p.attrs));
                            let (pname, pspan, is_unnamed) = if let Some(d) = &p.declarator {
                                Self::merge_attr_info(&mut pattrs, self.parse_attrs(&d.attrs));
                                for step in &d.derived {
                                    if let DerivedDecl::Array(arr) = step {
                                        Self::merge_attr_info(
                                            &mut pattrs,
                                            self.parse_attrs(&arr.attrs),
                                        );
                                    }
                                }
                                match &d.name {
                                    Some(n) => (n.clone(), d.span.clone(), false),
                                    None => (String::new(), d.span.clone(), true),
                                }
                            } else {
                                (String::new(), p.span.clone(), true)
                            };
                            let pid = self.alloc_symbol(SymbolInfo {
                                id: SymbolId(0),
                                name: pname.clone(),
                                kind: SymbolKind::Param,
                                ty: pty,
                                storage: SymbolStorage::Auto,
                                is_file_scope: false,
                                is_defined: true,
                                is_tentative: false,
                                is_inline: false,
                                is_gnu_inline: false,
                                is_noreturn: false,
                                is_thread_local: false,
                                is_weak: false,
                                is_used: false,
                                is_unused: pattrs.unused || is_unnamed,
                                is_constructor: false,
                                is_destructor: false,
                                visibility: Visibility::Default,
                                section: None,
                                alias_target: None,
                                cleanup_fn: None,
                                asm_label: None,
                                min_align: 0,
                                const_val: None,
                                referenced: false,
                                span: pspan,
                            });
                            if !is_unnamed {
                                self.sym_scopes.define(pname, pid);
                            }
                            param_sym_ids.push(pid);
                        }
                        func_ty = self.types.func_type(func_ty, param_tys, plist.variadic);
                    }
                }
                DerivedDecl::Func(plist) => {
                    func_ty = self.resolve_func_type(func_ty, plist, &fdef.declarator.span);
                }
                DerivedDecl::IdentList(names) if idx == 0 => {
                    let mut kr_map: BTreeMap<String, (TypeId, SourceSpan, bool, SymbolStorage)> =
                        BTreeMap::new();
                    for kr in &fdef.kr_decls {
                        let (kr_base, _) = self.resolve_decl_specs(&kr.specs, false);
                        let (kr_storage, _) = Self::extract_storage(&kr.specs, false);
                        let kr_spec_attrs = self.parse_attrs(&kr.specs.attrs);
                        for id_decl in &kr.declarators {
                            if let Some(pname) = &id_decl.declarator.name {
                                let pty = self.resolve_declarator_type(
                                    kr_base,
                                    Some(&id_decl.declarator),
                                    true,
                                );
                                let mut pattrs = AttrInfo::default();
                                Self::merge_attr_info(
                                    &mut pattrs,
                                    AttrInfo {
                                        unused: kr_spec_attrs.unused,
                                        ..AttrInfo::default()
                                    },
                                );
                                Self::merge_attr_info(
                                    &mut pattrs,
                                    self.parse_attrs(&id_decl.declarator.attrs),
                                );
                                Self::merge_attr_info(
                                    &mut pattrs,
                                    self.parse_attrs(&id_decl.attrs),
                                );
                                kr_map.insert(
                                    pname.clone(),
                                    (
                                        pty,
                                        id_decl.declarator.span.clone(),
                                        pattrs.unused,
                                        kr_storage,
                                    ),
                                );
                            }
                        }
                    }
                    let mut param_tys = Vec::with_capacity(names.len());
                    for (pname, pspan) in names {
                        let (pty, sp, is_unused, pstorage) = kr_map.remove(pname).unwrap_or((
                            CTypeArena::INT,
                            pspan.clone(),
                            false,
                            SymbolStorage::Auto,
                        ));
                        param_tys.push(pty);
                        let pid = self.alloc_symbol(SymbolInfo {
                            id: SymbolId(0),
                            name: pname.clone(),
                            kind: SymbolKind::Param,
                            ty: pty,
                            storage: pstorage,
                            is_file_scope: false,
                            is_defined: true,
                            is_tentative: false,
                            is_inline: false,
                            is_gnu_inline: false,
                            is_noreturn: false,
                            is_thread_local: false,
                            is_weak: false,
                            is_used: false,
                            is_unused,
                            is_constructor: false,
                            is_destructor: false,
                            visibility: Visibility::Default,
                            section: None,
                            alias_target: None,
                            cleanup_fn: None,
                            asm_label: None,
                            min_align: 0,
                            const_val: None,
                            referenced: false,
                            span: sp,
                        });
                        self.sym_scopes.define(pname.clone(), pid);
                        param_sym_ids.push(pid);
                    }
                    for (extra_name, (_, extra_span, _, _)) in kr_map {
                        self.emit_sema_error(
                            format!(
                                "parameter `{extra_name}` not named in function identifier list"
                            ),
                            extra_span,
                            "add the parameter name to the K&R parameter list",
                        );
                    }
                    func_ty = self.types.func_type(func_ty, param_tys, false);
                }
                DerivedDecl::IdentList(names) => {
                    let params = vec![CTypeArena::INT; names.len()];
                    func_ty = self.types.func_type(func_ty, params, false);
                }
            }
        }

        if let CTypeKind::Func { ret, params, .. } = self.types.get(func_ty).kind.clone() {
            self.reject_opaque_builtin(
                ret,
                &format!("function definition `{name}` return type"),
                &fdef.specs.span,
            );
            for p in params {
                self.reject_opaque_builtin(
                    p,
                    &format!("function definition `{name}` parameter"),
                    &fdef.declarator.span,
                );
            }
        }

        // Define/merge the function symbol directly in file scope.
        let sym_id = self.define_or_merge_symbol_at_file_scope(SymbolInfo {
            id: SymbolId(0),
            name,
            kind: SymbolKind::Func,
            ty: func_ty,
            storage,
            is_file_scope: true,
            is_defined: true,
            is_tentative: false,
            is_inline: fdef.specs.func_specs.is_inline,
            is_gnu_inline: attrs.gnu_inline,
            is_noreturn: fdef.specs.func_specs.is_noreturn || attrs.noreturn,
            is_thread_local: is_tls,
            is_weak: attrs.weak,
            is_used: attrs.used,
            is_unused: attrs.unused,
            is_constructor: attrs.constructor,
            is_destructor: attrs.destructor,
            visibility,
            section: attrs.section,
            alias_target: attrs.alias_target,
            cleanup_fn: None,
            asm_label: None,
            min_align: attrs.min_align,
            const_val: None,
            referenced: false,
            span: fdef.declarator.span.clone(),
        });
        if attrs.nodiscard {
            self.nodiscard_syms.insert(sym_id);
        }
        if attrs.deprecated {
            self.deprecated_syms.insert(sym_id);
        }
        if let Some(slot) = self.decl_symbols.get_mut(fdef.decl_id) {
            *slot = Some(sym_id);
        }
        self.param_symbols
            .insert(fdef.decl_id as u32, param_sym_ids.clone());
        self.current_fn_params = param_sym_ids;

        let ret_ty = match self.types.get(func_ty).kind.clone() {
            CTypeKind::Func { ret, .. } => ret,
            _ => CTypeArena::INT,
        };
        let prev_ret_span = self.current_fn_ret_span.replace(fdef.specs.span.clone());
        self.current_ret_type = Some(ret_ty);

        let errs_before = self.diags.error_count();
        self.prescan_fn_uninit_info(&fdef.body);
        self.check_stmt(&fdef.body, false);
        let errs_after = self.diags.error_count();

        let is_noreturn = fdef.specs.func_specs.is_noreturn || attrs.noreturn;
        if errs_after == errs_before
            && !self.current_fn_is_main
            && !is_noreturn
            && !matches!(
                self.types.get(ret_ty).kind,
                CTypeKind::Void | CTypeKind::Error
            )
            && self.can_reach_func_exit(&fdef.body)
        {
            let fn_name = self.symbols[sym_id.0 as usize].name.clone();
            let mut diag = Diagnostic::user_source_with_span(
                "E-CHECK-MISSING-RETURN",
                "type_check",
                format!("non-void function `{fn_name}` does not return a value on all paths"),
                fdef.declarator.span.clone(),
                "add a `return` statement covering all control-flow paths",
            );
            diag.related.push(utiny_base::diagnostic::RelatedSpan::new(
                fdef.specs.span.file.clone(),
                fdef.specs.span.start,
                fdef.specs.span.end,
                format!("return type declared here for `{fn_name}`"),
            ));
            self.diags.push_boxed(diag);
        }

        if errs_after == errs_before {
            self.emit_unused_warnings();
        }

        self.tag_scopes.pop();
        self.sym_scopes.pop();

        self.current_ret_type = prev_ret;
        self.current_fn_ret_span = prev_ret_span;
        self.current_fn_is_main = prev_main;
        self.current_fn_params = prev_params;
        self.current_fn_locals = prev_locals;
        self.in_function = prev_in_fn;
        self.break_stack = prev_break_stack;
        self.const_locals = prev_const_locals;
        self.addr_taken_locals = prev_addr_taken;
        self.initialized_locals = prev_initialized_locals;
        self.read_locals = prev_read_locals;
        self.written_locals = prev_written_locals;
        self.null_ptr_locals = prev_null_ptr_locals;
        self.poisoned_locals = prev_poisoned_locals;
        self.fn_pure_written_decls = prev_pure_written_decls;
        self.fn_pure_written_or_addr_taken = prev_pure_written_syms;
        self.fn_has_goto = prev_has_goto;
        self.seen_label_in_fn = prev_seen_label;
        self.reachable_labels = prev_reachable_labels;
        self.fn_has_addr_label = prev_has_addr_label;
        self.label_goto_edges = prev_label_goto_edges;
        self.local_label_scopes = prev_local_label_scopes;
        self.next_local_label_id = prev_next_local_label_id;
        self.active_label_edges = prev_active_label_edges;
        self.entering_after_terminated = prev_entering_term;
        self.unevaluated_depth = prev_uneval_depth;
    }

    fn emit_unused_warnings(&mut self) {
        if !self.current_fn_is_main {
            let params = self.current_fn_params.clone();
            for pid in params {
                let sym = &self.symbols[pid.0 as usize];
                if !sym.referenced
                    && !sym.is_unused
                    && !sym.is_used
                    && !sym.name.is_empty()
                    && !sym.name.starts_with('_')
                {
                    let msg = format!("unused parameter `{}`", sym.name);
                    let span = sym.span.clone();
                    self.emit_warning(
                        "W-UNUSED-PARAM",
                        msg,
                        span,
                        "prefix with `_` or mark with `[[maybe_unused]]`",
                    );
                }
            }
        }
        let locals = self.current_fn_locals.clone();
        for lid in locals {
            let sym = &self.symbols[lid.0 as usize];
            if sym.is_unused
                || sym.is_used
                || sym.storage == SymbolStorage::Extern
                || sym.cleanup_fn.is_some()
                || sym.name.starts_with('_')
            {
                continue;
            }
            if !sym.referenced {
                let msg = format!("unused local variable `{}`", sym.name);
                let span = sym.span.clone();
                self.emit_warning(
                    "W-UNUSED-LOCAL",
                    msg,
                    span,
                    "remove the variable, prefix with `_`, or mark with `[[maybe_unused]]`",
                );
            } else if self.written_locals.contains(&lid) && !self.read_locals.contains(&lid) {
                let msg = format!("variable `{}` is written but never read", sym.name);
                let span = sym.span.clone();
                self.emit_warning(
                    "W-WRITE-ONLY-LOCAL",
                    msg,
                    span,
                    "read the variable, remove the dead writes, or cast `(void)var;`",
                );
            }
        }
    }
}

fn ts_bit_int(specs: &[TypeSpec]) -> Option<bool> {
    specs
        .iter()
        .any(|s| matches!(s, TypeSpec::BitInt(_)))
        .then_some(true)
}

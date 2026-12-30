//! Declarations, specifiers, records, enums, declarators, type names, and initializers.

use crate::c_v2::{
    AlignSpec, ArrayDecl, CAttr, CTokenKind, DeclSpecs, Declaration, Declarator, DerivedDecl,
    Designator, EnumDef, EnumVariant, ExprKind, FieldDecl, FieldDeclarator, InitDeclarator,
    InitItem, Initializer, Keyword, ParamDecl, ParamList, Punct, RecordDef, RecordItem, RecordKind,
    StaticAssert, StorageClass, TypeName, TypeQualifiers, TypeSpec, TypeofArg,
};

use super::{Parser, empty_span};

impl<'a> Parser<'a> {
    pub(super) fn parse_declaration(&mut self) -> Option<Declaration> {
        while self.eat_kw(Keyword::Extension).is_some() {}
        let leading_attrs = self.parse_attrs();
        self.parse_declaration_with_attrs(leading_attrs)
    }

    pub(super) fn parse_declaration_with_attrs(
        &mut self,
        leading_attrs: Vec<CAttr>,
    ) -> Option<Declaration> {
        let start = leading_attrs
            .first()
            .map(|a| a.span.clone())
            .unwrap_or_else(|| self.cur_span());
        let specs = self.parse_decl_specs(leading_attrs);
        let is_typedef = specs.storage.contains(&StorageClass::Typedef);

        if self.eat_punct(Punct::Semi).is_some() {
            let end = self.prev_span();
            let decl_id = self.alloc_decl_id();
            return Some(Declaration {
                decl_id,
                specs,
                declarators: Vec::new(),
                span: self.merge_span(&start, &end),
            });
        }

        let mut declarators = Vec::new();
        loop {
            let d = self.parse_declarator();
            if is_typedef {
                if let Some(ref name) = d.name {
                    self.define_typedef(name);
                }
            } else if let Some(ref name) = d.name {
                self.define_ordinary(name);
            }
            let mut da = self.parse_attrs();
            let asm_label = self.try_parse_asm_label();
            da.extend(self.parse_attrs());
            let init = if self.eat_punct(Punct::Assign).is_some() {
                Some(self.parse_initializer())
            } else {
                None
            };
            let d_end = self.prev_span();
            da.extend(self.parse_attrs());
            declarators.push(InitDeclarator {
                span: self.merge_span(&d.span, &d_end),
                declarator: d,
                asm_label,
                init,
                attrs: da,
            });
            if self.eat_punct(Punct::Comma).is_none() {
                break;
            }
        }

        let _ = self.expect_punct(Punct::Semi, ";");
        let end = self.prev_span();
        let decl_id = self.alloc_decl_id();
        Some(Declaration {
            decl_id,
            specs,
            declarators,
            span: self.merge_span(&start, &end),
        })
    }

    // ========================================================================
    // Declaration Specifiers, Records, Enums, Static Assert
    // ========================================================================

    pub(super) fn starts_decl_spec(&self) -> bool {
        match self.peek_kind() {
            Some(CTokenKind::Kw(kw)) => matches!(
                kw,
                Keyword::Typedef
                    | Keyword::Extern
                    | Keyword::Static
                    | Keyword::ThreadLocal
                    | Keyword::Auto
                    | Keyword::Register
                    | Keyword::Constexpr
                    | Keyword::Inline
                    | Keyword::Noreturn
                    | Keyword::Const
                    | Keyword::Volatile
                    | Keyword::Restrict
                    | Keyword::Atomic
                    | Keyword::Alignas
                    | Keyword::Attribute
                    | Keyword::Extension
                    | Keyword::Void
                    | Keyword::Char
                    | Keyword::Short
                    | Keyword::Int
                    | Keyword::Long
                    | Keyword::Float
                    | Keyword::Double
                    | Keyword::Signed
                    | Keyword::Unsigned
                    | Keyword::Bool
                    | Keyword::Complex
                    | Keyword::Imaginary
                    | Keyword::Int128
                    | Keyword::Float16
                    | Keyword::Float32
                    | Keyword::Float64
                    | Keyword::Float128
                    | Keyword::Float32x
                    | Keyword::Float64x
                    | Keyword::Decimal32
                    | Keyword::Decimal64
                    | Keyword::Decimal128
                    | Keyword::AutoType
                    | Keyword::BitInt
                    | Keyword::Typeof
                    | Keyword::TypeofUnqual
                    | Keyword::Struct
                    | Keyword::Union
                    | Keyword::Enum
            ),
            Some(CTokenKind::Ident(name)) => self.is_typedef_name(name),
            Some(CTokenKind::Punct(Punct::LBracket)) => self.at_punct_n(1, Punct::LBracket),
            _ => false,
        }
    }

    pub(super) fn parse_decl_specs(&mut self, leading_attrs: Vec<CAttr>) -> DeclSpecs {
        let start = self.cur_span();
        let mut specs = DeclSpecs {
            storage: Vec::new(),
            type_specs: Vec::new(),
            quals: TypeQualifiers::default(),
            func_specs: crate::c_v2::FuncSpecs::default(),
            aligns: Vec::new(),
            attrs: leading_attrs,
            span: start.clone(),
        };
        let mut has_type_spec = false;

        loop {
            if self.at_kw(Keyword::Extension) {
                let _ = self.ts.bump();
                continue;
            }
            if self.at_kw(Keyword::Attribute)
                || (self.at_punct(Punct::LBracket) && self.at_punct_n(1, Punct::LBracket))
            {
                specs.attrs.extend(self.parse_attrs());
                continue;
            }
            match self.peek_kind() {
                Some(CTokenKind::Kw(kw)) => match *kw {
                    // Storage classes
                    Keyword::Typedef => {
                        let _ = self.ts.bump();
                        specs.storage.push(StorageClass::Typedef);
                    }
                    Keyword::Extern => {
                        let _ = self.ts.bump();
                        specs.storage.push(StorageClass::Extern);
                    }
                    Keyword::Static => {
                        let _ = self.ts.bump();
                        specs.storage.push(StorageClass::Static);
                    }
                    Keyword::ThreadLocal => {
                        let _ = self.ts.bump();
                        specs.storage.push(StorageClass::ThreadLocal);
                    }
                    Keyword::Auto => {
                        let _ = self.ts.bump();
                        specs.storage.push(StorageClass::Auto);
                    }
                    Keyword::Register => {
                        let _ = self.ts.bump();
                        specs.storage.push(StorageClass::Register);
                    }
                    Keyword::Constexpr => {
                        let _ = self.ts.bump();
                        specs.storage.push(StorageClass::Constexpr);
                    }
                    // Function specifiers
                    Keyword::Inline => {
                        let _ = self.ts.bump();
                        specs.func_specs.is_inline = true;
                    }
                    Keyword::Noreturn => {
                        let _ = self.ts.bump();
                        specs.func_specs.is_noreturn = true;
                    }
                    // Qualifiers
                    Keyword::Const => {
                        let _ = self.ts.bump();
                        specs.quals.is_const = true;
                    }
                    Keyword::Volatile => {
                        let _ = self.ts.bump();
                        specs.quals.is_volatile = true;
                    }
                    Keyword::Restrict => {
                        let _ = self.ts.bump();
                        specs.quals.is_restrict = true;
                    }
                    Keyword::Atomic => {
                        let _ = self.ts.bump();
                        if self.at_punct(Punct::LParen) && !has_type_spec {
                            let _ = self.ts.bump();
                            let tn = self.parse_type_name();
                            let _ = self.expect_punct(Punct::RParen, ")");
                            specs.type_specs.push(TypeSpec::AtomicType(Box::new(tn)));
                            has_type_spec = true;
                        } else {
                            specs.quals.is_atomic = true;
                        }
                    }
                    // Alignas
                    Keyword::Alignas => {
                        let _ = self.ts.bump();
                        let _ = self.expect_punct(Punct::LParen, "(");
                        if self.starts_decl_spec() {
                            let tn = self.parse_type_name();
                            specs.aligns.push(AlignSpec::Type(Box::new(tn)));
                        } else {
                            let e = self.parse_expr_no_comma();
                            specs.aligns.push(AlignSpec::Expr(Box::new(e)));
                        }
                        let _ = self.expect_punct(Punct::RParen, ")");
                    }
                    // Primitive type specifiers
                    Keyword::Void => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Void);
                        has_type_spec = true;
                    }
                    Keyword::Char => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Char);
                        has_type_spec = true;
                    }
                    Keyword::Short => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Short);
                        has_type_spec = true;
                    }
                    Keyword::Int => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Int);
                        has_type_spec = true;
                    }
                    Keyword::Long => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Long);
                        has_type_spec = true;
                    }
                    Keyword::Float => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Float);
                        has_type_spec = true;
                    }
                    Keyword::Double => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Double);
                        has_type_spec = true;
                    }
                    Keyword::Signed => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Signed);
                        has_type_spec = true;
                    }
                    Keyword::Unsigned => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Unsigned);
                        has_type_spec = true;
                    }
                    Keyword::Bool => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Bool);
                        has_type_spec = true;
                    }
                    Keyword::Complex => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Complex);
                        has_type_spec = true;
                    }
                    Keyword::Imaginary => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Imaginary);
                        has_type_spec = true;
                    }
                    Keyword::Int128 => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Int128);
                        has_type_spec = true;
                    }
                    Keyword::Float16 => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Float16);
                        has_type_spec = true;
                    }
                    Keyword::Float32 => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Float32);
                        has_type_spec = true;
                    }
                    Keyword::Float64 => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Float64);
                        has_type_spec = true;
                    }
                    Keyword::Float128 => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Float128);
                        has_type_spec = true;
                    }
                    Keyword::Float32x => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Float32x);
                        has_type_spec = true;
                    }
                    Keyword::Float64x => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Float64x);
                        has_type_spec = true;
                    }
                    Keyword::Decimal32 => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Decimal32);
                        has_type_spec = true;
                    }
                    Keyword::Decimal64 => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Decimal64);
                        has_type_spec = true;
                    }
                    Keyword::Decimal128 => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::Decimal128);
                        has_type_spec = true;
                    }
                    Keyword::AutoType => {
                        let _ = self.ts.bump();
                        specs.type_specs.push(TypeSpec::AutoType);
                        has_type_spec = true;
                    }
                    Keyword::BitInt => {
                        let _ = self.ts.bump();
                        let _ = self.expect_punct(Punct::LParen, "(");
                        let e = self.parse_expr_no_comma();
                        let _ = self.expect_punct(Punct::RParen, ")");
                        specs.type_specs.push(TypeSpec::BitInt(Box::new(e)));
                        has_type_spec = true;
                    }
                    Keyword::Typeof | Keyword::TypeofUnqual => {
                        let unqual = *kw == Keyword::TypeofUnqual;
                        let _ = self.ts.bump();
                        let _ = self.expect_punct(Punct::LParen, "(");
                        let arg = if self.starts_decl_spec() {
                            TypeofArg::Type(self.parse_type_name())
                        } else {
                            TypeofArg::Expr(self.parse_expr())
                        };
                        let _ = self.expect_punct(Punct::RParen, ")");
                        specs
                            .type_specs
                            .push(TypeSpec::Typeof(Box::new(arg), unqual));
                        has_type_spec = true;
                    }
                    Keyword::Struct => {
                        let r = self.parse_record_def(RecordKind::Struct);
                        specs.type_specs.push(TypeSpec::Record(r));
                        has_type_spec = true;
                    }
                    Keyword::Union => {
                        let r = self.parse_record_def(RecordKind::Union);
                        specs.type_specs.push(TypeSpec::Record(r));
                        has_type_spec = true;
                    }
                    Keyword::Enum => {
                        let e = self.parse_enum_def();
                        specs.type_specs.push(TypeSpec::Enum(e));
                        has_type_spec = true;
                    }
                    _ => break,
                },
                Some(CTokenKind::Ident(name)) if !has_type_spec && self.is_typedef_name(name) => {
                    let n = name.as_ref().to_owned();
                    let _ = self.ts.bump();
                    specs.type_specs.push(TypeSpec::TypedefName(n));
                    has_type_spec = true;
                }
                _ => break,
            }
        }
        let end = self.prev_span();
        specs.span = self.merge_span(&start, &end);
        specs
    }

    fn parse_record_def(&mut self, kind: RecordKind) -> RecordDef {
        let start = self.cur_span();
        let start_pp_idx = self.current_pp_index();
        let _ = self.ts.bump(); // struct | union
        let mut attrs = self.parse_attrs();
        let tag = if let Some(CTokenKind::Ident(name)) = self.peek_kind() {
            let n = name.as_ref().to_owned();
            let _ = self.ts.bump();
            Some(n)
        } else {
            None
        };
        attrs.extend(self.parse_attrs());

        let items = if self.eat_punct(Punct::LBrace).is_some() {
            let mut list = Vec::new();
            if self.enter_depth() {
                while !self.at_punct(Punct::RBrace) && !self.is_eof() {
                    if self.eat_punct(Punct::Semi).is_some() {
                        continue;
                    }
                    while self.eat_kw(Keyword::Extension).is_some() {}
                    if self.at_kw(Keyword::StaticAssert) {
                        if let Some(sa) = self.parse_static_assert() {
                            list.push(RecordItem::StaticAssert(sa));
                        }
                        continue;
                    }
                    let before = self.ts.pos();
                    if let Some(field) = self.parse_field_decl() {
                        list.push(RecordItem::Field(field));
                    }
                    if self.ts.pos() == before {
                        self.sync_stmt();
                    }
                }
                self.leave_depth();
            }
            let _ = self.expect_punct(Punct::RBrace, "}");
            attrs.extend(self.parse_attrs());
            Some(list)
        } else {
            None
        };
        let end = self.prev_span();
        let record_id = self.alloc_record_id(start_pp_idx);
        RecordDef {
            record_id,
            kind,
            tag,
            items,
            attrs,
            span: self.merge_span(&start, &end),
        }
    }

    fn parse_field_decl(&mut self) -> Option<FieldDecl> {
        let start = self.cur_span();
        let leading = self.parse_attrs();
        let specs = self.parse_decl_specs(leading);

        if self.eat_punct(Punct::Semi).is_some() {
            let end = self.prev_span();
            return Some(FieldDecl {
                specs,
                declarators: Vec::new(),
                attrs: Vec::new(),
                span: self.merge_span(&start, &end),
            });
        }

        let mut declarators = Vec::new();
        loop {
            let d_start = self.cur_span();
            let (declarator, bit_width) = if self.eat_punct(Punct::Colon).is_some() {
                let bw = self.parse_expr_no_comma();
                (None, Some(bw))
            } else {
                let d = self.parse_declarator();
                let bw = if self.eat_punct(Punct::Colon).is_some() {
                    Some(self.parse_expr_no_comma())
                } else {
                    None
                };
                (Some(d), bw)
            };
            let da = self.parse_attrs();
            let d_end = self.prev_span();
            declarators.push(FieldDeclarator {
                declarator,
                bit_width,
                attrs: da,
                span: self.merge_span(&d_start, &d_end),
            });
            if self.eat_punct(Punct::Comma).is_none() {
                break;
            }
        }
        let attrs = self.parse_attrs();
        let _ = self.expect_punct(Punct::Semi, ";");
        let end = self.prev_span();
        Some(FieldDecl {
            specs,
            declarators,
            attrs,
            span: self.merge_span(&start, &end),
        })
    }

    fn parse_enum_def(&mut self) -> EnumDef {
        let start = self.cur_span();
        let _ = self.ts.bump(); // enum
        let mut attrs = self.parse_attrs();
        let tag = if let Some(CTokenKind::Ident(name)) = self.peek_kind() {
            let n = name.as_ref().to_owned();
            let _ = self.ts.bump();
            Some(n)
        } else {
            None
        };
        attrs.extend(self.parse_attrs());

        let underlying = if self.at_punct(Punct::Colon) && self.lookahead_is_enum_underlying() {
            let _ = self.ts.bump();
            Some(Box::new(self.parse_type_name()))
        } else {
            None
        };

        let variants = if self.eat_punct(Punct::LBrace).is_some() {
            let mut list = Vec::new();
            while !self.at_punct(Punct::RBrace) && !self.is_eof() {
                let v_start = self.cur_span();
                let name = match self.peek_kind() {
                    Some(CTokenKind::Ident(s)) => {
                        let n = s.as_ref().to_owned();
                        let _ = self.ts.bump();
                        n
                    }
                    _ => {
                        let span = self.cur_span();
                        let got = self.describe_cur();
                        self.error(
                            "E-C-ENUM-01",
                            format!("expected enumerator, found {got}"),
                            span,
                        );
                        break;
                    }
                };
                // Enum constants share the ordinary identifier namespace and shadow typedefs.
                self.define_ordinary(&name);
                let v_attrs = self.parse_attrs();
                let value = if self.eat_punct(Punct::Assign).is_some() {
                    Some(self.parse_expr_no_comma())
                } else {
                    None
                };
                let v_end = self.prev_span();
                list.push(EnumVariant {
                    name,
                    value,
                    attrs: v_attrs,
                    span: self.merge_span(&v_start, &v_end),
                });
                if self.eat_punct(Punct::Comma).is_none() {
                    break;
                }
            }
            let _ = self.expect_punct(Punct::RBrace, "}");
            attrs.extend(self.parse_attrs());
            Some(list)
        } else {
            None
        };
        let end = self.prev_span();
        let enum_id = self.alloc_enum_id();
        EnumDef {
            enum_id,
            tag,
            underlying,
            variants,
            attrs,
            span: self.merge_span(&start, &end),
        }
    }

    pub(super) fn parse_static_assert(&mut self) -> Option<StaticAssert> {
        let start = self.cur_span();
        let _ = self.ts.bump(); // _Static_assert / static_assert
        let _ = self.expect_punct(Punct::LParen, "(");
        let cond = self.parse_expr_no_comma();
        let message = if self.eat_punct(Punct::Comma).is_some() {
            self.parse_concat_string_lit()
        } else {
            None
        };
        let _ = self.expect_punct(Punct::RParen, ")");
        let _ = self.expect_punct(Punct::Semi, ";");
        let end = self.prev_span();
        Some(StaticAssert {
            cond: Box::new(cond),
            message,
            span: self.merge_span(&start, &end),
        })
    }

    // ========================================================================
    // Declarators (concrete, abstract, spiral, K&R, parameter lists)
    // ========================================================================

    pub(super) fn parse_declarator(&mut self) -> Declarator {
        self.parse_declarator_impl(false)
    }

    fn parse_maybe_abstract_declarator(&mut self) -> Declarator {
        self.parse_declarator_impl(true)
    }

    fn parse_declarator_impl(&mut self, allow_abstract: bool) -> Declarator {
        if !self.enter_depth() {
            return Declarator {
                name: None,
                span: self.cur_span(),
                derived: Vec::new(),
                attrs: Vec::new(),
            };
        }

        // Collect outer pointer prefixes (reversed when applied inside-out).
        let mut ptrs: Vec<(TypeQualifiers, Vec<CAttr>)> = Vec::new();
        while self.eat_punct(Punct::Star).is_some() {
            let (quals, attrs) = self.parse_ptr_quals_and_attrs();
            ptrs.push((quals, attrs));
        }

        let mut base = self.parse_direct_declarator(allow_abstract);
        for (quals, attrs) in ptrs.into_iter().rev() {
            base.derived.push(DerivedDecl::Pointer(quals, attrs));
        }
        base.attrs.extend(self.parse_attrs());

        self.leave_depth();
        base
    }

    fn parse_ptr_quals_and_attrs(&mut self) -> (TypeQualifiers, Vec<CAttr>) {
        let mut quals = TypeQualifiers::default();
        let mut attrs = Vec::new();
        loop {
            match self.peek_kind() {
                Some(CTokenKind::Kw(Keyword::Const)) => {
                    let _ = self.ts.bump();
                    quals.is_const = true;
                }
                Some(CTokenKind::Kw(Keyword::Volatile)) => {
                    let _ = self.ts.bump();
                    quals.is_volatile = true;
                }
                Some(CTokenKind::Kw(Keyword::Restrict)) => {
                    let _ = self.ts.bump();
                    quals.is_restrict = true;
                }
                Some(CTokenKind::Kw(Keyword::Atomic)) => {
                    let _ = self.ts.bump();
                    quals.is_atomic = true;
                }
                Some(CTokenKind::Kw(Keyword::Attribute)) => {
                    self.parse_gnu_attribute_into(&mut attrs);
                }
                Some(CTokenKind::Punct(Punct::LBracket)) if self.at_punct_n(1, Punct::LBracket) => {
                    self.parse_c23_attribute_into(&mut attrs);
                }
                _ => break,
            }
        }
        (quals, attrs)
    }

    fn parse_direct_declarator(&mut self, allow_abstract: bool) -> Declarator {
        let mut leading_attrs = self.parse_attrs();
        let mut name: Option<String> = None;
        let mut span = self.cur_span();
        let mut outer_derived: Vec<DerivedDecl> = Vec::new();

        if let Some(CTokenKind::Ident(s)) = self.peek_kind() {
            let n = s.as_ref().to_owned();
            let tok = self.ts.bump();
            name = Some(n);
            if let Some(t) = tok {
                span = t.span();
            }
        } else if self.at_punct(Punct::LParen) && !self.is_abstract_param_list_start(allow_abstract)
        {
            let _ = self.ts.bump();
            leading_attrs.extend(self.parse_attrs());
            let inner = self.parse_declarator_impl(allow_abstract);
            let _ = self.expect_punct(Punct::RParen, ")");
            name = inner.name;
            span = inner.span;
            outer_derived = inner.derived;
            leading_attrs.extend(inner.attrs);
        }

        let mut suffixes: Vec<DerivedDecl> = Vec::new();
        loop {
            if self.eat_punct(Punct::LBracket).is_some() {
                let arr = self.parse_array_decl_suffix();
                suffixes.push(DerivedDecl::Array(arr));
            } else if self.eat_punct(Punct::LParen).is_some() {
                let derived = self.parse_param_or_ident_list();
                suffixes.push(derived);
            } else {
                break;
            }
        }

        // Spiral order (inside-out from identifier): wrapped inner derived parts
        // apply BEFORE the suffixes outside the parentheses.
        let mut derived = outer_derived;
        derived.extend(suffixes);

        Declarator {
            name,
            span,
            derived,
            attrs: leading_attrs,
        }
    }

    fn lookahead_is_enum_underlying(&self) -> bool {
        let mut tmp = self.ts.clone();
        let _ = tmp.bump(); // skip `:`
        match tmp.peek().map(|t| &t.kind) {
            Some(CTokenKind::Kw(kw)) => matches!(
                kw,
                Keyword::Char
                    | Keyword::Short
                    | Keyword::Int
                    | Keyword::Long
                    | Keyword::Signed
                    | Keyword::Unsigned
                    | Keyword::Bool
                    | Keyword::Int128
                    | Keyword::BitInt
                    | Keyword::Typeof
                    | Keyword::TypeofUnqual
                    | Keyword::Const
                    | Keyword::Volatile
                    | Keyword::Atomic
                    | Keyword::Attribute
                    | Keyword::Extension
            ),
            Some(CTokenKind::Ident(s)) => self.is_typedef_name(s),
            Some(CTokenKind::Punct(Punct::LBracket)) => {
                matches!(
                    tmp.peek_nth(1).map(|t| &t.kind),
                    Some(CTokenKind::Punct(Punct::LBracket))
                )
            }
            _ => false,
        }
    }

    fn is_abstract_param_list_start(&self, allow_abstract: bool) -> bool {
        if !allow_abstract {
            return false;
        }
        // Only treat `(` as a parameter list in abstract contexts when the
        // next token clearly starts a parameter list (empty `()`, `...`, or decl-spec).
        match self.peek_n_kind(1) {
            Some(CTokenKind::Punct(Punct::RParen | Punct::Ellipsis)) => true,
            Some(CTokenKind::Punct(Punct::LBracket)) => self.at_punct_n(2, Punct::LBracket),
            Some(CTokenKind::Punct(Punct::Star | Punct::LParen)) => false,
            Some(CTokenKind::Kw(kw)) => matches!(
                kw,
                Keyword::Void
                    | Keyword::Char
                    | Keyword::Short
                    | Keyword::Int
                    | Keyword::Long
                    | Keyword::Float
                    | Keyword::Double
                    | Keyword::Signed
                    | Keyword::Unsigned
                    | Keyword::Bool
                    | Keyword::Complex
                    | Keyword::Imaginary
                    | Keyword::Int128
                    | Keyword::Float16
                    | Keyword::Float32
                    | Keyword::Float64
                    | Keyword::Float128
                    | Keyword::Float32x
                    | Keyword::Float64x
                    | Keyword::Decimal32
                    | Keyword::Decimal64
                    | Keyword::Decimal128
                    | Keyword::AutoType
                    | Keyword::BitInt
                    | Keyword::Typeof
                    | Keyword::TypeofUnqual
                    | Keyword::Struct
                    | Keyword::Union
                    | Keyword::Enum
                    | Keyword::Const
                    | Keyword::Volatile
                    | Keyword::Restrict
                    | Keyword::Atomic
                    | Keyword::Register
                    | Keyword::Alignas
                    | Keyword::Attribute
                    | Keyword::Extension
                    | Keyword::Auto
                    | Keyword::Static
                    | Keyword::Extern
                    | Keyword::Inline
                    | Keyword::Noreturn
                    | Keyword::ThreadLocal
                    | Keyword::Constexpr
            ),
            Some(CTokenKind::Ident(s)) => self.is_typedef_name(s),
            _ => false,
        }
    }

    fn parse_array_decl_suffix(&mut self) -> ArrayDecl {
        let mut quals = TypeQualifiers::default();
        let mut is_static = false;
        let mut attrs = Vec::new();
        loop {
            match self.peek_kind() {
                Some(CTokenKind::Kw(Keyword::Static)) => {
                    let _ = self.ts.bump();
                    is_static = true;
                }
                Some(CTokenKind::Kw(Keyword::Const)) => {
                    let _ = self.ts.bump();
                    quals.is_const = true;
                }
                Some(CTokenKind::Kw(Keyword::Volatile)) => {
                    let _ = self.ts.bump();
                    quals.is_volatile = true;
                }
                Some(CTokenKind::Kw(Keyword::Restrict)) => {
                    let _ = self.ts.bump();
                    quals.is_restrict = true;
                }
                Some(CTokenKind::Kw(Keyword::Atomic)) => {
                    let _ = self.ts.bump();
                    quals.is_atomic = true;
                }
                Some(CTokenKind::Kw(Keyword::Attribute)) => {
                    self.parse_gnu_attribute_into(&mut attrs);
                }
                _ => break,
            }
        }
        let mut is_vla_star = false;
        let size = if self.at_punct(Punct::Star) && self.at_punct_n(1, Punct::RBracket) {
            let _ = self.ts.bump();
            is_vla_star = true;
            None
        } else if self.at_punct(Punct::RBracket) {
            None
        } else {
            Some(Box::new(self.parse_expr_no_comma()))
        };
        let _ = self.expect_punct(Punct::RBracket, "]");
        attrs.extend(self.parse_attrs());
        ArrayDecl {
            quals,
            is_static,
            is_vla_star,
            size,
            attrs,
        }
    }

    fn parse_param_or_ident_list(&mut self) -> DerivedDecl {
        if self.eat_punct(Punct::RParen).is_some() {
            return DerivedDecl::Func(ParamList {
                params: Vec::new(),
                variadic: false,
                is_kr_empty: true,
            });
        }
        // Detect K&R identifier list: non-typedef ident followed by `,` or `)`.
        if let Some(CTokenKind::Ident(s)) = self.peek_kind() {
            if !self.is_typedef_name(s)
                && matches!(
                    self.peek_n_kind(1),
                    Some(CTokenKind::Punct(Punct::Comma | Punct::RParen))
                )
            {
                let mut names = Vec::new();
                while let Some(CTokenKind::Ident(id)) = self.peek_kind() {
                    let n = id.as_ref().to_owned();
                    let sp = self.ts.bump().map(|t| t.span()).unwrap_or_else(empty_span);
                    names.push((n, sp));
                    if self.eat_punct(Punct::Comma).is_none() {
                        break;
                    }
                }
                let _ = self.expect_punct(Punct::RParen, ")");
                return DerivedDecl::IdentList(names);
            }
        }

        self.typedef_scopes.push();
        let mut params = Vec::new();
        let mut variadic = false;
        while !self.at_punct(Punct::RParen) && !self.is_eof() {
            if self.eat_punct(Punct::Ellipsis).is_some() {
                variadic = true;
                break;
            }
            let p_start = self.cur_span();
            let leading = self.parse_attrs();
            let specs = self.parse_decl_specs(leading);
            let declarator = if !self.at_punct(Punct::Comma) && !self.at_punct(Punct::RParen) {
                Some(self.parse_maybe_abstract_declarator())
            } else {
                None
            };
            if let Some(ref d) = declarator {
                if let Some(ref name) = d.name {
                    self.define_ordinary(name);
                }
            }
            let attrs = self.parse_attrs();
            let p_end = self.prev_span();
            params.push(ParamDecl {
                specs,
                declarator,
                attrs,
                span: self.merge_span(&p_start, &p_end),
            });
            if self.eat_punct(Punct::Comma).is_none() {
                break;
            }
        }
        let _ = self.typedef_scopes.pop();
        let _ = self.expect_punct(Punct::RParen, ")");
        DerivedDecl::Func(ParamList {
            params,
            variadic,
            is_kr_empty: false,
        })
    }

    pub(super) fn parse_type_name(&mut self) -> TypeName {
        let start = self.cur_span();
        let leading = self.parse_attrs();
        let specs = self.parse_decl_specs(leading);
        let declarator = if matches!(
            self.peek_kind(),
            Some(CTokenKind::Punct(
                Punct::Star | Punct::LParen | Punct::LBracket
            ))
        ) {
            Some(self.parse_maybe_abstract_declarator())
        } else {
            None
        };
        let end = self.prev_span();
        let type_name_id = self.alloc_type_name_id();
        TypeName {
            type_name_id,
            specs,
            declarator,
            span: self.merge_span(&start, &end),
        }
    }

    // ========================================================================
    // Initializers
    // ========================================================================

    pub(super) fn parse_initializer(&mut self) -> Initializer {
        if !self.enter_depth() {
            let sp = self.cur_span();
            return Initializer::Expr(self.alloc_expr(ExprKind::Error, sp));
        }
        let res = if self.at_punct(Punct::LBrace) {
            self.parse_init_list()
        } else {
            Initializer::Expr(self.parse_expr_no_comma())
        };
        self.leave_depth();
        res
    }

    pub(super) fn parse_init_list(&mut self) -> Initializer {
        let start = self.cur_span();
        let _ = self.expect_punct(Punct::LBrace, "{");
        let mut items = Vec::new();
        while !self.at_punct(Punct::RBrace) && !self.is_eof() {
            let i_start = self.cur_span();
            let mut designators = Vec::new();
            loop {
                let d_start = self.cur_span();
                if self.eat_punct(Punct::Dot).is_some() {
                    if let Some(CTokenKind::Ident(name)) = self.peek_kind() {
                        let n = name.as_ref().to_owned();
                        let sp = self.ts.bump().map(|t| t.span()).unwrap_or_else(empty_span);
                        designators.push(Designator::Field(n, sp));
                    } else {
                        break;
                    }
                } else if self.eat_punct(Punct::LBracket).is_some() {
                    let lo = self.parse_expr_no_comma();
                    if self.eat_punct(Punct::Ellipsis).is_some() {
                        let hi = self.parse_expr_no_comma();
                        let _ = self.expect_punct(Punct::RBracket, "]");
                        let end = self.prev_span();
                        designators.push(Designator::IndexRange(
                            lo,
                            hi,
                            self.merge_span(&d_start, &end),
                        ));
                    } else {
                        let _ = self.expect_punct(Punct::RBracket, "]");
                        let end = self.prev_span();
                        designators.push(Designator::Index(lo, self.merge_span(&d_start, &end)));
                    }
                } else {
                    break;
                }
            }
            if !designators.is_empty() {
                // Both `= init` (C99+) and legacy GCC `: init` are accepted.
                if self.eat_punct(Punct::Assign).is_none() {
                    let _ = self.eat_punct(Punct::Colon);
                }
            }
            let before = self.ts.pos();
            let init = self.parse_initializer();
            let i_end = self.prev_span();
            items.push(InitItem {
                designators,
                init,
                span: self.merge_span(&i_start, &i_end),
            });
            if self.eat_punct(Punct::Comma).is_none() {
                if self.ts.pos() == before && !self.at_punct(Punct::RBrace) {
                    let _ = self.ts.bump();
                }
                break;
            }
        }
        let _ = self.expect_punct(Punct::RBrace, "}");
        let end = self.prev_span();
        Initializer::List(items, self.merge_span(&start, &end))
    }
}

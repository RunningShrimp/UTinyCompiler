use super::*;

// ============================================================================
// Calls, overload resolution, member access, indexing, casts
// ============================================================================

impl<'s, 'a> Ck<'s, 'a> {
    pub(crate) fn new_expr(
        &mut self,
        ty: &super::super::ast::TypeExpr,
        args: &[Expr],
        _is_array: bool,
        array_len: Option<&Expr>,
        span: &Span,
    ) -> CheckedExpr {
        let elem = self.s.resolve_type(ty);
        let checked: Vec<CheckedExpr> = args.iter().map(|x| self.expr(x)).collect();
        let ctor = if let CppType::Class(cn) = &elem {
            self.resolve_ctor(cn, &mut checked.clone(), span)
        } else {
            None
        };
        let len = array_len.map(|e| {
            let ce = self.expr(e);
            Box::new(ce)
        });
        CheckedExpr {
            kind: CheckedExprKind::NewObj {
                elem_ty: elem.clone(),
                ctor_mangled: ctor,
                args: checked,
                array_len: len,
            },
            ty: CppType::Pointer {
                pointee: Box::new(elem),
                is_const: false,
            },
            cat: ValueCat::PRValue,
            span: span.clone(),
        }
    }
}

pub(super) fn iter_elem_of_class(sema: &Sema, cn: &str) -> Option<CppType> {
    match sema.classes.get(cn).and_then(|c| c.stl_kind.clone())? {
        StlKind::Vector(e) | StlKind::Array(e, _) => Some(e),
        StlKind::Map(k, v) | StlKind::UnorderedMap(k, v) => Some(CppType::Class(pair_name(&k, &v))),
        StlKind::VectorIter(e) | StlKind::ArrayIter(e, _) => Some(e),
        _ => None,
    }
}

/// Overload conversion ranking: Exact(0) > Promotion(1) > Standard(2) > User(3).
pub(crate) fn conversion_rank_raw(from: &CppType, to: &CppType) -> Option<u8> {
    if from == to {
        return Some(0);
    }
    let from_b = from.strip_ref();
    let to_b = to.strip_ref();
    if from_b == to_b {
        return Some(0);
    }
    // Reference binding: const T& binds anything of type T
    // (unqualified compare: the referent's top-level const must not block
    // binding feasibility; from_b is already unqualified via strip_ref)
    if let CppType::LValueRef {
        inner,
        is_const: true,
    } = to
    {
        let inner_b = (**inner).strip_ref();
        if inner_b == from_b {
            return Some(0);
        }
    }
    // RValue ref binds rvalues of same type
    if let CppType::RValueRef { inner, .. } = to {
        if **inner == *from_b {
            return Some(0);
        }
    }
    // Nullptr to any pointer
    if matches!(from, CppType::NullptrT) && matches!(to_b, CppType::Pointer { .. }) {
        return Some(2);
    }
    // Bool/promotions
    if from_b.is_int() && to_b.is_int() {
        let promo = (from_b.int_rank() < CppType::Int.int_rank() && *to_b == CppType::Int)
            || (*from_b == CppType::Bool);
        if promo && to_b.is_signed_int() {
            return Some(1);
        }
        return Some(2);
    }
    if from_b.is_float() && to_b.is_float() {
        return Some(1);
    }
    if from_b.is_int() && to_b.is_float() {
        return Some(2);
    }
    if from_b.is_float() && to_b.is_int() {
        return Some(2);
    }
    // Enum <-> int
    if matches!(from_b, CppType::Enum(_)) && to_b.is_int() {
        return Some(2);
    }
    // Derived -> base pointer/ref
    if let (CppType::Class(fc), CppType::Class(tc)) = (from_b, to_b) {
        if fc == tc {
            return Some(0);
        }
    }
    // std::string literal conversions
    let to_is_string =
        matches!(to_b, CppType::Class(cn) if cn == "std::string" || cn == "std::string_view");
    if to_is_string {
        let from_is_string =
            matches!(from_b, CppType::Class(cn) if cn == "std::string" || cn == "std::string_view");
        if from_is_string {
            return Some(0);
        }
        // const char* -> std::string
        if matches!(from_b, CppType::Pointer { pointee, .. } if matches!(**pointee, CppType::Char))
        {
            return Some(3);
        }
    }
    // const char* <-> const char*
    if matches!(from_b, CppType::Pointer { .. }) && matches!(to_b, CppType::Pointer { .. }) {
        return Some(2);
    }
    None
}

pub(super) fn collect_deduction(
    param_ty: &super::super::ast::TypeExpr,
    arg_ty: &CppType,
    subst: &mut BTreeMap<String, TemplateArgVal>,
) {
    match &param_ty.kind {
        super::super::ast::TypeExprKind::Named(qn) => {
            if qn.segments.len() == 1 && qn.segments[0].template_args.is_empty() {
                let name = &qn.segments[0].name;
                if name.chars().next().is_some_and(|c| c.is_uppercase()) {
                    subst
                        .entry(name.clone())
                        .or_insert_with(|| TemplateArgVal::Type(arg_ty.strip_ref().clone()));
                }
            } else if let Some(last) = qn.segments.last() {
                // C++ [temp.deduct.type]: `Box<T>` pattern deduces T from the argument's
                // class-template specialization. Resolved instances carry the mangled
                // name "ns::Box<args>" inside CppType::Class, so compare the last
                // namespace segment's base name and split the angle-bracket payload.
                if !last.template_args.is_empty() {
                    if let CppType::Class(arg_name) = arg_ty.strip_ref() {
                        let seg = arg_name.rsplit("::").next().unwrap_or(arg_name);
                        if let Some((base, payload)) = seg.split_once('<') {
                            if base == last.name {
                                let payload = payload.strip_suffix('>').unwrap_or(payload);
                                for (i, pa) in last.template_args.iter().enumerate() {
                                    let Some(one) =
                                        split_top_level_args(payload).into_iter().nth(i)
                                    else {
                                        break;
                                    };
                                    match pa {
                                        super::super::ast::TemplateArg::Type(te) => {
                                            collect_deduction(te, &parse_type_atom(one), subst);
                                        }
                                        super::super::ast::TemplateArg::Expr(_) => {
                                            // NonType deduction (e.g. Array<T, N>) not yet
                                            // supported: pattern-side Array{len} matching is
                                            // required first; leave unset so the def is
                                            // skipped rather than mis-deduced.
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        super::super::ast::TypeExprKind::Pointer { pointee, .. } => {
            if let CppType::Pointer { pointee: pp, .. } = arg_ty {
                collect_deduction(pointee, pp, subst);
            }
        }
        super::super::ast::TypeExprKind::LValueRef(inner)
        | super::super::ast::TypeExprKind::RValueRef(inner) => {
            collect_deduction(inner, arg_ty.strip_ref(), subst);
        }
        _ => {}
    }
}

/// Split a template argument payload on top-level commas (angle/paren aware).
pub(super) fn split_top_level_args(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (i, c) in s.char_indices() {
        match c {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    if !s[start..].trim().is_empty() {
        out.push(s[start..].trim());
    }
    out
}

/// Resolve a spelled type name from a template payload to a CppType atom.
/// Primitive spellings map to their variants; anything else stays a
/// qualified `Class(name)` so later substitution keeps the full name.
pub(super) fn parse_type_atom(s: &str) -> CppType {
    let s = s.trim();
    let s = s.strip_prefix("const ").unwrap_or(s);
    match s {
        "void" => CppType::Void,
        "bool" => CppType::Bool,
        "char" => CppType::Char,
        "signed char" => CppType::SChar,
        "unsigned char" => CppType::UChar,
        "short" | "short int" => CppType::Short,
        "unsigned short" => CppType::UShort,
        "int" => CppType::Int,
        "unsigned" | "unsigned int" => CppType::UInt,
        "long" | "long int" => CppType::Long,
        "unsigned long" => CppType::ULong,
        "long long" => CppType::LongLong,
        "unsigned long long" => CppType::ULongLong,
        "float" => CppType::Float,
        "double" => CppType::Double,
        other => CppType::Class(other.to_owned()),
    }
}

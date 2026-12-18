//! Declaration-position GNU attribute interpretation for type layout (K-31a).
//!
//! Attributes at type-declaration positions used to be consumed and dropped by
//! `consume_declaration_attribute`, so utiny's own layout constants silently
//! diverged from clang's values on the original source (measured: packed
//! struct 7 vs 8 bytes, `aligned(16)` record 4 vs 16 bytes, typedef-aligned
//! member placement). This module is the single interpretation point:
//! `packed` flags, `aligned(N)` constant evaluation, `transparent_union` as a
//! union-type fact consumed by call-argument checking (W4-A), an explicit
//! diagnostic for type-affecting attributes this compiler does not implement
//! (`mode`, `address_space`, `copy`, `force`), and a plain skip for
//! layout-neutral ones (`section`, `used`, `counted_by`, ...). Attribute
//! spellings are normalized (`__packed__` == `packed`) and record prefix and
//! trailing positions feed the same facts.

use super::*;

/// Layout facts carried by one attribute position.
pub(crate) struct TypeAttrFacts {
    pub(crate) packed: bool,
    pub(crate) aligned: Option<u64>,
    /// GNU `transparent_union` on a union type (typedef trailing form, tag
    /// prefix form and `}` trailing form): call arguments accept the union
    /// itself or any member type (GCC "attribute transparent_union").
    pub(crate) transparent_union: bool,
}

impl TypeAttrFacts {
    pub(crate) fn none() -> Self {
        Self {
            packed: false,
            aligned: None,
            transparent_union: false,
        }
    }

    /// Prefix and trailing attributes of one declaration merge
    /// (`struct __attribute__((packed)) S {...} __attribute__((aligned(4)));`).
    pub(crate) fn merge(&mut self, other: TypeAttrFacts) {
        self.packed |= other.packed;
        if other.aligned.is_some() {
            self.aligned = other.aligned;
        }
        self.transparent_union |= other.transparent_union;
    }
}

/// Type-affecting attributes utiny does not implement. Silently dropping them
/// would miscompile layout/ABI, so they get an explicit diagnostic instead.
const TYPE_ATTR_UNSUPPORTED: [&str; 4] = ["mode", "address_space", "copy", "force"];

/// Captures every attribute at the current position and returns its layout
/// facts, advancing `index` past them. Replaces the plain skip loops at
/// record prefix/trailing positions and in the typedef parser.
pub(crate) fn capture_type_attr_facts(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<TypeAttrFacts> {
    let mut facts = TypeAttrFacts::none();
    while is_declaration_attribute_start(tokens, *index) {
        let start = *index;
        consume_declaration_attribute(tokens, index, file, source_len)?;
        facts.merge(attr_facts_from_span(&tokens[start..*index], file, env)?);
    }
    Ok(facts)
}

/// Captures member-position attributes (`int __attribute__((aligned(8))) b;`
/// and `int b __attribute__((packed));`). Callers wrap the member type with
/// `wrap_field_aligned` and carry `facts.packed` into the record layout pass:
/// member-level `packed` lowers only this member's placement alignment to 1
/// (clang-measured), which the normalized type wrapping cannot express.
pub(crate) fn capture_field_align(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<TypeAttrFacts> {
    capture_type_attr_facts(tokens, index, file, source_len, env)
}

/// Member-level `packed` on a bit-field member stays refused: packed bit-field
/// placement is not implemented, and an explicit diagnostic beats silently
/// dropping the attribute (W4-D keeps the refusal for this one shape).
pub(crate) fn member_packed_bitfield_error(span: Range<usize>, file: &str) -> Box<Diagnostic> {
    c11_error(
        file,
        span,
        "E-C11-ATTR-UNSUPPORTED",
        "type_check",
        "member-level __attribute__((packed)) on a bit-field member is not supported; pack the record instead",
    )
}

/// Wraps a member or typedef'd type so `size_and_align` honors
/// `aligned(N)`: alignment rises to `max(natural, N)` while sizeof keeps the
/// natural value (clang-measured: `typedef unsigned long u64a
/// __attribute__((aligned(32)))` gives sizeof 8, _Alignof 32).
pub(crate) fn wrap_field_aligned(ty: C11Type, facts: &TypeAttrFacts) -> C11Type {
    match facts.aligned {
        Some(n) if n > 1 => C11Type::Aligned(Box::new(ty), n),
        _ => ty,
    }
}

/// Interprets one `__attribute__(( ... ))` token span (keyword plus balanced
/// parens) into layout facts. The inner list is split on top-level commas and
/// each segment is interpreted separately.
fn attr_facts_from_span(
    span_tokens: &[Token],
    file: &str,
    env: &mut C11TypeEnv,
) -> C11Result<TypeAttrFacts> {
    let mut facts = TypeAttrFacts::none();
    let mut depth = 0usize;
    let mut seg: Vec<&Token> = Vec::new();
    for t in span_tokens {
        if let TokenKind::Symbol(s) = &t.kind {
            match s.as_str() {
                "(" => {
                    depth += 1;
                    // Paren opening an attribute-argument group (depth 3+)
                    // stays inside the segment: `aligned(sizeof(int))` needs
                    // balanced parens for the constant fold, and the
                    // aligned-argument extraction walks them. Only the two
                    // wrapper parens (`__attribute__((`) sit at depth <= 2.
                    if depth >= 3 {
                        seg.push(t);
                    }
                    continue;
                }
                ")" => {
                    depth = depth.saturating_sub(1);
                    if depth < 2 {
                        if !seg.is_empty() {
                            facts.merge(attr_facts_from_seg(&seg, file, env)?);
                            seg.clear();
                        }
                        break;
                    }
                    // Paren closing an argument group stays inside the
                    // segment so the argument token range stays balanced.
                    seg.push(t);
                    continue;
                }
                "," if depth == 2 => {
                    if !seg.is_empty() {
                        facts.merge(attr_facts_from_seg(&seg, file, env)?);
                        seg.clear();
                    }
                    continue;
                }
                _ => {}
            }
        }
        if depth >= 2 {
            seg.push(t);
        }
    }
    Ok(facts)
}

/// Interprets one attribute (name token plus optional argument parens).
fn attr_facts_from_seg(
    seg: &[&Token],
    file: &str,
    env: &mut C11TypeEnv,
) -> C11Result<TypeAttrFacts> {
    let name = match seg.first().map(|t| &t.kind) {
        Some(TokenKind::Ident(n)) | Some(TokenKind::Keyword(n)) => n.trim_matches('_').to_owned(),
        _ => return Ok(TypeAttrFacts::none()),
    };
    if name == "packed" {
        return Ok(TypeAttrFacts {
            packed: true,
            aligned: None,
            transparent_union: false,
        });
    }
    if name == "transparent_union" {
        // GNU transparent_union: recorded as a union-type fact; the union
        // definition site flips `C11UnionDef::transparent` and call-argument
        // lowering accepts the union itself or any member type.
        return Ok(TypeAttrFacts {
            packed: false,
            aligned: None,
            transparent_union: true,
        });
    }
    if name == "aligned" {
        // Locate the argument token range between the balanced parens that
        // follow the attribute name.
        let arg: Vec<Token> = match seg.get(1).map(|t| &t.kind) {
            Some(TokenKind::Symbol(s)) if s == "(" => {
                let mut depth = 0usize;
                let mut end = seg.len();
                for (j, t) in seg.iter().enumerate().skip(1) {
                    if let TokenKind::Symbol(s) = &t.kind {
                        match s.as_str() {
                            "(" => depth += 1,
                            ")" => {
                                depth = depth.saturating_sub(1);
                                if depth == 0 {
                                    end = j;
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                seg[2..end].iter().map(|t| (*t).clone()).collect()
            }
            _ => Vec::new(),
        };
        if arg.is_empty() {
            // GNU C aligned 属性省略实参（裸 `aligned` 与空括号形态
            // `aligned()`）表示目标机最大有用对齐（GNU C 手册 aligned 属性；
            // x86_64 System V 为 16 字节），不是错误。
            const MAX_USEFUL_ALIGNMENT: u64 = 16;
            return Ok(TypeAttrFacts {
                packed: false,
                aligned: Some(MAX_USEFUL_ALIGNMENT),
                transparent_union: false,
            });
        }
        let mut i = 0usize;
        let n = parse_const_u64(&arg, &mut i, file, usize::MAX, env).map_err(|_| {
            attr_unsupported_error(
                seg[0].span.clone(),
                file,
                "aligned(...) needs a constant power-of-two argument",
            )
        })?;
        if !n.is_power_of_two() {
            return Err(attr_unsupported_error(
                seg[0].span.clone(),
                file,
                format!("aligned({n}) must be a power-of-two constant"),
            ));
        }
        return Ok(TypeAttrFacts {
            packed: false,
            aligned: Some(n),
            transparent_union: false,
        });
    }
    if TYPE_ATTR_UNSUPPORTED.contains(&name.as_str()) {
        return Err(attr_unsupported_error(
            seg[0].span.clone(),
            file,
            format!(
                "attribute {name} changes type layout or semantics and is not supported here; utiny refuses instead of silently dropping it"
            ),
        ));
    }
    Ok(TypeAttrFacts::none())
}

fn attr_unsupported_error(
    span: Range<usize>,
    file: &str,
    msg: impl Into<String>,
) -> Box<Diagnostic> {
    c11_error(file, span, "E-C11-ATTR-UNSUPPORTED", "type_check", msg)
}

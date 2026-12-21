use super::*;

/// Reads the optional tag of a struct specifier. An anonymous definition gets
/// a name derived from the number of known definitions so far.
pub(super) fn parse_struct_tag(
    tokens: &[Token],
    index: &mut usize,
    env: &C11TypeEnv,
    kw_span: &Range<usize>,
) -> (String, Range<usize>) {
    match tokens.get(*index) {
        Some(Token {
            kind: TokenKind::Ident(n),
            span,
        }) => {
            *index += 1;
            (n.clone(), span.clone())
        }
        _ => (
            format!("__anon_struct_{}", env.structs.len()),
            kw_span.clone(),
        ),
    }
}

/// Handles the declaration forms without a body: an existing tag, an ISO C11
/// forward declaration, or an error. Returns the resolved type, or `None` when
/// a `{` follows and the definition continues.
pub(super) fn resolve_forward_or_existing(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    env: &mut C11TypeEnv,
    tag_name: String,
    tag_span: &Range<usize>,
) -> C11Result<Option<C11Type>> {
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "{") {
        return Ok(None);
    }
    // `struct Tag;` at block scope declares a new incomplete local tag that
    // shadows any outer definition unless this exact scope already names it.
    if matches!(tokens.get(*index), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == ";") {
        if let Some(id) = env.lookup_struct_tag_in_current_scope(&tag_name) {
            return Ok(Some(C11Type::Struct(id)));
        }
        let (id, _) = push_incomplete_struct(&tag_name, tag_span, file, env);
        env.define_struct_tag(tag_name, id);
        return Ok(Some(C11Type::Struct(id)));
    }
    if let Some(id) = env.lookup_struct_tag(&tag_name) {
        return Ok(Some(C11Type::Struct(id)));
    }
    // Allow ISO C11 forward declaration (`struct Foo;` or `struct Foo *p;` / `typedef struct Foo *Bar;`),
    // plus the typedef-alias form `typedef struct Foo Bar;` / `typedef struct Foo Bar *P;`
    // (C11 6.7.2.3: typedefs of incomplete types are legal). A plain variable
    // declaration `struct Foo var;` keeps its incomplete-type diagnostic.
    let next_is_ident = matches!(
        tokens.get(*index),
        Some(Token {
            kind: TokenKind::Ident(_),
            ..
        })
    );
    // An identifier after the tag is a declarator: `extern struct Foo x;`
    // (interface declaration, C11 6.7.2.3) and tentative `struct Foo x;`
    // both reference the record before its body is seen. The parser
    // resolves the placeholder here; the declaration site decides whether
    // the name is storage or interface.
    // `)` covers the typeof operand position (`typeof(struct Tag)`,
    // hrtimer.h:172 DECLARE_PER_CPU): the tag starts as an incomplete
    // record that the later definition fills in place.
    let is_forward_ref = matches!(
        tokens.get(*index),
        Some(Token { kind: TokenKind::Symbol(s), .. })
            if s == "*" || s == ";" || s == ")"
    ) || next_is_ident;
    if is_forward_ref {
        let (id, _) = push_incomplete_struct(&tag_name, tag_span, file, env);
        env.define_struct_tag(tag_name, id);
        return Ok(Some(C11Type::Struct(id)));
    }
    Err(c11_error(
        file,
        tag_span.clone(),
        "E-TYPE-STRUCT-FIELD",
        "type_check",
        format!("incomplete or recursive struct {tag_name}"),
    ))
}

/// Pre-reserves an incomplete record so self-referential pointer fields
/// (`struct Node *next`) and forward typedefs resolve while the body is parsed.
pub(super) fn reserve_incomplete_placeholder(
    tag_name: &str,
    tag_span: &Range<usize>,
    file: &str,
    env: &mut C11TypeEnv,
) -> Option<(usize, TypeId)> {
    if let Some(existing_id) = env.lookup_struct_tag_in_current_scope(tag_name) {
        if !env.structs[existing_id].complete {
            return Some((existing_id, env.structs[existing_id].ir_id));
        }
        return None;
    }
    let (id, placeholder_ir) = push_incomplete_struct(tag_name, tag_span, file, env);
    env.define_struct_tag(tag_name.to_owned(), id);
    Some((id, placeholder_ir))
}

/// Adds an incomplete record. The caller decides whether the struct name is
/// registered for lookup.
fn push_incomplete_struct(
    tag_name: &str,
    tag_span: &Range<usize>,
    file: &str,
    env: &mut C11TypeEnv,
) -> (usize, TypeId) {
    let placeholder_ir = incomplete_record_ir_fn::opaque_struct(tag_name, file, env);
    let id = env.structs.len();
    env.structs.push(C11StructDef {
        name: tag_name.to_owned(),
        file: file.to_owned(),
        span: tag_span.clone(),
        fields: Vec::new(),
        size: 0,
        align: 0,
        has_flex_array: false,
        flex_member: None,
        ir_id: placeholder_ir,
        def_digest: "__incomplete__".to_owned(),
        complete: false,
    });
    (id, placeholder_ir)
}

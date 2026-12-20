use super::*;

/// Parameter type list shared by `(*name)(...)` and the direct function
/// declarator `name(...)`: `(void)` / empty / typed parameters / a trailing
/// `...`, with the ISO C11 §6.7.6.3p7 unsized-array parameter decay
/// `T name[] -> T *`. Returns the parameter types and whether the list ends
/// with `...` (W12-A: variadic function pointers).
#[allow(clippy::too_many_arguments)]
pub(super) fn parse_fn_param_list(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
    env: &mut C11TypeEnv,
) -> C11Result<(Vec<C11Type>, bool)> {
    let mut params = Vec::new();
    if matches!(
        (tokens.get(*index), tokens.get(*index + 1)),
        (
            Some(Token {
                kind: TokenKind::Keyword(k),
                ..
            }),
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            })
        ) if k == "void" && s == ")"
    ) {
        *index += 2;
        return Ok((params, false));
    }
    if matches!(
        tokens.get(*index),
        Some(Token {
            kind: TokenKind::Symbol(s),
            ..
        }) if s == ")"
    ) {
        *index += 1;
        return Ok((params, false));
    }
    loop {
        if matches!(
            tokens.get(*index),
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            }) if s == "..."
        ) {
            *index += 1;
            expect_slice_sym(tokens, index, ")", file, source_len)?;
            return Ok((params, true));
        }
        let (pt, pq) = parse_type_specifier_with_quals(tokens, index, file, source_len, env)?;
        // W5-K1 (A, AC-STD-NATIVE-18): each parameter goes through the full
        // recursive declarator parser, so a parameter may itself be a
        // function pointer with its own parameter list
        // (`int (*setup_vq)(unsigned int idx, void (*callback)(int vq))`,
        // drivers/virtio/virtio_pci_common.h:104) or carry GNU attributes
        // before `*` (include/linux/efi.h:1210). Parameter names are not
        // recorded here — function-pointer parameter lists keep types
        // only — and the C11 §6.7.6.3p7 array decay stays inside
        // parse_declarator_impl, driven by parse_param_declarator below.
        let (_, pty, _, _) = parse_param_declarator(pt, pq, tokens, index, file, source_len, env)?;
        while is_declaration_attribute_start(tokens, *index) {
            consume_declaration_attribute(tokens, index, file, source_len)?;
        }
        params.push(pty);
        if matches!(
            tokens.get(*index),
            Some(Token {
                kind: TokenKind::Symbol(s),
                ..
            }) if s == ")"
        ) {
            *index += 1;
            break;
        }
        expect_slice_sym(tokens, index, ",", file, source_len)?;
    }
    Ok((params, false))
}

/// Consumes one balanced `[...]` bracket group with the cursor on the
/// opening `[` (consumed here), leaving the cursor just past the matching
/// `]`. Shared by the two parameter-decay sites (C11 §6.7.6.3p7), which
/// drop the outermost dimension without interpreting the tokens between
/// the brackets (clang/gcc accept `T name[]`, `T name[N]`, `[static N]`,
/// `[const]`, `[*]`).
pub(crate) fn skip_balanced_bracket_group(
    tokens: &[Token],
    index: &mut usize,
    file: &str,
    source_len: usize,
) -> C11Result<()> {
    *index += 1;
    let mut depth = 1usize;
    while depth > 0 {
        let tok = tokens.get(*index).ok_or_else(|| {
            c11_error(
                file,
                source_len..source_len,
                "E-C11-SYNTAX",
                "parse",
                "unterminated array parameter declarator",
            )
        })?;
        if let TokenKind::Symbol(s) = &tok.kind {
            match s.as_str() {
                "[" => depth += 1,
                "]" => depth -= 1,
                _ => {}
            }
        }
        *index += 1;
    }
    Ok(())
}

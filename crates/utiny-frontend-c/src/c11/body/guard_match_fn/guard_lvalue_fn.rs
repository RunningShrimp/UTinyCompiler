//! Conservative write-root fallback for lvalues that `parse_path` cannot
//! normalize: typedef-pointer casts, compound cast operands, conditional and
//! comma expressions, unresolved inc/dec operands, and complex address-of
//! operands. Roots go into `paths` (never `names`) so field guards are
//! invalidated without escaping bare local variables.

use super::super::guard_scan_fn::{is_decl_lvalue, parse_path, sym};
use super::super::*;
use super::guard_lvalue_cast_fn::{collect_roots, ends_operand, forward_operand_end, is_unary_amp};
use super::guard_lvalue_decl_fn::is_declaration_init;

pub(super) fn is_assign_sym(s: &str) -> bool {
    [
        "=", "+=", "-=", "*=", "/=", "%=", "<<=", ">>=", "&=", "^=", "|=",
    ]
    .contains(&s)
}

pub(super) fn is_stmt_kw(kw: &str) -> bool {
    [
        "if", "else", "while", "for", "do", "switch", "case", "default", "return", "break",
        "continue", "goto",
    ]
    .contains(&kw)
}

pub(super) fn is_qual_kw(kw: &str) -> bool {
    [
        "const",
        "volatile",
        "restrict",
        "_Atomic",
        "inline",
        "_Noreturn",
        "static",
        "extern",
        "register",
        "auto",
        "_Thread_local",
        "_Alignas",
    ]
    .contains(&kw)
}

pub(super) fn is_decl_kw(kw: &str) -> bool {
    is_qual_kw(kw)
        || [
            "void",
            "char",
            "short",
            "int",
            "long",
            "float",
            "double",
            "signed",
            "unsigned",
            "_Bool",
            "_Complex",
            "_Imaginary",
            "struct",
            "union",
            "enum",
            "typedef",
            "typeof",
            "typeof_unqual",
            "auto_type",
        ]
        .contains(&kw)
}

fn write_boundary(tok: &Token) -> bool {
    match &tok.kind {
        TokenKind::Symbol(s) => !matches!(s.as_str(), "." | "->"),
        TokenKind::Keyword(kw) => is_stmt_kw(kw) || kw == "sizeof",
        _ => false,
    }
}

fn lvalue_start(tokens: &[Token], op: usize) -> usize {
    let (mut paren, mut bracket) = (0usize, 0usize);
    let mut j = op;
    while j > 0 {
        let tok = &tokens[j - 1];
        match &tok.kind {
            TokenKind::Symbol(s) if s == ")" => {
                paren += 1;
                j -= 1;
            }
            TokenKind::Symbol(s) if s == "(" => {
                if paren == 0 {
                    break;
                }
                paren -= 1;
                j -= 1;
            }
            TokenKind::Symbol(s) if s == "]" => {
                bracket += 1;
                j -= 1;
            }
            TokenKind::Symbol(s) if s == "[" => {
                if bracket == 0 {
                    break;
                }
                bracket -= 1;
                j -= 1;
            }
            _ if paren == 0 && bracket == 0 && write_boundary(tok) => break,
            _ => j -= 1,
        }
    }
    j
}

fn exact_covers(tokens: &[Token], start: usize, op: usize) -> bool {
    (start..op).any(|k| {
        let candidate = matches!(tokens[k].kind, TokenKind::Ident(_))
            || sym(tokens.get(k), "(")
            || sym(tokens.get(k), "*");
        if !candidate {
            return false;
        }
        if matches!(tokens[k].kind, TokenKind::Ident(_))
            && k > 0
            && (sym(tokens.get(k - 1), ".") || sym(tokens.get(k - 1), "->"))
        {
            return false;
        }
        parse_path(tokens, k)
            .is_some_and(|(path, p)| p == op && (path.contains(':') || !is_decl_lvalue(tokens, k)))
    })
}

pub(super) fn fallback_paths(tokens: &[Token]) -> BTreeSet<String> {
    let mut roots = BTreeSet::new();
    for i in 0..tokens.len() {
        let TokenKind::Symbol(s) = &tokens[i].kind else {
            continue;
        };
        match s.as_str() {
            "++" | "--" if i > 0 && ends_operand(&tokens[i - 1]) => {
                let start = lvalue_start(tokens, i);
                if !is_declaration_init(tokens, start, i) && !exact_covers(tokens, start, i) {
                    collect_roots(tokens, start, i, &mut roots);
                }
            }
            "++" | "--" => {
                let start = i + 1;
                let end = forward_operand_end(tokens, start);
                if !matches!(parse_path(tokens, start), Some((_, p)) if p == end) {
                    collect_roots(tokens, start, end, &mut roots);
                }
            }
            "&" if is_unary_amp(tokens, i) => {
                let start = i + 1;
                let end = forward_operand_end(tokens, start);
                if !matches!(parse_path(tokens, start), Some((_, p)) if p == end) {
                    collect_roots(tokens, start, end, &mut roots);
                }
            }
            s if is_assign_sym(s) => {
                let start = lvalue_start(tokens, i);
                if is_declaration_init(tokens, start, i) {
                    continue;
                }
                if !exact_covers(tokens, start, i) {
                    collect_roots(tokens, start, i, &mut roots);
                }
            }
            _ => {}
        }
    }
    roots
}

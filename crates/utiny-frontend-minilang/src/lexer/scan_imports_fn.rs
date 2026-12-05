use super::*;

/// Leniently scans top-level `import <ident>;` declarations for dependency graph extraction.
/// Never fails on downstream syntax errors so `compile_unit` can still report full diagnostics.
pub fn scan_imports(file: &str, src: &str) -> Vec<(String, Range<usize>)> {
    let mut dummy = DiagnosticBag::default();
    let tokens = lex_file(file, src, &mut dummy);
    let mut out = Vec::new();
    let mut idx = 0usize;
    let n = tokens.len();

    // Optional `module <ident>;`
    if idx < n && tokens[idx].kind == TokenKind::Module {
        idx += 1;
        if idx < n && matches!(tokens[idx].kind, TokenKind::Ident(_)) {
            idx += 1;
        }
        if idx < n && tokens[idx].kind == TokenKind::Semi {
            idx += 1;
        }
    }

    while idx < n {
        match &tokens[idx].kind {
            TokenKind::Import => {
                let start = tokens[idx].span.start;
                idx += 1;
                if idx < n {
                    if let TokenKind::Ident(name) = &tokens[idx].kind {
                        let mut end = tokens[idx].span.end;
                        let mod_name = name.clone();
                        idx += 1;
                        if idx < n && tokens[idx].kind == TokenKind::Semi {
                            end = tokens[idx].span.end;
                            idx += 1;
                        }
                        out.push((mod_name, start..end));
                        continue;
                    }
                }
                // Skip malformed import to next `;` or item keyword
                while idx < n
                    && !matches!(
                        tokens[idx].kind,
                        TokenKind::Semi
                            | TokenKind::Import
                            | TokenKind::Pub
                            | TokenKind::Fn
                            | TokenKind::Struct
                            | TokenKind::Eof
                    )
                {
                    idx += 1;
                }
                if idx < n && tokens[idx].kind == TokenKind::Semi {
                    idx += 1;
                }
            }
            TokenKind::Semi => {
                idx += 1;
            }
            _ => break,
        }
    }

    out
}

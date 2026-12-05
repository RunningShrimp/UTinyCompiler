use super::*;

pub(super) fn tokenize(source: &str, file: &str) -> Result<Vec<Token>, Box<Diagnostic>> {
    let bytes = source.as_bytes();
    let mut index = 0;
    let mut tokens = Vec::new();
    while index < bytes.len() {
        let byte = bytes[index];
        if byte.is_ascii_whitespace() {
            index += 1;
            continue;
        }
        let rest = &source[index..];
        if let Some(comment) = rest.strip_prefix("//") {
            index += 2 + comment.find('\n').unwrap_or(comment.len());
            continue;
        }
        if let Some(comment) = rest.strip_prefix("/*") {
            let end = comment.find("*/").ok_or_else(|| {
                syntax_error(file, index..source.len(), "unterminated block comment")
            })?;
            index += 4 + end;
            continue;
        }
        if byte.is_ascii_alphabetic() || byte == b'_' {
            let start = index;
            index += 1;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_')
            {
                index += 1;
            }
            let word = &source[start..index];
            if is_keyword(word) {
                tokens.push(Token::Keyword {
                    text: word.to_owned(),
                    span: start..index,
                });
            } else {
                tokens.push(Token::Ident {
                    text: word.to_owned(),
                    span: start..index,
                });
            }
            continue;
        }
        if byte.is_ascii_digit() {
            let start = index;
            index += 1;
            while index < bytes.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
            let digits = &source[start..index];
            if digits.len() > 1 && byte == b'0' {
                return Err(syntax_error(
                    file,
                    start..index,
                    "integer literal cannot have a leading zero",
                ));
            }
            let value = digits.parse::<i32>().map_err(|_| {
                syntax_error(file, start..index, "integer literal is outside i32 range")
            })?;
            tokens.push(Token::Integer {
                value,
                span: start..index,
            });
            continue;
        }
        if matches!(byte, b'+' | b'-') && bytes.get(index + 1) == Some(&byte) {
            return Err(syntax_error(
                file,
                index..index + 2,
                "increment and decrement operators are outside C0",
            ));
        }
        if let Some(operator) = ["&&", "||", "==", "!=", "<=", ">="]
            .into_iter()
            .find(|operator| rest.starts_with(operator))
        {
            tokens.push(Token::Symbol {
                value: operator.to_owned(),
                span: index..index + 2,
            });
            index += 2;
            continue;
        }
        if "(){};,+-*/%=!<>".contains(byte as char) {
            tokens.push(Token::Symbol {
                value: rest[..1].to_owned(),
                span: index..index + 1,
            });
            index += 1;
            continue;
        }
        let character = rest
            .chars()
            .next()
            .expect("source index must point to a character");
        return Err(syntax_error(
            file,
            index..index + character.len_utf8(),
            format!("unexpected character {character:?}"),
        ));
    }
    Ok(tokens)
}

pub(super) fn is_keyword(word: &str) -> bool {
    matches!(
        word,
        "auto"
            | "break"
            | "case"
            | "char"
            | "const"
            | "continue"
            | "default"
            | "do"
            | "double"
            | "else"
            | "enum"
            | "extern"
            | "float"
            | "for"
            | "goto"
            | "if"
            | "inline"
            | "int"
            | "long"
            | "register"
            | "restrict"
            | "return"
            | "short"
            | "signed"
            | "sizeof"
            | "static"
            | "struct"
            | "switch"
            | "typedef"
            | "union"
            | "unsigned"
            | "void"
            | "volatile"
            | "while"
            | "_Alignas"
            | "_Alignof"
            | "_Atomic"
            | "_Bool"
            | "_Complex"
            | "_Generic"
            | "_Imaginary"
            | "_Noreturn"
            | "_Static_assert"
            | "_Thread_local"
    )
}

pub(super) fn binary_operator(symbol: &str) -> Option<(BinaryOp, u8)> {
    use BinaryOp::{And, Arithmetic, Compare, Or};
    Some(match symbol {
        "||" => (Or, 1),
        "&&" => (And, 2),
        "==" => (Compare(CompareOp::Eq), 3),
        "!=" => (Compare(CompareOp::Ne), 3),
        "<" => (Compare(CompareOp::Lt), 4),
        "<=" => (Compare(CompareOp::Le), 4),
        ">" => (Compare(CompareOp::Gt), 4),
        ">=" => (Compare(CompareOp::Ge), 4),
        "+" => (Arithmetic(I32Op::Add), 5),
        "-" => (Arithmetic(I32Op::Sub), 5),
        "*" => (Arithmetic(I32Op::Mul), 6),
        "/" => (Arithmetic(I32Op::Div), 6),
        "%" => (Arithmetic(I32Op::Rem), 6),
        _ => return None,
    })
}

impl Token {
    pub(super) fn span(&self) -> Range<usize> {
        match self {
            Self::Keyword { span, .. }
            | Self::Ident { span, .. }
            | Self::Integer { span, .. }
            | Self::Symbol { span, .. } => span.clone(),
        }
    }
}

pub(super) fn syntax_error(
    file: &str,
    span: Range<usize>,
    message: impl Into<String>,
) -> Box<Diagnostic> {
    let mut diagnostic = Diagnostic::project_config(
        "E-C0-SYNTAX",
        message,
        "write a c0-safe/0.1 main function with an integer return expression",
    );
    diagnostic.category = "user_source".to_owned();
    diagnostic.stage = "parse".to_owned();
    diagnostic.primary = Some(Box::new(SourceSpan {
        file: file.to_owned(),
        start: span.start,
        end: span.end,
    }));
    diagnostic
}

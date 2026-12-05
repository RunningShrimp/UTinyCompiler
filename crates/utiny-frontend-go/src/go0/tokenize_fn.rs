use super::*;

pub(super) fn tokenize<'a>(source: &'a str, file: &str) -> Result<Vec<Token<'a>>, Box<Diagnostic>> {
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < source.len() {
        let start = index;
        let rest = &source[start..];
        let byte = rest.as_bytes()[0];
        if matches!(byte, b' ' | b'\t' | b'\r' | b'\n') {
            if byte == b'\n' {
                insert_semicolon(&mut tokens, start);
            }
            index += 1;
            continue;
        }
        if rest.starts_with("//") {
            index += rest.find('\n').unwrap_or(rest.len());
            continue;
        }
        if let Some(comment) = rest.strip_prefix("/*") {
            let Some(end) = comment.find("*/") else {
                return Err(syntax_error(
                    file,
                    start..source.len(),
                    "unterminated block comment",
                ));
            };
            if let Some(offset) = comment[..end].find('\n') {
                insert_semicolon(&mut tokens, start + 2 + offset);
            }
            index += end + 4;
            continue;
        }

        let ends_line = if starts_identifier(byte) {
            index += 1;
            while source
                .as_bytes()
                .get(index)
                .is_some_and(|next| next.is_ascii_alphanumeric() || *next == b'_')
            {
                index += 1;
            }
            let word = &source[start..index];
            !is_keyword(word) || matches!(word, "break" | "continue" | "fallthrough" | "return")
        } else if byte.is_ascii_digit() {
            index += 1;
            while source.as_bytes().get(index).is_some_and(u8::is_ascii_digit) {
                index += 1;
            }
            if byte == b'0' && index > start + 1 {
                return Err(syntax_error(
                    file,
                    start..index,
                    "decimal literal has a leading zero",
                ));
            }
            true
        } else if let Some(operator) = [":=", "<=", ">=", "==", "!=", "&&", "||", "++", "--"]
            .into_iter()
            .find(|operator| rest.starts_with(operator))
        {
            index += operator.len();
            matches!(operator, "++" | "--")
        } else if b"(){}[];=+-*/%!<>,".contains(&byte) {
            index += 1;
            matches!(byte, b')' | b']' | b'}')
        } else {
            let character = rest.chars().next().expect("source remainder is non-empty");
            return Err(syntax_error(
                file,
                start..start + character.len_utf8(),
                format!("unexpected character {character:?}"),
            ));
        };
        tokens.push(Token {
            text: &source[start..index],
            span: start..index,
            ends_line,
        });
    }
    insert_semicolon(&mut tokens, source.len());
    Ok(tokens)
}

pub(super) fn starts_identifier(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

pub(super) fn is_keyword(word: &str) -> bool {
    matches!(
        word,
        "break"
            | "case"
            | "chan"
            | "const"
            | "continue"
            | "default"
            | "defer"
            | "else"
            | "fallthrough"
            | "for"
            | "func"
            | "go"
            | "goto"
            | "if"
            | "import"
            | "interface"
            | "map"
            | "package"
            | "range"
            | "return"
            | "select"
            | "struct"
            | "switch"
            | "type"
            | "var"
    )
}

pub(super) fn is_identifier(word: &str) -> bool {
    word.as_bytes()
        .first()
        .copied()
        .is_some_and(starts_identifier)
        && !is_keyword(word)
        && !matches!(word, "_" | "int" | "bool" | "true" | "false")
}

pub(super) struct Parser<'a, 'project, 'facts> {
    pub(super) cursor: Cursor<'a>,
    pub(super) definitions: &'project BTreeMap<&'a str, FunctionDecl<'a>>,
    pub(super) indices: &'project BTreeMap<&'a str, usize>,
    pub(super) return_type: ValueType,
    pub(super) function: &'a str,
    pub(super) facts: Option<&'facts mut AnalysisFacts>,
    pub(super) emit_ir: bool,
    pub(super) scopes: Vec<BTreeMap<&'a str, Local<'a>>>,
    pub(super) loops: Vec<LoopContext>,
    pub(super) blocks: Vec<BlockIr>,
    pub(super) current_block: Option<usize>,
    pub(super) next_slot: usize,
}

pub(super) struct LoopContext {
    pub(super) continue_block: Option<usize>,
    pub(super) break_blocks: Vec<usize>,
    pub(super) has_break: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Local<'a> {
    pub(super) slot: usize,
    pub(super) ty: ValueType,
    pub(super) declaration: &'a Token<'a>,
}

pub(super) struct Expression {
    pub(super) span: Range<usize>,
    pub(super) ty: ValueType,
    pub(super) kind: ExpressionKind,
}

pub(super) enum ExpressionKind {
    Integer(Integer),
    Boolean(bool),
    Load(usize),
    Call {
        function: usize,
        arguments: Vec<Expression>,
    },
    Unary(Instruction, Box<Expression>),
    Binary {
        operator: BinaryOp,
        operator_span: Range<usize>,
        left: Box<Expression>,
        right: Box<Expression>,
    },
}

impl Expression {
    pub(super) fn integer(span: Range<usize>, value: Integer) -> Self {
        Self {
            span,
            ty: ValueType::I32,
            kind: ExpressionKind::Integer(value),
        }
    }

    pub(super) fn boolean(span: Range<usize>, value: bool) -> Self {
        Self {
            span,
            ty: ValueType::Bool,
            kind: ExpressionKind::Boolean(value),
        }
    }

    pub(super) fn can_branch(&self) -> bool {
        match &self.kind {
            ExpressionKind::Unary(_, value) => value.can_branch(),
            ExpressionKind::Binary {
                operator: BinaryOp::And | BinaryOp::Or,
                ..
            } => true,
            ExpressionKind::Binary { left, right, .. } => left.can_branch() || right.can_branch(),
            ExpressionKind::Call { arguments, .. } => arguments.iter().any(Expression::can_branch),
            _ => false,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum BinaryOp {
    Arithmetic(I32Op),
    Compare(CompareOp),
    And,
    Or,
}

pub(super) fn binary_operator(token: &str) -> Option<(BinaryOp, u8)> {
    use BinaryOp::{And, Arithmetic, Compare, Or};
    Some(match token {
        "||" => (Or, 1),
        "&&" => (And, 2),
        "==" => (Compare(CompareOp::Eq), 3),
        "!=" => (Compare(CompareOp::Ne), 3),
        "<" => (Compare(CompareOp::Lt), 3),
        "<=" => (Compare(CompareOp::Le), 3),
        ">" => (Compare(CompareOp::Gt), 3),
        ">=" => (Compare(CompareOp::Ge), 3),
        "+" => (Arithmetic(I32Op::Add), 4),
        "-" => (Arithmetic(I32Op::Sub), 4),
        "*" => (Arithmetic(I32Op::Mul), 5),
        "/" => (Arithmetic(I32Op::Div), 5),
        "%" => (Arithmetic(I32Op::Rem), 5),
        _ => return None,
    })
}

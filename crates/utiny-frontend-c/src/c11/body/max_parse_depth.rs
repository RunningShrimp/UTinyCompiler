use super::*;

pub(super) const MAX_PARSE_DEPTH: usize = 48;

pub(in super::super) struct Symbols<'a> {
    pub(in super::super) indices: &'a BTreeMap<String, usize>,
    pub(in super::super) signatures: &'a BTreeMap<String, Signature>,
    pub(in super::super) spans: &'a BTreeMap<String, SourceSpan>,
    pub(in super::super) extern_imports: Option<&'a BTreeMap<String, usize>>,
    pub(in super::super) extern_thunks: Option<&'a BTreeMap<String, usize>>,
    pub(in super::super) globals: &'a [GlobalVarDecl],
    pub(in super::super) sources: &'a BTreeMap<String, String>,
}

pub(super) fn collect_addressed_names(tokens: &[Token]) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    for i in 0..tokens.len() {
        // asm operand storage: `"constraint" ( name )` takes the address of
        // `name` (outputs write through the pointer; inputs may alias), so the
        // named local must live in a stack cell. `StringLit (` is otherwise
        // invalid C, so the over-approximation only affects asm operands.
        if i > 0
            && matches!(tokens[i].kind, TokenKind::Symbol(ref s) if s == "(")
            && matches!(tokens[i - 1].kind, TokenKind::StringLit(_))
        {
            if let Some(Token {
                kind: TokenKind::Ident(name),
                ..
            }) = tokens.get(i + 1)
            {
                set.insert(name.clone());
            }
        }
        // r14 card 5: a member access on a local struct (`s.field`,
        // `s.arr[i]`) may need the object's address (an array member decays,
        // bit-fields and aggregates store through the cell); mark the base
        // identifier addressable.
        if let TokenKind::Ident(name) = &tokens[i].kind {
            if matches!(
                tokens.get(i + 1),
                Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "."
            ) {
                set.insert(name.clone());
            }
        }
        if matches!(tokens[i].kind, TokenKind::Symbol(ref s) if s == "&") {
            let mut j = i + 1;
            while matches!(tokens.get(j), Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "(")
            {
                j += 1;
            }
            if let Some(Token {
                kind: TokenKind::Ident(name),
                ..
            }) = tokens.get(j)
            {
                set.insert(name.clone());
            }
        }
    }
    set
}

#[allow(clippy::too_many_arguments)]
pub(in super::super) fn lower_bag(
    def: &FunctionDecl,
    sig_logs: &[Vec<(String, Signature)>],
    symbols: &Symbols<'_>,
    env: &mut C11TypeEnv,
    emit_ir: bool,
    facts: Option<&mut AnalysisFacts>,
    bag: &mut DiagnosticBag,
    recovery_steps: &mut usize,
) -> Option<FunctionIrV2> {
    let steps_in = *recovery_steps;
    match lower_impl(
        def,
        sig_logs,
        symbols,
        env,
        emit_ir,
        facts,
        Some(bag),
        steps_in,
    ) {
        Ok((ir, rem)) => {
            *recovery_steps = rem;
            ir
        }
        Err(err) => {
            bag.push_boxed(err);
            *recovery_steps = recovery_steps.saturating_sub(1);
            None
        }
    }
}

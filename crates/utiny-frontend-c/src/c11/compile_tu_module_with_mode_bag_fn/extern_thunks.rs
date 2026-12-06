use super::*;

/// Synthesises one thunk per extern whose address is taken by a definition
/// body or a global initializer. Each thunk forwards its arguments through
/// `CallExtern`, so the rest of the module only ever sees direct calls.
pub(super) fn build_extern_thunks(
    extern_map: &BTreeMap<String, usize>,
    candidate_imports: &[ImportFunc],
    definitions: &[FunctionDecl],
    all_globals: &[GlobalVarDecl],
) -> (BTreeMap<String, usize>, Vec<FunctionIrV2>) {
    let mut addr_taken_externs: BTreeSet<String> = BTreeSet::new();
    let mut scan_for_fptr = |toks: &[Token]| {
        for (ti, tok) in toks.iter().enumerate() {
            if let TokenKind::Ident(n) = &tok.kind {
                if extern_map.contains_key(n) {
                    let is_direct_call = matches!(
                        toks.get(ti + 1),
                        Some(Token { kind: TokenKind::Symbol(s), .. }) if s == "("
                    );
                    if !is_direct_call {
                        addr_taken_externs.insert(n.clone());
                    }
                }
            }
        }
    };
    for def in definitions {
        if let Some(btoks) = &def.body {
            scan_for_fptr(btoks);
        }
    }
    for gv in all_globals {
        if let Some(itoks) = &gv.init_tokens {
            scan_for_fptr(itoks);
        }
    }
    let mut extern_thunks: BTreeMap<String, usize> = BTreeMap::new();
    let mut thunk_functions: Vec<FunctionIrV2> = Vec::new();
    for sym in addr_taken_externs {
        let imp_idx = extern_map[&sym];
        let imp = &candidate_imports[imp_idx];
        let fn_idx = definitions.len() + thunk_functions.len();
        extern_thunks.insert(sym.clone(), fn_idx);
        let mut insts = Vec::with_capacity(imp.params.len() + 1);
        for p in 0..imp.params.len() {
            insts.push(InstructionV2::LoadLocal(p));
        }
        insts.push(InstructionV2::CallExtern {
            import_idx: imp_idx,
        });
        thunk_functions.push(FunctionIrV2 {
            name: format!("__utiny_thunk_{sym}"),
            params: imp.params.clone(),
            results: imp.results.clone(),
            entry: 0,
            blocks: vec![utiny_ir::v2::inst::BlockIrV2 {
                instructions: insts,
                terminator: utiny_ir::v2::inst::TerminatorV2::Return {
                    count: imp.results.len(),
                },
            }],
        });
    }
    (extern_thunks, thunk_functions)
}

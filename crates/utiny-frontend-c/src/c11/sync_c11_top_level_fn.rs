use super::*;

pub(super) fn sync_c11_top_level(
    parser: &mut DeclParser,
    prev_idx: usize,
    recovery_steps: &mut usize,
) -> bool {
    if *recovery_steps == 0 {
        return false;
    }
    *recovery_steps -= 1;
    let mut depth = 0usize;
    let end_consumed = parser.index.min(parser.tokens.len());
    for tok in &parser.tokens[prev_idx.min(end_consumed)..end_consumed] {
        match &tok.kind {
            TokenKind::Symbol(s) if s == "{" => depth += 1,
            TokenKind::Symbol(s) if s == "}" => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    if parser.index <= prev_idx {
        parser.index = (prev_idx + 1).min(parser.tokens.len());
    }
    while let Some(tok) = parser.tokens.get(parser.index) {
        match &tok.kind {
            TokenKind::Symbol(s) if s == "{" => {
                depth += 1;
                parser.index += 1;
            }
            TokenKind::Symbol(s) if s == "}" => {
                depth = depth.saturating_sub(1);
                parser.index += 1;
                if depth == 0 {
                    while matches!(
                        parser.tokens.get(parser.index).map(|t| &t.kind),
                        Some(TokenKind::Symbol(s)) if s == ";"
                    ) {
                        parser.index += 1;
                    }
                    break;
                }
            }
            TokenKind::Symbol(s) if s == ";" && depth == 0 => {
                parser.index += 1;
                break;
            }
            _ => {
                parser.index += 1;
            }
        }
    }
    !parser.at_end()
}

pub(super) fn try_load_cached_c11(
    def: &FunctionDecl,
    env: &C11TypeEnv,
    emit_ir: bool,
    facts: Option<&mut AnalysisFacts>,
    cache: &mut dyn BodyCacheV2,
    bag: &mut DiagnosticBag,
) -> Result<Option<FunctionIrV2>, ()> {
    let collect_facts = facts.is_some();
    let Some(cached) = cache.load_body(&def.file, &def.signature.name, emit_ir, collect_facts)
    else {
        return Err(());
    };
    let limit = env.table.len() as u32;
    let valid_for_table = cached.ir.as_ref().is_none_or(|ir| {
        ir.params.iter().all(|t| t.0 < limit)
            && ir.results.iter().all(|t| t.0 < limit)
            && ir.blocks.iter().flat_map(|b| &b.instructions).all(|i| {
                use utiny_ir::v2::InstructionV2;
                match *i {
                    InstructionV2::Local(_, t)
                    | InstructionV2::ZeroInit(t)
                    | InstructionV2::ConstNull(t)
                    | InstructionV2::ConstFunc { ty: t, .. }
                    | InstructionV2::MakeArray { ty: t, .. }
                    | InstructionV2::MakeStruct { ty: t }
                    | InstructionV2::MakeUnion { ty: t, .. }
                    | InstructionV2::IndexArrayAt { ty: t, .. }
                    | InstructionV2::SetArrayElemAt { ty: t, .. }
                    | InstructionV2::ProjectField { ty: t, .. }
                    | InstructionV2::SetField { ty: t, .. }
                    | InstructionV2::ReadUnionFieldAt { ty: t, .. }
                    | InstructionV2::WriteUnionFieldAt { ty: t, .. }
                    | InstructionV2::StackAllocAt { ptr_ty: t, .. }
                    | InstructionV2::HeapAllocAt { ptr_ty: t, .. }
                    | InstructionV2::HeapFreeAt { ptr_ty: t, .. }
                    | InstructionV2::MarkReadonly { ptr_ty: t }
                    | InstructionV2::LoadPtrAt { ptr_ty: t, .. }
                    | InstructionV2::StorePtrAt { ptr_ty: t, .. }
                    | InstructionV2::PtrAddAt { ptr_ty: t, .. }
                    | InstructionV2::PtrDiffAt { ptr_ty: t, .. }
                    | InstructionV2::CallIndirectAt { func_ty: t, .. } => t.0 < limit,
                    InstructionV2::FieldPtr {
                        ptr_ty, out_ptr_ty, ..
                    } => ptr_ty.0 < limit && out_ptr_ty.0 < limit,
                    InstructionV2::CastAt { from, to, .. } => from.0 < limit && to.0 < limit,
                    _ => true,
                }
            })
    });
    if valid_for_table {
        if let Some(facts_ref) = facts {
            facts_ref.entities.extend(cached.facts.entities);
            facts_ref.references.extend(cached.facts.references);
        }
        for w in cached.warnings {
            bag.push(w);
        }
        Ok(cached.ir)
    } else {
        Err(())
    }
}

pub(super) fn signatures_compatible(a: &Signature, b: &Signature, env: &C11TypeEnv) -> bool {
    a.name == b.name
        && c11_types_compatible(&a.return_type, &b.return_type, env)
        && a.params.len() == b.params.len()
        && a.params
            .iter()
            .zip(&b.params)
            .all(|(x, y)| c11_types_compatible(x, y, env))
}

pub(crate) fn c11_types_compatible(a: &C11Type, b: &C11Type, env: &C11TypeEnv) -> bool {
    if a == b || a.is_poisoned() || b.is_poisoned() {
        return true;
    }
    match (a, b) {
        (C11Type::Struct(id1), C11Type::Struct(id2)) => {
            let s1 = &env.structs[*id1];
            let s2 = &env.structs[*id2];
            s1.name == s2.name && s1.def_digest == s2.def_digest
        }
        (C11Type::Union(id1), C11Type::Union(id2)) => {
            let u1 = &env.unions[*id1];
            let u2 = &env.unions[*id2];
            u1.name == u2.name && u1.def_digest == u2.def_digest
        }
        (C11Type::Enum(id1), C11Type::Enum(id2)) => {
            let e1 = &env.enums[*id1];
            let e2 = &env.enums[*id2];
            e1.name == e2.name && e1.variants == e2.variants
        }
        (C11Type::Array(e1, l1), C11Type::Array(e2, l2)) => {
            l1 == l2 && c11_types_compatible(e1, e2, env)
        }
        (
            C11Type::Pointer {
                target: t1,
                quals: q1,
            },
            C11Type::Pointer {
                target: t2,
                quals: q2,
            },
        ) => {
            q1.is_const == q2.is_const
                && q1.is_volatile == q2.is_volatile
                && q1.is_restrict == q2.is_restrict
                && q1.is_atomic == q2.is_atomic
                && c11_types_compatible(t1, t2, env)
        }
        (
            C11Type::FuncPtr {
                params: p1,
                return_type: r1,
            },
            C11Type::FuncPtr {
                params: p2,
                return_type: r2,
            },
        ) => {
            c11_types_compatible(r1, r2, env)
                && p1.len() == p2.len()
                && p1
                    .iter()
                    .zip(p2)
                    .all(|(x, y)| c11_types_compatible(x, y, env))
        }
        _ => false,
    }
}

pub(super) fn declaration_environment(
    symbols: &body::Symbols<'_>,
    definitions: &[FunctionDecl],
    env: &C11TypeEnv,
) -> Vec<u8> {
    // v3 (K-14): type-aware constant fold changes stored values; drop cached snapshots.
    let mut out = b"utiny.c11.declarations.v3".to_vec();
    encode_str(&mut out, DATA_MODEL_VERSION);
    encode_str(&mut out, NUMERIC_SEMANTICS_VERSION);
    encode_str(&mut out, TYPE_RULES_VERSION);
    encode_str(&mut out, &env.table.digest());
    encode_str(&mut out, &env.table.aggregate_layout_digest());
    for s in &env.structs {
        encode_str(&mut out, &s.name);
        encode_str(&mut out, &s.def_digest);
    }
    for u in &env.unions {
        encode_str(&mut out, &u.name);
        encode_str(&mut out, &u.def_digest);
    }
    for (name, sig) in symbols.signatures {
        encode_str(&mut out, name);
        encode_str(&mut out, &env.display_name(&sig.return_type));
        out.extend_from_slice(&(sig.params.len() as u64).to_be_bytes());
        for p in &sig.params {
            encode_str(&mut out, &env.display_name(p));
        }
        let span = &symbols.spans[name];
        encode_str(&mut out, &span.file);
        out.extend_from_slice(&(span.start as u64).to_be_bytes());
        out.extend_from_slice(&(span.end as u64).to_be_bytes());
        if let Some(&idx) = symbols.indices.get(name) {
            out.push(1);
            out.extend_from_slice(&(idx as u64).to_be_bytes());
            let d = &definitions[idx];
            encode_str(&mut out, &d.file);
            out.extend_from_slice(&(d.span.start as u64).to_be_bytes());
            out.extend_from_slice(&(d.span.end as u64).to_be_bytes());
        } else {
            out.push(0);
        }
    }
    out
}

pub(super) fn encode_str(buf: &mut Vec<u8>, s: &str) {
    buf.extend_from_slice(&(s.len() as u64).to_be_bytes());
    buf.extend_from_slice(s.as_bytes());
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Signature {
    pub(crate) name: String,
    pub(crate) params: Vec<C11Type>,
    pub(crate) return_type: C11Type,
    pub(crate) is_variadic: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct Parameter {
    pub(crate) name: String,
    pub(crate) ty: C11Type,
    pub(crate) quals: Qualifiers,
    pub(crate) span: Range<usize>,
    pub(crate) maybe_unused: bool,
}

pub(crate) struct FunctionDecl {
    pub(crate) signature: Signature,
    pub(crate) params: Vec<Parameter>,
    pub(crate) body: Option<Vec<Token>>,
    pub(crate) body_span: Option<Range<usize>>,
    pub(crate) span: Range<usize>,
    pub(crate) file: String,
    /// Name-resolution state for the body: instead of cloning the whole
    /// file-scope signature map into every declaration (quadratic live
    /// memory on header-heavy TUs), each declaration records a slice of the
    /// append-only signature log kept by the compile loop. `unit_log`
    /// selects the per-unit log and `visible_upto` is its prefix length at
    /// the moment this declaration was parsed (its own signature included).
    pub(crate) unit_log: usize,
    pub(crate) visible_upto: usize,
    pub(crate) is_static: bool,
    #[allow(dead_code)]
    pub(crate) attrs: C23Attrs,
}

impl FunctionDecl {
    pub(crate) fn is_entry(&self) -> bool {
        self.signature.name == "main"
            && self.signature.return_type == C11Type::Int
            && self.signature.params.is_empty()
    }
}

#[derive(Debug, Clone)]
pub(crate) enum TokenKind {
    Keyword(String),
    Ident(String),
    IntLit(String),
    FloatLit(String),
    CharLit(i32),
    StringLit(Vec<u8>),
    Symbol(String),
}

#[derive(Debug, Clone)]
pub(crate) struct Token {
    pub(crate) kind: TokenKind,
    pub(crate) span: Range<usize>,
}

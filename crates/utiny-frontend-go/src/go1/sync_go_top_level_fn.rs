use super::*;

pub(super) fn sync_go_top_level(
    cursor: &mut Cursor<'_>,
    prev_len: usize,
    recovery_steps: &mut usize,
) -> bool {
    if *recovery_steps == 0 {
        return false;
    }
    *recovery_steps -= 1;
    let mut brace_depth = 0usize;
    if cursor.tokens.len() >= prev_len && cursor.tokens.next().is_none() {
        return false;
    }
    while let Some(tok) = cursor.peek() {
        if brace_depth == 0 && matches!(tok.text, "func" | "type" | "const" | "var" | "import") {
            break;
        }
        match tok.text {
            "{" => {
                brace_depth += 1;
                cursor.tokens.next();
            }
            "}" => {
                brace_depth = brace_depth.saturating_sub(1);
                cursor.tokens.next();
                if brace_depth == 0 {
                    let _ = cursor.consume(";");
                    break;
                }
            }
            ";" if brace_depth == 0 => {
                cursor.tokens.next();
                break;
            }
            _ => {
                cursor.tokens.next();
            }
        }
    }
    cursor.peek().is_some()
}

pub(super) fn resolve_type_declarations_bag(
    raw: &[RawTypeDecl<'_>],
    env: &mut GoTypeEnv,
    bag: &mut DiagnosticBag,
) {
    let mut by_name: BTreeMap<&str, usize> = BTreeMap::new();
    for (idx, decl) in raw.iter().enumerate() {
        if let Some(&prev_idx) = by_name.get(decl.name.text) {
            let prev = &raw[prev_idx];
            let mut err = go1_error(
                decl.file,
                decl.name.span.clone(),
                "E-GO1-BIND",
                "bind",
                format!("duplicate type declaration {:?}", decl.name.text),
            );
            err.anchor = Some(format!("type:{}", decl.name.text));
            err.related.push(RelatedSpan::new(
                prev.file,
                prev.name.span.start,
                prev.name.span.end,
                "first declared here",
            ));
            bag.push_boxed(err);
            continue;
        }
        by_name.insert(decl.name.text, idx);
    }

    let mut state = vec![0_u8; raw.len()];
    for idx in 0..raw.len() {
        if state[idx] == 2 {
            continue;
        }
        if let Err(mut err) = resolve_one_type(idx, raw, &by_name, &mut state, env) {
            let name = raw[idx].name.text;
            if err.anchor.is_none() {
                err.anchor = Some(format!("type:{name}"));
            }
            let fp = err.compute_fingerprint().0;
            err.fingerprint = Some(fp.clone());
            bag.push_boxed(err);
            bag.poison_symbol(format!("type:{name}"), fp);
            state[idx] = 2;
            env.by_name.insert(name.to_owned(), GoType::Error);
        }
    }
}

pub(super) fn cached_v2_valid_for_env(cached: &CachedBodyV2, env: &GoTypeEnv) -> bool {
    cached.ir.as_ref().is_none_or(|ir| {
        let limit = env.table.len() as u32;
        let it_limit = env.itables.len();
        ir.params.iter().all(|t| t.0 < limit)
            && ir.results.iter().all(|t| t.0 < limit)
            && ir
                .blocks
                .iter()
                .flat_map(|b| &b.instructions)
                .all(|i| match i {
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
                    | InstructionV2::MarkReadonly { ptr_ty: t, .. }
                    | InstructionV2::LoadPtrAt { ptr_ty: t, .. }
                    | InstructionV2::StorePtrAt { ptr_ty: t, .. }
                    | InstructionV2::PtrAddAt { ptr_ty: t, .. }
                    | InstructionV2::PtrDiffAt { ptr_ty: t, .. }
                    | InstructionV2::SliceMakeAt { slice_ty: t, .. }
                    | InstructionV2::SliceSubAt { slice_ty: t, .. }
                    | InstructionV2::SliceLen(t)
                    | InstructionV2::SliceCap(t)
                    | InstructionV2::SliceGetAt { slice_ty: t, .. }
                    | InstructionV2::SliceSetAt { slice_ty: t, .. }
                    | InstructionV2::SliceAppendAt { slice_ty: t, .. }
                    | InstructionV2::SliceCopyAt { slice_ty: t, .. }
                    | InstructionV2::CallIndirectAt { func_ty: t, .. }
                    | InstructionV2::MapMake { map_ty: t }
                    | InstructionV2::MapGetAt { map_ty: t, .. }
                    | InstructionV2::MapSetAt { map_ty: t, .. }
                    | InstructionV2::MapDeleteAt { map_ty: t, .. }
                    | InstructionV2::MapLen(t)
                    | InstructionV2::CallInterfaceAt { iface_ty: t, .. }
                    | InstructionV2::InterfaceTypeId(t)
                    | InstructionV2::ChanMakeAt { chan_ty: t, .. }
                    | InstructionV2::ChanSendAt { chan_ty: t, .. }
                    | InstructionV2::ChanRecvAt { chan_ty: t, .. }
                    | InstructionV2::ChanCloseAt { chan_ty: t, .. }
                    | InstructionV2::ChanLen(t)
                    | InstructionV2::ChanCap(t)
                    | InstructionV2::SpawnGoroutineIndirect { func_ty: t, .. } => t.0 < limit,
                    InstructionV2::SelectAt { cases, .. } => cases.iter().all(|c| match *c {
                        SelectCaseOp::Send { chan_ty } | SelectCaseOp::Recv { chan_ty, .. } => {
                            chan_ty.0 < limit
                        }
                    }),
                    InstructionV2::MapEntriesAt {
                        map_ty,
                        keys_slice_ty,
                        vals_slice_ty,
                        ..
                    } => map_ty.0 < limit && keys_slice_ty.0 < limit && vals_slice_ty.0 < limit,
                    InstructionV2::MakeClosure {
                        func_ty,
                        env_ptr_ty,
                        ..
                    } => func_ty.0 < limit && env_ptr_ty.is_none_or(|e| e.0 < limit),
                    InstructionV2::MakeInterface {
                        iface_ty,
                        concrete_ty,
                        itable_idx,
                    } => {
                        iface_ty.0 < limit
                            && concrete_ty.0 < limit
                            && itable_idx.is_none_or(|idx| idx < it_limit)
                    }
                    InstructionV2::WidenInterface {
                        src_iface_ty,
                        dst_iface_ty,
                    } => src_iface_ty.0 < limit && dst_iface_ty.0 < limit,
                    InstructionV2::TypeAssertAt {
                        src_iface_ty,
                        target_ty,
                        ..
                    } => src_iface_ty.0 < limit && target_ty.0 < limit,
                    InstructionV2::FieldPtr {
                        ptr_ty, out_ptr_ty, ..
                    } => ptr_ty.0 < limit && out_ptr_ty.0 < limit,
                    InstructionV2::CastAt { from, to, .. } => from.0 < limit && to.0 < limit,
                    InstructionV2::BuiltinAt { aux_ty, .. } => aux_ty.is_none_or(|t| t.0 < limit),
                    _ => true,
                })
    })
}

pub(super) struct RawTypeDecl<'a> {
    pub(super) file: &'a str,
    pub(super) name: &'a Token<'a>,
    pub(super) is_alias: bool,
    pub(super) rhs_tokens: &'a [Token<'a>],
}

pub(super) fn parse_raw_type_decl<'a>(
    cursor: &mut Cursor<'a>,
    out: &mut Vec<RawTypeDecl<'a>>,
    templates: &mut GenericTemplates<'a>,
) -> Go1Result<()> {
    cursor.expect("type")?;
    if cursor.consume("(") {
        while !cursor.consume(")") {
            if cursor.consume(";") {
                continue;
            }
            parse_single_raw_type_spec(cursor, out, templates)?;
            let _ = cursor.consume(";");
        }
        let _ = cursor.consume(";");
        return Ok(());
    }
    parse_single_raw_type_spec(cursor, out, templates)
}

pub(super) fn parse_single_raw_type_spec<'a>(
    cursor: &mut Cursor<'a>,
    out: &mut Vec<RawTypeDecl<'a>>,
    templates: &mut GenericTemplates<'a>,
) -> Go1Result<()> {
    let name = cursor.expect_identifier()?;
    // Distinguish generic type params `type Box[T any]` from slice `type Edges []edge` or array `type Vec [3]int`
    let is_generic_params = {
        let slice = cursor.tokens.as_slice();
        matches!(
            slice,
            [lb, first, second, ..]
                if lb.text == "["
                    && is_identifier(first.text)
                    && second.text != "]"
        )
    };
    if is_generic_params {
        let type_params = parse_generic_type_params(cursor)?;
        let is_alias = cursor.consume("=");
        let rhs_tokens = capture_type_expr_tokens(cursor)?;
        let _ = cursor.consume(";");
        templates.types.insert(
            name.text.to_owned(),
            GenericTypeTemplate {
                file: cursor.file,
                span: name.span.clone(),
                type_params,
                is_alias,
                rhs_tokens,
            },
        );
        return Ok(());
    }
    let is_alias = cursor.consume("=");
    let rhs_tokens = capture_type_expr_tokens(cursor)?;
    let _ = cursor.consume(";");
    out.push(RawTypeDecl {
        file: cursor.file,
        name,
        is_alias,
        rhs_tokens,
    });
    Ok(())
}

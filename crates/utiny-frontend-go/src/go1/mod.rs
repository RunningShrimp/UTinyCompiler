mod body;
pub mod packages;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;
use std::path::Path;
use utiny_base::diagnostic::{
    Diagnostic, DiagnosticLimits, DiagnosticResult, RelatedSpan, SourceSpan,
};
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::numerics::{
    BigInt, DATA_MODEL_VERSION, ExactFloat, NUMERIC_SEMANTICS_VERSION, TYPE_RULES_VERSION,
};
use utiny_base::source::{CapturedFile, digest_bytes};
use utiny_frontend_spi::facts::{AnalysisFacts, EntityKind};
use utiny_frontend_spi::profiles::GO1_PROFILE;
use utiny_frontend_spi::{BodyCacheV2, CachedBodyV2, LexCache, TokenSpans};
use utiny_ir::v2::inst::{
    BlockIrV2, FunctionIrV2, ITableDef, InstructionV2, ProgramIrV2, SelectCaseOp, TerminatorV2,
};
use utiny_ir::v2::types::{
    ChanDir, IntWidth, InterfaceMethodSig, MAX_BY_VALUE_AGGREGATE_BYTES, NominalId, Qualifiers,
    StructFieldDef, TypeId, TypeKind, TypeTable,
};

// --- capture_raw_func_fn ---
fn capture_raw_func<'a>(
    cursor: &mut Cursor<'a>,
    file_bytes: &'a [u8],
) -> Go1Result<RawFuncTokens<'a>> {
    let start_slice = cursor.tokens.as_slice();
    cursor.expect("func")?;
    // Optional method receiver `(r T)` or `(r *T)`
    if cursor.consume("(") {
        let mut pdepth = 1_usize;
        while pdepth > 0 {
            match cursor
                .tokens
                .next()
                .ok_or_else(|| cursor.error("unterminated method receiver"))?
                .text
            {
                "(" => pdepth += 1,
                ")" => pdepth -= 1,
                _ => {}
            }
        }
    }
    // Scan until matching function body `{ ... }`, skipping `{ ... }` after `struct`/`interface`
    let mut saw_body = false;
    let mut brace_depth = 0_usize;
    let mut paren_depth = 0_usize;
    let mut prev_text = "";
    for tok in cursor.tokens.by_ref() {
        match tok.text {
            "(" => paren_depth += 1,
            ")" => paren_depth = paren_depth.saturating_sub(1),
            "{" if paren_depth == 0
                && !saw_body
                && !matches!(prev_text, "interface" | "struct") =>
            {
                saw_body = true;
                brace_depth += 1;
            }
            "{" => brace_depth += 1,
            "}" => {
                brace_depth = brace_depth.saturating_sub(1);
                if saw_body && brace_depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        prev_text = tok.text;
    }
    if !saw_body || brace_depth != 0 {
        return Err(cursor.error("unterminated function body"));
    }
    let consumed = start_slice.len() - cursor.tokens.len();
    let _ = cursor.consume(";");
    Ok(RawFuncTokens {
        file: cursor.file,
        file_bytes,
        all_tokens: &start_slice[..consumed],
    })
}

fn declaration_environment(
    package: &str,
    functions: &[&FunctionDecl<'_>],
    consts: &BTreeMap<String, ConstDef>,
    env: &GoTypeEnv,
) -> Vec<u8> {
    fn write_str(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    }
    let mut bytes = b"utiny.go1.declarations.v2".to_vec();
    write_str(&mut bytes, DATA_MODEL_VERSION);
    write_str(&mut bytes, NUMERIC_SEMANTICS_VERSION);
    write_str(&mut bytes, TYPE_RULES_VERSION);
    write_str(&mut bytes, &env.table.digest());
    write_str(&mut bytes, &env.table.aggregate_layout_digest());
    write_str(&mut bytes, package);
    for s in &env.structs {
        write_str(&mut bytes, &s.name);
        write_str(&mut bytes, &s.def_digest);
    }
    for n in &env.named {
        write_str(&mut bytes, &n.name);
        write_str(&mut bytes, &n.def_digest);
    }
    for iface in &env.interfaces {
        write_str(&mut bytes, iface.name.as_deref().unwrap_or(""));
        write_str(&mut bytes, &iface.def_digest);
    }
    for ((tn, mn), m) in &env.methods {
        write_str(&mut bytes, tn);
        write_str(&mut bytes, mn);
        write_str(&mut bytes, &m.canonical_name);
    }
    for (name, ty) in &env.by_name {
        write_str(&mut bytes, name);
        write_str(&mut bytes, &env.display_name(ty));
    }
    for (name, cdef) in consts {
        write_str(&mut bytes, name);
        write_str(&mut bytes, &format!("{:?}:{:?}", cdef.ty, cdef.value));
    }
    for func in functions {
        write_str(&mut bytes, func.file);
        write_str(&mut bytes, &func.canonical_name);
        bytes.extend_from_slice(&(func.params.len() as u64).to_le_bytes());
        for p in &func.params {
            write_str(&mut bytes, &env.display_name(&p.ty));
        }
        bytes.extend_from_slice(&(func.results.len() as u64).to_le_bytes());
        for r in &func.results {
            write_str(&mut bytes, &env.display_name(r));
        }
    }
    bytes
}

struct ParsedFile<'a> {
    file: &'a str,
    bytes: &'a [u8],
    len: usize,
    tokens: Vec<Token<'a>>,
}

fn check_package(
    name: &Token<'_>,
    file: &str,
    previous: &Token<'_>,
    original_file: &str,
) -> Go1Result<()> {
    let same_dir = Path::new(file).parent() == Path::new(original_file).parent();
    if name.text == previous.text && same_dir {
        return Ok(());
    }
    let msg = if same_dir {
        format!(
            "expected package {:?}, found {:?}",
            previous.text, name.text
        )
    } else {
        "all Go1 source files must be in the same directory".to_owned()
    };
    let mut err = go1_error(file, name.span.clone(), "E-GO1-PACKAGE", "bind", msg);
    err.related.push(RelatedSpan::new(
        original_file,
        previous.span.start,
        previous.span.end,
        "package established here",
    ));
    Err(err)
}

fn require_main(
    package: Option<(&Token<'_>, &str)>,
    main_fn: Option<&FunctionDecl<'_>>,
) -> Go1Result<()> {
    let Some((name, file)) = package else {
        return Err(Diagnostic::project_config(
            "E-GO1-ENTRY",
            "Go1 build has no source package",
            "list a package main containing func main()",
        ));
    };
    let (file, span, msg) = match main_fn {
        _ if name.text != "main" => (file, &name.span, "executable package must be named main"),
        None => (file, &name.span, "package main must declare func main()"),
        Some(f) if f.params.is_empty() && f.results.is_empty() => return Ok(()),
        Some(f) => (
            f.file,
            &f.name.span,
            "main must have no parameters or results",
        ),
    };
    Err(go1_error(file, span.clone(), "E-GO1-ENTRY", "bind", msg))
}

struct RawConstDecl<'a> {
    file: &'a str,
    name: &'a Token<'a>,
    ty_tokens: Option<&'a [Token<'a>]>,
    expr_tokens: &'a [Token<'a>],
    iota: i64,
}

struct RawVarDecl<'a> {
    file: &'a str,
    name: &'a Token<'a>,
    ty_tokens: Option<&'a [Token<'a>]>,
    init_tokens: Option<&'a [Token<'a>]>,
}

fn expect_var_name<'a>(cursor: &mut Cursor<'a>) -> Go1Result<&'a Token<'a>> {
    if cursor.peek().is_some_and(|t| t.text == "_") {
        Ok(cursor.tokens.next().expect("peeked"))
    } else {
        cursor.expect_identifier()
    }
}

fn parse_var_decl<'a>(cursor: &mut Cursor<'a>, out: &mut Vec<RawVarDecl<'a>>) -> Go1Result<()> {
    cursor.expect("var")?;
    if cursor.consume("(") {
        while !cursor.consume(")") {
            if cursor.consume(";") {
                continue;
            }
            let name = expect_var_name(cursor)?;
            let ty_tokens = capture_optional_const_type(cursor);
            let init_tokens = if cursor.consume("=") {
                Some(consume_until_semicolon_or_rparen(cursor))
            } else {
                None
            };
            let _ = cursor.consume(";");
            out.push(RawVarDecl {
                file: cursor.file,
                name,
                ty_tokens,
                init_tokens,
            });
        }
        let _ = cursor.consume(";");
    } else {
        let name = expect_var_name(cursor)?;
        let ty_tokens = capture_optional_const_type(cursor);
        let init_tokens = if cursor.consume("=") {
            Some(consume_until_semicolon_or_rparen(cursor))
        } else {
            None
        };
        let _ = cursor.consume(";");
        out.push(RawVarDecl {
            file: cursor.file,
            name,
            ty_tokens,
            init_tokens,
        });
    }
    Ok(())
}

// --- capture_type_until_fn ---
fn capture_type_until<'a>(cursor: &mut Cursor<'a>, stops: &[&str]) -> &'a [Token<'a>] {
    let start = cursor.tokens.as_slice();
    let mut depth = 0_usize;
    let mut consumed = 0_usize;
    while let Some(tok) = cursor.peek() {
        if depth == 0 && stops.contains(&tok.text) {
            break;
        }
        match tok.text {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth = depth.saturating_sub(1),
            _ => {}
        }
        cursor.tokens.next();
        consumed += 1;
    }
    &start[..consumed]
}

#[allow(dead_code)]
pub(crate) fn instantiate_generic_type_struct(
    name: &str,
    tpl: &GenericTypeTemplate<'_>,
    env: &mut GoTypeEnv,
) -> Go1Result<GoType> {
    instantiate_generic_type_struct_with_templates(name, tpl, env, None)
}

pub(crate) fn instantiate_generic_type_struct_with_templates(
    name: &str,
    tpl: &GenericTypeTemplate<'_>,
    env: &mut GoTypeEnv,
    templates: Option<&GenericTemplates<'_>>,
) -> Go1Result<GoType> {
    let empty_raw: [RawTypeDecl<'_>; 0] = [];
    let empty_by = BTreeMap::new();
    let mut empty_state = Vec::new();
    let end = tpl.rhs_tokens.last().map_or(tpl.span.end, |t| t.span.end);
    let mut cursor = Cursor::new(tpl.rhs_tokens, tpl.file, end);
    if !tpl.is_alias && cursor.peek().is_some_and(|t| t.text == "struct") {
        parse_named_struct_type_with_templates(
            &mut cursor,
            name,
            tpl.file,
            tpl.span.clone(),
            &empty_raw,
            &empty_by,
            &mut empty_state,
            env,
            templates,
        )
    } else if !tpl.is_alias && cursor.peek().is_some_and(|t| t.text == "interface") {
        parse_interface_type(
            &mut cursor,
            Some(name),
            tpl.file,
            &empty_raw,
            &empty_by,
            &mut empty_state,
            env,
        )
    } else {
        let underlying = parse_type_with_resolver_and_templates(
            &mut cursor,
            &empty_raw,
            &empty_by,
            &mut empty_state,
            env,
            templates,
        )?;
        if tpl.is_alias {
            Ok(underlying)
        } else {
            let under_ir = env.intern_ir(&underlying);
            let def_digest = digest_bytes(format!("go1.named:{name}:{}", under_ir.0).as_bytes());
            let ir_id = env.table.intern(TypeKind::Named {
                nominal_id: NominalId {
                    profile: GO1_PROFILE.to_owned(),
                    file: tpl.file.to_owned(),
                    name: name.to_owned(),
                    def_digest: def_digest.clone(),
                },
                underlying: under_ir,
            });
            let nid = env.named.len();
            env.named.push(GoNamedDef {
                name: name.to_owned(),
                file: tpl.file.to_owned(),
                span: tpl.span.clone(),
                underlying,
                ir_id,
                def_digest,
            });
            Ok(GoType::Named(nid))
        }
    }
}

fn capture_type_expr_tokens<'a>(cursor: &mut Cursor<'a>) -> Go1Result<&'a [Token<'a>]> {
    let start_slice = cursor.tokens.as_slice();
    let mut depth = 0_usize;
    let mut consumed = 0_usize;
    while let Some(tok) = cursor.peek() {
        if depth == 0 && tok.text == ";" {
            break;
        }
        match tok.text {
            "{" | "[" | "(" => depth += 1,
            "}" | "]" | ")" => {
                depth = depth.saturating_sub(1);
                cursor.tokens.next();
                consumed += 1;
                if depth == 0 && tok.text == "}" {
                    break;
                }
                continue;
            }
            _ => {}
        }
        cursor.tokens.next();
        consumed += 1;
    }
    if consumed == 0 {
        return Err(cursor.error("expected type expression"));
    }
    Ok(&start_slice[..consumed])
}

fn resolve_one_type(
    idx: usize,
    raw: &[RawTypeDecl<'_>],
    by_name: &BTreeMap<&str, usize>,
    state: &mut [u8],
    env: &mut GoTypeEnv,
) -> Go1Result<GoType> {
    let decl = &raw[idx];
    if state[idx] == 2 {
        return Ok(env.by_name[decl.name.text].clone());
    }
    if state[idx] == 1 {
        return Err(go1_error(
            decl.file,
            decl.name.span.clone(),
            "E-TYPE-STRUCT-FIELD",
            "type_check",
            format!("invalid recursive type {:?}", decl.name.text),
        ));
    }
    state[idx] = 1;
    let end = decl
        .rhs_tokens
        .last()
        .map_or(decl.name.span.end, |t| t.span.end);
    let mut cursor = Cursor::new(decl.rhs_tokens, decl.file, end);
    let resolved = if !decl.is_alias && cursor.peek().is_some_and(|t| t.text == "struct") {
        parse_named_struct_type(
            &mut cursor,
            decl.name.text,
            decl.file,
            decl.name.span.clone(),
            raw,
            by_name,
            state,
            env,
        )?
    } else if !decl.is_alias && cursor.peek().is_some_and(|t| t.text == "interface") {
        parse_interface_type(
            &mut cursor,
            Some(decl.name.text),
            decl.file,
            raw,
            by_name,
            state,
            env,
        )?
    } else {
        let underlying = parse_type_with_resolver(&mut cursor, raw, by_name, state, env)?;
        if decl.is_alias {
            underlying
        } else {
            let under_ir = env.intern_ir(&underlying);
            let def_digest =
                digest_bytes(format!("go1.named:{}:{}", decl.name.text, under_ir.0).as_bytes());
            let ir_id = env.table.intern(TypeKind::Named {
                nominal_id: NominalId {
                    profile: GO1_PROFILE.to_owned(),
                    file: decl.file.to_owned(),
                    name: decl.name.text.to_owned(),
                    def_digest: def_digest.clone(),
                },
                underlying: under_ir,
            });
            let nid = env.named.len();
            env.named.push(GoNamedDef {
                name: decl.name.text.to_owned(),
                file: decl.file.to_owned(),
                span: decl.name.span.clone(),
                underlying,
                ir_id,
                def_digest,
            });
            GoType::Named(nid)
        }
    };
    state[idx] = 2;
    env.by_name
        .insert(decl.name.text.to_owned(), resolved.clone());
    Ok(resolved)
}

fn strip_pkg_mangle_prefix(name: &str) -> &str {
    // nested let-chains (stable in 1.88) are avoided so the rust:1.85 container
    // gate can compile this file; logic is identical to a chained form.
    if let Some(rest) = name.strip_prefix("__utpkg") {
        if let Some(pos) = rest.find('_') {
            if pos > 0 && rest[..pos].bytes().all(|b| b.is_ascii_digit()) {
                return &rest[pos + 1..];
            }
        }
    }
    name
}

#[allow(clippy::too_many_arguments)]
fn parse_named_struct_type(
    cursor: &mut Cursor<'_>,
    name: &str,
    file: &str,
    span: Range<usize>,
    raw: &[RawTypeDecl<'_>],
    by_name: &BTreeMap<&str, usize>,
    state: &mut [u8],
    env: &mut GoTypeEnv,
) -> Go1Result<GoType> {
    parse_named_struct_type_with_templates(cursor, name, file, span, raw, by_name, state, env, None)
}

// --- compile_merged_workspace_with_cache_fn ---
pub fn compile_merged_workspace_with_cache(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
    facts: Option<&mut AnalysisFacts>,
    cache: Option<&mut dyn LexCache>,
    body_cache: Option<&mut dyn BodyCacheV2>,
) -> Go1Result<Option<ProgramIrV2>> {
    let (prog, bag) = compile_with_cache_bag_inner(
        files,
        target,
        snapshot_id,
        require_entry,
        facts,
        cache,
        body_cache,
        true,
        GoStandardMode::Go1_22,
        DiagnosticLimits::default(),
        false,
    );
    if let Some(err) = bag.items().iter().find(|d| d.is_error()).cloned() {
        return Err(Box::new(err));
    }
    Ok(prog)
}

#[allow(clippy::too_many_arguments)]
pub fn compile_with_cache_bag(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
    facts: Option<&mut AnalysisFacts>,
    cache: Option<&mut dyn LexCache>,
    body_cache: Option<&mut dyn BodyCacheV2>,
    limits: DiagnosticLimits,
) -> (Option<ProgramIrV2>, DiagnosticBag) {
    compile_with_cache_bag_inner(
        files,
        target,
        snapshot_id,
        require_entry,
        facts,
        cache,
        body_cache,
        false,
        GoStandardMode::Go1_22,
        limits,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn compile_merged_workspace_bag(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
    facts: Option<&mut AnalysisFacts>,
    cache: Option<&mut dyn LexCache>,
    body_cache: Option<&mut dyn BodyCacheV2>,
    limits: DiagnosticLimits,
) -> (Option<ProgramIrV2>, DiagnosticBag) {
    compile_merged_workspace_with_mode_bag(
        files,
        target,
        snapshot_id,
        require_entry,
        facts,
        cache,
        body_cache,
        GoStandardMode::Go1_22,
        limits,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn compile_merged_workspace_with_mode_bag(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
    facts: Option<&mut AnalysisFacts>,
    cache: Option<&mut dyn LexCache>,
    body_cache: Option<&mut dyn BodyCacheV2>,
    mode: GoStandardMode,
    limits: DiagnosticLimits,
) -> (Option<ProgramIrV2>, DiagnosticBag) {
    compile_with_cache_bag_inner(
        files,
        target,
        snapshot_id,
        require_entry,
        facts,
        cache,
        body_cache,
        true,
        mode,
        limits,
        false,
    )
}

/// P3.2d: compiles one self-contained package as a program without the
/// workspace-entry requirement, so library packages (not named `main`)
/// produce a ProgramIrV2 like entry packages do.
#[allow(clippy::too_many_arguments)]
pub fn compile_unit_package_bag(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    facts: Option<&mut AnalysisFacts>,
    cache: Option<&mut dyn LexCache>,
    body_cache: Option<&mut dyn BodyCacheV2>,
    mode: GoStandardMode,
    limits: DiagnosticLimits,
) -> (Option<ProgramIrV2>, DiagnosticBag) {
    compile_with_cache_bag_inner(
        files,
        target,
        snapshot_id,
        false,
        facts,
        cache,
        body_cache,
        true,
        mode,
        limits,
        true,
    )
}

// --- compile_with_cache_bag_inner_fn ---
#[allow(clippy::too_many_arguments)]
fn compile_with_cache_bag_inner(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
    mut facts: Option<&mut AnalysisFacts>,
    mut cache: Option<&mut dyn LexCache>,
    mut body_cache: Option<&mut dyn BodyCacheV2>,
    allow_multi_dir: bool,
    mode: GoStandardMode,
    limits: DiagnosticLimits,
    produce_program: bool,
) -> (Option<ProgramIrV2>, DiagnosticBag) {
    let mut bag = DiagnosticBag::new(limits);
    let mut recovery_steps = bag.limits().max_recovery_steps;
    let mut env = GoTypeEnv::new_with_mode(mode);
    let mut sorted_files: Vec<_> = files.iter().collect();
    sorted_files.sort_unstable_by(|a, b| a.logical_path.cmp(&b.logical_path));

    let inputs = tokenize_inputs(&sorted_files, cache.take(), &mut bag, &mut recovery_steps);

    let mut decls = scan_inputs(&inputs, allow_multi_dir, &mut bag, &mut recovery_steps);
    let package = decls.package;

    // Resolve all package-level type declarations with recovery
    resolve_type_declarations_bag(&decls.raw_types, &mut env, &mut bag);

    // Evaluate package-level constants with recovery
    let pkg_consts = eval_package_consts(&decls.raw_consts, &mut env, &mut facts, &mut bag);

    // Parse function and method signatures with recovery
    let mut definitions = parse_function_declarations(
        &decls.raw_funcs,
        &mut env,
        &mut decls.templates,
        &mut facts,
        &mut bag,
    );

    // Package-level vars with recovery
    synthesize_pkg_var_getters(
        &decls.raw_vars,
        &mut definitions,
        &pkg_consts,
        &decls.templates,
        &mut env,
        &mut bag,
    );

    let mut functions: Vec<_> = definitions.values().collect();
    if let Some(idx) = functions.iter().position(|f| f.canonical_name == "main") {
        functions[..=idx].rotate_right(1);
    }
    let indices: BTreeMap<String, usize> = functions
        .iter()
        .enumerate()
        .map(|(i, f)| (f.canonical_name.clone(), i))
        .collect();
    env.base_fn_count = functions.len();

    for (idx, func) in functions.iter().enumerate() {
        if let Some(recv) = &func.receiver {
            let key = (recv.base_type_name.clone(), func.name.text.to_owned());
            if env.methods.contains_key(&key) {
                bag.push_boxed(go1_error(
                    func.file,
                    func.name.span.clone(),
                    "E-GO1-BIND",
                    "bind",
                    format!(
                        "duplicate method {:?} on type {}",
                        func.name.text, recv.base_type_name
                    ),
                ));
                continue;
            }
            let explicit_params: Vec<GoType> =
                func.params.iter().skip(1).map(|p| p.ty.clone()).collect();
            env.methods.insert(
                key,
                MethodSigInfo {
                    canonical_name: func.canonical_name.clone(),
                    is_ptr_recv: recv.is_pointer,
                    recv_ty: recv.ty.clone(),
                    params: explicit_params,
                    results: func.results.clone(),
                    fn_index: idx,
                    variadic: func.variadic,
                },
            );
        }
    }
    env.precompute_all_itables();

    if !bag.has_errors() {
        if let Some(cache) = body_cache.as_deref_mut() {
            let pkg = package.map_or("", |(n, _)| n.text);
            cache.prepare(&declaration_environment(pkg, &functions, &pkg_consts, &env));
        }
    }

    let mut lowered = lower_bodies(
        &functions,
        &definitions,
        &indices,
        &pkg_consts,
        &decls.templates,
        &mut env,
        require_entry,
        produce_program,
        &mut facts,
        &mut body_cache,
        &mut bag,
        &mut recovery_steps,
    );

    if bag.has_errors() {
        return (None, bag);
    }
    if require_entry || produce_program {
        lowered.extend(env.extra_functions);
    }
    if !require_entry && !produce_program {
        return (None, bag);
    }
    if require_entry {
        if let Err(err) = require_main(package, definitions.get("main")) {
            bag.push_boxed(err);
            return (None, bag);
        }
    }
    let type_table_digest = env.table.digest();
    let aggregate_layout_digest = env.table.aggregate_layout_digest();
    (
        Some(ProgramIrV2 {
            target: target.to_owned(),
            snapshot_id: snapshot_id.to_owned(),
            data_model_version: DATA_MODEL_VERSION.to_owned(),
            type_rules_version: TYPE_RULES_VERSION.to_owned(),
            numeric_semantics_version: NUMERIC_SEMANTICS_VERSION.to_owned(),
            type_table_digest,
            aggregate_layout_digest,
            type_table: env.table,
            functions: lowered,
            itables: env.itables,
            extern_imports: Vec::new(),
            exports: Default::default(),
        }),
        bag,
    )
}

// --- bodies ---
#[allow(clippy::too_many_arguments)]
fn lower_bodies<'a>(
    functions: &[&'a FunctionDecl<'a>],
    definitions: &BTreeMap<String, FunctionDecl<'a>>,
    indices: &BTreeMap<String, usize>,
    pkg_consts: &BTreeMap<String, ConstDef>,
    templates: &GenericTemplates<'a>,
    env: &mut GoTypeEnv,
    require_entry: bool,
    produce_program: bool,
    facts: &mut Option<&mut AnalysisFacts>,
    body_cache: &mut Option<&mut dyn BodyCacheV2>,
    bag: &mut DiagnosticBag,
    recovery_steps: &mut usize,
) -> Vec<FunctionIrV2> {
    let mut lowered = Vec::new();
    for func in functions {
        // P3.2d: unit compilation (library packages) also emits bodies, so the
        // emit gate is "producing a program at all", not "is the entry package".
        let emit_this = (require_entry || produce_program) && !bag.has_errors();
        if !bag.has_errors() {
            let has_closure_or_generics = func
                .body
                .iter()
                .any(|t| matches!(t.text, "func" | "defer" | "range"))
                || !templates.funcs.is_empty()
                || !templates.types.is_empty()
                || !templates.generic_methods.is_empty();
            if !has_closure_or_generics {
                if let Some(cache) = body_cache.as_deref_mut() {
                    let collect_facts = facts.is_some();
                    if let Some(cached) =
                        cache.load_body(func.file, &func.canonical_name, emit_this, collect_facts)
                    {
                        if cached_v2_valid_for_env(&cached, env) {
                            if let Some(facts_ref) = facts.as_deref_mut() {
                                facts_ref.entities.extend(cached.facts.entities);
                                facts_ref.references.extend(cached.facts.references);
                            }
                            for w in cached.warnings {
                                bag.push(w);
                            }
                            if let Some(ir) = cached.ir {
                                lowered.push(ir);
                            }
                            continue;
                        }
                    }
                }
            }
        }
        let pre_diag_len = bag.len();
        let pre_err_count = bag.error_count();
        let pre_table_len = env.table.len();
        let pre_itables_len = env.itables.len();
        let pre_extra_fns = env.extra_functions.len();
        let pre_inst_types = env.instantiated_types.len();
        let pre_inst_funcs = env.instantiated_funcs.len();
        let collect_facts = facts.is_some();
        let mut local_facts = AnalysisFacts::default();
        let ir = body::lower_function_bag(
            func,
            definitions,
            indices,
            pkg_consts,
            templates,
            env,
            emit_this,
            collect_facts.then_some(&mut local_facts),
            bag,
            recovery_steps,
        );
        if bag.error_count() == pre_err_count && !bag.has_errors() {
            let body_warnings: Vec<Diagnostic> = bag.items()[pre_diag_len..]
                .iter()
                .filter(|d| d.is_warning())
                .cloned()
                .collect();
            let has_closure_or_generics = func.body.iter().any(|t| t.text == "func")
                || !templates.funcs.is_empty()
                || !templates.types.is_empty();
            let pure_body = !has_closure_or_generics
                && env.table.len() == pre_table_len
                && env.itables.len() == pre_itables_len
                && env.extra_functions.len() == pre_extra_fns
                && env.instantiated_types.len() == pre_inst_types
                && env.instantiated_funcs.len() == pre_inst_funcs;
            if pure_body {
                if let Some(cache) = body_cache.as_deref_mut() {
                    cache.store_body(
                        func.file,
                        &func.canonical_name,
                        emit_this,
                        collect_facts,
                        CachedBodyV2 {
                            ir: ir.clone(),
                            facts: local_facts.clone(),
                            warnings: body_warnings,
                        },
                    );
                }
            }
            if let Some(ir_fn) = ir {
                lowered.push(ir_fn);
            }
        }
        if let Some(facts_ref) = facts.as_deref_mut() {
            facts_ref.entities.extend(local_facts.entities);
            facts_ref.references.extend(local_facts.references);
        }
    }
    lowered
}

// --- declarations ---
fn eval_package_consts(
    raw_consts: &[RawConstDecl<'_>],
    env: &mut GoTypeEnv,
    facts: &mut Option<&mut AnalysisFacts>,
    bag: &mut DiagnosticBag,
) -> BTreeMap<String, ConstDef> {
    let mut pkg_consts: BTreeMap<String, ConstDef> = BTreeMap::new();
    for raw in raw_consts {
        if let Some(prev) = pkg_consts.get(raw.name.text) {
            let mut err = go1_error(
                raw.file,
                raw.name.span.clone(),
                "E-GO1-BIND",
                "bind",
                format!("duplicate constant {:?}", raw.name.text),
            );
            err.anchor = Some(format!("const:{}", raw.name.text));
            err.related.push(RelatedSpan::new(
                prev.file.clone(),
                prev.span.start,
                prev.span.end,
                "first declared here",
            ));
            bag.push_boxed(err);
            continue;
        }
        let annotated_ty = if let Some(ty_toks) = raw.ty_tokens {
            let end = ty_toks.last().map_or(raw.name.span.end, |t| t.span.end);
            let mut c = Cursor::new(ty_toks, raw.file, end);
            match c.expect_type(env) {
                Ok(t) => Some(t),
                Err(err) => {
                    bag.push_boxed(err);
                    continue;
                }
            }
        } else {
            None
        };
        match body::eval_const_tokens(
            raw.file,
            raw.expr_tokens,
            annotated_ty,
            raw.iota,
            &pkg_consts,
            env,
            raw.name.span.clone(),
        ) {
            Ok(evaluated) => {
                if let Some(facts) = facts.as_deref_mut() {
                    let ty_name = env.display_name(
                        evaluated
                            .ty
                            .as_ref()
                            .unwrap_or(&evaluated.value.default_go_type()),
                    );
                    facts.declare(
                        raw.name.text,
                        raw.file,
                        &raw.name.span,
                        EntityKind::ConstantV2(ty_name),
                    );
                }
                pkg_consts.insert(raw.name.text.to_owned(), evaluated);
            }
            Err(mut err) => {
                if err.anchor.is_none() {
                    err.anchor = Some(format!("const:{}", raw.name.text));
                }
                bag.push_boxed(err);
            }
        }
    }
    pkg_consts
}

fn parse_function_declarations<'a>(
    raw_funcs: &'a [RawFuncTokens<'a>],
    env: &mut GoTypeEnv,
    templates: &mut GenericTemplates<'a>,
    facts: &mut Option<&mut AnalysisFacts>,
    bag: &mut DiagnosticBag,
) -> BTreeMap<String, FunctionDecl<'a>> {
    let mut definitions: BTreeMap<String, FunctionDecl<'a>> = BTreeMap::new();
    for raw in raw_funcs {
        let end = raw.all_tokens.last().map_or(0, |t| t.span.end);
        let mut cursor = Cursor::new(raw.all_tokens, raw.file, end);
        match try_parse_generic_func_or_method(&mut cursor, templates) {
            Ok(true) => continue,
            Ok(false) => {}
            Err(err) => {
                bag.push_boxed(err);
                continue;
            }
        }
        let mut cursor = Cursor::new(raw.all_tokens, raw.file, end);
        match FunctionDecl::parse(&mut cursor, env, templates) {
            Ok(func) => {
                if let Some(prev) = definitions.get(&func.canonical_name) {
                    let mut err = func.duplicate(prev);
                    err.anchor = Some(format!("fn:{}", func.canonical_name));
                    bag.push_boxed(err);
                    continue;
                }
                if let Some(facts) = facts.as_deref_mut() {
                    let start = func.body[0].span.start;
                    let end = func.body.last().expect("body").span.end;
                    facts.declare(
                        &func.canonical_name,
                        raw.file,
                        &func.name.span,
                        EntityKind::FunctionV2 {
                            params: func
                                .params
                                .iter()
                                .map(|p| env.display_name(&p.ty))
                                .collect(),
                            results: func.results.iter().map(|t| env.display_name(t)).collect(),
                            definition_digest: Some(digest_bytes(&raw.file_bytes[start..end])),
                        },
                    );
                }
                definitions.insert(func.canonical_name.clone(), func);
            }
            Err(err) => {
                bag.push_boxed(err);
            }
        }
    }
    definitions
}

fn synthesize_pkg_var_getters<'a>(
    raw_vars: &[RawVarDecl<'a>],
    definitions: &mut BTreeMap<String, FunctionDecl<'a>>,
    pkg_consts: &BTreeMap<String, ConstDef>,
    templates: &GenericTemplates<'a>,
    env: &mut GoTypeEnv,
    bag: &mut DiagnosticBag,
) {
    for rv in raw_vars {
        if rv.name.text == "_" {
            continue;
        }
        let var_ty = if let Some(ty_toks) = rv.ty_tokens {
            let end = ty_toks.last().map_or(rv.name.span.end, |t| t.span.end);
            let mut c = Cursor::new(ty_toks, rv.file, end);
            match c.expect_type(env) {
                Ok(t) => t,
                Err(err) => {
                    bag.push_boxed(err);
                    GoType::Error
                }
            }
        } else if let Some(init_toks) = rv.init_tokens {
            match body::infer_pkg_var_type(
                rv.file,
                init_toks,
                definitions,
                pkg_consts,
                templates,
                env,
                rv.name.span.clone(),
            ) {
                Ok(t) => t,
                Err(err) => {
                    bag.push_boxed(err);
                    GoType::Error
                }
            }
        } else {
            bag.push_boxed(go1_error(
                rv.file,
                rv.name.span.clone(),
                "E-GO1-SYNTAX",
                "parse",
                "package-level var requires a type or initializer",
            ));
            GoType::Error
        };
        let getter_name = format!("__utiny_pkgvar_{}", rv.name.text);
        let init_slice = rv.init_tokens.unwrap_or(&[]);
        definitions.insert(
            getter_name.clone(),
            FunctionDecl {
                file: rv.file,
                canonical_name: getter_name,
                name: rv.name,
                receiver: None,
                params: Vec::new(),
                results: vec![var_ty],
                result_names: vec![None],
                body: init_slice,
                synth_init: Some(init_slice),
                variadic: false,
            },
        );
    }
}

// --- tokenize ---
fn tokenize_inputs<'a>(
    sorted_files: &[&'a CapturedFile],
    cache: Option<&mut dyn LexCache>,
    bag: &mut DiagnosticBag,
    recovery_steps: &mut usize,
) -> Vec<ParsedFile<'a>> {
    let mut cache = cache;
    let mut inputs: Vec<ParsedFile<'a>> = Vec::with_capacity(sorted_files.len());
    for f in sorted_files {
        let f = *f;
        let Ok(source) = std::str::from_utf8(&f.bytes) else {
            bag.push_boxed(Diagnostic::project_config(
                "E-INPUT-UTF8",
                format!("source file is not valid UTF-8: {}", f.logical_path),
                "save the listed source file as UTF-8 and retry",
            ));
            continue;
        };
        let tokens = if let Some(c) = cache.as_mut() {
            if let Some(spans) = c.load(f) {
                restore_tokens(source, spans)
            } else {
                let had_err_before = bag.has_errors();
                let toks = tokenize_bag(source, &f.logical_path, bag, recovery_steps);
                if bag.has_errors() == had_err_before {
                    c.store(f, toks.iter().map(|t| (t.span.start, t.span.end)).collect());
                }
                toks
            }
        } else {
            tokenize_bag(source, &f.logical_path, bag, recovery_steps)
        };
        inputs.push(ParsedFile {
            file: &f.logical_path,
            bytes: &f.bytes,
            len: source.len(),
            tokens,
        });
    }
    inputs
}

// --- top_level ---
struct TopLevelDecls<'a> {
    package: Option<(&'a Token<'a>, &'a str)>,
    raw_types: Vec<RawTypeDecl<'a>>,
    raw_consts: Vec<RawConstDecl<'a>>,
    raw_vars: Vec<RawVarDecl<'a>>,
    raw_funcs: Vec<RawFuncTokens<'a>>,
    templates: GenericTemplates<'a>,
}

fn scan_inputs<'a>(
    inputs: &'a [ParsedFile<'a>],
    allow_multi_dir: bool,
    bag: &mut DiagnosticBag,
    recovery_steps: &mut usize,
) -> TopLevelDecls<'a> {
    let mut package: Option<(&'a Token<'a>, &'a str)> = None;
    let mut raw_types: Vec<RawTypeDecl<'a>> = Vec::new();
    let mut raw_consts: Vec<RawConstDecl<'a>> = Vec::new();
    let mut raw_vars: Vec<RawVarDecl<'a>> = Vec::new();
    let mut raw_funcs: Vec<RawFuncTokens<'a>> = Vec::new();
    let mut templates = GenericTemplates::default();

    for input in inputs {
        let mut cursor = Cursor::new(&input.tokens, input.file, input.len);
        while cursor.peek().is_some_and(|t| t.text == ";") {
            cursor.tokens.next();
        }
        if cursor.peek().is_none() {
            continue;
        }
        if let Err(err) = cursor.expect("package") {
            bag.push_boxed(err);
            let cur_len = cursor.tokens.len();
            if !sync_go_top_level(&mut cursor, cur_len, recovery_steps) {
                continue;
            }
        } else {
            match cursor.expect_identifier() {
                Ok(pkg_name) => {
                    if let Err(err) = cursor.expect(";") {
                        bag.push_boxed(err);
                    }
                    if let Some((prev, orig_file)) = package {
                        if !allow_multi_dir {
                            if let Err(err) = check_package(pkg_name, input.file, prev, orig_file) {
                                bag.push_boxed(err);
                            }
                        }
                    } else {
                        package = Some((pkg_name, input.file));
                    }
                }
                Err(err) => {
                    bag.push_boxed(err);
                    let cur_len = cursor.tokens.len();
                    if !sync_go_top_level(&mut cursor, cur_len, recovery_steps) {
                        continue;
                    }
                }
            }
        }

        while let Some(tok) = cursor.peek() {
            if tok.text == ";" {
                cursor.tokens.next();
                continue;
            }
            let prev_len = cursor.tokens.len();
            let res: Go1Result<()> = match tok.text {
                "type" => parse_raw_type_decl(&mut cursor, &mut raw_types, &mut templates),
                "const" => parse_const_decl(&mut cursor, &mut raw_consts),
                "func" => capture_raw_func(&mut cursor, input.bytes).map(|rf| raw_funcs.push(rf)),
                "import" => {
                    let sp = tok.span.clone();
                    Err(utiny_frontend_spi::unsupported_feature(
                        input.file,
                        sp,
                        "go1.imports",
                        "package imports are outside explicit-manifest go1/0.2",
                        "list same-package source files explicitly in project.json",
                    ))
                }
                "var" if allow_multi_dir => parse_var_decl(&mut cursor, &mut raw_vars),
                "var" => {
                    let sp = tok.span.clone();
                    Err(utiny_frontend_spi::unsupported_feature(
                        input.file,
                        sp,
                        "go1.package_var",
                        "package-level var declarations require go1/0.3",
                        "declare variables inside functions in go1/0.2 or upgrade to go1/0.3",
                    ))
                }
                _ => Err(cursor.error(format!("unexpected top-level token {:?}", tok.text))),
            };
            if let Err(err) = res {
                bag.push_boxed(err);
                if !sync_go_top_level(&mut cursor, prev_len, recovery_steps) {
                    break;
                }
            } else if cursor.tokens.len() >= prev_len {
                // Safety net: ensure strict monotonic consumption
                if cursor.tokens.next().is_none() {
                    break;
                }
            }
        }
    }

    TopLevelDecls {
        package,
        raw_types,
        raw_consts,
        raw_vars,
        raw_funcs,
        templates,
    }
}

// --- consume_type_with_templates ---
impl<'a> Cursor<'a> {
    pub(crate) fn consume_type_with_templates(
        &mut self,
        env: &mut GoTypeEnv,
        templates: &GenericTemplates<'a>,
    ) -> Go1Result<Option<GoType>> {
        let Some(tok) = self.peek() else {
            return Ok(None);
        };
        if is_identifier(tok.text)
            && templates.types.contains_key(tok.text)
            && self.tokens.as_slice().get(1).is_some_and(|t| t.text == "[")
        {
            let empty_raw: [RawTypeDecl<'_>; 0] = [];
            let empty_by = BTreeMap::new();
            let mut empty_state = Vec::new();
            let ty = parse_type_with_resolver_and_templates(
                self,
                &empty_raw,
                &empty_by,
                &mut empty_state,
                env,
                Some(templates),
            )?;
            return Ok(Some(ty));
        }
        if tok.text == "*"
            || tok.text == "["
            || tok.text == "map"
            || tok.text == "func"
            || tok.text == "chan"
            || tok.text == "<-"
            || tok.text == "struct"
            || tok.text == "interface"
            || env.lookup_type(tok.text).is_some()
        {
            let empty_raw: [RawTypeDecl<'_>; 0] = [];
            let empty_by = BTreeMap::new();
            let mut empty_state = Vec::new();
            let ty = parse_type_with_resolver_and_templates(
                self,
                &empty_raw,
                &empty_by,
                &mut empty_state,
                env,
                Some(templates),
            )?;
            return Ok(Some(ty));
        }
        Ok(None)
    }

    pub(crate) fn expect_type_with_templates(
        &mut self,
        env: &mut GoTypeEnv,
        templates: &GenericTemplates<'a>,
    ) -> Go1Result<GoType> {
        self.consume_type_with_templates(env, templates)?
            .ok_or_else(|| self.error("expected a Go type"))
    }

    pub(crate) fn consume_type(&mut self, env: &mut GoTypeEnv) -> Go1Result<Option<GoType>> {
        let Some(tok) = self.peek() else {
            return Ok(None);
        };
        if tok.text == "*" {
            self.tokens.next();
            let target = self.expect_type(env)?;
            let ptr = GoType::Pointer(Box::new(target));
            env.intern_ir(&ptr);
            return Ok(Some(ptr));
        }
        if tok.text == "[" {
            let open_span = tok.span.clone();
            self.tokens.next();
            if self.consume("]") {
                let elem = self.expect_type(env)?;
                let slice = GoType::Slice(Box::new(elem));
                env.intern_ir(&slice);
                return Ok(Some(slice));
            }
            let len_tok = self
                .tokens
                .next()
                .ok_or_else(|| self.error("expected array length"))?;
            let len = parse_go_array_len(len_tok, self.file)?;
            self.expect("]")?;
            let elem = self.expect_type(env)?;
            let arr = GoType::Array(Box::new(elem), len);
            let (sz, _) = env.size_and_align(&arr).ok_or_else(|| {
                go1_error(
                    self.file,
                    open_span.clone(),
                    "E-IR-AGGREGATE-SIZE",
                    "type_check",
                    "array size overflow",
                )
            })?;
            if sz > MAX_BY_VALUE_AGGREGATE_BYTES {
                let mut diag = go1_error(
                    self.file,
                    open_span,
                    "E-IR-AGGREGATE-SIZE",
                    "type_check",
                    "fixed array exceeds the 16 MiB aggregate limit",
                );
                diag.help = Box::new(vec![
                    utiny_ir::v2::types::OVERSIZE_AGGREGATE_HELP.to_owned(),
                ]);
                return Err(diag);
            }
            env.intern_ir(&arr);
            return Ok(Some(arr));
        }
        if let Some(ty) = env.lookup_type(tok.text) {
            self.tokens.next();
            return Ok(Some(ty));
        }
        match tok.text {
            "struct" => {
                let sspan = tok.span.clone();
                if matches!(
                    self.tokens.as_slice(),
                    [s, lb, rb, ..] if s.text == "struct" && lb.text == "{" && rb.text == "}"
                ) {
                    self.tokens.next();
                    self.tokens.next();
                    self.tokens.next();
                    let sname = "__empty_struct".to_owned();
                    if let Some(existing) = env.by_name.get(&sname).cloned() {
                        return Ok(Some(existing));
                    }
                    let def_digest = digest_bytes(b"go1.struct:__empty_struct");
                    let ir_id = env.table.intern(TypeKind::Struct {
                        nominal_id: NominalId {
                            profile: GO1_PROFILE.to_owned(),
                            file: self.file.to_owned(),
                            name: sname.clone(),
                            def_digest: def_digest.clone(),
                        },
                        fields: Vec::new(),
                        size: 0,
                        align: 1,
                        has_flex_array: false,
                    });
                    let sid = env.structs.len();
                    env.structs.push(GoStructDef {
                        name: sname.clone(),
                        file: self.file.to_owned(),
                        span: sspan,
                        fields: Vec::new(),
                        size: 0,
                        align: 1,
                        ir_id,
                        def_digest,
                    });
                    let st = GoType::Struct(sid);
                    env.by_name.insert(sname, st.clone());
                    return Ok(Some(st));
                }
                let empty_raw: [RawTypeDecl<'_>; 0] = [];
                let empty_by = BTreeMap::new();
                let mut empty_state = Vec::new();
                let name = format!("__anon_struct_{}", env.structs.len());
                let ty = parse_named_struct_type(
                    self,
                    &name,
                    self.file,
                    sspan,
                    &empty_raw,
                    &empty_by,
                    &mut empty_state,
                    env,
                )?;
                Ok(Some(ty))
            }
            "map" => {
                let mspan = tok.span.clone();
                self.tokens.next();
                self.expect("[")?;
                let key = self.expect_type(env)?;
                self.expect("]")?;
                if !env.is_comparable(&key) {
                    return Err(go1_error(
                        self.file,
                        mspan,
                        "E-TYPE-MAP-KEY",
                        "type_check",
                        format!(
                            "invalid map key type {} (not comparable)",
                            env.display_name(&key)
                        ),
                    ));
                }
                let val = self.expect_type(env)?;
                let mt = GoType::Map(Box::new(key), Box::new(val));
                env.intern_ir(&mt);
                Ok(Some(mt))
            }
            "interface" => {
                let empty_raw: [RawTypeDecl<'_>; 0] = [];
                let empty_by = BTreeMap::new();
                let mut empty_state = Vec::new();
                let it = parse_interface_type(
                    self,
                    None,
                    self.file,
                    &empty_raw,
                    &empty_by,
                    &mut empty_state,
                    env,
                )?;
                Ok(Some(it))
            }
            "func" => {
                let empty_raw: [RawTypeDecl<'_>; 0] = [];
                let empty_by = BTreeMap::new();
                let mut empty_state = Vec::new();
                self.tokens.next();
                let (params, results) = parse_func_type_sig_with_resolver(
                    self,
                    &empty_raw,
                    &empty_by,
                    &mut empty_state,
                    env,
                )?;
                let ft = GoType::Func { params, results };
                env.intern_ir(&ft);
                Ok(Some(ft))
            }
            "chan" => {
                self.tokens.next();
                let dir = if self.consume("<-") {
                    ChanDir::SendOnly
                } else {
                    ChanDir::Both
                };
                let elem = self.expect_type(env)?;
                let ct = GoType::Chan(Box::new(elem), dir);
                env.intern_ir(&ct);
                Ok(Some(ct))
            }
            "<-" => {
                self.tokens.next();
                self.expect("chan")?;
                let elem = self.expect_type(env)?;
                let ct = GoType::Chan(Box::new(elem), ChanDir::RecvOnly);
                env.intern_ir(&ct);
                Ok(Some(ct))
            }
            _ => Ok(None),
        }
    }

    pub(crate) fn expect_type(&mut self, env: &mut GoTypeEnv) -> Go1Result<GoType> {
        self.consume_type(env)?
            .ok_or_else(|| self.error("expected Go type"))
    }

    pub(crate) fn error(&self, message: impl Into<String>) -> Box<Diagnostic> {
        let span = self
            .peek()
            .map(|t| t.span.clone())
            .unwrap_or(self.source_len..self.source_len);
        go1_error(self.file, span, "E-GO1-SYNTAX", "parse", message)
    }
}

fn insert_semicolon(tokens: &mut Vec<Token<'_>>, offset: usize) {
    if tokens.last().is_some_and(|t| t.ends_line) {
        tokens.push(Token {
            text: ";",
            span: offset..offset,
            ends_line: false,
        });
    }
}

// --- function_decl ---
impl<'a> FunctionDecl<'a> {
    fn parse(
        cursor: &mut Cursor<'a>,
        env: &mut GoTypeEnv,
        templates: &GenericTemplates<'a>,
    ) -> Go1Result<Self> {
        cursor.expect("func")?;
        let mut params = Vec::new();
        let receiver = if cursor.consume("(") {
            // Support both named `(r [*]T)` and unnamed `([*]T)` method receivers per Go spec
            let saved = cursor.clone();
            let (rname, rty) = if cursor.peek().is_some_and(|t| t.text == "*") {
                let star_tok = cursor.peek().unwrap();
                let rty = cursor.expect_type_with_templates(env, templates)?;
                (star_tok, rty)
            } else {
                let first = cursor.expect_identifier()?;
                if cursor.peek().is_some_and(|t| t.text == ")") {
                    *cursor = saved;
                    let rty = cursor.expect_type_with_templates(env, templates)?;
                    (first, rty)
                } else {
                    let rty = cursor.expect_type_with_templates(env, templates)?;
                    (first, rty)
                }
            };
            cursor.expect(")")?;
            let (is_pointer, base_ty) = match &rty {
                GoType::Pointer(inner) => (true, inner.as_ref()),
                other => (false, other),
            };
            let base_type_name = env.type_base_name(base_ty).ok_or_else(|| {
                go1_error(
                    cursor.file,
                    rname.span.clone(),
                    "E-TYPE-RECEIVER",
                    "type_check",
                    format!(
                        "invalid receiver type {} (must be named type or pointer to named type)",
                        env.display_name(&rty)
                    ),
                )
            })?;
            params.push(Parameter {
                name: rname,
                ty: rty.clone(),
            });
            Some(ReceiverSpec {
                base_type_name,
                is_pointer,
                ty: rty,
            })
        } else {
            None
        };
        let name = cursor.expect_identifier()?;
        let canonical_name = match &receiver {
            None => name.text.to_owned(),
            Some(r) if r.is_pointer => format!("(*{}).{}", r.base_type_name, name.text),
            Some(r) => format!("{}.{}", r.base_type_name, name.text),
        };
        if cursor.peek().is_some_and(|t| t.text == "[") {
            return Err(utiny_frontend_spi::unsupported_feature(
                cursor.file,
                cursor.peek().unwrap().span.clone(),
                "type.generics.go",
                "generic type parameters must be parsed via generic template parser",
                "declare generic parameters on the function or method",
            ));
        }
        cursor.expect("(")?;
        let mut variadic = false;
        while !cursor.consume(")") {
            let mut names = vec![cursor.expect_identifier()?];
            while cursor.consume(",") {
                names.push(cursor.expect_identifier()?);
            }
            let ty = if cursor.consume("...") {
                variadic = true;
                let elem = cursor.expect_type_with_templates(env, templates)?;
                let sl = GoType::Slice(Box::new(elem));
                env.intern_ir(&sl);
                sl
            } else {
                cursor.expect_type_with_templates(env, templates)?
            };
            for n in names {
                utiny_frontend_spi::local_slot_limit(cursor.file, n.span.clone(), params.len())?;
                params.push(Parameter {
                    name: n,
                    ty: ty.clone(),
                });
            }
            if cursor.consume(")") {
                break;
            }
            cursor.expect(",")?;
            if cursor.consume(")") {
                break;
            }
        }
        let mut results = Vec::new();
        let mut result_names: Vec<Option<&'a Token<'a>>> = Vec::new();
        if cursor.consume("(") {
            while !cursor.consume(")") {
                let mut rnames: Vec<&'a Token<'a>> = Vec::new();
                // Handle named return parameters like `(matched, stopped bool)` or `(res int)`
                let saved = cursor.clone();
                if let Some(first) = cursor.peek() {
                    if is_identifier(first.text)
                        && GoType::from_builtin_name(first.text).is_none()
                        && !env.by_name.contains_key(first.text)
                        && !templates.types.contains_key(first.text)
                    {
                        while cursor.peek().is_some_and(|t| is_identifier(t.text)) {
                            rnames.push(cursor.tokens.next().unwrap());
                            if !cursor.consume(",") {
                                break;
                            }
                        }
                        if cursor
                            .peek()
                            .is_some_and(|t| t.text != ")" && t.text != ",")
                        {
                            // valid named return group
                        } else {
                            *cursor = saved;
                            rnames.clear();
                        }
                    }
                }
                let ty = cursor.expect_type_with_templates(env, templates)?;
                if rnames.is_empty() {
                    results.push(ty);
                    result_names.push(None);
                } else {
                    for rn in rnames {
                        results.push(ty.clone());
                        result_names.push(Some(rn));
                    }
                }
                if cursor.consume(")") {
                    break;
                }
                cursor.expect(",")?;
                if cursor.consume(")") {
                    break;
                }
            }
        } else if let Some(ty) = cursor.consume_type_with_templates(env, templates)? {
            results.push(ty);
            result_names.push(None);
        }

        let remaining = cursor.tokens.as_slice();
        cursor.expect("{")?;
        let mut depth = 1_usize;
        while depth != 0 {
            let tok = cursor
                .tokens
                .next()
                .ok_or_else(|| cursor.error("expected '}'"))?;
            match tok.text {
                "{" => depth += 1,
                "}" => depth -= 1,
                _ => {}
            }
        }
        let body = &remaining[..remaining.len() - cursor.tokens.len()];
        Ok(Self {
            file: cursor.file,
            canonical_name,
            name,
            receiver,
            params,
            results,
            result_names,
            body,
            synth_init: None,
            variadic,
        })
    }

    fn duplicate(&self, previous: &Self) -> Box<Diagnostic> {
        let mut err = go1_error(
            self.file,
            self.name.span.clone(),
            "E-GO1-BIND",
            "bind",
            format!("duplicate function {:?}", self.name.text),
        );
        err.related.push(RelatedSpan::new(
            previous.file,
            previous.name.span.start,
            previous.name.span.end,
            "first declared here",
        ));
        err
    }
}

#[derive(Clone)]
pub(crate) struct Cursor<'a> {
    pub(crate) tokens: std::slice::Iter<'a, Token<'a>>,
    pub(crate) file: &'a str,
    pub(crate) source_len: usize,
}

impl<'a> Cursor<'a> {
    pub(crate) fn new(tokens: &'a [Token<'a>], file: &'a str, source_len: usize) -> Self {
        Self {
            tokens: tokens.iter(),
            file,
            source_len,
        }
    }

    pub(crate) fn peek(&self) -> Option<&'a Token<'a>> {
        self.tokens.as_slice().first()
    }

    pub(crate) fn consume(&mut self, text: &str) -> bool {
        if self.peek().is_some_and(|t| t.text == text) {
            self.tokens.next();
            true
        } else {
            false
        }
    }

    pub(crate) fn expect(&mut self, text: &str) -> Go1Result<()> {
        if self.consume(text) {
            Ok(())
        } else {
            Err(self.error(format!("expected {text:?}")))
        }
    }

    pub(crate) fn expect_identifier(&mut self) -> Go1Result<&'a Token<'a>> {
        match self.peek() {
            Some(tok) if is_identifier(tok.text) => {
                self.tokens.next();
                Ok(tok)
            }
            _ => Err(self.error("expected an identifier")),
        }
    }
}

// --- go_standard_mode ---
/// Go language standard edition mode (`SPEC-STD-001`, `ADR-016`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GoStandardMode {
    #[default]
    Go1_22,
    Go1_27,
}

impl GoStandardMode {
    pub fn is_go127(self) -> bool {
        matches!(self, Self::Go1_27)
    }
}

pub type Go1Result<T> = DiagnosticResult<T>;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum GoType {
    Unit,
    Bool,
    Int,
    Uint,
    Uintptr,
    Int8,
    Int16,
    Int32,
    Int64,
    Uint8,
    Uint16,
    Uint32,
    Uint64,
    Float32,
    Float64,
    Complex64,
    Complex128,
    String,
    Pointer(Box<GoType>),
    Slice(Box<GoType>),
    Array(Box<GoType>, u64),
    Map(Box<GoType>, Box<GoType>),
    Func {
        params: Vec<GoType>,
        results: Vec<GoType>,
    },
    Interface(usize),
    Chan(Box<GoType>, ChanDir),
    Struct(usize),
    Named(usize),
    /// Poison error type used during multi-error recovery to suppress cascading noise.
    Error,
}

#[derive(Debug, Clone)]
pub(crate) struct GenericTypeParam {
    pub(crate) name: String,
    pub(crate) constraint: String,
}

pub(crate) struct GenericTypeTemplate<'a> {
    pub(crate) file: &'a str,
    pub(crate) span: Range<usize>,
    pub(crate) type_params: Vec<GenericTypeParam>,
    pub(crate) is_alias: bool,
    pub(crate) rhs_tokens: &'a [Token<'a>],
}

pub(crate) struct GenericMethodTemplate<'a> {
    pub(crate) file: &'a str,
    pub(crate) recv_param_name: Option<&'a Token<'a>>,
    pub(crate) recv_is_ptr: bool,
    pub(crate) recv_type_params: Vec<String>,
    pub(crate) method_type_params: Vec<GenericTypeParam>,
    pub(crate) method_name: &'a Token<'a>,
    pub(crate) param_specs: Vec<(&'a Token<'a>, &'a [Token<'a>])>,
    pub(crate) result_specs: Vec<(Option<&'a Token<'a>>, &'a [Token<'a>])>,
    pub(crate) body: &'a [Token<'a>],
    pub(crate) variadic: bool,
}

pub(crate) struct GenericFuncTemplate<'a> {
    pub(crate) file: &'a str,
    pub(crate) type_params: Vec<GenericTypeParam>,
    pub(crate) param_specs: Vec<(&'a Token<'a>, &'a [Token<'a>])>,
    pub(crate) result_specs: Vec<(Option<&'a Token<'a>>, &'a [Token<'a>])>,
    pub(crate) body: &'a [Token<'a>],
    pub(crate) variadic: bool,
}

#[derive(Default)]
pub(crate) struct GenericTemplates<'a> {
    pub(crate) types: BTreeMap<String, GenericTypeTemplate<'a>>,
    pub(crate) methods: BTreeMap<String, Vec<GenericMethodTemplate<'a>>>,
    /// Go 1.27: generic methods declared on concrete receiver types `(base_type, method_name)`.
    pub(crate) generic_methods: BTreeMap<(String, String), GenericMethodTemplate<'a>>,
    pub(crate) funcs: BTreeMap<String, GenericFuncTemplate<'a>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GoInterfaceMethod {
    pub(crate) name: String,
    pub(crate) params: Vec<GoType>,
    pub(crate) results: Vec<GoType>,
}

#[derive(Debug, Clone)]
pub(crate) struct GoInterfaceDef {
    pub(crate) name: Option<String>,
    pub(crate) decl_file: String,
    pub(crate) decl_span: Range<usize>,
    pub(crate) methods: Vec<GoInterfaceMethod>,
    pub(crate) type_terms: Vec<(bool, GoType)>,
    pub(crate) ir_id: TypeId,
    pub(crate) def_digest: String,
}

#[derive(Debug, Clone)]
pub(crate) struct MethodSigInfo {
    pub(crate) canonical_name: String,
    pub(crate) is_ptr_recv: bool,
    pub(crate) recv_ty: GoType,
    pub(crate) params: Vec<GoType>,
    pub(crate) results: Vec<GoType>,
    pub(crate) fn_index: usize,
    pub(crate) variadic: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct GoStructField {
    pub(crate) name: String,
    pub(crate) ty: GoType,
    pub(crate) embedded: bool,
    #[allow(dead_code)]
    pub(crate) byte_offset: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct GoStructDef {
    pub(crate) name: String,
    #[allow(dead_code)]
    pub(crate) file: String,
    #[allow(dead_code)]
    pub(crate) span: Range<usize>,
    pub(crate) fields: Vec<GoStructField>,
    pub(crate) size: u64,
    pub(crate) align: u64,
    pub(crate) ir_id: TypeId,
    pub(crate) def_digest: String,
}

#[derive(Debug, Clone)]
pub(crate) struct GoNamedDef {
    pub(crate) name: String,
    #[allow(dead_code)]
    pub(crate) file: String,
    #[allow(dead_code)]
    pub(crate) span: Range<usize>,
    pub(crate) underlying: GoType,
    pub(crate) ir_id: TypeId,
    pub(crate) def_digest: String,
}

#[derive(Debug, Clone)]
pub(crate) struct GoTypeEnv {
    #[allow(dead_code)]
    pub(crate) mode: GoStandardMode,
    pub(crate) table: TypeTable,
    pub(crate) structs: Vec<GoStructDef>,
    pub(crate) named: Vec<GoNamedDef>,
    pub(crate) interfaces: Vec<GoInterfaceDef>,
    pub(crate) by_name: BTreeMap<String, GoType>,
    pub(crate) methods: BTreeMap<(String, String), MethodSigInfo>,
    pub(crate) itables: Vec<ITableDef>,
    pub(crate) extra_functions: Vec<FunctionIrV2>,
    pub(crate) base_fn_count: usize,
    pub(crate) instantiated_types: BTreeMap<String, GoType>,
    pub(crate) instantiated_funcs: BTreeMap<String, (usize, Vec<GoType>, Vec<GoType>)>,
}

impl GoTypeEnv {
    #[allow(dead_code)]
    pub(crate) fn new() -> Self {
        Self::new_with_mode(GoStandardMode::Go1_22)
    }

    pub(crate) fn new_with_mode(mode: GoStandardMode) -> Self {
        let mut table = TypeTable::new_v2();
        let any_ir = table.intern(TypeKind::Interface {
            nominal_id: None,
            methods: Vec::new(),
        });
        let any_def = GoInterfaceDef {
            name: Some("any".to_owned()),
            decl_file: String::new(),
            decl_span: 0..0,
            methods: Vec::new(),
            type_terms: Vec::new(),
            ir_id: any_ir,
            def_digest: digest_bytes(b"go1.interface:any"),
        };
        let str_id = table.string_id();
        let err_ir = table.intern(TypeKind::Interface {
            nominal_id: None,
            methods: vec![InterfaceMethodSig {
                name: "Error".to_owned(),
                params: Vec::new(),
                results: vec![str_id],
            }],
        });
        let err_def = GoInterfaceDef {
            name: Some("error".to_owned()),
            decl_file: String::new(),
            decl_span: 0..0,
            methods: vec![GoInterfaceMethod {
                name: "Error".to_owned(),
                params: Vec::new(),
                results: vec![GoType::String],
            }],
            type_terms: Vec::new(),
            ir_id: err_ir,
            def_digest: digest_bytes(b"go1.interface:error"),
        };
        let mut by_name = BTreeMap::new();
        by_name.insert("any".to_owned(), GoType::Interface(0));
        by_name.insert("error".to_owned(), GoType::Interface(1));
        Self {
            mode,
            table,
            structs: Vec::new(),
            named: Vec::new(),
            interfaces: vec![any_def, err_def],
            by_name,
            methods: BTreeMap::new(),
            itables: Vec::new(),
            extra_functions: Vec::new(),
            base_fn_count: 0,
            instantiated_types: BTreeMap::new(),
            instantiated_funcs: BTreeMap::new(),
        }
    }

    pub(crate) fn alloc_extra_fn(&mut self, func: FunctionIrV2) -> usize {
        let idx = self.base_fn_count + self.extra_functions.len();
        self.extra_functions.push(func);
        idx
    }

    pub(crate) fn reserve_extra_fn(&mut self) -> usize {
        let idx = self.base_fn_count + self.extra_functions.len();
        self.extra_functions.push(FunctionIrV2 {
            name: format!("__reserved_{idx}"),
            params: Vec::new(),
            results: Vec::new(),
            entry: 0,
            blocks: Vec::new(),
        });
        idx
    }

    pub(crate) fn set_extra_fn(&mut self, fn_idx: usize, func: FunctionIrV2) {
        let pos = fn_idx - self.base_fn_count;
        self.extra_functions[pos] = func;
    }
}

// --- matches_interface_type_terms ---
impl GoTypeEnv {
    fn matches_interface_type_terms(&self, iid: usize, arg_ty: &GoType, depth: usize) -> bool {
        if depth > 16 {
            return false;
        }
        let terms = &self.interfaces[iid].type_terms;
        if terms.is_empty() {
            return true;
        }
        terms.iter().any(|(tilde, term_ty)| {
            if let GoType::Interface(sub_id) = term_ty {
                return self.matches_interface_type_terms(*sub_id, arg_ty, depth + 1);
            }
            if *tilde {
                self.underlying(arg_ty) == self.underlying(term_ty)
            } else {
                arg_ty == term_ty
            }
        })
    }

    pub(crate) fn type_base_name(&self, ty: &GoType) -> Option<String> {
        match ty {
            GoType::Struct(id) => Some(self.structs[*id].name.clone()),
            GoType::Named(id) => Some(self.named[*id].name.clone()),
            _ => None,
        }
    }

    /// Resolves method `method_name` on `ty` (direct or promoted via anonymous struct embedding).
    /// Returns `(embed_path, method_info)`.
    pub(crate) fn resolve_method(
        &self,
        ty: &GoType,
        method_name: &str,
    ) -> Option<(Vec<(usize, usize)>, MethodSigInfo)> {
        let base_ty = match ty {
            GoType::Pointer(inner) => inner.as_ref(),
            other => other,
        };
        if let Some(tname) = self.type_base_name(base_ty) {
            if let Some(m) = self.methods.get(&(tname, method_name.to_owned())) {
                return Some((Vec::new(), m.clone()));
            }
        }
        // BFS over anonymous embedded fields if underlying is Struct
        let GoType::Struct(root_sid) = *self.underlying(base_ty) else {
            return None;
        };
        type EmbedPath = Vec<(usize, usize)>;
        let mut queue: VecDeque<(usize, EmbedPath, usize)> = VecDeque::new();
        queue.push_back((root_sid, Vec::new(), 0));
        let mut found_depth: Option<usize> = None;
        let mut matches: Vec<(EmbedPath, MethodSigInfo)> = Vec::new();
        while let Some((sid, path, depth)) = queue.pop_front() {
            if found_depth.is_some_and(|d| depth > d) {
                break;
            }
            for (fidx, f) in self.structs[sid].fields.iter().enumerate() {
                if !f.embedded {
                    continue;
                }
                let mut next_path = path.clone();
                next_path.push((sid, fidx));
                let fbase = match &f.ty {
                    GoType::Pointer(inner) => inner.as_ref(),
                    other => other,
                };
                if let Some(tname) = self.type_base_name(fbase) {
                    if let Some(m) = self.methods.get(&(tname, method_name.to_owned())) {
                        found_depth = Some(depth);
                        matches.push((next_path.clone(), m.clone()));
                        continue;
                    }
                }
                if let GoType::Struct(esid) = *self.underlying(fbase) {
                    queue.push_back((esid, next_path, depth + 1));
                }
            }
        }
        if matches.len() == 1 {
            matches.into_iter().next()
        } else {
            None
        }
    }

    /// Checks whether `concrete` implements interface `iface_id` and returns `Ok(itable_idx)`.
    pub(crate) fn check_interface_impl(
        &mut self,
        iface_id: usize,
        concrete: &GoType,
        file: &str,
        span: Range<usize>,
    ) -> Go1Result<Option<usize>> {
        let methods = self.interfaces[iface_id].methods.clone();
        if methods.is_empty() {
            return Ok(None);
        }
        let iface_ir = self.interfaces[iface_id].ir_id;
        let concrete_ir = self.intern_ir(concrete);
        if let Some(pos) = self
            .itables
            .iter()
            .position(|it| it.interface_ty == iface_ir && it.concrete_ty == concrete_ir)
        {
            return Ok(Some(pos));
        }
        let concrete_is_ptr = matches!(concrete, GoType::Pointer(_));
        let mut method_fns = Vec::with_capacity(methods.len());
        let mut issues: Vec<String> = Vec::new();
        for m in &methods {
            let fmt_sig = |env: &GoTypeEnv, name: &str, ps: &[GoType], rs: &[GoType]| -> String {
                let p_s: Vec<String> = ps.iter().map(|t| env.display_name(t)).collect();
                let r_s: Vec<String> = rs.iter().map(|t| env.display_name(t)).collect();
                match r_s.as_slice() {
                    [] => format!("{name}({})", p_s.join(", ")),
                    [one] => format!("{name}({}) {one}", p_s.join(", ")),
                    many => format!("{name}({}) ({})", p_s.join(", "), many.join(", ")),
                }
            };
            let Some((embed_path, info)) = self.resolve_method(concrete, &m.name) else {
                issues.push(format!(
                    "missing method `{}`",
                    fmt_sig(self, &m.name, &m.params, &m.results)
                ));
                continue;
            };
            if info.is_ptr_recv && !concrete_is_ptr {
                issues.push(format!(
                    "method `{}` has a pointer receiver (pass `&value` instead)",
                    m.name
                ));
                continue;
            }
            if info.params != m.params || info.results != m.results {
                issues.push(format!(
                    "wrong signature for method `{}`: expected `{}`, found `{}`",
                    m.name,
                    fmt_sig(self, &m.name, &m.params, &m.results),
                    fmt_sig(self, &m.name, &info.params, &info.results),
                ));
                continue;
            }
            let target_fn_idx = if embed_path.is_empty() && info.recv_ty == *concrete {
                info.fn_index
            } else {
                self.synthesize_method_wrapper(concrete, &embed_path, &info)
            };
            method_fns.push(target_fn_idx);
        }
        if !issues.is_empty() {
            let concrete_name = self.display_name(concrete);
            let iface_name = self.display_name(&GoType::Interface(iface_id));
            let mut err = go1_error(
                file,
                span,
                "E-TYPE-INTERFACE-IMPL",
                "type_check",
                format!(
                    "type `{concrete_name}` does not implement `{iface_name}`: {}",
                    issues.join("; ")
                ),
            );
            err.expected = Some(Box::new(iface_name.clone().into()));
            err.actual = Some(Box::new(concrete_name.clone().into()));
            for issue in &issues {
                err.note.push(issue.clone());
            }
            let iface_def = &self.interfaces[iface_id];
            if !iface_def.decl_file.is_empty() {
                err.related.push(
                    RelatedSpan::new(
                        &iface_def.decl_file,
                        iface_def.decl_span.start,
                        iface_def.decl_span.end,
                        format!("interface `{iface_name}` defined here"),
                    )
                    .with_kind("declaration"),
                );
            }
            let base = match concrete {
                GoType::Pointer(inner) => inner.as_ref(),
                other => other,
            };
            match *base {
                GoType::Struct(sid) => {
                    let sdef = &self.structs[sid];
                    if !sdef.file.is_empty() {
                        err.related.push(
                            RelatedSpan::new(
                                &sdef.file,
                                sdef.span.start,
                                sdef.span.end,
                                format!("type `{concrete_name}` declared here"),
                            )
                            .with_kind("declaration"),
                        );
                    }
                }
                GoType::Named(nid) => {
                    let ndef = &self.named[nid];
                    if !ndef.file.is_empty() {
                        err.related.push(
                            RelatedSpan::new(
                                &ndef.file,
                                ndef.span.start,
                                ndef.span.end,
                                format!("type `{concrete_name}` declared here"),
                            )
                            .with_kind("declaration"),
                        );
                    }
                }
                _ => {}
            }
            *err.help = vec![format!(
                "implement all required methods of `{iface_name}` on `{concrete_name}`"
            )];
            return Err(err);
        }
        let it_idx = self.itables.len();
        self.itables.push(ITableDef {
            interface_ty: iface_ir,
            concrete_ty: concrete_ir,
            methods: method_fns,
        });
        Ok(Some(it_idx))
    }
}

// --- parse_const_decl_fn ---
fn parse_const_decl<'a>(cursor: &mut Cursor<'a>, out: &mut Vec<RawConstDecl<'a>>) -> Go1Result<()> {
    cursor.expect("const")?;
    if cursor.consume("(") {
        let mut iota: i64 = 0;
        let mut last_ty: Option<&'a [Token<'a>]> = None;
        let mut last_expr: Option<&'a [Token<'a>]> = None;
        while !cursor.consume(")") {
            if cursor.consume(";") {
                continue;
            }
            let name = cursor.expect_identifier()?;
            let explicit_ty = capture_optional_const_type(cursor);
            let expr_tokens = if cursor.consume("=") {
                let slice = consume_until_semicolon_or_rparen(cursor);
                last_ty = explicit_ty;
                last_expr = Some(slice);
                slice
            } else {
                last_expr.ok_or_else(|| cursor.error("missing value in const declaration"))?
            };
            let _ = cursor.consume(";");
            out.push(RawConstDecl {
                file: cursor.file,
                name,
                ty_tokens: explicit_ty.or(last_ty),
                expr_tokens,
                iota,
            });
            iota += 1;
        }
        let _ = cursor.consume(";");
    } else {
        let name = cursor.expect_identifier()?;
        let ty_tokens = capture_optional_const_type(cursor);
        cursor.expect("=")?;
        let expr_tokens = consume_until_semicolon_or_rparen(cursor);
        let _ = cursor.consume(";");
        out.push(RawConstDecl {
            file: cursor.file,
            name,
            ty_tokens,
            expr_tokens,
            iota: 0,
        });
    }
    Ok(())
}

fn capture_optional_const_type<'a>(cursor: &mut Cursor<'a>) -> Option<&'a [Token<'a>]> {
    let slice = cursor.tokens.as_slice();
    if slice.is_empty() || matches!(slice[0].text, "=" | ";" | ")") {
        return None;
    }
    let mut consumed = 0_usize;
    while let Some(tok) = cursor.peek() {
        if matches!(tok.text, "=" | ";" | ")") {
            break;
        }
        cursor.tokens.next();
        consumed += 1;
    }
    (consumed > 0).then_some(&slice[..consumed])
}

fn consume_until_semicolon_or_rparen<'a>(cursor: &mut Cursor<'a>) -> &'a [Token<'a>] {
    let start_slice = cursor.tokens.as_slice();
    let mut depth = 0_usize;
    let mut consumed = 0_usize;
    while let Some(tok) = cursor.peek() {
        if depth == 0 && matches!(tok.text, ";" | ")") {
            break;
        }
        match tok.text {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth = depth.saturating_sub(1),
            _ => {}
        }
        cursor.tokens.next();
        consumed += 1;
    }
    &start_slice[..consumed]
}

pub(crate) struct Token<'a> {
    pub(crate) text: &'a str,
    pub(crate) span: Range<usize>,
    pub(crate) ends_line: bool,
}

pub(crate) struct ReceiverSpec {
    pub(crate) base_type_name: String,
    pub(crate) is_pointer: bool,
    pub(crate) ty: GoType,
}

pub(crate) struct FunctionDecl<'a> {
    pub(crate) file: &'a str,
    pub(crate) canonical_name: String,
    pub(crate) name: &'a Token<'a>,
    pub(crate) receiver: Option<ReceiverSpec>,
    pub(crate) params: Vec<Parameter<'a>>,
    pub(crate) results: Vec<GoType>,
    pub(crate) result_names: Vec<Option<&'a Token<'a>>>,
    pub(crate) body: &'a [Token<'a>],
    pub(crate) synth_init: Option<&'a [Token<'a>]>,
    pub(crate) variadic: bool,
}

pub(crate) struct Parameter<'a> {
    pub(crate) name: &'a Token<'a>,
    pub(crate) ty: GoType,
}

// --- parse_generic_type_params_fn ---
fn parse_generic_type_params(cursor: &mut Cursor<'_>) -> Go1Result<Vec<GenericTypeParam>> {
    cursor.expect("[")?;
    let mut params = Vec::new();
    while !cursor.consume("]") {
        let mut names = vec![cursor.expect_identifier()?];
        while cursor.consume(",") {
            // Check if next is another param name (followed by constraint or `,`) vs next group
            let is_same_group = {
                let slice = cursor.tokens.as_slice();
                matches!(slice, [id, next, ..] if is_identifier(id.text) && matches!(next.text, "," | "any" | "comparable") || (is_identifier(id.text) && is_identifier(next.text)))
            };
            if is_same_group {
                names.push(cursor.expect_identifier()?);
            } else {
                break;
            }
        }
        let mut constraint = String::new();
        if cursor.consume("interface") && cursor.consume("{") {
            // Support inline interface constraint `interface{ [3]int | [4]int }` (e.g. rivo/uniseg)
            let mut bdepth = 1usize;
            while bdepth > 0 {
                let t = cursor
                    .tokens
                    .next()
                    .ok_or_else(|| cursor.error("unterminated inline interface constraint"))?;
                match t.text {
                    "{" => {
                        bdepth += 1;
                        constraint.push('{');
                    }
                    "}" => {
                        bdepth -= 1;
                        if bdepth > 0 {
                            constraint.push('}');
                        }
                    }
                    ";" => {}
                    other => constraint.push_str(other),
                }
            }
            if constraint.is_empty() {
                constraint.push_str("any");
            }
        } else {
            loop {
                if cursor.consume("~") {
                    constraint.push('~');
                }
                if cursor.consume("[") {
                    constraint.push('[');
                    let mut depth = 1usize;
                    while depth > 0 {
                        let t = cursor
                            .tokens
                            .next()
                            .ok_or_else(|| cursor.error("unterminated constraint array/slice"))?;
                        match t.text {
                            "[" => depth += 1,
                            "]" => depth -= 1,
                            _ => {}
                        }
                        constraint.push_str(t.text);
                    }
                }
                let ctok = cursor
                    .tokens
                    .next()
                    .ok_or_else(|| cursor.error("expected type parameter constraint"))?;
                constraint.push_str(ctok.text);
                // Go 1.26: parameterized / self-referential constraints like `Adder[A]`
                if cursor.consume("[") {
                    constraint.push('[');
                    let mut depth = 1usize;
                    while depth > 0 {
                        let t = cursor.tokens.next().ok_or_else(|| {
                            cursor.error("unterminated constraint type argument list")
                        })?;
                        match t.text {
                            "[" => depth += 1,
                            "]" => depth -= 1,
                            _ => {}
                        }
                        constraint.push_str(t.text);
                    }
                }
                if cursor.consume("|") {
                    constraint.push('|');
                } else {
                    break;
                }
            }
        }
        for n in names {
            params.push(GenericTypeParam {
                name: n.text.to_owned(),
                constraint: constraint.clone(),
            });
        }
        if cursor.consume("]") {
            break;
        }
        cursor.expect(",")?;
    }
    Ok(params)
}

fn try_parse_generic_func_or_method<'a>(
    cursor: &mut Cursor<'a>,
    templates: &mut GenericTemplates<'a>,
) -> Go1Result<bool> {
    cursor.expect("func")?;
    // Case 1: Method on generic receiver `func (b Box[T]) Get() T` OR Go 1.27 generic method `func (c *Calc) Apply[T C](x T) T`
    if cursor.consume("(") {
        let mut recv_param_name: Option<&'a Token<'a>> = None;
        let mut recv_is_ptr = false;
        let base_tok: &'a Token<'a>;
        // Handle both named `(r [*]T[...])` and unnamed `([*]T[...])` receivers
        if cursor.consume("*") {
            recv_is_ptr = true;
            base_tok = cursor.expect_identifier()?;
        } else {
            let first = cursor.expect_identifier()?;
            if cursor.peek().is_some_and(|t| matches!(t.text, ")" | "[")) {
                base_tok = first;
            } else {
                recv_param_name = Some(first);
                recv_is_ptr = cursor.consume("*");
                base_tok = cursor.expect_identifier()?;
            }
        }
        let mut recv_type_params = Vec::new();
        if cursor.consume("[") {
            while !cursor.consume("]") {
                recv_type_params.push(cursor.expect_identifier()?.text.to_owned());
                if cursor.consume("]") {
                    break;
                }
                cursor.expect(",")?;
            }
        }
        cursor.expect(")")?;
        let method_name = cursor.expect_identifier()?;
        let method_type_params = if cursor.peek().is_some_and(|t| t.text == "[") {
            parse_generic_type_params(cursor)?
        } else {
            Vec::new()
        };
        if recv_type_params.is_empty() && method_type_params.is_empty() {
            return Ok(false);
        }
        let (param_specs, result_specs, body, variadic) = capture_generic_sig_and_body(cursor)?;
        let tpl = GenericMethodTemplate {
            file: cursor.file,
            recv_param_name,
            recv_is_ptr,
            recv_type_params,
            method_type_params,
            method_name,
            param_specs,
            result_specs,
            body,
            variadic,
        };
        if !tpl.recv_type_params.is_empty() {
            templates
                .methods
                .entry(base_tok.text.to_owned())
                .or_default()
                .push(tpl);
        } else {
            templates
                .generic_methods
                .insert((base_tok.text.to_owned(), method_name.text.to_owned()), tpl);
        }
        return Ok(true);
    }
    // Case 2: Generic function `func Name[T C](...) ... { ... }`
    let name = cursor.expect_identifier()?;
    if !cursor.peek().is_some_and(|t| t.text == "[") {
        return Ok(false);
    }
    let type_params = parse_generic_type_params(cursor)?;
    let (param_specs, result_specs, body, variadic) = capture_generic_sig_and_body(cursor)?;
    templates.funcs.insert(
        name.text.to_owned(),
        GenericFuncTemplate {
            file: cursor.file,
            type_params,
            param_specs,
            result_specs,
            body,
            variadic,
        },
    );
    Ok(true)
}

#[allow(clippy::type_complexity)]
fn capture_generic_sig_and_body<'a>(
    cursor: &mut Cursor<'a>,
) -> Go1Result<(
    Vec<(&'a Token<'a>, &'a [Token<'a>])>,
    Vec<(Option<&'a Token<'a>>, &'a [Token<'a>])>,
    &'a [Token<'a>],
    bool,
)> {
    cursor.expect("(")?;
    let mut param_specs = Vec::new();
    let mut variadic = false;
    while !cursor.consume(")") {
        let mut names = vec![cursor.expect_identifier()?];
        while cursor.consume(",") {
            names.push(cursor.expect_identifier()?);
        }
        let ty_toks = capture_type_until(cursor, &[",", ")"]);
        if ty_toks.first().is_some_and(|t| t.text == "...") {
            variadic = true;
        }
        for n in names {
            param_specs.push((n, ty_toks));
        }
        if cursor.consume(")") {
            break;
        }
        cursor.expect(",")?;
        if cursor.consume(")") {
            break;
        }
    }
    let mut result_specs: Vec<(Option<&'a Token<'a>>, &'a [Token<'a>])> = Vec::new();
    if cursor.consume("(") {
        while !cursor.consume(")") {
            let chunk = capture_type_until(cursor, &[",", ")"]);
            // Support named results like `(value V, found bool)` or `(a, b int)`
            if chunk.len() >= 2
                && is_identifier(chunk[0].text)
                && GoType::from_builtin_name(chunk[0].text).is_none()
                && !matches!(chunk[1].text, "[" | ".")
            {
                result_specs.push((Some(&chunk[0]), &chunk[1..]));
            } else {
                result_specs.push((None, chunk));
            }
            if cursor.consume(")") {
                break;
            }
            cursor.expect(",")?;
            if cursor.consume(")") {
                break;
            }
        }
    } else if cursor.peek().is_some_and(|t| t.text != "{") {
        result_specs.push((None, capture_type_until(cursor, &["{"])));
    }
    let remaining = cursor.tokens.as_slice();
    cursor.expect("{")?;
    let mut depth = 1_usize;
    while depth != 0 {
        let tok = cursor
            .tokens
            .next()
            .ok_or_else(|| cursor.error("expected '}'"))?;
        match tok.text {
            "{" => depth += 1,
            "}" => depth -= 1,
            _ => {}
        }
    }
    let body = &remaining[..remaining.len() - cursor.tokens.len()];
    Ok((param_specs, result_specs, body, variadic))
}

// --- parse_interface_type_fn ---
fn parse_interface_type(
    cursor: &mut Cursor<'_>,
    name: Option<&str>,
    file: &str,
    raw: &[RawTypeDecl<'_>],
    by_name: &BTreeMap<&str, usize>,
    state: &mut [u8],
    env: &mut GoTypeEnv,
) -> Go1Result<GoType> {
    let iface_span = cursor.peek().map_or(0..0, |t| t.span.clone());
    cursor.expect("interface")?;
    cursor.expect("{")?;
    // Reserve placeholder interface entry so self-referential interfaces like `type Item interface { Less(Item) bool }` resolve cleanly
    let reserved = name.map(|n| {
        let placeholder_ir = env.table.push_raw(TypeKind::Interface {
            nominal_id: None,
            methods: Vec::new(),
        });
        let id = env.interfaces.len();
        env.interfaces.push(GoInterfaceDef {
            name: Some(n.to_owned()),
            decl_file: file.to_owned(),
            decl_span: iface_span.clone(),
            methods: Vec::new(),
            type_terms: Vec::new(),
            ir_id: placeholder_ir,
            def_digest: "__in_progress__".to_owned(),
        });
        env.by_name.insert(n.to_owned(), GoType::Interface(id));
        (id, placeholder_ir)
    });
    let mut methods: Vec<GoInterfaceMethod> = Vec::new();
    let mut type_terms: Vec<(bool, GoType)> = Vec::new();
    while !cursor.consume("}") {
        if cursor.consume(";") {
            continue;
        }
        // Check for type-set union element (`~T | ...` or `T | ...` where not followed by `(` or generic `[`)
        let is_generic_method_attempt = {
            let slice = cursor.tokens.as_slice();
            if slice.len() >= 3 && is_identifier(slice[0].text) && slice[1].text == "[" {
                let mut depth = 1usize;
                let mut pos = 2usize;
                while pos < slice.len() && depth > 0 {
                    match slice[pos].text {
                        "[" => depth += 1,
                        "]" => depth -= 1,
                        _ => {}
                    }
                    pos += 1;
                }
                slice.get(pos).is_some_and(|t| t.text == "(")
            } else {
                false
            }
        };
        let is_type_term = !is_generic_method_attempt
            && (cursor.peek().is_some_and(|t| t.text == "~")
                || !matches!(cursor.tokens.as_slice(), [id, lp, ..] if is_identifier(id.text) && lp.text == "("));
        if is_type_term {
            loop {
                let tilde = cursor.consume("~");
                let term_ty = parse_type_with_resolver(cursor, raw, by_name, state, env)?;
                type_terms.push((tilde, term_ty));
                if !cursor.consume("|") {
                    break;
                }
            }
            let _ = cursor.consume(";");
            continue;
        }
        let mtok = cursor.expect_identifier()?;
        if cursor.peek().is_some_and(|t| t.text == "[") {
            return Err(go1_error(
                file,
                mtok.span.clone(),
                "E-TYPE-GENERIC-METHOD-IFACE",
                "type_check",
                format!(
                    "interface method {:?} cannot declare type parameters (prohibited by Go 1.27 specification)",
                    mtok.text
                ),
            ));
        }
        let (params, results) =
            parse_func_type_sig_with_resolver(cursor, raw, by_name, state, env)?;
        if methods.iter().any(|m| m.name == mtok.text) {
            return Err(go1_error(
                file,
                mtok.span.clone(),
                "E-GO1-BIND",
                "bind",
                format!("duplicate interface method {:?}", mtok.text),
            ));
        }
        methods.push(GoInterfaceMethod {
            name: mtok.text.to_owned(),
            params,
            results,
        });
        let _ = cursor.consume(";");
    }
    if methods.is_empty() && type_terms.is_empty() && name.is_none() {
        return Ok(GoType::Interface(0));
    }
    methods.sort_by(|a, b| a.name.cmp(&b.name));
    let mut ir_methods = Vec::with_capacity(methods.len());
    for m in &methods {
        ir_methods.push(InterfaceMethodSig {
            name: m.name.clone(),
            params: m.params.iter().map(|p| env.intern_ir(p)).collect(),
            results: m.results.iter().map(|r| env.intern_ir(r)).collect(),
        });
    }
    let def_digest =
        digest_bytes(format!("go1.interface:{name:?}:{ir_methods:?}:{type_terms:?}").as_bytes());
    let nominal_id = name.map(|n| NominalId {
        profile: GO1_PROFILE.to_owned(),
        file: file.to_owned(),
        name: n.to_owned(),
        def_digest: def_digest.clone(),
    });
    if let Some((id, placeholder_ir)) = reserved {
        env.table.set_entry(
            placeholder_ir,
            TypeKind::Interface {
                nominal_id,
                methods: ir_methods,
            },
        );
        env.interfaces[id] = GoInterfaceDef {
            name: name.map(ToOwned::to_owned),
            decl_file: file.to_owned(),
            decl_span: iface_span,
            methods,
            type_terms,
            ir_id: placeholder_ir,
            def_digest,
        };
        return Ok(GoType::Interface(id));
    }
    let ir_id = env.table.intern(TypeKind::Interface {
        nominal_id,
        methods: ir_methods,
    });
    let id = env.interfaces.len();
    env.interfaces.push(GoInterfaceDef {
        name: name.map(ToOwned::to_owned),
        decl_file: file.to_owned(),
        decl_span: iface_span,
        methods,
        type_terms,
        ir_id,
        def_digest,
    });
    Ok(GoType::Interface(id))
}

fn parse_func_type_sig_with_resolver(
    cursor: &mut Cursor<'_>,
    raw: &[RawTypeDecl<'_>],
    by_name: &BTreeMap<&str, usize>,
    state: &mut [u8],
    env: &mut GoTypeEnv,
) -> Go1Result<(Vec<GoType>, Vec<GoType>)> {
    cursor.expect("(")?;
    let mut params = Vec::new();
    while !cursor.consume(")") {
        // Check if named param(s) `a, b T` or unnamed type `T`
        let is_named = {
            let mut probe = Cursor {
                tokens: cursor.tokens.clone(),
                file: cursor.file,
                source_len: cursor.source_len,
            };
            if let Some(first) = probe.peek() {
                if is_identifier(first.text)
                    && env.lookup_type(first.text).is_none()
                    && !by_name.contains_key(first.text)
                {
                    true
                } else if is_identifier(first.text) {
                    probe.tokens.next();
                    probe
                        .peek()
                        .is_some_and(|next| !matches!(next.text, "," | ")"))
                } else {
                    false
                }
            } else {
                false
            }
        };
        if is_named {
            let mut count = 1_usize;
            let _ = cursor.expect_identifier()?;
            while cursor.consume(",") {
                let _ = cursor.expect_identifier()?;
                count += 1;
            }
            let ty = parse_type_with_resolver(cursor, raw, by_name, state, env)?;
            for _ in 0..count {
                params.push(ty.clone());
            }
        } else {
            params.push(parse_type_with_resolver(cursor, raw, by_name, state, env)?);
        }
        if cursor.consume(")") {
            break;
        }
        cursor.expect(",")?;
    }
    let mut results = Vec::new();
    if cursor.consume("(") {
        while !cursor.consume(")") {
            let is_named = {
                let mut probe = Cursor {
                    tokens: cursor.tokens.clone(),
                    file: cursor.file,
                    source_len: cursor.source_len,
                };
                if let Some(first) = probe.peek() {
                    if is_identifier(first.text)
                        && env.lookup_type(first.text).is_none()
                        && !by_name.contains_key(first.text)
                    {
                        true
                    } else if is_identifier(first.text) {
                        probe.tokens.next();
                        probe
                            .peek()
                            .is_some_and(|next| !matches!(next.text, "," | ")"))
                    } else {
                        false
                    }
                } else {
                    false
                }
            };
            if is_named {
                let mut count = 1_usize;
                let _ = cursor.expect_identifier()?;
                while cursor.consume(",") {
                    let _ = cursor.expect_identifier()?;
                    count += 1;
                }
                let ty = parse_type_with_resolver(cursor, raw, by_name, state, env)?;
                for _ in 0..count {
                    results.push(ty.clone());
                }
            } else {
                results.push(parse_type_with_resolver(cursor, raw, by_name, state, env)?);
            }
            if cursor.consume(")") {
                break;
            }
            cursor.expect(",")?;
        }
    } else if cursor
        .peek()
        .is_some_and(|t| !matches!(t.text, ";" | "}" | ")" | "," | "{"))
    {
        results.push(parse_type_with_resolver(cursor, raw, by_name, state, env)?);
    }
    Ok((params, results))
}

// --- parse_named_struct_type_with_templates_fn ---
#[allow(clippy::too_many_arguments)]
fn parse_named_struct_type_with_templates(
    cursor: &mut Cursor<'_>,
    name: &str,
    file: &str,
    span: Range<usize>,
    raw: &[RawTypeDecl<'_>],
    by_name: &BTreeMap<&str, usize>,
    state: &mut [u8],
    env: &mut GoTypeEnv,
    templates: Option<&GenericTemplates<'_>>,
) -> Go1Result<GoType> {
    cursor.expect("struct")?;
    cursor.expect("{")?;
    // Reserve placeholder struct entry so self-referential pointer fields `next *Node` resolve cleanly
    let placeholder_ir = env.table.push_raw(TypeKind::Unit);
    let sid = env.structs.len();
    env.structs.push(GoStructDef {
        name: name.to_owned(),
        file: file.to_owned(),
        span: span.clone(),
        fields: Vec::new(),
        size: 0,
        align: 1,
        ir_id: placeholder_ir,
        def_digest: "__in_progress__".to_owned(),
    });
    let prev_binding = env.by_name.insert(name.to_owned(), GoType::Struct(sid));
    let mut fields = Vec::new();
    let mut ir_fields = Vec::new();
    let mut seen = BTreeSet::new();
    let mut offset = 0_u64;
    let mut max_align = 1_u64;

    while !cursor.consume("}") {
        if cursor.consume(";") {
            continue;
        }
        // Check embedded field: single type identifier followed by `;` or `}`
        let slice = cursor.tokens.as_slice();
        let is_embedded = match slice {
            [first, next, ..] if is_identifier(first.text) && matches!(next.text, ";" | "}") => {
                true
            }
            [first] if is_identifier(first.text) => true,
            _ => false,
        };
        if is_embedded {
            let emb_tok = cursor.expect_identifier()?;
            let emb_ty = resolve_type_name(emb_tok, file, raw, by_name, state, env)?;
            if matches!(emb_ty, GoType::Struct(id) if id == sid) {
                return Err(go1_error(
                    file,
                    emb_tok.span.clone(),
                    "E-TYPE-STRUCT-FIELD",
                    "type_check",
                    format!("invalid recursive type {:?}", name),
                ));
            }
            let emb_field_name = strip_pkg_mangle_prefix(emb_tok.text).to_owned();
            if !seen.insert(emb_field_name.clone()) {
                return Err(go1_error(
                    file,
                    emb_tok.span.clone(),
                    "E-TYPE-STRUCT-FIELD",
                    "type_check",
                    format!("duplicate embedded field {:?}", emb_field_name),
                ));
            }
            let (fsize, falign) = env.size_and_align(&emb_ty).unwrap_or((0, 1));
            offset = align_up(offset, falign);
            let byte_offset = offset;
            offset += fsize;
            max_align = max_align.max(falign);
            let fir = env.intern_ir(&emb_ty);
            ir_fields.push(StructFieldDef {
                name: emb_field_name.clone(),
                ty: fir,
                byte_offset,
                bitfield: None,
                embedded: true,
            });
            fields.push(GoStructField {
                name: emb_field_name,
                ty: emb_ty,
                embedded: true,
                byte_offset,
            });
            let _ = cursor.consume(";");
            continue;
        }

        let mut names = vec![cursor.expect_identifier()?];
        while cursor.consume(",") {
            names.push(cursor.expect_identifier()?);
        }
        let fty =
            parse_type_with_resolver_and_templates(cursor, raw, by_name, state, env, templates)?;
        // Reject direct by-value self-recursion `type S struct { x S }` while permitting `x *S` / `[]S`
        if matches!(fty, GoType::Struct(id) if id == sid) {
            return Err(go1_error(
                file,
                names[0].span.clone(),
                "E-TYPE-STRUCT-FIELD",
                "type_check",
                format!("invalid recursive type {:?}", name),
            ));
        }
        let (fsize, falign) = env.size_and_align(&fty).unwrap_or((0, 1));
        let fir = env.intern_ir(&fty);
        for ftok in names {
            if !seen.insert(ftok.text.to_owned()) {
                return Err(go1_error(
                    file,
                    ftok.span.clone(),
                    "E-TYPE-STRUCT-FIELD",
                    "type_check",
                    format!("duplicate struct field {:?}", ftok.text),
                ));
            }
            offset = align_up(offset, falign);
            let byte_offset = offset;
            offset += fsize;
            max_align = max_align.max(falign);
            ir_fields.push(StructFieldDef {
                name: ftok.text.to_owned(),
                ty: fir,
                byte_offset,
                bitfield: None,
                embedded: false,
            });
            fields.push(GoStructField {
                name: ftok.text.to_owned(),
                ty: fty.clone(),
                embedded: false,
                byte_offset,
            });
        }
        let _ = cursor.consume(";");
    }

    let size = if fields.is_empty() {
        0
    } else {
        align_up(offset, max_align)
    };
    if size > MAX_BY_VALUE_AGGREGATE_BYTES {
        let mut diag = go1_error(
            file,
            span,
            "E-IR-AGGREGATE-SIZE",
            "type_check",
            "struct exceeds the 16 MiB by-value aggregate limit",
        );
        diag.help = Box::new(vec![
            utiny_ir::v2::types::OVERSIZE_AGGREGATE_HELP.to_owned(),
        ]);
        return Err(diag);
    }
    let def_digest =
        digest_bytes(format!("go1.struct:{name}:{ir_fields:?}:{size}:{max_align}").as_bytes());
    env.table.set_entry(
        placeholder_ir,
        TypeKind::Struct {
            nominal_id: NominalId {
                profile: GO1_PROFILE.to_owned(),
                file: file.to_owned(),
                name: name.to_owned(),
                def_digest: def_digest.clone(),
            },
            fields: ir_fields,
            size,
            align: max_align,
            has_flex_array: false,
        },
    );
    env.structs[sid] = GoStructDef {
        name: name.to_owned(),
        file: file.to_owned(),
        span,
        fields,
        size,
        align: max_align,
        ir_id: placeholder_ir,
        def_digest,
    };
    if let Some(prev) = prev_binding {
        if name.starts_with("__anon_struct_") {
            env.by_name.insert(name.to_owned(), prev);
        }
    } else if name.starts_with("__anon_struct_") {
        env.by_name.remove(name);
    }
    Ok(GoType::Struct(sid))
}

fn parse_type_with_resolver(
    cursor: &mut Cursor<'_>,
    raw: &[RawTypeDecl<'_>],
    by_name: &BTreeMap<&str, usize>,
    state: &mut [u8],
    env: &mut GoTypeEnv,
) -> Go1Result<GoType> {
    parse_type_with_resolver_and_templates(cursor, raw, by_name, state, env, None)
}

// --- parse_type_with_resolver_and_templates_fn ---
fn parse_type_with_resolver_and_templates(
    cursor: &mut Cursor<'_>,
    raw: &[RawTypeDecl<'_>],
    by_name: &BTreeMap<&str, usize>,
    state: &mut [u8],
    env: &mut GoTypeEnv,
    templates: Option<&GenericTemplates<'_>>,
) -> Go1Result<GoType> {
    let Some(tok) = cursor.peek() else {
        return Err(cursor.error("expected Go type"));
    };
    if tok.text == "*" {
        cursor.tokens.next();
        let target =
            parse_type_with_resolver_and_templates(cursor, raw, by_name, state, env, templates)?;
        let ptr = GoType::Pointer(Box::new(target));
        env.intern_ir(&ptr);
        return Ok(ptr);
    }
    if tok.text == "[" {
        let open_span = tok.span.clone();
        cursor.tokens.next();
        if cursor.consume("]") {
            let elem = parse_type_with_resolver_and_templates(
                cursor, raw, by_name, state, env, templates,
            )?;
            let slice = GoType::Slice(Box::new(elem));
            env.intern_ir(&slice);
            return Ok(slice);
        }
        let len_tok = cursor
            .tokens
            .next()
            .ok_or_else(|| cursor.error("expected array length"))?;
        let len = parse_go_array_len(len_tok, cursor.file)?;
        cursor.expect("]")?;
        let elem =
            parse_type_with_resolver_and_templates(cursor, raw, by_name, state, env, templates)?;
        let arr = GoType::Array(Box::new(elem), len);
        let (sz, _) = env.size_and_align(&arr).ok_or_else(|| {
            go1_error(
                cursor.file,
                open_span.clone(),
                "E-IR-AGGREGATE-SIZE",
                "type_check",
                "array size overflow",
            )
        })?;
        if sz > MAX_BY_VALUE_AGGREGATE_BYTES {
            let mut diag = go1_error(
                cursor.file,
                open_span,
                "E-IR-AGGREGATE-SIZE",
                "type_check",
                "fixed array exceeds the 16 MiB aggregate limit",
            );
            diag.help = Box::new(vec![
                utiny_ir::v2::types::OVERSIZE_AGGREGATE_HELP.to_owned(),
            ]);
            return Err(diag);
        }
        env.intern_ir(&arr);
        return Ok(arr);
    }
    if tok.text == "struct" {
        let name = format!("__anon_struct_{}", env.structs.len());
        return parse_named_struct_type_with_templates(
            cursor,
            &name,
            cursor.file,
            tok.span.clone(),
            raw,
            by_name,
            state,
            env,
            templates,
        );
    }
    if tok.text == "interface" {
        return parse_interface_type(cursor, None, cursor.file, raw, by_name, state, env);
    }
    if tok.text == "map" {
        let mspan = tok.span.clone();
        cursor.tokens.next();
        cursor.expect("[")?;
        let key =
            parse_type_with_resolver_and_templates(cursor, raw, by_name, state, env, templates)?;
        cursor.expect("]")?;
        if !env.is_comparable(&key) {
            return Err(go1_error(
                cursor.file,
                mspan,
                "E-TYPE-MAP-KEY",
                "type_check",
                format!(
                    "invalid map key type {} (not comparable)",
                    env.display_name(&key)
                ),
            ));
        }
        let val =
            parse_type_with_resolver_and_templates(cursor, raw, by_name, state, env, templates)?;
        let mt = GoType::Map(Box::new(key), Box::new(val));
        env.intern_ir(&mt);
        return Ok(mt);
    }
    if tok.text == "func" {
        cursor.tokens.next();
        let (params, results) =
            parse_func_type_sig_with_resolver(cursor, raw, by_name, state, env)?;
        let ft = GoType::Func { params, results };
        env.intern_ir(&ft);
        return Ok(ft);
    }
    if tok.text == "chan" {
        cursor.tokens.next();
        let dir = if cursor.consume("<-") {
            ChanDir::SendOnly
        } else {
            ChanDir::Both
        };
        let elem =
            parse_type_with_resolver_and_templates(cursor, raw, by_name, state, env, templates)?;
        let ct = GoType::Chan(Box::new(elem), dir);
        env.intern_ir(&ct);
        return Ok(ct);
    }
    if tok.text == "<-" {
        cursor.tokens.next();
        cursor.expect("chan")?;
        let elem =
            parse_type_with_resolver_and_templates(cursor, raw, by_name, state, env, templates)?;
        let ct = GoType::Chan(Box::new(elem), ChanDir::RecvOnly);
        env.intern_ir(&ct);
        return Ok(ct);
    }
    if let Some(ty) = GoType::from_builtin_name(tok.text) {
        cursor.tokens.next();
        return Ok(ty);
    }
    if is_identifier(tok.text) {
        let id_tok = cursor.tokens.next().unwrap();
        if let Some(tpls) = templates {
            if let Some(tpl) = tpls.types.get(id_tok.text) {
                if cursor.consume("[") {
                    let mut type_args = Vec::new();
                    while !cursor.consume("]") {
                        type_args.push(parse_type_with_resolver_and_templates(
                            cursor, raw, by_name, state, env, templates,
                        )?);
                        if cursor.consume("]") {
                            break;
                        }
                        cursor.expect(",")?;
                    }
                    if type_args.len() != tpl.type_params.len() {
                        return Err(go1_error(
                            cursor.file,
                            id_tok.span.clone(),
                            "E-TYPE-GENERIC-ARITY",
                            "type_check",
                            format!(
                                "generic type {} expects {} type arguments, found {}",
                                id_tok.text,
                                tpl.type_params.len(),
                                type_args.len()
                            ),
                        ));
                    }
                    for (arg, param) in type_args.iter().zip(&tpl.type_params) {
                        env.check_generic_constraint_with_templates(
                            arg,
                            &param.constraint,
                            Some(tpls),
                            cursor.file,
                            id_tok.span.clone(),
                        )?;
                    }
                    let mangled = format!(
                        "{}${}",
                        id_tok.text,
                        type_args
                            .iter()
                            .map(|t| env.display_name(t))
                            .collect::<Vec<_>>()
                            .join("$")
                    );
                    if let Some(existing) = env.instantiated_types.get(&mangled).cloned() {
                        return Ok(existing);
                    }
                    let mut saved = Vec::new();
                    for (param, arg) in tpl.type_params.iter().zip(&type_args) {
                        let prev = env.by_name.insert(param.name.clone(), arg.clone());
                        saved.push((param.name.clone(), prev));
                    }
                    let concrete = instantiate_generic_type_struct_with_templates(
                        &mangled,
                        tpl,
                        env,
                        Some(tpls),
                    );
                    for (pname, prev) in saved {
                        if let Some(p) = prev {
                            env.by_name.insert(pname, p);
                        } else {
                            env.by_name.remove(&pname);
                        }
                    }
                    let concrete = concrete?;
                    env.instantiated_types.insert(mangled, concrete.clone());
                    return Ok(concrete);
                }
            }
        }
        return resolve_type_name(id_tok, cursor.file, raw, by_name, state, env);
    }
    cursor.expect_type(env)
}

fn resolve_type_name(
    tok: &Token<'_>,
    file: &str,
    raw: &[RawTypeDecl<'_>],
    by_name: &BTreeMap<&str, usize>,
    state: &mut [u8],
    env: &mut GoTypeEnv,
) -> Go1Result<GoType> {
    if let Some(ty) = env.lookup_type(tok.text) {
        return Ok(ty);
    }
    if let Some(&idx) = by_name.get(tok.text) {
        return resolve_one_type(idx, raw, by_name, state, env);
    }
    Err(go1_error(
        file,
        tok.span.clone(),
        "E-GO1-BIND",
        "bind",
        format!("unknown type {:?}", tok.text),
    ))
}

pub(crate) fn parse_go_array_len(tok: &Token<'_>, file: &str) -> Go1Result<u64> {
    let clean: String = tok.text.chars().filter(|&c| c != '_').collect();
    clean.parse::<u64>().map_err(|_| {
        go1_error(
            file,
            tok.span.clone(),
            "E-TYPE-ARRAY-LENGTH",
            "type_check",
            format!("invalid array length {:?}", tok.text),
        )
    })
}

pub(crate) fn align_up(offset: u64, align: u64) -> u64 {
    if align <= 1 {
        return offset;
    }
    let rem = offset % align;
    if rem == 0 {
        offset
    } else {
        offset + (align - rem)
    }
}

struct RawFuncTokens<'a> {
    file: &'a str,
    file_bytes: &'a [u8],
    all_tokens: &'a [Token<'a>],
}

// --- resolve_promoted_struct_field_path ---
impl GoTypeEnv {
    /// Resolves a promoted embedded struct field path `[(struct_id, field_idx), ...]` for Go 1.27 struct literal keys.
    pub(crate) fn resolve_promoted_struct_field_path(
        &self,
        root_sid: usize,
        key: &str,
    ) -> Result<Option<Vec<(usize, usize)>>, &'static str> {
        let mut queue: VecDeque<(usize, Vec<(usize, usize)>)> = VecDeque::new();
        queue.push_back((root_sid, Vec::new()));
        let mut visited: BTreeSet<usize> = BTreeSet::new();
        let mut found_depth: Option<usize> = None;
        let mut matches: Vec<Vec<(usize, usize)>> = Vec::new();
        while let Some((sid, path)) = queue.pop_front() {
            let depth = path.len();
            if let Some(fd) = found_depth {
                if depth > fd {
                    break;
                }
            }
            if !visited.insert(sid) {
                continue;
            }
            let sdef = &self.structs[sid];
            for (idx, field) in sdef.fields.iter().enumerate() {
                if field.name == key {
                    let mut p = path.clone();
                    p.push((sid, idx));
                    found_depth = Some(depth);
                    matches.push(p);
                }
            }
            if found_depth.is_none() {
                for (idx, field) in sdef.fields.iter().enumerate() {
                    if !field.embedded {
                        continue;
                    }
                    let inner_sid = match self.underlying(&field.ty) {
                        GoType::Struct(id) => Some(*id),
                        GoType::Pointer(inner) => match self.underlying(inner) {
                            GoType::Struct(id) => Some(*id),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some(sub_id) = inner_sid {
                        let mut p = path.clone();
                        p.push((sid, idx));
                        queue.push_back((sub_id, p));
                    }
                }
            }
        }
        match matches.len() {
            0 => Ok(None),
            1 => Ok(Some(matches.remove(0))),
            _ => Err("ambiguous promoted field"),
        }
    }

    #[allow(dead_code)]
    pub(crate) fn check_generic_constraint(
        &mut self,
        arg_ty: &GoType,
        constraint: &str,
        file: &str,
        span: Range<usize>,
    ) -> Go1Result<()> {
        self.check_generic_constraint_with_templates(arg_ty, constraint, None, file, span)
    }

    pub(crate) fn check_generic_constraint_with_templates(
        &mut self,
        arg_ty: &GoType,
        constraint: &str,
        templates: Option<&GenericTemplates<'_>>,
        file: &str,
        span: Range<usize>,
    ) -> Go1Result<()> {
        // Go 1.26: parameterized / self-referential generic interface constraint like `Adder[A]`
        if let Some(lb) = constraint.find('[') {
            if constraint.ends_with(']') {
                let base_name = constraint[..lb].trim();
                let args_str = &constraint[lb + 1..constraint.len() - 1];
                if let Some(tpls) = templates {
                    if let Some(tpl) = tpls.types.get(base_name) {
                        let mut resolved_args = Vec::new();
                        for piece in args_str.split(',') {
                            let piece = piece.trim();
                            if let Some(t) = self.lookup_type(piece) {
                                resolved_args.push(t);
                            } else {
                                return Err(go1_error(
                                    file,
                                    span,
                                    "E-TYPE-GENERIC-CONSTRAINT",
                                    "type_check",
                                    format!("unknown type {piece:?} in constraint {constraint}"),
                                ));
                            }
                        }
                        if resolved_args.len() != tpl.type_params.len() {
                            return Err(go1_error(
                                file,
                                span,
                                "E-TYPE-GENERIC-ARITY",
                                "type_check",
                                format!("constraint {constraint} has wrong type argument count"),
                            ));
                        }
                        let mangled = format!(
                            "{base_name}${}",
                            resolved_args
                                .iter()
                                .map(|t| self.display_name(t))
                                .collect::<Vec<_>>()
                                .join("$")
                        );
                        let iface_ty =
                            if let Some(ex) = self.instantiated_types.get(&mangled).cloned() {
                                ex
                            } else {
                                let mut saved = Vec::new();
                                for (tp, arg) in tpl.type_params.iter().zip(&resolved_args) {
                                    let prev = self.by_name.insert(tp.name.clone(), arg.clone());
                                    saved.push((tp.name.clone(), prev));
                                }
                                let built = instantiate_generic_type_struct_with_templates(
                                    &mangled,
                                    tpl,
                                    self,
                                    Some(tpls),
                                );
                                for (pname, prev) in saved {
                                    if let Some(p) = prev {
                                        self.by_name.insert(pname, p);
                                    } else {
                                        self.by_name.remove(&pname);
                                    }
                                }
                                let built = built?;
                                self.instantiated_types.insert(mangled, built.clone());
                                built
                            };
                        if let GoType::Interface(iid) = iface_ty {
                            if !self.interfaces[iid].type_terms.is_empty()
                                && !self.matches_interface_type_terms(iid, arg_ty, 0)
                            {
                                return Err(go1_error(
                                    file,
                                    span,
                                    "E-TYPE-GENERIC-CONSTRAINT",
                                    "type_check",
                                    format!(
                                        "type {} does not satisfy constraint {constraint}",
                                        self.display_name(arg_ty)
                                    ),
                                ));
                            }
                            if !self.interfaces[iid].methods.is_empty() {
                                self.check_interface_impl(iid, arg_ty, file, span.clone())
                                    .map_err(|mut err| {
                                        err.code = "E-TYPE-GENERIC-CONSTRAINT".to_owned();
                                        err
                                    })?;
                            }
                            return Ok(());
                        }
                    }
                }
            }
        }
        if constraint == "any" {
            return Ok(());
        }
        if constraint == "comparable" {
            if self.is_comparable(arg_ty) {
                return Ok(());
            }
            return Err(go1_error(
                file,
                span,
                "E-TYPE-GENERIC-CONSTRAINT",
                "type_check",
                format!(
                    "type {} does not satisfy comparable constraint",
                    self.display_name(arg_ty)
                ),
            ));
        }
        if constraint.contains('|') || constraint.starts_with('~') || constraint.starts_with('[') {
            let mut matched = false;
            for raw_term in constraint.split('|') {
                let (tilde, name) = if let Some(rest) = raw_term.strip_prefix('~') {
                    (true, rest.trim())
                } else {
                    (false, raw_term.trim())
                };
                let term_opt = if let Some(rest) = name.strip_prefix('[') {
                    if let Some(rb) = rest.find(']') {
                        let len_s = rest[..rb].trim();
                        let elem_s = rest[rb + 1..].trim();
                        if len_s.is_empty() {
                            self.lookup_type(elem_s).map(|e| GoType::Slice(Box::new(e)))
                        } else if let Ok(n) = len_s.parse::<u64>() {
                            self.lookup_type(elem_s)
                                .map(|e| GoType::Array(Box::new(e), n))
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                } else {
                    self.lookup_type(name)
                };
                if let Some(term_ty) = term_opt {
                    let ok = if tilde {
                        self.underlying(arg_ty) == self.underlying(&term_ty)
                    } else {
                        arg_ty == &term_ty
                    };
                    if ok {
                        matched = true;
                        break;
                    }
                }
            }
            if matched {
                return Ok(());
            }
            return Err(go1_error(
                file,
                span,
                "E-TYPE-GENERIC-CONSTRAINT",
                "type_check",
                format!(
                    "type {} does not satisfy constraint {constraint}",
                    self.display_name(arg_ty)
                ),
            ));
        }
        let Some(GoType::Interface(iid)) = self.lookup_type(constraint) else {
            return Err(go1_error(
                file,
                span,
                "E-TYPE-GENERIC-CONSTRAINT",
                "type_check",
                format!("unknown generic constraint {constraint:?}"),
            ));
        };
        if !self.interfaces[iid].type_terms.is_empty()
            && !self.matches_interface_type_terms(iid, arg_ty, 0)
        {
            return Err(go1_error(
                file,
                span,
                "E-TYPE-GENERIC-CONSTRAINT",
                "type_check",
                format!(
                    "type {} does not satisfy constraint {constraint}",
                    self.display_name(arg_ty)
                ),
            ));
        }
        if !self.interfaces[iid].methods.is_empty() {
            self.check_interface_impl(iid, arg_ty, file, span.clone())
                .map_err(|mut err| {
                    err.code = "E-TYPE-GENERIC-CONSTRAINT".to_owned();
                    err
                })?;
        }
        Ok(())
    }
}

// --- resolve_selector ---
impl GoTypeEnv {
    /// Breadth-first Go selector resolution supporting anonymous embedded struct fields.
    /// Returns the sequence of `(struct_id, field_idx)` hops and the leaf field type.
    pub(crate) fn resolve_selector(
        &self,
        root_sid: usize,
        field_name: &str,
        file: &str,
        span: Range<usize>,
    ) -> Go1Result<(Vec<(usize, usize)>, GoType)> {
        type SelectorPath = Vec<(usize, usize)>;
        let mut queue: VecDeque<(usize, SelectorPath, usize)> = VecDeque::new();
        queue.push_back((root_sid, Vec::new(), 0));
        let mut found_depth: Option<usize> = None;
        let mut matches: Vec<(SelectorPath, GoType)> = Vec::new();

        while let Some((sid, path, depth)) = queue.pop_front() {
            if found_depth.is_some_and(|d| depth > d) {
                break;
            }
            let sdef = &self.structs[sid];
            for (fidx, f) in sdef.fields.iter().enumerate() {
                if f.name == field_name {
                    found_depth = Some(depth);
                    let mut p = path.clone();
                    p.push((sid, fidx));
                    matches.push((p, f.ty.clone()));
                }
            }
            if found_depth.is_none() {
                for (fidx, f) in sdef.fields.iter().enumerate() {
                    if f.embedded {
                        if let GoType::Struct(emb_sid) = *self.underlying(&f.ty) {
                            let mut p = path.clone();
                            p.push((sid, fidx));
                            queue.push_back((emb_sid, p, depth + 1));
                        }
                    }
                }
            }
        }

        match matches.len() {
            0 => Err(go1_error(
                file,
                span,
                "E-TYPE-UNKNOWN-FIELD",
                "type_check",
                format!(
                    "type {} has no field {field_name}",
                    self.structs[root_sid].name
                ),
            )),
            1 => Ok(matches.into_iter().next().unwrap()),
            _ => Err(go1_error(
                file,
                span,
                "E-TYPE-STRUCT-FIELD",
                "type_check",
                format!(
                    "ambiguous selector {field_name} on embedded struct {}",
                    self.structs[root_sid].name
                ),
            )),
        }
    }
}

impl GoType {
    pub(crate) fn from_builtin_name(name: &str) -> Option<Self> {
        Some(match name {
            "bool" => Self::Bool,
            "int" => Self::Int,
            "uint" => Self::Uint,
            "uintptr" => Self::Uintptr,
            "int8" => Self::Int8,
            "int16" => Self::Int16,
            "int32" | "rune" => Self::Int32,
            "int64" => Self::Int64,
            "uint8" | "byte" => Self::Uint8,
            "uint16" => Self::Uint16,
            "uint32" => Self::Uint32,
            "uint64" => Self::Uint64,
            "float32" => Self::Float32,
            "float64" => Self::Float64,
            "complex64" => Self::Complex64,
            "complex128" => Self::Complex128,
            "string" => Self::String,
            _ => return None,
        })
    }

    pub(crate) fn int_info(&self) -> Option<(IntWidth, bool)> {
        Some(match self {
            Self::Int8 => (IntWidth::I8, true),
            Self::Uint8 => (IntWidth::I8, false),
            Self::Int16 => (IntWidth::I16, true),
            Self::Uint16 => (IntWidth::I16, false),
            Self::Int32 => (IntWidth::I32, true),
            Self::Uint32 => (IntWidth::I32, false),
            Self::Int | Self::Int64 => (IntWidth::I64, true),
            Self::Uint | Self::Uintptr | Self::Uint64 => (IntWidth::I64, false),
            _ => return None,
        })
    }

    pub(crate) fn is_integer(&self) -> bool {
        self.int_info().is_some()
    }

    pub(crate) fn is_float(&self) -> bool {
        matches!(self, Self::Float32 | Self::Float64)
    }

    pub(crate) fn is_complex(&self) -> bool {
        matches!(self, Self::Complex64 | Self::Complex128)
    }

    pub(crate) fn is_numeric(&self) -> bool {
        self.is_integer() || self.is_float() || self.is_complex()
    }

    pub(crate) fn is_poisoned(&self) -> bool {
        matches!(self, Self::Error)
    }

    pub(crate) fn complex_component(&self) -> Option<GoType> {
        match self {
            Self::Complex64 => Some(Self::Float32),
            Self::Complex128 => Some(Self::Float64),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum ConstValue {
    Bool(bool),
    Int(BigInt),
    Rune(BigInt),
    Float(ExactFloat),
    Complex(ExactFloat, ExactFloat),
    Str(Vec<u8>),
    Nil,
}

impl ConstValue {
    pub(crate) fn default_go_type(&self) -> GoType {
        match self {
            Self::Bool(_) => GoType::Bool,
            Self::Int(_) => GoType::Int,
            Self::Rune(_) => GoType::Int32,
            Self::Float(_) => GoType::Float64,
            Self::Complex(_, _) => GoType::Complex128,
            Self::Str(_) => GoType::String,
            Self::Nil => GoType::Unit,
        }
    }

    pub(crate) fn rank(&self) -> u8 {
        match self {
            Self::Bool(_) | Self::Str(_) | Self::Nil => 0,
            Self::Int(_) => 1,
            Self::Rune(_) => 2,
            Self::Float(_) => 3,
            Self::Complex(_, _) => 4,
        }
    }

    pub(crate) fn as_exact_float(&self) -> Option<ExactFloat> {
        match self {
            Self::Int(i) | Self::Rune(i) => Some(ExactFloat::from_bigint(i)),
            Self::Float(f) => Some(f.clone()),
            Self::Complex(re, im) if im.is_zero() => Some(re.clone()),
            _ => None,
        }
    }

    pub(crate) fn as_exact_complex(&self) -> Option<(ExactFloat, ExactFloat)> {
        match self {
            Self::Int(i) | Self::Rune(i) => {
                Some((ExactFloat::from_bigint(i), ExactFloat::zero(false)))
            }
            Self::Float(f) => Some((f.clone(), ExactFloat::zero(false))),
            Self::Complex(re, im) => Some((re.clone(), im.clone())),
            _ => None,
        }
    }

    pub(crate) fn as_exact_bigint(&self) -> Option<BigInt> {
        match self {
            Self::Int(i) | Self::Rune(i) => Some(i.clone()),
            Self::Float(f) => f.to_exact_bigint(),
            Self::Complex(re, im) if im.is_zero() => re.to_exact_bigint(),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ConstDef {
    pub(crate) ty: Option<GoType>,
    pub(crate) value: ConstValue,
    pub(crate) file: String,
    pub(crate) span: Range<usize>,
}

pub fn compile_project(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
) -> Go1Result<Option<ProgramIrV2>> {
    compile_with_cache(files, target, snapshot_id, require_entry, None, None, None)
}

pub fn analyze_project(files: &[CapturedFile], facts: &mut AnalysisFacts) -> Go1Result<()> {
    compile_with_cache(files, "", "", false, Some(facts), None, None).map(|_| ())
}

pub fn compile_with_cache(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
    facts: Option<&mut AnalysisFacts>,
    cache: Option<&mut dyn LexCache>,
    body_cache: Option<&mut dyn BodyCacheV2>,
) -> Go1Result<Option<ProgramIrV2>> {
    let (prog, bag) = compile_with_cache_bag_inner(
        files,
        target,
        snapshot_id,
        require_entry,
        facts,
        cache,
        body_cache,
        false,
        GoStandardMode::Go1_22,
        DiagnosticLimits::default(),
        false,
    );
    if let Some(err) = bag.items().iter().find(|d| d.is_error()).cloned() {
        return Err(Box::new(err));
    }
    Ok(prog)
}

pub fn compile_merged_workspace(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
    facts: Option<&mut AnalysisFacts>,
) -> Go1Result<Option<ProgramIrV2>> {
    compile_merged_workspace_with_cache(
        files,
        target,
        snapshot_id,
        require_entry,
        facts,
        None,
        None,
    )
}

// --- restore_tokens_fn ---
fn restore_tokens(source: &str, spans: TokenSpans) -> Vec<Token<'_>> {
    spans
        .into_iter()
        .map(|(start, end)| {
            let span = start..end;
            let text = if span.is_empty() {
                ";"
            } else {
                &source[span.clone()]
            };
            Token {
                text,
                span,
                ends_line: false,
            }
        })
        .collect()
}

pub(crate) fn tokenize_bag<'a>(
    source: &'a str,
    file: &str,
    bag: &mut DiagnosticBag,
    recovery_steps: &mut usize,
) -> Vec<Token<'a>> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        let start = index;
        let rest = &source[start..];
        let b = bytes[start];
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            if b == b'\n' {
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
                bag.push_boxed(go1_error(
                    file,
                    start..source.len(),
                    "E-GO1-SYNTAX",
                    "parse",
                    "unterminated block comment",
                ));
                break;
            };
            if let Some(off) = comment[..end].find('\n') {
                insert_semicolon(&mut tokens, start + 2 + off);
            }
            index += end + 4;
            continue;
        }

        let ends_line = if b == b'\'' {
            index += 1;
            while index < bytes.len() {
                if bytes[index] == b'\\' && index + 1 < bytes.len() {
                    index += 2;
                    continue;
                }
                if bytes[index] == b'\'' {
                    index += 1;
                    break;
                }
                index += 1;
            }
            true
        } else if b == b'"' {
            index += 1;
            let mut closed = false;
            while index < bytes.len() {
                if bytes[index] == b'\\' && index + 1 < bytes.len() {
                    index += 2;
                    continue;
                }
                if bytes[index] == b'"' {
                    index += 1;
                    closed = true;
                    break;
                }
                if bytes[index] == b'\n' {
                    break;
                }
                index += 1;
            }
            if !closed {
                bag.push_boxed(go1_error(
                    file,
                    start..index,
                    "E-GO1-SYNTAX",
                    "parse",
                    "unterminated string literal",
                ));
                if *recovery_steps == 0 {
                    break;
                }
                *recovery_steps -= 1;
                continue;
            }
            true
        } else if b == b'`' {
            index += 1;
            let mut closed = false;
            while index < bytes.len() {
                if bytes[index] == b'`' {
                    index += 1;
                    closed = true;
                    break;
                }
                index += 1;
            }
            if !closed {
                bag.push_boxed(go1_error(
                    file,
                    start..source.len(),
                    "E-GO1-SYNTAX",
                    "parse",
                    "unterminated raw string literal",
                ));
                break;
            }
            true
        } else if starts_identifier(b) {
            index += 1;
            while bytes
                .get(index)
                .is_some_and(|n| n.is_ascii_alphanumeric() || *n == b'_')
            {
                index += 1;
            }
            let word = &source[start..index];
            !is_keyword(word) || matches!(word, "break" | "continue" | "fallthrough" | "return")
        } else if b.is_ascii_digit()
            || (b == b'.' && bytes.get(start + 1).is_some_and(u8::is_ascii_digit))
        {
            let is_hex = rest.starts_with("0x") || rest.starts_with("0X");
            if is_hex
                || rest.starts_with("0b")
                || rest.starts_with("0B")
                || rest.starts_with("0o")
                || rest.starts_with("0O")
            {
                index += 2;
            }
            while index < bytes.len() {
                let c = bytes[index];
                if c.is_ascii_alphanumeric() || c == b'_' || c == b'.' {
                    if matches!(c, b'e' | b'E')
                        && !is_hex
                        && bytes
                            .get(index + 1)
                            .is_some_and(|n| matches!(n, b'+' | b'-'))
                    {
                        index += 2;
                        continue;
                    }
                    if matches!(c, b'p' | b'P')
                        && is_hex
                        && bytes
                            .get(index + 1)
                            .is_some_and(|n| matches!(n, b'+' | b'-'))
                    {
                        index += 2;
                        continue;
                    }
                    index += 1;
                } else {
                    break;
                }
            }
            true
        } else if let Some(op) = [
            "&^=", "<<=", ">>=", "...", ":=", "&^", "<-", "<=", ">=", "==", "!=", "&&", "||", "<<",
            ">>", "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=",
        ]
        .into_iter()
        .find(|op| rest.starts_with(op))
        {
            index += op.len();
            matches!(op, "++" | "--")
        } else if b"(){}[];=+-*/%!<>.,:&|^~".contains(&b) {
            index += 1;
            matches!(b, b')' | b']' | b'}')
        } else {
            let ch = rest.chars().next().expect("non-empty");
            bag.push_boxed(go1_error(
                file,
                start..start + ch.len_utf8(),
                "E-GO1-SYNTAX",
                "parse",
                format!("unexpected character {ch:?}"),
            ));
            index += ch.len_utf8();
            if *recovery_steps == 0 {
                break;
            }
            *recovery_steps -= 1;
            continue;
        };

        tokens.push(Token {
            text: &source[start..index],
            span: start..index,
            ends_line,
        });
    }
    insert_semicolon(&mut tokens, source.len());
    tokens
}

// --- sync_go_top_level_fn ---
fn sync_go_top_level(cursor: &mut Cursor<'_>, prev_len: usize, recovery_steps: &mut usize) -> bool {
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

fn resolve_type_declarations_bag(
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

fn cached_v2_valid_for_env(cached: &CachedBodyV2, env: &GoTypeEnv) -> bool {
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

struct RawTypeDecl<'a> {
    file: &'a str,
    name: &'a Token<'a>,
    is_alias: bool,
    rhs_tokens: &'a [Token<'a>],
}

fn parse_raw_type_decl<'a>(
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

fn parse_single_raw_type_spec<'a>(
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

// --- synthesize_method_wrapper ---
impl GoTypeEnv {
    fn synthesize_method_wrapper(
        &mut self,
        concrete: &GoType,
        embed_path: &[(usize, usize)],
        info: &MethodSigInfo,
    ) -> usize {
        let concrete_ir = self.intern_ir(concrete);
        let mut params = vec![concrete_ir];
        for p in &info.params {
            params.push(self.intern_ir(p));
        }
        let results: Vec<TypeId> = info.results.iter().map(|r| self.intern_ir(r)).collect();
        let mut insts = Vec::new();
        insts.push(InstructionV2::LoadLocal(0));
        if matches!(concrete, GoType::Pointer(_)) && !info.is_ptr_recv {
            insts.push(InstructionV2::LoadPtrAt {
                ptr_ty: concrete_ir,
                volatile: false,
                atomic: false,
                source: SourceSpan {
                    file: "main.go".to_owned(),
                    start: 0,
                    end: 0,
                },
            });
        }
        for &(sid, fidx) in embed_path {
            let sir = self.structs[sid].ir_id;
            insts.push(InstructionV2::ProjectField {
                ty: sir,
                field_idx: fidx,
            });
        }
        for i in 0..info.params.len() {
            insts.push(InstructionV2::LoadLocal(i + 1));
        }
        insts.push(InstructionV2::CallDirect {
            function: info.fn_index,
        });
        let name = format!(
            "__wrap${}${}${}",
            self.display_name(concrete),
            info.canonical_name,
            self.extra_functions.len()
        );
        self.alloc_extra_fn(FunctionIrV2 {
            name,
            params,
            results: results.clone(),
            entry: 0,
            blocks: vec![BlockIrV2 {
                instructions: insts,
                terminator: TerminatorV2::Return {
                    count: results.len(),
                },
            }],
        })
    }

    /// Precomputes ITables for all (non-empty interface, concrete type) pairs that satisfy the interface.
    pub(crate) fn precompute_all_itables(&mut self) {
        let iface_ids: Vec<usize> = self
            .interfaces
            .iter()
            .enumerate()
            .filter(|(_, d)| !d.methods.is_empty())
            .map(|(i, _)| i)
            .collect();
        let mut candidates: Vec<GoType> = Vec::new();
        for ty in self.by_name.values() {
            if !matches!(self.underlying(ty), GoType::Interface(_)) {
                candidates.push(ty.clone());
                candidates.push(GoType::Pointer(Box::new(ty.clone())));
            }
        }
        for iid in iface_ids {
            for cand in &candidates {
                let _ = self.check_interface_impl(iid, cand, "main.go", 0..0);
            }
        }
    }

    pub(crate) fn lookup_type(&self, name: &str) -> Option<GoType> {
        GoType::from_builtin_name(name).or_else(|| self.by_name.get(name).cloned())
    }

    pub(crate) fn display_name(&self, ty: &GoType) -> String {
        match ty {
            GoType::Unit => "unit".to_owned(),
            GoType::Bool => "bool".to_owned(),
            GoType::Int => "int".to_owned(),
            GoType::Uint => "uint".to_owned(),
            GoType::Uintptr => "uintptr".to_owned(),
            GoType::Int8 => "int8".to_owned(),
            GoType::Int16 => "int16".to_owned(),
            GoType::Int32 => "int32".to_owned(),
            GoType::Int64 => "int64".to_owned(),
            GoType::Uint8 => "uint8".to_owned(),
            GoType::Uint16 => "uint16".to_owned(),
            GoType::Uint32 => "uint32".to_owned(),
            GoType::Uint64 => "uint64".to_owned(),
            GoType::Float32 => "float32".to_owned(),
            GoType::Float64 => "float64".to_owned(),
            GoType::Complex64 => "complex64".to_owned(),
            GoType::Complex128 => "complex128".to_owned(),
            GoType::String => "string".to_owned(),
            GoType::Pointer(elem) => format!("*{}", self.display_name(elem)),
            GoType::Slice(elem) => format!("[]{}", self.display_name(elem)),
            GoType::Array(elem, len) => format!("[{len}]{}", self.display_name(elem)),
            GoType::Map(k, v) => {
                format!("map[{}]{}", self.display_name(k), self.display_name(v))
            }
            GoType::Func { params, results } => {
                let ps: Vec<_> = params.iter().map(|p| self.display_name(p)).collect();
                let rs: Vec<_> = results.iter().map(|r| self.display_name(r)).collect();
                if rs.is_empty() {
                    format!("func({})", ps.join(", "))
                } else if rs.len() == 1 {
                    format!("func({}) {}", ps.join(", "), rs[0])
                } else {
                    format!("func({}) ({})", ps.join(", "), rs.join(", "))
                }
            }
            GoType::Interface(id) => self.interfaces[*id]
                .name
                .clone()
                .unwrap_or_else(|| "interface{}".to_owned()),
            GoType::Chan(elem, dir) => match dir {
                ChanDir::Both => format!("chan {}", self.display_name(elem)),
                ChanDir::SendOnly => format!("chan<- {}", self.display_name(elem)),
                ChanDir::RecvOnly => format!("<-chan {}", self.display_name(elem)),
            },
            GoType::Struct(id) => self.structs[*id].name.clone(),
            GoType::Named(id) => self.named[*id].name.clone(),
            GoType::Error => "<error>".to_owned(),
        }
    }

    pub(crate) fn underlying<'a>(&'a self, mut ty: &'a GoType) -> &'a GoType {
        while let GoType::Named(id) = ty {
            ty = &self.named[*id].underlying;
        }
        ty
    }

    pub(crate) fn intern_ir(&mut self, ty: &GoType) -> TypeId {
        match ty {
            GoType::Unit => self.table.unit_id(),
            GoType::Bool => self.table.bool_id(),
            GoType::Int | GoType::Int64 => self.table.i64_id(),
            GoType::Uint | GoType::Uintptr | GoType::Uint64 => self.table.u64_id(),
            GoType::Int8 => self.table.i8_id(),
            GoType::Int16 => self.table.i16_id(),
            GoType::Int32 => self.table.i32_id(),
            GoType::Uint8 => self.table.u8_id(),
            GoType::Uint16 => self.table.u16_id(),
            GoType::Uint32 => self.table.u32_id(),
            GoType::Float32 => self.table.f32_id(),
            GoType::Float64 => self.table.f64_id(),
            GoType::Complex64 => self.table.complex64_id(),
            GoType::Complex128 => self.table.complex128_id(),
            GoType::String => self.table.string_id(),
            GoType::Pointer(elem) => {
                let eid = self.intern_ir(elem);
                self.table.intern(TypeKind::Pointer {
                    target: eid,
                    qualifiers: Qualifiers::default(),
                    allow_arithmetic: false,
                })
            }
            GoType::Slice(elem) => {
                let eid = self.intern_ir(elem);
                self.table.intern(TypeKind::Slice { elem: eid })
            }
            GoType::Array(elem, len) => {
                let eid = self.intern_ir(elem);
                self.table.intern(TypeKind::Array {
                    elem: eid,
                    len: *len,
                })
            }
            GoType::Map(k, v) => {
                let kid = self.intern_ir(k);
                let vid = self.intern_ir(v);
                self.table.intern(TypeKind::Map {
                    key: kid,
                    value: vid,
                })
            }
            GoType::Func { params, results } => {
                let pids: Vec<_> = params.iter().map(|p| self.intern_ir(p)).collect();
                let rids: Vec<_> = results.iter().map(|r| self.intern_ir(r)).collect();
                self.table.intern(TypeKind::Func {
                    params: pids,
                    results: rids,
                    is_closure: true,
                })
            }
            GoType::Interface(id) => self.interfaces[*id].ir_id,
            GoType::Chan(elem, dir) => {
                let eid = self.intern_ir(elem);
                self.table.intern(TypeKind::Chan {
                    elem: eid,
                    dir: *dir,
                })
            }
            GoType::Struct(id) => self.structs[*id].ir_id,
            GoType::Named(id) => self.named[*id].ir_id,
            GoType::Error => self.table.unit_id(),
        }
    }

    pub(crate) fn size_and_align(&self, ty: &GoType) -> Option<(u64, u64)> {
        Some(match ty {
            GoType::Unit => (0, 1),
            GoType::Bool | GoType::Int8 | GoType::Uint8 => (1, 1),
            GoType::Int16 | GoType::Uint16 => (2, 2),
            GoType::Int32 | GoType::Uint32 | GoType::Float32 => (4, 4),
            GoType::Int
            | GoType::Uint
            | GoType::Uintptr
            | GoType::Int64
            | GoType::Uint64
            | GoType::Float64 => (8, 8),
            GoType::Complex64 => (8, 4),
            GoType::Complex128 | GoType::String | GoType::Interface(_) | GoType::Func { .. } => {
                (16, 8)
            }
            GoType::Pointer(_) | GoType::Map(_, _) | GoType::Chan(_, _) => (8, 8),
            GoType::Slice(_) => (24, 8),
            GoType::Array(elem, len) => {
                let (es, ea) = self.size_and_align(elem)?;
                (es.checked_mul(*len)?, ea)
            }
            GoType::Struct(id) => (self.structs[*id].size, self.structs[*id].align),
            GoType::Named(id) => self.size_and_align(&self.named[*id].underlying)?,
            GoType::Error => (0, 1),
        })
    }

    pub(crate) fn is_comparable(&self, ty: &GoType) -> bool {
        match self.underlying(ty) {
            GoType::Error => true,
            GoType::Bool
            | GoType::Int
            | GoType::Uint
            | GoType::Uintptr
            | GoType::Int8
            | GoType::Int16
            | GoType::Int32
            | GoType::Int64
            | GoType::Uint8
            | GoType::Uint16
            | GoType::Uint32
            | GoType::Uint64
            | GoType::Float32
            | GoType::Float64
            | GoType::Complex64
            | GoType::Complex128
            | GoType::String
            | GoType::Pointer(_)
            | GoType::Interface(_)
            | GoType::Chan(_, _) => true,
            GoType::Array(elem, _) => self.is_comparable(elem),
            GoType::Struct(id) => self.structs[*id]
                .fields
                .iter()
                .all(|f| self.is_comparable(&f.ty)),
            _ => false,
        }
    }
}

// --- tokenize_fn ---
pub(crate) fn tokenize<'a>(source: &'a str, file: &str) -> Go1Result<Vec<Token<'a>>> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        let start = index;
        let rest = &source[start..];
        let b = bytes[start];
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            if b == b'\n' {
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
                return Err(go1_error(
                    file,
                    start..source.len(),
                    "E-GO1-SYNTAX",
                    "parse",
                    "unterminated block comment",
                ));
            };
            if let Some(off) = comment[..end].find('\n') {
                insert_semicolon(&mut tokens, start + 2 + off);
            }
            index += end + 4;
            continue;
        }

        let ends_line = if b == b'\'' {
            index += 1;
            while index < bytes.len() {
                if bytes[index] == b'\\' && index + 1 < bytes.len() {
                    index += 2;
                    continue;
                }
                if bytes[index] == b'\'' {
                    index += 1;
                    break;
                }
                index += 1;
            }
            true
        } else if b == b'"' {
            index += 1;
            let mut closed = false;
            while index < bytes.len() {
                if bytes[index] == b'\\' && index + 1 < bytes.len() {
                    index += 2;
                    continue;
                }
                if bytes[index] == b'"' {
                    index += 1;
                    closed = true;
                    break;
                }
                index += 1;
            }
            if !closed {
                return Err(go1_error(
                    file,
                    start..source.len(),
                    "E-GO1-SYNTAX",
                    "parse",
                    "unterminated string literal",
                ));
            }
            true
        } else if b == b'`' {
            index += 1;
            let mut closed = false;
            while index < bytes.len() {
                if bytes[index] == b'`' {
                    index += 1;
                    closed = true;
                    break;
                }
                index += 1;
            }
            if !closed {
                return Err(go1_error(
                    file,
                    start..source.len(),
                    "E-GO1-SYNTAX",
                    "parse",
                    "unterminated raw string literal",
                ));
            }
            true
        } else if starts_identifier(b) {
            index += 1;
            while bytes
                .get(index)
                .is_some_and(|n| n.is_ascii_alphanumeric() || *n == b'_')
            {
                index += 1;
            }
            let word = &source[start..index];
            !is_keyword(word) || matches!(word, "break" | "continue" | "fallthrough" | "return")
        } else if b.is_ascii_digit()
            || (b == b'.' && bytes.get(start + 1).is_some_and(u8::is_ascii_digit))
        {
            let is_hex = rest.starts_with("0x") || rest.starts_with("0X");
            if is_hex
                || rest.starts_with("0b")
                || rest.starts_with("0B")
                || rest.starts_with("0o")
                || rest.starts_with("0O")
            {
                index += 2;
            }
            while index < bytes.len() {
                let c = bytes[index];
                if c.is_ascii_alphanumeric() || c == b'_' || c == b'.' {
                    if matches!(c, b'e' | b'E')
                        && !is_hex
                        && bytes
                            .get(index + 1)
                            .is_some_and(|n| matches!(n, b'+' | b'-'))
                    {
                        index += 2;
                        continue;
                    }
                    if matches!(c, b'p' | b'P')
                        && is_hex
                        && bytes
                            .get(index + 1)
                            .is_some_and(|n| matches!(n, b'+' | b'-'))
                    {
                        index += 2;
                        continue;
                    }
                    index += 1;
                } else {
                    break;
                }
            }
            true
        } else if let Some(op) = [
            "&^=", "<<=", ">>=", "...", ":=", "&^", "<-", "<=", ">=", "==", "!=", "&&", "||", "<<",
            ">>", "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=",
        ]
        .into_iter()
        .find(|op| rest.starts_with(op))
        {
            index += op.len();
            matches!(op, "++" | "--")
        } else if b"(){}[];=+-*/%!<>.,:&|^~".contains(&b) {
            index += 1;
            matches!(b, b')' | b']' | b'}')
        } else {
            let ch = rest.chars().next().expect("non-empty");
            return Err(go1_error(
                file,
                start..start + ch.len_utf8(),
                "E-GO1-SYNTAX",
                "parse",
                format!("unexpected character {ch:?}"),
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

fn starts_identifier(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_keyword(word: &str) -> bool {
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

pub(crate) fn is_identifier(word: &str) -> bool {
    word.as_bytes()
        .first()
        .copied()
        .is_some_and(starts_identifier)
        && !is_keyword(word)
        && word != "_"
        && !matches!(word, "true" | "false" | "iota" | "nil")
        && GoType::from_builtin_name(word).is_none()
}

pub(crate) fn go1_error(
    file: &str,
    span: Range<usize>,
    code: &str,
    stage: &str,
    message: impl Into<String>,
) -> Box<Diagnostic> {
    let mut diag =
        Diagnostic::project_config(code, message, "check the Go source against go1/0.2 rules");
    diag.stage = stage.to_owned();
    diag.category = "user_source".to_owned();
    diag.primary = Some(Box::new(SourceSpan {
        file: file.to_owned(),
        start: span.start,
        end: span.end,
    }));
    diag
}

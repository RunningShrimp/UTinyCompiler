use super::*;

use utiny_frontends_common::DepthGuard;

pub(super) const MAX_PARSE_DEPTH: usize = 48;

pub(in super::super) fn infer_pkg_var_type<'a>(
    file: &'a str,
    tokens: &'a [Token<'a>],
    definitions: &BTreeMap<String, FunctionDecl<'a>>,
    pkg_consts: &BTreeMap<String, ConstDef>,
    templates: &GenericTemplates<'a>,
    env: &mut GoTypeEnv,
    decl_span: Range<usize>,
) -> Go1Result<GoType> {
    let indices: BTreeMap<String, usize> = definitions
        .keys()
        .enumerate()
        .map(|(i, k)| (k.clone(), i))
        .collect();
    let end = tokens.last().map_or(decl_span.end, |t| t.span.end);
    let mut lowerer = FnLowerer {
        cursor: Cursor::new(tokens, file, end),
        definitions,
        indices: &indices,
        pkg_consts,
        templates,
        env,
        results: &[],
        function: "<var>",
        facts: None,
        emit_ir: false,
        escaped: BTreeSet::new(),
        captured_in_closure: BTreeSet::new(),
        scopes: vec![BTreeMap::new()],
        local_consts: vec![BTreeMap::new()],
        loops: Vec::new(),
        blocks: Vec::new(),
        current_block: None,
        next_slot: 0,
        next_select_site: 0,
        iota: None,
        named_results: Vec::new(),
        bag: None,
        recovery_steps: 0,
        expr_depth: DepthGuard::new(MAX_PARSE_DEPTH),
        block_depth: DepthGuard::new(MAX_PARSE_DEPTH),
        has_defer: false,
        recover_block: None,
        in_yield_range: false,
        pending_label: None,
    };
    let expr = lowerer.parse_expr(1)?;
    if let Some(ty) = expr.ty {
        Ok(ty)
    } else if let ExprKind::Const(c) = expr.kind {
        Ok(c.default_go_type())
    } else {
        Err(go1_error(
            file,
            decl_span,
            "E-GO1-TYPE",
            "type_check",
            "cannot infer package-level variable type",
        ))
    }
}

pub(in super::super) fn eval_const_tokens(
    file: &str,
    tokens: &[Token<'_>],
    annotated_ty: Option<GoType>,
    iota: i64,
    pkg_consts: &BTreeMap<String, ConstDef>,
    env: &mut GoTypeEnv,
    decl_span: Range<usize>,
) -> Go1Result<ConstDef> {
    let empty_defs = BTreeMap::new();
    let empty_idx = BTreeMap::new();
    let empty_tpl = GenericTemplates::default();
    let end = tokens.last().map_or(decl_span.end, |t| t.span.end);
    let mut lowerer = FnLowerer {
        cursor: Cursor::new(tokens, file, end),
        definitions: &empty_defs,
        indices: &empty_idx,
        pkg_consts,
        templates: &empty_tpl,
        env,
        results: &[],
        function: "<const>",
        facts: None,
        emit_ir: false,
        escaped: BTreeSet::new(),
        captured_in_closure: BTreeSet::new(),
        scopes: vec![BTreeMap::new()],
        local_consts: vec![BTreeMap::new()],
        loops: Vec::new(),
        blocks: Vec::new(),
        current_block: None,
        next_slot: 0,
        next_select_site: 0,
        iota: Some(iota),
        named_results: Vec::new(),
        bag: None,
        recovery_steps: 0,
        expr_depth: DepthGuard::new(MAX_PARSE_DEPTH),
        block_depth: DepthGuard::new(MAX_PARSE_DEPTH),
        has_defer: false,
        recover_block: None,
        in_yield_range: false,
        pending_label: None,
    };
    let expr = lowerer.parse_expr(1)?;
    if lowerer.cursor.peek().is_some() {
        return Err(lowerer
            .cursor
            .error("unexpected token in constant expression"));
    }
    let val = match expr.kind {
        ExprKind::Const(v) => v,
        _ => {
            return Err(go1_error(
                file,
                expr.span,
                "E-GO1-CONST",
                "type_check",
                "initializer is not a constant expression",
            ));
        }
    };
    let final_ty = match (annotated_ty, expr.ty) {
        (Some(expected), Some(actual)) => {
            if expected != actual {
                return Err(type_mismatch(
                    file,
                    expr.span,
                    "E-TYPE-ASSIGN",
                    &expected,
                    &actual,
                    lowerer.env,
                    "go1/0.2.assign.exact-type",
                    "type.assign.exact",
                ));
            }
            Some(expected)
        }
        (Some(expected), None) => {
            validate_const_representable(
                file,
                &expr.span,
                &val,
                &expected,
                lowerer.env,
                "E-TYPE-ASSIGN",
            )?;
            Some(expected)
        }
        (None, actual) => actual,
    };
    Ok(ConstDef {
        ty: final_ty,
        value: val,
        file: file.to_owned(),
        span: decl_span,
    })
}

pub(super) fn collect_escaped_names(
    tokens: &[Token<'_>],
    env: &GoTypeEnv,
) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut escaped = BTreeSet::new();
    let mut captured_in_closure = BTreeSet::new();
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].text == "&" {
            let mut j = i + 1;
            while tokens.get(j).is_some_and(|t| t.text == "(") {
                j += 1;
            }
            if let Some(tok) = tokens.get(j) {
                if is_identifier(tok.text) {
                    escaped.insert(tok.text.to_owned());
                }
            }
        } else if tokens[i].text == "func" {
            // Find matching `{ ... }` of closure literal and collect identifiers inside it
            let mut k = i + 1;
            let mut pdepth = 0_usize;
            while k < tokens.len() {
                match tokens[k].text {
                    "(" => pdepth += 1,
                    ")" => pdepth = pdepth.saturating_sub(1),
                    "{" if pdepth == 0 => break,
                    _ => {}
                }
                k += 1;
            }
            if k < tokens.len() && tokens[k].text == "{" {
                let mut bdepth = 1_usize;
                k += 1;
                while k < tokens.len() && bdepth > 0 {
                    match tokens[k].text {
                        "{" => bdepth += 1,
                        "}" => bdepth -= 1,
                        id if is_identifier(id) => {
                            captured_in_closure.insert(id.to_owned());
                            escaped.insert(id.to_owned());
                        }
                        _ => {}
                    }
                    k += 1;
                }
            }
        } else if tokens[i].text == "range" {
            // Go 1.23 range-over-func lowers body into a yield closure; escape outer locals referenced inside body.
            let mut k = i + 1;
            let mut pdepth = 0_usize;
            while k < tokens.len() {
                match tokens[k].text {
                    "(" | "[" => pdepth += 1,
                    ")" | "]" => pdepth = pdepth.saturating_sub(1),
                    "{" if pdepth == 0 => break,
                    _ => {}
                }
                k += 1;
            }
            if k < tokens.len() && tokens[k].text == "{" {
                let mut bdepth = 1_usize;
                k += 1;
                while k < tokens.len() && bdepth > 0 {
                    match tokens[k].text {
                        "{" => bdepth += 1,
                        "}" => bdepth -= 1,
                        id if is_identifier(id) => {
                            captured_in_closure.insert(id.to_owned());
                            escaped.insert(id.to_owned());
                        }
                        _ => {}
                    }
                    k += 1;
                }
            }
        } else if is_identifier(tokens[i].text)
            && tokens.get(i + 1).is_some_and(|t| t.text == ".")
            && tokens.get(i + 2).is_some_and(|t| is_identifier(t.text))
            && tokens.get(i + 3).is_some_and(|t| t.text == "(")
        {
            let mname = tokens[i + 2].text;
            if env
                .methods
                .iter()
                .any(|((_, mn), info)| mn == mname && info.is_ptr_recv)
            {
                escaped.insert(tokens[i].text.to_owned());
            }
        }
        i += 1;
    }
    (escaped, captured_in_closure)
}

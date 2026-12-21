use super::*;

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
                        flex_member: None,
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

pub(super) fn insert_semicolon(tokens: &mut Vec<Token<'_>>, offset: usize) {
    if tokens.last().is_some_and(|t| t.ends_line) {
        tokens.push(Token {
            text: ";",
            span: offset..offset,
            ends_line: false,
        });
    }
}

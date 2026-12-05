use super::*;

pub(super) type C0Result<T> = Result<T, Box<Diagnostic>>;

pub(super) type Visibility = BTreeMap<String, Signature>;

pub fn lower_main(
    file: &CapturedFile,
    target: &str,
    snapshot_id: &str,
) -> Result<ProgramIr, Box<Diagnostic>> {
    compile_project(std::slice::from_ref(file), target, snapshot_id, true)
        .map(|program| program.expect("required C0 entry must produce IR"))
}

/// Compiles a C0 target containing one or more translation units. The initial
/// project slice supports integer/void functions, prototypes, direct calls and
/// return statements. `require_entry` controls whether an executable main is
/// required, allowing library-only checks to share the same front end.
pub fn compile_project(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
) -> Result<Option<ProgramIr>, Box<Diagnostic>> {
    compile_with_cache(files, target, snapshot_id, require_entry, None, None, None)
}

pub fn analyze_project(files: &[CapturedFile], facts: &mut AnalysisFacts) -> C0Result<()> {
    compile_with_cache(files, "", "", false, Some(facts), None, None).map(|_| ())
}

pub fn compile_with_cache(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
    mut facts: Option<&mut AnalysisFacts>,
    mut cache: Option<&mut dyn LexCache>,
    mut body_cache: Option<&mut dyn BodyCache>,
) -> C0Result<Option<ProgramIr>> {
    let mut declarations = Vec::new();
    let mut all_signatures = BTreeMap::new();
    let mut declaration_spans: BTreeMap<String, SourceSpan> = BTreeMap::new();
    for file in files {
        let source = std::str::from_utf8(&file.bytes).map_err(|_| {
            Diagnostic::project_config(
                "E-INPUT-UTF8",
                format!("source file is not valid UTF-8: {}", file.logical_path),
                "save the listed source file as UTF-8 and retry",
            )
        })?;
        let tokens = match cache.as_mut() {
            Some(cache) => cached_tokens(source, file, *cache)?,
            None => tokenize(source, &file.logical_path)?,
        };
        let mut parser = ProjectParser::new(tokens, &file.logical_path, source.len());
        let mut visible = BTreeMap::new();
        while !parser.at_end() {
            let declaration = parser.parse_declaration(&mut visible)?;
            if let Some(previous) = all_signatures.get(&declaration.signature.name) {
                if previous != &declaration.signature {
                    let mut diagnostic = parser.error_at(
                        declaration.span.clone(),
                        "E-C0-SIGNATURE",
                        "conflicting C0 function declarations",
                        "type_check",
                    );
                    if let Some(previous_span) = declaration_spans.get(&declaration.signature.name)
                    {
                        diagnostic.related.push(RelatedSpan::new(
                            previous_span.file.clone(),
                            previous_span.start,
                            previous_span.end,
                            "previous declaration",
                        ));
                    }
                    return Err(diagnostic);
                }
            }
            if declaration.body.is_some()
                && declarations.iter().any(|item: &FunctionDecl| {
                    item.signature.name == declaration.signature.name && item.body.is_some()
                })
            {
                return Err(parser.error_at(
                    declaration.span.clone(),
                    "E-C0-DUPLICATE-DEFINITION",
                    "function has more than one definition",
                    "type_check",
                ));
            }
            all_signatures.insert(
                declaration.signature.name.clone(),
                declaration.signature.clone(),
            );
            declaration_spans.insert(
                declaration.signature.name.clone(),
                SourceSpan {
                    file: declaration.file.clone(),
                    start: declaration.span.start,
                    end: declaration.span.end,
                },
            );
            if let Some(facts) = facts.as_deref_mut() {
                facts.declare(
                    &declaration.signature.name,
                    &declaration.file,
                    &declaration.span,
                    EntityKind::Function {
                        params: declaration.signature.params.clone(),
                        result: declaration.signature.return_type,
                        definition_digest: declaration
                            .body_span
                            .as_ref()
                            .map(|range| digest_bytes(&file.bytes[range.clone()])),
                    },
                );
            }
            declarations.push(declaration);
        }
    }
    let mut definitions: Vec<_> = declarations
        .into_iter()
        .filter(|item| item.body.is_some())
        .collect();
    definitions.sort_unstable_by(|left, right| {
        (left.signature.name != "main", left.signature.name.as_str()).cmp(&(
            right.signature.name != "main",
            right.signature.name.as_str(),
        ))
    });
    if require_entry && !definitions.first().is_some_and(FunctionDecl::is_entry) {
        return Err(Diagnostic::project_config(
            "E-C0-ENTRY",
            "executable C0 target requires int main(void)",
            "define int main(void) before building an executable",
        ));
    }
    let mut function_indices = BTreeMap::new();
    for (index, definition) in definitions.iter().enumerate() {
        function_indices.insert(definition.signature.name.clone(), index);
    }
    let symbols = body::Symbols {
        indices: &function_indices,
        signatures: &all_signatures,
        spans: &declaration_spans,
    };
    if let Some(cache) = body_cache.as_deref_mut() {
        cache.prepare(&declaration_environment(&symbols, &definitions));
    }
    let mut functions = Vec::new();
    for definition in &definitions {
        let lowered = match body_cache.as_deref_mut() {
            Some(cache) => lower_cached(
                definition,
                &symbols,
                require_entry,
                facts.as_deref_mut(),
                cache,
            )?,
            None => body::lower(definition, &symbols, require_entry, facts.as_deref_mut())?,
        };
        if let Some(function) = lowered {
            functions.push(function);
        }
    }
    if !require_entry {
        return Ok(None);
    }
    Ok(Some(ProgramIr {
        target: target.to_owned(),
        snapshot_id: snapshot_id.to_owned(),
        functions,
    }))
}

pub(super) fn lower_cached(
    definition: &FunctionDecl,
    symbols: &body::Symbols<'_>,
    emit_ir: bool,
    facts: Option<&mut AnalysisFacts>,
    cache: &mut dyn BodyCache,
) -> C0Result<Option<utiny_ir::FunctionIr>> {
    let file = &definition.file;
    let name = &definition.signature.name;
    let collect_facts = facts.is_some();
    if let Some(cached) = cache.load_body(file, name, emit_ir, collect_facts) {
        if let Some(facts) = facts {
            facts.entities.extend(cached.facts.entities);
            facts.references.extend(cached.facts.references);
        }
        return Ok(cached.ir);
    }

    let mut body_facts = AnalysisFacts::default();
    let result = body::lower(
        definition,
        symbols,
        emit_ir,
        collect_facts.then_some(&mut body_facts),
    );
    if let Ok(ir) = &result {
        cache.store_body(
            file,
            name,
            emit_ir,
            collect_facts,
            CachedBody {
                ir: ir.clone(),
                facts: body_facts.clone(),
            },
        );
    }
    if let Some(facts) = facts {
        facts.entities.extend(body_facts.entities);
        facts.references.extend(body_facts.references);
    }
    result
}

pub(super) fn declaration_environment(
    symbols: &body::Symbols<'_>,
    definitions: &[FunctionDecl],
) -> Vec<u8> {
    let mut encoded = b"utiny.c0.declarations.v1".to_vec();
    for (name, signature) in symbols.signatures {
        encode_name(&mut encoded, name);
        encoded.push(u8::from(signature.return_type == ValueType::I32));
        encoded.extend_from_slice(&(signature.params.len() as u64).to_be_bytes());
        let span = &symbols.spans[name];
        encode_declaration(&mut encoded, &span.file, span.start, span.end);
        if let Some(&index) = symbols.indices.get(name) {
            encoded.push(1);
            encoded.extend_from_slice(&(index as u64).to_be_bytes());
            let definition = &definitions[index];
            encode_declaration(
                &mut encoded,
                &definition.file,
                definition.span.start,
                definition.span.end,
            );
        } else {
            encoded.push(0);
        }
    }
    encoded
}

pub(super) fn encode_name(encoded: &mut Vec<u8>, name: &str) {
    encoded.extend_from_slice(&(name.len() as u64).to_be_bytes());
    encoded.extend_from_slice(name.as_bytes());
}

pub(super) fn encode_declaration(encoded: &mut Vec<u8>, file: &str, start: usize, end: usize) {
    encode_name(encoded, file);
    encoded.extend_from_slice(&(start as u64).to_be_bytes());
    encoded.extend_from_slice(&(end as u64).to_be_bytes());
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Signature {
    pub(super) name: String,
    pub(super) params: Vec<ValueType>,
    pub(super) return_type: ValueType,
}

pub(super) struct FunctionDecl {
    pub(super) signature: Signature,
    pub(super) params: Vec<Parameter>,
    pub(super) body: Option<Vec<Statement>>,
    pub(super) body_span: Option<Range<usize>>,
    pub(super) span: Range<usize>,
    pub(super) file: String,
}

impl FunctionDecl {
    pub(super) fn is_entry(&self) -> bool {
        self.signature.name == "main"
            && self.signature.return_type == ValueType::I32
            && self.signature.params.is_empty()
    }
}

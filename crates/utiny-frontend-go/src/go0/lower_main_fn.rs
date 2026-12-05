use super::*;

pub fn lower_main(
    file: &CapturedFile,
    target: &str,
    snapshot_id: &str,
) -> Result<ProgramIr, Box<Diagnostic>> {
    compile_project(std::slice::from_ref(file), target, snapshot_id, true)
        .map(|program| program.expect("build produces executable IR"))
}

pub fn compile_project(
    files: &[CapturedFile],
    target: &str,
    snapshot_id: &str,
    require_entry: bool,
) -> DiagnosticResult<Option<ProgramIr>> {
    compile_with_cache(files, target, snapshot_id, require_entry, None, None, None)
}

pub fn analyze_project(files: &[CapturedFile], facts: &mut AnalysisFacts) -> DiagnosticResult<()> {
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
) -> DiagnosticResult<Option<ProgramIr>> {
    let mut files: Vec<_> = files.iter().collect();
    files.sort_unstable_by(|left, right| left.logical_path.cmp(&right.logical_path));
    let inputs = files
        .into_iter()
        .map(|file| read_file(file, cache.as_mut()))
        .collect::<DiagnosticResult<Vec<_>>>()?;

    let mut package = None;
    let mut definitions = BTreeMap::new();
    for input in &inputs {
        let mut cursor = Cursor::new(&input.tokens, input.file, input.len);
        cursor.expect("package")?;
        let name = cursor.expect_identifier()?;
        cursor.expect(";")?;
        if let Some((previous, original_file)) = package {
            check_package(name, input.file, previous, original_file)?;
        } else {
            package = Some((name, input.file));
        }

        while cursor.peek().is_some() {
            let function = FunctionDecl::parse(&mut cursor)?;
            if let Some(previous) = definitions.get(function.name.text) {
                return Err(function.duplicate(previous));
            }
            if let Some(facts) = facts.as_deref_mut() {
                let body_start = function.body[0].span.start;
                let body_end = function.body.last().expect("function body").span.end;
                facts.declare(
                    function.name.text,
                    input.file,
                    &function.name.span,
                    EntityKind::Function {
                        params: function
                            .params
                            .iter()
                            .map(|parameter| parameter.ty)
                            .collect(),
                        result: function.return_type,
                        definition_digest: Some(digest_bytes(&input.bytes[body_start..body_end])),
                    },
                );
            }
            definitions.insert(function.name.text, function);
        }
    }

    let mut functions: Vec<_> = definitions.values().collect();
    if let Some(index) = functions
        .iter()
        .position(|function| function.name.text == "main")
    {
        functions[..=index].rotate_right(1);
    }
    let indices = functions
        .iter()
        .enumerate()
        .map(|(index, function)| (function.name.text, index))
        .collect();
    if let Some(cache) = body_cache.as_deref_mut() {
        let name = package.map_or("", |(name, _)| name.text);
        cache.prepare(&declaration_environment(name, &functions));
    }

    let mut lowered = Vec::new();
    for function in functions {
        if let Some(ir) = lower_function(
            function,
            &definitions,
            &indices,
            require_entry,
            facts.as_deref_mut(),
            body_cache.as_mut(),
        )? {
            lowered.push(ir);
        }
    }
    if !require_entry {
        return Ok(None);
    }
    require_main(package, definitions.get("main"))?;
    Ok(Some(ProgramIr {
        target: target.to_owned(),
        snapshot_id: snapshot_id.to_owned(),
        functions: lowered,
    }))
}

pub(super) fn declaration_environment(package: &str, functions: &[&FunctionDecl<'_>]) -> Vec<u8> {
    fn write_text(bytes: &mut Vec<u8>, text: &str) {
        bytes.extend_from_slice(&(text.len() as u64).to_le_bytes());
        bytes.extend_from_slice(text.as_bytes());
    }

    fn type_tag(ty: ValueType) -> u8 {
        match ty {
            ValueType::I32 => 0,
            ValueType::Bool => 1,
            ValueType::Unit => 2,
        }
    }

    let mut bytes = Vec::new();
    write_text(&mut bytes, package);
    // Function order determines the numeric call targets emitted by the parser.
    for function in functions {
        write_text(&mut bytes, function.file);
        write_text(&mut bytes, function.name.text);
        bytes.extend_from_slice(&(function.params.len() as u64).to_le_bytes());
        bytes.extend(function.params.iter().map(|param| type_tag(param.ty)));
        bytes.push(type_tag(function.return_type));
    }
    bytes
}

pub(super) fn lower_function<'a>(
    function: &FunctionDecl<'a>,
    definitions: &BTreeMap<&'a str, FunctionDecl<'a>>,
    indices: &BTreeMap<&'a str, usize>,
    emit_ir: bool,
    facts: Option<&mut AnalysisFacts>,
    cache: Option<&mut &mut dyn BodyCache>,
) -> DiagnosticResult<Option<FunctionIr>> {
    let Some(cache) = cache else {
        return Parser::function(function, definitions, indices, emit_ir, facts);
    };
    let file = function.file;
    let name = function.name.text;
    let collect_facts = facts.is_some();
    if let Some(body) = cache.load_body(file, name, emit_ir, collect_facts) {
        if let Some(facts) = facts {
            facts.entities.extend(body.facts.entities);
            facts.references.extend(body.facts.references);
        }
        return Ok(body.ir);
    }

    let mut local_facts = AnalysisFacts::default();
    let result = Parser::function(
        function,
        definitions,
        indices,
        emit_ir,
        collect_facts.then_some(&mut local_facts),
    );
    if let Ok(ir) = &result {
        cache.store_body(
            file,
            name,
            emit_ir,
            collect_facts,
            CachedBody {
                ir: ir.clone(),
                facts: local_facts.clone(),
            },
        );
    }
    if let Some(facts) = facts {
        facts.entities.extend(local_facts.entities);
        facts.references.extend(local_facts.references);
    }
    result
}

pub(super) struct ParsedFile<'a> {
    file: &'a str,
    bytes: &'a [u8],
    len: usize,
    tokens: Vec<Token<'a>>,
}

pub(super) fn read_file<'a>(
    file: &'a CapturedFile,
    cache: Option<&mut &mut dyn LexCache>,
) -> DiagnosticResult<ParsedFile<'a>> {
    let source = std::str::from_utf8(&file.bytes).map_err(|_| {
        Diagnostic::project_config(
            "E-INPUT-UTF8",
            format!("source file is not valid UTF-8: {}", file.logical_path),
            "save the listed source file as UTF-8 and retry",
        )
    })?;
    let tokens = match cache {
        Some(cache) => cached_tokens(source, file, *cache)?,
        None => tokenize(source, &file.logical_path)?,
    };
    Ok(ParsedFile {
        file: &file.logical_path,
        bytes: &file.bytes,
        len: source.len(),
        tokens,
    })
}

pub(super) fn check_package(
    name: &Token<'_>,
    file: &str,
    previous: &Token<'_>,
    original_file: &str,
) -> DiagnosticResult<()> {
    let same_directory = Path::new(file).parent() == Path::new(original_file).parent();
    if name.text == previous.text && same_directory {
        return Ok(());
    }
    let message = if same_directory {
        format!(
            "expected package {:?}, found {:?}",
            previous.text, name.text
        )
    } else {
        "all Go0 source files must be in the same directory".to_owned()
    };
    let mut error = source_error(file, name.span.clone(), "E-GO0-PACKAGE", "bind", message);
    error.constraint_id = Some("project.file_scope".to_owned());
    error.related.push(related(
        original_file,
        &previous.span,
        "package established here",
    ));
    Err(error)
}

pub(super) fn require_main(
    package: Option<(&Token<'_>, &str)>,
    function: Option<&FunctionDecl<'_>>,
) -> DiagnosticResult<()> {
    let Some((name, file)) = package else {
        return Err(Diagnostic::project_config(
            "E-GO0-ENTRY",
            "Go0 build has no source package",
            "list a package main containing func main()",
        ));
    };
    let (file, span, message) = match function {
        _ if name.text != "main" => (file, &name.span, "executable package must be named main"),
        None => (file, &name.span, "package main must declare func main()"),
        Some(function) if function.params.is_empty() && function.return_type == ValueType::Unit => {
            return Ok(());
        }
        Some(function) => (
            function.file,
            &function.name.span,
            "main must have no parameters or result",
        ),
    };
    let mut error = source_error(file, span.clone(), "E-GO0-ENTRY", "bind", message);
    error.constraint_id = Some("entry.executable".to_owned());
    Err(error)
}

pub(super) fn related(file: &str, span: &Range<usize>, label: &str) -> RelatedSpan {
    RelatedSpan::new(file, span.start, span.end, label)
}

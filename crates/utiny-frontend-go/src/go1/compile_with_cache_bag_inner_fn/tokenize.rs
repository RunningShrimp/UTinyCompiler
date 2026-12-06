use super::*;

pub(super) fn tokenize_inputs<'a>(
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

//! TEST-QUERY-CLI (OPT-09 · Wave 3 · T22): the `utiny query` subcommand —
//! read-only semantic questions over the compiled IR program. Reuses the
//! exact check pipeline through `run_semantic_query`, so cold and warm cache
//! runs answer byte-identically; output is deterministic NDJSON to stdout.

use std::ffi::OsString;
use std::process::ExitCode;

use utiny_driver::SemanticQueryKind;

use crate::command_line::Error;
use crate::render::ErrorFormat;
use crate::run_commands::{compiler_session, resolve_cli_project};

/// Parses `query <kind> [--name SYMBOL] [--limit N]
/// (--manifest PATH | --root DIR | --compile-commands PATH)
/// [--error-format FMT]` and prints the deterministic JSON answer to stdout.
/// Unknown kinds and malformed flags stay pure usage errors.
pub(crate) fn cmd_query(args: impl Iterator<Item = OsString>) -> Result<ExitCode, Error> {
    let mut args: Vec<OsString> = args.collect();
    let kind = SemanticQueryKind::parse(
        args.first()
            .and_then(|arg| arg.to_str())
            .unwrap_or_default(),
    )
    .ok_or_else(|| Error::Usage("query needs a kind: symbols, refs, calls or impact".to_owned()))?;
    args.remove(0);
    let mut name: Option<String> = None;
    let mut limit: usize = usize::MAX;
    let mut manifest: Option<OsString> = None;
    let mut root: Option<OsString> = None;
    let mut ccdb: Option<OsString> = None;
    let mut error_format = ErrorFormat::default();
    let mut jobs: Option<usize> = None;
    let mut index = 0usize;
    while index < args.len() {
        let text = args[index].to_str().unwrap_or_default().to_owned();
        match text.as_str() {
            "--name" | "--name=VALUE" => {
                name = Some(flag_value(&text, args.get(index + 1))?);
                let consumed = usize::from(!text.contains('='));
                args.drain(index..=index + consumed);
            }
            "--manifest" | "--manifest=VALUE" => {
                manifest = Some(flag_os_value(&text, args.get(index + 1)));
                let consumed = usize::from(!text.contains('='));
                args.drain(index..=index + consumed);
            }
            "--root" | "--root=VALUE" => {
                root = Some(flag_os_value(&text, args.get(index + 1)));
                let consumed = usize::from(!text.contains('='));
                args.drain(index..=index + consumed);
            }
            "--compile-commands" | "--compile-commands=VALUE" => {
                ccdb = Some(flag_os_value(&text, args.get(index + 1)));
                let consumed = usize::from(!text.contains('='));
                args.drain(index..=index + consumed);
            }
            "--error-format" | "--error-format=VALUE" => {
                error_format = crate::command_line::parse_error_format(&flag_os_value(
                    &text,
                    args.get(index + 1),
                ))?;
                let consumed = usize::from(!text.contains('='));
                args.drain(index..=index + consumed);
            }
            "--jobs" | "--jobs=VALUE" => {
                let raw = flag_value(&text, args.get(index + 1))?;
                jobs =
                    Some(raw.parse::<usize>().map_err(|_| {
                        Error::Usage(format!("--jobs expects a number, got `{raw}`"))
                    })?);
                let consumed = usize::from(!text.contains('='));
                args.drain(index..=index + consumed);
            }
            "--limit" | "--limit=VALUE" => {
                let raw = flag_value(&text, args.get(index + 1))?;
                limit = raw
                    .parse::<usize>()
                    .map_err(|_| Error::Usage(format!("--limit expects a number, got `{raw}`")))?;
                let consumed = usize::from(!text.contains('='));
                args.drain(index..=index + consumed);
            }
            _ => index += 1,
        }
    }
    if matches!(kind, SemanticQueryKind::Refs | SemanticQueryKind::Impact) && name.is_none() {
        return Err(Error::Usage(format!(
            "query {} needs --name SYMBOL",
            kind.as_str()
        )));
    }
    let (input, base) = resolve_cli_project(
        manifest.as_deref(),
        root.as_deref(),
        ccdb.as_deref(),
        error_format,
    )?;
    let opts = crate::command_line::CommonOpts {
        jobs,
        ..Default::default()
    };
    let session = compiler_session(&base, &opts);
    let output = utiny_driver::run_semantic_query(&session, &input, kind, name.as_deref(), limit)
        .map_err(|failure| {
        Error::Report(
            utiny_driver::DiagnosticReport {
                exit_code: 1,
                diagnostics: failure.diagnostics.clone(),
                sources: failure.sources.clone(),
                suppressed_cascade_count: failure.suppressed_cascade_count,
                truncated_total: failure
                    .truncation
                    .as_ref()
                    .filter(|truncation| truncation.truncated)
                    .map(|truncation| truncation.total_count),
            },
            error_format,
        )
    })?;
    println!("{}", serde_json::to_string(&output).expect("semantic json"));
    Ok(ExitCode::SUCCESS)
}

fn flag_os_value(text: &str, next: Option<&OsString>) -> OsString {
    if let Some(rest) = text.strip_prefix("--") {
        if let Some((_, value)) = rest.split_once('=') {
            return OsString::from(value);
        }
    }
    next.cloned().unwrap_or_default()
}

fn flag_value(text: &str, next: Option<&OsString>) -> Result<String, Error> {
    if let Some(rest) = text.strip_prefix("--") {
        if let Some((_, value)) = rest.split_once('=') {
            return Ok(value.to_owned());
        }
    }
    next.cloned()
        .map(|value| value.to_string_lossy().into_owned())
        .ok_or_else(|| {
            Error::Usage(format!(
                "{} expects a value",
                text.split('=').next().unwrap_or(text)
            ))
        })
}

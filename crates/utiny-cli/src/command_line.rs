use super::*;

pub(crate) const USAGE: &str = "Usage:
  utiny check (--manifest PATH | --root DIR | --compile-commands PATH)
              [--full] [--jobs N] [--cache-dir PATH] [--cache-max-bytes N]
              [--error-format short|human|json|json-compact] [--max-errors N] [--deny-warnings]
              [--miri]
  utiny build (--manifest PATH | --root DIR | --compile-commands PATH) --out PATH
              [--target native] [--target-triple TRIPLE]
              [--backend llvm-ir|c11-emit]
              [--emit exe|obj|staticlib|cdylib|llvm-ir|c11|utir]
              [--opt-level 0|1|2|3] [--debug|-g] [--safety-checks on|off]
              [--cc PATH] [--linker PATH] [-L DIR]... [-l LIB]...
              [--cc-arg FLAG]...
              [--full] [--jobs N] [--cache-dir PATH] [--cache-max-bytes N]
              [--error-format short|human|json|json-compact] [--max-errors N] [--deny-warnings]
  utiny abi header (--manifest PATH | --root DIR | --compile-commands PATH)
              [--out PATH]
  utiny abi dump (--manifest PATH | --root DIR | --compile-commands PATH)
              [--out PATH]
  utiny run --artifact PATH [--expect-snapshot ID] [--expect-digest DIGEST]
            [--max-steps N] [--max-frames N] [--miri] [--explore-concurrency]
            [--explore-max-schedules N] [--error-format short|human|json|json-compact]
  utiny graph (--manifest PATH | --root DIR | --compile-commands PATH)
              [--format text|json|dot] [--error-format short|human|json|json-compact]
  utiny --explain CODE [--profile PROFILE]
  utiny explain CODE [--profile PROFILE]
  utiny info [--format json]
  utiny query (symbols | refs --name SYMBOL | calls | impact --name SYMBOL)
              [--limit N] [--jobs N]
              (--manifest PATH | --root DIR | --compile-commands PATH)
              [--error-format short|human|json|json-compact]
  utiny --help | --version

--error-format accepts short, human, json or json-compact.

With --target native, build emits a standalone artifact; --target-triple picks
a utiny.abi.v1 triple (aarch64-apple-darwin, wasm32-unknown-unknown,
x86_64-unknown-linux-gnu or aarch64-unknown-linux-gnu) and --backend selects
llvm-ir (default) or c11-emit. --cc-arg FLAG (repeatable) appends FLAG verbatim
to every downstream compile command (never to a link command); it requires
--target native and a compiling --emit (exe|obj|staticlib|cdylib). Without
--target native, build emits .utir.";

pub(crate) enum Error {
    Usage(String),
    Report(DiagnosticReport, ErrorFormat),
    Io(String),
}

impl Error {
    pub(crate) fn report(self) -> ExitCode {
        match self {
            Self::Usage(message) => {
                eprintln!("{message}\n{USAGE}");
                ExitCode::from(2)
            }
            Self::Report(report, format) => {
                let rendered = render::render_by_format(
                    format,
                    &report.diagnostics,
                    &report.sources,
                    report.suppressed_cascade_count,
                    report.truncated_total,
                );
                eprint!("{rendered}");
                ExitCode::from(report.exit_code)
            }
            Self::Io(message) => {
                eprintln!("{message}");
                ExitCode::from(1)
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct CommonOpts {
    pub(crate) cache_dir: Option<PathBuf>,
    pub(crate) jobs: Option<usize>,
    pub(crate) cache_max_bytes: Option<u64>,
    pub(crate) max_errors: Option<usize>,
    pub(crate) deny_warnings: bool,
    pub(crate) error_format: Option<ErrorFormat>,
    pub(crate) mode: CacheMode,
}

impl CommonOpts {
    pub(crate) fn effective_error_format(&self) -> ErrorFormat {
        self.error_format.unwrap_or(ErrorFormat::Human)
    }
}

pub(crate) fn parse_jobs(val: &OsStr) -> Result<usize, Error> {
    let s = val
        .to_str()
        .ok_or_else(|| Error::Usage("--jobs requires a UTF-8 integer".to_owned()))?;
    let n: usize = s
        .parse()
        .map_err(|_| Error::Usage("--jobs requires a non-negative integer (0..=32)".to_owned()))?;
    if n > 32 {
        return Err(Error::Usage("--jobs must be between 0 and 32".to_owned()));
    }
    Ok(n)
}

pub(crate) fn parse_cache_max_bytes(val: &OsStr) -> Result<u64, Error> {
    let s = val
        .to_str()
        .ok_or_else(|| Error::Usage("--cache-max-bytes requires a UTF-8 integer".to_owned()))?;
    let n: u64 = s
        .parse()
        .map_err(|_| Error::Usage("--cache-max-bytes requires an integer >= 1024".to_owned()))?;
    if n < 1024 {
        return Err(Error::Usage(
            "--cache-max-bytes must be at least 1024 bytes".to_owned(),
        ));
    }
    Ok(n)
}

pub(crate) fn parse_max_errors(val: &OsStr) -> Result<usize, Error> {
    let s = val
        .to_str()
        .ok_or_else(|| Error::Usage("--max-errors requires a UTF-8 integer".to_owned()))?;
    let n: usize = s.parse().map_err(|_| {
        Error::Usage(format!(
            "--max-errors requires an integer between 1 and {MAX_DIAGNOSTICS_CAP}"
        ))
    })?;
    if !(1..=MAX_DIAGNOSTICS_CAP).contains(&n) {
        return Err(Error::Usage(format!(
            "--max-errors must be between 1 and {MAX_DIAGNOSTICS_CAP}"
        )));
    }
    Ok(n)
}

pub(crate) fn parse_error_format(val: &OsStr) -> Result<ErrorFormat, Error> {
    match val.to_str() {
        Some("short") => Ok(ErrorFormat::Short),
        Some("human") => Ok(ErrorFormat::Human),
        Some("json") => Ok(ErrorFormat::Json),
        Some("json-compact") => Ok(ErrorFormat::JsonCompact),
        _ => Err(Error::Usage(
            "--error-format accepts short, human, json or json-compact".to_owned(),
        )),
    }
}

/// True when the command line explicitly requests a machine-readable JSON
/// diagnostic format (`--error-format json|json-compact`, in either the
/// space-separated or `=` form, before or after the subcommand). Usage
/// errors then surface as parseable JSON lines instead of plain text.
pub(crate) fn json_format_requested(args: &[OsString]) -> bool {
    let mut requested = false;
    let mut tokens = args.iter();
    while let Some(token) = tokens.next() {
        let Some(raw) = token.to_str() else {
            continue;
        };
        if let Some(value) = raw.strip_prefix("--error-format=") {
            requested = matches!(
                parse_error_format(OsStr::new(value)),
                Ok(ErrorFormat::Json | ErrorFormat::JsonCompact)
            );
        } else if raw == "--error-format" {
            if let Some(value) = tokens.next() {
                requested = value.to_str().is_some_and(|value| {
                    matches!(
                        parse_error_format(OsStr::new(value)),
                        Ok(ErrorFormat::Json | ErrorFormat::JsonCompact)
                    )
                });
            }
        }
    }
    requested
}

/// One NDJSON line reporting a CLI usage error, schema-shaped like every
/// other diagnostic (`E-CLI-USAGE`, stage `project_input`).
pub(crate) fn usage_json_line(message: &str) -> String {
    let rendered = format!(
        "error[E-CLI-USAGE]: {message}\n  = help: run `utiny --help` to see the accepted command surface\n"
    );
    let line = serde_json::json!({
        "code": "E-CLI-USAGE",
        "level": "error",
        "stage": "project_input",
        "message": message,
        "spans": [],
        "expected": serde_json::Value::Null,
        "actual": serde_json::Value::Null,
        "help": ["run `utiny --help` to see the accepted command surface"],
        "note": [],
        "suggestion": serde_json::Value::Null,
        "rendered": rendered,
    });
    serde_json::to_string(&line).expect("usage json line is serializable")
}

pub(crate) fn dispatch(args: impl Iterator<Item = OsString>) -> Result<ExitCode, Error> {
    let mut args = args.peekable();
    let mut opts = CommonOpts::default();

    // Parse optional global flags before the subcommand
    loop {
        match args.peek().and_then(|arg| arg.to_str()) {
            Some("--cache-dir") if opts.cache_dir.is_none() => {
                args.next();
                opts.cache_dir = Some(PathBuf::from(value_after(&mut args, "--cache-dir")?));
            }
            Some("--jobs") if opts.jobs.is_none() => {
                args.next();
                opts.jobs = Some(parse_jobs(&value_after(&mut args, "--jobs")?)?);
            }
            Some("--cache-max-bytes") if opts.cache_max_bytes.is_none() => {
                args.next();
                opts.cache_max_bytes = Some(parse_cache_max_bytes(&value_after(
                    &mut args,
                    "--cache-max-bytes",
                )?)?);
            }
            Some("--max-errors") if opts.max_errors.is_none() => {
                args.next();
                opts.max_errors = Some(parse_max_errors(&value_after(&mut args, "--max-errors")?)?);
            }
            Some("--error-format") if opts.error_format.is_none() => {
                args.next();
                opts.error_format = Some(parse_error_format(&value_after(
                    &mut args,
                    "--error-format",
                )?)?);
            }
            Some("--deny-warnings") if !opts.deny_warnings => {
                args.next();
                opts.deny_warnings = true;
            }
            Some(flag) if flag.starts_with("--error-format=") && opts.error_format.is_none() => {
                let raw = args.next().expect("peeked");
                let val = raw
                    .to_str()
                    .expect("utf8")
                    .strip_prefix("--error-format=")
                    .unwrap();
                opts.error_format = Some(parse_error_format(OsStr::new(val))?);
            }
            _ => break,
        }
    }

    let command = args.next();
    let sub_help = args
        .peek()
        .and_then(|arg| arg.to_str())
        .is_some_and(|arg| arg == "--help" || arg == "-h");
    match command.as_deref().and_then(OsStr::to_str) {
        Some(
            name @ ("check" | "build" | "run" | "graph" | "abi" | "explain" | "info" | "query"),
        ) if sub_help => {
            print!("{}", subcommand_help(name));
            Ok(ExitCode::SUCCESS)
        }
        Some("check") => cmd_check(args, opts),
        Some("build") => cmd_build(args, opts),
        Some("run") => cmd_run(args, opts),
        Some("abi") => cmd_abi(args, opts),
        Some("graph") => cmd_graph(args, opts),
        Some("explain") => cmd_explain(args),
        Some("info") => cmd_info(args),
        Some("query") => cmd_query(args),
        Some("--explain") => cmd_explain(args),
        Some("--help" | "-h") if args.peek().is_none() => {
            println!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        Some("--version" | "-V") if args.peek().is_none() => {
            println!("utiny {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(Error::Usage(format!("unknown command or option: {other}"))),
        None => Err(Error::Usage(
            "expected check, build, run, graph, explain, info or --explain".to_owned(),
        )),
    }
}

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod render;

use render::ErrorFormat;
use utiny_driver::artifact_io::{
    self, ArtifactIdentity, CommandError, DEFAULT_MAX_FRAMES, DiagnosticReport, MAX_FRAME_BUDGET,
    MAX_STEP_BUDGET, RunLimits, RunOutcome, RunOutput,
};
use utiny_driver::diagnostics::MAX_DIAGNOSTICS_CAP;
use utiny_driver::{CacheMode, ProjectInput, Session};

const USAGE: &str = "Usage:
  utiny check (--manifest PATH | --root DIR | --compile-commands PATH)
              [--full] [--jobs N] [--cache-dir PATH] [--cache-max-bytes N]
              [--error-format short|human|json] [--max-errors N] [--deny-warnings]
  utiny build (--manifest PATH | --root DIR | --compile-commands PATH) --out PATH
              [--full] [--jobs N] [--cache-dir PATH] [--cache-max-bytes N]
              [--error-format short|human|json] [--max-errors N] [--deny-warnings]
  utiny run --artifact PATH [--expect-snapshot ID] [--expect-digest DIGEST]
            [--max-steps N] [--max-frames N] [--error-format short|human|json]
  utiny graph (--manifest PATH | --root DIR | --compile-commands PATH)
              [--format text|json|dot] [--error-format short|human|json]
  utiny --explain CODE [--profile PROFILE]
  utiny --help | --version";

fn main() -> ExitCode {
    let result = dispatch(std::env::args_os().skip(1));
    match result {
        Ok(code) => code,
        Err(error) => error.report(),
    }
}

enum Error {
    Usage(String),
    Report(DiagnosticReport, ErrorFormat),
}

impl Error {
    fn report(self) -> ExitCode {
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
        }
    }
}

#[derive(Debug, Clone, Default)]
struct CommonOpts {
    cache_dir: Option<PathBuf>,
    jobs: Option<usize>,
    cache_max_bytes: Option<u64>,
    max_errors: Option<usize>,
    deny_warnings: bool,
    error_format: Option<ErrorFormat>,
    mode: CacheMode,
}

impl CommonOpts {
    fn effective_error_format(&self) -> ErrorFormat {
        self.error_format.unwrap_or(ErrorFormat::Human)
    }
}

fn parse_jobs(val: &OsStr) -> Result<usize, Error> {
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

fn parse_cache_max_bytes(val: &OsStr) -> Result<u64, Error> {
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

fn parse_max_errors(val: &OsStr) -> Result<usize, Error> {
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

fn parse_error_format(val: &OsStr) -> Result<ErrorFormat, Error> {
    match val.to_str() {
        Some("short") => Ok(ErrorFormat::Short),
        Some("human") => Ok(ErrorFormat::Human),
        Some("json") => Ok(ErrorFormat::Json),
        _ => Err(Error::Usage(
            "--error-format accepts short, human or json".to_owned(),
        )),
    }
}

fn dispatch(args: impl Iterator<Item = OsString>) -> Result<ExitCode, Error> {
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
    match command.as_deref().and_then(OsStr::to_str) {
        Some("check") => cmd_check(args, opts),
        Some("build") => cmd_build(args, opts),
        Some("run") => cmd_run(args, opts),
        Some("graph") => cmd_graph(args, opts),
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
            "expected check, build, run, graph or --explain".to_owned(),
        )),
    }
}

fn split_common_flags(
    args: impl Iterator<Item = OsString>,
    operation: &str,
    opts: &mut CommonOpts,
) -> Result<Vec<OsString>, Error> {
    let mut rest = Vec::new();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let s = arg.to_str();
        match s {
            Some("--full") => {
                if opts.mode == CacheMode::Full {
                    return Err(Error::Usage("duplicate argument: --full".to_owned()));
                }
                if !matches!(operation, "check" | "build") {
                    return Err(Error::Usage(format!(
                        "--full is not supported by {operation}"
                    )));
                }
                opts.mode = CacheMode::Full;
            }
            Some("--jobs") => {
                if opts.jobs.is_some() {
                    return Err(Error::Usage("duplicate argument: --jobs".to_owned()));
                }
                if !matches!(operation, "check" | "build") {
                    return Err(Error::Usage(format!(
                        "--jobs is not supported by {operation}"
                    )));
                }
                let v = value_after(&mut iter, "--jobs")?;
                opts.jobs = Some(parse_jobs(&v)?);
            }
            Some("--cache-dir") => {
                if opts.cache_dir.is_some() {
                    return Err(Error::Usage("duplicate argument: --cache-dir".to_owned()));
                }
                if !matches!(operation, "check" | "build") {
                    return Err(Error::Usage(format!(
                        "--cache-dir is not supported by {operation}"
                    )));
                }
                opts.cache_dir = Some(PathBuf::from(value_after(&mut iter, "--cache-dir")?));
            }
            Some("--cache-max-bytes") => {
                if opts.cache_max_bytes.is_some() {
                    return Err(Error::Usage(
                        "duplicate argument: --cache-max-bytes".to_owned(),
                    ));
                }
                let v = value_after(&mut iter, "--cache-max-bytes")?;
                opts.cache_max_bytes = Some(parse_cache_max_bytes(&v)?);
            }
            Some("--max-errors") => {
                if opts.max_errors.is_some() {
                    return Err(Error::Usage("duplicate argument: --max-errors".to_owned()));
                }
                if !matches!(operation, "check" | "build") {
                    return Err(Error::Usage(format!(
                        "--max-errors is not supported by {operation}"
                    )));
                }
                let v = value_after(&mut iter, "--max-errors")?;
                opts.max_errors = Some(parse_max_errors(&v)?);
            }
            Some("--deny-warnings") => {
                if opts.deny_warnings {
                    return Err(Error::Usage(
                        "duplicate argument: --deny-warnings".to_owned(),
                    ));
                }
                if !matches!(operation, "check" | "build") {
                    return Err(Error::Usage(format!(
                        "--deny-warnings is not supported by {operation}"
                    )));
                }
                opts.deny_warnings = true;
            }
            Some("--error-format") => {
                if opts.error_format.is_some() {
                    return Err(Error::Usage(
                        "duplicate argument: --error-format".to_owned(),
                    ));
                }
                let v = value_after(&mut iter, "--error-format")?;
                opts.error_format = Some(parse_error_format(&v)?);
            }
            Some(flag) if flag.starts_with("--error-format=") => {
                if opts.error_format.is_some() {
                    return Err(Error::Usage(
                        "duplicate argument: --error-format".to_owned(),
                    ));
                }
                let val = flag.strip_prefix("--error-format=").unwrap();
                opts.error_format = Some(parse_error_format(OsStr::new(val))?);
            }
            _ => rest.push(arg),
        }
    }
    Ok(rest)
}

fn cmd_check(
    args: impl Iterator<Item = OsString>,
    mut opts: CommonOpts,
) -> Result<ExitCode, Error> {
    let rest = split_common_flags(args, "check", &mut opts)?;
    let [manifest, root, ccdb] = parse_options(
        rest.into_iter(),
        ["--manifest", "--root", "--compile-commands"],
    )?;
    let err_fmt = opts.effective_error_format();
    let (input, default_cache_base) = resolve_cli_project(
        manifest.as_deref(),
        root.as_deref(),
        ccdb.as_deref(),
        err_fmt,
    )?;
    let session = compiler_session(&default_cache_base, &opts);
    let outcome = session.check(&input);
    if !outcome.diagnostics.is_empty() {
        let rendered = render::render_by_format(
            err_fmt,
            &outcome.diagnostics,
            &outcome.sources,
            outcome.suppressed_cascade_count,
            outcome
                .truncation
                .as_ref()
                .filter(|t| t.truncated)
                .map(|t| t.total_count),
        );
        eprint!("{rendered}");
    }
    if outcome.ok {
        if let Some(snap) = outcome.snapshot_id {
            println!("snapshot_id: {snap}");
        }
        Ok(ExitCode::SUCCESS)
    } else {
        Ok(ExitCode::from(if outcome.snapshot_id.is_some() {
            1
        } else {
            2
        }))
    }
}

fn cmd_build(
    args: impl Iterator<Item = OsString>,
    mut opts: CommonOpts,
) -> Result<ExitCode, Error> {
    let rest = split_common_flags(args, "build", &mut opts)?;
    let (native, rest) = split_native_flags(rest)?;
    let [manifest, root, ccdb, output] = parse_options(
        rest.into_iter(),
        ["--manifest", "--root", "--compile-commands", "--out"],
    )?;
    let output = required(output.as_deref(), "--out")?;
    let err_fmt = opts.effective_error_format();
    let (input, default_cache_base) = resolve_cli_project(
        manifest.as_deref(),
        root.as_deref(),
        ccdb.as_deref(),
        err_fmt,
    )?;
    let session = compiler_session(&default_cache_base, &opts);
    if native.is_native() {
        let request = native.into_request(opts.cache_dir.clone());
        let res = session
            .build_native_artifact(&input, Path::new(output), &request)
            .map_err(|report| Error::Report(report, err_fmt))?;
        if !res.warnings.is_empty() {
            let rendered = render::render_by_format(err_fmt, &res.warnings, &res.sources, 0, None);
            eprint!("{rendered}");
        }
        report_identity(&res.identity);
        return Ok(ExitCode::SUCCESS);
    }
    let res = session
        .build_project_artifact(&input, Path::new(output))
        .map_err(|report| Error::Report(report, err_fmt))?;
    if !res.warnings.is_empty() {
        let rendered = render::render_by_format(err_fmt, &res.warnings, &res.sources, 0, None);
        eprint!("{rendered}");
    }
    report_identity(&res.identity);
    Ok(ExitCode::SUCCESS)
}

/// Native (`--target native`) CLI options collected from the build command line
/// (`SPEC-NATIVE-001` §3). `--target native` switches the artifact from `.utir`
/// to a standalone native artifact; defaults then apply (`llvm-ir` backend, exe
/// emit, opt 0, safety on). `--backend c11-emit` selects the SSA-LIR backend,
/// which also offers `--emit c11` for its intermediate C11 text.
#[derive(Debug, Clone, Default)]
struct NativeOpts {
    target: Option<String>,
    backend: Option<String>,
    emit: Option<String>,
    opt_level: Option<u8>,
    debug: bool,
    safety_checks: Option<bool>,
    cc: Option<PathBuf>,
    linker: Option<PathBuf>,
    link_dirs: Vec<PathBuf>,
    link_libs: Vec<String>,
}

impl NativeOpts {
    fn is_native(&self) -> bool {
        self.target.as_deref() == Some("native")
    }

    fn into_request(
        self,
        cache_dir: Option<PathBuf>,
    ) -> utiny_driver::artifact_io::NativeBuildRequest {
        use utiny_driver::artifact_io::NativeBuildRequest;
        let emit = match self.emit.as_deref() {
            None => utiny_backend::spi::EmitKind::Executable,
            Some("exe") => utiny_backend::spi::EmitKind::Executable,
            Some("obj") => utiny_backend::spi::EmitKind::Object,
            Some("staticlib") => utiny_backend::spi::EmitKind::StaticLib,
            Some("cdylib") => utiny_backend::spi::EmitKind::SharedLib,
            Some("llvm-ir") => utiny_backend::spi::EmitKind::LlvmIr,
            Some("c11") => utiny_backend::spi::EmitKind::C11,
            Some("utir") => utiny_backend::spi::EmitKind::Executable,
            Some(other) => {
                // validated in split_native_flags; unreachable here
                unreachable!("invalid --emit {other}")
            }
        };
        NativeBuildRequest {
            backend: self
                .backend
                .unwrap_or_else(|| utiny_backend::pipeline::DEFAULT_BACKEND.to_owned()),
            emit,
            opt_level: self.opt_level.unwrap_or(0),
            debug: self.debug,
            safety_checks: self.safety_checks.unwrap_or(true),
            cc_override: self.cc,
            linker_override: self.linker,
            cache_dir,
            link_dirs: self.link_dirs,
            link_libs: self.link_libs,
        }
    }
}

/// Separates native-target flags (`--target/--backend/--emit/--opt-level/--debug/
/// --safety-checks/--cc/--linker`) from the remaining build arguments.
fn split_native_flags(args: Vec<OsString>) -> Result<(NativeOpts, Vec<OsString>), Error> {
    let mut native = NativeOpts::default();
    let mut rest = Vec::new();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let s = arg.to_string_lossy().into_owned();
        match s.as_str() {
            "--target" => {
                let v = value_after(&mut iter, "--target")?;
                native.target = Some(v.to_string_lossy().into_owned());
            }
            "--backend" => {
                let v = value_after(&mut iter, "--backend")?;
                let b = v.to_string_lossy().into_owned();
                match b.as_str() {
                    "llvm-ir" | "c11-emit" => native.backend = Some(b),
                    _ => {
                        return Err(Error::Usage(format!(
                            "--backend accepts llvm-ir|c11-emit (got {b})"
                        )));
                    }
                }
            }
            "--emit" => {
                let v = value_after(&mut iter, "--emit")?;
                let e = v.to_string_lossy().into_owned();
                match e.as_str() {
                    "utir" | "exe" | "obj" | "staticlib" | "cdylib" | "llvm-ir" | "c11" => {
                        native.emit = Some(e)
                    }
                    _ => {
                        return Err(Error::Usage(format!(
                            "--emit accepts utir|exe|obj|staticlib|cdylib|llvm-ir|c11 (got {e})"
                        )));
                    }
                }
            }
            "--opt-level" => {
                let v = value_after(&mut iter, "--opt-level")?;
                let o: u8 = v
                    .to_string_lossy()
                    .parse()
                    .map_err(|_| Error::Usage("--opt-level requires 0|1|2|3".to_owned()))?;
                if o > 3 {
                    return Err(Error::Usage("--opt-level must be 0|1|2|3".to_owned()));
                }
                native.opt_level = Some(o);
            }
            "--debug" | "-g" => {
                native.debug = true;
            }
            "--safety-checks" => {
                let v = value_after(&mut iter, "--safety-checks")?;
                native.safety_checks = Some(match v.to_string_lossy().as_ref() {
                    "on" => true,
                    "off" => false,
                    other => {
                        return Err(Error::Usage(format!(
                            "--safety-checks accepts on|off (got {other})"
                        )));
                    }
                });
            }
            "--cc" => {
                let v = value_after(&mut iter, "--cc")?;
                native.cc = Some(PathBuf::from(v));
            }
            "--linker" => {
                let v = value_after(&mut iter, "--linker")?;
                native.linker = Some(PathBuf::from(v));
            }
            "-L" => {
                let v = value_after(&mut iter, "-L")?;
                native.link_dirs.push(PathBuf::from(v));
            }
            "-l" => {
                let v = value_after(&mut iter, "-l")?;
                native.link_libs.push(v.to_string_lossy().into_owned());
            }
            _ if s.starts_with("-L") && s.len() > 2 => {
                native.link_dirs.push(PathBuf::from(&s[2..]));
            }
            _ if s.starts_with("-l") && s.len() > 2 => {
                native.link_libs.push(s[2..].to_owned());
            }
            _ => rest.push(arg),
        }
    }
    Ok((native, rest))
}

fn cmd_run(args: impl Iterator<Item = OsString>, mut opts: CommonOpts) -> Result<ExitCode, Error> {
    let rest = split_common_flags(args, "run", &mut opts)?;
    let options = run_options(rest.into_iter())?;
    let err_fmt = opts.effective_error_format();
    let (identity, outcome) = artifact_io::run_any_with_frame_limit(
        options.path()?,
        options.snapshot()?,
        options.digest()?,
        options.limits()?,
        options.max_frames()?,
    )
    .map_err(|err| Error::Report(DiagnosticReport::from(err), err_fmt))?;
    report_identity(&identity);
    match outcome {
        RunOutput::V1(RunOutcome::I32(value)) => println!("language_result: {value}"),
        RunOutput::V1(RunOutcome::Unit) => println!("language_result: unit"),
        RunOutput::V2(exec_res) => {
            if !exec_res.stdout.is_empty() {
                print!("{}", String::from_utf8_lossy(&exec_res.stdout));
            }
            if !exec_res.stderr.is_empty() {
                eprint!("{}", String::from_utf8_lossy(&exec_res.stderr));
            }
            if exec_res.values.is_empty() {
                println!("language_result: unit");
            } else {
                let rendered: Vec<String> =
                    exec_res.values.iter().map(|v| v.display_cli()).collect();
                println!("language_result: {}", rendered.join(", "));
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_graph(
    args: impl Iterator<Item = OsString>,
    mut opts: CommonOpts,
) -> Result<ExitCode, Error> {
    let rest = split_common_flags(args, "graph", &mut opts)?;
    let [manifest, root, ccdb, format] = parse_options(
        rest.into_iter(),
        ["--manifest", "--root", "--compile-commands", "--format"],
    )?;
    let graph_fmt = match text_option(format.as_deref(), "--format")? {
        None | Some("text") => "text",
        Some("json") => "json",
        Some("dot") => "dot",
        Some(other) => {
            return Err(Error::Usage(format!(
                "graph --format accepts text, json or dot (got {other})"
            )));
        }
    };
    let err_fmt = opts.effective_error_format();
    let (input, _) = resolve_cli_project(
        manifest.as_deref(),
        root.as_deref(),
        ccdb.as_deref(),
        err_fmt,
    )?;
    let session = Session::new();
    let g = session
        .graph(&input)
        .map_err(|report| Error::Report(report, err_fmt))?;
    match graph_fmt {
        "text" => print!("{}", g.to_text()),
        "dot" => print!("{}", g.to_dot()),
        "json" => println!(
            "{}",
            serde_json::to_string_pretty(&g).expect("graph is serializable")
        ),
        _ => unreachable!(),
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_explain(mut args: impl Iterator<Item = OsString>) -> Result<ExitCode, Error> {
    let code = value_after(&mut args, "--explain")?;
    let code_str = text_option(Some(&code), "--explain")?.expect("present explain code");
    let [profile] = parse_options(args, ["--profile"])?;
    let profile_str = text_option(profile.as_deref(), "--profile")?;
    let session = Session::new();
    match session.explain(code_str, profile_str) {
        Some(rule) => {
            print!("{}", rule.render_human());
            Ok(ExitCode::SUCCESS)
        }
        None => {
            eprintln!("error[E-DIAGNOSTIC-UNKNOWN]: unknown diagnostic code `{code_str}`");
            Ok(ExitCode::from(1))
        }
    }
}

fn resolve_cli_project(
    manifest: Option<&OsStr>,
    root: Option<&OsStr>,
    ccdb: Option<&OsStr>,
    err_fmt: ErrorFormat,
) -> Result<(ProjectInput, PathBuf), Error> {
    match (manifest, root, ccdb) {
        (Some(m), None, None) => {
            let mp = Path::new(m);
            let input = artifact_io::read_project(mp).map_err(|d| {
                Error::Report(DiagnosticReport::from(CommandError::Invalid(d)), err_fmt)
            })?;
            let base = mp
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf();
            Ok((input, base))
        }
        (None, Some(r), None) => {
            let rp = PathBuf::from(r);
            let input = ProjectInput::from_auto_root(rp.clone()).map_err(|d| {
                Error::Report(DiagnosticReport::from(CommandError::Invalid(d)), err_fmt)
            })?;
            Ok((input, rp))
        }
        (None, r, Some(cc)) => {
            let cc_path = PathBuf::from(cc);
            let root_dir = r.map(PathBuf::from).unwrap_or_else(|| {
                cc_path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."))
                    .to_path_buf()
            });
            let input =
                ProjectInput::from_compile_commands(root_dir.clone(), cc_path).map_err(|d| {
                    Error::Report(DiagnosticReport::from(CommandError::Invalid(d)), err_fmt)
                })?;
            Ok((input, root_dir))
        }
        _ => Err(Error::Usage(
            "provide exactly one of --manifest, --root, or --compile-commands".to_owned(),
        )),
    }
}

fn compiler_session(base_dir: &Path, opts: &CommonOpts) -> Session {
    let directory = opts
        .cache_dir
        .clone()
        .unwrap_or_else(|| base_dir.join(".utiny/cache/parse-v1"));
    let mut s = Session::with_cache_dir(directory)
        .with_cache_mode(opts.mode)
        .with_deny_warnings(opts.deny_warnings);
    if let Some(j) = opts.jobs {
        s = s.with_jobs(j);
    }
    if let Some(max_bytes) = opts.cache_max_bytes {
        s = s.with_cache_max_bytes(max_bytes);
    }
    if let Some(max_err) = opts.max_errors {
        s = s.with_max_diagnostics(max_err);
    }
    s
}

struct RunOptions {
    artifact: Option<OsString>,
    snapshot: Option<OsString>,
    digest: Option<OsString>,
    max_steps: Option<OsString>,
    max_frames: Option<OsString>,
}

impl RunOptions {
    fn path(&self) -> Result<&Path, Error> {
        Ok(Path::new(required(self.artifact.as_deref(), "--artifact")?))
    }

    fn snapshot(&self) -> Result<Option<&str>, Error> {
        text_option(self.snapshot.as_deref(), "--expect-snapshot")
    }

    fn digest(&self) -> Result<Option<&str>, Error> {
        text_option(self.digest.as_deref(), "--expect-digest")
    }

    fn limits(&self) -> Result<RunLimits, Error> {
        Ok(
            match budget(self.max_steps.as_deref(), "--max-steps", MAX_STEP_BUDGET)? {
                Some(max_steps) => RunLimits { max_steps },
                None => RunLimits::default(),
            },
        )
    }

    fn max_frames(&self) -> Result<usize, Error> {
        Ok(budget(
            self.max_frames.as_deref(),
            "--max-frames",
            MAX_FRAME_BUDGET as u64,
        )?
        .map_or(DEFAULT_MAX_FRAMES, |value| value as usize))
    }
}

fn run_options(args: impl Iterator<Item = OsString>) -> Result<RunOptions, Error> {
    let [artifact, snapshot, digest, max_steps, max_frames] = parse_options(
        args,
        [
            "--artifact",
            "--expect-snapshot",
            "--expect-digest",
            "--max-steps",
            "--max-frames",
        ],
    )?;
    Ok(RunOptions {
        artifact,
        snapshot,
        digest,
        max_steps,
        max_frames,
    })
}

fn parse_options<const N: usize>(
    mut args: impl Iterator<Item = OsString>,
    names: [&str; N],
) -> Result<[Option<OsString>; N], Error> {
    let mut values = std::array::from_fn(|_| None);
    while let Some(argument) = args.next() {
        let index = names
            .iter()
            .position(|name| argument == *name)
            .ok_or_else(|| {
                Error::Usage(format!("unknown argument: {}", argument.to_string_lossy()))
            })?;
        let name = names[index];
        if values[index].is_some() {
            return Err(Error::Usage(format!("duplicate argument: {name}")));
        }
        values[index] = Some(value_after(&mut args, name)?);
    }
    Ok(values)
}

fn value_after(args: &mut impl Iterator<Item = OsString>, name: &str) -> Result<OsString, Error> {
    args.next()
        .filter(|value| !value.is_empty() && !value.as_encoded_bytes().starts_with(b"--"))
        .ok_or_else(|| Error::Usage(format!("missing value for {name}")))
}

fn required<'a>(value: Option<&'a OsStr>, name: &str) -> Result<&'a OsStr, Error> {
    value.ok_or_else(|| Error::Usage(format!("missing required argument {name}")))
}

fn text_option<'a>(value: Option<&'a OsStr>, name: &str) -> Result<Option<&'a str>, Error> {
    value
        .map(|value| {
            value
                .to_str()
                .ok_or_else(|| Error::Usage(format!("{name} requires a UTF-8 value")))
        })
        .transpose()
}

fn budget(value: Option<&OsStr>, name: &str, maximum: u64) -> Result<Option<u64>, Error> {
    text_option(value, name)?
        .map(|value| {
            value
                .parse()
                .ok()
                .filter(|number| (1..=maximum).contains(number))
                .ok_or_else(|| {
                    Error::Usage(format!(
                        "{name} requires an integer between 1 and {maximum}"
                    ))
                })
        })
        .transpose()
}

fn report_identity(identity: &ArtifactIdentity) {
    println!("target: {}", identity.target);
    println!("snapshot_id: {}", identity.snapshot_id);
    println!("artifact_digest: {}", identity.artifact_digest);
}

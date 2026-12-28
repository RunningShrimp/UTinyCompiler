//! Command handlers and argument validators for the `utiny` CLI.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use utiny_backend::pipeline::DEFAULT_BACKEND;
use utiny_backend::spi::{EmitKind, validate_sanitizers};
use utiny_driver::artifact_io::{
    self, CommandError, DiagnosticReport, NativeArtifactIdentity, NativeBuildRequest,
};
use utiny_driver::diagnostics::MAX_DIAGNOSTICS_CAP;
use utiny_driver::{CacheMode, ProjectInput, Session};

use crate::render::{self, ErrorFormat};
use crate::{AbiIoArgs, BuildArgs, CheckArgs, GlobalOpts, GraphArgs, ProjectArgs, USAGE};

pub(crate) enum CliError {
    Usage(String),
    Report(DiagnosticReport, ErrorFormat),
    Io(String),
}

impl CliError {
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

pub(crate) fn parse_jobs(s: &str) -> Result<usize, String> {
    let n: usize = s
        .parse()
        .map_err(|_| "--jobs requires a non-negative integer (0..=32)".to_owned())?;
    if n > 32 {
        return Err("--jobs must be between 0 and 32".to_owned());
    }
    Ok(n)
}

pub(crate) fn parse_cache_max_bytes(s: &str) -> Result<u64, String> {
    let n: u64 = s
        .parse()
        .map_err(|_| "--cache-max-bytes requires an integer >= 1024".to_owned())?;
    if n < 1024 {
        return Err("--cache-max-bytes must be at least 1024 bytes".to_owned());
    }
    Ok(n)
}

pub(crate) fn parse_max_errors(s: &str) -> Result<usize, String> {
    let n: usize = s.parse().map_err(|_| {
        format!("--max-errors requires an integer between 1 and {MAX_DIAGNOSTICS_CAP}")
    })?;
    if !(1..=MAX_DIAGNOSTICS_CAP).contains(&n) {
        return Err(format!(
            "--max-errors must be between 1 and {MAX_DIAGNOSTICS_CAP}"
        ));
    }
    Ok(n)
}

pub(crate) fn parse_error_format(s: &str) -> Result<ErrorFormat, String> {
    match s {
        "short" => Ok(ErrorFormat::Short),
        "human" => Ok(ErrorFormat::Human),
        "json" => Ok(ErrorFormat::Json),
        "json-compact" => Ok(ErrorFormat::JsonCompact),
        _ => Err("--error-format accepts short, human, json or json-compact".to_owned()),
    }
}

pub(crate) fn parse_opt_level(s: &str) -> Result<u8, String> {
    let o: u8 = s
        .parse()
        .map_err(|_| "--opt-level requires 0|1|2|3".to_owned())?;
    if o > 3 {
        return Err("--opt-level must be 0|1|2|3".to_owned());
    }
    Ok(o)
}

pub(crate) fn parse_safety_checks(s: &str) -> Result<bool, String> {
    match s {
        "on" => Ok(true),
        "off" => Ok(false),
        other => Err(format!("--safety-checks accepts on|off (got {other})")),
    }
}

fn parse_target(target: Option<&str>) -> Result<(), CliError> {
    let Some(t) = target else { return Ok(()) };
    if t.starts_with("utiny-vm") {
        return Err(CliError::Usage(format!(
            "target `{t}` has been removed with the built-in VM; use `--target native` (the default)"
        )));
    }
    if t != "native" {
        return Err(CliError::Usage(format!(
            "--target accepts native (got {t})"
        )));
    }
    Ok(())
}

fn parse_backend(backend: Option<&str>) -> Result<String, CliError> {
    match backend {
        None | Some("llvm-ir") => Ok(DEFAULT_BACKEND.to_owned()),
        Some(other) => Err(CliError::Usage(format!(
            "--backend accepts llvm-ir (got {other})"
        ))),
    }
}

fn parse_emit(emit: Option<&str>) -> Result<EmitKind, CliError> {
    match emit {
        None | Some("exe") => Ok(EmitKind::Executable),
        Some("obj") => Ok(EmitKind::Object),
        Some("staticlib") => Ok(EmitKind::StaticLib),
        Some("cdylib") => Ok(EmitKind::SharedLib),
        Some("llvm-ir") => Ok(EmitKind::LlvmIr),
        Some("utir") => Err(CliError::Usage(
            "--emit utir has been removed; use exe|obj|staticlib|cdylib|llvm-ir".to_owned(),
        )),
        Some(other) => Err(CliError::Usage(format!(
            "--emit accepts exe|obj|staticlib|cdylib|llvm-ir (got {other})"
        ))),
    }
}

fn parse_sanitize_lists(raw_lists: &[String]) -> Result<Vec<String>, CliError> {
    let mut out = Vec::new();
    for raw in raw_lists {
        if raw.trim().is_empty() {
            return Err(CliError::Usage(
                "--sanitize requires a comma-separated list of address, undefined, or thread"
                    .to_owned(),
            ));
        }
        for part in raw.split(',') {
            let name = part.trim();
            if name.is_empty() {
                return Err(CliError::Usage(
                    "--sanitize contains an empty sanitizer name".to_owned(),
                ));
            }
            out.push(name.to_owned());
        }
    }
    Ok(out)
}

pub(crate) fn cmd_check(args: CheckArgs, global: &GlobalOpts) -> Result<ExitCode, CliError> {
    let err_fmt = global.effective_error_format();
    let (input, default_cache_base) = resolve_cli_project(&args.project, err_fmt)?;
    let input = input.with_language_standard(args.std);
    let session = compiler_session(&default_cache_base, global, args.full);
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

pub(crate) fn cmd_build(args: BuildArgs, global: &GlobalOpts) -> Result<ExitCode, CliError> {
    parse_target(args.target.as_deref())?;
    let backend = parse_backend(args.backend.as_deref())?;
    let emit = parse_emit(args.emit.as_deref())?;
    let raw_sanitizers = parse_sanitize_lists(&args.sanitize)?;
    let err_fmt = global.effective_error_format();
    let sanitizers = validate_sanitizers(&raw_sanitizers)
        .map_err(|d| CliError::Report(DiagnosticReport::from(CommandError::Invalid(d)), err_fmt))?;

    let (input, default_cache_base) = resolve_cli_project(&args.project, err_fmt)?;
    let input = input.with_language_standard(args.std);
    let session = compiler_session(&default_cache_base, global, args.full);
    let request = NativeBuildRequest {
        backend,
        emit,
        opt_level: args.opt_level.unwrap_or(0),
        debug: args.debug,
        safety_checks: args.safety_checks.unwrap_or(true),
        cc_override: args.cc,
        linker_override: args.linker,
        sysroot: args.sysroot,
        cache_dir: global.cache_dir.clone(),
        link_dirs: args.link_dirs,
        link_libs: args.link_libs,
        target_triple: args.target_triple,
        sanitizers,
        lto: args.lto,
    };
    let res = session
        .build_native_artifact(&input, &args.out, &request)
        .map_err(|report| CliError::Report(report, err_fmt))?;
    if !res.warnings.is_empty() {
        let rendered = render::render_by_format(err_fmt, &res.warnings, &res.sources, 0, None);
        eprint!("{rendered}");
    }
    report_identity(&res.identity);
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn cmd_graph(args: GraphArgs, global: &GlobalOpts) -> Result<ExitCode, CliError> {
    let graph_fmt = match args.format.as_deref() {
        None | Some("text") => "text",
        Some("json") => "json",
        Some("dot") => "dot",
        Some(other) => {
            return Err(CliError::Usage(format!(
                "graph --format accepts text, json or dot (got {other})"
            )));
        }
    };
    let err_fmt = global.effective_error_format();
    let (input, _) = resolve_cli_project(&args.project, err_fmt)?;
    let session = Session::new();
    let g = session
        .graph(&input)
        .map_err(|report| CliError::Report(report, err_fmt))?;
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

pub(crate) fn cmd_abi_header(args: AbiIoArgs, global: &GlobalOpts) -> Result<ExitCode, CliError> {
    let err_fmt = global.effective_error_format();
    let (input, base) = resolve_cli_project(&args.project, err_fmt)?;
    let session = compiler_session(&base, global, false);
    let header = session
        .abi_header(&input)
        .map_err(|report| CliError::Report(report, err_fmt))?;
    emit_text_output(args.out.as_deref(), header.as_bytes(), "abi header")?;
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn cmd_abi_dump(args: AbiIoArgs, global: &GlobalOpts) -> Result<ExitCode, CliError> {
    let err_fmt = global.effective_error_format();
    let (input, base) = resolve_cli_project(&args.project, err_fmt)?;
    let session = compiler_session(&base, global, false);
    let manifest = session
        .abi_manifest(&input)
        .map_err(|report| CliError::Report(report, err_fmt))?;
    emit_text_output(args.out.as_deref(), manifest.as_bytes(), "abi manifest")?;
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn cmd_explain(code: &str, profile: Option<&str>) -> Result<ExitCode, CliError> {
    let session = Session::new();
    match session.explain(code, profile) {
        Some(rule) => {
            print!("{}", rule.render_human());
            Ok(ExitCode::SUCCESS)
        }
        None => {
            eprintln!("error[E-DIAGNOSTIC-UNKNOWN]: unknown diagnostic code `{code}`");
            Ok(ExitCode::from(1))
        }
    }
}

fn emit_text_output(out: Option<&Path>, contents: &[u8], what: &str) -> Result<(), CliError> {
    match out {
        Some(path) => {
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                fs::create_dir_all(parent).map_err(|error| {
                    CliError::Io(format!(
                        "cannot create output directory {}: {error}",
                        parent.display()
                    ))
                })?;
            }
            fs::write(path, contents).map_err(|error| {
                CliError::Io(format!(
                    "cannot write {what} to {}: {error}",
                    path.display()
                ))
            })
        }
        None => std::io::stdout()
            .write_all(contents)
            .map_err(|error| CliError::Io(format!("cannot write {what} to stdout: {error}"))),
    }
}

fn resolve_cli_project(
    project: &ProjectArgs,
    err_fmt: ErrorFormat,
) -> Result<(ProjectInput, PathBuf), CliError> {
    match (&project.manifest, &project.root, &project.compile_commands) {
        (Some(mp), None, None) => {
            let input = artifact_io::read_project(mp).map_err(|d| {
                CliError::Report(DiagnosticReport::from(CommandError::Invalid(d)), err_fmt)
            })?;
            let base = mp
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf();
            Ok((input, base))
        }
        (None, Some(rp), None) => {
            let input = ProjectInput::from_auto_root(rp.clone()).map_err(|d| {
                CliError::Report(DiagnosticReport::from(CommandError::Invalid(d)), err_fmt)
            })?;
            Ok((input, rp.clone()))
        }
        (None, r, Some(cc_path)) => {
            let root_dir = r.clone().unwrap_or_else(|| {
                cc_path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."))
                    .to_path_buf()
            });
            let input = ProjectInput::from_compile_commands(root_dir.clone(), cc_path.clone())
                .map_err(|d| {
                    CliError::Report(DiagnosticReport::from(CommandError::Invalid(d)), err_fmt)
                })?;
            Ok((input, root_dir))
        }
        _ => Err(CliError::Usage(
            "provide exactly one of --manifest, --root, or --compile-commands".to_owned(),
        )),
    }
}

fn compiler_session(base_dir: &Path, global: &GlobalOpts, full: bool) -> Session {
    let directory = global
        .cache_dir
        .clone()
        .unwrap_or_else(|| base_dir.join(".utiny/cache/parse-v1"));
    let mode = if full {
        CacheMode::Full
    } else {
        CacheMode::default()
    };
    let mut s = Session::with_cache_dir(directory)
        .with_cache_mode(mode)
        .with_deny_warnings(global.deny_warnings);
    if let Some(j) = global.jobs {
        s = s.with_jobs(j);
    }
    if let Some(max_bytes) = global.cache_max_bytes {
        s = s.with_cache_max_bytes(max_bytes);
    }
    if let Some(max_err) = global.max_errors {
        s = s.with_max_diagnostics(max_err);
    }
    s
}

fn report_identity(identity: &NativeArtifactIdentity) {
    println!("target: {}", identity.target);
    println!("snapshot_id: {}", identity.snapshot_id);
    println!("artifact_digest: {}", identity.artifact_digest);
}

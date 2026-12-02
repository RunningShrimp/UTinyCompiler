use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use utiny_driver::artifact_io::{
    self, ArtifactIdentity, CommandError, DEFAULT_MAX_FRAMES, MAX_FRAME_BUDGET, MAX_STEP_BUDGET,
    RunLimits, RunOutcome, RunOutput,
};
use utiny_driver::evidence::read_plan;
use utiny_driver::{
    CacheMode, CapabilitiesQuery, DiagnosticExplainQuery, ImpactRequest, QueryRequest, Request,
    Response, Session, SourceSelector, Status, SymbolSelector,
};

const USAGE: &str = "Usage:
  utiny [--cache-dir PATH] check --manifest PATH [--full]
  utiny [--cache-dir PATH] build --manifest PATH --out PATH [--full]
  utiny run --artifact PATH [--expect-snapshot ID] [--expect-digest DIGEST]
            [--max-steps N] [--max-frames N]
  utiny --format json capabilities [--language-profile PROFILE] [--target TARGET] [--operation NAME]
  utiny --format json project inspect --manifest PATH
  utiny --format json diagnostic explain ID [--language-profile PROFILE]
  utiny --format json query KIND --manifest PATH [--at FILE:BYTE | --symbol-id ID --snapshot ID]
  utiny --format json impact --manifest PATH --baseline-manifest PATH [--baseline-snapshot ID]
  utiny --format json verify --manifest PATH --plan PATH
  Add --format json before check, build or run for a machine-readable response.";

fn main() -> ExitCode {
    let result = dispatch(std::env::args_os().skip(1));
    match result {
        Ok(code) => code,
        Err(error) => error.report(),
    }
}

enum Error {
    Usage(String),
    Command(CommandError),
}

impl Error {
    fn report(self) -> ExitCode {
        let (code, diagnostic) = match self {
            Self::Usage(message) => {
                eprintln!("{message}\n{USAGE}");
                return ExitCode::from(2);
            }
            Self::Command(CommandError::Failed(diagnostic)) => (1, diagnostic),
            Self::Command(CommandError::Invalid(diagnostic)) => (2, diagnostic),
        };
        if let Some(span) = &diagnostic.primary {
            eprint!("{}:{}..{}: ", span.file, span.start, span.end);
        }
        eprintln!(
            "{}: {} [category={} stage={}]",
            diagnostic.code, diagnostic.message, diagnostic.category, diagnostic.stage
        );
        for span in diagnostic.related.iter() {
            eprintln!("{}:{}..{}: {}", span.file, span.start, span.end, span.label);
        }
        if let Some(expected) = &diagnostic.expected {
            eprintln!("expected={expected}");
        }
        if let Some(actual) = &diagnostic.actual {
            eprintln!("actual={actual}");
        }
        if let Some(constraint_id) = &diagnostic.constraint_id {
            eprintln!("constraint_id={constraint_id}");
        }
        for help in diagnostic.help.iter() {
            eprintln!("help: {help}");
        }
        ExitCode::from(code)
    }
}

impl From<CommandError> for Error {
    fn from(error: CommandError) -> Self {
        Self::Command(error)
    }
}

fn dispatch(args: impl Iterator<Item = OsString>) -> Result<ExitCode, Error> {
    let mut args = args.peekable();
    let mut json = false;
    let mut cache_dir = None;
    loop {
        match args.peek().and_then(|arg| arg.to_str()) {
            Some("--cache-dir") if cache_dir.is_none() => {
                args.next();
                cache_dir = Some(value_after(&mut args, "--cache-dir")?);
            }
            Some("--format") if !json => {
                args.next();
                if value_after(&mut args, "--format")? != "json" {
                    return Err(Error::Usage("--format accepts json".to_owned()));
                }
                json = true;
            }
            _ => break,
        }
    }
    let command = args.next();
    let command = command.as_deref().and_then(OsStr::to_str);
    if json {
        return Ok(dispatch_json(command, args, cache_dir.map(PathBuf::from)));
    }
    match command {
        Some("check") => check(args, cache_dir.map(PathBuf::from)),
        Some("build") => build(args, cache_dir.map(PathBuf::from)),
        Some("run") => run(args),
        Some("--help" | "-h") if args.peek().is_none() => {
            println!("{USAGE}");
            Ok(())
        }
        _ => Err(Error::Usage("expected check, build or run".to_owned())),
    }?;
    Ok(ExitCode::SUCCESS)
}

fn dispatch_json(
    command: Option<&str>,
    mut args: impl Iterator<Item = OsString>,
    cache_dir: Option<PathBuf>,
) -> ExitCode {
    let session = Session::new();
    let operation = match command {
        Some("project") if args.next().as_deref() == Some(OsStr::new("inspect")) => {
            "project.inspect"
        }
        Some("diagnostic") if args.next().as_deref() == Some(OsStr::new("explain")) => {
            "diagnostic.explain"
        }
        Some(
            operation
            @ ("capabilities" | "check" | "build" | "run" | "verify" | "query" | "impact"),
        ) => operation,
        _ => "cli",
    };
    let response = match json_response(&session, operation, args, cache_dir) {
        Ok(response) => response,
        Err(Error::Usage(message)) => session.invalid_request(operation, message),
        Err(Error::Command(error)) => session.command_error(operation, None, error),
    };
    println!(
        "{}",
        serde_json::to_string(&response).expect("response is serializable")
    );
    ExitCode::from(match response.status {
        Status::Ok => 0,
        Status::Failed | Status::Partial => 1,
        Status::Error => 2,
    })
}

fn json_response(
    session: &Session,
    operation: &str,
    mut args: impl Iterator<Item = OsString>,
    cache_dir: Option<PathBuf>,
) -> Result<Response, Error> {
    let (args_without_full, mode) = split_full(args.by_ref(), operation)?;
    let mut args = args_without_full.into_iter();
    let project = |path| artifact_io::read_project(Path::new(path)).map_err(CommandError::Invalid);
    let request = match operation {
        "capabilities" => {
            let [profile, target, operation] =
                parse_options(args, ["--language-profile", "--target", "--operation"])?;
            Request::Capabilities(CapabilitiesQuery {
                language_profile: text_option(profile.as_deref(), "--language-profile")?
                    .map(str::to_owned),
                target: text_option(target.as_deref(), "--target")?.map(str::to_owned),
                operation: text_option(operation.as_deref(), "--operation")?.map(str::to_owned),
            })
        }
        "check" => {
            let [manifest] = parse_options(args, ["--manifest"])?;
            let manifest = required(manifest.as_deref(), "--manifest")?;
            let input = project(manifest)?;
            return Ok(compiler_session(Path::new(manifest), cache_dir, mode)
                .execute(Request::Check(input)));
        }
        "project.inspect" => {
            let [manifest] = parse_options(args, ["--manifest"])?;
            let input = project(required(manifest.as_deref(), "--manifest")?)?;
            Request::ProjectInspect(input)
        }
        "diagnostic.explain" => {
            let id = value_after(&mut args, "diagnostic ID")?;
            let [profile] = parse_options(args, ["--language-profile"])?;
            Request::DiagnosticExplain(DiagnosticExplainQuery {
                id: text_option(Some(&id), "diagnostic ID")?
                    .expect("present diagnostic ID")
                    .to_owned(),
                language_profile: text_option(profile.as_deref(), "--language-profile")?
                    .map(str::to_owned),
            })
        }
        "query" => {
            let kind = value_after(&mut args, "query kind")?;
            let [manifest, at, symbol_id, snapshot] =
                parse_options(args, ["--manifest", "--at", "--symbol-id", "--snapshot"])?;
            let at = text_option(at.as_deref(), "--at")?
                .map(source_selector)
                .transpose()?;
            let symbol = match (
                at.is_some(),
                text_option(symbol_id.as_deref(), "--symbol-id")?,
                text_option(snapshot.as_deref(), "--snapshot")?,
            ) {
                (_, None, None) => None,
                (false, Some(symbol_id), Some(snapshot_id)) => Some(SymbolSelector {
                    symbol_id: symbol_id.to_owned(),
                    snapshot_id: snapshot_id.to_owned(),
                }),
                _ => {
                    return Err(Error::Usage(
                        "use --at alone, or use --symbol-id with --snapshot".to_owned(),
                    ));
                }
            };
            let manifest = required(manifest.as_deref(), "--manifest")?;
            let request = Request::Query(QueryRequest {
                input: project(manifest)?,
                kind: text_option(Some(&kind), "query kind")?
                    .expect("present query kind")
                    .to_owned(),
                at,
                symbol,
            });
            return Ok(compiler_session(Path::new(manifest), cache_dir, mode).execute(request));
        }
        "impact" => {
            let [manifest, baseline, snapshot] = parse_options(
                args,
                ["--manifest", "--baseline-manifest", "--baseline-snapshot"],
            )?;
            let manifest = required(manifest.as_deref(), "--manifest")?;
            let current = project(manifest)?;
            let baseline = required(baseline.as_deref(), "--baseline-manifest")?;
            let expected_baseline =
                text_option(snapshot.as_deref(), "--baseline-snapshot")?.map(str::to_owned);
            let session = compiler_session(Path::new(manifest), cache_dir, mode);
            let baseline = match artifact_io::read_project(Path::new(baseline)) {
                Ok(baseline) => baseline,
                Err(diagnostic) => {
                    return Ok(session.impact_baseline_unavailable(&current, diagnostic));
                }
            };
            return Ok(session.execute(Request::Impact(ImpactRequest {
                current,
                baseline,
                expected_baseline,
            })));
        }
        "verify" => {
            let [manifest, plan] = parse_options(args, ["--manifest", "--plan"])?;
            let manifest = required(manifest.as_deref(), "--manifest")?;
            let input = project(manifest)?;
            let plan = read_plan(Path::new(required(plan.as_deref(), "--plan")?))
                .map_err(CommandError::Invalid)?;
            return Ok(compiler_session(Path::new(manifest), cache_dir, mode)
                .execute(Request::Verify(input, plan)));
        }
        "build" => {
            let [manifest, output] = parse_options(args, ["--manifest", "--out"])?;
            let manifest = required(manifest.as_deref(), "--manifest")?;
            let output = required(output.as_deref(), "--out")?;
            let manifest = Path::new(manifest);
            return Ok(compiler_session(manifest, cache_dir, mode)
                .build_artifact(manifest, Path::new(output)));
        }
        "run" => {
            let options = run_options(args)?;
            return Ok(session.run_artifact(
                options.path()?,
                options.snapshot()?,
                options.digest()?,
                options.limits()?,
                options.max_frames()?,
            ));
        }
        _ => return Err(Error::Usage("expected a compiler operation".to_owned())),
    };
    Ok(session.execute(request))
}

fn source_selector(value: &str) -> Result<SourceSelector, Error> {
    let malformed =
        || Error::Usage("--at requires a source file and byte offset as FILE:BYTE".to_owned());
    let (file, byte) = value.rsplit_once(':').ok_or_else(malformed)?;
    if file.is_empty() || byte.is_empty() || !byte.bytes().all(|digit| digit.is_ascii_digit()) {
        return Err(malformed());
    }
    let byte = byte.parse().map_err(|_| malformed())?;
    Ok(SourceSelector {
        file: file.to_owned(),
        byte,
    })
}

fn check(args: impl Iterator<Item = OsString>, cache_dir: Option<PathBuf>) -> Result<(), Error> {
    let (args, mode) = split_full(args, "check")?;
    let [manifest] = parse_options(args.into_iter(), ["--manifest"])?;
    let manifest = required(manifest.as_deref(), "--manifest")?;
    let manifest = Path::new(manifest);
    let snapshot_id = compiler_session(manifest, cache_dir, mode).check_manifest(manifest)?;
    println!("snapshot_id: {snapshot_id}");
    Ok(())
}

fn build(args: impl Iterator<Item = OsString>, cache_dir: Option<PathBuf>) -> Result<(), Error> {
    let (args, mode) = split_full(args, "build")?;
    let [manifest, output] = parse_options(args.into_iter(), ["--manifest", "--out"])?;
    let manifest = required(manifest.as_deref(), "--manifest")?;
    let output = required(output.as_deref(), "--out")?;
    let manifest = Path::new(manifest);
    let identity =
        compiler_session(manifest, cache_dir, mode).build_manifest(manifest, Path::new(output))?;
    report_identity(&identity);
    Ok(())
}

fn compiler_session(manifest: &Path, cache_dir: Option<PathBuf>, mode: CacheMode) -> Session {
    let directory = cache_dir.unwrap_or_else(|| {
        manifest
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(".utiny/cache/parse-v1")
    });
    Session::with_cache_dir(directory).with_cache_mode(mode)
}

fn split_full(
    args: impl Iterator<Item = OsString>,
    operation: &str,
) -> Result<(Vec<OsString>, CacheMode), Error> {
    let mut mode = CacheMode::Default;
    let mut options = Vec::new();
    for arg in args {
        if arg != "--full" {
            options.push(arg);
        } else if mode == CacheMode::Full {
            return Err(Error::Usage("duplicate argument: --full".to_owned()));
        } else if !matches!(operation, "check" | "build" | "query" | "verify" | "impact") {
            return Err(Error::Usage(format!(
                "--full is not supported by {operation}"
            )));
        } else {
            mode = CacheMode::Full;
        }
    }
    Ok((options, mode))
}

fn run(args: impl Iterator<Item = OsString>) -> Result<(), Error> {
    let options = run_options(args)?;
    let (identity, outcome) = artifact_io::run_any_with_frame_limit(
        options.path()?,
        options.snapshot()?,
        options.digest()?,
        options.limits()?,
        options.max_frames()?,
    )?;
    report_identity(&identity);
    match outcome {
        RunOutput::V1(RunOutcome::I32(value)) => println!("language_result: {value}"),
        RunOutput::V1(RunOutcome::Unit) => println!("language_result: unit"),
        RunOutput::V2(values) => {
            if values.is_empty() {
                println!("language_result: unit");
            } else {
                let rendered: Vec<String> = values.iter().map(|v| v.display_cli()).collect();
                println!("language_result: {}", rendered.join(", "));
            }
        }
    }
    Ok(())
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
        required(self.artifact.as_deref(), "--artifact").map(Path::new)
    }

    fn snapshot(&self) -> Result<Option<&str>, Error> {
        text_option(self.snapshot.as_deref(), "--expect-snapshot")
    }

    fn digest(&self) -> Result<Option<&str>, Error> {
        text_option(self.digest.as_deref(), "--expect-digest")
    }

    fn limits(&self) -> Result<RunLimits, Error> {
        let mut limits = RunLimits::default();
        if let Some(steps) = budget(self.max_steps.as_deref(), "--max-steps", MAX_STEP_BUDGET)? {
            limits.max_steps = steps;
        }
        Ok(limits)
    }

    fn max_frames(&self) -> Result<usize, Error> {
        Ok(budget(
            self.max_frames.as_deref(),
            "--max-frames",
            MAX_FRAME_BUDGET as u64,
        )?
        .map_or(DEFAULT_MAX_FRAMES, |frames| frames as usize))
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

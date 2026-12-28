//! `utiny` pure native compiler CLI powered by `clap` derive.

mod commands;
mod render;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{ArgAction, Args, Parser, Subcommand};
use utiny_driver::diagnostics::MAX_DIAGNOSTICS_CAP;

use crate::commands::{
    CliError, cmd_abi_dump, cmd_abi_header, cmd_build, cmd_check, cmd_explain, cmd_graph,
    parse_cache_max_bytes, parse_error_format, parse_jobs, parse_max_errors, parse_opt_level,
    parse_safety_checks,
};
use crate::render::ErrorFormat;

pub(crate) const USAGE: &str = "Usage:
  utiny check (--manifest PATH | --root DIR | --compile-commands PATH)
              [--std STD] [--full] [--jobs N] [--cache-dir PATH] [--cache-max-bytes N]
              [--error-format short|human|json|json-compact] [--max-errors N] [--deny-warnings]
  utiny build (--manifest PATH | --root DIR | --compile-commands PATH) --out PATH
              [--std STD] [--target native] [--target-triple TRIPLE]
              [--backend llvm-ir] [--emit exe|obj|staticlib|cdylib|llvm-ir]
              [--opt-level 0|1|2|3] [--debug|-g] [--safety-checks on|off]
              [--sanitize address,undefined,thread] [--lto]
              [--cc PATH] [--linker PATH] [--sysroot PATH] [-L DIR]... [-l LIB]...
              [--full] [--jobs N] [--cache-dir PATH] [--cache-max-bytes N]
              [--error-format short|human|json|json-compact] [--max-errors N] [--deny-warnings]
  utiny abi header (--manifest PATH | --root DIR | --compile-commands PATH) [--out PATH]
  utiny abi dump   (--manifest PATH | --root DIR | --compile-commands PATH) [--out PATH]
  utiny graph (--manifest PATH | --root DIR | --compile-commands PATH)
              [--format text|json|dot] [--error-format short|human|json|json-compact]
  utiny --explain CODE [--profile PROFILE]
  utiny explain CODE [--profile PROFILE]
  utiny --help | --version

--error-format accepts short, human, json or json-compact.

build defaults to --target native --emit exe; --target-triple picks a
utiny.abi.v1 triple (aarch64-apple-darwin, wasm32-unknown-unknown,
x86_64-unknown-linux-gnu or aarch64-unknown-linux-gnu), --backend selects
llvm-ir (default), --std overrides the language standard, --sysroot forwards
--sysroot=<path> to the host driver, --sanitize forwards address, undefined,
or thread to clang, and --lto enables cross-language LLVM 18 IR link-time
optimization.";

#[derive(Debug, Parser)]
#[command(
    name = "utiny",
    version,
    disable_help_subcommand = true,
    override_help = USAGE,
)]
pub(crate) struct Cli {
    #[command(flatten)]
    pub(crate) global: GlobalOpts,

    /// Explain one diagnostic code (equivalent to `utiny explain CODE`).
    #[arg(long = "explain", value_name = "CODE")]
    pub(crate) explain: Option<String>,

    /// Optional language profile used with `--explain`.
    #[arg(long = "profile", value_name = "PROFILE", requires = "explain")]
    pub(crate) profile: Option<String>,

    #[command(subcommand)]
    pub(crate) command: Option<Command>,
}

#[derive(Debug, Clone, Args, Default)]
pub(crate) struct GlobalOpts {
    /// Override persistent compiler cache directory.
    #[arg(long = "cache-dir", value_name = "PATH", global = true)]
    pub(crate) cache_dir: Option<PathBuf>,

    /// Parallel compile worker count (0..=32).
    #[arg(long = "jobs", value_name = "N", global = true, value_parser = parse_jobs)]
    pub(crate) jobs: Option<usize>,

    /// Maximum cache size in bytes (>= 1024).
    #[arg(
        long = "cache-max-bytes",
        value_name = "N",
        global = true,
        value_parser = parse_cache_max_bytes
    )]
    pub(crate) cache_max_bytes: Option<u64>,

    /// Maximum emitted diagnostics (1..=MAX_DIAGNOSTICS_CAP).
    #[arg(
        long = "max-errors",
        value_name = "N",
        global = true,
        value_parser = parse_max_errors,
        help = format!("Maximum emitted diagnostics (1..={MAX_DIAGNOSTICS_CAP})")
    )]
    pub(crate) max_errors: Option<usize>,

    /// Diagnostic output format: short, human, json or json-compact.
    #[arg(
        long = "error-format",
        value_name = "FMT",
        global = true,
        value_parser = parse_error_format
    )]
    pub(crate) error_format: Option<ErrorFormat>,

    /// Treat warnings as errors and block native artifact publication.
    #[arg(long = "deny-warnings", global = true)]
    pub(crate) deny_warnings: bool,
}

impl GlobalOpts {
    pub(crate) fn effective_error_format(&self) -> ErrorFormat {
        self.error_format.unwrap_or(ErrorFormat::Human)
    }
}

#[derive(Debug, Clone, Args)]
pub(crate) struct ProjectArgs {
    /// project.json manifest path.
    #[arg(long = "manifest", value_name = "PATH")]
    pub(crate) manifest: Option<PathBuf>,

    /// Auto-discover project root.
    #[arg(long = "root", value_name = "DIR")]
    pub(crate) root: Option<PathBuf>,

    /// compile_commands.json path.
    #[arg(long = "compile-commands", value_name = "PATH")]
    pub(crate) compile_commands: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Type-check a UTiny project (read-only).
    Check(CheckArgs),
    /// Compile a UTiny project to a native artifact.
    Build(Box<BuildArgs>),
    /// C ABI boundary utilities (`header` and `dump`).
    Abi(AbiArgs),
    /// Print the compilation dependency graph (read-only).
    Graph(GraphArgs),
    /// Explain one diagnostic code (read-only).
    Explain(ExplainArgs),
}

#[derive(Debug, Args)]
pub(crate) struct CheckArgs {
    #[command(flatten)]
    pub(crate) project: ProjectArgs,

    /// Language standard (e.g. c11, c23, gnu11).
    #[arg(long = "std", value_name = "STD")]
    pub(crate) std: Option<String>,

    /// Bypass incremental cache.
    #[arg(long = "full")]
    pub(crate) full: bool,
}

#[derive(Debug, Args)]
pub(crate) struct BuildArgs {
    #[command(flatten)]
    pub(crate) project: ProjectArgs,

    /// Output path.
    #[arg(long = "out", value_name = "PATH")]
    pub(crate) out: PathBuf,

    /// Language standard (c11, c23, gnu11).
    #[arg(long = "std", value_name = "STD")]
    pub(crate) std: Option<String>,

    /// Target kind (native).
    #[arg(long = "target", value_name = "TARGET")]
    pub(crate) target: Option<String>,

    /// Target triple override.
    #[arg(long = "target-triple", value_name = "TRIPLE")]
    pub(crate) target_triple: Option<String>,

    /// Backend id (llvm-ir).
    #[arg(long = "backend", value_name = "BACKEND")]
    pub(crate) backend: Option<String>,

    /// Emit form (exe|obj|staticlib|cdylib|llvm-ir).
    #[arg(long = "emit", value_name = "FORM")]
    pub(crate) emit: Option<String>,

    /// Opt level (0..=3).
    #[arg(long = "opt-level", value_name = "LEVEL", value_parser = parse_opt_level)]
    pub(crate) opt_level: Option<u8>,

    /// Debug metadata (-g).
    #[arg(short = 'g', long = "debug")]
    pub(crate) debug: bool,

    /// Safety traps (on|off).
    #[arg(long = "safety-checks", value_name = "MODE", value_parser = parse_safety_checks)]
    pub(crate) safety_checks: Option<bool>,

    /// Sanitizers (address,undefined,thread).
    #[arg(long = "sanitize", value_name = "LIST", action = ArgAction::Append)]
    pub(crate) sanitize: Vec<String>,

    /// Enable cross-language LLVM 18 IR link-time optimization (`llvm-link` + `opt`).
    #[arg(long = "lto")]
    pub(crate) lto: bool,

    /// Native compiler path.
    #[arg(long = "cc", value_name = "PATH")]
    pub(crate) cc: Option<PathBuf>,

    /// Native linker path.
    #[arg(long = "linker", value_name = "PATH")]
    pub(crate) linker: Option<PathBuf>,

    /// Driver --sysroot=<path>.
    #[arg(long = "sysroot", value_name = "PATH")]
    pub(crate) sysroot: Option<PathBuf>,

    /// Library search dir.
    #[arg(short = 'L', value_name = "DIR", action = ArgAction::Append)]
    pub(crate) link_dirs: Vec<PathBuf>,

    /// Library name.
    #[arg(short = 'l', value_name = "LIB", action = ArgAction::Append)]
    pub(crate) link_libs: Vec<String>,

    /// Bypass incremental cache.
    #[arg(long = "full")]
    pub(crate) full: bool,
}

#[derive(Debug, Args)]
pub(crate) struct AbiArgs {
    #[command(subcommand)]
    pub(crate) subcommand: AbiSubcommand,
}

#[derive(Debug, Subcommand)]
pub(crate) enum AbiSubcommand {
    /// Emit the C ABI header (stdout when --out is omitted).
    Header(AbiIoArgs),
    /// Emit the ABI manifest JSON (stdout when --out is omitted).
    Dump(AbiIoArgs),
}

#[derive(Debug, Args)]
pub(crate) struct AbiIoArgs {
    #[command(flatten)]
    pub(crate) project: ProjectArgs,

    /// Output file path (defaults to stdout).
    #[arg(long = "out", value_name = "PATH")]
    pub(crate) out: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub(crate) struct GraphArgs {
    #[command(flatten)]
    pub(crate) project: ProjectArgs,

    /// Graph output format (`text`, `json` or `dot`).
    #[arg(long = "format", value_name = "FMT")]
    pub(crate) format: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct ExplainArgs {
    /// Diagnostic code to explain.
    #[arg(value_name = "CODE")]
    pub(crate) code: String,

    /// Optional language profile filter.
    #[arg(long = "profile", value_name = "PROFILE")]
    pub(crate) profile: Option<String>,
}

fn main() -> ExitCode {
    // Manifest validation resolves language profiles from the global catalog, so
    // every built-in frontend must be registered before the CLI reads a manifest.
    let _ = utiny_driver::RegisteredFrontends::builtin();
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let json_usage = json_format_requested(&args);

    let cli = match Cli::try_parse_from(std::iter::once(OsString::from("utiny")).chain(args)) {
        Ok(cli) => cli,
        Err(err) => return handle_clap_error(err, json_usage),
    };

    let result = match (cli.explain, cli.command) {
        (Some(code), None) => cmd_explain(&code, cli.profile.as_deref()),
        (Some(_), Some(_)) => Err(CliError::Usage(
            "--explain cannot be combined with a subcommand".to_owned(),
        )),
        (None, Some(Command::Check(args))) => cmd_check(args, &cli.global),
        (None, Some(Command::Build(args))) => cmd_build(*args, &cli.global),
        (None, Some(Command::Abi(abi))) => match abi.subcommand {
            AbiSubcommand::Header(args) => cmd_abi_header(args, &cli.global),
            AbiSubcommand::Dump(args) => cmd_abi_dump(args, &cli.global),
        },
        (None, Some(Command::Graph(args))) => cmd_graph(args, &cli.global),
        (None, Some(Command::Explain(args))) => cmd_explain(&args.code, args.profile.as_deref()),
        (None, None) => Err(CliError::Usage(
            "expected check, build, graph, abi, explain or --explain".to_owned(),
        )),
    };

    match result {
        Ok(code) => code,
        Err(CliError::Usage(message)) if json_usage => {
            eprintln!("{}", usage_json_line(&message));
            ExitCode::from(2)
        }
        Err(error) => error.report(),
    }
}

fn handle_clap_error(err: clap::Error, json_usage: bool) -> ExitCode {
    match err.kind() {
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
            print!("{err}");
            ExitCode::SUCCESS
        }
        _ => {
            let message = format_clap_error(&err);
            if json_usage {
                eprintln!("{}", usage_json_line(&message));
            } else {
                eprintln!("{message}\n{USAGE}");
            }
            ExitCode::from(2)
        }
    }
}

fn format_clap_error(err: &clap::Error) -> String {
    let rendered = err.to_string();
    let flag_name = |ctx: &ContextValue| -> Option<String> {
        let s = match ctx {
            ContextValue::String(s) => s.as_str(),
            _ => return None,
        };
        let token = s.split_whitespace().next()?;
        Some(token.to_owned())
    };

    if rendered.contains("cannot be used multiple times") {
        if let Some(arg) = err.get(ContextKind::InvalidArg).and_then(flag_name) {
            return format!("duplicate argument: {arg}");
        }
    }
    if err.kind() == ErrorKind::InvalidValue
        && rendered.contains("a value is required for")
        && let Some(arg) = err.get(ContextKind::InvalidArg).and_then(flag_name)
    {
        return format!("missing value for {arg}");
    }
    if err.kind() == ErrorKind::MissingRequiredArgument {
        if let Some(ContextValue::Strings(list)) = err.get(ContextKind::InvalidArg) {
            if let Some(first) = list.first() {
                if let Some(token) = first.split_whitespace().next() {
                    return format!("missing required argument {token}");
                }
            }
        }
    }
    if err.kind() == ErrorKind::InvalidSubcommand
        && let Some(ContextValue::String(sub)) = err.get(ContextKind::InvalidSubcommand)
    {
        if sub == "run" {
            return "`utiny run` has been removed with the built-in VM; build a native executable with `utiny build --out PATH` and execute it directly".to_owned();
        }
        if rendered.contains("utiny abi") {
            return format!("expected abi header or dump (got abi {sub})");
        }
    }
    if err.kind() == ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
        && rendered.contains("utiny abi")
    {
        return "expected abi header or dump".to_owned();
    }
    if rendered.contains("--error-format accepts short, human, json or json-compact") {
        return "--error-format accepts short, human, json or json-compact".to_owned();
    }
    rendered
        .lines()
        .next()
        .unwrap_or("invalid command-line arguments")
        .strip_prefix("error: ")
        .unwrap_or_else(|| rendered.lines().next().unwrap_or("invalid arguments"))
        .to_owned()
}

/// True when the command line explicitly requests a machine-readable JSON
/// diagnostic format (`--error-format json|json-compact`, before or after the
/// subcommand). Usage errors then surface as parseable JSON lines.
fn json_format_requested(args: &[OsString]) -> bool {
    let mut requested = false;
    let mut tokens = args.iter();
    while let Some(token) = tokens.next() {
        let Some(raw) = token.to_str() else {
            continue;
        };
        if let Some(value) = raw.strip_prefix("--error-format=") {
            requested = matches!(
                parse_error_format(value),
                Ok(ErrorFormat::Json | ErrorFormat::JsonCompact)
            );
        } else if raw == "--error-format" {
            if let Some(value) = tokens.next() {
                requested = value.to_str().is_some_and(|v| {
                    matches!(
                        parse_error_format(v),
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
fn usage_json_line(message: &str) -> String {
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

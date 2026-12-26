mod abi_commands;
mod render;

use abi_commands::cmd_abi;
use render::ErrorFormat;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use utiny_driver::artifact_io::{self, CommandError, DiagnosticReport, NativeArtifactIdentity};
use utiny_driver::diagnostics::MAX_DIAGNOSTICS_CAP;
use utiny_driver::{CacheMode, ProjectInput, Session};

mod check_build;
mod command_line;
mod options;
mod run_commands;
mod subcommand_help_fn;

use check_build::{NativeOpts, cmd_build, cmd_check, split_common_flags};
use command_line::{
    CommonOpts, Error, dispatch, parse_cache_max_bytes, parse_error_format, parse_jobs,
    parse_max_errors,
};
use options::{parse_options, report_identity, required, text_option, value_after};
use run_commands::{
    cmd_explain, cmd_graph, compiler_session, resolve_cli_project, split_native_flags,
};
use subcommand_help_fn::subcommand_help;

fn main() -> ExitCode {
    // Manifest validation resolves language profiles from the global catalog, so
    // every built-in frontend must be registered before the CLI reads a manifest.
    // `Session::new()` registers them too, but the manifest is loaded first.
    let _ = utiny_driver::RegisteredFrontends::builtin();
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let json_usage = command_line::json_format_requested(&args);
    let result = dispatch(args.into_iter());
    match result {
        Ok(code) => code,
        Err(command_line::Error::Usage(message)) if json_usage => {
            eprintln!("{}", command_line::usage_json_line(&message));
            ExitCode::from(2)
        }
        Err(error) => error.report(),
    }
}

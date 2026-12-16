mod abi_commands;
mod render;

use abi_commands::cmd_abi;
use render::ErrorFormat;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use utiny_driver::artifact_io::{
    self, ArtifactIdentity, CommandError, DEFAULT_MAX_FRAMES, DiagnosticReport, MAX_FRAME_BUDGET,
    MAX_STEP_BUDGET, RunLimits, RunOutcome, RunOutput,
};
use utiny_driver::diagnostics::MAX_DIAGNOSTICS_CAP;
use utiny_driver::{CacheMode, ProjectInput, Session};

mod check_build;
mod command_line;
mod info_commands;
mod native_flags;
mod options;
mod query_commands;
mod run_commands;
mod subcommand_help_fn;

use check_build::{cmd_build, cmd_check, split_common_flags};
use command_line::{
    CommonOpts, Error, dispatch, parse_cache_max_bytes, parse_error_format, parse_jobs,
    parse_max_errors,
};
use info_commands::cmd_info;
use native_flags::split_native_flags;
use options::{
    parse_options, report_identity, report_native_identity, required, run_options, text_option,
    value_after,
};
use query_commands::cmd_query;
use run_commands::{
    RunOptions, cmd_explain, cmd_graph, cmd_run, compiler_session, resolve_cli_project,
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

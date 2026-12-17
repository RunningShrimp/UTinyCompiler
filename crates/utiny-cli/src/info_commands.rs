use std::ffi::OsString;
use std::process::ExitCode;

use super::Error;
use super::options::{parse_options, text_option};
use utiny_backend::registry::BackendRegistry;
use utiny_driver::{RegisteredFrontends, SUPPORTED_TARGET_TRIPLES};

/// `utiny info` — read-only capability snapshot. `--format json` emits the
/// machine-readable form; both forms are deterministic byte-for-byte because
/// they derive only from static registry order (no timestamps, no I/O).
pub(crate) fn cmd_info(mut args: impl Iterator<Item = OsString>) -> Result<ExitCode, Error> {
    let [format] = parse_options(&mut args, ["--format"])?;
    let format = text_option(format.as_deref(), "--format")?;
    let profiles = RegisteredFrontends::builtin().profiles();
    let backends = BackendRegistry::builtin().backends();
    let emit_forms = ["exe", "obj", "staticlib", "cdylib", "llvm-ir", "c11", "asm"];
    match format {
        Some("json") => {
            let payload = serde_json::json!({
                "backends": backends,
                "diagnostic_schema": "v1",
                "emit_forms": emit_forms,
                "profiles": profiles,
                "target_triples": SUPPORTED_TARGET_TRIPLES,
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&payload).expect("info payload is serializable")
            );
        }
        Some(other) => {
            return Err(Error::Usage(format!(
                "unknown info format {other} (expected json)"
            )));
        }
        None => {
            println!("profiles: {}", profiles.join(", "));
            println!("target triples: {}", SUPPORTED_TARGET_TRIPLES.join(", "));
            println!("backends: {}", backends.join(", "));
            println!("emit forms: {}", emit_forms.join(", "));
            println!("diagnostic schema: v1");
        }
    }
    Ok(ExitCode::SUCCESS)
}

use std::fs;

use super::*;

pub(crate) fn cmd_abi(
    mut args: impl Iterator<Item = OsString>,
    opts: CommonOpts,
) -> Result<ExitCode, Error> {
    match args.next().as_deref().and_then(OsStr::to_str) {
        Some("header") => cmd_abi_header(args, &opts),
        Some(other) => Err(Error::Usage(format!(
            "expected abi header (got abi {other})"
        ))),
        None => Err(Error::Usage("expected abi header".to_owned())),
    }
}

fn cmd_abi_header(
    args: impl Iterator<Item = OsString>,
    opts: &CommonOpts,
) -> Result<ExitCode, Error> {
    let [manifest, root, ccdb, out] = parse_options(
        args,
        ["--manifest", "--root", "--compile-commands", "--out"],
    )?;
    let out = required(out.as_deref(), "--out")?;
    let error_format = opts.effective_error_format();
    let (input, base) = resolve_cli_project(
        manifest.as_deref(),
        root.as_deref(),
        ccdb.as_deref(),
        error_format,
    )?;
    let session = compiler_session(&base, opts);
    let header = session
        .abi_header(&input)
        .map_err(|report| Error::Report(report, error_format))?;
    let path = Path::new(out);
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|error| {
            Error::Io(format!(
                "cannot create output directory {}: {error}",
                parent.display()
            ))
        })?;
    }
    fs::write(path, header.as_bytes()).map_err(|error| {
        Error::Io(format!(
            "cannot write abi header to {}: {error}",
            path.display()
        ))
    })?;
    Ok(ExitCode::SUCCESS)
}

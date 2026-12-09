use std::fs;
use std::io::Write;

use super::*;

pub(crate) fn cmd_abi(
    mut args: impl Iterator<Item = OsString>,
    opts: CommonOpts,
) -> Result<ExitCode, Error> {
    match args.next().as_deref().and_then(OsStr::to_str) {
        Some("header") => cmd_abi_header(args, &opts),
        Some("dump") => cmd_abi_dump(args, &opts),
        Some(other) => Err(Error::Usage(format!(
            "expected abi header or dump (got abi {other})"
        ))),
        None => Err(Error::Usage("expected abi header or dump".to_owned())),
    }
}

fn write_output(path: &Path, contents: &[u8], what: &str) -> Result<(), Error> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|error| {
            Error::Io(format!(
                "cannot create output directory {}: {error}",
                parent.display()
            ))
        })?;
    }
    fs::write(path, contents).map_err(|error| {
        Error::Io(format!(
            "cannot write {what} to {}: {error}",
            path.display()
        ))
    })
}

fn cmd_abi_header(
    args: impl Iterator<Item = OsString>,
    opts: &CommonOpts,
) -> Result<ExitCode, Error> {
    let [manifest, root, ccdb, out] = parse_options(
        args,
        ["--manifest", "--root", "--compile-commands", "--out"],
    )?;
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
    match out.as_deref() {
        Some(out_path) => write_output(Path::new(out_path), header.as_bytes(), "abi header")?,
        None => std::io::stdout()
            .write_all(header.as_bytes())
            .map_err(|error| Error::Io(format!("cannot write abi header to stdout: {error}")))?,
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_abi_dump(
    args: impl Iterator<Item = OsString>,
    opts: &CommonOpts,
) -> Result<ExitCode, Error> {
    let [manifest, root, ccdb, out] = parse_options(
        args,
        ["--manifest", "--root", "--compile-commands", "--out"],
    )?;
    let error_format = opts.effective_error_format();
    let (input, base) = resolve_cli_project(
        manifest.as_deref(),
        root.as_deref(),
        ccdb.as_deref(),
        error_format,
    )?;
    let session = compiler_session(&base, opts);
    let manifest = session
        .abi_manifest(&input)
        .map_err(|report| Error::Report(report, error_format))?;
    match out {
        Some(out) => {
            write_output(Path::new(&out), manifest.as_bytes(), "abi manifest")?;
        }
        None => {
            std::io::stdout()
                .write_all(manifest.as_bytes())
                .map_err(|error| Error::Io(format!("cannot write abi manifest: {error}")))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

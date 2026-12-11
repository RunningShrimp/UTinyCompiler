use super::*;

pub(crate) fn split_common_flags(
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

pub(crate) fn cmd_check(
    args: impl Iterator<Item = OsString>,
    mut opts: CommonOpts,
) -> Result<ExitCode, Error> {
    let rest = split_common_flags(args, "check", &mut opts)?;
    let mut miri = false;
    let mut rest_options = Vec::new();
    for arg in rest {
        if arg.as_os_str() == std::ffi::OsStr::new("--miri") {
            if miri {
                return Err(Error::Usage(
                    "--miri may only be passed once to check".to_owned(),
                ));
            }
            miri = true;
        } else {
            rest_options.push(arg);
        }
    }
    let [manifest, root, ccdb] = parse_options(
        rest_options.into_iter(),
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
    let outcome = if miri {
        session.check_miri(&input)
    } else {
        session.check(&input)
    };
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

pub(crate) fn cmd_build(
    args: impl Iterator<Item = OsString>,
    mut opts: CommonOpts,
) -> Result<ExitCode, Error> {
    let rest = split_common_flags(args, "build", &mut opts)?;
    let (native, rest) = split_native_flags(rest)?;
    if native.target_triple.is_some() && !native.is_native() {
        return Err(Error::Usage(
            "--target-triple requires --target native".to_owned(),
        ));
    }
    // `--emit utir` under `--target native` emits the verified `.utir` envelope
    // (the same artifact as a plain build), so native-codegen-only flags have no
    // effect there and are rejected instead of being silently dropped.
    if native.is_native() && native.emit.as_deref() == Some("utir") {
        for (present, flag) in [
            (native.backend.is_some(), "--backend"),
            (native.cc.is_some(), "--cc"),
            (native.linker.is_some(), "--linker"),
            (!native.link_dirs.is_empty(), "-L"),
            (!native.link_libs.is_empty(), "-l"),
            (native.target_triple.is_some(), "--target-triple"),
        ] {
            if present {
                return Err(Error::Usage(format!(
                    "{flag} is not valid with --emit utir"
                )));
            }
        }
    }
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
    if native.is_native() && native.emit.as_deref() != Some("utir") {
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
/// to a standalone native artifact (unless `--emit utir` is given, which emits
/// the `.utir` envelope instead); defaults then apply (`llvm-ir` backend, exe
/// emit, opt 0, safety on). `--backend c11-emit` selects the SSA-LIR backend,
/// which also offers `--emit c11` for its intermediate C11 text.
#[derive(Debug, Clone, Default)]
pub(crate) struct NativeOpts {
    pub(crate) target: Option<String>,
    pub(crate) backend: Option<String>,
    pub(crate) emit: Option<String>,
    pub(crate) opt_level: Option<u8>,
    pub(crate) debug: bool,
    pub(crate) safety_checks: Option<bool>,
    pub(crate) cc: Option<PathBuf>,
    pub(crate) linker: Option<PathBuf>,
    pub(crate) link_dirs: Vec<PathBuf>,
    pub(crate) link_libs: Vec<String>,
    pub(crate) target_triple: Option<String>,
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
            // `--emit utir` never reaches `into_request`: `cmd_build` routes it
            // to the `.utir` envelope path before building a native request.
            Some(other) => {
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
            target_triple: self.target_triple,
        }
    }
}

use super::*;

/// Separates native-target flags (`--target/--backend/--emit/--opt-level/--debug/
/// --safety-checks/--cc/--linker`) from the remaining build arguments.
pub(crate) fn split_native_flags(
    args: Vec<OsString>,
) -> Result<(NativeOpts, Vec<OsString>), Error> {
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
            "--target-triple" => {
                let v = value_after(&mut iter, "--target-triple")?;
                native.target_triple = Some(v.to_string_lossy().into_owned());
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

pub(crate) fn cmd_run(
    args: impl Iterator<Item = OsString>,
    mut opts: CommonOpts,
) -> Result<ExitCode, Error> {
    let rest = split_common_flags(args, "run", &mut opts)?;
    let options = run_options(rest.into_iter())?;
    let err_fmt = opts.effective_error_format();
    if let Some(code) = options.run_explore(err_fmt)? {
        return Ok(code);
    }
    let run_result = if options.miri {
        artifact_io::run_any_miri(
            options.path()?,
            options.snapshot()?,
            options.digest()?,
            options.limits()?,
            options.max_frames()?,
        )
    } else {
        artifact_io::run_any_with_frame_limit(
            options.path()?,
            options.snapshot()?,
            options.digest()?,
            options.limits()?,
            options.max_frames()?,
        )
    };
    let (identity, outcome) =
        run_result.map_err(|err| Error::Report(DiagnosticReport::from(err), err_fmt))?;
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

pub(crate) fn cmd_graph(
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

pub(crate) fn cmd_explain(mut args: impl Iterator<Item = OsString>) -> Result<ExitCode, Error> {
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

pub(crate) fn resolve_cli_project(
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

pub(crate) fn compiler_session(base_dir: &Path, opts: &CommonOpts) -> Session {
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

pub(crate) struct RunOptions {
    pub(crate) artifact: Option<OsString>,
    pub(crate) snapshot: Option<OsString>,
    pub(crate) digest: Option<OsString>,
    pub(crate) max_steps: Option<OsString>,
    pub(crate) max_frames: Option<OsString>,
    pub(crate) miri: bool,
    pub(crate) explore: bool,
    pub(crate) explore_max_schedules: Option<OsString>,
}

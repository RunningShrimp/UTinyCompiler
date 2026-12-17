use super::*;

/// Separates native-target flags (`--target/--backend/--emit/--opt-level/
/// --debug/--safety-checks/--cc/--linker/--cc-arg`) from the remaining build
/// arguments. `--cc-arg FLAG` (FEAT-F-02) is repeatable and accepts both the
/// space and `=` forms; a FLAG starting with `--` must use the `=` form,
/// matching the value grammar of `value_after`.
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
                    "llvm-ir" | "c11-emit" | "asm-emit" => native.backend = Some(b),
                    _ => {
                        return Err(Error::Usage(format!(
                            "--backend accepts llvm-ir|c11-emit|asm-emit (got {b})"
                        )));
                    }
                }
            }
            "--emit" => {
                let v = value_after(&mut iter, "--emit")?;
                let e = v.to_string_lossy().into_owned();
                match e.as_str() {
                    "utir" | "exe" | "obj" | "staticlib" | "cdylib" | "llvm-ir" | "c11" | "asm" => {
                        native.emit = Some(e)
                    }
                    _ => {
                        return Err(Error::Usage(format!(
                            "--emit accepts utir|exe|obj|staticlib|cdylib|llvm-ir|c11|asm (got {e})"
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
            "--cc-arg" => {
                let v = value_after(&mut iter, "--cc-arg")?;
                native.cc_args.push(v.to_string_lossy().into_owned());
            }
            _ if s.starts_with("--cc-arg=") => {
                let flag = s.strip_prefix("--cc-arg=").unwrap_or_default().to_owned();
                if flag.is_empty() {
                    return Err(Error::Usage(
                        "--cc-arg requires a non-empty FLAG".to_owned(),
                    ));
                }
                native.cc_args.push(flag);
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
    /// Downstream compiler flags (`--cc-arg`, FEAT-F-02): appended verbatim to
    /// every downstream compile command; never passed to a link command.
    pub(crate) cc_args: Vec<String>,
}

impl NativeOpts {
    pub(crate) fn is_native(&self) -> bool {
        self.target.as_deref() == Some("native")
    }

    /// `--cc-arg` only reaches a downstream compiler through a native build
    /// whose emit form actually compiles objects (`exe`/`obj`/`staticlib`/
    /// `cdylib`). Without `--target native`, or with the `utir`/`llvm-ir`/`c11`
    /// emits, the flags would be silently dropped, so they are rejected as a
    /// usage error instead (FEAT-F-02).
    pub(crate) fn ensure_cc_args_usable(&self) -> Result<(), Error> {
        if self.cc_args.is_empty() {
            return Ok(());
        }
        if !self.is_native() {
            return Err(Error::Usage("--cc-arg requires --target native".to_owned()));
        }
        if let Some(emit) = self
            .emit
            .as_deref()
            .filter(|emit| matches!(*emit, "utir" | "llvm-ir" | "c11" | "asm"))
        {
            return Err(Error::Usage(format!(
                "--cc-arg is not valid with --emit {emit}"
            )));
        }
        Ok(())
    }

    pub(crate) fn into_request(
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
            Some("asm") => utiny_backend::spi::EmitKind::Asm,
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
            cc_args: self.cc_args,
        }
    }
}

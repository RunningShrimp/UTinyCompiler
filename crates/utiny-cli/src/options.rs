use super::*;

impl RunOptions {
    pub(crate) fn path(&self) -> Result<&Path, Error> {
        Ok(Path::new(required(self.artifact.as_deref(), "--artifact")?))
    }

    pub(crate) fn snapshot(&self) -> Result<Option<&str>, Error> {
        text_option(self.snapshot.as_deref(), "--expect-snapshot")
    }

    pub(crate) fn digest(&self) -> Result<Option<&str>, Error> {
        text_option(self.digest.as_deref(), "--expect-digest")
    }

    pub(crate) fn limits(&self) -> Result<RunLimits, Error> {
        Ok(
            match budget(self.max_steps.as_deref(), "--max-steps", MAX_STEP_BUDGET)? {
                Some(max_steps) => RunLimits { max_steps },
                None => RunLimits::default(),
            },
        )
    }

    pub(crate) fn max_frames(&self) -> Result<usize, Error> {
        Ok(budget(
            self.max_frames.as_deref(),
            "--max-frames",
            MAX_FRAME_BUDGET as u64,
        )?
        .map_or(DEFAULT_MAX_FRAMES, |value| value as usize))
    }

    pub(crate) fn explore_config(&self) -> Result<artifact_io::ExploreConfig, Error> {
        let mut config = artifact_io::ExploreConfig::default();
        if let Some(raw) = self.explore_max_schedules.as_deref() {
            let value = text_option(Some(raw), "--explore-max-schedules")?
                .expect("explore-max-schedules value is present");
            let schedules: usize = value.parse().map_err(|_| {
                Error::Usage("--explore-max-schedules requires a positive integer".to_owned())
            })?;
            if schedules == 0 {
                return Err(Error::Usage(
                    "--explore-max-schedules requires a positive integer".to_owned(),
                ));
            }
            config.max_schedules = schedules;
        }
        Ok(config)
    }

    /// Runs the explore-concurrency path when requested; `None` means the
    /// plain or miri run path should proceed.
    pub(crate) fn run_explore(&self, err_fmt: ErrorFormat) -> Result<Option<ExitCode>, Error> {
        if self.miri && self.explore {
            return Err(Error::Usage(
                "--miri and --explore-concurrency are mutually exclusive".to_owned(),
            ));
        }
        if !self.explore {
            return Ok(None);
        }
        let (identity, report) = artifact_io::run_any_explore(
            self.path()?,
            self.snapshot()?,
            self.digest()?,
            self.limits()?,
            self.max_frames()?,
            self.explore_config()?,
        )
        .map_err(|err| Error::Report(DiagnosticReport::from(err), err_fmt))?;
        report_identity(&identity);
        println!(
            "explore_report: explored={} completed={} deadlocked={} budget_exhausted={} truncated={}",
            report.schedules_explored,
            report.completed,
            report.deadlocked.len(),
            report.budget_exhausted,
            report.truncated
        );
        for (index, trace) in report.deadlocked.iter().enumerate() {
            let decisions: Vec<String> = trace
                .decisions
                .iter()
                .map(|decision| decision.to_string())
                .collect();
            println!(
                "explore_deadlock[{}]: decisions=[{}]",
                index,
                decisions.join(",")
            );
            for site in &trace.blocked {
                println!(
                    "explore_deadlock[{}]: blocked {}:{}:{}",
                    index, site.file, site.start, site.end
                );
            }
        }
        Ok(Some(ExitCode::SUCCESS))
    }
}

pub(crate) fn run_options(args: impl Iterator<Item = OsString>) -> Result<RunOptions, Error> {
    let mut miri = false;
    let mut explore = false;
    let rest: Vec<OsString> = args
        .filter(|argument| {
            if argument == "--miri" {
                miri = true;
                false
            } else if argument == "--explore-concurrency" {
                explore = true;
                false
            } else {
                true
            }
        })
        .collect();
    let [
        artifact,
        snapshot,
        digest,
        max_steps,
        max_frames,
        explore_max_schedules,
    ] = parse_options(
        rest.into_iter(),
        [
            "--artifact",
            "--expect-snapshot",
            "--expect-digest",
            "--max-steps",
            "--max-frames",
            "--explore-max-schedules",
        ],
    )?;
    Ok(RunOptions {
        artifact,
        snapshot,
        digest,
        max_steps,
        max_frames,
        miri,
        explore,
        explore_max_schedules,
    })
}

pub(crate) fn parse_options<const N: usize>(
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

pub(crate) fn value_after(
    args: &mut impl Iterator<Item = OsString>,
    name: &str,
) -> Result<OsString, Error> {
    args.next()
        .filter(|value| !value.is_empty() && !value.as_encoded_bytes().starts_with(b"--"))
        .ok_or_else(|| Error::Usage(format!("missing value for {name}")))
}

pub(crate) fn required<'a>(value: Option<&'a OsStr>, name: &str) -> Result<&'a OsStr, Error> {
    value.ok_or_else(|| Error::Usage(format!("missing required argument {name}")))
}

pub(crate) fn text_option<'a>(
    value: Option<&'a OsStr>,
    name: &str,
) -> Result<Option<&'a str>, Error> {
    value
        .map(|value| {
            value
                .to_str()
                .ok_or_else(|| Error::Usage(format!("{name} requires a UTF-8 value")))
        })
        .transpose()
}

pub(crate) fn budget(
    value: Option<&OsStr>,
    name: &str,
    maximum: u64,
) -> Result<Option<u64>, Error> {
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

pub(crate) fn report_identity(identity: &ArtifactIdentity) {
    println!("target: {}", identity.target);
    println!("snapshot_id: {}", identity.snapshot_id);
    println!("artifact_digest: {}", identity.artifact_digest);
}

/// Native build identity report: the base identity lines plus the downstream
/// compiler argument set actually applied (`--cc-arg`, FEAT-F-02), so the
/// utiny-stage vs downstream-stage boundary stays auditable. Nothing is
/// printed when no cc argument was supplied, keeping arg-less output
/// byte-identical to the pre-F-02 report.
pub(crate) fn report_native_identity(identity: &ArtifactIdentity, cc_args: &[String]) {
    report_identity(identity);
    if cc_args.is_empty() {
        return;
    }
    println!("cc_args: {}", cc_args.len());
    for (index, arg) in cc_args.iter().enumerate() {
        println!("cc_arg[{index}]: {arg}");
    }
}

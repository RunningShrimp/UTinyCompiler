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
}

pub(crate) fn run_options(args: impl Iterator<Item = OsString>) -> Result<RunOptions, Error> {
    let mut miri = false;
    let rest: Vec<OsString> = args
        .filter(|argument| {
            if argument == "--miri" {
                miri = true;
                false
            } else {
                true
            }
        })
        .collect();
    let [artifact, snapshot, digest, max_steps, max_frames] = parse_options(
        rest.into_iter(),
        [
            "--artifact",
            "--expect-snapshot",
            "--expect-digest",
            "--max-steps",
            "--max-frames",
        ],
    )?;
    Ok(RunOptions {
        artifact,
        snapshot,
        digest,
        max_steps,
        max_frames,
        miri,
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

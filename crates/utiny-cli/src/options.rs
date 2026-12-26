use super::*;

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

pub(crate) fn report_identity(identity: &NativeArtifactIdentity) {
    println!("target: {}", identity.target);
    println!("snapshot_id: {}", identity.snapshot_id);
    println!("artifact_digest: {}", identity.artifact_digest);
}

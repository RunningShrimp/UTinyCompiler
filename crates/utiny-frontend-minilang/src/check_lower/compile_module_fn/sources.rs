use super::*;

pub(super) fn load_sources<'a>(
    ctx: &'a UnitCompileContext<'a>,
    sorted_files: &[String],
    bag: &mut DiagnosticBag,
) -> (BTreeMap<String, &'a str>, String) {
    let mut sources: BTreeMap<String, &str> = BTreeMap::new();
    let mut file_digests: Vec<String> = Vec::with_capacity(sorted_files.len());
    let mut digest_buf = Vec::new();
    digest_buf.extend_from_slice(b"utiny.minilang.v01.unit.key.v1\0");
    digest_buf.extend_from_slice(ctx.module.module_id.as_bytes());
    digest_buf.push(0);

    for fpath in sorted_files {
        let Some(cf) = ctx
            .workspace
            .snapshot
            .files
            .iter()
            .find(|f| f.logical_path == *fpath)
        else {
            bag.push_boxed(Diagnostic::project_config(
                "E-PROJECT-MISSING-FILE",
                format!("module file missing from workspace snapshot: {fpath}"),
                "ensure all module files are captured in workspace snapshot",
            ));
            continue;
        };
        let Ok(src) = std::str::from_utf8(&cf.bytes) else {
            bag.push_boxed(Diagnostic::project_config(
                "E-INPUT-UTF8",
                format!("source file is not valid UTF-8: {fpath}"),
                "save source files as UTF-8",
            ));
            continue;
        };
        sources.insert(fpath.clone(), src);
        digest_buf.extend_from_slice(b"file:");
        digest_buf.extend_from_slice(fpath.as_bytes());
        digest_buf.push(b'=');
        digest_buf.extend_from_slice(cf.digest.as_bytes());
        digest_buf.push(b'\n');
        file_digests.push(cf.digest.clone());
    }

    let source_digest = if file_digests.len() == 1 {
        file_digests.remove(0)
    } else {
        digest_bytes(&digest_buf)
    };

    (sources, source_digest)
}

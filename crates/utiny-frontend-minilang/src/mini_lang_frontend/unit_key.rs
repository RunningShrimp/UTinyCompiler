use super::*;

pub(super) fn prepare_unit_key(
    ws: &WorkspaceSnapshot,
    module: &ModuleSnapshot,
    dep_interfaces: &BTreeMap<String, String>,
) -> Result<UnitCacheInput, DiagnosticBag> {
    let mut key_buf = Vec::new();
    key_buf.extend_from_slice(b"utiny.minilang.v01.unit.key.v1\0");
    key_buf.extend_from_slice(module.module_id.as_bytes());
    key_buf.push(0);

    let mut sorted_files = module.files.clone();
    sorted_files.sort();

    let mut file_digests = Vec::with_capacity(sorted_files.len());
    let mut bag = DiagnosticBag::default();
    for fpath in &sorted_files {
        let Some(cf) = ws.snapshot.files.iter().find(|f| f.logical_path == *fpath) else {
            bag.push_boxed(Diagnostic::project_config(
                "E-PROJECT-MISSING-FILE",
                format!("module file missing from workspace snapshot: {fpath}"),
                "ensure all module files are captured in workspace snapshot",
            ));
            continue;
        };
        if std::str::from_utf8(&cf.bytes).is_err() {
            bag.push_boxed(Diagnostic::project_config(
                "E-INPUT-UTF8",
                format!("source file is not valid UTF-8: {fpath}"),
                "save source files as UTF-8",
            ));
            continue;
        }
        key_buf.extend_from_slice(b"file:");
        key_buf.extend_from_slice(fpath.as_bytes());
        key_buf.push(b'=');
        key_buf.extend_from_slice(cf.digest.as_bytes());
        key_buf.push(b'\n');
        file_digests.push(cf.digest.clone());
    }
    if bag.has_errors() {
        return Err(bag);
    }

    let source_digest = if file_digests.len() == 1 {
        file_digests.remove(0)
    } else {
        digest_bytes(&key_buf)
    };

    // Include sorted direct dependency InterfaceDigests so private upstream body changes
    // preserve identical downstream cache keys (Early Cutoff).
    for (dep_id, dep_iface) in dep_interfaces {
        key_buf.extend_from_slice(b"dep:");
        key_buf.extend_from_slice(dep_id.as_bytes());
        key_buf.push(b'=');
        key_buf.extend_from_slice(dep_iface.as_bytes());
        key_buf.push(b'\n');
    }

    Ok(UnitCacheInput {
        source_digest,
        cache_key_material: key_buf,
    })
}

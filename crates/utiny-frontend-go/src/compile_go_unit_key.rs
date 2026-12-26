use std::collections::BTreeMap;

use utiny_base::diagnostic::Diagnostic;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::source::digest_bytes;
use utiny_base::workspace_model::{ModuleSnapshot, WorkspaceSnapshot};
use utiny_frontend_spi::facts::AnalysisFacts;
use utiny_frontend_spi::spi::{FrontendUnitOutput, UnitCacheInput};

// ============================================================================
// ModularV2 unit cache key (P3.2d): content-addressed early cutoff inputs.
// ============================================================================

/// Deterministic unit cache key: module id + sorted per-file digests + the
/// interface digests of every direct dependency (Early Cutoff, using a
/// go-specific domain tag).
pub fn prepare_go_unit_key(
    ws: &WorkspaceSnapshot,
    module: &ModuleSnapshot,
    dep_interfaces: &BTreeMap<String, String>,
) -> Result<UnitCacheInput, DiagnosticBag> {
    let mut key_buf = Vec::new();
    key_buf.extend_from_slice(b"utiny.go1.v03.unit.key.v1\0");
    key_buf.extend_from_slice(module.module_id.as_bytes());
    key_buf.push(0);
    key_buf.extend_from_slice(if ws.stdlib {
        b"stdlib=1\n"
    } else {
        b"stdlib=0\n"
    });
    if let Some(mp) = &ws.module_path {
        key_buf.extend_from_slice(b"modpath:");
        key_buf.extend_from_slice(mp.as_bytes());
        key_buf.push(b'\n');
    }

    let mut sorted_files = module.files.clone();
    sorted_files.sort();

    let mut file_digests = Vec::with_capacity(sorted_files.len());
    let mut bag = DiagnosticBag::default();
    for fpath in &sorted_files {
        let Some(cf) = ws.snapshot.files.iter().find(|f| &f.logical_path == fpath) else {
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

/// Failure output: no module IR, but the collected diagnostics must still
/// reach the workspace surface (dropping them would let broken programs pass).
pub(crate) fn failed_out(
    module_id: &str,
    bag: DiagnosticBag,
    facts: &AnalysisFacts,
) -> FrontendUnitOutput {
    FrontendUnitOutput {
        module_id: module_id.to_owned(),
        source_digest: String::new(),
        interface_digest: String::new(),
        module_ir: None,
        facts: facts.clone(),
        diagnostics: bag,
    }
}

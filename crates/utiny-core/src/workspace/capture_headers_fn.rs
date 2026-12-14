use super::capture_workspace_fn::capture_regular_file;
use super::*;

/// Captures every header a workspace actually reaches: the include closure
/// of its translation units and forced includes, plus the include-dir
/// surface (direct children of the include dirs).
pub(super) fn capture_workspace_headers(
    canon_root: &Path,
    files: &[CapturedFile],
    cfg: &WorkspaceConfig,
    header_exts: &[String],
) -> DiagnosticResult<Vec<CapturedFile>> {
    let mut universe = BTreeSet::new();
    walk_headers_by_ext(canon_root, canon_root, header_exts, &mut universe)?;
    let mut seeds = Vec::new();
    for f in files {
        seeds.push((
            f.logical_path.clone(),
            String::from_utf8_lossy(&f.bytes).into_owned(),
        ));
    }
    universe.extend(seeds.iter().map(|(n, _)| n.clone()));
    let dirs = workspace_include_dirs(cfg);
    extend_seeds_with_forced_includes(
        canon_root,
        &universe,
        &mut seeds,
        &cfg.forced_includes,
        &dirs,
    );
    let mut captured = include_closure(canon_root, &universe, &seeds, header_exts, &dirs)?;
    captured.extend(include_dir_surface(canon_root, &dirs, header_exts));
    let mut headers = Vec::new();
    let mut seen_physical = BTreeSet::new();
    for rel in captured {
        headers.push(capture_regular_file(canon_root, &rel, &mut seen_physical)?);
    }
    headers.sort_by(|a, b| a.logical_path.as_bytes().cmp(b.logical_path.as_bytes()));
    Ok(headers)
}

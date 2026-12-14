use super::*;

/// Union of workspace and module include directories, in resolution order.
/// The C frontend resolves per module as `[workspace, module]`; one merged
/// list keeps the prefix order, so every hit is identical for any module
/// prefix and the tail only over-approximates (extra captures are inert).
pub(super) fn workspace_include_dirs(cfg: &WorkspaceConfig) -> Vec<String> {
    let mut dirs = cfg.include_dirs.clone();
    for m in &cfg.modules {
        dirs.extend(m.include_dirs.iter().cloned());
    }
    dirs
}

/// Mirror of the C preprocessor's `normalize_rel_path`
/// (utiny-frontend-cpreproc `pp_text_utils.rs:218`): CurDir components are
/// dropped, ParentDir pops the previous component, the rest join with `/`.
fn normalize_rel(path: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                parts.pop();
            }
            std::path::Component::Normal(s) => {
                parts.push(s.to_string_lossy().into_owned());
            }
            _ => {}
        }
    }
    parts.join("/")
}

/// Headers that sit directly inside a configured include directory are part
/// of the public interface surface even when nothing includes them yet.
pub(crate) fn include_dir_surface(
    canon_root: &Path,
    dirs: &[String],
    header_exts: &[String],
) -> BTreeSet<String> {
    let mut surface = BTreeSet::new();
    for dir in dirs {
        let trimmed = dir.trim();
        let dir_path = if trimmed.is_empty() || trimmed == "." {
            canon_root.to_path_buf()
        } else {
            canon_root.join(trimmed)
        };
        let Ok(entries) = std::fs::read_dir(&dir_path) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() || !file_type.is_file() {
                continue;
            };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') {
                continue;
            };
            let Some(dot) = name.rfind('.') else {
                continue;
            };
            if !header_exts.iter().any(|ext| {
                let bare = ext.trim_start_matches('.');
                name[dot + 1..].eq_ignore_ascii_case(bare)
            }) {
                continue;
            };
            let rel = if trimmed.is_empty() || trimmed == "." {
                name.into_owned()
            } else {
                format!("{trimmed}/{name}")
            };
            surface.insert(normalize_rel(Path::new(&rel)));
        }
    }
    surface
}

/// Lexical `#include` operands in `text` as `(target, is_angle)`, per line,
/// with line and block comments stripped first (the preprocessor sees
/// directives only outside comments). Unterminated operands are skipped;
/// the real preprocessor reports them and the closure is irrelevant there.
fn scan_include_operands(text: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut in_block = false;
    for raw in text.lines() {
        let mut line = String::with_capacity(raw.len());
        let mut rest = raw;
        loop {
            if in_block {
                match rest.find("*/") {
                    Some(i) => {
                        in_block = false;
                        rest = &rest[i + 2..];
                    }
                    None => {
                        break;
                    }
                }
                continue;
            }
            match (rest.find("//"), rest.find("/*")) {
                (Some(c), _) if rest.find("/*").is_none_or(|b| c < b) => {
                    line.push_str(&rest[..c]);
                    break;
                }
                (_, Some(b)) => {
                    line.push_str(&rest[..b]);
                    rest = &rest[b + 2..];
                    in_block = true;
                }
                _ => {
                    line.push_str(rest);
                    rest = "";
                }
            }
            if rest.is_empty() {
                break;
            }
        }
        let trimmed = line.trim_start();
        let Some(after_hash) = trimmed.strip_prefix('#') else {
            continue;
        };
        let after_hash = after_hash.trim_start();
        let Some(after_kw) = after_hash.strip_prefix("include") else {
            continue;
        };
        let after_kw = after_kw.trim_start();
        if let Some(body) = after_kw.strip_prefix('<') {
            if let Some(end) = body.find('>') {
                out.push((body[..end].trim().to_owned(), true));
            }
        } else if let Some(body) = after_kw.strip_prefix('"') {
            if let Some(end) = body.find('"') {
                out.push((body[..end].trim().to_owned(), false));
            }
        }
    }
    out
}

/// Mirror of `Preprocessor::resolve_header` (utiny-frontend-cpreproc
/// `handle_define.rs:143`): quoted form tries the including file's directory
/// first, then the include dirs in order; angled form only the include dirs;
/// a dir of "." or "" resolves against the root. Step 3 of the original
/// (bare and `<virtual>` stdlib keys) resolves only keys the frontend
/// injects from `utiny-stdlib`, never workspace files, so it is absent here.
fn resolve_operand(
    universe: &BTreeSet<String>,
    dirs: &[String],
    current: &str,
    target: &str,
    is_angle: bool,
) -> Option<String> {
    if !is_angle {
        if let Some(parent) = Path::new(current).parent() {
            let p = normalize_rel(&parent.join(target));
            if universe.contains(&p) {
                return Some(p);
            }
        }
    }
    for dir in dirs {
        let joined = if dir == "." || dir.is_empty() {
            Path::new(target).to_path_buf()
        } else {
            Path::new(dir).join(target)
        };
        let norm = normalize_rel(&joined);
        if universe.contains(&norm) {
            return Some(norm);
        }
    }
    None
}

/// Lexical include closure of `seeds` over `universe` (workspace-relative
/// header paths plus the seed files themselves). Sound because the C/C++
/// preprocessor never macro-expands an include operand (such forms are
/// rejected outright), so the reachable set is exactly this fixed point.
/// Unresolvable operands are skipped: they map to frontend
/// E-PP-INCLUDE-NOT-FOUND diagnostics and cannot affect passing builds.
pub(super) fn include_closure(
    canon_root: &Path,
    universe: &BTreeSet<String>,
    seeds: &[(String, String)],
    header_exts: &[String],
    dirs: &[String],
) -> DiagnosticResult<BTreeSet<String>> {
    let mut closure: BTreeSet<String> = BTreeSet::new();
    // Seeds that are themselves headers (forced includes) are captured too:
    // the frontend must find them even when nothing includes them.
    for (name, _) in seeds {
        let Some(dot) = name.rfind('.') else {
            continue;
        };
        let bare = &name[dot + 1..];
        if header_exts
            .iter()
            .any(|ext| bare.eq_ignore_ascii_case(ext.trim_start_matches('.')))
        {
            closure.insert(name.clone());
        }
    }
    let mut queued: BTreeSet<String> = seeds.iter().map(|(n, _)| n.clone()).collect();
    let mut queue: Vec<(String, String)> = seeds.to_vec();
    while let Some((logical, text)) = queue.pop() {
        for (target, is_angle) in scan_include_operands(&text) {
            let Some(next) = resolve_operand(universe, dirs, &logical, &target, is_angle) else {
                continue;
            };
            if !closure.contains(&next) && universe.contains(&next) && queued.insert(next.clone()) {
                closure.insert(next.clone());
                if let Some((_, seed_text)) = seeds.iter().find(|(n, _)| n == &next) {
                    queue.push((next, seed_text.clone()));
                    continue;
                }
                let bytes = fs::read(canon_root.join(&next)).map_err(|error| {
                    Diagnostic::project_config(
                        "E-PROJECT-DISCOVERY",
                        format!("cannot read header {next}: {error}"),
                        "ensure workspace headers are readable",
                    )
                })?;
                queue.push((next, String::from_utf8_lossy(&bytes).into_owned()));
            }
        }
    }
    Ok(closure)
}

/// Forced includes are build inputs, not discovered includes: resolve each
/// operand root-relative (the `-include` convention) or through the include
/// dirs, and seed the closure with its own include tree.
pub(super) fn extend_seeds_with_forced_includes(
    canon_root: &Path,
    universe: &BTreeSet<String>,
    seeds: &mut Vec<(String, String)>,
    forced: &[String],
    dirs: &[String],
) {
    for inc in forced {
        let trimmed = inc.trim();
        let mut resolved = None;
        let rel = normalize_rel(Path::new(trimmed));
        if universe.contains(&rel) {
            resolved = Some(rel);
        } else {
            for dir in dirs {
                let joined = if dir == "." || dir.is_empty() {
                    Path::new(trimmed).to_path_buf()
                } else {
                    Path::new(dir).join(trimmed)
                };
                let norm = normalize_rel(&joined);
                if universe.contains(&norm) {
                    resolved = Some(norm);
                    break;
                }
            }
        }
        let Some(rel) = resolved else {
            continue;
        };
        if seeds.iter().any(|(n, _)| *n == rel) {
            continue;
        };
        if let Ok(bytes) = std::fs::read(canon_root.join(&rel)) {
            seeds.push((rel, String::from_utf8_lossy(&bytes).into_owned()));
        }
    }
}

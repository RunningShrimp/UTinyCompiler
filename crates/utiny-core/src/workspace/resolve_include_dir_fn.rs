use super::*;

/// Include directories accept the project-root spelling `"."` (`-I.`); every
/// other include directory must stay a safe root-relative path.
pub(super) fn validate_include_dir_path(path: &str) -> DiagnosticResult<()> {
    if path == "." {
        Ok(())
    } else {
        validate_logical_path(path)
    }
}

pub(super) fn resolve_include_dir(
    canon_root: &Path,
    base_dir: &Path,
    inc: &str,
) -> DiagnosticResult<Option<String>> {
    let raw = PathBuf::from(inc);
    let joined = if raw.is_absolute() {
        raw
    } else {
        base_dir.join(raw)
    };
    if !joined.exists() {
        return Ok(None);
    }
    let meta = fs::symlink_metadata(&joined).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-DISCOVERY",
            format!("include dir {inc} cannot be read: {error}"),
            "check -I include directories",
        )
    })?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-NONREGULAR-FILE",
            format!("include path is not a regular directory: {inc}"),
            "avoid symlink include directories",
        ));
    }
    let phys = joined.canonicalize().map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-PATH-ESCAPE",
            format!("include dir {inc} cannot be resolved: {error}"),
            "keep include directories within the project root",
        )
    })?;
    let rel = phys.strip_prefix(canon_root).map_err(|_| {
        Diagnostic::project_config(
            "E-PROJECT-PATH-ESCAPE",
            format!("include dir escapes project root: {inc}"),
            "keep all -I include directories within the project root",
        )
    })?;
    let s = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
    if s.is_empty() {
        Ok(Some(".".to_owned()))
    } else {
        Ok(Some(s))
    }
}

pub(super) fn parse_go_mod_module_path(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.split("//").next().unwrap_or("").trim();
        if let Some(rest) = trimmed.strip_prefix("module") {
            if rest.starts_with(char::is_whitespace) {
                let path = rest.trim().trim_matches('"');
                if !path.is_empty() && !path.contains(char::is_whitespace) {
                    return Some(path.to_owned());
                }
            }
        }
    }
    None
}

pub(super) fn should_skip_dir_name(name: &str) -> bool {
    name.starts_with('.')
        || name.starts_with('_')
        || matches!(name, "vendor" | "testdata" | "target" | "node_modules")
}

pub(super) fn walk_go_packages(
    canon_root: &Path,
    dir: &Path,
    out: &mut BTreeMap<String, Vec<String>>,
) -> DiagnosticResult<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-DISCOVERY",
                format!("cannot read directory {}: {error}", dir.display()),
                "ensure workspace directories are readable",
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-DISCOVERY",
                format!("directory iteration failed: {error}"),
                "ensure workspace directories are readable",
            )
        })?;
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-DISCOVERY",
                format!("cannot stat {}: {error}", path.display()),
                "ensure workspace entries are accessible",
            )
        })?;
        if meta.file_type().is_symlink() {
            if name.ends_with(".go") || meta.is_dir() {
                return Err(Diagnostic::project_config(
                    "E-PROJECT-NONREGULAR-FILE",
                    format!("symlink is disallowed in workspace discovery: {name}"),
                    "replace symlinks with regular files inside the project root",
                ));
            }
            continue;
        }
        if meta.is_dir() {
            if should_skip_dir_name(&name) {
                continue;
            }
            walk_go_packages(canon_root, &path, out)?;
        } else if meta.is_file() && name.ends_with(".go") && !name.ends_with("_test.go") {
            let bytes = fs::read(&path).unwrap_or_default();
            if !go_build_tags_compatible(&bytes) {
                continue;
            }
            let rel_path = path
                .strip_prefix(canon_root)
                .expect("under root")
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let rel_dir = path
                .parent()
                .and_then(|p| p.strip_prefix(canon_root).ok())
                .map(|p| {
                    p.components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/")
                })
                .unwrap_or_default();
            out.entry(rel_dir).or_default().push(rel_path);
        }
    }
    Ok(())
}

pub(super) fn go_build_tags_compatible(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return true;
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("package ") {
            break;
        }
        if let Some(expr) = trimmed.strip_prefix("//go:build ") {
            let e = expr.trim();
            let has_cgo = e
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .any(|tok| tok == "cgo");
            if e == "ignore"
                || e == "!go1.18"
                || e.contains("windows")
                || e.contains("plan9")
                || e.contains("js")
                || e.contains("wasm")
                || has_cgo
            {
                return false;
            }
        }
    }
    true
}

/// Every regular file under the root, workspace-relative. This is the
/// membership universe for `#include` resolution: GCC looks a quoted include
/// up in the including file's directory for any file name (kernel
/// `#include "percpu-km.c"`, mm/percpu.c:1576), not only for header
/// extensions. Only files the include closure actually reaches get their
/// bytes captured, so this stays a path set, never a content map.
pub(super) fn walk_all_regular_files(
    canon_root: &Path,
    dir: &Path,
    out: &mut BTreeSet<String>,
) -> DiagnosticResult<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-DISCOVERY",
                format!("cannot read directory {}: {error}", dir.display()),
                "ensure workspace directories are readable",
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-DISCOVERY",
                format!("directory iteration failed: {error}"),
                "ensure workspace directories are readable",
            )
        })?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if should_skip_dir_name(&name) {
                continue;
            }
            walk_all_regular_files(canon_root, &path, out)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(canon_root)
                .expect("under root")
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            out.insert(rel);
        }
    }
    Ok(())
}

pub(super) fn split_define(raw: &str) -> (String, String) {
    if let Some((k, v)) = raw.split_once('=') {
        (k.to_owned(), v.to_owned())
    } else {
        (raw.to_owned(), "1".to_owned())
    }
}

pub(super) fn split_command_line(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = cmd.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {
                if c == '\\' {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                } else {
                    cur.push(c);
                }
            }
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

pub(super) fn hash_str(hasher: &mut Sha256, value: &str) {
    let bytes = value.as_bytes();
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

pub(super) fn is_cpp_source_ext(path: &str) -> bool {
    path.ends_with(".cpp")
        || path.ends_with(".cc")
        || path.ends_with(".cxx")
        || path.ends_with(".C")
}

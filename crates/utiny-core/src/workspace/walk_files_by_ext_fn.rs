use super::*;

pub(super) fn walk_files_by_ext(
    canon_root: &Path,
    dir: &Path,
    exts: &[&str],
    skip_dirs: &[&str],
    out: &mut Vec<String>,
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
            if meta.is_dir() || exts.iter().any(|ext| name.ends_with(ext)) {
                return Err(Diagnostic::project_config(
                    "E-PROJECT-NONREGULAR-FILE",
                    format!("symlink is disallowed in workspace discovery: {name}"),
                    "replace symlinks with regular files inside the project root",
                ));
            }
            continue;
        }
        if meta.is_dir() {
            if should_skip_dir_name(&name) || skip_dirs.contains(&name.as_str()) {
                continue;
            }
            walk_files_by_ext(canon_root, &path, exts, skip_dirs, out)?;
        } else if meta.is_file() && exts.iter().any(|ext| name.ends_with(ext)) {
            let rel = path
                .strip_prefix(canon_root)
                .expect("under root")
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            out.push(rel);
        }
    }
    Ok(())
}

pub(super) fn parse_toml_section_string(text: &str, section: &str, key: &str) -> Option<String> {
    let mut current_section = String::new();
    for line in text.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(sec) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            current_section = sec.trim().to_owned();
            continue;
        }
        if current_section == section {
            if let Some((k, v)) = trimmed.split_once('=') {
                if k.trim() == key {
                    let val = v.trim();
                    if let Some(unq) = val
                        .strip_prefix('"')
                        .and_then(|s| s.strip_suffix('"'))
                        .or_else(|| val.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                    {
                        return Some(unq.to_owned());
                    }
                }
            }
        }
    }
    None
}

pub(super) fn parse_toml_string_array(text: &str, section: &str, key: &str) -> Vec<String> {
    let mut current_section = String::new();
    let mut collecting = false;
    let mut buf = String::new();
    for line in text.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        if trimmed.is_empty() {
            continue;
        }
        if !collecting {
            if let Some(sec) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                current_section = sec.trim().to_owned();
                continue;
            }
            if current_section == section {
                if let Some((k, v)) = trimmed.split_once('=') {
                    if k.trim() == key {
                        buf.push_str(v.trim());
                        if v.contains(']') {
                            break;
                        }
                        collecting = true;
                    }
                }
            }
        } else {
            buf.push(' ');
            buf.push_str(trimmed);
            if trimmed.contains(']') {
                break;
            }
        }
    }
    let Some(start) = buf.find('[') else {
        return Vec::new();
    };
    let Some(end) = buf.rfind(']') else {
        return Vec::new();
    };
    buf[start + 1..end]
        .split(',')
        .filter_map(|item| {
            let t = item.trim();
            t.strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .or_else(|| t.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                .map(ToOwned::to_owned)
        })
        .collect()
}

pub(super) fn parse_cmake_commands(text: &str) -> Vec<(String, Vec<String>)> {
    let mut cleaned = String::new();
    for line in text.lines() {
        let no_comment = line.split('#').next().unwrap_or("");
        cleaned.push_str(no_comment);
        cleaned.push('\n');
    }
    let mut cmds = Vec::new();
    let bytes = cleaned.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
            i += 1;
        }
        let name = cleaned[name_start..i].to_owned();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if !name.is_empty() && i < bytes.len() && bytes[i] == b'(' {
            i += 1;
            let arg_start = i;
            let mut depth = 1_usize;
            let mut in_quote = false;
            while i < bytes.len() && depth > 0 {
                let b = bytes[i];
                if b == b'"' && (i == 0 || bytes[i - 1] != b'\\') {
                    in_quote = !in_quote;
                } else if !in_quote {
                    if b == b'(' {
                        depth += 1;
                    } else if b == b')' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                }
                i += 1;
            }
            let raw_args = &cleaned[arg_start..i];
            if i < bytes.len() && bytes[i] == b')' {
                i += 1;
            }
            cmds.push((name, split_command_line(raw_args)));
        } else {
            i += 1;
        }
    }
    cmds
}

pub(super) fn is_cmake_keyword(arg: &str) -> bool {
    matches!(
        arg,
        "PUBLIC"
            | "PRIVATE"
            | "INTERFACE"
            | "STATIC"
            | "SHARED"
            | "MODULE"
            | "OBJECT"
            | "ALIAS"
            | "IMPORTED"
            | "SYSTEM"
            | "BEFORE"
            | "AFTER"
            | "WIN32"
            | "MACOSX_BUNDLE"
            | "EXCLUDE_FROM_ALL"
    )
}

pub(super) fn clean_cmake_path_arg(arg: &str) -> String {
    let mut s = arg.trim().trim_matches('"').to_owned();
    for prefix in [
        "${CMAKE_CURRENT_SOURCE_DIR}/",
        "${PROJECT_SOURCE_DIR}/",
        "${CMAKE_SOURCE_DIR}/",
        "$<BUILD_INTERFACE:${CMAKE_CURRENT_SOURCE_DIR}/",
        "$<BUILD_INTERFACE:${PROJECT_SOURCE_DIR}/",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim_end_matches('>').to_owned();
        }
    }
    if matches!(
        s.as_str(),
        "${CMAKE_CURRENT_SOURCE_DIR}" | "${PROJECT_SOURCE_DIR}" | "${CMAKE_SOURCE_DIR}"
    ) {
        return ".".to_owned();
    }
    s
}

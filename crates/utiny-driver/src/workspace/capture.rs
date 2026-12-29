//! Stable workspace file capture and transitive header include closure.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use utiny_base::diagnostic::{Diagnostic, DiagnosticResult};
use utiny_base::hash::Sha256Builder;
use utiny_base::source::{CapturedFile, Snapshot, digest_bytes};
use utiny_base::workspace_model::{
    DiscoveryMode, ModuleSnapshot, WorkspaceConfig, WorkspaceSnapshot, validate_logical_path,
    validate_target,
};
use utiny_frontends::registry::FrontendRegistry;

use super::manifest::validate_language_standard;
use super::{
    ProjectInput, canonicalize_project_root, validate_profile_target_pair_with_registry,
    validate_profile_with_registry,
};

// --- capture ---
// Stable workspace file capture and transitive header include closure.

/// Captures every header a workspace actually reaches: the include closure
/// of its translation units and forced includes, plus the include-dir
/// surface (direct children of the include dirs).
pub(crate) fn capture_workspace_headers(
    canon_root: &Path,
    files: &[CapturedFile],
    cfg: &WorkspaceConfig,
    header_exts: &[String],
) -> DiagnosticResult<Vec<CapturedFile>> {
    let mut seeds = Vec::new();
    for f in files {
        seeds.push((
            f.logical_path.clone(),
            String::from_utf8_lossy(&f.bytes).into_owned(),
        ));
    }
    let dirs = workspace_include_dirs(cfg);
    let mut candidate_cache = BTreeMap::new();
    let mut dir_cache = BTreeMap::new();
    extend_seeds_with_forced_includes(
        canon_root,
        &mut seeds,
        &cfg.forced_includes,
        &dirs,
        &mut candidate_cache,
        &mut dir_cache,
    );
    let mut captured = include_closure(
        canon_root,
        &seeds,
        header_exts,
        &dirs,
        &mut candidate_cache,
        &mut dir_cache,
    )?;
    captured.extend(include_dir_surface(canon_root, &dirs, header_exts));
    let mut headers = Vec::new();
    let mut seen_physical = BTreeSet::new();
    for rel in captured {
        headers.push(capture_regular_file(canon_root, &rel, &mut seen_physical)?);
    }
    headers.sort_by(|a, b| a.logical_path.as_bytes().cmp(b.logical_path.as_bytes()));
    Ok(headers)
}

pub(crate) fn capture_workspace_with_registry(
    input: &ProjectInput,
    registry: &FrontendRegistry,
) -> DiagnosticResult<WorkspaceSnapshot> {
    let Some(cfg) = &input.workspace else {
        let snapshot = input.capture_explicit_with_registry(registry)?;
        let files: Vec<String> = snapshot
            .files
            .iter()
            .map(|f| f.logical_path.clone())
            .collect();
        return Ok(WorkspaceSnapshot {
            snapshot,
            discovery: DiscoveryMode::Explicit,
            module_path: None,
            modules: vec![ModuleSnapshot {
                module_id: "main".to_owned(),
                language_profile: input.manifest.language_profile.clone(),
                dir: None,
                files,
                include_dirs: Vec::new(),
                defines: BTreeMap::new(),
            }],
            headers: Vec::new(),
            include_dirs: Vec::new(),
            defines: BTreeMap::new(),
            stdlib: false,
            entry_module: None,
            forced_includes: Vec::new(),
            language_standard: None,
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
            root_dir: input
                .root
                .canonicalize()
                .ok()
                .map(|p| p.to_string_lossy().into_owned()),
        });
    };

    validate_profile_with_registry(&input.manifest.language_profile, registry)?;
    validate_target(&input.manifest.target)?;
    validate_profile_target_pair_with_registry(
        &input.manifest.language_profile,
        &input.manifest.target,
        registry,
    )?;
    if let Some(std_flag) = cfg.std.as_deref() {
        validate_language_standard(&input.manifest.language_profile, std_flag)?;
    }

    let canon_root = canonicalize_project_root(&input.root)?;

    // Capture all listed source files safely
    let mut seen_logical = BTreeSet::new();
    let mut seen_physical = BTreeSet::new();
    let mut files = Vec::new();
    for logical_path in &input.manifest.files {
        validate_logical_path(logical_path)?;
        if !seen_logical.insert(logical_path.clone()) {
            return Err(Diagnostic::project_config(
                "E-PROJECT-DUPLICATE-FILE",
                format!("manifest lists file more than once: {logical_path}"),
                "remove duplicate entries",
            ));
        }
        files.push(capture_regular_file(
            &canon_root,
            logical_path,
            &mut seen_physical,
        )?);
    }
    files.sort_by(|a, b| a.logical_path.as_bytes().cmp(b.logical_path.as_bytes()));

    // Capture the union of header extensions of every module profile: a mixed
    // schema_version 2 workspace may combine C and C++ headers.
    let workspace_profile = input.manifest.language_profile.clone();
    let mut module_profiles = BTreeSet::new();
    module_profiles.insert(workspace_profile.clone());
    for m in &cfg.modules {
        if !m.language_profile.is_empty() {
            module_profiles.insert(m.language_profile.clone());
        }
    }
    let mut header_exts = BTreeSet::new();
    for profile in &module_profiles {
        if let Some(descriptor) = registry.lookup_descriptor(profile) {
            header_exts.extend(descriptor.header_extensions);
        }
    }
    let header_exts: Vec<String> = header_exts.into_iter().collect();
    let mut headers = Vec::new();
    if !header_exts.is_empty() {
        headers = capture_workspace_headers(&canon_root, &files, cfg, &header_exts)?;
    }

    let mut modules: Vec<ModuleSnapshot> = cfg
        .modules
        .iter()
        .map(|m| -> DiagnosticResult<ModuleSnapshot> {
            let profile = if m.language_profile.is_empty() {
                workspace_profile.clone()
            } else {
                m.language_profile.clone()
            };
            validate_profile_with_registry(&profile, registry)?;
            validate_profile_target_pair_with_registry(&profile, &input.manifest.target, registry)?;
            let mut mfiles = m.files.clone();
            mfiles.sort();
            let mut mincs = m.include_dirs.clone();
            dedup_preserve_order(&mut mincs);
            Ok(ModuleSnapshot {
                module_id: m.id.clone(),
                language_profile: profile,
                dir: m.dir.clone(),
                files: mfiles,
                include_dirs: mincs,
                defines: m.defines.clone(),
            })
        })
        .collect::<DiagnosticResult<Vec<_>>>()?;
    modules.sort_by(|a, b| a.module_id.cmp(&b.module_id));

    let mut inc_dirs = cfg.include_dirs.clone();
    dedup_preserve_order(&mut inc_dirs);

    // Compute canonical workspace SnapshotId covering sources + headers + modules + defines + includes
    let mut hasher = Sha256Builder::new();
    hasher.field("utiny.workspace.snapshot.v3");
    hasher.field(&input.manifest.language_profile);
    hasher.field(&input.manifest.target);
    hasher.field(cfg.module_path.as_deref().unwrap_or(""));
    hasher.field(if cfg.stdlib {
        "stdlib:on"
    } else {
        "stdlib:off"
    });
    hasher.field(cfg.entry_module.as_deref().unwrap_or(""));
    if let Some(std_flag) = &cfg.std {
        hasher.field("std");
        hasher.field(std_flag);
    }
    for f in &files {
        hasher.field("src");
        hasher.field(&f.logical_path);
        hasher.field(&f.digest);
    }
    for h in &headers {
        hasher.field("hdr");
        hasher.field(&h.logical_path);
        hasher.field(&h.digest);
    }
    for inc in &inc_dirs {
        hasher.field("inc");
        hasher.field(inc);
    }
    for (k, v) in &cfg.defines {
        hasher.field("def");
        hasher.field(k);
        hasher.field(v);
    }
    for fi in &cfg.forced_includes {
        hasher.field("fi");
        hasher.field(fi);
    }
    for m in &modules {
        hasher.field("mod");
        hasher.field(&m.module_id);
        hasher.field(&m.language_profile);
        for mf in &m.files {
            hasher.field(mf);
        }
        for mi in &m.include_dirs {
            hasher.field(mi);
        }
        for (dk, dv) in &m.defines {
            hasher.field(dk);
            hasher.field(dv);
        }
    }
    if cfg.freestanding {
        hasher.field("freestanding=1");
    }
    if cfg.unsigned_char {
        hasher.field("unsigned_char=1");
    }
    if cfg.short_wchar {
        hasher.field("short_wchar=1");
    }
    for u in &cfg.undefs {
        hasher.field("-U");
        hasher.field(u);
    }
    for f in &cfg.codegen_flags {
        hasher.field("cg");
        hasher.field(f);
    }
    let id = hasher.finish_prefixed();

    let diagnostics = files
        .iter()
        .chain(&headers)
        .filter(|file| std::str::from_utf8(&file.bytes).is_err())
        .map(|file| {
            *Diagnostic::project_config(
                "E-INPUT-UTF8",
                format!("source file is not valid UTF-8: {}", file.logical_path),
                "save the listed source files as UTF-8 and retry",
            )
        })
        .collect();

    Ok(WorkspaceSnapshot {
        snapshot: Snapshot {
            id,
            files,
            diagnostics,
        },
        discovery: cfg.discovery,
        module_path: cfg.module_path.clone(),
        modules,
        headers,
        include_dirs: inc_dirs,
        defines: cfg.defines.clone(),
        stdlib: cfg.stdlib,
        entry_module: cfg.entry_module.clone(),
        forced_includes: cfg.forced_includes.clone(),
        language_standard: cfg.std.clone(),
        freestanding: cfg.freestanding,
        unsigned_char: cfg.unsigned_char,
        short_wchar: cfg.short_wchar,
        undefs: cfg.undefs.clone(),
        codegen_flags: cfg.codegen_flags.clone(),
        root_dir: Some(canon_root.to_string_lossy().into_owned()),
    })
}

pub(crate) fn capture_regular_file(
    canon_root: &Path,
    logical_path: &str,
    seen_physical: &mut BTreeSet<String>,
) -> DiagnosticResult<CapturedFile> {
    let path = canon_root.join(logical_path);
    let metadata = fs::symlink_metadata(&path).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-MISSING-FILE",
            format!("listed file {logical_path} cannot be read: {error}"),
            "list an existing regular source file",
        )
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-NONREGULAR-FILE",
            format!("listed path is not a regular source file: {logical_path}"),
            "list regular files directly and avoid symlinks or directories",
        ));
    }
    let physical = path.canonicalize().map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-FILE-REALPATH",
            format!("listed file {logical_path} cannot be resolved: {error}"),
            "list a file contained within the project root",
        )
    })?;
    if !physical.starts_with(canon_root) {
        return Err(Diagnostic::project_config(
            "E-PROJECT-PATH-ESCAPE",
            format!("listed file escapes the project root: {logical_path}"),
            "use a root-relative path inside the project",
        ));
    }
    let pkey = physical_file_key(&metadata, &physical);
    if !seen_physical.insert(pkey) {
        return Err(Diagnostic::project_config(
            "E-PROJECT-DUPLICATE-PHYSICAL-FILE",
            format!("manifest entries resolve to the same file: {logical_path}"),
            "list each physical source file once",
        ));
    }
    let bytes = read_stable_file(&path, logical_path)?;
    let digest = digest_bytes(&bytes);
    Ok(CapturedFile {
        logical_path: logical_path.to_owned(),
        bytes,
        digest,
    })
}

pub(crate) fn canonical_relative_file(
    canon_root: &Path,
    candidate: &Path,
) -> DiagnosticResult<String> {
    let meta = fs::symlink_metadata(candidate).map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-MISSING-FILE",
            format!("file {} cannot be read: {error}", candidate.display()),
            "ensure all files in compile_commands.json exist within the project root",
        )
    })?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(Diagnostic::project_config(
            "E-PROJECT-NONREGULAR-FILE",
            format!("path is not a regular file: {}", candidate.display()),
            "avoid symlinks and non-regular files in workspace inputs",
        ));
    }
    let phys = candidate.canonicalize().map_err(|error| {
        Diagnostic::project_config(
            "E-PROJECT-FILE-REALPATH",
            format!("file {} cannot be resolved: {error}", candidate.display()),
            "provide files inside the project root",
        )
    })?;
    let rel = phys.strip_prefix(canon_root).map_err(|_| {
        Diagnostic::project_config(
            "E-PROJECT-PATH-ESCAPE",
            format!("file escapes the project root: {}", candidate.display()),
            "keep all source files inside the project root",
        )
    })?;
    let logical = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
    validate_logical_path(&logical)?;
    Ok(logical)
}

/// Union of workspace and module include directories, in resolution order.
/// The C frontend resolves per module as `[workspace, module]`; one merged
/// list keeps the prefix order, so every hit is identical for any module
/// prefix and the tail only over-approximates (extra captures are inert).
pub(crate) fn workspace_include_dirs(cfg: &WorkspaceConfig) -> Vec<String> {
    let mut dirs = cfg.include_dirs.clone();
    for m in &cfg.modules {
        dirs.extend(m.include_dirs.iter().cloned());
    }
    dirs
}

/// Deduplicates `dirs` in place while preserving first-occurrence left-to-right precedence.
pub(super) fn dedup_preserve_order(dirs: &mut Vec<String>) {
    let mut seen = BTreeSet::new();
    dirs.retain(|d| seen.insert(d.clone()));
}

/// Strict workspace-contained normalization: drops `.`, pops on `..` (rejecting
/// any escape past root), and rejects absolute/prefixed or empty paths.
pub(super) fn normalize_rel_contained(path: &Path) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                parts.pop()?;
            }
            std::path::Component::Normal(s) => {
                parts.push(s.to_string_lossy().into_owned());
            }
            std::path::Component::RootDir | std::path::Component::Prefix(_) => {
                return None;
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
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
        let (dir_path, norm_prefix) = if trimmed.is_empty() || trimmed == "." {
            (canon_root.to_path_buf(), None)
        } else {
            let Some(norm_dir) = normalize_rel_contained(Path::new(trimmed)) else {
                continue;
            };
            (canon_root.join(&norm_dir), Some(norm_dir))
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
            let rel = match &norm_prefix {
                None => name.into_owned(),
                Some(prefix) => format!("{prefix}/{name}"),
            };
            if let Some(norm) = normalize_rel_contained(Path::new(&rel)) {
                surface.insert(norm);
            }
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

/// Checks a single workspace-relative path against disk with symlink rejection,
/// root containment verification, and per-capture memoization.
fn check_disk_candidate(
    canon_root: &Path,
    rel: PathBuf,
    candidate_cache: &mut BTreeMap<String, Option<String>>,
    dir_cache: &mut BTreeMap<String, bool>,
) -> Option<String> {
    let norm = normalize_rel_contained(&rel)?;
    if let Some(cached) = candidate_cache.get(&norm) {
        return cached.clone();
    }
    let res = (|| {
        let full = canon_root.join(&norm);
        let meta = fs::symlink_metadata(&full).ok()?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return None;
        }
        let parent_key = norm.rsplit_once('/').map_or("", |(p, _)| p);
        let parent_ok = if let Some(&ok) = dir_cache.get(parent_key) {
            ok
        } else {
            let parent_path = if parent_key.is_empty() {
                canon_root.to_path_buf()
            } else {
                canon_root.join(parent_key)
            };
            let ok = parent_path
                .canonicalize()
                .is_ok_and(|phys| phys.starts_with(canon_root));
            dir_cache.insert(parent_key.to_owned(), ok);
            ok
        };
        if !parent_ok {
            return None;
        }
        Some(norm.clone())
    })();
    candidate_cache.insert(norm, res.clone());
    res
}

/// Mirror of `Preprocessor::resolve_header` (quoted form tries the including
/// file's directory first, then the include dirs in order; angled form only the
/// include dirs; a dir of "." or "" resolves against the root). Step 3 of the
/// original (bare and `<virtual>` stdlib keys) resolves only keys the C frontend
/// injects from virtual headers, never workspace files, so it is absent here.
fn resolve_operand_on_disk(
    canon_root: &Path,
    dirs: &[String],
    current: &str,
    target: &str,
    is_angle: bool,
    candidate_cache: &mut BTreeMap<String, Option<String>>,
    dir_cache: &mut BTreeMap<String, bool>,
) -> Option<String> {
    if target.starts_with('/') {
        return None;
    }
    if !is_angle {
        if let Some(parent) = Path::new(current).parent() {
            if let Some(hit) =
                check_disk_candidate(canon_root, parent.join(target), candidate_cache, dir_cache)
            {
                return Some(hit);
            }
        }
    }
    for dir in dirs {
        let joined = if dir == "." || dir.is_empty() {
            Path::new(target).to_path_buf()
        } else {
            let Some(norm_dir) = normalize_rel_contained(Path::new(dir)) else {
                continue;
            };
            Path::new(&norm_dir).join(target)
        };
        if let Some(hit) = check_disk_candidate(canon_root, joined, candidate_cache, dir_cache) {
            return Some(hit);
        }
    }
    None
}

/// Lexical include closure of `seeds` via memoized on-disk candidate checks.
/// Sound because the C/C++ preprocessor never macro-expands an include operand
/// (such forms are rejected outright), so the reachable set is exactly this
/// fixed point. Unresolvable operands are skipped: they map to frontend
/// E-PP-INCLUDE-NOT-FOUND diagnostics and cannot affect passing builds.
pub(crate) fn include_closure(
    canon_root: &Path,
    seeds: &[(String, String)],
    header_exts: &[String],
    dirs: &[String],
    candidate_cache: &mut BTreeMap<String, Option<String>>,
    dir_cache: &mut BTreeMap<String, bool>,
) -> DiagnosticResult<BTreeSet<String>> {
    let mut closure: BTreeSet<String> = BTreeSet::new();
    // Seeds that are themselves headers (forced includes) are captured too:
    // the frontend must find them even when nothing includes them.
    let mut seed_map: BTreeMap<&str, &str> = BTreeMap::new();
    for (name, text) in seeds {
        seed_map.insert(name.as_str(), text.as_str());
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
            let Some(next) = resolve_operand_on_disk(
                canon_root,
                dirs,
                &logical,
                &target,
                is_angle,
                candidate_cache,
                dir_cache,
            ) else {
                continue;
            };
            if !closure.contains(&next) && queued.insert(next.clone()) {
                closure.insert(next.clone());
                if let Some(&seed_text) = seed_map.get(next.as_str()) {
                    queue.push((next, seed_text.to_owned()));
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
pub(crate) fn extend_seeds_with_forced_includes(
    canon_root: &Path,
    seeds: &mut Vec<(String, String)>,
    forced: &[String],
    dirs: &[String],
    candidate_cache: &mut BTreeMap<String, Option<String>>,
    dir_cache: &mut BTreeMap<String, bool>,
) {
    let mut seed_names: BTreeSet<String> = seeds.iter().map(|(n, _)| n.clone()).collect();
    for inc in forced {
        let trimmed = inc.trim();
        let Some(rel) = normalize_rel_contained(Path::new(trimmed)) else {
            continue;
        };
        let mut resolved =
            check_disk_candidate(canon_root, PathBuf::from(&rel), candidate_cache, dir_cache);
        if resolved.is_none() {
            for dir in dirs {
                let joined = if dir == "." || dir.is_empty() {
                    Path::new(&rel).to_path_buf()
                } else {
                    let Some(norm_dir) = normalize_rel_contained(Path::new(dir)) else {
                        continue;
                    };
                    Path::new(&norm_dir).join(&rel)
                };
                if let Some(hit) =
                    check_disk_candidate(canon_root, joined, candidate_cache, dir_cache)
                {
                    resolved = Some(hit);
                    break;
                }
            }
        }
        let Some(rel) = resolved else {
            continue;
        };
        if !seed_names.insert(rel.clone()) {
            continue;
        }
        if let Ok(bytes) = std::fs::read(canon_root.join(&rel)) {
            seeds.push((rel, String::from_utf8_lossy(&bytes).into_owned()));
        }
    }
}

pub(crate) fn physical_file_key(metadata: &fs::Metadata, _physical: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        format!("{}:{}", metadata.dev(), metadata.ino())
    }
    #[cfg(not(unix))]
    {
        _physical.to_string_lossy().into_owned()
    }
}

pub(crate) fn read_stable_file(path: &Path, logical_path: &str) -> DiagnosticResult<Vec<u8>> {
    for attempt in 0..2 {
        let before = fs::metadata(path).map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-READ-FILE",
                format!("listed file {logical_path} cannot be captured: {error}"),
                "ensure the file is readable and retry",
            )
        })?;
        let bytes = fs::read(path).map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-READ-FILE",
                format!("listed file {logical_path} cannot be captured: {error}"),
                "ensure the file is readable and retry",
            )
        })?;
        let after = fs::metadata(path).map_err(|error| {
            Diagnostic::project_config(
                "E-PROJECT-READ-FILE",
                format!("listed file {logical_path} cannot be captured: {error}"),
                "ensure the file is readable and retry",
            )
        })?;
        if before.len() == after.len()
            && before.modified().ok() == after.modified().ok()
            && before.permissions().readonly() == after.permissions().readonly()
        {
            return Ok(bytes);
        }
        if attempt == 1 {
            return Err(Diagnostic::project_config(
                "E-INPUT-UNSTABLE",
                format!("listed file changed while it was being captured: {logical_path}"),
                "retry after the source file has stopped changing",
            ));
        }
    }
    unreachable!("bounded stable file capture must return within two attempts")
}

#[cfg(all(test, unix))]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use utiny_base::source::{CapturedFile, digest_bytes};
    use utiny_base::workspace_model::{DiscoveryMode, WorkspaceConfig};

    use crate::workspace::capture::capture_workspace_headers;

    #[test]
    fn test_v2_w4b2_capture_headers_skips_unrelated_dirs() {
        let root =
            std::env::temp_dir().join(format!("utiny-w4b2-capture-skip-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("include")).expect("create include dir");
        fs::create_dir_all(root.join("unrelated")).expect("create unrelated dir");
        fs::write(root.join("include/used.h"), b"int helper(void);\n").expect("write used.h");
        fs::write(
            root.join("main.c"),
            b"#include \"used.h\"\nint main(void){return 0;}\n",
        )
        .expect("write main.c");
        fs::write(root.join("unrelated/secret.h"), b"int nope;\n").expect("write secret.h");
        fs::set_permissions(root.join("unrelated"), fs::Permissions::from_mode(0o000))
            .expect("chmod 000 unrelated");

        let main_bytes = fs::read(root.join("main.c")).expect("read main.c");
        let files = vec![CapturedFile {
            logical_path: "main.c".to_owned(),
            digest: digest_bytes(&main_bytes),
            bytes: main_bytes,
        }];
        let cfg = WorkspaceConfig {
            discovery: DiscoveryMode::Explicit,
            module_path: None,
            modules: Vec::new(),
            include_dirs: vec!["include".to_owned()],
            defines: BTreeMap::new(),
            forced_includes: Vec::new(),
            stdlib: false,
            entry_module: None,
            schema_version: None,
            abi: None,
            target_triple: None,
            std: None,
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
        };
        let canon_root = root.canonicalize().expect("canon root");
        let res = capture_workspace_headers(&canon_root, &files, &cfg, &[".h".to_owned()]);

        let _ = fs::set_permissions(root.join("unrelated"), fs::Permissions::from_mode(0o755));
        let _ = fs::remove_dir_all(&root);

        let headers = res.expect("capture_workspace_headers must not walk unrelated dirs");
        assert!(
            headers.iter().any(|h| h.logical_path == "include/used.h"),
            "expected include/used.h in captured headers"
        );
        assert!(
            headers
                .iter()
                .all(|h| !h.logical_path.starts_with("unrelated/")),
            "unrelated headers must not be captured"
        );
    }
}

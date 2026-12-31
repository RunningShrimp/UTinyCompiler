//! Go dependency scanner, embedded stdlib `go/parser` + `go/types` analyzer,
//! `utiny.abi.v1` type mapper, and pure-Go cgo wrapper generator.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use utiny_base::source::{SourceSpan, digest_bytes};
pub use utiny_bridge_kit::TargetIntWidths;
use utiny_bridge_kit::{
    create_unique_private_dir, current_effective_uid, ensure_base_dir, ensure_private_subdir,
    is_reserved_abi_prefix, validate_private_dir,
};
use utiny_frontend_spi::spi::{BridgeAbiFunc, BridgeAbiSurface, BridgeAbiType};

static TOOL_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Maps a Go or cgo type spelling into a canonical `(abi_key, c_spelling)` pair.
pub fn map_go_type_to_abi(raw: &str, widths: TargetIntWidths) -> Option<BridgeAbiType> {
    let ty = raw.trim();
    if ty.is_empty() {
        return None;
    }
    if ty == "unsafe.Pointer" || ty.starts_with('*') {
        return Some(BridgeAbiType {
            key: "ptr".to_owned(),
            c_spelling: "void *".to_owned(),
        });
    }
    let int_key = format!("i{}", widths.ptr_bits);
    let uint_key = format!("i{}", widths.ptr_bits);
    let int_c = if widths.ptr_bits == 64 {
        "int64_t"
    } else {
        "int32_t"
    };
    let uint_c = if widths.ptr_bits == 64 {
        "uint64_t"
    } else {
        "uint32_t"
    };
    let long_key = format!("i{}", widths.long_bits);
    let long_c = if widths.long_bits == 64 {
        "long"
    } else {
        "int"
    };
    let (key, c_spelling) = match ty {
        "bool" | "C.bool" | "C._Bool" => ("i8", "bool"),
        "int" => (int_key.as_str(), int_c),
        "uint" | "uintptr" => (uint_key.as_str(), uint_c),
        "int8" | "C.int8_t" | "C.schar" => ("i8", "int8_t"),
        "int16" | "C.int16_t" | "C.short" => ("i16", "int16_t"),
        "int32" | "rune" | "C.int32_t" | "C.int" => ("i32", "int32_t"),
        "int64" | "C.int64_t" | "C.longlong" => ("i64", "int64_t"),
        "uint8" | "byte" | "C.uint8_t" | "C.uchar" => ("i8", "uint8_t"),
        "uint16" | "C.uint16_t" | "C.ushort" => ("i16", "uint16_t"),
        "uint32" | "C.uint32_t" | "C.uint" => ("i32", "uint32_t"),
        "uint64" | "C.uint64_t" | "C.ulonglong" => ("i64", "uint64_t"),
        "C.char" => ("i8", "char"),
        "C.long" => (long_key.as_str(), long_c),
        "C.ulong" => (long_key.as_str(), "unsigned long"),
        "C.size_t" => (uint_key.as_str(), "size_t"),
        "C.ssize_t" => (int_key.as_str(), "ssize_t"),
        "float32" | "C.float" => ("f32", "float"),
        "float64" | "C.double" => ("f64", "double"),
        _ => return None,
    };
    Some(BridgeAbiType {
        key: key.to_owned(),
        c_spelling: c_spelling.to_owned(),
    })
}

/// Parsed export metadata emitted by the embedded Go analyzer.
#[derive(Debug, Clone)]
pub struct GoExportRecord {
    pub symbol: String,
    pub go_name: String,
    pub is_cgo: bool,
    pub params: Vec<(String, String)>,
    pub ret_go_type: String,
    pub file: String,
    pub start: usize,
    pub end: usize,
}

/// Parsed result returned by the embedded Go analyzer binary.
#[derive(Debug, Default)]
pub struct GoAnalysisResult {
    pub package_name: String,
    pub has_cgo: bool,
    pub has_entry_main: bool,
    pub has_ext_deps: bool,
    pub diagnostics: Vec<Value>,
    pub exports: Vec<GoExportRecord>,
}

impl GoAnalysisResult {
    pub fn from_json(val: &Value) -> Self {
        let package_name = val
            .get("packageName")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let has_cgo = val.get("hasCgo").and_then(Value::as_bool).unwrap_or(false);
        let has_entry_main = val
            .get("hasEntryMain")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let has_ext_deps = val
            .get("hasExtDeps")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let diagnostics = val
            .get("diagnostics")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut exports = Vec::new();
        if let Some(arr) = val.get("exports").and_then(Value::as_array) {
            for item in arr {
                let Some(symbol) = item.get("symbol").and_then(Value::as_str) else {
                    continue;
                };
                let go_name = item
                    .get("goName")
                    .and_then(Value::as_str)
                    .unwrap_or(symbol)
                    .to_owned();
                let is_cgo = item.get("isCgo").and_then(Value::as_bool).unwrap_or(false);
                let mut params = Vec::new();
                if let Some(ps) = item.get("params").and_then(Value::as_array) {
                    for p in ps {
                        let pname = p.get("name").and_then(Value::as_str).unwrap_or("");
                        let pty = p.get("goType").and_then(Value::as_str).unwrap_or("");
                        if !pty.is_empty() {
                            params.push((pname.to_owned(), pty.to_owned()));
                        }
                    }
                }
                let ret_go_type = item
                    .get("retGoType")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let file = item
                    .get("file")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let start = item.get("start").and_then(Value::as_u64).unwrap_or(0) as usize;
                let end = item
                    .get("end")
                    .and_then(Value::as_u64)
                    .unwrap_or(start as u64) as usize;
                exports.push(GoExportRecord {
                    symbol: symbol.to_owned(),
                    go_name,
                    is_cgo,
                    params,
                    ret_go_type,
                    file,
                    start,
                    end,
                });
            }
        }
        Self {
            package_name,
            has_cgo,
            has_entry_main,
            has_ext_deps,
            diagnostics,
            exports,
        }
    }

    pub fn build_abi_surface(
        &self,
        module_id: &str,
        language_profile: &str,
        widths: TargetIntWidths,
        stage_root: &Path,
        include_implicit_exports: bool,
        skip_cgo_exports: bool,
    ) -> BridgeAbiSurface {
        let mut funcs = Vec::new();
        for exp in &self.exports {
            if exp.is_cgo && skip_cgo_exports {
                continue;
            }
            if !exp.is_cgo && !include_implicit_exports {
                continue;
            }
            let mut params = Vec::new();
            let mut ok = true;
            for (_, pty) in &exp.params {
                if let Some(mapped) = map_go_type_to_abi(pty, widths) {
                    params.push(mapped);
                } else {
                    ok = false;
                    break;
                }
            }
            if !ok {
                continue;
            }
            let ret = if exp.ret_go_type.is_empty() {
                None
            } else if let Some(mapped) = map_go_type_to_abi(&exp.ret_go_type, widths) {
                Some(mapped)
            } else {
                continue;
            };
            let file = crate::diagnostics::normalize_reported_file(&exp.file, stage_root);
            funcs.push(BridgeAbiFunc {
                symbol: exp.symbol.clone(),
                params,
                ret,
                is_exported: true,
                is_hidden: false,
                is_weak: false,
                source: if file.is_empty() {
                    None
                } else {
                    Some(SourceSpan {
                        file,
                        start: exp.start,
                        end: exp.end.max(exp.start),
                    })
                },
            });
        }
        funcs.sort_by(|a, b| a.symbol.cmp(&b.symbol));
        BridgeAbiSurface {
            module_id: module_id.to_owned(),
            language_profile: language_profile.to_owned(),
            exports: funcs,
            imports: Vec::new(),
            has_entry_main: self.has_entry_main,
        }
    }
}

fn go_quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| format!("{s:?}"))
}

/// Generates an isolated `package main` cgo wrapper exporting only capitalized C-ABI-compatible
/// top-level functions of a pure Go library package.
pub fn synthesize_cgo_bridge(
    import_path: &str,
    exports: &[GoExportRecord],
    widths: TargetIntWidths,
) -> String {
    let mut needs_unsafe = false;
    let mut cgo_funcs = Vec::new();
    for exp in exports {
        if exp.is_cgo
            || exp.symbol == "C"
            || exp.go_name == "C"
            || is_reserved_abi_prefix(&exp.symbol)
        {
            continue;
        }
        if exp
            .params
            .iter()
            .any(|(_, t)| map_go_type_to_abi(t, widths).is_none())
        {
            continue;
        }
        if !exp.ret_go_type.is_empty() && map_go_type_to_abi(&exp.ret_go_type, widths).is_none() {
            continue;
        }
        for (_, t) in &exp.params {
            if t == "unsafe.Pointer" {
                needs_unsafe = true;
            }
        }
        if exp.ret_go_type == "unsafe.Pointer" {
            needs_unsafe = true;
        }
        cgo_funcs.push(exp);
    }
    let quoted_import = go_quote(import_path);
    let mut out = String::new();
    out.push_str("package main\n\n/*\n#include <stdint.h>\n*/\nimport \"C\"\n");
    if needs_unsafe {
        out.push_str("import \"unsafe\"\n");
    }
    if cgo_funcs.is_empty() {
        out.push_str(&format!("import _ {quoted_import}\n\n"));
    } else {
        out.push_str(&format!("import targetpkg {quoted_import}\n\n"));
    }
    for exp in cgo_funcs {
        let mut param_decls = Vec::new();
        let mut call_args = Vec::new();
        for (idx, (_, pty)) in exp.params.iter().enumerate() {
            let pname = format!("p{idx}");
            param_decls.push(format!("{pname} {pty}"));
            call_args.push(pname);
        }
        out.push_str(&format!("//export {}\n", exp.symbol));
        if exp.ret_go_type.is_empty() {
            out.push_str(&format!(
                "func {}({}) {{\n\ttargetpkg.{}({})\n}}\n\n",
                exp.symbol,
                param_decls.join(", "),
                exp.go_name,
                call_args.join(", "),
            ));
        } else {
            out.push_str(&format!(
                "func {}({}) {} {{\n\treturn targetpkg.{}({})\n}}\n\n",
                exp.symbol,
                param_decls.join(", "),
                exp.ret_go_type,
                exp.go_name,
                call_args.join(", "),
            ));
        }
    }
    out.push_str("func main() {}\n");
    out
}

/// Pure-Rust, offline Go `import` scanner skipping `//`, `/* ... */`, raw backtick strings,
/// and quoted strings. Returns sorted unique import paths.
pub fn extract_go_imports(src: &str) -> Vec<String> {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0;
    let mut imports = BTreeSet::new();

    #[derive(Clone, Copy)]
    enum Tok {
        Word,
        Str,
        LParen,
        RParen,
        Other,
    }

    let next_tok = |pos: &mut usize| -> Option<(Tok, usize, usize)> {
        while *pos < n {
            let b = bytes[*pos];
            if b == b' ' || b == b'\t' || b == b'\r' || b == b'\n' || b == b';' {
                *pos += 1;
                continue;
            }
            if b == b'/' && *pos + 1 < n && bytes[*pos + 1] == b'/' {
                *pos += 2;
                while *pos < n && bytes[*pos] != b'\n' {
                    *pos += 1;
                }
                continue;
            }
            if b == b'/' && *pos + 1 < n && bytes[*pos + 1] == b'*' {
                *pos += 2;
                while *pos + 1 < n && !(bytes[*pos] == b'*' && bytes[*pos + 1] == b'/') {
                    *pos += 1;
                }
                *pos = (*pos + 2).min(n);
                continue;
            }
            if b == b'`' {
                let start = *pos;
                *pos += 1;
                while *pos < n && bytes[*pos] != b'`' {
                    *pos += 1;
                }
                let end = (*pos + 1).min(n);
                *pos = end;
                return Some((Tok::Str, start, end));
            }
            if b == b'"' {
                let start = *pos;
                *pos += 1;
                while *pos < n && bytes[*pos] != b'"' {
                    if bytes[*pos] == b'\\' && *pos + 1 < n {
                        *pos += 2;
                    } else {
                        *pos += 1;
                    }
                }
                let end = (*pos + 1).min(n);
                *pos = end;
                return Some((Tok::Str, start, end));
            }
            if b == b'\'' {
                *pos += 1;
                while *pos < n && bytes[*pos] != b'\'' {
                    if bytes[*pos] == b'\\' && *pos + 1 < n {
                        *pos += 2;
                    } else {
                        *pos += 1;
                    }
                }
                *pos = (*pos + 1).min(n);
                continue;
            }
            if b == b'(' {
                let start = *pos;
                *pos += 1;
                return Some((Tok::LParen, start, *pos));
            }
            if b == b')' {
                let start = *pos;
                *pos += 1;
                return Some((Tok::RParen, start, *pos));
            }
            if b.is_ascii_alphabetic() || b == b'_' || b >= 0x80 {
                let start = *pos;
                while *pos < n
                    && (bytes[*pos].is_ascii_alphanumeric()
                        || bytes[*pos] == b'_'
                        || bytes[*pos] >= 0x80)
                {
                    *pos += 1;
                }
                return Some((Tok::Word, start, *pos));
            }
            let start = *pos;
            *pos += 1;
            return Some((Tok::Other, start, *pos));
        }
        None
    };

    let unquote = |raw: &str| -> Option<String> {
        if raw.len() < 2 {
            return None;
        }
        if raw.starts_with('`') && raw.ends_with('`') {
            return Some(raw[1..raw.len() - 1].to_owned());
        }
        if raw.starts_with('"') && raw.ends_with('"') {
            return serde_json::from_str::<String>(raw)
                .ok()
                .or_else(|| Some(raw[1..raw.len() - 1].to_owned()));
        }
        None
    };

    let mut seen_package = false;
    while let Some((tok, s, e)) = next_tok(&mut i) {
        if let Tok::Word = tok {
            let word = &src[s..e];
            if !seen_package {
                if word == "package" {
                    let _ = next_tok(&mut i);
                    seen_package = true;
                }
                continue;
            }
            if word == "import" {
                match next_tok(&mut i) {
                    Some((Tok::Str, ss, se)) => {
                        if let Some(p) = unquote(&src[ss..se]) {
                            imports.insert(p);
                        }
                    }
                    Some((Tok::Word | Tok::Other, _, _)) => {
                        if let Some((Tok::Str, ss, se)) = next_tok(&mut i) {
                            if let Some(p) = unquote(&src[ss..se]) {
                                imports.insert(p);
                            }
                        }
                    }
                    Some((Tok::LParen, _, _)) => {
                        while let Some((itok, is, ie)) = next_tok(&mut i) {
                            match itok {
                                Tok::RParen => break,
                                Tok::Str => {
                                    if let Some(p) = unquote(&src[is..ie]) {
                                        imports.insert(p);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            } else if matches!(word, "func" | "var" | "const" | "type") {
                break;
            }
        }
    }

    imports.into_iter().collect()
}

pub(crate) fn host_go_directive(go_version: &str) -> String {
    if let Some(rest) = go_version.split("go version go").nth(1) {
        let ver_tok = rest.split_whitespace().next().unwrap_or("");
        let mut parts = ver_tok.split('.');
        if let (Some(maj_s), Some(min_s)) = (parts.next(), parts.next()) {
            let maj_digits: String = maj_s.chars().take_while(|c| c.is_ascii_digit()).collect();
            let min_digits: String = min_s.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let (Ok(maj), Ok(min)) = (maj_digits.parse::<u32>(), min_digits.parse::<u32>()) {
                if (maj, min) < (1, 22) {
                    return "1.22".to_owned();
                }
                return format!("{maj}.{min}");
            }
        }
    }
    "1.24".to_owned()
}

pub(crate) fn analyzer_cache_key(
    go_version: &str,
    host_os: &str,
    host_arch: &str,
    go_mod_directive: &str,
    src: &str,
) -> String {
    let key_material =
        format!("{go_version}\0{host_os}\0{host_arch}\0go {go_mod_directive}\0{src}");
    let full_hash = digest_bytes(key_material.as_bytes());
    full_hash
        .strip_prefix("sha256:")
        .unwrap_or(&full_hash)
        .to_owned()
}

#[cfg(test)]
pub(crate) fn ensure_private_tools_dir_under(
    base: &Path,
    expected_uid: Option<u32>,
) -> Result<PathBuf, String> {
    ensure_base_dir(base, expected_uid)?;
    let utiny = ensure_private_subdir(base, "utiny", expected_uid)?;
    ensure_private_subdir(&utiny, "go-tools", expected_uid)
}

fn resolve_tools_cache_dir() -> Result<PathBuf, String> {
    let uid = current_effective_uid();
    if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        let base = PathBuf::from(xdg);
        if base.is_absolute() {
            ensure_base_dir(&base, uid)?;
            let utiny = ensure_private_subdir(&base, "utiny", uid)?;
            return ensure_private_subdir(&utiny, "go-tools", uid);
        }
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        let home_dir = PathBuf::from(home);
        if home_dir.is_absolute() {
            ensure_base_dir(&home_dir, uid)?;
            let dot_cache = home_dir.join(".cache");
            ensure_base_dir(&dot_cache, uid)?;
            let utiny = ensure_private_subdir(&dot_cache, "utiny", uid)?;
            return ensure_private_subdir(&utiny, "go-tools", uid);
        }
    }
    if let Some(u) = uid {
        return ensure_private_subdir(
            &std::env::temp_dir(),
            &format!("utiny-go-tools-{u}"),
            Some(u),
        );
    }
    let dir = create_unique_private_dir(&std::env::temp_dir(), "go-tools")
        .map_err(|e| format!("failed to allocate private Go analyzer cache dir: {e}"))?;
    validate_private_dir(&dir, None)?;
    Ok(dir)
}

fn verify_cached_binary(
    target_bin: &Path,
    sidecar: &Path,
    expected_uid: Option<u32>,
) -> Result<bool, String> {
    let meta = match fs::symlink_metadata(target_bin) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => {
            return Err(format!(
                "failed to stat cached Go analyzer `{}`: {e}",
                target_bin.display()
            ));
        }
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(format!(
            "refusing untrusted Go analyzer binary `{}` (not a regular file)",
            target_bin.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Some(uid) = expected_uid {
            if meta.uid() != uid {
                return Err(format!(
                    "refusing untrusted Go analyzer binary `{}` (owned by uid {}, expected {uid})",
                    target_bin.display(),
                    meta.uid()
                ));
            }
        }
        if (meta.mode() & 0o022) != 0 {
            return Err(format!(
                "refusing untrusted Go analyzer binary `{}` (group/world writable mode {:o})",
                target_bin.display(),
                meta.mode() & 0o777
            ));
        }
        if (meta.mode() & 0o111) == 0 {
            return Ok(false);
        }
    }
    #[cfg(not(unix))]
    let _ = expected_uid;
    let sc_meta = match fs::symlink_metadata(sidecar) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Ok(false),
    };
    if sc_meta.file_type().is_symlink() || !sc_meta.file_type().is_file() {
        return Err(format!(
            "refusing untrusted Go analyzer sidecar `{}` (not a regular file)",
            sidecar.display()
        ));
    }
    let Ok(expected_digest) = fs::read_to_string(sidecar) else {
        return Ok(false);
    };
    let Ok(bytes) = fs::read(target_bin) else {
        return Ok(false);
    };
    Ok(digest_bytes(&bytes) == expected_digest.trim())
}

struct BuildArtifactsGuard {
    build_dir: PathBuf,
    tmp_bin: Option<PathBuf>,
    tmp_sha: Option<PathBuf>,
}

impl Drop for BuildArtifactsGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.build_dir);
        if let Some(p) = &self.tmp_bin {
            let _ = fs::remove_file(p);
        }
        if let Some(p) = &self.tmp_sha {
            let _ = fs::remove_file(p);
        }
    }
}

/// Ensures the embedded Go analyzer binary is compiled once into a private user-owned
/// content-addressed cache directory with sanitized toolchain environment.
pub fn ensure_analyzer_binary(
    go_bin: &Path,
    go_version: &str,
    host_os: &str,
    host_arch: &str,
) -> Result<PathBuf, String> {
    let go_mod_directive = host_go_directive(go_version);
    let full_hex = analyzer_cache_key(
        go_version,
        host_os,
        host_arch,
        &go_mod_directive,
        GO_ANALYZER_SRC,
    );
    let tools_dir = resolve_tools_cache_dir()?;
    #[cfg(unix)]
    let expected_uid = {
        use std::os::unix::fs::MetadataExt;
        fs::symlink_metadata(&tools_dir).ok().map(|m| m.uid())
    };
    #[cfg(not(unix))]
    let expected_uid = None;

    let bin_name = if cfg!(windows) {
        format!("utiny-go-analyze-{full_hex}.exe")
    } else {
        format!("utiny-go-analyze-{full_hex}")
    };
    let target_bin = tools_dir.join(&bin_name);
    let sidecar = tools_dir.join(format!("{bin_name}.sha256"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        use std::sync::{Mutex, OnceLock};
        type VerifiedEntry = (u64, u64, u64, i64, i64, u32);
        static VERIFIED_ANALYZERS: OnceLock<
            Mutex<std::collections::BTreeMap<PathBuf, VerifiedEntry>>,
        > = OnceLock::new();
        let meta_sig = |m: &fs::Metadata| -> VerifiedEntry {
            (
                m.dev(),
                m.ino(),
                m.len(),
                m.mtime(),
                m.mtime_nsec(),
                m.mode(),
            )
        };
        if let Ok(meta) = fs::symlink_metadata(&target_bin) {
            if !meta.file_type().is_symlink()
                && meta.file_type().is_file()
                && expected_uid.is_none_or(|uid| meta.uid() == uid)
                && (meta.mode() & 0o022) == 0
                && (meta.mode() & 0o111) != 0
            {
                let sig = meta_sig(&meta);
                let cache = VERIFIED_ANALYZERS.get_or_init(|| Mutex::new(Default::default()));
                if cache.lock().ok().and_then(|g| g.get(&target_bin).copied()) == Some(sig) {
                    return Ok(target_bin);
                }
                if verify_cached_binary(&target_bin, &sidecar, expected_uid)? {
                    if let Ok(mut g) = cache.lock() {
                        g.insert(target_bin.clone(), sig);
                    }
                    return Ok(target_bin);
                }
            } else {
                // Delegate rejection message to verify_cached_binary.
                let _ = verify_cached_binary(&target_bin, &sidecar, expected_uid)?;
            }
        }
    }
    #[cfg(not(unix))]
    if verify_cached_binary(&target_bin, &sidecar, expected_uid)? {
        return Ok(target_bin);
    }

    let pid = std::process::id();
    let seq = TOOL_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let build_dir = create_unique_private_dir(&tools_dir, "build")
        .map_err(|e| format!("failed to allocate unique Go analyzer build dir: {e}"))?;
    let tmp_bin = tools_dir.join(format!(".tmp-{pid}-{seq}-{bin_name}"));
    let tmp_sha = tools_dir.join(format!(".tmp-{pid}-{seq}-{bin_name}.sha256"));
    let mut guard = BuildArtifactsGuard {
        build_dir: build_dir.clone(),
        tmp_bin: Some(tmp_bin.clone()),
        tmp_sha: Some(tmp_sha.clone()),
    };

    let src_path = build_dir.join("main.go");
    let mod_path = build_dir.join("go.mod");
    let mod_contents = format!("module utiny.local/analyzer\n\ngo {go_mod_directive}\n");
    fs::write(&mod_path, mod_contents.as_bytes())
        .and_then(|()| fs::write(&src_path, GO_ANALYZER_SRC))
        .map_err(|e| format!("failed to write Go analyzer source: {e}"))?;

    let mut cmd = crate::compiler::sanitized_go_command(go_bin);
    let out = cmd
        .current_dir(&build_dir)
        .env_remove("GOOS")
        .env_remove("GOARCH")
        .env_remove("GOFLAGS")
        .env_remove("GOEXPERIMENT")
        .env("GOTOOLCHAIN", "local")
        .env("CGO_ENABLED", "0")
        .env("GOPROXY", "off")
        .env("GOWORK", "off")
        .args(["build", "-trimpath", "-buildvcs=false", "-o"])
        .arg(&tmp_bin)
        .arg(".")
        .output()
        .map_err(|e| format!("failed to invoke go to build analyzer: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "failed to build Go analyzer: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp_bin, fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("failed to restrict Go analyzer permissions: {e}"))?;
    }
    let bin_bytes =
        fs::read(&tmp_bin).map_err(|e| format!("failed to read compiled Go analyzer: {e}"))?;
    let bin_digest = digest_bytes(&bin_bytes);
    fs::write(&tmp_sha, bin_digest.as_bytes())
        .map_err(|e| format!("failed to write Go analyzer sidecar digest: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp_sha, fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("failed to restrict Go analyzer sidecar permissions: {e}"))?;
    }

    // Re-check target_bin wasn't swapped to a symlink before installing.
    if let Ok(meta) = fs::symlink_metadata(&target_bin) {
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            return Err(format!(
                "refusing to overwrite unsafe Go analyzer path `{}`",
                target_bin.display()
            ));
        }
    }
    fs::rename(&tmp_bin, &target_bin)
        .map_err(|e| format!("failed to install Go analyzer binary: {e}"))?;
    guard.tmp_bin = None;
    if fs::rename(&tmp_sha, &sidecar).is_ok() {
        guard.tmp_sha = None;
    }
    Ok(target_bin)
}

/// Embedded pure-Go stdlib analyzer (`go/parser`, `go/ast`, `go/token`, `go/types`,
/// `go/importer`, `go/constant`, `os/exec` for `go list -export -json -deps`).
const GO_ANALYZER_SRC: &str = include_str!("analyzer.go");

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::abi::{
        GoExportRecord, TargetIntWidths, analyzer_cache_key, ensure_private_tools_dir_under,
        host_go_directive, synthesize_cgo_bridge, verify_cached_binary,
    };

    fn make_temp(tag: &str) -> utiny_bridge_kit::TempDirGuard {
        utiny_bridge_kit::TempDirGuard::new(&format!("go-abi-test-{tag}"))
            .expect("create test temp dir")
    }

    #[test]
    fn synthesize_cgo_bridge_skips_c_and_reserved_and_quotes_import_path() {
        let widths = TargetIntWidths {
            ptr_bits: 64,
            long_bits: 64,
        };
        let exports = vec![
            GoExportRecord {
                symbol: "C".to_owned(),
                go_name: "C".to_owned(),
                is_cgo: false,
                params: vec![],
                ret_go_type: "int64".to_owned(),
                file: "a.go".to_owned(),
                start: 0,
                end: 1,
            },
            GoExportRecord {
                symbol: "utiny_internal".to_owned(),
                go_name: "utiny_internal".to_owned(),
                is_cgo: false,
                params: vec![],
                ret_go_type: "int64".to_owned(),
                file: "a.go".to_owned(),
                start: 0,
                end: 1,
            },
            GoExportRecord {
                symbol: "Good".to_owned(),
                go_name: "Good".to_owned(),
                is_cgo: false,
                params: vec![],
                ret_go_type: "int64".to_owned(),
                file: "a.go".to_owned(),
                start: 0,
                end: 1,
            },
        ];
        let src = synthesize_cgo_bridge("example.com/a\"b\\c", &exports, widths);
        assert!(!src.contains("//export C\n"), "must skip func C():\n{src}");
        assert!(
            !src.contains("//export utiny_internal\n"),
            "must skip reserved utiny_ prefix:\n{src}"
        );
        assert!(src.contains("//export Good\n"));
        assert!(
            src.contains(r#"import targetpkg "example.com/a\"b\\c""#),
            "import_path must be Go-quoted:\n{src}"
        );
    }

    #[test]
    fn analyzer_cache_key_is_full_sha256_and_tracks_all_inputs() {
        let base = analyzer_cache_key(
            "go version go1.24.3 linux/amd64",
            "linux",
            "amd64",
            "1.24",
            "src1",
        );
        assert_eq!(base.len(), 64);
        assert!(base.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(
            base,
            analyzer_cache_key(
                "go version go1.24.2 linux/amd64",
                "linux",
                "amd64",
                "1.24",
                "src1"
            )
        );
        assert_ne!(
            base,
            analyzer_cache_key(
                "go version go1.24.3 linux/amd64",
                "darwin",
                "amd64",
                "1.24",
                "src1"
            )
        );
        assert_ne!(
            base,
            analyzer_cache_key(
                "go version go1.24.3 linux/amd64",
                "linux",
                "arm64",
                "1.24",
                "src1"
            )
        );
        assert_ne!(
            base,
            analyzer_cache_key(
                "go version go1.24.3 linux/amd64",
                "linux",
                "amd64",
                "1.22",
                "src1"
            )
        );
        assert_ne!(
            base,
            analyzer_cache_key(
                "go version go1.24.3 linux/amd64",
                "linux",
                "amd64",
                "1.24",
                "src2"
            )
        );
    }

    #[test]
    fn host_go_directive_parses_and_clamps() {
        assert_eq!(host_go_directive("go version go1.24.3 linux/amd64"), "1.24");
        assert_eq!(
            host_go_directive("go version go1.22.1 darwin/arm64"),
            "1.22"
        );
        assert_eq!(host_go_directive("go version go1.20.0 linux/amd64"), "1.22");
        assert_eq!(host_go_directive("unknown"), "1.24");
    }

    #[cfg(unix)]
    #[test]
    fn private_tools_dir_is_0700_and_rejects_symlinks() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = make_temp("cache");
        let dir =
            ensure_private_tools_dir_under(root.path(), None).expect("create private tools dir");
        let meta = fs::symlink_metadata(&dir).expect("stat tools dir");
        assert!(meta.is_dir() && !meta.file_type().is_symlink());
        assert_eq!(meta.permissions().mode() & 0o077, 0);

        let sym_base = make_temp("sym-base");
        let victim = make_temp("victim");
        fs::create_dir(sym_base.join("utiny")).expect("create utiny");
        symlink(victim.path(), sym_base.join("utiny").join("go-tools")).expect("create symlink");
        let err = ensure_private_tools_dir_under(sym_base.path(), None)
            .expect_err("symlinked go-tools must be rejected");
        assert!(err.contains("refusing unsafe"), "got: {err}");
    }

    #[cfg(unix)]
    #[test]
    fn verify_cached_binary_rejects_symlinks_and_tampered_sidecar() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = make_temp("bin-check");
        let real_bin = root.join("real");
        let sym_bin = root.join("sym");
        let sidecar = root.join("real.sha256");
        fs::write(&real_bin, b"#!/bin/sh\n").expect("write bin");
        fs::set_permissions(&real_bin, fs::Permissions::from_mode(0o700)).expect("chmod");
        symlink(&real_bin, &sym_bin).expect("symlink");
        let err = verify_cached_binary(&sym_bin, &sidecar, None)
            .expect_err("symlinked binary must be rejected");
        assert!(err.contains("refusing untrusted"), "got: {err}");

        fs::write(&sidecar, "sha256:deadbeef").expect("write wrong digest");
        assert!(!verify_cached_binary(&real_bin, &sidecar, None).expect("check"));

        let good_digest = utiny_base::source::digest_bytes(b"#!/bin/sh\n");
        fs::write(&sidecar, good_digest).expect("write good digest");
        assert!(verify_cached_binary(&real_bin, &sidecar, None).expect("check"));
    }

    #[test]
    fn test_v2_w8_8d_cov_go_abi_types_cgo_and_imports() {
        let w32 = crate::abi::TargetIntWidths {
            ptr_bits: 32,
            long_bits: 32,
        };
        let w64 = crate::abi::TargetIntWidths {
            ptr_bits: 64,
            long_bits: 64,
        };
        assert!(crate::abi::map_go_type_to_abi("   ", w64).is_none());
        assert!(crate::abi::map_go_type_to_abi("chan int", w64).is_none());
        for (ty, w, exp_c) in [
            ("*int32", w32, "void *"),
            ("int", w32, "int32_t"),
            ("uint", w32, "uint32_t"),
            ("C.long", w32, "int"),
            ("byte", w64, "uint8_t"),
            ("uint16", w64, "uint16_t"),
            ("uint32", w64, "uint32_t"),
            ("uint64", w64, "uint64_t"),
            ("C.char", w64, "char"),
            ("C.ulong", w64, "unsigned long"),
            ("C.size_t", w64, "size_t"),
            ("C.ssize_t", w64, "ssize_t"),
        ] {
            let mapped = crate::abi::map_go_type_to_abi(ty, w).expect(ty);
            assert_eq!(mapped.c_spelling, exp_c, "type={ty}");
        }
        for (ty, exp_key) in [
            ("unsafe.Pointer", "ptr"),
            ("float32", "f32"),
            ("float64", "f64"),
        ] {
            assert_eq!(
                crate::abi::map_go_type_to_abi(ty, w64).unwrap().key,
                exp_key
            );
        }

        let exports = vec![
            crate::abi::GoExportRecord {
                symbol: "Touch".to_owned(),
                go_name: "Touch".to_owned(),
                is_cgo: false,
                params: vec![("p".to_owned(), "unsafe.Pointer".to_owned())],
                ret_go_type: String::new(),
                file: "a.go".to_owned(),
                start: 0,
                end: 10,
            },
            crate::abi::GoExportRecord {
                symbol: "SkipNonAbi".to_owned(),
                go_name: "SkipNonAbi".to_owned(),
                is_cgo: false,
                params: vec![("s".to_owned(), "string".to_owned())],
                ret_go_type: "int".to_owned(),
                file: "a.go".to_owned(),
                start: 0,
                end: 10,
            },
        ];
        let cgo_src = crate::abi::synthesize_cgo_bridge("example.com/p", &exports, w64);
        assert!(cgo_src.contains("import \"unsafe\""));
        assert!(cgo_src.contains("func Touch(p0 unsafe.Pointer)"));
        assert!(!cgo_src.contains("SkipNonAbi"));

        let empty_src = crate::abi::synthesize_cgo_bridge("example.com/e", &[], w64);
        assert!(empty_src.contains("import _ \"example.com/e\""));

        let imps = crate::abi::extract_go_imports(
            "package p\n// import \"bad\"\n/* import \"nope\" */\nimport (\n  `fmt`\n  \"strings\"\n)\nvar r = `raw`\nvar s = \"a\\\"b\"\nvar c = '\\''\n",
        );
        assert_eq!(imps, vec!["fmt", "strings"]);
    }

    // TEST-V2-W11-11D-COV-GO-CACHE-01
    #[test]
    fn test_v2_w11_11d_cov_verify_cached_binary() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("utiny-w11d-gocache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let bin = dir.join("analyzer");
        let sidecar = dir.join("analyzer.sha256");

        // Missing -> Ok(false)
        assert_eq!(
            crate::abi::verify_cached_binary(&bin, &sidecar, None),
            Ok(false)
        );

        // Symlink bin -> Err
        std::os::unix::fs::symlink(dir.join("target"), &bin).expect("symlink bin");
        assert!(crate::abi::verify_cached_binary(&bin, &sidecar, None).is_err());
        let _ = std::fs::remove_file(&bin);

        // Group/world writable -> Err
        std::fs::write(&bin, b"fake").expect("write bin");
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o777)).expect("chmod");
        assert!(crate::abi::verify_cached_binary(&bin, &sidecar, None).is_err());

        // Non-executable -> Ok(false)
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        assert_eq!(
            crate::abi::verify_cached_binary(&bin, &sidecar, None),
            Ok(false)
        );

        // Executable with wrong uid -> Err
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(crate::abi::verify_cached_binary(&bin, &sidecar, Some(u32::MAX - 1)).is_err());

        // Missing sidecar -> Ok(false)
        assert_eq!(
            crate::abi::verify_cached_binary(&bin, &sidecar, None),
            Ok(false)
        );

        // Symlink sidecar -> Err
        std::os::unix::fs::symlink(&bin, &sidecar).expect("symlink sidecar");
        assert!(crate::abi::verify_cached_binary(&bin, &sidecar, None).is_err());
        let _ = std::fs::remove_file(&sidecar);

        // Mismatched sidecar digest -> Ok(false)
        std::fs::write(&sidecar, "deadbeef").expect("write sidecar");
        assert_eq!(
            crate::abi::verify_cached_binary(&bin, &sidecar, None),
            Ok(false)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

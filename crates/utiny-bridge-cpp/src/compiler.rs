//! Thin host `clang++` upstream bridge compiler (`CompilationMode::NativeBridge`).

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use utiny_base::diagnostic::Diagnostic;
use utiny_base::diagnostic_bag::DiagnosticBag;
use utiny_base::hash::Sha256Builder;
use utiny_base::workspace_model::validate_logical_path;
use utiny_bridge_kit::{
    TempDirGuard, append_abi_surface_digest, bridge_error, build_kind_tag, empty_bridge_output,
    make_llvm_ir_artifact, sanitized_command, stage_file as kit_stage_file,
};
use utiny_frontend_spi::spi::{
    BridgeAbiFunc, BridgeAbiSurface, BridgeArtifact, BridgeBuildKind, BridgeCompileContext,
    BridgeCompileOutput,
};

use crate::abi::extract_abi_surface_and_checks_with_headers;
use crate::diagnostics::parse_clangxx_diagnostics;

#[derive(Debug, Clone)]
struct HostClangxxInfo {
    program: PathBuf,
    llvm_major: u32,
}

static HOST_CLANGXX_INFO: OnceLock<Option<HostClangxxInfo>> = OnceLock::new();

fn parse_clang_major(version_text: &str) -> u32 {
    if let Some(idx) = version_text.find("version ") {
        let rest = &version_text[idx + "version ".len()..];
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if let Ok(maj) = digits.parse::<u32>() {
            return maj;
        }
    }
    0
}

fn probe_clangxx(candidate: &Path) -> Option<HostClangxxInfo> {
    let out = sanitized_command(candidate)
        .arg("--version")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if !text.to_ascii_lowercase().contains("clang") {
        return None;
    }
    let llvm_major = parse_clang_major(&text);
    if llvm_major == 0 {
        return None;
    }
    Some(HostClangxxInfo {
        program: candidate.to_path_buf(),
        llvm_major,
    })
}

fn discover_host_clangxx() -> Option<HostClangxxInfo> {
    if let Some(explicit) = env::var_os("UTINY_CXX").filter(|v| !v.is_empty()) {
        return probe_clangxx(Path::new(&explicit));
    }
    HOST_CLANGXX_INFO
        .get_or_init(|| {
            for name in ["clang++-18", "clang++"] {
                if let Some(info) = probe_clangxx(Path::new(name)) {
                    return Some(info);
                }
            }
            None
        })
        .clone()
}

fn normalize_cpp_standard(std_opt: Option<&str>) -> Result<&'static str, Box<Diagnostic>> {
    match std_opt.unwrap_or("c++20").trim() {
        "c++17" => Ok("c++17"),
        "c++20" => Ok("c++20"),
        "c++23" => Ok("c++23"),
        "gnu++17" => Ok("gnu++17"),
        "gnu++20" => Ok("gnu++20"),
        "gnu++23" => Ok("gnu++23"),
        other => Err(Diagnostic::project_config(
            "E-PROJECT-MANIFEST",
            format!("unsupported C++ standard `{other}`"),
            "use one of: c++17, c++20, c++23, gnu++17, gnu++20, gnu++23",
        )),
    }
}

fn validate_cpp_sanitizers(sanitizers: &[String]) -> Result<(), Box<Diagnostic>> {
    for raw in sanitizers {
        let name = raw.trim();
        if !matches!(name, "address" | "undefined" | "thread") {
            return Err(Diagnostic::project_config(
                "E-NATIVE-SANITIZER-UNKNOWN",
                format!("unknown sanitizer '{name}'"),
                "supported sanitizers are: address, undefined, thread",
            ));
        }
    }
    Ok(())
}

fn validate_macro_key(kind: &str, key: &str) -> Result<(), Box<Diagnostic>> {
    if key.is_empty()
        || key.starts_with('-')
        || key.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(Diagnostic::project_config(
            "E-PROJECT-MANIFEST",
            format!("invalid {kind} macro name `{key}`"),
            "macro names must be non-empty, must not start with `-`, and must not contain whitespace or control characters",
        ));
    }
    Ok(())
}

fn is_cpp_source(path: &str) -> bool {
    path.ends_with(".cpp") || path.ends_with(".cc") || path.ends_with(".cxx")
}

fn is_header(path: &str) -> bool {
    path.ends_with(".hpp")
        || path.ends_with(".hh")
        || path.ends_with(".hxx")
        || path.ends_with(".h")
        || path.ends_with(".inl")
        || path.ends_with(".inc")
        || path.ends_with(".tpp")
        || path.ends_with(".def")
}

fn unit_stem(logical_path: &str) -> String {
    let mut out = String::with_capacity(logical_path.len() + 13);
    for ch in logical_path.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let digest = utiny_base::source::digest_bytes(logical_path.as_bytes());
    let hex = digest.strip_prefix("sha256:").unwrap_or(&digest);
    let hash12 = &hex[..hex.len().min(12)];
    out.push('_');
    out.push_str(hash12);
    out
}

fn compute_digests(
    ctx: &BridgeCompileContext<'_>,
    cpp_std: &str,
    host_llvm_major: u32,
    abi: &BridgeAbiSurface,
) -> (String, String) {
    let file_set: BTreeSet<&str> = ctx.module.files.iter().map(String::as_str).collect();
    let mut sh = Sha256Builder::new();
    sh.field("utiny.bridge.cpp.src.v1");
    sh.field(cpp_std);
    sh.field(ctx.target_triple);
    sh.field(&ctx.opt_level.to_string());
    sh.field(if ctx.debug { "dbg" } else { "nodbg" });
    sh.field(if ctx.pic { "pic" } else { "nopic" });
    sh.field(if ctx.lto { "lto" } else { "nolto" });
    sh.field(if ctx.workspace.unsigned_char {
        "uchar"
    } else {
        "schar"
    });
    sh.field(if ctx.workspace.short_wchar {
        "swchar"
    } else {
        "lwchar"
    });
    sh.field(if ctx.freestanding {
        "freestanding"
    } else {
        "hosted"
    });
    sh.field(ctx.sysroot.unwrap_or(""));
    sh.field(build_kind_tag(ctx.build_kind));
    sh.field(&host_llvm_major.to_string());
    for f in &ctx.workspace.snapshot.files {
        if file_set.contains(f.logical_path.as_str()) {
            sh.field(&f.logical_path);
            sh.field(&f.digest);
        }
    }
    for h in &ctx.workspace.headers {
        sh.field(&h.logical_path);
        sh.field(&h.digest);
    }
    for (k, v) in &ctx.workspace.defines {
        sh.field("wd");
        sh.field(k);
        sh.field(v);
    }
    for (k, v) in &ctx.module.defines {
        sh.field("md");
        sh.field(k);
        sh.field(v);
    }
    for u in &ctx.workspace.undefs {
        sh.field("u");
        sh.field(u);
    }
    for fi in &ctx.workspace.forced_includes {
        sh.field("fi");
        sh.field(fi);
    }
    for inc in &ctx.workspace.include_dirs {
        sh.field("wi");
        sh.field(inc);
    }
    for inc in &ctx.module.include_dirs {
        sh.field("mi");
        sh.field(inc);
    }
    for san in ctx.sanitizers {
        sh.field("san");
        sh.field(san);
    }
    let source_digest = sh.finish_prefixed();

    let mut ih = Sha256Builder::new();
    append_abi_surface_digest(&mut ih, "utiny.bridge.cpp.iface.v1", abi, true);
    let interface_digest = ih.finish_prefixed();
    (source_digest, interface_digest)
}

fn empty_output(
    ctx: &BridgeCompileContext<'_>,
    source_digest: String,
    interface_digest: String,
    abi_surface: BridgeAbiSurface,
    diagnostics: DiagnosticBag,
) -> BridgeCompileOutput {
    empty_bridge_output(
        ctx,
        source_digest,
        interface_digest,
        abi_surface,
        diagnostics,
    )
}

fn runtime_link_libs(ctx: &BridgeCompileContext<'_>) -> Vec<String> {
    if ctx.freestanding
        || ctx.target_triple.starts_with("wasm32")
        || !matches!(
            ctx.build_kind,
            BridgeBuildKind::Executable | BridgeBuildKind::SharedLib
        )
    {
        return Vec::new();
    }
    let lower = ctx.target_triple.to_ascii_lowercase();
    if lower.contains("-windows-msvc") {
        Vec::new()
    } else if lower.contains("-apple-")
        || lower.contains("-darwin")
        || lower.contains("-freebsd")
        || lower.contains("-openbsd")
        || lower.contains("-android")
    {
        vec!["c++".to_owned()]
    } else {
        vec!["stdc++".to_owned()]
    }
}

fn stage_file(stage_root: &Path, logical_path: &str, bytes: &[u8]) -> Result<(), Box<Diagnostic>> {
    kit_stage_file(
        stage_root,
        logical_path,
        bytes,
        "E-CPP-TOOLCHAIN",
        "verify TMPDIR is writable",
    )
}

fn append_include_flag(
    cmd: &mut Command,
    stage_root: &Path,
    raw: &str,
) -> Result<(), Box<Diagnostic>> {
    let trimmed = raw.trim();
    if trimmed.contains('\0') {
        return Err(Diagnostic::project_config(
            "E-PROJECT-INVALID-PATH",
            format!(
                "include directory must not contain NUL byte: {}",
                trimmed.replace('\0', "\\0")
            ),
            "remove NUL bytes from include_dirs",
        ));
    }
    if trimmed.is_empty() {
        return Ok(());
    }
    let p = Path::new(trimmed);
    if p.is_absolute() {
        if p.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(Diagnostic::project_config(
                "E-PROJECT-INVALID-PATH",
                format!("include directory must not contain parent traversal: {trimmed}"),
                "provide a canonical absolute include path without `..`",
            ));
        }
        if p.is_dir() {
            cmd.arg("-isystem").arg(p);
        }
        return Ok(());
    }
    if trimmed == "." || trimmed == "./" {
        cmd.arg("-I").arg(stage_root);
        return Ok(());
    }
    let cleaned = trimmed
        .strip_prefix("./")
        .unwrap_or(trimmed)
        .trim_end_matches('/');
    validate_logical_path(cleaned)?;
    cmd.arg("-I").arg(stage_root.join(cleaned));
    Ok(())
}

fn normalize_lto_target_attrs(ir: &str) -> String {
    const BASELINE_TOKENS: &[&str] = &[
        "\"target-cpu\"=\"x86-64\"",
        "\"target-cpu\"=\"generic\"",
        "\"tune-cpu\"=\"generic\"",
        "\"target-features\"=\"+cmov,+cx8,+fxsr,+mmx,+sse,+sse2,+x87\"",
        "\"target-features\"=\"+fp-armv8,+neon,+outline-atomics,+v8a\"",
        "\"target-features\"=\"+fp-armv8,+neon,+v8a\"",
    ];
    let mut out = String::with_capacity(ir.len());
    for line in ir.lines() {
        if line.starts_with("attributes #") {
            let mut normalized = line.to_owned();
            for tok in BASELINE_TOKENS {
                normalized = normalized.replace(&format!(" {tok}"), "");
            }
            out.push_str(&normalized);
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}

fn make_ir_artifact(unit_id: &str, llvm_major: u32, ir_text: String, lto: bool) -> BridgeArtifact {
    let ir_text = if lto {
        normalize_lto_target_attrs(&ir_text)
    } else {
        ir_text
    };
    make_llvm_ir_artifact(unit_id, llvm_major, ir_text)
}

#[derive(Debug, Clone)]
struct ParsedDefineHeader {
    symbol: String,
    linkage_prefix: Vec<String>,
    calling_conv: Option<String>,
    ret_attrs: Vec<String>,
    ret_ty: String,
    params_raw: String,
    suffix: String,
    comdat_suffix: Option<String>,
    internal_prefix_extras: Vec<String>,
}

fn find_matching_delim(s: &str, open_idx: usize, open: u8, close: u8) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.get(open_idx) != Some(&open) {
        return None;
    }
    let mut depth = 0usize;
    let mut in_quotes = false;
    let mut i = open_idx;
    while i < bytes.len() {
        let b = bytes[i];
        if in_quotes {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_quotes = false;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            in_quotes = true;
        } else if b == open {
            depth += 1;
        } else if b == close {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn tokenize_ir_segment(s: &str) -> Vec<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        let mut paren = 0usize;
        let mut brace = 0usize;
        let mut bracket = 0usize;
        let mut angle = 0usize;
        let mut in_quotes = false;
        while i < bytes.len() {
            let b = bytes[i];
            if in_quotes {
                if b == b'\\' {
                    i = (i + 2).min(bytes.len());
                    continue;
                }
                if b == b'"' {
                    in_quotes = false;
                }
                i += 1;
                continue;
            }
            match b {
                b'"' => in_quotes = true,
                b'(' => paren += 1,
                b')' => paren = paren.saturating_sub(1),
                b'{' => brace += 1,
                b'}' => brace = brace.saturating_sub(1),
                b'[' => bracket += 1,
                b']' => bracket = bracket.saturating_sub(1),
                b'<' => angle += 1,
                b'>' => angle = angle.saturating_sub(1),
                c if c.is_ascii_whitespace()
                    && paren == 0
                    && brace == 0
                    && bracket == 0
                    && angle == 0 =>
                {
                    break;
                }
                _ => {}
            }
            i += 1;
        }
        if i > start {
            out.push(s[start..i].to_owned());
        }
    }
    out
}

fn is_linkage_or_vis_tok(tok: &str) -> bool {
    matches!(
        tok,
        "private"
            | "internal"
            | "available_externally"
            | "linkonce"
            | "weak"
            | "common"
            | "appending"
            | "extern_weak"
            | "linkonce_odr"
            | "weak_odr"
            | "external"
            | "dso_preemptable"
            | "dso_local"
            | "default"
            | "hidden"
            | "protected"
            | "dllimport"
            | "dllexport"
    )
}

fn is_cconv_tok(tok: &str) -> bool {
    matches!(
        tok,
        "ccc"
            | "fastcc"
            | "coldcc"
            | "webkit_jscc"
            | "anyregcc"
            | "preserve_mostcc"
            | "preserve_allcc"
            | "preserve_nonecc"
            | "cxx_fast_tlscc"
            | "tailcc"
            | "swiftcc"
            | "swifttailcc"
            | "ghccc"
            | "cc10"
            | "cc11"
            | "x86_stdcallcc"
            | "x86_fastcallcc"
            | "x86_thiscallcc"
            | "x86_vectorcallcc"
            | "arm_apcscc"
            | "arm_aapcscc"
            | "arm_aapcs_vfpcc"
            | "aarch64_vector_pcs"
    )
}

fn is_ret_attr_tok(tok: &str) -> bool {
    matches!(
        tok,
        "zeroext" | "signext" | "inreg" | "noalias" | "nonnull" | "noundef"
    ) || tok.starts_with("dereferenceable(")
        || tok.starts_with("dereferenceable_or_null(")
        || tok.starts_with("nofpclass(")
        || tok.starts_with("range(")
}

fn parse_ir_symbol_at(s: &str, at_idx: usize) -> Option<(String, usize)> {
    let bytes = s.as_bytes();
    if bytes.get(at_idx) != Some(&b'@') {
        return None;
    }
    let mut i = at_idx + 1;
    if bytes.get(i) == Some(&b'"') {
        i += 1;
        let start = i;
        while i < bytes.len() && bytes[i] != b'"' {
            if bytes[i] == b'\\' {
                i += 1;
            }
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        return Some((s[start..i].to_owned(), i + 1));
    }
    let start = i;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'$' | b'-') {
            i += 1;
        } else {
            break;
        }
    }
    (i > start).then(|| (s[start..i].to_owned(), i))
}

fn format_ir_symbol(sym: &str) -> String {
    if sym
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'$' | b'-'))
        && !sym.is_empty()
    {
        format!("@{sym}")
    } else {
        format!("@\"{sym}\"")
    }
}

fn parse_define_header(line: &str) -> Option<ParsedDefineHeader> {
    let rest = line.strip_prefix("define ")?;
    let trimmed_end = rest.trim_end();
    let before_brace = trimmed_end.strip_suffix('{')?.trim_end();

    let mut in_quotes = false;
    let mut escaped = false;
    let mut at_idx = None;
    let bytes = before_brace.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if in_quotes {
            if escaped {
                escaped = false;
                continue;
            }
            match b {
                b'\\' => escaped = true,
                b'"' => in_quotes = false,
                _ => {}
            }
            continue;
        }
        match b {
            b'"' => in_quotes = true,
            b'@' => {
                at_idx = Some(i);
                break;
            }
            _ => {}
        }
    }
    let at_idx = at_idx?;
    let (symbol, after_sym) = parse_ir_symbol_at(before_brace, at_idx)?;
    if before_brace.as_bytes().get(after_sym) != Some(&b'(') {
        return None;
    }
    let close_paren = find_matching_delim(before_brace, after_sym, b'(', b')')?;
    let params_raw = before_brace[after_sym + 1..close_paren].trim().to_owned();
    let suffix = before_brace[close_paren + 1..].trim().to_owned();

    let prefix_toks = tokenize_ir_segment(&before_brace[..at_idx]);
    let mut linkage_prefix = Vec::new();
    let mut calling_conv = None;
    let mut ret_attrs = Vec::new();
    let mut ret_ty_toks = Vec::new();
    let mut internal_prefix_extras = Vec::new();
    let mut i = 0;
    let mut saw_ret_ty = false;
    while i < prefix_toks.len() {
        let tok = &prefix_toks[i];
        if !saw_ret_ty && is_linkage_or_vis_tok(tok) {
            linkage_prefix.push(tok.clone());
            i += 1;
            continue;
        }
        if !saw_ret_ty && is_cconv_tok(tok) {
            calling_conv = Some(tok.clone());
            internal_prefix_extras.push(tok.clone());
            i += 1;
            continue;
        }
        if !saw_ret_ty && tok == "cc" && i + 1 < prefix_toks.len() {
            let cc = format!("cc {}", prefix_toks[i + 1]);
            calling_conv = Some(cc.clone());
            internal_prefix_extras.push(cc);
            i += 2;
            continue;
        }
        if !saw_ret_ty && is_ret_attr_tok(tok) {
            ret_attrs.push(tok.clone());
            internal_prefix_extras.push(tok.clone());
            i += 1;
            continue;
        }
        if !saw_ret_ty && tok == "align" && i + 1 < prefix_toks.len() {
            ret_attrs.push(format!("align {}", prefix_toks[i + 1]));
            internal_prefix_extras.push(format!("align {}", prefix_toks[i + 1]));
            i += 2;
            continue;
        }
        if !saw_ret_ty && tok == "preemption_specifier" {
            i += 1;
            continue;
        }
        saw_ret_ty = true;
        ret_ty_toks.push(tok.clone());
        internal_prefix_extras.push(tok.clone());
        i += 1;
    }
    if ret_ty_toks.is_empty() {
        return None;
    }
    let comdat_suffix = extract_comdat_suffix(&suffix);
    Some(ParsedDefineHeader {
        symbol,
        linkage_prefix,
        calling_conv,
        ret_attrs,
        ret_ty: ret_ty_toks.join(" "),
        params_raw,
        suffix,
        comdat_suffix,
        internal_prefix_extras,
    })
}

fn extract_comdat_suffix(suffix: &str) -> Option<String> {
    let toks = tokenize_ir_segment(suffix);
    let mut i = 0;
    while i < toks.len() {
        let t = &toks[i];
        if t == "comdat" {
            if let Some(next) = toks.get(i + 1) {
                if next.starts_with('(') && next.ends_with(')') {
                    return Some(format!("comdat{next}"));
                }
            }
            return Some("comdat".to_owned());
        }
        if t.starts_with("comdat(") {
            return Some(t.clone());
        }
        i += 1;
    }
    None
}

fn suffix_is_nounwind(suffix: &str, nounwind_groups: &BTreeSet<String>) -> bool {
    for tok in tokenize_ir_segment(suffix) {
        if tok == "nounwind" || (tok.starts_with('#') && nounwind_groups.contains(&tok)) {
            return true;
        }
    }
    false
}

fn strip_external_suffix_attrs(suffix: &str) -> String {
    let toks = tokenize_ir_segment(suffix);
    let mut kept = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        let t = &toks[i];
        if t == "comdat" {
            i += if toks
                .get(i + 1)
                .is_some_and(|n| n.starts_with('(') && n.ends_with(')'))
            {
                2
            } else {
                1
            };
            continue;
        }
        if t.starts_with("comdat(") {
            i += 1;
            continue;
        }
        if t == "section" && i + 1 < toks.len() {
            i += 2;
            continue;
        }
        kept.push(t.as_str());
        i += 1;
    }
    kept.join(" ")
}

fn split_top_level_params(params_raw: &str) -> Option<Vec<(String, String)>> {
    let trimmed = params_raw.trim();
    if trimmed.is_empty() {
        return Some(Vec::new());
    }
    let bytes = trimmed.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0;
    let mut paren = 0usize;
    let mut brace = 0usize;
    let mut bracket = 0usize;
    let mut angle = 0usize;
    let mut in_quotes = false;
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate() {
        if in_quotes {
            if escaped {
                escaped = false;
                continue;
            }
            match b {
                b'\\' => escaped = true,
                b'"' => in_quotes = false,
                _ => {}
            }
            continue;
        }
        match b {
            b'"' => in_quotes = true,
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'{' => brace += 1,
            b'}' => brace = brace.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b'<' => angle += 1,
            b'>' => angle = angle.saturating_sub(1),
            b',' if paren == 0 && brace == 0 && bracket == 0 && angle == 0 => {
                parts.push(trimmed[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(trimmed[start..].trim());

    let mut out = Vec::with_capacity(parts.len());
    for (idx, part) in parts.into_iter().enumerate() {
        if part == "..." {
            // Do not wrap variadic definitions; ABI-CC-07 rejects varargs exports.
            return None;
        }
        let toks = tokenize_ir_segment(part);
        if toks.is_empty() {
            continue;
        }
        let ty_and_attrs = if toks.last().is_some_and(|t| t.starts_with('%')) {
            toks[..toks.len() - 1].join(" ")
        } else {
            toks.join(" ")
        };
        out.push((ty_and_attrs, format!("%__utiny_p{idx}")));
    }
    Some(out)
}

fn alloc_unique_impl_sym(existing: &mut BTreeSet<String>, base_sym: &str) -> String {
    let mut candidate = format!("__utiny_cc10_impl_{base_sym}");
    let mut n = 1usize;
    while !existing.insert(candidate.clone()) {
        candidate = format!("__utiny_cc10_impl_{base_sym}_{n}");
        n += 1;
    }
    candidate
}

fn build_terminate_wrapper(header: &ParsedDefineHeader, target_sym: &str) -> Option<String> {
    let params = split_top_level_params(&header.params_raw)?;
    let wrap_params = params
        .iter()
        .map(|(ty, nm)| format!("{ty} {nm}"))
        .collect::<Vec<_>>()
        .join(", ");
    let invoke_args = params
        .iter()
        .map(|(ty, nm)| format!("{ty} {nm}"))
        .collect::<Vec<_>>()
        .join(", ");
    let linkage_part = if header.linkage_prefix.is_empty() {
        String::new()
    } else {
        format!("{} ", header.linkage_prefix.join(" "))
    };
    let comdat_part = header
        .comdat_suffix
        .as_deref()
        .map(|c| format!("{c} "))
        .unwrap_or_default();
    let cc_prefix = header
        .calling_conv
        .as_deref()
        .map(|c| format!("{c} "))
        .unwrap_or_default();
    let ret_attr_prefix = if header.ret_attrs.is_empty() {
        String::new()
    } else {
        format!("{} ", header.ret_attrs.join(" "))
    };
    let ret_spec = format!("{ret_attr_prefix}{}", header.ret_ty);
    let wrap_name = format_ir_symbol(&header.symbol);
    let target_name = format_ir_symbol(target_sym);
    if header.ret_ty == "void" {
        Some(format!(
            "define {linkage_part}{cc_prefix}void {wrap_name}({wrap_params}) {comdat_part}personality ptr @__gxx_personality_v0 {{\n\
entry:\n\
  invoke {cc_prefix}void {target_name}({invoke_args})\n\
          to label %__utiny_ok unwind label %__utiny_lpad\n\
__utiny_ok:\n\
  ret void\n\
__utiny_lpad:\n\
  %__utiny_lp = landingpad {{ ptr, i32 }}\n\
          catch ptr null\n\
  %__utiny_exn = extractvalue {{ ptr, i32 }} %__utiny_lp, 0\n\
  %__utiny_ign = call ptr @__cxa_begin_catch(ptr %__utiny_exn)\n\
  call void @_ZSt9terminatev()\n\
  unreachable\n\
}}\n"
        ))
    } else {
        Some(format!(
            "define {linkage_part}{cc_prefix}{ret_spec} {wrap_name}({wrap_params}) {comdat_part}personality ptr @__gxx_personality_v0 {{\n\
entry:\n\
  %__utiny_ret = invoke {cc_prefix}{ret_spec} {target_name}({invoke_args})\n\
          to label %__utiny_ok unwind label %__utiny_lpad\n\
__utiny_ok:\n\
  ret {} %__utiny_ret\n\
__utiny_lpad:\n\
  %__utiny_lp = landingpad {{ ptr, i32 }}\n\
          catch ptr null\n\
  %__utiny_exn = extractvalue {{ ptr, i32 }} %__utiny_lp, 0\n\
  %__utiny_ign = call ptr @__cxa_begin_catch(ptr %__utiny_exn)\n\
  call void @_ZSt9terminatev()\n\
  unreachable\n\
}}\n",
            header.ret_ty
        ))
    }
}

fn split_alias_rhs(rhs: &str) -> Option<(&str, &str)> {
    if let Some(tail) = rhs.strip_prefix("alias ") {
        Some(("", tail))
    } else {
        rhs.split_once(" alias ")
    }
}

fn rewrite_alias_to_internal(impl_alias: &str, alias_prefix: &str, alias_tail: &str) -> String {
    let kept: Vec<String> = tokenize_ir_segment(alias_prefix)
        .into_iter()
        .filter(|t| {
            !is_linkage_or_vis_tok(t)
                && !matches!(t.as_str(), "unnamed_addr" | "local_unnamed_addr")
        })
        .collect();
    if kept.is_empty() {
        format!(
            "{} = internal alias {alias_tail}",
            format_ir_symbol(impl_alias)
        )
    } else {
        format!(
            "{} = internal {} alias {alias_tail}",
            format_ir_symbol(impl_alias),
            kept.join(" ")
        )
    }
}

fn parse_alias_line(line: &str) -> Option<(String, String)> {
    if !line.starts_with('@') || !line.contains(" alias ") {
        return None;
    }
    let (sym, _) = parse_ir_symbol_at(line, 0)?;
    let (_, rhs) = line.split_once(" alias ")?;
    let target_at = rhs.rfind('@')?;
    let (target, _) = parse_ir_symbol_at(rhs, target_at)?;
    Some((sym, target))
}

/// Wraps every non-hidden public `extern "C"` export defined in `ir_text` (or aliased to a
/// non-`nounwind` definition in the same TU) with an Itanium C++ ABI terminate guard so no
/// runtime exception can ever unwind across a `utiny.abi.v1` boundary (`ABI-CC-10`).
fn inject_abi_cc10_unwind_guards(ir_text: &str, exports: &[BridgeAbiFunc]) -> (String, usize) {
    let target_exports: BTreeSet<&str> = exports
        .iter()
        .filter(|e| e.is_exported && !e.is_hidden && e.symbol != "main")
        .map(|e| e.symbol.as_str())
        .collect();
    if target_exports.is_empty() {
        return (ir_text.to_owned(), 0);
    }

    let mut nounwind_groups = BTreeSet::new();
    let mut existing_syms = BTreeSet::new();
    let mut defined_headers: BTreeMap<String, ParsedDefineHeader> = BTreeMap::new();
    for line in ir_text.lines() {
        if let Some(rest) = line.strip_prefix("attributes #") {
            if let Some((num, body)) = rest.split_once(" = {") {
                let inner = body.trim_end_matches('}');
                if tokenize_ir_segment(inner).iter().any(|t| t == "nounwind") {
                    nounwind_groups.insert(format!("#{}", num.trim()));
                }
            }
        } else if let Some(h) = parse_define_header(line) {
            existing_syms.insert(h.symbol.clone());
            defined_headers.insert(h.symbol.clone(), h);
        } else if let Some(rest) = line.strip_prefix("declare ") {
            if let Some(at) = rest.find('@') {
                if let Some((sym, _)) = parse_ir_symbol_at(rest, at) {
                    existing_syms.insert(sym);
                }
            }
        } else if line.starts_with('@') {
            if let Some((sym, _)) = parse_ir_symbol_at(line, 0) {
                existing_syms.insert(sym);
            }
        }
    }

    let mut out_lines: Vec<String> = Vec::new();
    let mut wrappers: Vec<String> = Vec::new();
    let mut wrapped_count = 0usize;
    let mut wrapped_targets: BTreeMap<String, String> = BTreeMap::new();

    for line in ir_text.lines() {
        if let Some(h) = parse_define_header(line) {
            if target_exports.contains(h.symbol.as_str())
                && !suffix_is_nounwind(&h.suffix, &nounwind_groups)
            {
                let impl_sym = alloc_unique_impl_sym(&mut existing_syms, &h.symbol);
                if let Some(wrapper) = build_terminate_wrapper(&h, &impl_sym) {
                    let clean_suffix = strip_external_suffix_attrs(&h.suffix);
                    let suffix_part = if clean_suffix.is_empty() {
                        String::new()
                    } else {
                        format!(" {clean_suffix}")
                    };
                    let rewritten = format!(
                        "define internal {} {}({}){suffix_part} {{",
                        h.internal_prefix_extras.join(" "),
                        format_ir_symbol(&impl_sym),
                        h.params_raw
                    );
                    out_lines.push(rewritten);
                    wrapped_targets.insert(h.symbol.clone(), impl_sym);
                    wrappers.push(wrapper);
                    wrapped_count += 1;
                    continue;
                }
            }
        }
        out_lines.push(line.to_owned());
    }

    // Also guard exported aliases pointing to a defined non-`nounwind` function in this TU.
    for line in &mut out_lines {
        let Some((alias_sym, aliasee)) = parse_alias_line(line) else {
            continue;
        };
        if !target_exports.contains(alias_sym.as_str()) {
            continue;
        }
        let Some(target_hdr) = defined_headers.get(&aliasee) else {
            continue;
        };
        if suffix_is_nounwind(&target_hdr.suffix, &nounwind_groups) {
            continue;
        }
        let Some((_, rhs)) = line.split_once(" = ") else {
            continue;
        };
        let Some((alias_prefix, alias_tail)) = split_alias_rhs(rhs) else {
            continue;
        };
        let mut alias_hdr = target_hdr.clone();
        alias_hdr.symbol = alias_sym.clone();
        alias_hdr.linkage_prefix = tokenize_ir_segment(alias_prefix)
            .into_iter()
            .filter(|t| is_linkage_or_vis_tok(t))
            .collect();
        alias_hdr.comdat_suffix = None;
        let impl_alias = alloc_unique_impl_sym(&mut existing_syms, &alias_sym);
        let target_ref = wrapped_targets
            .get(&aliasee)
            .cloned()
            .unwrap_or_else(|| aliasee.clone());
        if let Some(wrapper) = build_terminate_wrapper(&alias_hdr, &target_ref) {
            *line = rewrite_alias_to_internal(&impl_alias, alias_prefix, alias_tail);
            wrappers.push(wrapper);
            wrapped_count += 1;
        }
    }

    if wrapped_count == 0 {
        return (ir_text.to_owned(), 0);
    }

    let mut missing_decls = Vec::new();
    for (sym, decl) in [
        (
            "__gxx_personality_v0",
            "declare i32 @__gxx_personality_v0(...)",
        ),
        ("__cxa_begin_catch", "declare ptr @__cxa_begin_catch(ptr)"),
        ("_ZSt9terminatev", "declare void @_ZSt9terminatev()"),
    ] {
        if !existing_syms.contains(sym) {
            missing_decls.push(decl.to_owned());
        }
    }

    let insert_at = out_lines
        .iter()
        .position(|l| l.starts_with("attributes #") || l.starts_with('!'))
        .unwrap_or(out_lines.len());

    let mut result = String::with_capacity(ir_text.len() + wrappers.len() * 480 + 160);
    for line in &out_lines[..insert_at] {
        result.push_str(line);
        result.push('\n');
    }
    if !wrappers.is_empty() {
        result.push('\n');
        for w in &wrappers {
            result.push_str(w);
            result.push('\n');
        }
    }
    if !missing_decls.is_empty() {
        for d in &missing_decls {
            result.push_str(d);
            result.push('\n');
        }
        result.push('\n');
    }
    for line in &out_lines[insert_at..] {
        result.push_str(line);
        result.push('\n');
    }
    (result, wrapped_count)
}

/// Compiles a single C++ module via host `clang++` (`CompilationMode::NativeBridge`).
pub fn compile_cpp_bridge(ctx: &BridgeCompileContext<'_>) -> BridgeCompileOutput {
    let cpp_std = match normalize_cpp_standard(ctx.workspace.language_standard.as_deref()) {
        Ok(s) => s,
        Err(diag) => {
            let mut bag = DiagnosticBag::new(ctx.limits);
            bag.push_boxed(diag);
            return empty_output(
                ctx,
                String::new(),
                String::new(),
                BridgeAbiSurface::default(),
                bag,
            );
        }
    };

    if let Err(diag) = validate_cpp_sanitizers(ctx.sanitizers) {
        let mut bag = DiagnosticBag::new(ctx.limits);
        bag.push_boxed(diag);
        return empty_output(
            ctx,
            String::new(),
            String::new(),
            BridgeAbiSurface::default(),
            bag,
        );
    }

    for k in ctx
        .workspace
        .defines
        .keys()
        .chain(ctx.module.defines.keys())
    {
        if let Err(diag) = validate_macro_key("define", k) {
            let mut bag = DiagnosticBag::new(ctx.limits);
            bag.push_boxed(diag);
            return empty_output(
                ctx,
                String::new(),
                String::new(),
                BridgeAbiSurface::default(),
                bag,
            );
        }
    }
    for u in &ctx.workspace.undefs {
        if let Err(diag) = validate_macro_key("undef", u) {
            let mut bag = DiagnosticBag::new(ctx.limits);
            bag.push_boxed(diag);
            return empty_output(
                ctx,
                String::new(),
                String::new(),
                BridgeAbiSurface::default(),
                bag,
            );
        }
    }

    let (abi_surface, abi_diags) = extract_abi_surface_and_checks_with_headers(
        &ctx.module.module_id,
        &ctx.module.language_profile,
        &ctx.workspace.snapshot,
        &ctx.workspace.headers,
        &ctx.module.files,
        ctx.target_triple,
    );

    let host_opt = discover_host_clangxx();
    let (source_digest, interface_digest) = compute_digests(
        ctx,
        cpp_std,
        host_opt.as_ref().map_or(0, |h| h.llvm_major),
        &abi_surface,
    );

    let mut bag = DiagnosticBag::new(ctx.limits);
    for d in abi_diags {
        bag.push(d);
    }

    let Some(host) = host_opt else {
        bag.push_boxed(bridge_error(
            "E-CPP-TOOLCHAIN",
            "host `clang++` compiler was not found or failed `--version`",
            "install `clang++-18` or set `UTINY_CXX` to a valid clang++ executable",
        ));
        return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
    };

    if ctx.lto && host.llvm_major != 18 {
        bag.push_boxed(bridge_error(
            "E-CPP-TOOLCHAIN",
            format!(
                "--lto requires LLVM 18 clang++, but detected LLVM major version {}",
                host.llvm_major
            ),
            "install `clang++-18` or build without `--lto`",
        ));
        return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
    }

    let stage = match TempDirGuard::new("cpp-tu") {
        Ok(s) => s,
        Err(e) => {
            bag.push_boxed(bridge_error(
                "E-CPP-TOOLCHAIN",
                format!("failed to create staging directory for clang++: {e}"),
                "verify TMPDIR is writable",
            ));
            return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
        }
    };

    let module_file_set: BTreeSet<&str> = ctx.module.files.iter().map(String::as_str).collect();
    let mut file_contents: BTreeMap<String, &str> = BTreeMap::new();
    for captured in &ctx.workspace.snapshot.files {
        let keep = module_file_set.contains(captured.logical_path.as_str())
            || is_header(&captured.logical_path);
        if !keep {
            continue;
        }
        if let Err(diag) = stage_file(stage.path(), &captured.logical_path, &captured.bytes) {
            bag.push_boxed(diag);
            return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
        }
        if let Ok(text) = std::str::from_utf8(&captured.bytes) {
            file_contents.insert(captured.logical_path.clone(), text);
        }
    }
    for hdr in &ctx.workspace.headers {
        if let Err(diag) = stage_file(stage.path(), &hdr.logical_path, &hdr.bytes) {
            bag.push_boxed(diag);
            return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
        }
        if let Ok(text) = std::str::from_utf8(&hdr.bytes) {
            file_contents.insert(hdr.logical_path.clone(), text);
        }
    }

    let mut tu_paths: Vec<&str> = ctx
        .module
        .files
        .iter()
        .map(String::as_str)
        .filter(|p| is_cpp_source(p))
        .collect();
    tu_paths.sort_unstable();
    if tu_paths.is_empty() {
        bag.push_boxed(bridge_error(
            "E-CPP-COMPILE",
            format!(
                "C++ module `{}` contains no `.cpp`/`.cc`/`.cxx` translation units",
                ctx.module.module_id
            ),
            "list at least one C++ source file in the module",
        ));
        return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
    }

    let mut common_includes: Vec<&str> = Vec::new();
    let mut seen_inc: BTreeSet<&str> = BTreeSet::new();
    for inc in ctx
        .workspace
        .include_dirs
        .iter()
        .chain(ctx.module.include_dirs.iter())
    {
        if seen_inc.insert(inc.as_str()) {
            common_includes.push(inc.as_str());
        }
    }

    let mut defines = ctx.workspace.defines.clone();
    for (k, v) in &ctx.module.defines {
        defines.insert(k.clone(), v.clone());
    }

    let emit_ir = ctx.build_kind == BridgeBuildKind::LlvmIr || ctx.lto;
    let has_public_exports = abi_surface
        .exports
        .iter()
        .any(|e| e.is_exported && !e.is_hidden && e.symbol != "main");
    let stage_via_ll =
        emit_ir || (ctx.build_kind != BridgeBuildKind::CheckOnly && has_public_exports);
    let mut artifacts: Vec<BridgeArtifact> = Vec::new();

    for tu_rel in tu_paths {
        let mut cmd = sanitized_command(&host.program);
        cmd.arg(format!("-std={cpp_std}"));
        if !ctx.target_triple.is_empty() {
            cmd.args(["-target", ctx.target_triple]);
        }
        cmd.args([
            "-fno-caret-diagnostics",
            "-fno-color-diagnostics",
            "-fdiagnostics-show-option",
            "-fdiagnostics-absolute-paths",
            "-Wall",
            "-Werror=return-type",
            "-Werror=return-stack-address",
            "-Werror=array-bounds",
            "-Werror=division-by-zero",
        ]);
        for inc in &common_includes {
            if let Err(diag) = append_include_flag(&mut cmd, stage.path(), inc) {
                bag.push_boxed(diag);
                return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
            }
        }
        for (k, v) in &defines {
            if v.is_empty() {
                cmd.arg(format!("-D{k}"));
            } else {
                cmd.arg(format!("-D{k}={v}"));
            }
        }
        for u in &ctx.workspace.undefs {
            cmd.arg(format!("-U{u}"));
        }
        for fi in &ctx.workspace.forced_includes {
            if let Err(diag) = validate_logical_path(fi) {
                bag.push_boxed(diag);
                return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
            }
            cmd.arg("-include").arg(stage.path().join(fi));
        }
        if let Some(sr) = ctx.sysroot {
            cmd.arg(format!("--sysroot={sr}"));
        }
        if ctx.freestanding {
            cmd.arg("-ffreestanding");
        }
        if ctx.workspace.unsigned_char {
            cmd.arg("-funsigned-char");
        }
        if ctx.workspace.short_wchar {
            cmd.arg("-fshort-wchar");
        }
        if !ctx.sanitizers.is_empty() {
            cmd.arg(format!("-fsanitize={}", ctx.sanitizers.join(",")));
        }
        if ctx.debug {
            cmd.arg("-g");
        }
        if ctx.pic || ctx.build_kind == BridgeBuildKind::SharedLib {
            cmd.arg("-fPIC");
        }

        let tu_path = Path::new(tu_rel);
        let stem = unit_stem(tu_rel);
        cmd.current_dir(stage.path());
        cmd.arg(format!("-ffile-prefix-map={}=", stage.path().display()));
        let out_path = if ctx.build_kind == BridgeBuildKind::CheckOnly {
            cmd.arg("-fsyntax-only").arg(tu_path);
            None
        } else if stage_via_ll {
            let p = stage.path().join(format!("{stem}.ll"));
            cmd.arg("-emit-llvm").arg("-S");
            if ctx.lto && ctx.opt_level == 0 {
                // Under `--lto -O0`, emit unoptimized IR without `optnone`/`noinline`
                // so downstream `opt -O2` Cross-LTO can inline across languages
                // (while defining `__OPTIMIZE__=1` to match `-O1` frontend attrs).
                cmd.args(["-O1", "-Xclang", "-disable-llvm-optzns"]);
            } else if !emit_ir && ctx.opt_level > 0 {
                // Avoid double-running LLVM optimizations; `-x ir -c -O{n}` optimizes once.
                cmd.args([
                    format!("-O{}", ctx.opt_level.min(3)),
                    "-Xclang".to_owned(),
                    "-disable-llvm-optzns".to_owned(),
                ]);
            } else {
                cmd.arg(format!("-O{}", ctx.opt_level.min(3)));
            }
            cmd.arg(tu_path).arg("-o").arg(&p);
            Some(p)
        } else {
            let p = stage.path().join(format!("{stem}.o"));
            cmd.arg("-c")
                .arg(format!("-O{}", ctx.opt_level.min(3)))
                .arg(tu_path)
                .arg("-o")
                .arg(&p);
            Some(p)
        };

        let output = match cmd.output() {
            Ok(o) => o,
            Err(e) => {
                bag.push_boxed(bridge_error(
                    "E-CPP-TOOLCHAIN",
                    format!("failed to invoke `{}`: {e}", host.program.display()),
                    "verify clang++ is installed and executable",
                ));
                return empty_output(ctx, source_digest, interface_digest, abi_surface, bag);
            }
        };

        let stderr = String::from_utf8_lossy(&output.stderr);
        parse_clangxx_diagnostics(
            &stderr,
            stage.path(),
            stage.path(),
            &file_contents,
            &mut bag,
        );

        if !output.status.success() {
            if !bag.has_errors() {
                bag.push_boxed(bridge_error(
                    "E-CPP-COMPILE",
                    format!(
                        "clang++ exited with {}: {}",
                        output.status.code().unwrap_or(-1),
                        stderr.trim()
                    ),
                    "inspect upstream clang++ diagnostics",
                ));
            }
            continue;
        }

        if let Some(p) = out_path {
            if stage_via_ll {
                let raw_ir = match fs::read_to_string(&p) {
                    Ok(s) => s,
                    Err(e) => {
                        bag.push_boxed(bridge_error(
                            "E-CPP-TOOLCHAIN",
                            format!("failed to read emitted LLVM IR `{}`: {e}", p.display()),
                            "verify clang++ emitted the requested IR file",
                        ));
                        continue;
                    }
                };
                let (guarded_ir, wrapped) =
                    inject_abi_cc10_unwind_guards(&raw_ir, &abi_surface.exports);
                if emit_ir {
                    let unit_id = format!("{}::{tu_rel}", ctx.module.module_id);
                    artifacts.push(make_ir_artifact(
                        &unit_id,
                        host.llvm_major,
                        guarded_ir,
                        ctx.lto,
                    ));
                } else {
                    if wrapped > 0 {
                        if let Err(e) = fs::write(&p, guarded_ir.as_bytes()) {
                            bag.push_boxed(bridge_error(
                                "E-CPP-TOOLCHAIN",
                                format!("failed to write guarded LLVM IR `{}`: {e}", p.display()),
                                "verify TMPDIR is writable",
                            ));
                            continue;
                        }
                    }
                    let obj_path = stage.path().join(format!("{stem}.o"));
                    let mut ir_cmd = sanitized_command(&host.program);
                    ir_cmd.args(["-x", "ir", "-c", "-Wno-override-module"]);
                    if !ctx.target_triple.is_empty() {
                        ir_cmd.args(["-target", ctx.target_triple]);
                    }
                    ir_cmd.arg(format!("-O{}", ctx.opt_level.min(3)));
                    if let Some(sr) = ctx.sysroot {
                        ir_cmd.arg(format!("--sysroot={sr}"));
                    }
                    if !ctx.sanitizers.is_empty() {
                        ir_cmd.arg(format!("-fsanitize={}", ctx.sanitizers.join(",")));
                    }
                    if ctx.debug {
                        ir_cmd.arg("-g");
                    }
                    if ctx.pic || ctx.build_kind == BridgeBuildKind::SharedLib {
                        ir_cmd.arg("-fPIC");
                    }
                    ir_cmd.arg(&p).arg("-o").arg(&obj_path);
                    match ir_cmd.output() {
                        Ok(o) if o.status.success() => match fs::read(&obj_path) {
                            Ok(bytes) => artifacts.push(BridgeArtifact::ObjectFile {
                                name: format!("{stem}.o"),
                                bytes,
                            }),
                            Err(e) => bag.push_boxed(bridge_error(
                                "E-CPP-TOOLCHAIN",
                                format!(
                                    "failed to read emitted object `{}`: {e}",
                                    obj_path.display()
                                ),
                                "verify clang++ emitted the requested object file",
                            )),
                        },
                        Ok(o) => bag.push_boxed(bridge_error(
                            "E-CPP-COMPILE",
                            format!(
                                "clang++ failed compiling guarded LLVM IR ({}): {}",
                                o.status.code().unwrap_or(-1),
                                String::from_utf8_lossy(&o.stderr).trim()
                            ),
                            "inspect ABI-CC-10 terminate-guard LLVM IR",
                        )),
                        Err(e) => bag.push_boxed(bridge_error(
                            "E-CPP-TOOLCHAIN",
                            format!("failed to invoke `{}` on IR: {e}", host.program.display()),
                            "verify clang++ is installed and executable",
                        )),
                    }
                }
            } else {
                match fs::read(&p) {
                    Ok(bytes) => artifacts.push(BridgeArtifact::ObjectFile {
                        name: format!("{stem}.o"),
                        bytes,
                    }),
                    Err(e) => bag.push_boxed(bridge_error(
                        "E-CPP-TOOLCHAIN",
                        format!("failed to read emitted object `{}`: {e}", p.display()),
                        "verify clang++ emitted the requested object file",
                    )),
                }
            }
        }
    }

    if bag.has_errors() {
        artifacts.clear();
    }

    let extra_link_libs = if bag.has_errors() {
        Vec::new()
    } else {
        runtime_link_libs(ctx)
    };

    BridgeCompileOutput {
        module_id: ctx.module.module_id.clone(),
        source_digest,
        interface_digest,
        ssa_modules: Vec::new(),
        artifacts,
        abi_surface,
        extra_link_libs,
        extra_link_args: Vec::new(),
        diagnostics: bag,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::compiler::{
        append_include_flag, compile_cpp_bridge, compute_digests, is_header,
        normalize_cpp_standard, normalize_lto_target_attrs, parse_clang_major, parse_define_header,
        probe_clangxx, runtime_link_libs, split_top_level_params, unit_stem,
    };
    use utiny_base::diagnostic::DiagnosticLimits;
    use utiny_base::source::{CapturedFile, Snapshot, digest_bytes};
    use utiny_base::workspace_model::{ModuleSnapshot, WorkspaceSnapshot};
    use utiny_frontend_spi::spi::{BridgeAbiSurface, BridgeBuildKind, BridgeCompileContext};

    fn test_workspace(files: Vec<(&str, &str)>) -> WorkspaceSnapshot {
        let captured = files
            .into_iter()
            .map(|(p, s)| CapturedFile {
                logical_path: p.to_owned(),
                bytes: s.as_bytes().to_vec(),
                digest: digest_bytes(s.as_bytes()),
            })
            .collect();
        let snapshot = Snapshot::from_files("cpp", "native", captured).unwrap();
        let module = ModuleSnapshot {
            module_id: "m".to_owned(),
            language_profile: "cpp".to_owned(),
            dir: None,
            files: snapshot
                .files
                .iter()
                .map(|f| f.logical_path.clone())
                .collect(),
            include_dirs: Vec::new(),
            defines: Default::default(),
        };
        WorkspaceSnapshot {
            snapshot,
            discovery: utiny_base::workspace_model::DiscoveryMode::Explicit,
            module_path: None,
            modules: vec![module],
            headers: Vec::new(),
            include_dirs: Vec::new(),
            defines: Default::default(),
            stdlib: true,
            entry_module: Some("m".to_owned()),
            forced_includes: Vec::new(),
            language_standard: Some("c++20".to_owned()),
            freestanding: false,
            unsigned_char: false,
            short_wchar: false,
            undefs: Vec::new(),
            codegen_flags: Vec::new(),
            root_dir: None,
        }
    }

    fn base_ctx<'a>(
        ws: &'a WorkspaceSnapshot,
        target_triple: &'a str,
        sanitizers: &'a [String],
        build_kind: BridgeBuildKind,
        deps: &'a std::collections::BTreeMap<String, String>,
    ) -> BridgeCompileContext<'a> {
        BridgeCompileContext {
            workspace: ws,
            module: &ws.modules[0],
            target_triple,
            sysroot: None,
            freestanding: false,
            opt_level: 0,
            debug: false,
            pic: false,
            lto: false,
            build_kind,
            link_dirs: &[],
            link_libs: &[],
            sanitizers,
            snapshot_id: &ws.snapshot.id,
            dep_interfaces: deps,
            shared_state: None,
            is_mixed: false,
            limits: DiagnosticLimits::default(),
        }
    }

    #[test]
    fn parses_clang_major_and_validates_standards() {
        assert_eq!(
            parse_clang_major("Ubuntu clang version 18.1.3 (1ubuntu1)"),
            18
        );
        assert_eq!(normalize_cpp_standard(None).unwrap(), "c++20");
        assert_eq!(normalize_cpp_standard(Some("gnu++23")).unwrap(), "gnu++23");
        assert!(normalize_cpp_standard(Some("c++99")).is_err());
        assert_ne!(unit_stem("a/util.cpp"), unit_stem("b/util.cpp"));
        let stripped = normalize_lto_target_attrs(
            "attributes #1 = { mustprogress uwtable \"target-cpu\"=\"x86-64\" \"target-features\"=\"+cmov,+cx8,+fxsr,+mmx,+sse,+sse2,+x87\" \"tune-cpu\"=\"generic\" }\nattributes #2 = { \"target-features\"=\"+avx2\" }\n",
        );
        assert!(!stripped.contains("target-cpu"));
        assert!(!stripped.contains("+cmov"));
        assert!(stripped.contains("+avx2"));
    }

    #[test]
    fn unit_stem_hashes_logical_path_to_prevent_collisions() {
        assert_ne!(unit_stem("a_b/util.cpp"), unit_stem("a/b_util.cpp"));
        assert_ne!(unit_stem("foo-bar.cpp"), unit_stem("foo_bar.cpp"));
        assert_ne!(unit_stem("util.cpp"), unit_stem("util_cpp"));
        assert_eq!(unit_stem("a_b/util.cpp"), unit_stem("a_b/util.cpp"));
    }

    #[test]
    fn validates_sanitizers_defines_and_undefs_in_check_mode() {
        let deps = std::collections::BTreeMap::new();
        let ws = test_workspace(vec![("main.cpp", "int main() { return 0; }\n")]);
        let bogus_san = vec!["bogus".to_owned()];
        let out = compile_cpp_bridge(&base_ctx(
            &ws,
            "x86_64-unknown-linux-gnu",
            &bogus_san,
            BridgeBuildKind::CheckOnly,
            &deps,
        ));
        assert!(
            out.diagnostics
                .items()
                .iter()
                .any(|d| d.code == "E-NATIVE-SANITIZER-UNKNOWN"),
            "expected E-NATIVE-SANITIZER-UNKNOWN, got {:?}",
            out.diagnostics.items()
        );

        for bad_key in ["", "-fsyntax-only", "FOO BAR", "BAD\nKEY"] {
            let mut ws_def = ws.clone();
            ws_def.defines.insert(bad_key.to_owned(), "1".to_owned());
            let out_def = compile_cpp_bridge(&base_ctx(
                &ws_def,
                "x86_64-unknown-linux-gnu",
                &[],
                BridgeBuildKind::CheckOnly,
                &deps,
            ));
            assert!(
                out_def
                    .diagnostics
                    .items()
                    .iter()
                    .any(|d| d.code == "E-PROJECT-MANIFEST"),
                "expected E-PROJECT-MANIFEST for define `{bad_key:?}`, got {:?}",
                out_def.diagnostics.items()
            );

            let mut ws_undef = ws.clone();
            ws_undef.undefs.push(bad_key.to_owned());
            let out_undef = compile_cpp_bridge(&base_ctx(
                &ws_undef,
                "x86_64-unknown-linux-gnu",
                &[],
                BridgeBuildKind::CheckOnly,
                &deps,
            ));
            assert!(
                out_undef
                    .diagnostics
                    .items()
                    .iter()
                    .any(|d| d.code == "E-PROJECT-MANIFEST"),
                "expected E-PROJECT-MANIFEST for undef `{bad_key:?}`, got {:?}",
                out_undef.diagnostics.items()
            );
        }
    }

    #[test]
    fn probe_clangxx_rejects_non_clang_compiler() {
        assert!(probe_clangxx(Path::new("g++")).is_none());
    }

    #[test]
    fn include_flag_and_stageable_extensions_and_link_libs() {
        let mut cmd = std::process::Command::new("true");
        let root = Path::new("/tmp/stage-root");
        assert!(append_include_flag(&mut cmd, root, "include/").is_ok());
        let nul_err = append_include_flag(&mut cmd, root, "inc\0bad").unwrap_err();
        assert_eq!(nul_err.code, "E-PROJECT-INVALID-PATH");

        for ext in ["a.inl", "b.inc", "c.tpp", "d.def", "e.hpp"] {
            assert!(
                is_header(ext),
                "expected stageable include extension: {ext}"
            );
        }

        let ws = test_workspace(vec![("main.cpp", "int main() { return 0; }\n")]);
        let deps = std::collections::BTreeMap::new();
        for triple in [
            "aarch64-apple-darwin",
            "x86_64-apple-darwin",
            "x86_64-unknown-freebsd",
            "x86_64-unknown-openbsd",
            "aarch64-linux-android",
        ] {
            assert_eq!(
                runtime_link_libs(&base_ctx(
                    &ws,
                    triple,
                    &[],
                    BridgeBuildKind::Executable,
                    &deps
                )),
                vec!["c++"]
            );
        }
        assert!(
            runtime_link_libs(&base_ctx(
                &ws,
                "x86_64-pc-windows-msvc",
                &[],
                BridgeBuildKind::Executable,
                &deps
            ))
            .is_empty()
        );
        assert_eq!(
            runtime_link_libs(&base_ctx(
                &ws,
                "x86_64-unknown-linux-gnu",
                &[],
                BridgeBuildKind::Executable,
                &deps
            )),
            vec!["stdc++"]
        );
    }

    #[test]
    fn compute_digests_tracks_all_compile_inputs() {
        let deps = std::collections::BTreeMap::new();
        let abi = BridgeAbiSurface::default();
        let ws = test_workspace(vec![("main.cpp", "int main() { return 0; }\n")]);
        let base = compute_digests(
            &base_ctx(
                &ws,
                "x86_64-unknown-linux-gnu",
                &[],
                BridgeBuildKind::Executable,
                &deps,
            ),
            "c++20",
            18,
            &abi,
        )
        .0;

        assert_ne!(
            base,
            compute_digests(
                &base_ctx(
                    &ws,
                    "x86_64-unknown-linux-gnu",
                    &[],
                    BridgeBuildKind::Executable,
                    &deps
                ),
                "c++20",
                19,
                &abi
            )
            .0
        );

        let mut ws_undef = ws.clone();
        ws_undef.undefs.push("FOO".to_owned());
        assert_ne!(
            base,
            compute_digests(
                &base_ctx(
                    &ws_undef,
                    "x86_64-unknown-linux-gnu",
                    &[],
                    BridgeBuildKind::Executable,
                    &deps
                ),
                "c++20",
                18,
                &abi
            )
            .0
        );

        let mut ws_fi = ws.clone();
        ws_fi.forced_includes.push("pre.hpp".to_owned());
        assert_ne!(
            base,
            compute_digests(
                &base_ctx(
                    &ws_fi,
                    "x86_64-unknown-linux-gnu",
                    &[],
                    BridgeBuildKind::Executable,
                    &deps
                ),
                "c++20",
                18,
                &abi
            )
            .0
        );

        let mut ws_inc = ws.clone();
        ws_inc.include_dirs.push("include".to_owned());
        assert_ne!(
            base,
            compute_digests(
                &base_ctx(
                    &ws_inc,
                    "x86_64-unknown-linux-gnu",
                    &[],
                    BridgeBuildKind::Executable,
                    &deps
                ),
                "c++20",
                18,
                &abi
            )
            .0
        );

        let mut ws_uchar = ws.clone();
        ws_uchar.unsigned_char = true;
        assert_ne!(
            base,
            compute_digests(
                &base_ctx(
                    &ws_uchar,
                    "x86_64-unknown-linux-gnu",
                    &[],
                    BridgeBuildKind::Executable,
                    &deps
                ),
                "c++20",
                18,
                &abi
            )
            .0
        );

        let mut ws_swchar = ws.clone();
        ws_swchar.short_wchar = true;
        assert_ne!(
            base,
            compute_digests(
                &base_ctx(
                    &ws_swchar,
                    "x86_64-unknown-linux-gnu",
                    &[],
                    BridgeBuildKind::Executable,
                    &deps
                ),
                "c++20",
                18,
                &abi
            )
            .0
        );

        let mut ctx_fs = base_ctx(
            &ws,
            "x86_64-unknown-linux-gnu",
            &[],
            BridgeBuildKind::Executable,
            &deps,
        );
        ctx_fs.freestanding = true;
        assert_ne!(base, compute_digests(&ctx_fs, "c++20", 18, &abi).0);

        let mut ctx_sr = base_ctx(
            &ws,
            "x86_64-unknown-linux-gnu",
            &[],
            BridgeBuildKind::Executable,
            &deps,
        );
        ctx_sr.sysroot = Some("/opt/sysroot");
        assert_ne!(base, compute_digests(&ctx_sr, "c++20", 18, &abi).0);

        let san = vec!["address".to_owned()];
        assert_ne!(
            base,
            compute_digests(
                &base_ctx(
                    &ws,
                    "x86_64-unknown-linux-gnu",
                    &san,
                    BridgeBuildKind::Executable,
                    &deps
                ),
                "c++20",
                18,
                &abi
            )
            .0
        );

        assert_ne!(
            base,
            compute_digests(
                &base_ctx(
                    &ws,
                    "x86_64-unknown-linux-gnu",
                    &[],
                    BridgeBuildKind::SharedLib,
                    &deps
                ),
                "c++20",
                18,
                &abi
            )
            .0
        );
    }

    #[test]
    fn cc10_unwind_guard_handles_nounwind_dedup_collision_alias_and_attrs() {
        use crate::compiler::inject_abi_cc10_unwind_guards;
        use utiny_frontend_spi::spi::BridgeAbiFunc;

        let exp = |sym: &str, is_hidden: bool| BridgeAbiFunc {
            symbol: sym.to_owned(),
            params: Vec::new(),
            ret: None,
            is_exported: true,
            is_hidden,
            is_weak: false,
            source: None,
        };
        let ir = r#"
%struct.Big = type { i64, i64, i64, i64 }
$foo = comdat any
$wexp_grp = comdat any
$lprot = comdat any
define dso_local i32 @__utiny_cc10_impl_foo() #0 {
  ret i32 0
}
define dso_local signext i8 @foo(ptr noundef byval(%struct.Big) align 8 %0, i16 noundef zeroext %1) #0 section ".text.foo" comdat {
  ret i8 1
}
define dso_local void @bar(ptr dead_on_unwind noalias writable sret(%struct.Big) align 8 %0) #0 {
  ret void
}
define weak_odr hidden dllexport i32 @wexp() #0 comdat($wexp_grp) {
  ret i32 2
}
define linkonce_odr dso_preemptable protected i32 @lprot() #0 comdat {
  ret i32 3
}
define i32 @plain_ext() #0 {
  ret i32 4
}
define dso_local i32 @ok_nounwind() #1 {
  ret i32 7
}
define dso_local i32 @inline_nw() nounwind {
  ret i32 8
}
define dso_local i32 @hidden_exp() #0 {
  ret i32 9
}
@aliased_foo = dso_local alias i8 (ptr, i16), ptr @foo
@bad_alias = weak_odr dso_local default unnamed_addr alias void (ptr), ptr @bar
@bad_alias2 = linkonce dso_preemptable protected local_unnamed_addr alias void (ptr), ptr @bar
@bad_alias3 = dllexport alias void (ptr), ptr @bar
attributes #0 = { mustprogress uwtable }
attributes #1 = { mustprogress nounwind uwtable }
"#;
        let exports = vec![
            exp("foo", false),
            exp("bar", false),
            exp("wexp", false),
            exp("lprot", false),
            exp("plain_ext", false),
            exp("ok_nounwind", false),
            exp("inline_nw", false),
            exp("hidden_exp", true),
            exp("aliased_foo", false),
            exp("bad_alias", false),
            exp("bad_alias2", false),
            exp("bad_alias3", false),
        ];
        let (out, count) = inject_abi_cc10_unwind_guards(ir, &exports);
        assert_eq!(count, 9, "expected 5 funcs + 4 aliases wrapped:\n{out}");
        assert!(out.contains("define internal signext i8 @__utiny_cc10_impl_foo_1(ptr noundef byval(%struct.Big) align 8 %0, i16 noundef zeroext %1) #0 {"));
        assert!(out.contains("define dso_local signext i8 @foo(ptr noundef byval(%struct.Big) align 8 %__utiny_p0, i16 noundef zeroext %__utiny_p1) comdat personality ptr @__gxx_personality_v0"));
        assert!(out.contains("ret i8 %__utiny_ret"));
        assert!(out.contains("define internal void @__utiny_cc10_impl_bar("));
        assert!(out.contains("define internal i32 @__utiny_cc10_impl_wexp() #0 {"));
        assert!(out.contains("define weak_odr hidden dllexport i32 @wexp() comdat($wexp_grp) personality ptr @__gxx_personality_v0"));
        assert!(out.contains("define internal i32 @__utiny_cc10_impl_lprot() #0 {"));
        assert!(out.contains("define linkonce_odr dso_preemptable protected i32 @lprot() comdat personality ptr @__gxx_personality_v0"));
        assert!(out.contains("define internal i32 @__utiny_cc10_impl_plain_ext() #0 {"));
        assert!(out.contains("define i32 @plain_ext() personality ptr @__gxx_personality_v0"));
        assert!(
            out.contains("@__utiny_cc10_impl_aliased_foo = internal alias i8 (ptr, i16), ptr @foo")
        );
        assert!(out.contains("define dso_local signext i8 @aliased_foo("));
        assert!(out.contains("@__utiny_cc10_impl_bad_alias = internal alias void (ptr), ptr @bar"));
        assert!(out.contains("define weak_odr dso_local default void @bad_alias("));
        assert!(
            out.contains("@__utiny_cc10_impl_bad_alias2 = internal alias void (ptr), ptr @bar")
        );
        assert!(out.contains("define linkonce dso_preemptable protected void @bad_alias2("));
        assert!(
            out.contains("@__utiny_cc10_impl_bad_alias3 = internal alias void (ptr), ptr @bar")
        );
        assert!(out.contains("define dllexport void @bad_alias3("));
        assert!(out.contains("define dso_local i32 @ok_nounwind() #1"));
        assert!(out.contains("define dso_local i32 @inline_nw() nounwind"));
        assert!(out.contains("define dso_local i32 @hidden_exp() #0"));
        assert_eq!(
            out.matches("declare i32 @__gxx_personality_v0(...)")
                .count(),
            1
        );
        assert_eq!(
            out.matches("declare ptr @__cxa_begin_catch(ptr)").count(),
            1
        );
        assert_eq!(out.matches("declare void @_ZSt9terminatev()").count(), 1);

        // Compile the rewritten IR with clang++-18 (strip dllexport only for ELF target check).
        let elf_ir = out.replace("dllexport ", "");
        let tmp_dir = utiny_bridge_kit::TempDirGuard::new("cc10-alias-check").expect("temp dir");
        let ll_path = tmp_dir.path().join("guarded.ll");
        let obj_path = tmp_dir.path().join("guarded.o");
        std::fs::write(&ll_path, elf_ir).expect("write guarded.ll");
        let status = std::process::Command::new("clang++-18")
            .args(["-x", "ir", "-c", "-O2", "-Wno-override-module"])
            .arg(&ll_path)
            .arg("-o")
            .arg(&obj_path)
            .output()
            .expect("run clang++-18 on guarded IR");
        assert!(
            status.status.success(),
            "clang++-18 failed to compile guarded IR:\nstderr={}\nIR:\n{out}",
            String::from_utf8_lossy(&status.stderr)
        );
    }

    // TEST-V2-W5-CPP-QUOTE-01
    #[test]
    fn test_v2_w5_cpp_quote_01_escaped_backslash_parity() {
        for line in [
            r#"define dso_local i32 section "foo\\" @exported_fn(i32 %x) {"#,
            r#"define dso_local i32 section "foo\\\"" @exported_fn(i32 %x) {"#,
            r#"define dso_local i32 section "foo\"bar\\" @exported_fn(i32 %x) {"#,
        ] {
            let parsed = parse_define_header(line)
                .unwrap_or_else(|| panic!("failed to parse define header: {line}"));
            assert_eq!(parsed.symbol, "exported_fn", "line={line}");
        }
        let params = split_top_level_params(r#"i32 "a\\", i64 "b\\\"c""#)
            .expect("split_top_level_params with escaped backslashes");
        assert_eq!(params.len(), 2, "params={params:?}");
    }

    #[test]
    fn test_v2_w7_cov_cpp_compiler_helpers_and_flags() {
        use crate::compiler::{
            append_include_flag, extract_comdat_suffix, find_matching_delim, parse_clang_major,
            parse_define_header, tokenize_ir_segment,
        };
        use std::process::Command;

        assert_eq!(parse_clang_major("gcc (Ubuntu 13.2.0)"), 0);
        assert_eq!(parse_clang_major("clang version abc"), 0);
        assert_eq!(find_matching_delim("abc", 0, b'(', b')'), None);
        assert_eq!(
            find_matching_delim("(\"a\\)\" (b))", 0, b'(', b')'),
            Some(10)
        );
        assert_eq!(find_matching_delim("(unclosed", 0, b'(', b')'), None);
        assert_eq!(
            tokenize_ir_segment(r#"define cc 11 align 8 "a b\"c" @f()"#),
            vec!["define", "cc", "11", "align", "8", r#""a b\"c""#, "@f()"]
        );
        assert_eq!(
            extract_comdat_suffix("comdat($foo) #1"),
            Some("comdat($foo)".to_owned())
        );
        assert_eq!(
            extract_comdat_suffix("comdat ($bar) #1"),
            Some("comdat($bar)".to_owned())
        );
        assert_eq!(
            extract_comdat_suffix("comdat #1"),
            Some("comdat".to_owned())
        );

        let hdr = parse_define_header(
            r#"define dso_local cc 11 align 8 noundef i32 @my_sym(i32 %x) comdat($my_sym) {"#,
        )
        .expect("parse define header with cc/align/comdat");
        assert_eq!(hdr.symbol, "my_sym");
        assert_eq!(hdr.calling_conv.as_deref(), Some("cc 11"));
        assert_eq!(hdr.comdat_suffix.as_deref(), Some("comdat($my_sym)"));
        assert!(parse_define_header("define void @bad( {").is_none());

        let tmp = utiny_bridge_kit::TempDirGuard::new("cpp-w7c-inc").unwrap();
        let mut cmd = Command::new("clang++-18");
        append_include_flag(&mut cmd, tmp.path(), "").unwrap();
        append_include_flag(&mut cmd, tmp.path(), ".").unwrap();
        append_include_flag(&mut cmd, tmp.path(), tmp.path().to_str().unwrap()).unwrap();
        assert!(append_include_flag(&mut cmd, tmp.path(), "/tmp/../etc").is_err());
        assert!(append_include_flag(&mut cmd, tmp.path(), "bad\0dir").is_err());

        // Exercise compile_cpp_bridge with debug/pic/freestanding/undefs/sanitizers and error path.
        let deps = std::collections::BTreeMap::new();
        let mut ws = test_workspace(vec![
            ("inc/val.hpp", "#define W7C_V 7\n"),
            (
                "main.cpp",
                "#ifndef W7C_UNDEF\nint f() { return W7C_V; }\n#else\nint f() { return 0; }\n#endif\n",
            ),
        ]);
        ws.include_dirs = vec!["inc".to_owned()];
        ws.forced_includes = vec!["inc/val.hpp".to_owned()];
        ws.defines.insert("W7C_UNDEF".to_owned(), "1".to_owned());
        ws.undefs = vec!["W7C_UNDEF".to_owned()];
        ws.unsigned_char = true;
        ws.short_wchar = true;
        let san = vec!["undefined".to_owned()];
        let mut ctx = base_ctx(
            &ws,
            "x86_64-unknown-linux-gnu",
            &san,
            BridgeBuildKind::LlvmIr,
            &deps,
        );
        ctx.debug = true;
        ctx.pic = true;
        ctx.opt_level = 2;
        ctx.freestanding = true;
        let out = compile_cpp_bridge(&ctx);
        assert!(
            !out.diagnostics.has_errors() && out.artifacts.len() == 1,
            "cpp LlvmIr failed: {:?}",
            out.diagnostics.items()
        );
    }
}

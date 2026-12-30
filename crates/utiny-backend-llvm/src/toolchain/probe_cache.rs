//! L1/L2 toolchain probe cache (`--version`, `-dumpmachine`) with strict JSON codec.

use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use utiny_base::diagnostic::DiagnosticResult;

use crate::spi::backend_config_error;

use super::ToolchainCmd;
use super::ToolchainPort;
use super::resolve::{TempFileGuard, temp_sibling_path};

const MAX_PROBE_CACHE_ENTRIES: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ProbeFileKey {
    invoked_path: String,
    canonical_path: String,
    file_size: u64,
    mtime_secs: i64,
    mtime_nanos: u32,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CachedProbeEntry {
    cc_version: String,
    default_triple: Option<String>,
}

static PROBE_CACHE_L1: OnceLock<Mutex<BTreeMap<ProbeFileKey, CachedProbeEntry>>> = OnceLock::new();

fn probe_cache_l1() -> &'static Mutex<BTreeMap<ProbeFileKey, CachedProbeEntry>> {
    PROBE_CACHE_L1.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn insert_probe_cache_entry(
    map: &mut BTreeMap<ProbeFileKey, CachedProbeEntry>,
    key: ProbeFileKey,
    entry: CachedProbeEntry,
) {
    if !map.contains_key(&key) {
        while map.len() >= MAX_PROBE_CACHE_ENTRIES {
            let _ = map.pop_first();
        }
    }
    map.insert(key, entry);
}

#[cfg(test)]
fn clear_probe_cache_l1() {
    if let Ok(mut guard) = probe_cache_l1().lock() {
        guard.clear();
    }
}

fn normalize_invoked_path(path: &Path) -> Option<PathBuf> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir().ok()?.join(path)
    };
    let mut out = PathBuf::new();
    for comp in abs.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                let can_pop = matches!(
                    out.components().next_back(),
                    Some(std::path::Component::Normal(_))
                );
                if can_pop {
                    out.pop();
                } else if !matches!(
                    out.components().next_back(),
                    Some(std::path::Component::RootDir)
                ) {
                    out.push(comp.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    Some(out)
}

fn probe_file_key(path: &Path) -> Option<ProbeFileKey> {
    let invoked = normalize_invoked_path(path)?;
    let canonical = std::fs::canonicalize(path).ok()?;
    let meta = std::fs::metadata(&canonical).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let mtime_nanos = u32::try_from(meta.mtime_nsec())
            .ok()
            .filter(|&n| n < 1_000_000_000)?;
        Some(ProbeFileKey {
            invoked_path: invoked.to_string_lossy().into_owned(),
            canonical_path: canonical.to_string_lossy().into_owned(),
            file_size: meta.size(),
            mtime_secs: meta.mtime(),
            mtime_nanos,
            dev: meta.dev(),
            ino: meta.ino(),
        })
    }
    #[cfg(not(unix))]
    {
        let (mtime_secs, mtime_nanos) =
            match meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH) {
                Ok(d) => (d.as_secs() as i64, d.subsec_nanos()),
                Err(e) => {
                    let d = e.duration();
                    (-(d.as_secs() as i64), d.subsec_nanos())
                }
            };
        Some(ProbeFileKey {
            invoked_path: invoked.to_string_lossy().into_owned(),
            canonical_path: canonical.to_string_lossy().into_owned(),
            file_size: meta.len(),
            mtime_secs,
            mtime_nanos,
        })
    }
}

#[cfg(unix)]
fn cache_owner_uid() -> Option<u32> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            return rest.split_whitespace().nth(1)?.parse::<u32>().ok();
        }
    }
    None
}

#[cfg(not(unix))]
fn cache_owner_uid() -> Option<u32> {
    Some(0)
}

#[cfg(unix)]
fn is_safe_private_meta(meta: &std::fs::Metadata, expected_uid: u32, expect_dir: bool) -> bool {
    use std::os::unix::fs::MetadataExt;
    if meta.file_type().is_symlink() {
        return false;
    }
    let kind_ok = if expect_dir {
        meta.is_dir()
    } else {
        meta.is_file()
    };
    kind_ok && meta.uid() == expected_uid && (meta.mode() & 0o077) == 0
}

#[cfg(not(unix))]
fn is_safe_private_meta(meta: &std::fs::Metadata, _expected_uid: u32, expect_dir: bool) -> bool {
    if meta.file_type().is_symlink() {
        return false;
    }
    if expect_dir {
        meta.is_dir()
    } else {
        meta.is_file()
    }
}

fn validate_cache_path(
    path: &Path,
    expected_uid: u32,
    expect_dir: bool,
    allow_missing: bool,
) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => is_safe_private_meta(&meta, expected_uid, expect_dir),
        Err(e) if allow_missing && e.kind() == std::io::ErrorKind::NotFound => true,
        Err(_) => false,
    }
}

fn probe_cache_dir_with(
    mut get_env: impl FnMut(&str) -> Option<std::ffi::OsString>,
    temp_dir: impl FnOnce() -> PathBuf,
) -> Option<PathBuf> {
    if let Some(dir) = get_env("UTINY_TOOLCHAIN_CACHE_DIR").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    if let Some(xdg) = get_env("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(xdg).join("utiny"));
    }
    if let Some(home) = get_env("HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(home).join(".cache").join("utiny"));
    }
    #[cfg(unix)]
    {
        let euid = cache_owner_uid()?;
        Some(temp_dir().join(format!("utiny-toolchain-probe-v1-{euid}")))
    }
    #[cfg(not(unix))]
    {
        Some(temp_dir().join("utiny-toolchain-probe-v1"))
    }
}

fn probe_cache_dir() -> Option<PathBuf> {
    probe_cache_dir_with(|k| env::var_os(k), env::temp_dir)
}

fn load_probe_cache_l2(
    cache_dir: &Path,
    cache_file: &Path,
) -> Option<BTreeMap<ProbeFileKey, CachedProbeEntry>> {
    let expected_uid = cache_owner_uid()?;
    match std::fs::symlink_metadata(cache_dir) {
        Ok(meta) => {
            if !is_safe_private_meta(&meta, expected_uid, true) {
                return None;
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(BTreeMap::new()),
        Err(_) => return None,
    }
    match std::fs::symlink_metadata(cache_file) {
        Ok(meta) => {
            if !is_safe_private_meta(&meta, expected_uid, false) {
                return None;
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(BTreeMap::new()),
        Err(_) => return None,
    }
    let Ok(text) = std::fs::read_to_string(cache_file) else {
        return Some(BTreeMap::new());
    };
    Some(parse_probe_cache_json(&text).unwrap_or_default())
}

fn save_probe_cache_l2(
    cache_dir: &Path,
    cache_file: &Path,
    entries: &BTreeMap<ProbeFileKey, CachedProbeEntry>,
) {
    let Some(expected_uid) = cache_owner_uid() else {
        return;
    };
    if !validate_cache_path(cache_dir, expected_uid, true, true) {
        return;
    }
    if matches!(
        std::fs::symlink_metadata(cache_dir),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound
    ) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            let res = std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(cache_dir);
            if let Err(e) = res {
                if e.kind() != std::io::ErrorKind::AlreadyExists {
                    return;
                }
            }
        }
        #[cfg(not(unix))]
        {
            if std::fs::create_dir_all(cache_dir).is_err() {
                return;
            }
        }
    }
    if !validate_cache_path(cache_dir, expected_uid, true, false) {
        return;
    }
    if !validate_cache_path(cache_file, expected_uid, false, true) {
        return;
    }
    let payload = encode_probe_cache_json(entries);
    let tmp_guard = TempFileGuard::new(temp_sibling_path(cache_file));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let Ok(mut f) = opts.open(&tmp_guard.path) else {
        return;
    };
    if f.write_all(payload.as_bytes()).is_err() {
        return;
    }
    drop(f);
    if std::fs::rename(&tmp_guard.path, cache_file).is_ok() {
        tmp_guard.disarm();
    }
}

pub(super) fn probe_toolchain_cached(
    port: &dyn ToolchainPort,
    cc: &Path,
    need_triple: bool,
    cache_enabled: bool,
) -> DiagnosticResult<(String, Option<String>)> {
    if !cache_enabled {
        let ver = probe_version(port, cc)?;
        let triple = if need_triple {
            Some(probe_machine(port, cc)?)
        } else {
            None
        };
        return Ok((ver, triple));
    }
    let Some(key) = probe_file_key(cc) else {
        let ver = probe_version(port, cc)?;
        let triple = if need_triple {
            Some(probe_machine(port, cc)?)
        } else {
            None
        };
        return Ok((ver, triple));
    };

    if let Ok(guard) = probe_cache_l1().lock() {
        if let Some(entry) = guard.get(&key) {
            if !need_triple || entry.default_triple.is_some() {
                return Ok((entry.cc_version.clone(), entry.default_triple.clone()));
            }
        }
    }

    let (l2_target, mut disk) = match probe_cache_dir() {
        Some(cache_dir) => {
            let cache_file = cache_dir.join("probes.json");
            match load_probe_cache_l2(&cache_dir, &cache_file) {
                Some(entries) => (Some((cache_dir, cache_file)), entries),
                None => (None, BTreeMap::new()),
            }
        }
        None => (None, BTreeMap::new()),
    };
    let mut dirty = false;
    let mut entry = if let Some(hit) = disk.get(&key).cloned() {
        hit
    } else {
        dirty = true;
        CachedProbeEntry {
            cc_version: probe_version(port, cc)?,
            default_triple: None,
        }
    };
    if need_triple && entry.default_triple.is_none() {
        entry.default_triple = Some(probe_machine(port, cc)?);
        dirty = true;
    }
    if let Ok(mut guard) = probe_cache_l1().lock() {
        insert_probe_cache_entry(&mut guard, key.clone(), entry.clone());
    }
    if dirty {
        if let Some((cache_dir, cache_file)) = l2_target {
            insert_probe_cache_entry(&mut disk, key, entry.clone());
            save_probe_cache_l2(&cache_dir, &cache_file, &disk);
        }
    }
    Ok((entry.cc_version, entry.default_triple))
}

fn push_json_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn encode_probe_cache_json(entries: &BTreeMap<ProbeFileKey, CachedProbeEntry>) -> String {
    let mut out = String::from("{\"version\":1,\"entries\":[");
    for (idx, (k, v)) in entries.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str("{\"invoked_path\":");
        push_json_str(&mut out, &k.invoked_path);
        out.push_str(",\"path\":");
        push_json_str(&mut out, &k.canonical_path);
        out.push_str(&format!(
            ",\"size\":{},\"mtime_secs\":{},\"mtime_nanos\":{}",
            k.file_size, k.mtime_secs, k.mtime_nanos
        ));
        #[cfg(unix)]
        out.push_str(&format!(",\"dev\":{},\"ino\":{}", k.dev, k.ino));
        out.push_str(",\"cc_version\":");
        push_json_str(&mut out, &v.cc_version);
        out.push_str(",\"default_triple\":");
        match &v.default_triple {
            Some(t) => push_json_str(&mut out, t),
            None => out.push_str("null"),
        }
        out.push('}');
    }
    out.push_str("]}\n");
    out
}

struct JsonCursor<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> JsonCursor<'a> {
    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn skip_ws(&mut self) {
        let bytes = self.src.as_bytes();
        while self.pos < bytes.len() && matches!(bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n') {
            self.pos += 1;
        }
    }

    fn peek_byte(&mut self) -> Option<u8> {
        self.skip_ws();
        self.src.as_bytes().get(self.pos).copied()
    }

    fn eat(&mut self, expected: u8) -> Option<()> {
        if self.peek_byte() == Some(expected) {
            self.pos += 1;
            Some(())
        } else {
            None
        }
    }

    fn parse_str(&mut self) -> Option<String> {
        self.eat(b'"')?;
        let mut s = String::new();
        let mut chunk_start = self.pos;
        let bytes = self.src.as_bytes();
        while self.pos < bytes.len() {
            match bytes[self.pos] {
                b'"' => {
                    s.push_str(&self.src[chunk_start..self.pos]);
                    self.pos += 1;
                    return Some(s);
                }
                b'\\' => {
                    s.push_str(&self.src[chunk_start..self.pos]);
                    self.pos += 1;
                    let esc = *bytes.get(self.pos)?;
                    self.pos += 1;
                    match esc {
                        b'"' => s.push('"'),
                        b'\\' => s.push('\\'),
                        b'/' => s.push('/'),
                        b'n' => s.push('\n'),
                        b'r' => s.push('\r'),
                        b't' => s.push('\t'),
                        b'b' => s.push('\x08'),
                        b'f' => s.push('\x0c'),
                        b'u' => {
                            let end = self.pos.checked_add(4)?;
                            let hex = self.src.get(self.pos..end)?;
                            if !hex.bytes().all(|h| h.is_ascii_hexdigit()) {
                                return None;
                            }
                            let code = u32::from_str_radix(hex, 16).ok()?;
                            self.pos = end;
                            s.push(char::from_u32(code)?);
                        }
                        _ => return None,
                    }
                    chunk_start = self.pos;
                }
                0x00..=0x1f => return None,
                _ => {
                    self.pos += 1;
                }
            }
        }
        None
    }

    fn parse_i64(&mut self) -> Option<i64> {
        self.skip_ws();
        let bytes = self.src.as_bytes();
        let start = self.pos;
        if bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        let digit_start = self.pos;
        while self.pos < bytes.len() && bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        if self.pos == digit_start {
            return None;
        }
        self.src[start..self.pos].parse().ok()
    }

    fn parse_u64(&mut self) -> Option<u64> {
        self.skip_ws();
        let bytes = self.src.as_bytes();
        let start = self.pos;
        while self.pos < bytes.len() && bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        if self.pos == start {
            return None;
        }
        self.src[start..self.pos].parse().ok()
    }

    fn parse_opt_str(&mut self) -> Option<Option<String>> {
        self.skip_ws();
        if self.rest().starts_with("null") {
            self.pos += 4;
            Some(None)
        } else {
            self.parse_str().map(Some)
        }
    }
}

fn parse_probe_cache_json(text: &str) -> Option<BTreeMap<ProbeFileKey, CachedProbeEntry>> {
    let mut cur = JsonCursor { src: text, pos: 0 };
    let mut out = BTreeMap::new();
    let mut version = None;
    let mut saw_entries = false;
    cur.eat(b'{')?;
    if cur.peek_byte() != Some(b'}') {
        loop {
            let key = cur.parse_str()?;
            cur.eat(b':')?;
            match key.as_str() {
                "version" => {
                    if version.is_some() {
                        return None;
                    }
                    version = Some(cur.parse_u64()?);
                }
                "entries" => {
                    if saw_entries {
                        return None;
                    }
                    saw_entries = true;
                    cur.eat(b'[')?;
                    if cur.peek_byte() != Some(b']') {
                        loop {
                            cur.eat(b'{')?;
                            let mut invoked_path = None;
                            let mut path = None;
                            let mut size = None;
                            let mut mtime_secs = None;
                            let mut mtime_nanos = None;
                            #[cfg(unix)]
                            let mut dev = None;
                            #[cfg(unix)]
                            let mut ino = None;
                            let mut cc_version = None;
                            let mut default_triple = None;
                            let mut saw_triple = false;
                            if cur.peek_byte() != Some(b'}') {
                                loop {
                                    let f = cur.parse_str()?;
                                    cur.eat(b':')?;
                                    match f.as_str() {
                                        "invoked_path" => {
                                            if invoked_path.is_some() {
                                                return None;
                                            }
                                            invoked_path = Some(cur.parse_str()?);
                                        }
                                        "path" => {
                                            if path.is_some() {
                                                return None;
                                            }
                                            path = Some(cur.parse_str()?);
                                        }
                                        "size" => {
                                            if size.is_some() {
                                                return None;
                                            }
                                            size = Some(cur.parse_u64()?);
                                        }
                                        "mtime_secs" => {
                                            if mtime_secs.is_some() {
                                                return None;
                                            }
                                            mtime_secs = Some(cur.parse_i64()?);
                                        }
                                        "mtime_nanos" => {
                                            if mtime_nanos.is_some() {
                                                return None;
                                            }
                                            let nanos = cur.parse_u64()?;
                                            if nanos >= 1_000_000_000 {
                                                return None;
                                            }
                                            mtime_nanos = Some(nanos as u32);
                                        }
                                        #[cfg(unix)]
                                        "dev" => {
                                            if dev.is_some() {
                                                return None;
                                            }
                                            dev = Some(cur.parse_u64()?);
                                        }
                                        #[cfg(unix)]
                                        "ino" => {
                                            if ino.is_some() {
                                                return None;
                                            }
                                            ino = Some(cur.parse_u64()?);
                                        }
                                        "cc_version" => {
                                            if cc_version.is_some() {
                                                return None;
                                            }
                                            cc_version = Some(cur.parse_str()?);
                                        }
                                        "default_triple" => {
                                            if saw_triple {
                                                return None;
                                            }
                                            default_triple = cur.parse_opt_str()?;
                                            saw_triple = true;
                                        }
                                        _ => return None,
                                    }
                                    if cur.peek_byte() == Some(b',') {
                                        cur.pos += 1;
                                    } else {
                                        break;
                                    }
                                }
                            }
                            cur.eat(b'}')?;
                            if !saw_triple {
                                return None;
                            }
                            let key = ProbeFileKey {
                                invoked_path: invoked_path?,
                                canonical_path: path?,
                                file_size: size?,
                                mtime_secs: mtime_secs?,
                                mtime_nanos: mtime_nanos?,
                                #[cfg(unix)]
                                dev: dev?,
                                #[cfg(unix)]
                                ino: ino?,
                            };
                            insert_probe_cache_entry(
                                &mut out,
                                key,
                                CachedProbeEntry {
                                    cc_version: cc_version?,
                                    default_triple,
                                },
                            );
                            if cur.peek_byte() == Some(b',') {
                                cur.pos += 1;
                            } else {
                                break;
                            }
                        }
                    }
                    cur.eat(b']')?;
                }
                _ => return None,
            }
            if cur.peek_byte() == Some(b',') {
                cur.pos += 1;
            } else {
                break;
            }
        }
    }
    cur.eat(b'}')?;
    cur.skip_ws();
    if cur.pos != cur.src.len() || version != Some(1) || !saw_entries {
        return None;
    }
    Some(out)
}

pub(super) fn probe_version(port: &dyn ToolchainPort, cc: &Path) -> DiagnosticResult<String> {
    let out = port.run(&ToolchainCmd {
        program: cc.to_path_buf(),
        args: vec![OsString::from("--version")],
        stdin: None,
        env: BTreeMap::new(),
    })?;
    if out.exit_code != 0 {
        return Err(backend_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!("{} --version exited with {}", cc.display(), out.exit_code),
            "specify a valid clang/cc driver",
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text.lines().next().unwrap_or("unknown").trim().to_owned())
}

fn probe_machine(port: &dyn ToolchainPort, cc: &Path) -> DiagnosticResult<String> {
    let out = port.run(&ToolchainCmd {
        program: cc.to_path_buf(),
        args: vec![OsString::from("-dumpmachine")],
        stdin: None,
        env: BTreeMap::new(),
    })?;
    if out.exit_code != 0 {
        return Err(backend_config_error(
            "E-NATIVE-TOOLCHAIN-NOT-FOUND",
            format!(
                "{} -dumpmachine exited with {}",
                cc.display(),
                out.exit_code
            ),
            "specify --target-triple explicitly",
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

#[cfg(test)]
pub(super) struct TestTempDir(PathBuf);

#[cfg(test)]
impl TestTempDir {
    pub(super) fn new(prefix: &str) -> Self {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("{prefix}-{}-{seq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create test temp dir");
        Self(path)
    }

    pub(super) fn join<P: AsRef<std::path::Path>>(&self, rel: P) -> PathBuf {
        self.0.join(rel)
    }
}

#[cfg(test)]
impl Drop for TestTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use utiny_base::diagnostic::DiagnosticResult;

    use super::{
        CachedProbeEntry, MAX_PROBE_CACHE_ENTRIES, TestTempDir, clear_probe_cache_l1,
        encode_probe_cache_json, insert_probe_cache_entry, parse_probe_cache_json,
        probe_cache_dir_with, probe_file_key,
    };
    use crate::toolchain::{HostToolchain, ToolchainCmd, ToolchainOutput, ToolchainPort};

    static TEST_ENV_LOCK: Mutex<()> = Mutex::new(());

    struct EnvGuard {
        saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    }

    impl EnvGuard {
        fn set(pairs: &[(&'static str, Option<&std::ffi::OsStr>)]) -> Self {
            let mut saved = Vec::with_capacity(pairs.len());
            for &(k, v) in pairs {
                saved.push((k, std::env::var_os(k)));
                // SAFETY: all probe-cache tests hold TEST_ENV_LOCK for their full duration.
                unsafe {
                    match v {
                        Some(val) => std::env::set_var(k, val),
                        None => std::env::remove_var(k),
                    }
                }
            }
            Self { saved }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (k, prev) in self.saved.drain(..).rev() {
                // SAFETY: all probe-cache tests hold TEST_ENV_LOCK for their full duration.
                unsafe {
                    match prev {
                        Some(val) => std::env::set_var(k, val),
                        None => std::env::remove_var(k),
                    }
                }
            }
        }
    }

    fn write_exec_script(path: &std::path::Path, body: &str) {
        std::fs::write(path, body).expect("write wrapper script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(path).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(path, perms).unwrap();
        }
    }

    #[test]
    fn test_v2_w5_perf_01_fake_port_always_runs_discover_probes() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct CountingPort(AtomicUsize);
        impl ToolchainPort for CountingPort {
            fn run(&self, cmd: &ToolchainCmd) -> DiagnosticResult<ToolchainOutput> {
                self.0.fetch_add(1, Ordering::SeqCst);
                let out = if cmd.args.iter().any(|a| a == "--version") {
                    b"fake clang version 18.0.0\n".as_slice()
                } else {
                    b"x86_64-unknown-linux-gnu\n".as_slice()
                };
                Ok(ToolchainOutput {
                    exit_code: 0,
                    stdout: out.to_vec(),
                    stderr: Vec::new(),
                })
            }
        }

        let _guard = TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TestTempDir::new("utiny-w5b-fake-port");
        let cc = dir.join("fake-cc");
        write_exec_script(&cc, "#!/bin/sh\nexit 0\n");
        let cache_dir = dir.join("cache");
        let _env = EnvGuard::set(&[
            ("UTINY_TOOLCHAIN_CACHE_DIR", Some(cache_dir.as_os_str())),
            ("UTINY_NO_TOOLCHAIN_CACHE", None),
        ]);

        let port = Arc::new(CountingPort(AtomicUsize::new(0)));
        assert!(!port.supports_probe_cache());
        let cfg = crate::toolchain::ToolchainConfig {
            cc_override: Some(cc.clone()),
            ..Default::default()
        };
        let _ = HostToolchain::discover(cfg.clone(), port.clone()).expect("first discover");
        let _ = HostToolchain::discover(cfg, port.clone()).expect("second discover");
        let calls = port.0.load(Ordering::SeqCst);
        assert_eq!(
            calls, 4,
            "fake port must invoke --version and -dumpmachine on every discover"
        );
        assert!(
            !cache_dir.join("probes.json").exists(),
            "fake port must not write L2 cache"
        );
    }

    #[test]
    fn test_v2_w5_perf_01_process_port_l1_l2_invalidation_corrupt_and_bypass() {
        let _guard = TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TestTempDir::new("utiny-w5b-proc-cache");
        let cc = dir.join("mock-clang");
        let counter = dir.join("count.log");
        let cache_dir = dir.join("cache");
        let make_script = |ver: &str| {
            format!(
                "#!/bin/sh\necho x >> '{}'\nif [ \"$1\" = \"--version\" ]; then\n  echo '{ver}'\nelse\n  echo 'x86_64-unknown-linux-gnu'\nfi\n",
                counter.display()
            )
        };
        write_exec_script(&cc, &make_script("mock clang version 18.1.0"));
        let _env = EnvGuard::set(&[
            ("UTINY_TOOLCHAIN_CACHE_DIR", Some(cache_dir.as_os_str())),
            ("UTINY_NO_TOOLCHAIN_CACHE", None),
        ]);

        let port = Arc::new(crate::toolchain::ProcessToolchainPort);
        assert!(
            crate::toolchain::ToolchainPort::supports_probe_cache(port.as_ref()),
            "ProcessToolchainPort must enable probe cache"
        );
        let cfg = crate::toolchain::ToolchainConfig {
            cc_override: Some(cc.clone()),
            ..Default::default()
        };
        let count_lines = || {
            std::fs::read_to_string(&counter)
                .map(|s| s.lines().count())
                .unwrap_or(0)
        };

        // 1. Cold discover populates L1 and L2 (2 subprocesses: --version, -dumpmachine).
        let tc1 = HostToolchain::discover(cfg.clone(), port.clone()).expect("cold discover");
        assert_eq!(tc1.cc_version(), "mock clang version 18.1.0");
        assert_eq!(count_lines(), 2);
        let probes_path = cache_dir.join("probes.json");
        assert!(
            probes_path.is_file(),
            "expected L2 probes.json to be written"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = std::fs::symlink_metadata(&cache_dir)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(dir_mode, 0o700, "L2 cache dir must be private 0o700");
            let file_mode = std::fs::symlink_metadata(&probes_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(file_mode, 0o600, "L2 probes.json must be private 0o600");
        }

        // 2. Warm L1 hit spawns zero subprocesses.
        let tc2 = HostToolchain::discover(cfg.clone(), port.clone()).expect("L1 hit");
        assert_eq!(tc2.cc_version(), "mock clang version 18.1.0");
        assert_eq!(count_lines(), 2, "L1 hit must not respawn wrapper");

        // 3. Clearing L1 hits L2 probes.json with zero subprocesses.
        clear_probe_cache_l1();
        let tc3 = HostToolchain::discover(cfg.clone(), port.clone()).expect("L2 hit");
        assert_eq!(tc3.cc_version(), "mock clang version 18.1.0");
        assert_eq!(count_lines(), 2, "L2 hit must not respawn wrapper");

        // 4. Changing wrapper size/content invalidates cache immediately.
        write_exec_script(&cc, &make_script("mock clang version 18.9.99-updated"));
        let tc4 = HostToolchain::discover(cfg.clone(), port.clone()).expect("invalidated discover");
        assert_eq!(tc4.cc_version(), "mock clang version 18.9.99-updated");
        assert_eq!(count_lines(), 4, "modified wrapper must re-probe");

        // 5. Corrupt probes.json recovers cleanly on cold L1 and rewrites valid JSON.
        clear_probe_cache_l1();
        std::fs::write(&probes_path, "{corrupt json!!!").unwrap();
        let tc5 = HostToolchain::discover(cfg.clone(), port.clone()).expect("corrupt recovery");
        assert_eq!(tc5.cc_version(), "mock clang version 18.9.99-updated");
        assert_eq!(count_lines(), 6, "corrupt L2 with cold L1 must re-probe");
        let repaired = std::fs::read_to_string(&probes_path).unwrap();
        assert!(
            parse_probe_cache_json(&repaired).is_some(),
            "corrupt probes.json must be rewritten with valid JSON"
        );

        // 6. UTINY_NO_TOOLCHAIN_CACHE=1 completely bypasses both L1 and L2.
        let bypass_dir = dir.join("bypass-cache");
        let _env_bypass = EnvGuard::set(&[
            ("UTINY_TOOLCHAIN_CACHE_DIR", Some(bypass_dir.as_os_str())),
            ("UTINY_NO_TOOLCHAIN_CACHE", Some(std::ffi::OsStr::new("1"))),
        ]);
        let tc6 = HostToolchain::discover(cfg, port).expect("bypass discover");
        assert_eq!(tc6.cc_version(), "mock clang version 18.9.99-updated");
        assert_eq!(
            count_lines(),
            8,
            "UTINY_NO_TOOLCHAIN_CACHE=1 must bypass cache"
        );
        assert!(
            !bypass_dir.join("probes.json").exists(),
            "UTINY_NO_TOOLCHAIN_CACHE=1 must not create probes.json"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_v2_w5_perf_01_unsafe_cache_dir_and_symlink_skipped() {
        use std::os::unix::fs::PermissionsExt;

        let _guard = TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TestTempDir::new("utiny-w5b-unsafe-cache");
        let cc = dir.join("real-clang");
        write_exec_script(
            &cc,
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then\n  echo 'real clang version 18.1.3'\nelse\n  echo 'x86_64-unknown-linux-gnu'\nfi\n",
        );
        let key = probe_file_key(&cc).expect("key");
        let mut spoof = std::collections::BTreeMap::new();
        spoof.insert(
            key,
            CachedProbeEntry {
                cc_version: "SPOOFED clang 99.0.0".to_owned(),
                default_triple: Some("aarch64-apple-darwin".to_owned()),
            },
        );
        let spoof_json = encode_probe_cache_json(&spoof);

        // 1. World/group-accessible cache dir (0o755) must be skipped for both L2 read and write.
        let public_dir = dir.join("public-cache");
        std::fs::create_dir_all(&public_dir).unwrap();
        std::fs::set_permissions(&public_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let public_probes = public_dir.join("probes.json");
        std::fs::write(&public_probes, &spoof_json).unwrap();
        std::fs::set_permissions(&public_probes, std::fs::Permissions::from_mode(0o600)).unwrap();

        let _env1 = EnvGuard::set(&[
            ("UTINY_TOOLCHAIN_CACHE_DIR", Some(public_dir.as_os_str())),
            ("UTINY_NO_TOOLCHAIN_CACHE", None),
        ]);
        clear_probe_cache_l1();
        let port = Arc::new(crate::toolchain::ProcessToolchainPort);
        let cfg = crate::toolchain::ToolchainConfig {
            cc_override: Some(cc.clone()),
            ..Default::default()
        };
        let tc1 = HostToolchain::discover(cfg.clone(), port.clone()).expect("discover real");
        assert_eq!(tc1.cc_version(), "real clang version 18.1.3");
        assert_eq!(tc1.target().triple, "x86_64-unknown-linux-gnu");
        assert_eq!(
            std::fs::read_to_string(&public_probes).unwrap(),
            spoof_json,
            "unsafe 0o755 cache dir must not be overwritten"
        );
        drop(_env1);

        // 2. Symlink probes.json inside private 0o700 dir must be skipped for read and write.
        let sym_cache_dir = dir.join("sym-cache");
        std::fs::create_dir_all(&sym_cache_dir).unwrap();
        std::fs::set_permissions(&sym_cache_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let spoof_target = dir.join("spoof-target.json");
        std::fs::write(&spoof_target, &spoof_json).unwrap();
        std::fs::set_permissions(&spoof_target, std::fs::Permissions::from_mode(0o600)).unwrap();
        let sym_probes = sym_cache_dir.join("probes.json");
        std::os::unix::fs::symlink(&spoof_target, &sym_probes).unwrap();

        let _env2 = EnvGuard::set(&[
            ("UTINY_TOOLCHAIN_CACHE_DIR", Some(sym_cache_dir.as_os_str())),
            ("UTINY_NO_TOOLCHAIN_CACHE", None),
        ]);
        clear_probe_cache_l1();
        let tc2 =
            HostToolchain::discover(cfg.clone(), port.clone()).expect("discover past symlink");
        assert_eq!(tc2.cc_version(), "real clang version 18.1.3");
        assert_eq!(tc2.target().triple, "x86_64-unknown-linux-gnu");
        assert!(
            std::fs::symlink_metadata(&sym_probes)
                .unwrap()
                .file_type()
                .is_symlink(),
            "symlink probes.json must not be replaced"
        );
        assert_eq!(
            std::fs::read_to_string(&spoof_target).unwrap(),
            spoof_json,
            "symlink target must not be overwritten"
        );
        drop(_env2);

        // 3. Symlink cache_dir pointing at a 0o700 dir must be skipped for read and write.
        let real_priv = dir.join("real-priv-cache");
        std::fs::create_dir_all(&real_priv).unwrap();
        std::fs::set_permissions(&real_priv, std::fs::Permissions::from_mode(0o700)).unwrap();
        let real_priv_probes = real_priv.join("probes.json");
        std::fs::write(&real_priv_probes, &spoof_json).unwrap();
        std::fs::set_permissions(&real_priv_probes, std::fs::Permissions::from_mode(0o600))
            .unwrap();
        let sym_dir = dir.join("sym-dir-cache");
        std::os::unix::fs::symlink(&real_priv, &sym_dir).unwrap();

        let _env3 = EnvGuard::set(&[
            ("UTINY_TOOLCHAIN_CACHE_DIR", Some(sym_dir.as_os_str())),
            ("UTINY_NO_TOOLCHAIN_CACHE", None),
        ]);
        clear_probe_cache_l1();
        let tc3 =
            HostToolchain::discover(cfg.clone(), port.clone()).expect("discover past sym dir");
        assert_eq!(tc3.cc_version(), "real clang version 18.1.3");
        assert_eq!(
            std::fs::read_to_string(&real_priv_probes).unwrap(),
            spoof_json,
            "symlink cache_dir target must not be overwritten"
        );
        drop(_env3);

        // 4. World-readable probes.json (0o644) inside private 0o700 dir must be skipped.
        let loose_dir = dir.join("loose-file-cache");
        std::fs::create_dir_all(&loose_dir).unwrap();
        std::fs::set_permissions(&loose_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let loose_probes = loose_dir.join("probes.json");
        std::fs::write(&loose_probes, &spoof_json).unwrap();
        std::fs::set_permissions(&loose_probes, std::fs::Permissions::from_mode(0o644)).unwrap();

        let _env4 = EnvGuard::set(&[
            ("UTINY_TOOLCHAIN_CACHE_DIR", Some(loose_dir.as_os_str())),
            ("UTINY_NO_TOOLCHAIN_CACHE", None),
        ]);
        clear_probe_cache_l1();
        let tc4 = HostToolchain::discover(cfg, port).expect("discover past 0o644 probes.json");
        assert_eq!(tc4.cc_version(), "real clang version 18.1.3");
        assert_eq!(
            std::fs::read_to_string(&loose_probes).unwrap(),
            spoof_json,
            "unsafe 0o644 probes.json must not be overwritten"
        );
    }

    #[test]
    fn test_v2_w5_perf_01_cache_dir_fallback_priority() {
        use std::ffi::{OsStr, OsString};
        use std::path::PathBuf;

        let dir = PathBuf::from("/virtual/utiny-w5b-cache-prio");
        let explicit = dir.join("explicit");
        let xdg = dir.join("xdg");
        let home = dir.join("home");
        let tmp = dir.join("tmp");

        fn lookup<'a>(pairs: &'a [(&'a str, &'a OsStr)]) -> impl Fn(&str) -> Option<OsString> + 'a {
            move |key: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| OsString::from(*v))
            }
        }

        assert_eq!(
            probe_cache_dir_with(
                lookup(&[
                    ("UTINY_TOOLCHAIN_CACHE_DIR", explicit.as_os_str()),
                    ("XDG_CACHE_HOME", xdg.as_os_str()),
                    ("HOME", home.as_os_str()),
                ]),
                || tmp.clone(),
            ),
            Some(explicit)
        );
        assert_eq!(
            probe_cache_dir_with(
                lookup(&[
                    ("XDG_CACHE_HOME", xdg.as_os_str()),
                    ("HOME", home.as_os_str()),
                ]),
                || tmp.clone(),
            ),
            Some(xdg.join("utiny"))
        );
        assert_eq!(
            probe_cache_dir_with(lookup(&[("HOME", home.as_os_str())]), || tmp.clone()),
            Some(home.join(".cache").join("utiny"))
        );
        let got = probe_cache_dir_with(lookup(&[]), || tmp.clone()).expect("fallback cache dir");
        #[cfg(unix)]
        {
            let name = got.file_name().unwrap().to_string_lossy();
            let suffix = name
                .strip_prefix("utiny-toolchain-probe-v1-")
                .expect("fallback dir must be UID-scoped");
            assert!(
                !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()),
                "expected numeric euid suffix, got {got:?}"
            );
            assert_eq!(got.parent(), Some(tmp.as_path()));
        }
        #[cfg(not(unix))]
        assert_eq!(got, tmp.join("utiny-toolchain-probe-v1"));
    }

    #[test]
    fn test_v2_w8_8a_01_probe_cache_dir_with_fallback_priority_no_env_race() {
        use std::ffi::{OsStr, OsString};
        use std::path::PathBuf;

        let dir = PathBuf::from("/virtual/utiny-w8a");
        let explicit = dir.join("explicit");
        let xdg = dir.join("xdg");
        let home = dir.join("home");
        let tmp = dir.join("tmp");

        fn lookup<'a>(pairs: &'a [(&'a str, &'a OsStr)]) -> impl Fn(&str) -> Option<OsString> + 'a {
            move |key: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| OsString::from(*v))
            }
        }

        assert_eq!(
            probe_cache_dir_with(
                lookup(&[
                    ("UTINY_TOOLCHAIN_CACHE_DIR", explicit.as_os_str()),
                    ("XDG_CACHE_HOME", xdg.as_os_str()),
                    ("HOME", home.as_os_str()),
                ]),
                || tmp.clone(),
            ),
            Some(explicit)
        );
        assert_eq!(
            probe_cache_dir_with(
                lookup(&[
                    ("UTINY_TOOLCHAIN_CACHE_DIR", OsStr::new("")),
                    ("XDG_CACHE_HOME", xdg.as_os_str()),
                    ("HOME", home.as_os_str()),
                ]),
                || tmp.clone(),
            ),
            Some(xdg.join("utiny"))
        );
        assert_eq!(
            probe_cache_dir_with(
                lookup(&[
                    ("XDG_CACHE_HOME", OsStr::new("")),
                    ("HOME", home.as_os_str()),
                ]),
                || tmp.clone(),
            ),
            Some(home.join(".cache").join("utiny"))
        );
        let got = probe_cache_dir_with(lookup(&[("HOME", OsStr::new(""))]), || tmp.clone())
            .expect("fallback cache dir");
        #[cfg(unix)]
        {
            let name = got.file_name().unwrap().to_string_lossy();
            let suffix = name
                .strip_prefix("utiny-toolchain-probe-v1-")
                .expect("fallback dir must be UID-scoped");
            assert!(
                !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()),
                "expected numeric euid suffix, got {got:?}"
            );
            assert_eq!(got.parent(), Some(tmp.as_path()));
        }
        #[cfg(not(unix))]
        assert_eq!(got, tmp.join("utiny-toolchain-probe-v1"));
    }

    #[cfg(unix)]
    #[test]
    fn test_v2_w5_perf_01_symlink_invoked_names_do_not_collide() {
        let _guard = TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TestTempDir::new("utiny-w5b-symlink-key");
        let wrapper = dir.join("multicall-cc");
        write_exec_script(
            &wrapper,
            "#!/bin/sh\ncase \"$0\" in\n  *symlink-a)\n    if [ \"$1\" = \"--version\" ]; then echo 'clang-a version 18.1.0'; else echo 'x86_64-unknown-linux-gnu'; fi ;;\n  *symlink-b)\n    if [ \"$1\" = \"--version\" ]; then echo 'clang-b version 19.2.0'; else echo 'aarch64-unknown-linux-gnu'; fi ;;\n  *) exit 2 ;;\nesac\n",
        );
        let sym_a = dir.join("symlink-a");
        let sym_b = dir.join("symlink-b");
        std::os::unix::fs::symlink(&wrapper, &sym_a).unwrap();
        std::os::unix::fs::symlink(&wrapper, &sym_b).unwrap();

        let cache_dir = dir.join("cache");
        let _env = EnvGuard::set(&[
            ("UTINY_TOOLCHAIN_CACHE_DIR", Some(cache_dir.as_os_str())),
            ("UTINY_NO_TOOLCHAIN_CACHE", None),
        ]);
        clear_probe_cache_l1();
        let port = Arc::new(crate::toolchain::ProcessToolchainPort);
        let cfg_a = crate::toolchain::ToolchainConfig {
            cc_override: Some(sym_a),
            ..Default::default()
        };
        let cfg_b = crate::toolchain::ToolchainConfig {
            cc_override: Some(sym_b),
            ..Default::default()
        };

        let tc_a1 = HostToolchain::discover(cfg_a.clone(), port.clone()).expect("discover A");
        let tc_b1 = HostToolchain::discover(cfg_b.clone(), port.clone()).expect("discover B (L1)");
        assert_eq!(tc_a1.cc_version(), "clang-a version 18.1.0");
        assert_eq!(tc_a1.target().triple, "x86_64-unknown-linux-gnu");
        assert_eq!(tc_b1.cc_version(), "clang-b version 19.2.0");
        assert_eq!(tc_b1.target().triple, "aarch64-unknown-linux-gnu");

        clear_probe_cache_l1();
        let tc_a2 = HostToolchain::discover(cfg_a, port.clone()).expect("discover A (L2)");
        let tc_b2 = HostToolchain::discover(cfg_b, port).expect("discover B (L2)");
        assert_eq!(tc_a2.cc_version(), "clang-a version 18.1.0");
        assert_eq!(tc_a2.target().triple, "x86_64-unknown-linux-gnu");
        assert_eq!(tc_b2.cc_version(), "clang-b version 19.2.0");
        assert_eq!(tc_b2.target().triple, "aarch64-unknown-linux-gnu");
    }

    #[test]
    fn test_v2_w5_perf_01_json_codec_roundtrip_and_strict_rejections() {
        let dir = TestTempDir::new("utiny-w5b-json");
        let cc = dir.join("cc");
        std::fs::write(&cc, "stub").unwrap();
        let key = probe_file_key(&cc).expect("key");
        let tricky_ver = "clang \"18\" \\ path\tline\n\r\x01\x1f — 日本語 🚀";
        let mut map = std::collections::BTreeMap::new();
        map.insert(
            key.clone(),
            CachedProbeEntry {
                cc_version: tricky_ver.to_owned(),
                default_triple: Some("x86_64-unknown-linux-gnu".to_owned()),
            },
        );
        let encoded = encode_probe_cache_json(&map);
        let decoded =
            parse_probe_cache_json(&encoded).expect("round-trip must parse tricky strings");
        assert_eq!(decoded, map);

        // Unescaped control char < 0x20 inside string must be rejected.
        let unescaped = encoded.replace("18", "18\x07");
        assert!(
            parse_probe_cache_json(&unescaped).is_none(),
            "unescaped control char < 0x20 must be rejected"
        );

        // Invalid unicode escape must be rejected.
        let bad_u = encoded.replace("18", "\\u+041");
        assert!(
            parse_probe_cache_json(&bad_u).is_none(),
            "non-hex \\u escape must be rejected"
        );

        // mtime_nanos >= 1_000_000_000 must be rejected.
        let bad_nanos = encoded.replace(
            &format!("\"mtime_nanos\":{}", key.mtime_nanos),
            "\"mtime_nanos\":1000000000",
        );
        assert!(
            parse_probe_cache_json(&bad_nanos).is_none(),
            "mtime_nanos >= 1_000_000_000 must be rejected"
        );

        // Duplicate top-level keys must be rejected.
        assert!(
            parse_probe_cache_json("{\"version\":2,\"version\":1,\"entries\":[]}").is_none(),
            "duplicate top-level keys must be rejected"
        );

        // Duplicate entry keys must be rejected.
        let dup_entry = encoded.replace("\"size\":", "\"cc_version\":\"dup\",\"size\":");
        assert!(
            parse_probe_cache_json(&dup_entry).is_none(),
            "duplicate entry keys must be rejected"
        );

        // Missing invoked_path (legacy schema) must be rejected.
        let missing_invoked =
            encoded.replace(&format!("\"invoked_path\":\"{}\",", key.invoked_path), "");
        assert!(
            parse_probe_cache_json(&missing_invoked).is_none(),
            "entry missing invoked_path must be rejected"
        );

        // Cache cap must bound map size to MAX_PROBE_CACHE_ENTRIES (128).
        let mut capped = std::collections::BTreeMap::new();
        for i in 0..(MAX_PROBE_CACHE_ENTRIES + 12) {
            let mut k = key.clone();
            k.invoked_path = format!("/fake/bin/clang-{i:04}");
            insert_probe_cache_entry(
                &mut capped,
                k,
                CachedProbeEntry {
                    cc_version: format!("v{i}"),
                    default_triple: None,
                },
            );
        }
        assert_eq!(capped.len(), MAX_PROBE_CACHE_ENTRIES);
        let roundtrip_capped = parse_probe_cache_json(&encode_probe_cache_json(&capped))
            .expect("capped map must round-trip");
        assert_eq!(roundtrip_capped.len(), MAX_PROBE_CACHE_ENTRIES);
    }
}

//! Atomic single-file disk envelope cache (`DiskEnvelope<T>`).
//!
//! Stores payload bytes, diagnostics (including warnings), and interface digest
//! together in ONE atomically renamed file so warnings can never be evicted
//! independently from cached artifacts.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::queries::TrackedOutput;

pub const DISK_ENVELOPE_SCHEMA_VERSION: u32 = 1;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Atomic single-file persistence wrapper around [`TrackedOutput<T>`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskEnvelope<T> {
    pub schema_version: u32,
    pub key: String,
    pub payload: TrackedOutput<T>,
}

/// Content-addressed disk cache backed by atomic temp-write + rename and mtime trimming.
#[derive(Debug, Clone)]
pub struct DiskCache {
    root: PathBuf,
    max_bytes: u64,
}

impl DiskCache {
    pub fn new(root: PathBuf, max_bytes: u64) -> Self {
        Self {
            root,
            max_bytes: max_bytes.max(1024),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn valid_segment(s: &str) -> bool {
        !s.is_empty()
            && !s.starts_with('.')
            && !s.contains('/')
            && !s.contains('\\')
            && !s.contains("..")
    }

    fn entry_path(&self, namespace: &str, key: &str) -> PathBuf {
        self.root.join(namespace).join(format!("{key}.utenv"))
    }

    pub fn load<T: DeserializeOwned>(
        &self,
        namespace: &str,
        key: &str,
    ) -> Option<TrackedOutput<T>> {
        if !Self::valid_segment(namespace) || !Self::valid_segment(key) {
            return None;
        }
        let path = self.entry_path(namespace, key);
        let bytes = fs::read(path).ok()?;
        let env: DiskEnvelope<T> = serde_json::from_slice(&bytes).ok()?;
        if env.schema_version != DISK_ENVELOPE_SCHEMA_VERSION || env.key != key {
            return None;
        }
        Some(env.payload)
    }

    pub fn store<T: Serialize>(
        &self,
        namespace: &str,
        key: &str,
        payload: &TrackedOutput<T>,
    ) -> std::io::Result<()> {
        if !Self::valid_segment(namespace) || !Self::valid_segment(key) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid cache namespace or key segment",
            ));
        }
        let dir = self.root.join(namespace);
        fs::create_dir_all(&dir)?;
        #[derive(Serialize)]
        struct DiskEnvelopeRef<'a, T> {
            schema_version: u32,
            key: &'a str,
            payload: &'a TrackedOutput<T>,
        }
        let env = DiskEnvelopeRef {
            schema_version: DISK_ENVELOPE_SCHEMA_VERSION,
            key,
            payload,
        };
        let bytes = serde_json::to_vec(&env)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let target = self.entry_path(namespace, key);
        let uniq = format!(
            "{}-{}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let tmp = dir.join(format!(".{key}.{uniq}.tmp"));
        if let Err(e) = fs::write(&tmp, &bytes) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        if let Err(e) = fs::rename(&tmp, &target) {
            let _ = fs::remove_file(&tmp);
            if !target.is_file() {
                return Err(e);
            }
        }
        self.trim_dir(&dir);
        Ok(())
    }

    fn trim_dir(&self, dir: &Path) {
        let Ok(read) = fs::read_dir(dir) else {
            return;
        };
        let mut files: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
        let mut total = 0_u64;
        for entry in read.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("utenv") {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                let len = meta.len();
                let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                total = total.saturating_add(len);
                files.push((mtime, len, path));
            }
        }
        if total <= self.max_bytes {
            return;
        }
        files.sort_by_key(|(mtime, _, _)| *mtime);
        for (_, len, path) in files {
            if total <= self.max_bytes {
                break;
            }
            if fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(len);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use utiny_base::diagnostic::Diagnostic;
    use utiny_base::source::SourceSpan;

    use crate::disk::{DISK_ENVELOPE_SCHEMA_VERSION, DiskCache, DiskEnvelope};
    use crate::queries::TrackedOutput;

    struct TempCacheDir(PathBuf);
    impl TempCacheDir {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(1);
            let dir = std::env::temp_dir().join(format!(
                "utiny-db-disk-{tag}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&dir);
            Self(dir)
        }
    }
    impl Drop for TempCacheDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn make_output(bytes: Vec<u8>, digest: u8, warn_msg: &str) -> TrackedOutput<Vec<u8>> {
        let diag = *Diagnostic::warning_with_span(
            "W-TEST",
            "check",
            warn_msg,
            SourceSpan {
                file: "unit.c".to_owned(),
                start: 0,
                end: 1,
            },
            "help",
        );
        TrackedOutput {
            value: Some(bytes),
            diagnostics: vec![diag],
            interface_digest: [digest; 32],
        }
    }

    #[test]
    fn test_v2_w5_p2_disk_cache_roundtrip_overwrite_and_segments() {
        let tmp = TempCacheDir::new("roundtrip");
        let cache = DiskCache::new(tmp.0.clone(), 4096);
        assert_eq!(cache.root(), tmp.0.as_path());

        // Missing directory + miss returns None.
        assert!(cache.load::<Vec<u8>>("ns", "missing").is_none());

        // Invalid namespace or key segments rejected cleanly.
        let sample = make_output(b"ok".to_vec(), 1, "warn1");
        for bad in ["", "..", ".hidden", "a/b", "a\\b"] {
            assert!(cache.load::<Vec<u8>>(bad, "key1").is_none());
            assert!(cache.load::<Vec<u8>>("ns", bad).is_none());
            assert!(cache.store(bad, "key1", &sample).is_err());
            assert!(cache.store("ns", bad, &sample).is_err());
        }

        // Auto-creates missing directory and roundtrips payload + warning + digest.
        cache.store("ns", "unit1", &sample).expect("store unit1");
        let loaded: TrackedOutput<Vec<u8>> = cache.load("ns", "unit1").expect("load unit1");
        assert_eq!(loaded, sample);
        assert_eq!(loaded.diagnostics.len(), 1);
        assert!(loaded.diagnostics[0].is_warning());

        // Overwrite replaces previous entry deterministically.
        let updated = make_output(b"updated".to_vec(), 2, "warn2");
        cache
            .store("ns", "unit1", &updated)
            .expect("overwrite unit1");
        assert_eq!(cache.load::<Vec<u8>>("ns", "unit1"), Some(updated));
    }

    #[test]
    fn test_v2_w5_p2_disk_cache_corrupt_recovery_and_eviction() {
        let tmp = TempCacheDir::new("corrupt-trim");
        let cache = DiskCache::new(tmp.0.clone(), 1024);
        let ns_dir = tmp.0.join("ns");
        fs::create_dir_all(&ns_dir).expect("mkdir ns");

        // Corrupt JSON returns None.
        fs::write(ns_dir.join("bad_json.utenv"), b"{not json").expect("write bad json");
        assert!(cache.load::<Vec<u8>>("ns", "bad_json").is_none());

        // Wrong schema version returns None.
        let wrong_ver = DiskEnvelope {
            schema_version: DISK_ENVELOPE_SCHEMA_VERSION + 99,
            key: "wrong_ver".to_owned(),
            payload: make_output(b"x".to_vec(), 3, "w"),
        };
        fs::write(
            ns_dir.join("wrong_ver.utenv"),
            serde_json::to_vec(&wrong_ver).expect("ser wrong_ver"),
        )
        .expect("write wrong_ver");
        assert!(cache.load::<Vec<u8>>("ns", "wrong_ver").is_none());

        // Mismatched key returns None.
        let wrong_key = DiskEnvelope {
            schema_version: DISK_ENVELOPE_SCHEMA_VERSION,
            key: "other".to_owned(),
            payload: make_output(b"x".to_vec(), 4, "w"),
        };
        fs::write(
            ns_dir.join("mismatch.utenv"),
            serde_json::to_vec(&wrong_key).expect("ser mismatch"),
        )
        .expect("write mismatch");
        assert!(cache.load::<Vec<u8>>("ns", "mismatch").is_none());

        // Non-.utenv sibling file must be ignored and preserved during trim.
        let sidecar = ns_dir.join("keep.txt");
        fs::write(&sidecar, b"preserve").expect("write sidecar");

        // Store entries exceeding max_bytes (1024) to exercise trim_dir eviction.
        for i in 0..4_u8 {
            let payload = make_output(vec![i; 450], i, "trim");
            cache
                .store("ns", &format!("evict_{i}"), &payload)
                .expect("store evict entry");
        }
        assert_eq!(fs::read(&sidecar).expect("read sidecar"), b"preserve");
        let remaining_bytes: u64 = fs::read_dir(&ns_dir)
            .expect("readdir")
            .flatten()
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("utenv"))
            .map(|e| e.metadata().expect("meta").len())
            .sum();
        assert!(
            remaining_bytes <= 1024,
            "expected trim_dir to cap .utenv bytes <= 1024, got {remaining_bytes}"
        );

        // Namespace pointing to a regular file fails cleanly on store.
        let file_ns = tmp.0.join("notadir");
        fs::write(&file_ns, b"blocker").expect("write file_ns");
        assert!(
            cache
                .store("notadir", "k1", &make_output(b"v".to_vec(), 9, "w"))
                .is_err()
        );
    }
}

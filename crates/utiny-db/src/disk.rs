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

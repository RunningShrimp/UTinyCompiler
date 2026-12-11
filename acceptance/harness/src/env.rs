//! Run context: where things live, which compiler to drive, what the
//! reference toolchain established as ground truth.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::json::{self, Json};

/// Ground truth produced by `acceptance/scripts/build-reference.sh`.
#[derive(Debug, Clone)]
pub struct Baseline {
    pub expected_exit: i64,
    pub stage_values: BTreeMap<String, i64>,
    pub exported_symbols: Vec<String>,
    pub private_symbol_leaked: i64,
    pub toolchain: BTreeMap<String, String>,
}

impl Baseline {
    /// Loads `reference/baseline.json`. A missing or malformed file is an
    /// error rather than a default, so a run can never silently compare
    /// against an invented expectation.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        let value = json::parse(&text).map_err(|error| format!("{}: {error}", path.display()))?;

        let expected_exit = value
            .get("expected_exit")
            .and_then(Json::as_f64)
            .ok_or("baseline.json: missing expected_exit")? as i64;

        let mut stage_values = BTreeMap::new();
        if let Some(Json::Object(map)) = value.get("stage_values") {
            for (key, item) in map {
                if let Some(number) = item.as_f64() {
                    stage_values.insert(key.clone(), number as i64);
                }
            }
        }

        let exported_symbols = value
            .get("exported_symbols")
            .and_then(Json::as_str)
            .unwrap_or("")
            .split_whitespace()
            .map(str::to_owned)
            .collect();

        let private_symbol_leaked = value
            .get("private_symbol_leaked")
            .and_then(Json::as_f64)
            .unwrap_or(0.0) as i64;

        let mut toolchain = BTreeMap::new();
        if let Some(Json::Object(map)) = value.get("toolchain") {
            for (key, item) in map {
                if let Some(text) = item.as_str() {
                    toolchain.insert(key.clone(), text.to_owned());
                }
            }
        }

        Ok(Self {
            expected_exit,
            stage_values,
            exported_symbols,
            private_symbol_leaked,
            toolchain,
        })
    }
}

/// Everything a case needs to reach the compiler and the fixtures.
#[derive(Debug, Clone)]
pub struct Context {
    pub repo_root: PathBuf,
    pub utiny: PathBuf,
    pub app_dir: PathBuf,
    pub reference_dir: PathBuf,
    pub work_dir: PathBuf,
    pub target_triple: String,
    pub baseline: Baseline,
    pub timeout: Duration,
    pub native_timeout: Duration,
}

impl Context {
    /// Resolves the repository root from the harness manifest directory.
    pub fn discover(utiny_override: Option<&Path>) -> Result<Self, String> {
        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_root = manifest
            .parent()
            .and_then(Path::parent)
            .ok_or("cannot derive repository root from manifest dir")?
            .to_path_buf();

        let utiny = match utiny_override {
            Some(path) => path.to_path_buf(),
            None => {
                let release = repo_root.join("target/release/utiny");
                let debug = repo_root.join("target/debug/utiny");
                if release.is_file() {
                    release
                } else if debug.is_file() {
                    debug
                } else {
                    return Err(format!(
                        "no utiny binary at {} or {}; run `cargo build --workspace` first",
                        release.display(),
                        debug.display()
                    ));
                }
            }
        };

        let app_dir = repo_root.join("acceptance/app");
        let reference_dir = repo_root.join("acceptance/reference");
        let baseline = Baseline::load(&reference_dir.join("baseline.json"))?;

        let work_dir = std::env::temp_dir().join(format!(
            "utiny-acceptance-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&work_dir)
            .map_err(|error| format!("cannot create {}: {error}", work_dir.display()))?;

        Ok(Self {
            repo_root,
            utiny,
            app_dir,
            reference_dir,
            work_dir,
            target_triple: default_triple(),
            baseline,
            timeout: Duration::from_secs(120),
            native_timeout: Duration::from_secs(300),
        })
    }

    /// A fresh scratch directory inside the run work dir.
    pub fn scratch(&self, name: &str) -> PathBuf {
        let path = self.work_dir.join(name);
        let _ = std::fs::create_dir_all(&path);
        path
    }
}

/// Host triple used for native builds.
fn default_triple() -> String {
    if cfg!(target_os = "macos") && cfg!(target_arch = "aarch64") {
        "aarch64-apple-darwin".to_owned()
    } else if cfg!(target_os = "linux") && cfg!(target_arch = "aarch64") {
        "aarch64-unknown-linux-gnu".to_owned()
    } else if cfg!(target_os = "linux") && cfg!(target_arch = "x86_64") {
        "x86_64-unknown-linux-gnu".to_owned()
    } else {
        "aarch64-apple-darwin".to_owned()
    }
}

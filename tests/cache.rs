use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

use serde_json::Value;
use utiny_compiler::{CacheMode, CheckOutcome, Manifest, ProjectInput, Session};

const SOURCE: &str = "package main\nfunc main() {}";

// SPEC-INC-001 / AC-INC-04: concurrent cold sessions publish a complete entry.
#[test]
fn test_inc_04_concurrent_cold_sessions_publish_one_complete_entry() {
    const WORKERS: usize = 8;
    let fixture = Fixture::new(SOURCE);
    let input = fixture.input();
    let cache = fixture.cache();
    let full = full_check(&input);
    let ready = Barrier::new(WORKERS);

    thread::scope(|scope| {
        let workers: Vec<_> = (0..WORKERS)
            .map(|_| {
                scope.spawn(|| {
                    ready.wait();
                    cached_check(&input, &cache)
                })
            })
            .collect();
        let mut cold_misses = 0;
        for worker in workers {
            let outcome = worker.join().unwrap();
            assert_check_matches_full(&outcome, &full);
            assert_eq!(outcome.reuse.hits + outcome.reuse.misses, 1);
            cold_misses += outcome.reuse.misses;
        }
        assert!(cold_misses > 0);
    });

    let entry = sole_cache_entry(&cache);
    assert_eq!(
        fs::read_dir(&cache)
            .unwrap()
            .filter(|e| e
                .as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|x| x == "json"))
            .count(),
        1
    );
    let payload: Value = serde_json::from_slice(&fs::read(&entry).unwrap()).unwrap();
    assert_eq!(payload["key"], entry.file_stem().unwrap().to_str().unwrap());
    let warm = cached_check(&input, &cache);
    assert_check_matches_full(&warm, &full);
    assert_reuse(&warm, 1, 0, "disk_hit");
}

// SPEC-INC-001 / AC-INC-04: incomplete files and entries for other keys cannot be used.
#[test]
fn test_inc_04_ignores_staged_cache_and_replaces_mismatched_entry() {
    let fixture = Fixture::new(SOURCE);
    let input = fixture.input();
    let cache = fixture.cache();
    let full = full_check(&input);
    fs::create_dir(&cache).unwrap();
    let staged = cache.join(".utiny-staged.tmp");
    fs::write(&staged, b"{").unwrap();

    let initial = cached_check(&input, &cache);
    assert_check_matches_full(&initial, &full);
    assert_reuse(&initial, 0, 1, "new_key");
    assert_eq!(fs::read(&staged).unwrap(), b"{");
    let correct_entry = sole_cache_entry(&cache);

    let other = Fixture::new("package main\nfunc helper() {}\nfunc main() { helper() }");
    let other_cache = other.cache();
    assert!(cached_check(&other.input(), &other_cache).ok);
    fs::copy(sole_cache_entry(&other_cache), &correct_entry).unwrap();
    let recovered = cached_check(&input, &cache);
    assert_check_matches_full(&recovered, &full);
    assert_reuse(&recovered, 0, 1, "invalid_entry");

    let warm = cached_check(&input, &cache);
    assert_check_matches_full(&warm, &full);
    assert_reuse(&warm, 1, 0, "disk_hit");
}

// SPEC-INC-001 / AC-INC-04: an unreadable cache path does not prevent compilation.
#[test]
fn test_inc_04_blocked_cache_path_falls_back_without_changing_results() {
    let fixture = Fixture::new(SOURCE);
    let input = fixture.input();
    let cache = fixture.cache();
    let full = full_check(&input);
    let blocker = b"existing regular file";
    fs::write(&cache, blocker).unwrap();

    let session = Session::with_cache_dir(cache.clone());
    let fallback = session.check(&input);
    assert_check_matches_full(&fallback, &full);
    assert_reuse(&fallback, 0, 1, "unreadable_entry");
    assert_eq!(fs::read(&cache).unwrap(), blocker);

    let warm = session.check(&input);
    assert_check_matches_full(&warm, &full);
    assert_reuse(&warm, 1, 0, "session_hit");
}

fn cached_check(input: &ProjectInput, cache: &Path) -> CheckOutcome {
    Session::with_cache_dir(cache.to_path_buf()).check(input)
}

fn full_check(input: &ProjectInput) -> CheckOutcome {
    Session::new().check_with_mode(input, CacheMode::Full)
}

fn assert_check_matches_full(actual: &CheckOutcome, full: &CheckOutcome) {
    assert!(full.ok, "{:?}", full.diagnostics);
    assert_eq!(actual.ok, full.ok, "{:?}", actual.diagnostics);
    assert_eq!(actual.snapshot_id, full.snapshot_id);
    assert!(actual.diagnostics.is_empty());
}

fn assert_reuse(outcome: &CheckOutcome, hits: usize, misses: usize, reason: &str) {
    // c11/0.2 calls `LexCache::load` twice on a cache hit (compile_with_cache_bag_fn.rs:33-34
    // checks presence, then parse_c11_int_literal_fn.rs:253 reloads the entry).
    assert_eq!(outcome.reuse.hits, hits);
    assert_eq!(outcome.reuse.misses, misses);
    assert_eq!(outcome.reuse.files.len(), hits + misses);
    assert_eq!(outcome.reuse.files[0].file, "main.go");
    assert_eq!(outcome.reuse.files[0].stage, "lex");
    assert_eq!(outcome.reuse.files[0].reason, reason);
}

fn sole_cache_entry(cache: &Path) -> PathBuf {
    let mut entries = fs::read_dir(cache)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        });
    let entry = entries.next().expect("cache entry");
    assert!(entries.next().is_none(), "cache has multiple entries");
    entry
}

struct Fixture(PathBuf);

impl Fixture {
    fn new(source: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "utiny-cache-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("main.go"), source).unwrap();
        Self(root)
    }

    fn input(&self) -> ProjectInput {
        ProjectInput::from_manifest(
            self.0.clone(),
            Manifest {
                language_profile: "go1/0.2".to_owned(),
                target: "native".to_owned(),
                files: vec!["main.go".to_owned()],
            },
        )
    }

    fn cache(&self) -> PathBuf {
        self.0.join("cache")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

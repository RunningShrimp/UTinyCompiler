use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

use serde_json::Value;
use utiny_compiler::driver::CacheMode;
use utiny_compiler::{Manifest, ProjectInput, Request, Response, Session, Status};

const SOURCE: &str = "int main(void) { return 7; }";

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
            let response = worker.join().unwrap();
            assert_check_matches_full(&response, &full);
            let reuse = &response.result["reuse"];
            let hits = reuse["hits"].as_u64().unwrap();
            let misses = reuse["misses"].as_u64().unwrap();
            assert_eq!(hits + misses, 1);
            cold_misses += misses;
        }
        assert!(cold_misses > 0);
    });

    let entry = sole_cache_entry(&cache);
    assert_eq!(fs::read_dir(&cache).unwrap().count(), 1);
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

    let other = Fixture::new("int main(void) { return 42; }");
    let other_cache = other.cache();
    assert_eq!(
        cached_check(&other.input(), &other_cache).status,
        Status::Ok
    );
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
    let fallback = session.execute(Request::Check(input.clone()));
    assert_check_matches_full(&fallback, &full);
    assert_reuse(&fallback, 0, 1, "unreadable_entry");
    assert_eq!(fs::read(&cache).unwrap(), blocker);

    let warm = session.execute(Request::Check(input));
    assert_check_matches_full(&warm, &full);
    assert_reuse(&warm, 1, 0, "session_hit");
}

fn cached_check(input: &ProjectInput, cache: &Path) -> Response {
    Session::with_cache_dir(cache.to_path_buf()).execute(Request::Check(input.clone()))
}

fn full_check(input: &ProjectInput) -> Response {
    Session::new().execute(Request::CheckWithMode(input.clone(), CacheMode::Full))
}

fn assert_check_matches_full(actual: &Response, full: &Response) {
    assert_eq!(full.status, Status::Ok, "{:?}", full.diagnostics);
    assert_eq!(actual.status, full.status, "{:?}", actual.diagnostics);
    assert_eq!(actual.snapshot_id, full.snapshot_id);
    assert_eq!(actual.coverage, full.coverage);
    assert!(actual.diagnostics.is_empty());
    let without_reuse = |response: &Response| {
        let mut result = response.result.as_object().unwrap().clone();
        result.remove("reuse");
        result
    };
    assert_eq!(without_reuse(actual), without_reuse(full));
}

fn assert_reuse(response: &Response, hits: usize, misses: usize, reason: &str) {
    let reuse = &response.result["reuse"];
    assert_eq!(reuse["hits"], hits);
    assert_eq!(reuse["misses"], misses);
    assert_eq!(reuse["files"][0]["file"], "main.c0");
    assert_eq!(reuse["files"][0]["stage"], "lex");
    assert_eq!(reuse["files"][0]["reason"], reason);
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
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "utiny-cache-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&root).unwrap();
        let fixture = Self(root);
        fs::write(fixture.0.join("main.c0"), source).unwrap();
        fixture
    }

    fn input(&self) -> ProjectInput {
        ProjectInput::from_manifest(
            self.0.clone(),
            Manifest {
                language_profile: "c0-safe/0.1".to_owned(),
                target: "utiny-vm32-v1".to_owned(),
                files: vec!["main.c0".to_owned()],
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

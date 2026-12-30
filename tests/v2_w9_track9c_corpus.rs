//! Wave 9 Track 9C (`TEST-V2-W9-9C-SQLITE-01`, `TEST-V2-W9-9C-CPP-01`, `AC-W9-04`, `AC-W9-05`):
//! - External `sqlite3` amalgamation (`version-3.49.2`, ~261k LOC) differential
//!   verification on x86_64 (`clang-18`) and ARM64 (`aarch64-linux-gnu-gcc` +
//!   `qemu-aarch64-static`).
//! - Zero-download ARM64 cross-build verification for on-disk `cpp/fmt` and
//!   `nlohmann/json` against `aarch64-linux-gnu-g++` + `qemu-aarch64-static`.
//!
//! Never modifies `UTINY_CORPUS_DIR`; all sources are staged into isolated temp dirs.

#[path = "common/native_oracle.rs"]
mod native_oracle;
use native_oracle::utiny_bin;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const AARCH64_TRIPLE: &str = "aarch64-unknown-linux-gnu";
const AARCH64_GCC: &str = "aarch64-linux-gnu-gcc";
const AARCH64_GXX: &str = "aarch64-linux-gnu-g++";
const AARCH64_SYSROOT: &str = "/usr/aarch64-linux-gnu";

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "utiny-w9c-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let p = self.path(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&p, contents).expect("write file");
        p
    }

    fn copy_from(&self, src: &Path, rel: &str) -> PathBuf {
        let dst = self.path(rel);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::copy(src, &dst)
            .unwrap_or_else(|e| panic!("copy {} -> {}: {e}", src.display(), dst.display()));
        dst
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn corpus_dir() -> PathBuf {
    std::env::var_os("UTINY_CORPUS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/utiny-corpus"))
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap_or_else(|e| panic!("mkdir {}: {e}", dst.display()));
    for entry in fs::read_dir(src).unwrap_or_else(|e| panic!("readdir {}: {e}", src.display())) {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir_recursive(&path, &target);
        } else if path.is_file() {
            fs::copy(&path, &target)
                .unwrap_or_else(|e| panic!("copy {} -> {}: {e}", path.display(), target.display()));
        }
    }
}

fn run_cmd(mut cmd: Command, desc: &str) -> Output {
    cmd.output()
        .unwrap_or_else(|e| panic!("failed to spawn {desc}: {e}"))
}

fn check_elf64_aarch64(path: &Path) {
    let bytes = fs::read(path).expect("read ELF artifact");
    assert!(bytes.len() > 20, "binary {} too short", path.display());
    assert_eq!(&bytes[0..4], b"\x7fELF", "not ELF: {}", path.display());
    assert_eq!(bytes[4], 2, "not ELF64: {}", path.display());
    let e_machine = u16::from_le_bytes([bytes[18], bytes[19]]);
    assert_eq!(e_machine, 183, "not EM_AARCH64 (183): {}", path.display());
}

fn run_qemu(exe: &Path) -> Output {
    let mut cmd = Command::new("qemu-aarch64-static");
    cmd.args(["-L", AARCH64_SYSROOT]).arg(exe);
    run_cmd(cmd, "qemu-aarch64-static")
}

fn assert_stdout_byte_identical(label: &str, got: &Output, expected: &Output) {
    assert_eq!(
        expected.status.code(),
        Some(0),
        "{label} reference exited {:?}\nstdout:\n{}\nstderr:\n{}",
        expected.status,
        String::from_utf8_lossy(&expected.stdout),
        String::from_utf8_lossy(&expected.stderr)
    );
    assert_eq!(
        got.status.code(),
        Some(0),
        "{label} utiny exited {:?}\nstdout:\n{}\nstderr:\n{}",
        got.status,
        String::from_utf8_lossy(&got.stdout),
        String::from_utf8_lossy(&got.stderr)
    );
    assert!(
        !got.stdout.is_empty(),
        "{label} produced unexpected empty stdout"
    );
    assert_eq!(
        got.stdout,
        expected.stdout,
        "{label} BYTE_IDENTICAL mismatch!\nref:\n{}\nutiny:\n{}",
        String::from_utf8_lossy(&expected.stdout),
        String::from_utf8_lossy(&got.stdout)
    );
}

const SQLITE_DRIVER_C: &str = r#"#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "sqlite3.h"

static void die_sql(sqlite3 *db, int rc, const char *ctx) {
    fprintf(stderr, "SQLITE ERROR in %s: rc=%d msg=%s\n",
            ctx, rc, db ? sqlite3_errmsg(db) : "no-db");
    if (db) {
        sqlite3_close(db);
    }
    exit(1);
}

static void exec_ok(sqlite3 *db, const char *sql, const char *ctx) {
    char *errmsg = NULL;
    int rc = sqlite3_exec(db, sql, NULL, NULL, &errmsg);
    if (rc != SQLITE_OK) {
        fprintf(stderr, "SQLITE EXEC ERROR in %s: rc=%d msg=%s\n",
                ctx, rc, errmsg ? errmsg : sqlite3_errmsg(db));
        sqlite3_free(errmsg);
        sqlite3_close(db);
        exit(1);
    }
}

static void print_hex(const unsigned char *buf, int n) {
    for (int i = 0; i < n; i++) {
        printf("%02x", buf[i]);
    }
}

int main(void) {
    printf("version=%s\n", sqlite3_libversion());

    sqlite3 *db = NULL;
    int rc = sqlite3_open(":memory:", &db);
    if (rc != SQLITE_OK) {
        die_sql(db, rc, "sqlite3_open");
    }

    exec_ok(db,
        "CREATE TABLE depts ("
        "  id INTEGER PRIMARY KEY,"
        "  name TEXT NOT NULL UNIQUE"
        ");"
        "CREATE TABLE items ("
        "  id INTEGER PRIMARY KEY,"
        "  dept_id INTEGER NOT NULL,"
        "  label TEXT NOT NULL UNIQUE,"
        "  qty INTEGER NOT NULL CHECK(qty >= 0),"
        "  price REAL NOT NULL CHECK(price >= 0.0),"
        "  tag BLOB NOT NULL"
        ");",
        "create_tables");

    sqlite3_stmt *st = NULL;
    rc = sqlite3_prepare_v2(db, "INSERT INTO depts (id, name) VALUES (?1, ?2);", -1, &st, NULL);
    if (rc != SQLITE_OK) die_sql(db, rc, "prep_dept");
    const char *dept_names[3] = {"core", "ir", "backend"};
    for (int i = 0; i < 3; i++) {
        sqlite3_reset(st);
        sqlite3_bind_int64(st, 1, i + 1);
        sqlite3_bind_text(st, 2, dept_names[i], -1, SQLITE_STATIC);
        rc = sqlite3_step(st);
        if (rc != SQLITE_DONE) die_sql(db, rc, "step_dept");
    }
    sqlite3_finalize(st);

    struct Row {
        int64_t id;
        int64_t dept_id;
        const char *label;
        int64_t qty;
        double price;
        unsigned char tag[3];
    } rows[6] = {
        {1, 1, "lexer",   4, 12.50, {0x01, 0x0a, 0xff}},
        {2, 1, "parser",  2, 30.25, {0x02, 0x0b, 0xfe}},
        {3, 2, "ssa",     5, 19.75, {0x03, 0x0c, 0xfd}},
        {4, 2, "inline",  3, 45.00, {0x04, 0x0d, 0xfc}},
        {5, 3, "llvm",    6, 22.125,{0x05, 0x0e, 0xfb}},
        {6, 3, "linker",  1, 80.50, {0x06, 0x0f, 0xfa}},
    };

    exec_ok(db, "BEGIN TRANSACTION;", "begin_tx");
    rc = sqlite3_prepare_v2(
        db,
        "INSERT INTO items (id, dept_id, label, qty, price, tag) VALUES (?1, ?2, ?3, ?4, ?5, ?6);",
        -1,
        &st,
        NULL);
    if (rc != SQLITE_OK) die_sql(db, rc, "prep_item");

    for (int i = 0; i < 6; i++) {
        sqlite3_reset(st);
        sqlite3_bind_int64(st, 1, rows[i].id);
        sqlite3_bind_int64(st, 2, rows[i].dept_id);
        sqlite3_bind_text(st, 3, rows[i].label, -1, SQLITE_STATIC);
        sqlite3_bind_int64(st, 4, rows[i].qty);
        sqlite3_bind_double(st, 5, rows[i].price);
        sqlite3_bind_blob(st, 6, rows[i].tag, 3, SQLITE_STATIC);
        rc = sqlite3_step(st);
        if (rc != SQLITE_DONE) die_sql(db, rc, "step_item");
    }

    exec_ok(db, "SAVEPOINT sp1;", "savepoint");
    sqlite3_reset(st);
    sqlite3_bind_int64(st, 1, 99);
    sqlite3_bind_int64(st, 2, 1);
    sqlite3_bind_text(st, 3, "discarded", -1, SQLITE_STATIC);
    sqlite3_bind_int64(st, 4, 10);
    sqlite3_bind_double(st, 5, 99.0);
    unsigned char tmp_tag[3] = {0xaa, 0xbb, 0xcc};
    sqlite3_bind_blob(st, 6, tmp_tag, 3, SQLITE_STATIC);
    rc = sqlite3_step(st);
    if (rc != SQLITE_DONE) die_sql(db, rc, "step_discarded");
    exec_ok(db, "ROLLBACK TO sp1;", "rollback_to_sp1");
    exec_ok(db, "RELEASE sp1;", "release_sp1");
    exec_ok(db, "COMMIT;", "commit_tx");

    /* Explicit ROLLBACK check */
    exec_ok(db, "BEGIN;", "begin_rb");
    exec_ok(db, "DELETE FROM items WHERE id = 1;", "delete_rb");
    exec_ok(db, "ROLLBACK;", "rollback_tx");

    /* UNIQUE constraint violation must return SQLITE_CONSTRAINT */
    sqlite3_reset(st);
    sqlite3_bind_int64(st, 1, 100);
    sqlite3_bind_int64(st, 2, 1);
    sqlite3_bind_text(st, 3, "lexer", -1, SQLITE_STATIC);
    sqlite3_bind_int64(st, 4, 1);
    sqlite3_bind_double(st, 5, 1.0);
    sqlite3_bind_blob(st, 6, tmp_tag, 3, SQLITE_STATIC);
    rc = sqlite3_step(st);
    printf("unique_rc=%d primary=%d\n", rc, rc & 0xff);
    sqlite3_finalize(st);

    /* JOIN + GROUP BY + HAVING + aggregates + subquery + CTE + CASE WHEN */
    const char *agg_sql =
        "WITH dept_totals AS ("
        "  SELECT d.name AS dept, COUNT(*) AS cnt, SUM(i.qty) AS sum_qty,"
        "         SUM(i.qty * i.price) AS total_val, AVG(i.price) AS avg_p,"
        "         MIN(i.qty) AS min_q, MAX(i.qty) AS max_q"
        "  FROM items i JOIN depts d ON d.id = i.dept_id"
        "  GROUP BY d.name"
        "  HAVING SUM(i.qty) >= 6"
        ")"
        "SELECT dept, cnt, sum_qty, total_val, avg_p, min_q, max_q,"
        "       CASE WHEN total_val > 200.0 THEN 'high' ELSE 'std' END AS tier,"
        "       (SELECT COUNT(*) FROM items) AS all_items"
        " FROM dept_totals ORDER BY dept;";
    rc = sqlite3_prepare_v2(db, agg_sql, -1, &st, NULL);
    if (rc != SQLITE_OK) die_sql(db, rc, "prep_agg");
    while ((rc = sqlite3_step(st)) == SQLITE_ROW) {
        printf("agg=%s cnt=%lld sum_qty=%lld total=%.3f avg=%.3f min=%lld max=%lld tier=%s all=%lld\n",
               (const char *)sqlite3_column_text(st, 0),
               (long long)sqlite3_column_int64(st, 1),
               (long long)sqlite3_column_int64(st, 2),
               sqlite3_column_double(st, 3),
               sqlite3_column_double(st, 4),
               (long long)sqlite3_column_int64(st, 5),
               (long long)sqlite3_column_int64(st, 6),
               (const char *)sqlite3_column_text(st, 7),
               (long long)sqlite3_column_int64(st, 8));
    }
    if (rc != SQLITE_DONE) die_sql(db, rc, "step_agg");
    sqlite3_finalize(st);

    /* Window function + BLOB roundtrip */
    const char *win_sql =
        "SELECT label, qty, SUM(qty) OVER (ORDER BY id) AS running_qty, tag"
        " FROM items ORDER BY id;";
    rc = sqlite3_prepare_v2(db, win_sql, -1, &st, NULL);
    if (rc != SQLITE_OK) die_sql(db, rc, "prep_win");
    while ((rc = sqlite3_step(st)) == SQLITE_ROW) {
        const unsigned char *blob = (const unsigned char *)sqlite3_column_blob(st, 3);
        int blen = sqlite3_column_bytes(st, 3);
        printf("row=%s qty=%lld run=%lld tag=",
               (const char *)sqlite3_column_text(st, 0),
               (long long)sqlite3_column_int64(st, 1),
               (long long)sqlite3_column_int64(st, 2));
        print_hex(blob, blen);
        printf("\n");
    }
    if (rc != SQLITE_DONE) die_sql(db, rc, "step_win");
    sqlite3_finalize(st);

    /* PRAGMA integrity_check */
    rc = sqlite3_prepare_v2(db, "PRAGMA integrity_check;", -1, &st, NULL);
    if (rc != SQLITE_OK) die_sql(db, rc, "prep_pragma");
    while ((rc = sqlite3_step(st)) == SQLITE_ROW) {
        printf("integrity=%s\n", (const char *)sqlite3_column_text(st, 0));
    }
    if (rc != SQLITE_DONE) die_sql(db, rc, "step_pragma");
    sqlite3_finalize(st);

    rc = sqlite3_close(db);
    if (rc != SQLITE_OK) {
        fprintf(stderr, "sqlite3_close failed: %d\n", rc);
        return 1;
    }
    return 0;
}
"#;

// TEST-V2-W9-9C-SQLITE-01
#[test]
fn test_v2_w9_9c_sqlite_01_x86_64_and_arm64_differential() {
    let sqlite_dir = corpus_dir().join("sqlite3");
    let sqlite_c = sqlite_dir.join("sqlite3.c");
    let sqlite_h = sqlite_dir.join("sqlite3.h");
    assert!(
        sqlite_c.is_file() && sqlite_h.is_file(),
        "missing external sqlite3 amalgamation at {} (run `bash scripts/corpus/fetch-corpus.sh sqlite3`)",
        sqlite_dir.display()
    );

    let tmp = TempDir::new("sqlite3");
    let project_json = r#"{
  "language_profile": "c11-native/0.5",
  "target": "native",
  "stdlib": true,
  "files": ["sqlite3.c", "driver.c"],
  "include_dirs": [],
  "defines": {
    "SQLITE_THREADSAFE": "0",
    "SQLITE_OMIT_LOAD_EXTENSION": "1"
  }
}
"#;
    let stage = |sub: &str, with_manifest: bool| {
        let dir = tmp.path(sub);
        fs::create_dir_all(&dir).expect("create isolated sqlite subdir");
        let copy_into = |src: &Path, name: &str| {
            let dst = dir.join(name);
            fs::copy(src, &dst)
                .unwrap_or_else(|e| panic!("copy {} -> {}: {e}", src.display(), dst.display()));
        };
        copy_into(&sqlite_c, "sqlite3.c");
        copy_into(&sqlite_h, "sqlite3.h");
        fs::write(dir.join("driver.c"), SQLITE_DRIVER_C).expect("write driver.c");
        if with_manifest {
            fs::write(dir.join("project.json"), project_json).expect("write project.json");
        }
        dir
    };

    let x86_ref_dir = stage("x86_ref", false);
    let x86_utiny_dir = stage("x86_utiny", true);
    let arm64_ref_dir = stage("arm64_ref", false);
    let arm64_utiny_dir = stage("arm64_utiny", true);
    let utiny = utiny_bin();

    let ref_x86 = x86_ref_dir.join("sqlite_ref_x86");
    let utiny_x86 = x86_utiny_dir.join("sqlite_utiny_x86");
    let ref_arm64 = arm64_ref_dir.join("sqlite_ref_arm64");
    let utiny_arm64 = arm64_utiny_dir.join("sqlite_utiny_arm64");

    let wall_start = Instant::now();
    let (
        (ref_x86_build, d_ref_x86),
        (utiny_x86_build, d_utiny_x86),
        (ref_arm64_build, d_ref_arm64),
        (utiny_arm64_build, d_utiny_arm64),
    ) = std::thread::scope(|s| {
        let h_ref_x86 = s.spawn(|| {
            let t = Instant::now();
            let mut cmd = Command::new("clang-18");
            cmd.current_dir(&x86_ref_dir)
                .args([
                    "-std=gnu11",
                    "-O2",
                    "-DSQLITE_THREADSAFE=0",
                    "-DSQLITE_OMIT_LOAD_EXTENSION=1",
                    "-I.",
                    "sqlite3.c",
                    "driver.c",
                    "-lm",
                    "-o",
                ])
                .arg(&ref_x86);
            let out = run_cmd(cmd, "clang-18 sqlite3 x86_64");
            (out, t.elapsed())
        });
        let h_utiny_x86 = s.spawn(|| {
            let t = Instant::now();
            let mut cmd = Command::new(utiny);
            cmd.current_dir(&x86_utiny_dir)
                .args([
                    "build",
                    "--manifest",
                    "project.json",
                    "--target",
                    "native",
                    "--opt-level",
                    "2",
                    "--out",
                ])
                .arg(&utiny_x86)
                .args(["-l", "m"]);
            let out = run_cmd(cmd, "utiny sqlite3 x86_64");
            (out, t.elapsed())
        });
        let h_ref_arm64 = s.spawn(|| {
            let t = Instant::now();
            let mut cmd = Command::new(AARCH64_GCC);
            cmd.current_dir(&arm64_ref_dir)
                .args([
                    "-std=gnu11",
                    "-O2",
                    "-DSQLITE_THREADSAFE=0",
                    "-DSQLITE_OMIT_LOAD_EXTENSION=1",
                    "-I.",
                    "sqlite3.c",
                    "driver.c",
                    "-lm",
                    "-o",
                ])
                .arg(&ref_arm64);
            let out = run_cmd(cmd, "aarch64-linux-gnu-gcc sqlite3 arm64");
            (out, t.elapsed())
        });
        let h_utiny_arm64 = s.spawn(|| {
            let t = Instant::now();
            let mut cmd = Command::new(utiny);
            cmd.current_dir(&arm64_utiny_dir)
                .args([
                    "build",
                    "--manifest",
                    "project.json",
                    "--target",
                    "native",
                    "--target-triple",
                    AARCH64_TRIPLE,
                    "--linker",
                    AARCH64_GCC,
                    "--sysroot",
                    AARCH64_SYSROOT,
                    "--opt-level",
                    "2",
                    "--out",
                ])
                .arg(&utiny_arm64)
                .args(["-l", "m"]);
            let out = run_cmd(cmd, "utiny sqlite3 arm64");
            (out, t.elapsed())
        });
        (
            h_ref_x86.join().expect("ref_x86 thread panicked"),
            h_utiny_x86.join().expect("utiny_x86 thread panicked"),
            h_ref_arm64.join().expect("ref_arm64 thread panicked"),
            h_utiny_arm64.join().expect("utiny_arm64 thread panicked"),
        )
    });
    let wall = wall_start.elapsed();

    assert!(
        ref_x86_build.status.success(),
        "clang-18 sqlite3 x86_64 build failed:\n{}",
        String::from_utf8_lossy(&ref_x86_build.stderr)
    );
    assert!(
        utiny_x86_build.status.success(),
        "utiny sqlite3 x86_64 build failed ({:.2}s):\nstdout:\n{}\nstderr:\n{}",
        d_utiny_x86.as_secs_f64(),
        String::from_utf8_lossy(&utiny_x86_build.stdout),
        String::from_utf8_lossy(&utiny_x86_build.stderr)
    );
    assert!(
        ref_arm64_build.status.success(),
        "aarch64-linux-gnu-gcc sqlite3 build failed:\n{}",
        String::from_utf8_lossy(&ref_arm64_build.stderr)
    );
    assert!(
        utiny_arm64_build.status.success(),
        "utiny sqlite3 arm64 build failed ({:.2}s):\nstdout:\n{}\nstderr:\n{}",
        d_utiny_arm64.as_secs_f64(),
        String::from_utf8_lossy(&utiny_arm64_build.stdout),
        String::from_utf8_lossy(&utiny_arm64_build.stderr)
    );

    let ref_x86_run = run_cmd(Command::new(&ref_x86), "run sqlite3 ref x86_64");
    let utiny_x86_run = run_cmd(Command::new(&utiny_x86), "run sqlite3 utiny x86_64");
    assert_stdout_byte_identical("sqlite3 x86_64", &utiny_x86_run, &ref_x86_run);

    check_elf64_aarch64(&utiny_arm64);
    let ref_arm64_run = run_qemu(&ref_arm64);
    let utiny_arm64_run = run_qemu(&utiny_arm64);
    assert_stdout_byte_identical("sqlite3 arm64", &utiny_arm64_run, &ref_arm64_run);
    assert_eq!(
        utiny_arm64_run.stdout, utiny_x86_run.stdout,
        "sqlite3 arm64 vs x86_64 BYTE_IDENTICAL mismatch!"
    );

    println!(
        "TEST-V2-W9-9C-SQLITE-01: stdout_bytes={} wall={:.2}s ref_x86={:.2}s utiny_x86={:.2}s ref_arm64={:.2}s utiny_arm64={:.2}s",
        utiny_x86_run.stdout.len(),
        wall.as_secs_f64(),
        d_ref_x86.as_secs_f64(),
        d_utiny_x86.as_secs_f64(),
        d_ref_arm64.as_secs_f64(),
        d_utiny_arm64.as_secs_f64(),
    );
}

const FMT_MAIN_CPP: &str = r#"#include <fmt/format.h>
#include <fmt/ranges.h>
#include <iostream>
#include <string>
#include <vector>

struct Point {
    int x;
    int y;
};

template <>
struct fmt::formatter<Point> {
    constexpr auto parse(format_parse_context& ctx) { return ctx.begin(); }
    auto format(const Point& p, format_context& ctx) const {
        return fmt::format_to(ctx.out(), "({}, {})", p.x, p.y);
    }
};

int main() {
    std::vector<int> xs{10, 20, 30, 42};
    Point pt{3, 7};
    std::string s1 = fmt::format("pt={} nums=[{}] hex={:#x}", pt, fmt::join(xs, ", "), 42);
    std::string s2 = fmt::format("pad=[{:>8}] prec=[{:.4f}] sign=[{:+06d}]", "utiny", 3.1415926, -7);
    std::string buf;
    fmt::format_to(std::back_inserter(buf), "to={} bin={:#b}", pt, 0b10110);
    std::cout << s1 << "\n" << s2 << "\n" << buf << "\n";
    return 0;
}
"#;

const JSON_MAIN_CPP: &str = r#"#include <nlohmann/json.hpp>
#include <iostream>
#include <string>

int main() {
    using json = nlohmann::json;
    json doc = json::parse(R"({"name":"utiny","version":2,"items":[1,2,3],"text":"line1\n\"q\"\\中文"})");
    doc["items"].push_back(42);
    doc["ok"] = true;
    doc["nested"] = {{"a", 1}, {"b", nullptr}, {"c", -3.25}};
    std::cout << doc.dump() << "\n";

    try {
        auto bad = json::parse("{invalid json");
        std::cout << bad.dump() << "\n";
        return 1;
    } catch (const json::parse_error& e) {
        std::cout << "caught_parse_error:" << e.id << "\n";
    }
    try {
        auto missing = doc.at("no_such_key");
        std::cout << missing.dump() << "\n";
        return 1;
    } catch (const json::out_of_range& e) {
        std::cout << "caught_out_of_range:" << e.id << "\n";
    }
    return 0;
}
"#;

fn utiny_cross_build_cpp(dir: &Path, out_path: &Path) -> (Output, Duration) {
    let start = Instant::now();
    let mut cmd = Command::new(utiny_bin());
    cmd.current_dir(dir).args([
        "build",
        "--manifest",
        "project.json",
        "--target",
        "native",
        "--target-triple",
        AARCH64_TRIPLE,
        "--linker",
        AARCH64_GXX,
        "--sysroot",
        AARCH64_SYSROOT,
        "--opt-level",
        "2",
        "--out",
        out_path.to_str().expect("utf8 out path"),
    ]);
    let out = run_cmd(cmd, "utiny cross build cpp");
    (out, start.elapsed())
}

// TEST-V2-W9-9C-CPP-01
#[test]
fn test_v2_w9_9c_cpp_01_arm64_fmt_and_json_differential() {
    let cpp_dir = corpus_dir().join("cpp");
    let fmt_inc = cpp_dir.join("fmt/include");
    let fmt_cc = cpp_dir.join("fmt/src/format.cc");
    let json_inc = cpp_dir.join("json/single_include");
    assert!(
        fmt_inc.is_dir() && fmt_cc.is_file() && json_inc.is_dir(),
        "missing on-disk C++ corpora under {}",
        cpp_dir.display()
    );

    // 1. fmt ARM64 cross differential
    let fmt_tmp = TempDir::new("cpp-fmt-arm64");
    copy_dir_recursive(&fmt_inc, &fmt_tmp.path("include"));
    fmt_tmp.copy_from(&fmt_cc, "format.cc");
    fmt_tmp.write("main.cpp", FMT_MAIN_CPP);
    fmt_tmp.write(
        "project.json",
        r#"{
  "language_profile": "cpp",
  "target": "native",
  "std": "c++20",
  "include_dirs": ["include"],
  "files": ["main.cpp", "format.cc"]
}
"#,
    );

    let ref_fmt = fmt_tmp.path("fmt_ref_arm64");
    let utiny_fmt = fmt_tmp.path("fmt_utiny_arm64");
    let ref_fmt_build = run_cmd(
        {
            let mut cmd = Command::new(AARCH64_GXX);
            cmd.current_dir(&fmt_tmp.0)
                .args([
                    "-std=c++20",
                    "-O2",
                    "-Iinclude",
                    "main.cpp",
                    "format.cc",
                    "-o",
                ])
                .arg(&ref_fmt);
            cmd
        },
        "aarch64-linux-gnu-g++ fmt",
    );
    assert!(
        ref_fmt_build.status.success(),
        "aarch64-linux-gnu-g++ fmt build failed:\n{}",
        String::from_utf8_lossy(&ref_fmt_build.stderr)
    );

    let (utiny_fmt_build, d_fmt) = utiny_cross_build_cpp(&fmt_tmp.0, &utiny_fmt);
    assert!(
        utiny_fmt_build.status.success(),
        "utiny fmt arm64 build failed ({:.2}s):\nstdout:\n{}\nstderr:\n{}",
        d_fmt.as_secs_f64(),
        String::from_utf8_lossy(&utiny_fmt_build.stdout),
        String::from_utf8_lossy(&utiny_fmt_build.stderr)
    );
    check_elf64_aarch64(&utiny_fmt);
    let ref_fmt_run = run_qemu(&ref_fmt);
    let utiny_fmt_run = run_qemu(&utiny_fmt);
    assert_stdout_byte_identical("cpp/fmt arm64", &utiny_fmt_run, &ref_fmt_run);

    // 2. nlohmann/json ARM64 cross differential
    let json_tmp = TempDir::new("cpp-json-arm64");
    copy_dir_recursive(&json_inc, &json_tmp.path("single_include"));
    json_tmp.write("main.cpp", JSON_MAIN_CPP);
    json_tmp.write(
        "project.json",
        r#"{
  "language_profile": "cpp",
  "target": "native",
  "std": "c++20",
  "include_dirs": ["single_include"],
  "files": ["main.cpp"]
}
"#,
    );

    let ref_json = json_tmp.path("json_ref_arm64");
    let utiny_json = json_tmp.path("json_utiny_arm64");
    let ref_json_build = run_cmd(
        {
            let mut cmd = Command::new(AARCH64_GXX);
            cmd.current_dir(&json_tmp.0)
                .args(["-std=c++20", "-O2", "-Isingle_include", "main.cpp", "-o"])
                .arg(&ref_json);
            cmd
        },
        "aarch64-linux-gnu-g++ nlohmann/json",
    );
    assert!(
        ref_json_build.status.success(),
        "aarch64-linux-gnu-g++ json build failed:\n{}",
        String::from_utf8_lossy(&ref_json_build.stderr)
    );

    let (utiny_json_build, d_json) = utiny_cross_build_cpp(&json_tmp.0, &utiny_json);
    assert!(
        utiny_json_build.status.success(),
        "utiny nlohmann/json arm64 build failed ({:.2}s):\nstdout:\n{}\nstderr:\n{}",
        d_json.as_secs_f64(),
        String::from_utf8_lossy(&utiny_json_build.stdout),
        String::from_utf8_lossy(&utiny_json_build.stderr)
    );
    check_elf64_aarch64(&utiny_json);
    let ref_json_run = run_qemu(&ref_json);
    let utiny_json_run = run_qemu(&utiny_json);
    assert_stdout_byte_identical("cpp/json arm64", &utiny_json_run, &ref_json_run);

    println!(
        "TEST-V2-W9-9C-CPP-01: fmt_bytes={} fmt_utiny={:.2}s json_bytes={} json_utiny={:.2}s",
        utiny_fmt_run.stdout.len(),
        d_fmt.as_secs_f64(),
        utiny_json_run.stdout.len(),
        d_json.as_secs_f64(),
    );
}

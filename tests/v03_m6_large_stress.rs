mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use common::{Status, build_resp, graph_resp};
use utiny_compiler::driver::cache::CacheMode;
use utiny_compiler::{ProjectInput, Session};

struct TempProject(PathBuf);

impl TempProject {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "utiny-v03-m6-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, rel: &str, contents: &str) {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(full, contents).expect("write");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// Synthetic large-project stress baseline:
// >= 50 modules, >= 200 files, >= 2000 functions, DAG depth >= 6 layers.
// Verifies --jobs 1/2/4/8 byte-identical parity, cross-process Early Cutoff,
// cache corruption recovery, and continuous edit parity vs --full.
#[test]
fn test_v03_m6_c11_large_50mod_200file_2000fn_stress_and_parity() {
    let p = TempProject::new("c11-large");
    let cache_dir = p.0.join(".utiny-cache");

    // 7 layers:
    // Layer 0..5: 8 modules each = 48 modules
    // Layer 6: 2 modules (m48, m49 with main) = 50 modules total
    // Each module has 4 .c files = 200 .c files total
    // Each .c file defines 10 functions (9 private static + 1 public) = 2000 functions total (+ main = 2001)!
    const NUM_MODS: usize = 50;
    const FILES_PER_MOD: usize = 4;
    const FNS_PER_FILE: usize = 10;

    let mut manifest_modules = Vec::new();
    let mut total_files = 0usize;
    let mut total_fns = 0usize;

    for m in 0..NUM_MODS {
        let layer = if m < 48 { m / 8 } else { 6 };
        let mod_name = format!("m{m:02}");
        // Shared header for module m
        let mut hdr = String::from("#pragma once\n");
        for f in 0..FILES_PER_MOD {
            hdr.push_str(&format!("int m{m:02}_f{f}_pub(int x);\n"));
        }
        p.write(&format!("include/{mod_name}.h"), &hdr);

        let mut mod_files = Vec::new();
        for f in 0..FILES_PER_MOD {
            let rel = format!("src/{mod_name}/f{f}.c");
            let mut src = format!("#include \"{mod_name}.h\"\n");
            let dep_mod = if layer > 0 {
                let prev_layer = layer - 1;
                let prev_m = prev_layer * 8 + (m % 8);
                src.push_str(&format!("#include \"m{prev_m:02}.h\"\n"));
                Some(prev_m)
            } else {
                None
            };
            // 9 static helper functions
            for h in 0..(FNS_PER_FILE - 1) {
                if h == 0 {
                    src.push_str(&format!(
                        "static int h_{m}_{f}_{h}(int x) {{ return x + {}; }}\n",
                        (m + f + 1) % 7
                    ));
                } else {
                    src.push_str(&format!(
                        "static int h_{m}_{f}_{h}(int x) {{ return h_{m}_{f}_{}(x) + 1; }}\n",
                        h - 1
                    ));
                }
                total_fns += 1;
            }
            // 1 public function
            if let Some(dm) = dep_mod {
                src.push_str(&format!(
                    "int m{m:02}_f{f}_pub(int x) {{ return h_{m}_{f}_{}(m{dm:02}_f{f}_pub(x)); }}\n",
                    FNS_PER_FILE - 2
                ));
            } else {
                src.push_str(&format!(
                    "int m{m:02}_f{f}_pub(int x) {{ return h_{m}_{f}_{}(x); }}\n",
                    FNS_PER_FILE - 2
                ));
            }
            total_fns += 1;
            // Final file of last module defines main()
            if m == NUM_MODS - 1 && f == FILES_PER_MOD - 1 {
                src.push_str(&format!(
                    "int main(void) {{ return m{m:02}_f0_pub(1) + m{m:02}_f{f}_pub(2); }}\n",
                ));
                total_fns += 1;
            }
            p.write(&rel, &src);
            mod_files.push(rel);
            total_files += 1;
        }
        manifest_modules.push(serde_json::json!({
            "id": mod_name,
            "files": mod_files,
        }));
    }
    assert!(manifest_modules.len() >= 50);
    assert!(total_files >= 200);
    assert!(total_fns >= 2000);

    let manifest_json = serde_json::json!({
        "language_profile": "c11/0.3",
        "target": "utiny-vm64-v2",
        "include_dirs": ["include"],
        "modules": manifest_modules,
        "stdlib": false
    });
    let manifest_path = p.0.join("project.json");
    p.write(
        "project.json",
        &serde_json::to_string_pretty(&manifest_json).unwrap(),
    );

    // 1. Cold build parity across jobs=1, 2, 4, 8 (record timings!)
    let t1 = Instant::now();
    let art_j1 = p.0.join("c11_j1.utir");
    Session::new()
        .with_cache_mode(CacheMode::Full)
        .with_jobs(1)
        .build_manifest(&manifest_path, &art_j1)
        .expect("cold j1");
    let d_j1 = t1.elapsed();
    let bytes_j1 = fs::read(&art_j1).unwrap();

    let mut d_j4 = std::time::Duration::ZERO;
    for jobs in [2usize, 4, 8] {
        let t = Instant::now();
        let art = p.0.join(format!("c11_j{jobs}.utir"));
        Session::new()
            .with_cache_mode(CacheMode::Full)
            .with_jobs(jobs)
            .build_manifest(&manifest_path, &art)
            .expect("cold parallel");
        if jobs == 4 {
            d_j4 = t.elapsed();
        }
        assert_eq!(
            fs::read(&art).unwrap(),
            bytes_j1,
            "C11 large artifact mismatch for jobs={jobs}"
        );
    }

    // 2. Populate cross-process disk cache (cold)
    let inp1 = ProjectInput::from_manifest_file(&manifest_path).expect("load");
    let r_cold = build_resp(
        &Session::with_cache_dir(cache_dir.clone()).with_jobs(4),
        &inp1,
    );
    assert_eq!(r_cold.status, Status::Ok, "{:#?}", r_cold);
    let val1 = r_cold.result["language_result"]["value"].as_i64().unwrap();
    assert_eq!(r_cold.result["reuse"]["modules"]["misses"], 200);

    // 3. Cross-process warm build (all 200 TUs hit disk cache!)
    let tw = Instant::now();
    let r_warm = build_resp(
        &Session::with_cache_dir(cache_dir.clone()).with_jobs(4),
        &inp1,
    );
    let d_warm = tw.elapsed();
    assert_eq!(r_warm.status, Status::Ok);
    assert_eq!(
        r_warm.result["language_result"]["value"].as_i64().unwrap(),
        val1
    );
    assert_eq!(r_warm.result["reuse"]["modules"]["hits"], 200);
    assert_eq!(r_warm.result["reuse"]["modules"]["misses"], 0);

    // 4. Private body edit in layer 0 (src/m00/f0.c): Early Cutoff reuses 199/200 TUs (99.5% hit rate!)
    let mut edited = fs::read_to_string(p.0.join("src/m00/f0.c")).unwrap();
    edited = edited.replace("return x + 1;", "return x + 11;");
    p.write("src/m00/f0.c", &edited);

    let te = Instant::now();
    let inp2 = ProjectInput::from_manifest_file(&manifest_path).expect("load2");
    let r_ec = build_resp(
        &Session::with_cache_dir(cache_dir.clone()).with_jobs(4),
        &inp2,
    );
    let d_ec = te.elapsed();
    assert_eq!(r_ec.status, Status::Ok);
    assert_eq!(r_ec.result["reuse"]["modules"]["hits"], 199);
    assert_eq!(r_ec.result["reuse"]["modules"]["misses"], 1);
    assert_eq!(r_ec.result["reuse"]["modules"]["early_cutoffs"], 1);

    // Verify incremental artifact matches --full --jobs 1 byte-for-byte
    let art_inc = p.0.join("c11_inc.utir");
    let art_full = p.0.join("c11_full.utir");
    Session::with_cache_dir(cache_dir.clone())
        .with_jobs(4)
        .build_manifest(&manifest_path, &art_inc)
        .expect("inc");
    Session::new()
        .with_cache_mode(CacheMode::Full)
        .with_jobs(1)
        .build_manifest(&manifest_path, &art_full)
        .expect("full");
    assert_eq!(fs::read(&art_inc).unwrap(), fs::read(&art_full).unwrap());

    // 5. Corrupt a cached .utmod file and verify clean recovery
    let mod_cache = cache_dir.join("v3").join("mod");
    let first_mod = fs::read_dir(&mod_cache)
        .unwrap()
        .flatten()
        .next()
        .unwrap()
        .path();
    fs::write(&first_mod, b"corrupted").unwrap();
    let art_rec = p.0.join("c11_rec.utir");
    Session::with_cache_dir(cache_dir)
        .with_jobs(4)
        .build_manifest(&manifest_path, &art_rec)
        .expect("recover");
    assert_eq!(fs::read(&art_rec).unwrap(), fs::read(&art_full).unwrap());

    eprintln!(
        "[M6-STRESS-C11] 50 mods / {total_files} files / {total_fns} fns / 7 layers: \
         cold_j1={}ms cold_j4={}ms warm_disk={}ms early_cutoff_1edit={}ms",
        d_j1.as_millis(),
        d_j4.as_millis(),
        d_warm.as_millis(),
        d_ec.as_millis()
    );
}

#[test]
fn test_v03_m6_go1_large_50pkg_200file_2000fn_stress_and_parity() {
    let p = TempProject::new("go1-large");
    let cache_dir = p.0.join(".utiny-cache");

    // 50 packages across 7 DAG layers:
    // Layers 0..5: 8 packages each (48 packages: p00..p47)
    // Layer 6: p48 + root main package (50 packages total)
    // Each package has 4 .go files = 200 .go files
    // Each .go file defines 10 functions (9 unexported + 1 exported) = 2000+ functions!
    const FILES_PER_PKG: usize = 4;
    const FNS_PER_FILE: usize = 10;

    p.write("go.mod", "module example.com/biggo\ngo 1.22\n");

    let mut total_files = 0usize;
    let mut total_fns = 0usize;

    for pkg_idx in 0..49usize {
        let layer = if pkg_idx < 48 { pkg_idx / 8 } else { 6 };
        let pkg_name = format!("p{pkg_idx:02}");
        for f in 0..FILES_PER_PKG {
            let rel = format!("{pkg_name}/f{f}.go");
            let mut src = format!("package {pkg_name}\n\n");
            let dep_pkg = if layer > 0 {
                let prev = (layer - 1) * 8 + (pkg_idx % 8);
                src.push_str(&format!("import \"example.com/biggo/p{prev:02}\"\n\n"));
                Some(prev)
            } else {
                None
            };
            for h in 0..(FNS_PER_FILE - 1) {
                if h == 0 {
                    src.push_str(&format!(
                        "func h_{f}_{h}(x int) int {{ return x + {} }}\n",
                        (pkg_idx + f + 1) % 7
                    ));
                } else {
                    src.push_str(&format!(
                        "func h_{f}_{h}(x int) int {{ return h_{f}_{}(x) + 1 }}\n",
                        h - 1
                    ));
                }
                total_fns += 1;
            }
            if let Some(dp) = dep_pkg {
                src.push_str(&format!(
                    "func Eval{f}(x int) int {{ return h_{f}_{}(p{dp:02}.Eval{f}(x)) }}\n",
                    FNS_PER_FILE - 2
                ));
            } else {
                src.push_str(&format!(
                    "func Eval{f}(x int) int {{ return h_{f}_{}(x) }}\n",
                    FNS_PER_FILE - 2
                ));
            }
            total_fns += 1;
            p.write(&rel, &src);
            total_files += 1;
        }
    }

    // 50th package: root `package main` with 4 files (10 funcs each = 40 funcs + main)
    for f in 0..FILES_PER_PKG {
        let rel = if f == 0 {
            "main.go".to_owned()
        } else {
            format!("app_{f}.go")
        };
        let mut src = String::from("package main\n\n");
        if f == 0 {
            src.push_str("import (\n\t\"fmt\"\n\t\"example.com/biggo/p48\"\n)\n\n");
        }
        for h in 0..(FNS_PER_FILE - 1) {
            if h == 0 {
                src.push_str(&format!("func m_{f}_{h}(x int) int {{ return x + 1 }}\n"));
            } else {
                src.push_str(&format!(
                    "func m_{f}_{h}(x int) int {{ return m_{f}_{}(x) + 1 }}\n",
                    h - 1
                ));
            }
            total_fns += 1;
        }
        src.push_str(&format!(
            "func App{f}(x int) int {{ return m_{f}_{}(x) }}\n",
            FNS_PER_FILE - 2
        ));
        total_fns += 1;
        if f == 0 {
            src.push_str(
                "func main() {\n\tfmt.Println(p48.Eval0(App0(1)) + App1(2) + App2(3) + App3(4))\n}\n",
            );
            total_fns += 1;
        }
        p.write(&rel, &src);
        total_files += 1;
    }

    assert!(total_files >= 200);
    assert!(total_fns >= 2000);

    let manifest_path = p.0.join("project.json");
    p.write(
        "project.json",
        r#"{"language_profile":"go1/0.3","target":"utiny-vm64-v2","discovery":"go_mod","stdlib":true}"#,
    );

    // 1. Verify dependency graph has >= 7 topological layers and 0 cycles
    let inp_g = ProjectInput::from_go_mod_root(p.0.clone()).expect("discover");
    let g_resp = graph_resp(&Session::new(), &inp_g);
    assert_eq!(g_resp.status, Status::Ok, "{:#?}", g_resp);
    let layers = g_resp.result["topo_layers"].as_array().unwrap();
    assert!(
        layers.len() >= 7,
        "expected >= 7 topological layers, got {}",
        layers.len()
    );
    assert!(g_resp.result["cycles"].as_array().unwrap().is_empty());

    // 2. Parallel jobs=1, 2, 4, 8 produce byte-identical Go1 artifacts
    let t1 = Instant::now();
    let art_j1 = p.0.join("go_j1.utir");
    Session::new()
        .with_cache_mode(CacheMode::Full)
        .with_jobs(1)
        .build_manifest(&manifest_path, &art_j1)
        .expect("go cold j1");
    let d_j1 = t1.elapsed();
    let bytes_j1 = fs::read(&art_j1).unwrap();

    let mut d_j4 = std::time::Duration::ZERO;
    for jobs in [2usize, 4, 8] {
        let t = Instant::now();
        let art = p.0.join(format!("go_j{jobs}.utir"));
        Session::new()
            .with_cache_mode(CacheMode::Full)
            .with_jobs(jobs)
            .build_manifest(&manifest_path, &art)
            .expect("go cold par");
        if jobs == 4 {
            d_j4 = t.elapsed();
        }
        assert_eq!(
            fs::read(&art).unwrap(),
            bytes_j1,
            "Go1 large artifact mismatch for jobs={jobs}"
        );
    }

    // 3. Cold + Cross-process warm build
    let inp1 = ProjectInput::from_go_mod_root(p.0.clone()).expect("discover");
    let r_cold = build_resp(
        &Session::with_cache_dir(cache_dir.clone()).with_jobs(4),
        &inp1,
    );
    assert_eq!(r_cold.status, Status::Ok, "{:#?}", r_cold);
    let out1 = r_cold.result["stdout"].as_str().unwrap().to_owned();

    let tw = Instant::now();
    let r_warm = build_resp(
        &Session::with_cache_dir(cache_dir.clone()).with_jobs(4),
        &inp1,
    );
    let d_warm = tw.elapsed();
    assert_eq!(r_warm.status, Status::Ok);
    assert_eq!(r_warm.result["stdout"].as_str().unwrap(), out1);
    assert!(
        r_warm.result["reuse"]["bodies"]["hits"].as_u64().unwrap() >= 2000,
        "expected >= 2000 body disk hits: {:?}",
        r_warm.result["reuse"]["bodies"]["hits"]
    );

    // 4. Private body edit in layer 0 (p00/f0.go): Early Cutoff + parity vs --full
    let orig_p00 = fs::read_to_string(p.0.join("p00/f0.go")).unwrap();
    p.write(
        "p00/f0.go",
        &orig_p00.replace("return x + 1", "return x + 101"),
    );

    let te = Instant::now();
    let inp2 = ProjectInput::from_go_mod_root(p.0.clone()).expect("discover2");
    let r_ec = build_resp(
        &Session::with_cache_dir(cache_dir.clone()).with_jobs(4),
        &inp2,
    );
    let d_ec = te.elapsed();
    assert_eq!(r_ec.status, Status::Ok);
    assert_eq!(r_ec.result["reuse"]["modules"]["early_cutoffs"], 1);
    assert!(
        r_ec.result["reuse"]["bodies"]["hits"].as_u64().unwrap() >= 1990,
        "expected >= 1990 body hits on Early Cutoff edit"
    );

    let art_inc = p.0.join("go_inc.utir");
    let art_full = p.0.join("go_full.utir");
    Session::with_cache_dir(cache_dir.clone())
        .with_jobs(4)
        .build_manifest(&manifest_path, &art_inc)
        .expect("go inc");
    Session::new()
        .with_cache_mode(CacheMode::Full)
        .with_jobs(1)
        .build_manifest(&manifest_path, &art_full)
        .expect("go full");
    assert_eq!(fs::read(&art_inc).unwrap(), fs::read(&art_full).unwrap());

    // 5. Introduce an import cycle (p00 -> p08 -> p00) -> E-DEP-CYCLE, then fix it
    let cyc_src = format!(
        "package p00\nimport _ \"example.com/biggo/p08\"\n{}",
        orig_p00.strip_prefix("package p00\n\n").unwrap()
    );
    p.write("p00/f0.go", &cyc_src);
    let inp_cyc = ProjectInput::from_go_mod_root(p.0.clone()).expect("discover cyc");
    let r_cyc = build_resp(
        &Session::with_cache_dir(cache_dir.clone()).with_jobs(4),
        &inp_cyc,
    );
    assert_eq!(r_cyc.status, Status::Failed);
    assert_eq!(r_cyc.diagnostics[0].code, "E-DEP-CYCLE");

    // Restore clean p00/f0.go and verify recovery matches cold j1 byte-for-byte
    p.write("p00/f0.go", &orig_p00);
    let art_fixed = p.0.join("go_fixed.utir");
    Session::with_cache_dir(cache_dir)
        .with_jobs(4)
        .build_manifest(&manifest_path, &art_fixed)
        .expect("go fixed");
    assert_eq!(fs::read(&art_fixed).unwrap(), bytes_j1);

    eprintln!(
        "[M6-STRESS-GO1] 50 pkgs / {total_files} files / {total_fns} fns / {} layers: \
         cold_j1={}ms cold_j4={}ms warm_disk={}ms early_cutoff_1edit={}ms",
        layers.len(),
        d_j1.as_millis(),
        d_j4.as_millis(),
        d_warm.as_millis(),
        d_ec.as_millis()
    );
}

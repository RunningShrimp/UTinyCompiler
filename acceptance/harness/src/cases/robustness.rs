//! Performance baselines and the harness's own robustness.
//!
//! No SLO exists yet, so the performance case records measured numbers rather
//! than judging them. The point is to turn U10 and U20 from UNKNOWN into real
//! data that a later acceptance round can set thresholds against.

use std::time::{Duration, Instant};

use crate::env::Context;
use crate::proc::{self, Invocation};
use crate::utiny::Utiny;
use crate::verdict::{Status, Verdict};

pub fn run(context: &Context) -> Vec<Verdict> {
    vec![
        performance_baseline(context),
        harness_timeout_selftest(context),
        rust_const_array_regression(context),
    ]
}

/// Records cold / warm / parallel timings without asserting a threshold.
fn performance_baseline(context: &Context) -> Verdict {
    let started = Instant::now();
    let utiny = Utiny::new(context);
    let mut verdict = Verdict::new(
        "EAC-PERF-01",
        "性能基线实测",
        "记录冷编译、暖增量与 --jobs 1/8 耗时；本轮不设阈值（U10/U20 需先有基线）",
    )
    .method("utiny build 计时：冷缓存 / 暖缓存 / --jobs 1 / --jobs 8");

    let mut timings: Vec<(String, u128)> = Vec::new();

    for (label, jobs, warm) in [
        ("冷缓存 --jobs 1", Some(1), false),
        ("冷缓存 --jobs 8", Some(8), false),
    ] {
        let dir = context.scratch(&format!("perf-{}", label.replace(' ', "-")));
        let cache = dir.join("cache");
        let out = dir.join("app.utir");
        let mut owned = vec!["--cache-dir".to_owned(), cache.display().to_string()];
        if let Some(value) = jobs {
            owned.push("--jobs".to_owned());
            owned.push(value.to_string());
        }
        let borrowed: Vec<&str> = owned.iter().map(String::as_str).collect();
        match utiny.build(&context.app_dir, &out, &borrowed) {
            Ok(run) if run.outcome.success() => {
                timings.push((label.to_owned(), run.outcome.elapsed_ms));
            }
            Ok(run) => {
                return verdict
                    .fail(format!("{label} 构建失败：{}", run.outcome.headline()))
                    .elapsed(started.elapsed().as_millis());
            }
            Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
        }
        let _ = warm;
    }

    // Warm rebuild reuses the cache written by the cold --jobs 8 run.
    let warm_dir = context.scratch("perf-cold-cache---jobs-8");
    let warm_cache = warm_dir.join("cache");
    let warm_out = warm_dir.join("app-warm.utir");
    let cache_flag = warm_cache.display().to_string();
    match utiny.build(
        &context.app_dir,
        &warm_out,
        &["--cache-dir", cache_flag.as_str()],
    ) {
        Ok(run) if run.outcome.success() => {
            timings.push((
                "暖缓存（复用上一次缓存）".to_owned(),
                run.outcome.elapsed_ms,
            ));
        }
        Ok(run) => {
            return verdict
                .fail(format!("暖构建失败：{}", run.outcome.headline()))
                .elapsed(started.elapsed().as_millis());
        }
        Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
    }

    for (label, millis) in &timings {
        verdict = verdict.evidence(format!("{label}: {millis} ms"));
    }

    let cold1 = timings.first().map(|(_, ms)| *ms).unwrap_or(0);
    let cold8 = timings.get(1).map(|(_, ms)| *ms).unwrap_or(0);
    if cold8 > 0 && cold1 > 0 {
        verdict = verdict.evidence(format!(
            "--jobs 8 相对 --jobs 1 加速比: {:.2}x",
            cold1 as f64 / cold8 as f64
        ));
    }

    // Recorded, not judged: a threshold needs a baseline first.
    verdict.status = Status::Pass;
    verdict.observed = format!(
        "已采集 {} 组耗时数据；阈值留待下一轮验收确定",
        timings.len()
    );
    verdict.elapsed(started.elapsed().as_millis())
}

/// The harness's own deadline must actually fire and kill the child.
fn harness_timeout_selftest(_context: &Context) -> Verdict {
    let started = Instant::now();
    let mut verdict = Verdict::new(
        "EAC-OBS-01",
        "执行器超时能力自检",
        "对挂死子进程施加 2 秒期限：必须在期限内被 kill，且不留孤儿进程",
    )
    .method("proc::run 执行 `sleep 30`，timeout = 2s");

    let args = vec!["30".to_owned()];
    let invocation = Invocation::new("sleep", &args, Duration::from_secs(2));
    let outcome = match proc::run(&invocation) {
        Ok(outcome) => outcome,
        Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
    };

    verdict = verdict
        .evidence(format!("timed_out: {}", outcome.timed_out))
        .evidence(format!("elapsed_ms: {}", outcome.elapsed_ms))
        .evidence(format!("exit code: {:?}", outcome.code));

    if !outcome.timed_out {
        return verdict
            .fail("挂死进程未被超时终止，执行器缺少 kill 能力")
            .elapsed(started.elapsed().as_millis());
    }
    if outcome.elapsed_ms > 5_000 {
        return verdict
            .fail(format!(
                "超时在 {} ms 后才生效，远超 2 秒期限",
                outcome.elapsed_ms
            ))
            .elapsed(started.elapsed().as_millis());
    }
    verdict
        .pass("超时按时触发并终止子进程")
        .elapsed(started.elapsed().as_millis())
}

/// Pins the silent-wrong-code boundary found while building the application.
///
/// The rust2024/0.1 frontend evaluates a module-level `const` array index to
/// 0 with no diagnostic. That is the worst class of compiler defect, so the
/// harness keeps a fixture that exposes it instead of letting it disappear.
fn rust_const_array_regression(context: &Context) -> Verdict {
    let started = Instant::now();
    let utiny = Utiny::new(context);
    let mut verdict = Verdict::new(
        "EAC-REG-01",
        "rust2024 模块级 const 数组静默错误代码",
        "已知缺陷：const 数组索引被静默求值为 0。本用例把它钉住，修复后应转为 PASS",
    )
    .method("夹具比较 const 数组与局部数组的折叠结果");

    let fixture = match crate::fixture::Fixture::new(context, "rust-const-array") {
        Ok(fixture) => fixture,
        Err(error) => {
            return verdict
                .blocked(error)
                .elapsed(started.elapsed().as_millis());
        }
    };
    let writes = [
        (
            "project.json",
            r#"{
  "schema_version": 2,
  "abi": "utiny.abi.v1",
  "language_profile": "c11/0.3",
  "target": "utiny-vm64-v2",
  "entry_module": "app",
  "include_dirs": ["include"],
  "stdlib": true,
  "modules": [
    { "id": "app", "language_profile": "c11/0.3", "files": ["src/main.c"] },
    { "id": "fold", "language_profile": "rust2024/0.1", "files": ["src/fold.rs"] }
  ]
}
"#,
        ),
        (
            "include/api.h",
            "extern long long via_const(long long v);\nextern long long via_local(long long v);\n",
        ),
        (
            "src/main.c",
            "#include \"api.h\"\nint main(void) {\n    long long a = via_const(67);\n    long long b = via_local(67);\n    if (a == b) { return 0; }\n    return 1;\n}\n",
        ),
        (
            "src/fold.rs",
            "const WEIGHTS: [i64; 3] = [3, 7, 11];\n\npub fn via_const(value: i64) -> i64 {\n    value + WEIGHTS[0] + WEIGHTS[1] + WEIGHTS[2]\n}\n\npub fn via_local(value: i64) -> i64 {\n    let weights: [i64; 3] = [3, 7, 11];\n    value + weights[0] + weights[1] + weights[2]\n}\n",
        ),
    ];
    for (path, contents) in writes {
        if let Err(error) = fixture.write(path, contents) {
            return verdict
                .blocked(error)
                .elapsed(started.elapsed().as_millis());
        }
    }

    let artifact = context.scratch("rust-const-array").join("probe.utir");
    let build = match utiny.build(&fixture.root, &artifact, &[]) {
        Ok(run) => run,
        Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
    };
    if !build.outcome.success() {
        return verdict
            .fail(format!("探针构建失败：{}", build.outcome.headline()))
            .evidence(build.outcome.combined())
            .elapsed(started.elapsed().as_millis());
    }
    let execution = match utiny.run_artifact(&artifact, &[]) {
        Ok(run) => run,
        Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
    };
    let result = execution.language_result();

    verdict = verdict
        .evidence(format!(
            "language_result: {result:?}（0 = const 与局部数组一致，1 = 不一致）"
        ))
        .evidence(format!(
            "utiny run 进程退出码: {:?}（0 表示运行本身成功，不代表被测程序结果）",
            execution.outcome.code
        ));

    match result {
        Some(0) => verdict.pass("const 数组与局部数组结果一致，该缺陷已修复"),
        Some(_) => {
            verdict.fail("const 数组索引仍与局部数组结果不一致：前端静默产生了错误代码且无诊断")
        }
        None => verdict.blocked("运行未产出 language_result"),
    }
    .elapsed(started.elapsed().as_millis())
}

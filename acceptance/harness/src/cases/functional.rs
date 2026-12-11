//! Functional correctness: does the compiler reproduce the result the
//! reference toolchain established?
//!
//! Every comparison here is against `reference/baseline.json`, which
//! `scripts/build-reference.sh` produced by actually building and running the
//! same application with clang / clang++ / go / rustc.

use std::time::Instant;

use crate::env::Context;
use crate::proc::{self, Invocation};
use crate::utiny::Utiny;
use crate::verdict::Verdict;

pub fn run(context: &Context) -> Vec<Verdict> {
    vec![
        baseline_gate(context),
        vm_matches_reference(context),
        native_matches_reference(context),
    ]
}

/// Cache flags that keep a harness run from writing into the repository.
fn hermetic_cache(context: &Context, tag: &str) -> Vec<String> {
    let cache = context.scratch(tag).join("cache");
    vec!["--cache-dir".to_owned(), cache.display().to_string()]
}

/// The reference baseline must exist and be internally consistent before any
/// comparison against it means anything.
fn baseline_gate(context: &Context) -> Verdict {
    let started = Instant::now();
    let baseline = &context.baseline;
    let mut verdict = Verdict::new(
        "EAC-FUN-01",
        "参考工具链基准有效",
        "baseline.json 存在、expected_exit 已记录、四个导出符号齐全且私有符号未泄漏",
    )
    .method("读取 acceptance/reference/baseline.json");

    for symbol in ["c_base", "cpp_scale", "GoChecksum", "rust_fold"] {
        if !baseline.exported_symbols.iter().any(|item| item == symbol) {
            return verdict
                .fail(format!("基准缺少导出符号 {symbol}"))
                .elapsed(started.elapsed().as_millis());
        }
    }
    if baseline.private_symbol_leaked != 0 {
        return verdict
            .fail("私有 Go 符号 mix 泄漏进参考产物导出表")
            .elapsed(started.elapsed().as_millis());
    }
    if baseline.stage_values.len() != 4 {
        return verdict
            .fail(format!(
                "基准阶段值数量为 {}，预期 4",
                baseline.stage_values.len()
            ))
            .elapsed(started.elapsed().as_millis());
    }

    for (key, value) in &baseline.toolchain {
        verdict = verdict.evidence(format!("{key}: {value}"));
    }
    verdict
        .evidence(format!("expected_exit: {}", baseline.expected_exit))
        .pass(format!(
            "基准有效；期望退出码 {}，阶段值 {:?}",
            baseline.expected_exit, baseline.stage_values
        ))
        .elapsed(started.elapsed().as_millis())
}

/// The VM path must reproduce the reference result exactly.
fn vm_matches_reference(context: &Context) -> Verdict {
    let started = Instant::now();
    let utiny = Utiny::new(context);
    let artifact = context.scratch("vm").join("app.utir");

    let mut verdict = Verdict::new(
        "EAC-FUN-02",
        "VM 链路结果与参考工具链一致",
        "utiny build → run 的 language_result 等于参考工具链退出码",
    )
    .method(
        "utiny build --root acceptance/app --out <scratch>/app.utir && utiny run --artifact ...",
    );

    let owned = hermetic_cache(context, "vm");
    let flags: Vec<&str> = owned.iter().map(String::as_str).collect();
    let build = match utiny.build(&context.app_dir, &artifact, &flags) {
        Ok(run) => run,
        Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
    };
    if !build.outcome.success() {
        return verdict
            .fail(format!("构建失败：{}", build.outcome.headline()))
            .evidence(build.outcome.combined())
            .elapsed(started.elapsed().as_millis());
    }
    let Some(digest) = build.digest() else {
        return verdict
            .fail("构建输出缺少 artifact_digest")
            .elapsed(started.elapsed().as_millis());
    };
    let digest = digest.to_owned();

    let execution = match utiny.run_artifact(&artifact, &[]) {
        Ok(run) => run,
        Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
    };
    let Some(result) = execution.language_result() else {
        return verdict
            .fail("运行输出缺少 language_result")
            .evidence(execution.outcome.combined())
            .elapsed(started.elapsed().as_millis());
    };

    let expected = context.baseline.expected_exit;
    verdict = verdict
        .evidence(format!("artifact_digest: {digest}"))
        .evidence(format!(
            "snapshot_id: {}",
            build.snapshot().unwrap_or("<缺失>")
        ))
        .evidence(format!("language_result: {result}（参考基准 {expected}）"));

    if result == expected {
        verdict.pass(format!("language_result {result} 与参考工具链一致"))
    } else {
        verdict.fail(format!(
            "language_result {result} 不等于参考基准 {expected}"
        ))
    }
    .elapsed(started.elapsed().as_millis())
}

/// The native artifact must run standalone and agree with the reference.
fn native_matches_reference(context: &Context) -> Verdict {
    let started = Instant::now();
    let utiny = Utiny::new(context);
    let binary = context.scratch("native").join("app-bin");

    let mut verdict = Verdict::new(
        "EAC-FUN-03",
        "原生产物脱离 utiny 独立运行并与参考一致",
        "--target native 产物直接执行，退出码等于参考工具链退出码",
    )
    .method("utiny build --target native --emit exe && 直接执行产物（不经 utiny）");

    let mut owned = hermetic_cache(context, "native");
    owned.push("--emit".to_owned());
    owned.push("exe".to_owned());
    let flags: Vec<&str> = owned.iter().map(String::as_str).collect();

    let build = match utiny.build_native(&context.app_dir, &binary, &flags) {
        Ok(run) => run,
        Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
    };
    if !build.outcome.success() {
        return verdict
            .fail(format!("原生构建失败：{}", build.outcome.headline()))
            .evidence(build.outcome.combined())
            .elapsed(started.elapsed().as_millis());
    }
    if !binary.is_file() {
        return verdict
            .fail("原生构建成功但未产出可执行文件")
            .elapsed(started.elapsed().as_millis());
    }

    // Execute the artifact directly: no utiny process is involved, which is
    // what "standalone native binary" has to mean.
    let program = binary.display().to_string();
    let invocation = Invocation::new(&program, &[], context.timeout).cwd(&context.repo_root);
    let outcome = match proc::run(&invocation) {
        Ok(outcome) => outcome,
        Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
    };

    let expected = context.baseline.expected_exit;
    let observed = outcome.code;
    verdict = verdict
        .evidence(format!("target_triple: {}", context.target_triple))
        .evidence(format!(
            "artifact_digest: {}",
            build.digest().unwrap_or("<缺失>")
        ))
        .evidence(format!(
            "独立运行退出码: {observed:?}（参考基准 {expected}）"
        ));

    if outcome.timed_out {
        return verdict
            .fail("原生产物运行超时")
            .elapsed(started.elapsed().as_millis());
    }
    if observed == Some(expected as i32) {
        verdict.pass(format!(
            "原生产物独立运行退出码 {expected}，与参考工具链一致"
        ))
    } else {
        verdict.fail(format!(
            "原生产物退出码 {observed:?} 不等于参考基准 {expected}"
        ))
    }
    .elapsed(started.elapsed().as_millis())
}

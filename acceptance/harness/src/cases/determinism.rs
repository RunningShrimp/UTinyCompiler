//! Determinism and cache behaviour.
//!
//! These cases back the constitution's C4 (same input, same normalized
//! result) and C5 (incremental must equal full; a damaged cache degrades to a
//! miss, never to a wrong artifact).

use std::path::Path;
use std::time::Instant;

use crate::env::Context;
use crate::utiny::Utiny;
use crate::verdict::Verdict;

/// Builds into a scratch cache so the checked-in application tree is never
/// polluted by a harness run.
fn build_with_cache(
    context: &Context,
    utiny: &Utiny<'_>,
    tag: &str,
    extra: &[&str],
) -> Result<(String, String), String> {
    let dir = context.scratch(tag);
    let cache = dir.join("cache");
    let out = dir.join("app.utir");

    let mut owned: Vec<String> = vec!["--cache-dir".to_owned(), cache.display().to_string()];
    for flag in extra {
        owned.push((*flag).to_owned());
    }
    let borrowed: Vec<&str> = owned.iter().map(String::as_str).collect();

    let run = utiny.build(&context.app_dir, &out, &borrowed)?;
    if !run.outcome.success() {
        return Err(format!("构建失败：{}", run.outcome.headline()));
    }
    let digest = run
        .digest()
        .ok_or("构建输出缺少 artifact_digest")?
        .to_owned();
    Ok((digest, cache.display().to_string()))
}

pub fn run(context: &Context) -> Vec<Verdict> {
    vec![
        repeat_determinism(context),
        parallel_parity(context),
        incremental_parity(context),
        cache_loss_recovery(context),
        cache_corruption_recovery(context),
    ]
}

/// Repeated builds of the same input must yield the same digest.
fn repeat_determinism(context: &Context) -> Verdict {
    let started = Instant::now();
    let utiny = Utiny::new(context);
    let mut verdict = Verdict::new(
        "EAC-STAB-01",
        "重复构建摘要一致",
        "同一输入连续构建 N 次，artifact_digest 完全一致",
    )
    .method("utiny build ×5，每次使用独立空缓存目录");

    let rounds = 5;
    let mut digests = Vec::new();
    for round in 0..rounds {
        match build_with_cache(context, &utiny, &format!("repeat-{round}"), &[]) {
            Ok((digest, _)) => digests.push(digest),
            Err(error) => {
                return verdict
                    .fail(format!("第 {} 轮构建失败：{error}", round + 1))
                    .elapsed(started.elapsed().as_millis());
            }
        }
    }

    let first = &digests[0];
    let consistent = digests.iter().all(|digest| digest == first);
    for (index, digest) in digests.iter().enumerate() {
        verdict = verdict.evidence(format!("第 {} 轮: {digest}", index + 1));
    }

    if consistent {
        verdict.pass(format!("{rounds} 次构建摘要完全一致"))
    } else {
        verdict.fail("重复构建产生了不同的 artifact_digest")
    }
    .elapsed(started.elapsed().as_millis())
}

/// `--jobs 1/2/4/8` must be byte-identical.
fn parallel_parity(context: &Context) -> Verdict {
    let started = Instant::now();
    let utiny = Utiny::new(context);
    let mut verdict = Verdict::new(
        "EAC-STAB-02",
        "并行度等价",
        "--jobs 1/2/4/8 产出的 artifact_digest 彼此一致",
    )
    .method("utiny build --jobs N，N ∈ {1,2,4,8}，各自独立缓存");

    let mut results = Vec::new();
    for jobs in [1, 2, 4, 8] {
        // The CLI takes `--jobs N` in space form; `--jobs=N` is rejected.
        let value = jobs.to_string();
        match build_with_cache(
            context,
            &utiny,
            &format!("jobs-{jobs}"),
            &["--jobs", &value],
        ) {
            Ok((digest, _)) => {
                verdict = verdict.evidence(format!("--jobs {jobs}: {digest}"));
                results.push((jobs, digest));
            }
            Err(error) => {
                return verdict
                    .fail(format!("--jobs {jobs} 构建失败：{error}"))
                    .elapsed(started.elapsed().as_millis());
            }
        }
    }

    let baseline = &results[0].1;
    let all_equal = results.iter().all(|(_, digest)| digest == baseline);
    if all_equal {
        verdict.pass("四个并行度产物摘要一致")
    } else {
        verdict.fail("不同 --jobs 产生了不同的 artifact_digest")
    }
    .elapsed(started.elapsed().as_millis())
}

/// A warm rebuild must equal a forced full rebuild.
fn incremental_parity(context: &Context) -> Verdict {
    let started = Instant::now();
    let utiny = Utiny::new(context);
    let mut verdict = Verdict::new(
        "EAC-STAB-03",
        "暖增量与全量等价",
        "同缓存目录下二次构建与 --full 构建的 artifact_digest 一致",
    )
    .method("同一 --cache-dir 连续构建两次，再与 --full 结果比对");

    let dir = context.scratch("incremental");
    let cache = dir.join("cache");
    let out = dir.join("app.utir");
    let cache_flag = cache.display().to_string();

    let mut digests = Vec::new();
    for round in 0..2 {
        let flags = ["--cache-dir", cache_flag.as_str()];
        match utiny.build(&context.app_dir, &out, &flags) {
            Ok(run) if run.outcome.success() => {
                digests.push(run.digest().unwrap_or("<缺失>").to_owned());
            }
            Ok(run) => {
                return verdict
                    .fail(format!(
                        "第 {} 次构建失败：{}",
                        round + 1,
                        run.outcome.headline()
                    ))
                    .elapsed(started.elapsed().as_millis());
            }
            Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
        }
    }

    let full = match build_with_cache(context, &utiny, "incremental-full", &["--full"]) {
        Ok((digest, _)) => digest,
        Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
    };

    verdict = verdict
        .evidence(format!("冷构建: {}", digests[0]))
        .evidence(format!("暖构建: {}", digests[1]))
        .evidence(format!("--full: {full}"));

    if digests[1] == full && digests[0] == full {
        verdict.pass("冷/暖/全量三者摘要一致")
    } else {
        verdict.fail("增量结果与全量结果不一致，违反 C5")
    }
    .elapsed(started.elapsed().as_millis())
}

/// Losing the whole cache must degrade to a full rebuild, not to a wrong result.
fn cache_loss_recovery(context: &Context) -> Verdict {
    let started = Instant::now();
    let utiny = Utiny::new(context);
    let mut verdict = Verdict::new(
        "EAC-STAB-04",
        "缓存全损后结果不变",
        "删除整个缓存目录后重建，artifact_digest 与删除前一致",
    )
    .method("构建 → 删除 --cache-dir → 重建 → 比对摘要");

    let (before, cache_path) = match build_with_cache(context, &utiny, "cache-loss", &[]) {
        Ok(pair) => pair,
        Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
    };

    let cache = Path::new(&cache_path);
    if cache.exists()
        && let Err(error) = std::fs::remove_dir_all(cache)
    {
        return verdict
            .fail(format!("无法删除缓存目录：{error}"))
            .elapsed(started.elapsed().as_millis());
    }

    let after = match build_with_cache(context, &utiny, "cache-loss-after", &[]) {
        Ok((digest, _)) => digest,
        Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
    };

    verdict = verdict
        .evidence(format!("删除前: {before}"))
        .evidence(format!("删除后: {after}"));

    if before == after {
        verdict.pass("缓存全损后摘要不变")
    } else {
        verdict.fail("缓存全损后产物摘要发生变化")
    }
    .elapsed(started.elapsed().as_millis())
}

/// A corrupted cache entry must be treated as a miss, never trusted.
fn cache_corruption_recovery(context: &Context) -> Verdict {
    let started = Instant::now();
    let utiny = Utiny::new(context);
    let mut verdict = Verdict::new(
        "EAC-STAB-05",
        "缓存损坏后保守重算",
        "向缓存写入垃圾数据后重建，artifact_digest 与干净构建一致",
    )
    .method("构建 → 污染缓存文件 → 重建 → 比对摘要");

    let (clean, cache_path) = match build_with_cache(context, &utiny, "cache-corrupt", &[]) {
        Ok(pair) => pair,
        Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
    };

    let cache = Path::new(&cache_path);
    let mut poisoned = 0usize;
    if cache.is_dir() {
        poison_tree(cache, &mut poisoned);
    }
    if poisoned == 0 {
        return verdict
            .blocked("缓存目录为空或不存在，无法构造损坏场景")
            .elapsed(started.elapsed().as_millis());
    }

    let out = context.scratch("cache-corrupt-rebuild").join("app.utir");
    let cache_flag = cache.display().to_string();
    let rebuilt = match utiny.build(
        &context.app_dir,
        &out,
        &["--cache-dir", cache_flag.as_str()],
    ) {
        Ok(run) if run.outcome.success() => run.digest().unwrap_or("<缺失>").to_owned(),
        Ok(run) => {
            return verdict
                .fail(format!("污染后重建失败：{}", run.outcome.headline()))
                .elapsed(started.elapsed().as_millis());
        }
        Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
    };

    verdict = verdict
        .evidence(format!("污染文件数: {poisoned}"))
        .evidence(format!("干净摘要: {clean}"))
        .evidence(format!("污染后摘要: {rebuilt}"));

    if clean == rebuilt {
        verdict.pass(format!("污染 {poisoned} 个缓存文件后摘要不变"))
    } else {
        verdict.fail("缓存损坏导致产物摘要变化，缓存未被按 miss 处理")
    }
    .elapsed(started.elapsed().as_millis())
}

/// Overwrites up to a handful of cache files with garbage.
fn poison_tree(dir: &Path, poisoned: &mut usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            poison_tree(&path, poisoned);
        } else if *poisoned < 8 && std::fs::write(&path, b"corrupted-by-acceptance-harness").is_ok()
        {
            *poisoned += 1;
        }
        if *poisoned >= 8 {
            return;
        }
    }
}

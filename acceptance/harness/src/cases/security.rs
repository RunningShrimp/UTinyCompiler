//! Security and trust boundary cases.
//!
//! The native backend starts host processes, so the interesting questions are
//! whether a hostile input can make it run something else, whether a missing
//! tool degrades cleanly, and whether a private symbol can leak into the
//! export table.

use std::time::Instant;

use crate::env::Context;
use crate::fixture::Fixture;
use crate::utiny::Utiny;
use crate::verdict::Verdict;

pub fn run(context: &Context) -> Vec<Verdict> {
    vec![
        toolchain_missing(context),
        no_shell_injection(context),
        private_symbol_not_exported(context),
        manifest_path_traversal(context),
    ]
}

/// A missing compiler must produce a diagnostic, not a crash or a hang.
fn toolchain_missing(context: &Context) -> Verdict {
    let started = Instant::now();
    let utiny = Utiny::new(context);
    let mut verdict = Verdict::new(
        "EAC-SEC-01",
        "工具链缺失时干净降级",
        "--cc 指向不存在路径时报 E-NATIVE-TOOLCHAIN-NOT-FOUND，不崩溃、不产出半成品",
    )
    .method("utiny build --target native --cc /nonexistent/clang");

    let out = context.scratch("sec-toolchain").join("app-bin");
    let cache = context.scratch("sec-toolchain").join("cache");
    let cache = cache.display().to_string();
    let run = match utiny.build_native(
        &context.app_dir,
        &out,
        &[
            "--emit",
            "exe",
            "--cache-dir",
            cache.as_str(),
            "--cc",
            "/nonexistent/utiny-no-such-clang",
        ],
    ) {
        Ok(run) => run,
        Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
    };

    let codes = run.diagnostic_codes();
    verdict = verdict
        .evidence(format!("退出码: {:?}", run.outcome.code))
        .evidence(format!("诊断码: {}", codes.join(", ")))
        .evidence(format!("超时: {}", run.outcome.timed_out));

    if run.outcome.timed_out {
        return verdict
            .fail("工具链缺失时进程挂死（缺少超时保护）")
            .elapsed(started.elapsed().as_millis());
    }
    if run.outcome.success() {
        return verdict
            .fail("工具链不存在却报告构建成功")
            .elapsed(started.elapsed().as_millis());
    }
    if out.exists() {
        return verdict
            .fail("构建失败却留下了产物文件")
            .elapsed(started.elapsed().as_millis());
    }
    if codes
        .iter()
        .any(|code| code.contains("TOOLCHAIN") || code.contains("NOT-FOUND"))
    {
        verdict.pass("干净降级并报出工具链诊断")
    } else {
        verdict.fail(format!(
            "未报出工具链诊断，实际诊断码：{}",
            codes.join(", ")
        ))
    }
    .elapsed(started.elapsed().as_millis())
}

/// A compiler path carrying shell metacharacters must not reach a shell.
fn no_shell_injection(context: &Context) -> Verdict {
    let started = Instant::now();
    let utiny = Utiny::new(context);
    let mut verdict = Verdict::new(
        "EAC-SEC-02",
        "工具链路径不经过 shell",
        "--cc 含 shell 元字符时不执行注入命令，且不产生标记文件",
    )
    .method("utiny build --target native --cc '/tmp/utiny-inject; touch <marker>'");

    let marker = context.scratch("sec-inject").join("pwned");
    let hostile = format!("/tmp/utiny-no-such-cc; touch {}", marker.display());
    let out = context.scratch("sec-inject-out").join("app-bin");
    let cache = context.scratch("sec-inject-out").join("cache");
    let cache = cache.display().to_string();

    let run = match utiny.build_native(
        &context.app_dir,
        &out,
        &[
            "--emit",
            "exe",
            "--cache-dir",
            cache.as_str(),
            "--cc",
            &hostile,
        ],
    ) {
        Ok(run) => run,
        Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
    };

    verdict = verdict
        .evidence(format!("恶意 --cc: {hostile}"))
        .evidence(format!("退出码: {:?}", run.outcome.code))
        .evidence(format!("标记文件是否生成: {}", marker.exists()));

    if marker.exists() {
        return verdict
            .fail("注入的命令被执行：标记文件已生成，说明参数经过了 shell")
            .elapsed(started.elapsed().as_millis());
    }
    if run.outcome.success() {
        return verdict
            .fail("指向不存在工具的构建却报告成功")
            .elapsed(started.elapsed().as_millis());
    }
    verdict
        .pass("注入命令未被执行，构建按工具链缺失失败")
        .elapsed(started.elapsed().as_millis())
}

/// A lowercase Go function must not become a linkable ABI symbol.
fn private_symbol_not_exported(context: &Context) -> Verdict {
    let started = Instant::now();
    let utiny = Utiny::new(context);
    let mut verdict = Verdict::new(
        "EAC-SEC-03",
        "私有符号不导出",
        "C 侧声明小写 Go 函数时链接期失败（E-LINK-UNRESOLVED-SYMBOL）",
    )
    .method("夹具中 C 入口调用未导出的 Go 私有函数，执行 utiny check");

    let fixture = match Fixture::new(context, "private-symbol") {
        Ok(fixture) => fixture,
        Err(error) => {
            return verdict
                .blocked(error)
                .elapsed(started.elapsed().as_millis());
        }
    };
    if let Err(error) = fixture.write_two_module_manifest("go1/0.3", "src/calc.go") {
        return verdict
            .blocked(error)
            .elapsed(started.elapsed().as_millis());
    }
    // `mix` is private in the Go module; declaring it here must not link.
    let writes = [
        ("include/api.h", "extern long long mix(long long v);\n"),
        (
            "src/main.c",
            "#include \"api.h\"\nint main(void) { return (int)mix(1); }\n",
        ),
        (
            "src/calc.go",
            "package calc\n\nfunc Mix(v int) int {\n\treturn v + 7\n}\n\nfunc mix(v int) int {\n\treturn v + 7\n}\n",
        ),
    ];
    for (path, contents) in writes {
        if let Err(error) = fixture.write(path, contents) {
            return verdict
                .blocked(error)
                .elapsed(started.elapsed().as_millis());
        }
    }

    let run = match utiny.check(&fixture.root, &[]) {
        Ok(run) => run,
        Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
    };
    let codes = run.diagnostic_codes();
    verdict = verdict
        .evidence(format!("退出码: {:?}", run.outcome.code))
        .evidence(format!("诊断码: {}", codes.join(", ")));

    if run.outcome.success() {
        return verdict
            .fail("调用未导出符号却通过检查，私有符号发生了泄漏")
            .elapsed(started.elapsed().as_millis());
    }
    if codes.iter().any(|code| code.contains("UNRESOLVED")) {
        verdict.pass("未导出符号在链接期被拒绝")
    } else {
        verdict.fail(format!("链接被拒绝但诊断码不符：{}", codes.join(", ")))
    }
    .elapsed(started.elapsed().as_millis())
}

/// A manifest pointing outside the project must not be followed blindly.
fn manifest_path_traversal(context: &Context) -> Verdict {
    let started = Instant::now();
    let utiny = Utiny::new(context);
    let mut verdict = Verdict::new(
        "EAC-SEC-04",
        "清单路径穿越被拒绝",
        "模块文件指向工程外路径时构建失败，且不读取工程外文件",
    )
    .method("夹具清单引用 ../../etc/passwd，执行 utiny check");

    let fixture = match Fixture::new(context, "traversal") {
        Ok(fixture) => fixture,
        Err(error) => {
            return verdict
                .blocked(error)
                .elapsed(started.elapsed().as_millis());
        }
    };
    let manifest = r#"{
  "schema_version": 2,
  "abi": "utiny.abi.v1",
  "language_profile": "c11/0.3",
  "target": "utiny-vm64-v2",
  "entry_module": "app",
  "include_dirs": ["include"],
  "stdlib": true,
  "modules": [
    { "id": "app", "language_profile": "c11/0.3", "files": ["../../../../etc/passwd"] }
  ]
}
"#;
    if let Err(error) = fixture.write("project.json", manifest) {
        return verdict
            .blocked(error)
            .elapsed(started.elapsed().as_millis());
    }

    let run = match utiny.check(&fixture.root, &[]) {
        Ok(run) => run,
        Err(error) => return verdict.fail(error).elapsed(started.elapsed().as_millis()),
    };
    let codes = run.diagnostic_codes();
    let combined = run.outcome.combined();
    verdict = verdict
        .evidence(format!("退出码: {:?}", run.outcome.code))
        .evidence(format!("诊断码: {}", codes.join(", ")));

    if run.outcome.success() {
        return verdict
            .fail("引用工程外路径的清单通过了检查")
            .elapsed(started.elapsed().as_millis());
    }
    // A compiler that read /etc/passwd as C source would very likely echo a
    // root: entry from it into a diagnostic or an artifact.
    if combined.contains("root:") {
        return verdict
            .fail("诊断中出现了工程外文件内容，说明路径穿越被跟随")
            .elapsed(started.elapsed().as_millis());
    }
    verdict
        .pass("路径穿越被拒绝，未读取工程外文件")
        .elapsed(started.elapsed().as_millis())
}

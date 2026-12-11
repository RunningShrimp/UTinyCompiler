//! Entry point of the acceptance harness.

use std::process::ExitCode;
use std::time::Instant;

use utiny_acceptance::cases;
use utiny_acceptance::cli;
use utiny_acceptance::env::Context;
use utiny_acceptance::report::Report;
use utiny_acceptance::verdict::Status;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = match cli::parse(&args) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("用法错误：{error}\n\n{}", cli::USAGE);
            return ExitCode::from(2);
        }
    };

    if options.help {
        print!("{}", cli::USAGE);
        return ExitCode::SUCCESS;
    }

    if options.list {
        println!("可用用例组：");
        for group in cases::groups() {
            println!("  {:<14} {}", group.name, group.dimension);
        }
        return ExitCode::SUCCESS;
    }

    let context = match Context::discover(options.utiny.as_deref()) {
        Ok(context) => context,
        Err(error) => {
            eprintln!("运行环境不满足：{error}");
            return ExitCode::from(2);
        }
    };

    println!("utiny-acceptance");
    println!("  被测二进制: {}", context.utiny.display());
    println!("  目标三元组: {}", context.target_triple);
    println!("  参考基准退出码: {}", context.baseline.expected_exit);
    println!();

    let started = Instant::now();
    let results = cases::run_all(&context, &options.groups);
    let mut report = Report::new(&context, results);
    report.total_elapsed_ms = started.elapsed().as_millis();

    let mut failures = 0usize;
    for (name, dimension, verdicts) in &report.groups {
        println!("== {dimension}（{name}）==");
        for verdict in verdicts {
            let marker = match verdict.status {
                Status::Pass => "PASS",
                Status::Fail => "FAIL",
                Status::Blocked => "BLKD",
                Status::Skipped => "SKIP",
            };
            println!("  [{marker}] {} {}", verdict.id, verdict.title);
            println!("         {}", verdict.observed);
            if options.verbose || verdict.status.is_bad() {
                for line in &verdict.evidence {
                    println!("         · {line}");
                }
                if !verdict.method.is_empty() {
                    println!("         方法: {}", verdict.method);
                }
            }
            if verdict.status.is_bad() {
                failures += 1;
            }
        }
        println!();
    }

    let counts = report.counts();
    println!(
        "合计: PASS {} / FAIL {} / BLOCKED {} / SKIPPED {}",
        counts.get("PASS").copied().unwrap_or(0),
        counts.get("FAIL").copied().unwrap_or(0),
        counts.get("BLOCKED").copied().unwrap_or(0),
        counts.get("SKIPPED").copied().unwrap_or(0),
    );
    println!("结论: {}", report.recommendation());

    if let Some(path) = &options.markdown {
        match std::fs::write(path, report.to_markdown()) {
            Ok(()) => println!("Markdown 报告: {}", path.display()),
            Err(error) => {
                eprintln!("无法写入 {}: {error}", path.display());
                return ExitCode::from(2);
            }
        }
    }
    if let Some(path) = &options.json {
        match std::fs::write(path, report.to_json()) {
            Ok(()) => println!("JSON 报告: {}", path.display()),
            Err(error) => {
                eprintln!("无法写入 {}: {error}", path.display());
                return ExitCode::from(2);
            }
        }
    }

    if failures > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

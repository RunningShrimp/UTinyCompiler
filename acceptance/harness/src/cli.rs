//! Command line surface of the acceptance harness.

use std::path::PathBuf;

/// Parsed invocation.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Group names to run; empty means every group.
    pub groups: Vec<String>,
    /// Write the Markdown report here.
    pub markdown: Option<PathBuf>,
    /// Write the JSON report here.
    pub json: Option<PathBuf>,
    /// Override the utiny binary under test.
    pub utiny: Option<PathBuf>,
    /// Print every verdict's evidence.
    pub verbose: bool,
    /// List groups and exit.
    pub list: bool,
    pub help: bool,
}

pub const USAGE: &str = "\
utiny-acceptance — 企业级验收执行器

用法:
  utiny-acceptance [选项]

选项:
  --group NAME        只运行指定用例组（可重复）。可选值见 --list
  --markdown PATH     将 Markdown 报告写入 PATH
  --json PATH         将 JSON 报告写入 PATH
  --utiny PATH        指定被测 utiny 二进制（默认 target/release 或 target/debug）
  --verbose           打印每条用例的完整证据
  --list              列出用例组后退出
  -h, --help          显示本帮助

退出码:
  0  全部用例 PASS
  1  存在 FAIL 或 BLOCKED
  2  用法错误或运行环境不满足（找不到 utiny、缺少基准文件）
";

/// Parses arguments. Unknown flags are a usage error rather than a silent
/// no-op, so a typo cannot quietly skip a whole acceptance dimension.
pub fn parse(args: &[String]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        match arg {
            "-h" | "--help" => options.help = true,
            "--list" => options.list = true,
            "--verbose" => options.verbose = true,
            "--group" => {
                index += 1;
                let value = args.get(index).ok_or("--group 需要一个组名")?.clone();
                options.groups.push(value);
            }
            "--markdown" => {
                index += 1;
                options.markdown = Some(PathBuf::from(
                    args.get(index).ok_or("--markdown 需要一个路径")?,
                ));
            }
            "--json" => {
                index += 1;
                options.json = Some(PathBuf::from(args.get(index).ok_or("--json 需要一个路径")?));
            }
            "--utiny" => {
                index += 1;
                options.utiny = Some(PathBuf::from(
                    args.get(index).ok_or("--utiny 需要一个路径")?,
                ));
            }
            other => return Err(format!("未知参数 {other}")),
        }
        index += 1;
    }
    Ok(options)
}

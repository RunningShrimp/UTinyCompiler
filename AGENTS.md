# UTinyCompiler · AGENTS.md (v2.0)

## 命令

- 构建：`cargo build --locked --workspace`
- 测试：`cargo test --locked --workspace --all-targets`
- 格式：`cargo fmt --all -- --check`
- Lint：`cargo clippy --locked --workspace --all-targets -- -D warnings`
- 覆盖率：`cargo llvm-cov --locked --all-features --workspace --lcov --output-path lcov.info --fail-under-lines 80`
- 自检：`bash scripts/self-check.sh`

工具链：Rust 2024、Cargo workspace。本项目是**纯粹原生多语言狭腰编译器基础设施**（唯一自研工业级 C11/C23/GNU11 前端 + 薄上游桥接 SPI × 单一正交 SSA 寄存器 IR / `utiny.abi.v1` / 真红绿 `utiny-db` × 下游 `NativeEmitter` 调用 `clang`/`cc`/`lld`/`ar` 产出原生产物）。**零虚拟机、零内置解释器、零 MCP/Harness/Agent 协议、零虚假标准库、零入库第三方源码**。遵循宪法 **C11「每一行代码都是负担」**。真相源：[项目宪法](docs/specs/constitution.md) 与 [规格索引](./docs/specs/README.md)；历史流水见 [归档账本](./docs/archive/instance-ledger-2026-12.md)。

## When 开始实现

- R1 先查 `docs/project/INSTANCE.md` 的现行 Gate 批准记录与 [SPEC-V2-REBUILD](docs/specs/README.md)，确认当前所在波次与架构边界后再编码。
- R2 严格 TDD。用稳定测试 ID（`TEST-V2-*`）先写能失败的测试并保留红态输出，最小实现转绿后保留绿态输出，收尾跑全量测试。

## When 改编译器或诊断

- R3 坚守纯编译器 CLI（`check`/`build`/`graph`/`--explain`）与 `rustc` 级纯诊断（`short`/`human`/`json`/`json-compact`），严禁引入任何 Agent 控制信封字段、MCP 或 `llms*.txt`。验证：`cargo test --locked --workspace --test pure_compiler_cli_contract --test rustc_diagnostics_parity`。
- R4 依靠 Typestate 只对 `SsaModule<Verified>` 执行优化与代码生成；含 `error`（或 `--deny-warnings` 下含 `warning`）不得发布任何原生产物；增量与并行（`--jobs N`）须与 `--full --jobs 1` 严格等价且不得丢失警告。
- R5 人工批准前不得修改 `Cargo.toml` / `Cargo.lock`。践行 C11，需引入极简社区依赖替代脆弱自研轮子时，提交 R5 依赖评审卡等待批准。

## When 写代码、规格或决策

- R6 结论必须绑定源码行号/命令输出与日期；无实测证据标 `UNKNOWN`。严禁以 `recognized_unsupported` 或假标准库桩伪造通过。
- R7 禁止为凑行数机械拆文件、禁止滥用 `use super::*;`（目标 `< 5%`）、禁止新增未被主干消费的旁路/死路径、禁止提交第三方源码或原始覆盖率日志进仓库。

## When 收尾或申请过门

- R8 提交前跑通命令区全套验证与五道发布门（上游参考编译器差分、诊断质量、增量/并行等价、狭腰 SPI/ABI 契约、Sanitizer 与仓外语料回归），禁止绕过 Hooks 或 CI。

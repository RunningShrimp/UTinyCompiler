# UTinyCompiler 企业级验收工程

本目录是一套**可直接运行的验收工程**：一个真实的四语言混编应用 + 一个零第三方依赖的验收执行器 + 一份由上游参考工具链建立的基准。

它不是文档，也不是脚手架 —— 每一条结论都来自实际执行 `utiny` 二进制并与参考工具链的真实结果比对。

## 目录一览

| 目录 | 作用 | 复现命令 |
|---|---|---|
| `app/` | 四语言混编验收应用（被测对象，规模小） | `bash scripts/build-reference.sh` |
| `mixed-app/` | **五个真实开源项目编进同一进程的混编工程** | `bash scripts/build-mixed-app.sh` |
| `lang-fixtures/` | 12 个开源项目原样入库（139249 行），作语言能力边界夹具 | `bash scripts/verify-second-batch.sh` |
| `boundary/` | 9 个开源边界夹具（62498 行） | — |
| `scale-app/` | 自建可运行规模工程 | — |
| `harness/` | 零第三方依赖验收执行器 | `bash scripts/run-acceptance.sh` |

## 五语言混编验证（mixed-app）

`mixed-app/` 把五个真实开源项目编进**同一个原生进程**并跑通，证明它们在
clang / clang++ / go / rustc / Python 上可以真实混合编译与协同执行：

| 阶段 | 开源项目 | 语言 | 形态 | 真实工作内容 |
|---|---|---|---|---|
| 1 | expat R_2_6_4 | C11 | `libexpat.a` | 解析 XML，回调累积 3 条 `(name, weight)` |
| 2 | gods v1.18.1 | Go | cgo `c-archive` | 同一批条目进红黑树 / 数组列表 / 哈希表 |
| 3 | serde v1.0.219 | Rust | rustc staticlib | `SeqDeserializer` 读 `Vec<u64>`，`MapDeserializer` 读 `BTreeMap` |
| 4 | fmt 11.1.4 | C++20 | `libfmt.a` | `fmt::format` 渲染报告串 |
| 5 | click 8.1.7 | Python | CPython 嵌入 | `CliRunner.invoke` 执行真实 click 命令 |

```bash
bash acceptance/scripts/build-mixed-app.sh
```

输出 `MIXED POLYGLOT OK`，退出码 `0`；基准写入 `mixed-app/build/baseline.json`。
详见 [`mixed-app/README.md`](./mixed-app/README.md)，含五项反证与符号级验证。

被链入的五个开源项目共 68089 行编译代码，来源与许可证见
[`lang-fixtures/README.md`](./lang-fixtures/README.md) 与各夹具的 `SOURCE.md`。

## 修复任务清单

测量只回答"差多远"，修复需要可执行的任务单：

- **[`docs/acceptance/repair-task-list-2026-12-11.md`](../docs/acceptance/repair-task-list-2026-12-11.md)**
  —— 11 条任务，每条含位置、做法、验证命令、完成判据，覆盖混合语言工程与 12 个单语言夹具。

前四条任务（FIX-01 / 02 / 03 / 05）合计可让 **53333 行**开源代码在 utiny 下清零。

## 为什么先建参考基准

验收的常见错误是先写期望值再让被测系统去满足它。本工程反过来：

1. 用 **Apple clang 21.0.0 / clang++ 21.0.0 / go 1.27.3 / rustc 1.99.1** 真实编译并运行同一个应用，得到退出码 `0`；
2. 把这个结果连同工具链版本、导出符号集合写入 `reference/baseline.json`；
3. 验收执行器只做一件事 —— 拿 `utiny` 的实际产出与这份基准比对。

`app/src/main.c`、`app/src/base.c`、`app/src/scale.cpp` 被参考工具链**原样复用**，因此差分覆盖的是 utiny 的前端与后端，而不是一份重新实现。只有 Go 和 Rust 模块需要 shim，因为各原生工具链导出纯 C 符号的方式不同（cgo `//export` / `#[unsafe(no_mangle)]`），而 utiny 按 SPEC-ABI-001 11.2 从大写函数名推导。

## 目录结构

```
acceptance/
├── app/                      四语言混编验收应用（被测对象）
│   ├── project.json          schema_version 2 清单，4 个模块
│   ├── include/api.h         跨语言导出面（纯 C 名）
│   └── src/
│       ├── main.c            c11/0.3 入口：驱动四级流水线并自校验
│       ├── base.c            c11/0.3 参考计算
│       ├── calc.go           go1/0.3 校验和（导出 GoChecksum）
│       ├── scale.cpp         cpp20/0.1 extern "C" 包装
│       └── fold.rs           rust2024/0.1 权重折叠
├── reference/                参考工具链基准
│   ├── go/calc_ref.go        cgo 导出 shim
│   ├── rust/fold_ref.rs      no_mangle 导出 shim
│   └── baseline.json         真实基准（脚本生成，勿手改）
├── harness/                  验收执行器（独立 workspace，零第三方依赖）
│   ├── Cargo.toml            仅依赖标准库
│   ├── src/
│   │   ├── proc.rs           带超时与 kill 的子进程执行器
│   │   ├── json.rs           JSON 解析（标准库实现）
│   │   ├── json_write.rs     JSON 序列化
│   │   ├── utiny.rs          utiny CLI 封装与输出解析
│   │   ├── env.rs            运行上下文与基准加载
│   │   ├── fixture.rs        负例夹具生成
│   │   ├── verdict.rs        判定模型
│   │   ├── report.rs         Markdown / JSON 报告
│   │   ├── cli.rs            命令行解析
│   │   └── cases/            验收用例（4 组 17 条）
│   └── tests/                14 单元测试 + 4 集成测试
├── scripts/
│   ├── build-reference.sh    生成参考基准
│   ├── build-mixed-app.sh    五语言混编构建（expat/gods/serde/fmt/click）
│   ├── measure-lang-fixtures.sh  单语言夹具测量（第一批）
│   ├── verify-second-batch.sh    第二批夹具：参考工具链编译运行验证
│   └── run-acceptance.sh     一键验收
└── reports/                  验收报告输出
```

## 快速开始

```bash
# 1. 确保被测编译器已构建
cargo build --locked --workspace

# 2. 一键验收（必要时自动生成参考基准）
bash acceptance/scripts/run-acceptance.sh

# 只跑某一组
bash acceptance/scripts/run-acceptance.sh --group security

# 3. 单独生成/刷新参考基准
bash acceptance/scripts/build-reference.sh
```

退出码：`0` 全部 PASS；`1` 存在 FAIL 或 BLOCKED；`2` 环境不可用。

## 验收用例（17 条）

| 组 | 用例 | 验证内容 |
|---|---|---|
| functional | EAC-FUN-01..03 | 参考基准有效性；VM 链路与原生链路结果均等于基准 |
| diagnostics | EAC-FUN-04..05 | 诊断 JSON 字段完整、零 Agent 信封字段；退出码语义 |
| determinism | EAC-STAB-01..05 | 重复构建、`--jobs 1/2/4/8`、暖增量、缓存全损、缓存损坏 |
| security | EAC-SEC-01..04 | 工具链缺失降级、shell 注入、私有符号不导出、清单路径穿越 |
| robustness | EAC-PERF-01 / EAC-OBS-01 / EAC-REG-01 | 性能基线采集、执行器超时自检、已知缺陷回归钉 |

## 设计约束

- **零第三方依赖**：执行器只用标准库。AGENTS.md R5 禁止未经人工批准新增依赖；一个会扰动被测工作区的验收工具本身也不可信。
- **独立 workspace**：`harness/Cargo.toml` 自带 `[workspace]`，与仓库根 workspace 隔离，根 `Cargo.toml` / `Cargo.lock` 零改动。
- **不污染仓库**：所有构建与缓存都指向临时目录（`--cache-dir`），`acceptance/app` 保持只读。
- **不虚报**：未运行的检查标 `BLOCKED`，绝不渲染成 PASS（项目宪法 C2 / R6 / AG4）。
- **遵守项目门禁**：`src/` 下每个 `.rs` ≤ 300 行，rustfmt 与 `clippy -D warnings` 全绿。

## 变异测试：证明自检不是空转

`main.c` 为每个模块定义了独立失败码。改动 Rust 权重表后重新用参考工具链构建：

```
变异 rust_fold 权重 [3,7,11] → [3,7,12]  →  退出码 14（FAIL_RUST_FOLD）
还原                                          →  退出码 0
```

这证明验收应用是真正的 Oracle，而不是恒返回 0 的空壳。

## 已知缺陷（由 EAC-REG-01 钉住）

`rust2024/0.1` 前端把**模块级 `const` 数组**的索引表达式静默求值为 `0`，且不产生任何诊断：

```rust
const WEIGHTS: [i64; 3] = [3, 7, 11];
value + WEIGHTS[0]   // 静默得到 value，而非 value + 3
```

局部 `let` 数组则正确。这是**静默错误代码**——编译器最严重的一类缺陷。应用里的 `fold.rs` 因此改用局部数组，EAC-REG-01 保留夹具持续检测它；前端修复后该用例会转为 PASS。

## 报告

每次运行产出两份报告：

- `reports/acceptance-<时间戳>.md` —— 人读，含通过标准、实测结果、证据
- `reports/acceptance-<时间戳>.json` —— 机读，含基线 commit、计数、逐条判定

报告中的 `baseline_commit` 记录被测仓库的 HEAD，可复现。

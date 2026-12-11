<!-- SuperProject template v0.1.0 -->
# UTinyCompiler 企业级生产验收方案（草案）

- 状态：**草案，待用户批准**。本文件是验收计划，**不是验收结果**。
- 编制日期：2026-12-11
- 证据来源：2026-12-11 本机实测（macOS arm64）+ 仓库既有文档
- 依据：[项目宪法](../constitution.md) C3 / C4 / C5 / C10 · [AGENTS.md](../../AGENTS.md) R1–R8 · [SPEC-NATIVE-001](../specs/SPEC-NATIVE-001.md) · [SPEC-ABI-001](../specs/SPEC-ABI-001-utiny-abi-v1.md)

本文件中「当前状态」一列记录 2026-12-11 的事实，**不构成通过判定**。未实际运行的命令一律标 `UNKNOWN` 或 `缺失`，不得写成通过（C2 / R6 / AG4）。

---

## 一、适用范围与基线

### 1.1 基线锁定规则

用户 2026-12-11 裁决：**当前开发尚未完成，开发完成后合并到主分支**。因此本方案不绑定具体 SHA，基线按以下规则在验收启动时确定：

| 项 | 规则 |
|---|---|
| 基线 commit | 验收启动时 `main` 的 HEAD SHA，写入验收报告首行并打 tag `acceptance-base-<YYYY-MM-DD>` |
| 工作树 | 必须 `git status --short` 仅含允许的未跟踪项；存在已修改文件则不启动 |
| 工具链 | 记录 `rustc --version`、`cargo --version`、`clang --version`、`ld --version` 完整输出 |
| 宿主 | 记录 OS、架构、内核版本 |
| 依赖锁 | `git diff HEAD -- Cargo.toml Cargo.lock` 必须为空（R5） |

### 1.2 基线差异提示（2026-12-11 实测）

`main`（`b9b9546`，2026-12-07）落后开发分支 198 个提交，**不含** `crates/utiny-query`、`crates/utiny-backend/src/driver/process.rs`、`tests/abi_mixed_go_c.rs`。本方案中涉及 ABI 混编、Query 增量、原生工具链驱动的用例，**只能在合流后的 `main` 上执行**。在合流前执行将得到无意义的「缺失」结果。

---

## 二、前置阻断项（必须先关闭，否则验收无法定义通过标准）

| ID | 阻断项 | 现状（2026-12-11） | 用户裁决 | 关闭条件 |
|---|---|---|---|---|
| PRE-01 | U23：`--safety-checks off` 故障运算语义 | `c11-emit` 给确定回退值；`llvm-ir` 在 `-O2` 下 SIGTRAP（退出码 133）。跨后端不一致且无规格 | **跨后端一致 + 回退值入规格** | `SPEC-NATIVE-001` 增补回退值定义；`llvm-ir` 修复至与 `c11-emit` 一致；三方差分用例覆盖故障运算 |
| PRE-02 | 基线未冻结 | `main` 落后 198 提交；工作树有并行改动 | 开发完成后合流再锁 | `main` HEAD 锁定并打 tag |
| PRE-03 | MSRV 声明与事实不一致 | `Cargo.toml` 写 `rust-version = "1.85"`，但 U24 已裁决不再实测 1.85 | 未裁决 | 二选一：实测 1.85 通过，**或**把 `rust-version` 改为实际验证过的最低版本 |
| PRE-04 | 目标平台未闭合 | `SUPPORTED_TARGET_TRIPLES` 含 `x86_64-unknown-linux-gnu`，但该目标无同深度实跑（U19） | 未裁决 | 补 x86_64 Linux 实跑，**或**从支持列表移除该 triple |

---

## 三、推荐验收应用

### 3.1 选择

**「跨语言 SDK 的单一原生交付物」**：C11 入口模块 + Go / Rust / C++ 三个功能模块，经 `utiny.abi.v1` 混编，交付 `libX.a` 静态库与 `X` 可执行文件。

### 3.2 选择理由

这是唯一同时压穿全部五道发布门（C10）的路径：

| 能力层 | 单语言应用 | 纯库交付 | 本方案 |
|---|---|---|---|
| 前端 SPI（多语言） | 部分 | 部分 | 4 种语言 |
| SSA LIR 中端 | 覆盖 | 覆盖 | 覆盖 |
| 双后端（`llvm-ir` / `c11-emit`） | 覆盖 | 覆盖 | 覆盖 |
| **跨语言 ABI 布局 / 调用约定 / 符号可见性** | **不覆盖** | 部分 | **覆盖** |
| 增量与并行等价 | 覆盖 | 覆盖 | 覆盖 |
| 诊断质量 | 覆盖 | 覆盖 | 覆盖 |
| `--miri` / `--explore-concurrency` | 覆盖 | 部分 | 覆盖 |
| 原生产物独立运行 | 覆盖 | **不覆盖** | 覆盖 |

ABI 混编是本项目最独特也最脆弱的能力（U25–U35 共 11 项 UNKNOWN 集中在 ABI 域），单语言应用会完全跳过它。

### 3.3 必须实现的核心功能

- 仅显式 C 名可导出（SPEC-ABI-001 硬约束）；小写 Go 函数不得导出，链接期必须失败
- 跨边界结构体按值传递，覆盖小聚合体强制转换与 over-aligned 布局
- **不得触碰 ABI 禁区**：`long double`（U25）、`TaggedEnum`（U26）、大端位域（U27）、变参越界（U28）、TLS/weak/ifunc（U31）
- 三方差分：`VM(Oracle) == Native(-O0) == Native(-O2)`
- `--deny-warnings` 下零 error 零 warning
- 产物脱离 `utiny` 独立运行，不依赖任何 `utiny` 运行时进程

---

## 四、阶段划分

用户 2026-12-11 裁决：**两者都要，分两阶段**。

| 阶段 | 目标 | 产出 | 退出条件 |
|---|---|---|---|
| **阶段一** | 找差距 | P0 补齐清单 + 各项实测基线数字 | 四项 P0 全部关闭；所有 UNKNOWN 转为实测值或显式排除 |
| **阶段二** | 正式判定 | 企业级验收报告（逐条通过 / 不通过） | 全部 EAC 条目有明确判定，无「待定」 |

阶段一未达退出条件时，**不得进入阶段二** —— 在已知阻断项未关闭时做通过判定，结论不可信。

---

## 五、验收用例清单

当前状态图例：`已实测` = 2026-12-11 本机跑通；`缺失` = 代码中不存在该能力；`UNKNOWN` = 能力存在但无实测数据；`待补` = 需在阶段一建设。

### A. 功能正确性（承接 R8 五道发布门）

| ID | 验证内容 | 验证方法 | 通过标准 | 当前状态 |
|---|---|---|---|---|
| EAC-FUN-01 | 五道发布门 | `cargo test --locked --workspace --test compiler_oracle --test rustc_diagnostics_parity --test frontend_spi_contract --test incremental_parity` | 全部 passed，0 failed | 已实测（部分门） |
| EAC-FUN-02 | 三方差分 | `cargo test --locked --workspace --test backend_p2_4_c11_differential` | `VM == Native(-O0) == Native(-O2)` 逐字节等价，含 PRE-01 故障运算用例 | 待补（PRE-01 未关闭） |
| EAC-FUN-03 | 混编工程 | `--root examples/abi-c-go` / `abi-cpp-c` / `abi-rust-c` 全链路 | 三组均 `check→build→run` 通过，原生二进制独立运行退出码符合预期 | 已实测（c-go） |
| EAC-FUN-04 | 12 profile 到 SSA LIR | `cargo test --locked --workspace --test phase2_exit_matrix` | 12/12 到达 `verify_lir_ssa`，无 `#[ignore]` | UNKNOWN |
| EAC-FUN-05 | `--explain` 覆盖 | 遍历全部诊断码执行 `utiny --explain CODE` | 100% 有解释（`TEST-ABI-EXPLAIN` 当前为 TODO） | 待补 |

### B. 稳定性

| ID | 验证内容 | 验证方法 | 通过标准 | 当前状态 |
|---|---|---|---|---|
| EAC-STAB-01 | 重复构建确定性 | 同一输入连续构建 1000 次，比对 `artifact_digest` | 1000/1000 完全一致 | UNKNOWN |
| EAC-STAB-02 | 缓存损坏恢复 | 随机损坏 `.utiny/cache` 内文件后重建 | 按 miss 或保守重算，**绝不产出错误产物** | UNKNOWN |
| EAC-STAB-03 | 进程中断安全 | 构建中随机 `kill -9`，随后重建 | 缓存状态可恢复，无半成品产物被发布 | UNKNOWN |
| EAC-STAB-04 | 长时间运行 | 10× 规模项目循环构建 200 轮 | 内存占用无单调增长；无 panic | UNKNOWN |

### C. 性能（当前无任何基准设施）

| ID | 验证内容 | 验证方法 | 通过标准 | 当前状态 |
|---|---|---|---|---|
| EAC-PERF-01 | 冷编译耗时 | 固定夹具清缓存后计时 | 先采集基线；阶段二据基线定 SLO | UNKNOWN（无 criterion/divan） |
| EAC-PERF-02 | 暖增量耗时 | 单文件改动后重建计时 | Early Cutoff 命中；耗时 ≤ 冷编译 20% | UNKNOWN |
| EAC-PERF-03 | 并行加速比 | `--jobs 1/2/4/8` 计时（U10） | `--jobs 8` ≥ `jobs 1` 的 3× 加速；且字节等价 | UNKNOWN |
| EAC-PERF-04 | 运行时吞吐 | 原生产物 vs `clang -O2` / `go build`（U20） | 不劣于参考编译器 2× | UNKNOWN |
| EAC-PERF-05 | 产物体积 | 同源程序产物大小对比 | 不超过参考编译器 1.5× | UNKNOWN |

### D. 安全

| ID | 验证内容 | 验证方法 | 通过标准 | 当前状态 |
|---|---|---|---|---|
| EAC-SEC-01 | **外部进程超时** | 注入挂死的假 `clang`，验证构建被中断 | 超时 ≤ 60s 且子进程被 kill，无孤儿进程 | **缺失（P0）** |
| EAC-SEC-02 | **模糊测试** | 对 12 个 profile 的解析器与 manifest 解析做 72h fuzz | 零 panic、零 OOM、零死循环、零未捕获异常 | **缺失（P0）** |
| EAC-SEC-03 | 工具链路径不注入 | 恶意 `--cc` / `--linker` / `-L` / `-l` 参数 | 无 shell 参与；路径作为单一 argv 传递（现有 `process.rs` 测试已覆盖空格路径） | 已实测（基础） |
| EAC-SEC-04 | **依赖审计与 SBOM** | `cargo deny check` + 生成 SBOM | 零高危漏洞；SBOM 可发布 | **缺失（P0）**（CI 显式标 N/A） |
| EAC-SEC-05 | manifest 路径穿越 | `--root` / `--manifest` 指向仓库外、符号链接、`..` | 拒绝或安全处理，不读写工作区外路径 | UNKNOWN |

### E. 权限

| ID | 验证内容 | 验证方法 | 通过标准 | 当前状态 |
|---|---|---|---|---|
| EAC-PRIV-01 | 无网络访问 | 构建全程在无网络命名空间执行 | 零网络连接尝试 | UNKNOWN |
| EAC-PRIV-02 | 无宿主系统调用泄露 | 虚拟标准库确定性检查 | 零宿主 syscall 泄露；stdout/stderr 缓冲确定 | UNKNOWN |
| EAC-PRIV-03 | 写入边界 | 监控构建期文件系统写入 | 仅写 `--out` 与 `--cache-dir` | UNKNOWN |
| EAC-PRIV-04 | 不读凭证 | 构建期监控对 `$HOME` 下 `.ssh` / `.aws` / `.env` 的访问 | 零访问 | UNKNOWN |

### F. 审计

| ID | 验证内容 | 验证方法 | 通过标准 | 当前状态 |
|---|---|---|---|---|
| EAC-AUD-01 | 快照—产物双向追溯 | 由 `artifact_digest` 反查 `snapshot_id` 与源码 | 可完整回溯到不可变源码快照（C4） | 已实测（基础） |
| EAC-AUD-02 | 诊断契约 | `--error-format json` 输出过 `diagnostic-json.schema.json` | 100% 通过；零 Agent 信封字段 | 已实测（基础） |
| EAC-AUD-03 | 退出码语义 | 遍历错误 / 警告 / 用法错误 / IO 错误 | 退出码稳定且成表；`--error-format json` 下用法错误也输出 JSON | 部分（用法错误仍输出纯文本） |

### G. 可观测性

| ID | 验证内容 | 验证方法 | 通过标准 | 当前状态 |
|---|---|---|---|---|
| EAC-OBS-01 | 结构化构建事件 | 需新增 `--timings` 或结构化构建事件输出 | 每阶段耗时、每模块耗时可机读 | **缺失**（无 tracing/metrics 依赖） |
| EAC-OBS-02 | 失败可定位 | 注入各阶段失败 | 诊断含阶段、模块、文件、行列、字节偏移 | 已实测（编译期） |
| EAC-OBS-03 | panic 兜底 | 遍历异常路径 | 786 处 `unwrap/expect` 不导致进程崩溃或静默产出错误产物 | UNKNOWN |

### H. 扩展性

| ID | 验证内容 | 验证方法 | 通过标准 | 当前状态 |
|---|---|---|---|---|
| EAC-EXT-01 | 第 13 个 profile 接入 | 按 SPEC-SPI-001 实现一个最小新语言前端 | 零侵入：不改 `utiny-driver` / `utiny-cli` / `utiny-backend` / `utiny-lir` | UNKNOWN |
| EAC-EXT-02 | 规模曲线 | 1× / 10× / 100× 项目规模 | 时间与内存增长不超线性 | UNKNOWN |
| EAC-EXT-03 | SPI 向后兼容 | 既有 12 profile 全量回归 | 100% 零回归 | 已实测（基线机制存在） |

### I. 容灾

| ID | 验证内容 | 验证方法 | 通过标准 | 当前状态 |
|---|---|---|---|---|
| EAC-DR-01 | 缓存全损 | 删除整个 `--cache-dir` 后构建 | 退化为全量构建，结果与 `--full` 字节等价 | UNKNOWN |
| EAC-DR-02 | 版本不兼容 | 用旧版本缓存喂新版本 | 按 miss 处理，不读旧数据 | UNKNOWN |
| EAC-DR-03 | 并发读缓存 | 多进程同时读同一缓存 | 无损坏、无错误产物 | UNKNOWN |
| EAC-DR-04 | 工具链缺失降级 | 移除 `clang` / `ld` | 报 `E-NATIVE-TOOLCHAIN-NOT-FOUND`，不崩溃、不产出半成品 | 已实测（`ensure_spawnable`） |

### J. 运维

| ID | 验证内容 | 验证方法 | 通过标准 | 当前状态 |
|---|---|---|---|---|
| EAC-OPS-01 | 离线可复现 | 断网容器内全链路构建 | 与联网环境产物字节等价 | 部分（`Dockerfile.verify` 存在，本机无 docker） |
| EAC-OPS-02 | 容器门禁 | `bash scripts/verify-container.sh` | 全链 exit 0 | UNKNOWN（T17 受阻） |
| EAC-OPS-03 | 多平台矩阵 | darwin-arm64 / linux-x86_64 / linux-aarch64 / wasm32 | 四平台均通过核心门禁 | 部分（x86_64 Linux 未跑） |
| EAC-OPS-04 | MSRV 一致性 | `cargo +<MSRV> build --locked --workspace` | 声明版本可构建 | **阻断**（PRE-03） |

---

## 六、阶段一 P0 补齐清单

按用户 2026-12-11 裁决，阶段一需关闭以下四项：

| 优先级 | 项 | 关联用例 | 约束 |
|---|---|---|---|
| P0-1 | 外部进程超时与 kill | EAC-SEC-01 | `utiny-backend` 无 `timeout` / `Duration` / `kill`；实现不得引入新第三方依赖（R5） |
| P0-2 | 模糊测试 | EAC-SEC-02 | `cargo-fuzz` 属新增第三方依赖，**须经用户书面批准**（R5 / C7） |
| P0-3 | 依赖审计与 SBOM | EAC-SEC-04 | `cargo-deny` 同属新增依赖，**须经用户书面批准** |
| P0-4 | 性能基线实测 | EAC-PERF-01…05 | `criterion` / `divan` 属新增依赖；**或**用 `std::time::Instant` 自建零依赖基准 |

> **R5 提示**：P0-2 / P0-3 / P0-4 的常规工具均需新增第三方 Cargo 依赖，与 C6 / C7「未经人工书面批准不得新增第三方依赖」冲突。替代路径是零依赖自建（项目已有 `tests/v03_m6_large_stress.rs` 用 `std::time::Instant` 的先例）。**依赖策略须由用户裁决。**

---

## 七、缺失材料与假设

### 7.1 缺失材料

| 缺失项 | 影响 | 来源 |
|---|---|---|
| 真实用户与使用场景证据 | 无法定义「生产」的真实负载特征 | U1 / U2 / U9 全 UNKNOWN |
| 生产部署形态定义 | 无法确定运维验收范围 | 仓库无相关文档 |
| 性能 SLO | EAC-PERF 无法在阶段二定通过阈值 | 仓库无 SLO 定义 |
| 合规要求（等保 / ISO / 供应链法规） | 安全与审计验收范围不确定 | 仓库无相关文档 |
| x86_64 Linux 实测 | EAC-OPS-03 无法闭合 | U19 |
| 依赖引入策略裁决 | P0-2 / P0-3 / P0-4 实现路径不确定 | R5 / C6 / C7 |

### 7.2 合理假设

以下为编制本方案时采用的假设，**未经用户确认**：

1. 交付形态为 CLI + 库，不含网络服务 —— 依据 C3 显式排除网络服务
2. 目标平台以 Linux x86_64 为主 —— 依据 `SUPPORTED_TARGET_TRIPLES` 声明
3. 验收在合流后的 `main` 上执行 —— 依据用户 2026-12-11 裁决
4. 「企业级生产」指可进入 CI 流水线并稳定服务团队构建，**不**指编译器本身作为在线服务

---

## 八、证据留存要求

每条 EAC 用例执行后须留存：

- 完整命令（含工作目录与参数）
- 完整 stdout / stderr
- 退出码
- 宿主与工具链版本
- 基线 commit SHA
- 执行时间戳

证据文件置于 `docs/acceptance/evidence/enterprise-<YYYY-MM-DD>/`，命名与用例 ID 对应。**未留存证据的条目不得判定为通过**（C2 / R6 / AG4）。

<!-- SuperProject template v0.1.0 -->
# 实例记录（INSTANCE.md）— 活体状态首页

本文件是项目的活体状态首页：只保留当前版本与各阶段状态、Gate 审批表、现行生效规格索引、活跃约束与 UNKNOWN 链接，章节号唯一。完整历史验收流水已归档至 [instance-ledger-2026-12.md](../archive/instance-ledger-2026-12.md)；宪法 v0.1 已于 2026-12-26 无损归档至 [constitution-v0.1-2026-12.md](../archive/constitution-v0.1-2026-12.md)。

- PROJECT_CODE: SuperProject | PROJECT_NAME: UTinyCompiler
- INPUT_SOURCE: 现有项目一句话初始化指令 + 只读探测 | GEN_DATE: 2026-12-01T07:41:54Z

## 一、当前版本与各阶段状态

| 阶段 | 范围 | 状态 | 证据锚点 |
|---|---|---|---|
| 0.1–0.2 | C0/Go0 双语言编译器、类型系统 v2（M1–M6） | 已归档（v2.0 退役） | 归档件第 2–11 节 |
| 0.3–0.7 | 工程化升级、严格静态检查、C23/Go 1.27、三语言扩展 | 已归档（v2.0 退役） | 归档件第 12–23 节 |
| 0.8 Phase 1–2 | llvm-ir/DWARF、SSA LIR、c11-emit、九 crate 拆分（ADR-019/020/021） | 已归档（v2.0 退役） | 归档件第 21–40 节 |
| Phase 3 | SPEC-ABI-001（utiny.abi.v1）draft.27、混编引擎与 manifest v2 | 已闭（v2.0 保留演进） | 归档件第 41 节 |
| Phase 4–5 | utiny-query、`--miri`、并发探索、wasm32 ABI | 已归档（v2.0 重建/退役） | `docs/acceptance/evidence/` |
| 旅程阶段 6 | AI 友好化 DAG（T14–T16 已闭；T17 受阻无 docker） | 已由 v2.0 接管 | `docs/tasks/tasks.md` |
| **v2.0 重构** | **Wave 0 治理 / Wave 1 VM 退场 / Wave 2 狭腰 / Wave 3 路线 A** | **Wave 0–3（Track 3A 8/8 C 语料 + Track 3B 方案 Alpha 3B.0–3B.5 + P2）全部合入 main（`460947f`）** | [SPEC-V2-REBUILD](../specs/SPEC-V2-REBUILD.md) |

现行分支：`main`（Wave 8（`8A → 8B/8B-fix → 8C → 8D/8D-fix`）已通过 0 P0/0 P1 终审并 fast-forward 合入 `main`；基线 `0a371ee` 已合入 Wave 6–7：`137` suites / `1,050` passed、`88.09%`/`88.83%`、`SRC_FILES=132`）。Wave 8（`8A → 8B/8B-fix → 8C → 8D/8D-fix`）实测：8A（拆分 `verify/`、`lower/stmt/`，注入 `probe_cache_dir_with` 根除 `TMPDIR` 竞态，棘轮收紧 `<=2,750`）；8B/8B-fix（`FileId`/`CSpan`/`Arc<PpLocation>`/`CToken` 瘦身/FxHash 缓存与 `ScopeStack`、`Linux` 24-TU `-O2` `183,232 B` `w=4 8.992s` `1.51x` vs 5B）；8C（`InlinePass`+`LicmPass`+`CsePass` GVN 增强，`inst.rs=33/35`，`serde+anyhow` 隔离 `28,375→10,952` `delta=17,423`）；8D/8D-fix（仓外 `zlib v1.3.1` `51b7f2ab` + `libuv` ARM64 `BYTE_IDENTICAL`、`8/8` C 语料、`serde_json 1.0.157` `debug`/`--release` `BYTE_IDENTICAL` `697 B` 隔离 `47,701→13,296` `delta=34,405`，加固内联汇编/`SimdVector` 边界、`linker.rs` 双向 rank 与 `cov_08`）：`SRC_FILES=142≤150`、`abi.rs=2,727≤2,750`、`crates/*/src=102,616 LOC`、`intrinsics.rs=2,456≤2,500`、零 `use super::*;`、零 `*_fn.rs`、`rustup default = stable 1.100.0`、`139` suites / **`1,076` passed** / `0` failed / `0` ignored、**`6/6` ARM64**、**`22/22` nightly 插件（`0` warning）**、`llvm-cov` **`89.02%`**（LH/LF `66,510/74,710`，DA **`89.75%`** `66,127/73,677`，`/tmp/utiny-w8d-fix-lcov.info`）。

## 二、Gate 审批表（G1–G5.5 原编号不重排，新增 G0-v2）

| Gate | 产出 | 状态 | 确认人 | 确认时间 |
|---|---|---|---|---|
| G1 | ../research/ 调研摘要、四层记录、竞品证据矩阵、UNKNOWN 清单 | 已确认 | 用户 | 2026-12-01 |
| G1.5 | `../product/` 十份产出（定位 / 战略 / PRD / 指标树 / GTM / README） | 已确认 | 用户 | 2026-12-01 |
| G2 | .../specs/constitution.md + ../specs/ 规格树（v0.1，已归档） | 已确认 | 用户 | 2026-12-01 |
| G3 | ../architecture/plan.md（技术方案 / 依赖方向 / 限界上下文） | 已确认 | 用户 | 2026-12-01 |
| G3.5 | `../design/` 七份产出 + 可追溯矩阵 | 已确认 | 用户 | 2026-12-01 |
| G4 | ../tasks/tasks.md + AGENTS.md + 工具适配 + validation-matrix + 背诵测试 | 已确认 | 用户 | 2026-12-01 |
| G5 | CI + Hooks + pre-commit + lint / 静态分析 / 测试 / 覆盖率阈值 | 已确认 | 用户 | 2026-12-01 |
| G5.5 | `../coding/` 九份产出 + 运行时技能挂载 | 已确认 | 用户 | 2026-12-01 |
| G0-v2 | 宪法 v2.0 + `AGENTS.md` v2.0 + `SPEC-V2-REBUILD` + 路线 A + 废除 300 行门禁 | 已确认 | 用户 | 2026-12-26 |

各 Gate 按用户确认结果推进。G5.5 与 G0-v2 已确认后按 v2.0 波次顺序推进（C9），业务代码仍须遵守规格、TDD 与门禁；未实际运行的命令不得写成通过。

### R5 依赖批准记录（2026-12-26，G0-v2 预批）

- **Wave 2 已落盘（Task 2.1 / 2.3 / 2.4）**：`blake3 = "1.8"`（`std`, `pure`，`utiny-base`/`utiny-db`）、`salsa = "=0.28.2"`（`utiny-db`）、`object = "0.41"`（`read_core`/`write_std`/`archive`/`elf`/`macho`，`utiny-backend-llvm`）、`clap = "4.6"`（`std`/`derive`/`help`/`usage`/`error-context`，`utiny-cli`）已写入 `Cargo.toml`/`Cargo.lock`。
- **Wave 3（R5 内部依赖清理，零第三方 `Cargo.lock` 变更）**：已删除 `utiny-frontend-{rust,python,cpp,cpreproc,go}`、`utiny-stdlib`、`utiny-backend`，接入 `utiny-bridge-{rust,python,cpp,go}` 与 `utiny-backend-llvm`；较 `7fc9099` 零第三方依赖变更。
- **Wave 3（可选已批准，默认暂缓）**：`cranelift-codegen` + `cranelift-object`（视 Wave 3 Debug `-O0` 测速决定是否启用）。
- 历史批准（2026-12-14 `c11-native/0.5` 内联汇编 profile 见 `docs/acceptance/kernel-l2-tree-report.md` 与 `tests/c11_native_asm.rs`；2026-12-13 FIX-01..11 / R2-01..02 见[归档账本](../archive/instance-ledger-2026-12.md)第四十二、四十三节）。

## 三、现行生效规格索引

| Spec | 状态 | 范围 |
|---|---|---|
| [SPEC-V2-REBUILD](../specs/SPEC-V2-REBUILD.md) | **已批准（2026-12-26，G0-v2）** | Wave 0–3 激进重构与路线 A 6 大标杆攻坚规格 |
| [SPEC-V2-WAVE4](../specs/SPEC-V2-WAVE4.md) | **已批准（2026-12-28；4A/4D/4B/4C 已合入 main）** | Wave 4（`4A → 4D → 4B → 4C`）质量闭环、C11 减法、ABI/VLA 与桥接进阶 |
| [SPEC-V2-WAVE5](../specs/SPEC-V2-WAVE5.md) | **已批准（2026-12-29；5A/5D/5E/5B/5C 已合入 main）** | Wave 5 语义防线、最后单体拆分、SSA Pass、性能、`aarch64` QEMU 与外部 Rust Cross-LTO |
| [SPEC-V2-WAVE6](../specs/SPEC-V2-WAVE6.md) | **已批准（2026-12-29；6C/6A/6B/6D + P2 已通过 0 P0/0 P1 终审并合入 main）** | Wave 6 `emit/` 拆分、预处理提速、SROA/Mem2Reg/CFG、`aarch64` 直出、`serde_derive` 与 Go 多包 |
| [SPEC-V2-WAVE7](../specs/SPEC-V2-WAVE7.md) | **已批准（2026-12-30；7A/7B/7C/7D + P2 已通过 0 P0/0 P1 终审并合入 main）** | Wave 7 领域拆分、`OpaqueBuiltin`、SROA/InstCombine/CSE、88%+ 覆盖率、ARM64 `expat`/C++、`verify`/`emit` 优化与 7/7 语料 |
| [SPEC-V2-WAVE8](../specs/SPEC-V2-WAVE8.md) | **已批准（2026-12-30；8A/8B/8B-fix/8C/8D/8D-fix 已通过 0 P0/0 P1 终审并 fast-forward 合入 main）** | Wave 8 无损拆分/2,750 棘轮、C11 Tier 1–3 提速、Inline/LICM/GVN、`libuv`/`zlib` ARM64、`serde_json` 与 89.02% 覆盖率 |
| [SPEC-ABI-001](../specs/SPEC-ABI-001-utiny-abi-v1.md) | **活规格 draft.27（M0 已批准 2026-12-09）** | `utiny.abi.v1` 跨语言 ABI：布局、调用约定、符号可见性、链接期校验与混编工程 |

完整索引与已废弃 v0.1–v0.7/VM 时代规格（`SPEC-IR-001`..`SPEC-NATIVE-001`，2026-12-26 标 `DEPRECATED (v2.0)`）见 [docs/specs/README.md](../specs/README.md)；更早废弃规格见 `docs/specs/deprecated/`。

## 四、活跃约束

- **技术栈与边界**（v2.0 C3/C6）：Rust 2024、最低 1.85、单机 CLI + 同进程 Rust 库、无网络服务；零 VM、零内置解释器、零 MCP/Agent 协议、零虚假标准库、零入库第三方源码。
- **质量档位**（v2.0 C7）：production、严格 TDD、规格先行、工作区总行覆盖率 ≥80%（`cargo llvm-cov --fail-under-lines 80`）；AI 不得擅改 `Cargo.toml`/`Cargo.lock`（R5）。
- **模块内聚**（v2.0 C7/C11）：2026-12-26（G0-v2）废除 300 行机械切文件门禁（`TEST-LAYOUT-05/07`）；改由 DDD 依赖方向白名单、零循环、`clippy::cognitive_complexity` 与 `use super::*; < 5%` 棘轮守护（Task 0.2 落地）。
- **ABI 三决策**（M0 全取 A，2026-12-09）：宿主 `clang` 为布局/调用约定唯一事实源；校验器为 `utiny-driver` 子模块、清单 `schema_version: 2`；仅显式 C 名可导出。
- **冲突裁决序**：用户本轮确认 > 探测事实 > 上游沉淀 > 书单原则 > 模板默认值；无法裁决时单独询问用户，不静默选择。
- **书单矩阵与上游**：225 本书单启用状态见归档件第五节；`UPSTREAM_STATUS: MERGED`（2026-12-01，[合并记录](../upstream/merge-notes.md)）。

## 五、仓外语料冒烟、UNKNOWN 与待办（2026-12-30）

- **Wave 3A 8/8 C 语料全量差分（`f702a0b`）+ Wave 8D 回归（release `utiny` vs `clang 18.1.3`）**：
  - 8D `v2-native-corpus.sh` 全量复跑（新增 `zlib v1.3.1` `51b7f2ab`）：`cjson`、`lz4`、`xxhash`、`expat`、`libuv`、`musl`、`busybox`、`zlib` **`8/8 PASS`**（`/tmp/utiny-w8d-corpus.log`）。
  - `musl v1.2.5`：`f702a0b` 全量 `1,315/1,315` C TUs + 30 asm（`10/10` 子系统 `BYTE_IDENTICAL`）；8B `clean-merge N=250` `-O0` `367,400 B`（`j=1` `2.437s–2.513s` / `j=4` `1.278s–1.285s`）。
  - `BusyBox 1_36_1`：`f702a0b` 全量 `568/568` C TUs + 5 asm（`29/29` applets `BYTE_IDENTICAL`）；8D `libbb/xfuncs.c` `rc=0` ELF64 `.o`。
  - `Linux v6.6.70`（`tinyconfig`）：`f702a0b` 全量 `579/579` + `9/9` `-fPIE`、`objtool 578/578`（`failed=0`）、`bzImage_utiny` QEMU `UTINY_LINUX_BOOT_OK`；8B-fix 24-TU `-O2` `183,232 B`（`w=1 36.195s 1.45x` / `w=4 8.992s 1.51x` vs 5B），8C `183,544 B`（`w=1 35.598s` / `w=4 9.390s`）。
- **四语言薄桥接 + ARM64 扩展（Wave 8D/8D-fix）**：Rust（nightly `rustc_codegen_utiny` **`22/22` PASS / `0` warning**，含仓外 `serde 1.0.230`/`serde_derive`+`anyhow 1.0.105` `773 B` 隔离 `28,375→10,952` `delta=17,423`，及 **`serde_json 1.0.157`** `debug`/`--release` `BYTE_IDENTICAL` `697 B` 隔离 `47,701→13,296` `delta=34,405` 及 LLVM-18 Cross-LTO）；Python（`FastAPI` 6/6）；C++（`fmt`/`nlohmann/json`、`ABI-CC-10`、7C 结构化 ABI 键）；Go（`c-archive`、`--lto` fail-closed、多包 `BYTE_IDENTICAL`）；C11 ARM64 `qemu-aarch64-static` **`6/6 PASS`**（`exe`/`cdylib`/`cjson`/`lz4`/`xxhash`/`expat` `1,379 B`/混合 C11+C++20 `80 B`/`libuv` `268 B`/`zlib v1.3.1` `1,080 B` 均 **`BYTE_IDENTICAL`**）；`fetch-corpus.sh` 锁定 `linux v6.6.70` 与 `zlib v1.3.1`。
- **待办与 UNKNOWN**：Wave 8（`8A → 8B/8B-fix → 8C → 8D/8D-fix`）已通过 0 P0/0 P1 终审并 fast-forward 合入 `main`（详见 [SPEC-V2-WAVE8](../specs/SPEC-V2-WAVE8.md)）；`cranelift-codegen`/`cranelift-object` 暂不引入（见 [SPEC-V2-WAVE4](../specs/SPEC-V2-WAVE4.md) §7）；`cargo-llvm-cov` **`89.02%`**（LH/LF `66,510/74,710`，DA **`89.75%`** `66,127/73,677`，`/tmp/utiny-w8d-fix-lcov.info`）；`139` suites / `1,076` passed / `0` failed / `0` ignored；`SRC_FILES=142≤150`、`abi.rs=2,727≤2,750`、`crates/*/src=102,616 LOC`、`rustup default = stable 1.100.0`；GitHub Actions runner 受账户账单锁定阻塞（`run 52406177021`）；历史 UNKNOWN 见 [unknowns.md](../research/unknowns.md)（U6/U7–U9/U24/U25–U35）及 T17（无 docker）。
- 任何未实际运行的命令、测试与发布证据一律保持 `UNKNOWN` 或待验证表述，不得写成通过。

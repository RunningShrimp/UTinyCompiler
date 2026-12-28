<!-- SuperProject template v0.1.0 -->
# 实例记录（INSTANCE.md）— 活体状态首页

本文件是项目的活体状态首页：只保留当前版本与各阶段状态、Gate 审批表、现行生效规格索引、活跃约束与 UNKNOWN 链接，章节号唯一。完整历史验收流水已归档至 [instance-ledger-2026-12.md](../archive/instance-ledger-2026-12.md)；宪法 v0.1 已于 2026-12-26 无损归档至 [constitution-v0.1-2026-12.md](../archive/constitution-v0.1-2026-12.md)。

- PROJECT_CODE: SuperProject
- PROJECT_NAME: UTinyCompiler
- INPUT_SOURCE: 现有项目一句话初始化指令 + 只读探测
- GEN_DATE: 2026-12-01T07:41:54Z

## 一、当前版本与各阶段状态

| 阶段 | 范围 | 状态 | 证据锚点 |
|---|---|---|---|
| 0.1–0.2 | C0/Go0 双语言编译器、类型系统 v2（M1–M6） | 已归档（v2.0 退役） | 归档件第 2–11 节 |
| 0.3–0.7 | 工程化升级、严格静态检查、C23/Go 1.27、三语言扩展 | 已归档（v2.0 退役） | 归档件第 12–23 节 |
| 0.8 Phase 1–2 | llvm-ir/DWARF、SSA LIR、c11-emit、九 crate 拆分（ADR-019/020/021） | 已归档（v2.0 退役） | 归档件第 21–40 节 |
| Phase 3 | SPEC-ABI-001（utiny.abi.v1）draft.27、混编引擎与 manifest v2 | 已闭（v2.0 保留演进） | 归档件第 41 节 |
| Phase 4–5 | utiny-query、`--miri`、并发探索、wasm32 ABI | 已归档（v2.0 重建/退役） | `docs/acceptance/evidence/` |
| 旅程阶段 6 | AI 友好化 DAG（T14–T16 已闭；T17 受阻无 docker） | 已由 v2.0 接管 | `docs/tasks/tasks.md` |
| **v2.0 重构** | **Wave 0 治理 / Wave 1 VM 退场 / Wave 2 狭腰 / Wave 3 路线 A** | **Wave 0–2 及 C 主干已合入 main（`7675166`）；Track 3A.1–3A.4 + M4-P1 验证通过（`feat/v2-wave3-p1-corpus` @ `f702a0b`）** | [SPEC-V2-REBUILD](../specs/SPEC-V2-REBUILD.md) |

现行分支：`feat/v2-wave3-p1-corpus`（基于 `origin/main` = `7675166`；Track 3A.1–3A.4 + M4-P1 已于 `f702a0b` 验证）。2026-12-28 实测：`preproc` + `c_v2` → SSA IR v3（`SSA_INST_VARIANT_COUNT = 33 ≤ 35`）+ `utiny-db` + `utiny-backend-llvm` 主干完整通过，`SRC_FILES = 147 ≤ 150`；全量测试 `148` targets、`1,087` passed / `0` failed，`fmt`/`clippy -D warnings`/`self-check.sh` 全绿，独立对抗复审 `PASS WITH NOTES`（`0 P0 / 0 P1`）。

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
- **Wave 3（R5 内部依赖清理，零第三方 `Cargo.lock` 变更）**：`utiny-frontend-c` 移除 `utiny-frontend-cpreproc`/`utiny-stdlib`，`utiny-frontend-cpreproc` 移除 `utiny-stdlib`，`utiny-driver` 接入 `utiny-backend-llvm`。
- **Wave 3（可选已批准，默认暂缓）**：`cranelift-codegen` + `cranelift-object`（视 Wave 3 Debug `-O0` 测速决定是否启用）。
- 历史批准（2026-12-14 `c11-native/0.5` 内联汇编 profile 见 `docs/acceptance/kernel-l2-tree-report.md` 与 `tests/c11_native_asm.rs`；2026-12-13 FIX-01..11 / R2-01..02 见[归档账本](../archive/instance-ledger-2026-12.md)第四十二、四十三节）。

## 三、现行生效规格索引

完整定义与已废弃规格清单见 [docs/specs/README.md](../specs/README.md)：

| Spec | 状态 | 范围 |
|---|---|---|
| [SPEC-V2-REBUILD](../specs/SPEC-V2-REBUILD.md) | **已批准（2026-12-26，G0-v2）** | Wave 0–3 激进重构与路线 A 6 大标杆攻坚规格 |
| [SPEC-ABI-001](../specs/SPEC-ABI-001-utiny-abi-v1.md) | **活规格 draft.27（M0 已批准 2026-12-09）** | `utiny.abi.v1` 跨语言 ABI：布局、调用约定、符号可见性、链接期校验与混编工程 |

历史 v0.1–v0.7 与 VM 时代规格（`SPEC-IR-001`..`SPEC-NATIVE-001`）已于 2026-12-26 标为 `DEPRECATED (v2.0)`，详见 [docs/specs/README.md](../specs/README.md)；更早 Harness/Loop 废弃规格见 `docs/specs/deprecated/`。

## 四、活跃约束

- **技术栈与边界**（v2.0 C3/C6）：Rust 2024、最低 1.85、单机 CLI + 同进程 Rust 库、无网络服务；零 VM、零内置解释器、零 MCP/Agent 协议、零虚假标准库、零入库第三方源码。
- **质量档位**（v2.0 C7）：production、严格 TDD、规格先行、工作区总行覆盖率 ≥80%（`cargo llvm-cov --fail-under-lines 80`）；AI 不得擅改 `Cargo.toml`/`Cargo.lock`（R5）。
- **模块内聚**（v2.0 C7/C11）：2026-12-26（G0-v2）废除 300 行机械切文件门禁（`TEST-LAYOUT-05/07`）；改由 DDD 依赖方向白名单、零循环、`clippy::cognitive_complexity` 与 `use super::*; < 5%` 棘轮守护（Task 0.2 落地）。
- **ABI 三决策**（M0 全取 A，2026-12-09）：宿主 `clang` 为布局/调用约定唯一事实源；校验器为 `utiny-driver` 子模块、清单 `schema_version: 2`；仅显式 C 名可导出。
- **冲突裁决序**：用户本轮确认 > 探测事实 > 上游沉淀 > 书单原则 > 模板默认值；无法裁决时单独询问用户，不静默选择。
- **书单矩阵与上游**：225 本书单启用状态见归档件第五节；`UPSTREAM_STATUS: MERGED`（2026-12-01，[合并记录](../upstream/merge-notes.md)）。

## 五、仓外语料冒烟、UNKNOWN 与待办（2026-12-28）

- **仓外 8/8 C 语料全量差分（`f702a0b`，release `utiny` vs `clang 18.1.3`）**：
  - `lz4 v1.9.4`（1/1 TU）、`cJSON`（2/2 TUs）、`xxHash v0.8.2`（1/1 TU，默认 + `-DXXH_VECTOR=0`）、`expat R_2_6_4`（3/3 TUs）：**PASS**（`BYTE_IDENTICAL`）。
  - `libuv v1.49.2`：**PASS**（`35/35` TUs，上游测试 `54/54` PASS，差分驱动 `BYTE_IDENTICAL`）。
  - `musl v1.2.5`：**PASS**（`1,315/1,315` C TUs + 30 asm，`ld.bfd rc=0`，`0` unref `HIDDEN UND`，`10/10` 子系统 `BYTE_IDENTICAL`）。
  - `BusyBox 1_36_1`：**PASS**（`568/568` C TUs + 5 asm，`ld.bfd rc=0`，`0` unref `HIDDEN UND`，`29/29` applets `BYTE_IDENTICAL`）。
  - `Linux v6.6.70`（`x86_64 tinyconfig`）：**PASS**（`579/579` core `vmlinux` C TUs + `9/9` `compressed/*.c` `-fPIE`，`0` GOT/`R_X86_64_64`；`objtool 578/578` `warned=1`/`failed=0`；`755/755` `GLOBAL`+`WEAK` object size parity；`ld.lld`/`sorttable rc=0`；`bzImage_utiny` `1,119,232` B QEMU 启动 `UTINY_LINUX_BOOT_OK` + `reboot: System halted`，`0` panic/oops/BUG/warning）。
- **待办与 UNKNOWN**：Track 3B Rust/Go/C++/Python 薄桥接未完成；Track 3A.4 独立复审遗留少量 P2 打磨项（及 P1 #5 聚合体 ABI 展平、`2D VLA` 专项）；`cargo-llvm-cov` 本机 **UNKNOWN**（未安装，交由 CI）；历史 UNKNOWN 见 [unknowns.md](../research/unknowns.md)（U6/U7–U9/U24/U25–U35）及 T17（无 docker）。
- 任何未实际运行的命令、测试与发布证据一律保持 `UNKNOWN` 或待验证表述，不得写成通过。

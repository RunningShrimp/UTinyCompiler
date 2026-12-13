# AI 友好度 6 指标对照评测报告 · 首期基线（T26 / OPT-13）

- 日期：2026-12-10
- 仓库基线：`147d2f8`（分支 `refactor/driver-process-launcher`）
- 依据：`docs/tasks/tasks.md` T26 块、`docs/reviews/ai-friendly-optimization-roadmap-2026-12-08.md` P3-3、AGENTS.md R6。
- 结论先行：**6 指标本机均无实测采集通道，全部按 R6 标 `UNKNOWN` 并写明采集方法**；两项可立即复现的配套交付（快照 JSONL 与 24 例三态基准）已落盘并可一键校验。

## 1. 质量趋势快照（可复现）

- 脚本：`benchmarks/ai-eval/collect_snapshot.sh`（幂等，追加一行 JSONL）。
- 台账：`docs/verification/quality-snapshots.jsonl`。首行样例：

```json
{"ts": "...", "sha": "147d2f8", "tests_total": 918, "tests_failed": 0, "line_coverage": "UNKNOWN", "oversize_count": 0, "cold_build_secs": 8, "warm_build_secs": 0, "incremental_cache_hit_rate": "UNKNOWN"}
```

- 字段说明：`cold_build_secs` = `touch crates/utiny-cli/src/main.rs` 后全链增量重编译计时；`warm_build_secs` = no-op rebuild 计时；`oversize_count` = 超 300 行登记表条数（`tests/crate_file_oversize.rs` 行数近似）。
- 已知偏差（留痕，R6）：本机无 `cargo-llvm-cov`（`cargo llvm-cov --summary-only` 报 `no such command: llvm-cov`），`line_coverage` 记 `UNKNOWN`；AGENTS.md 命令区声称的覆盖率门（`--fail-under-lines 80`）在 `scripts/self-check.sh` 中无对应行，**覆盖率门在本机从未执行过**。安装工具链属环境变更，须人工批准后另行处理。`incremental_cache_hit_rate` 无采集通道，记 `UNKNOWN`。

## 2. 跨语言三态评测基准（可一键校验）

- 生成器：`benchmarks/ai-eval/gen_cases.py` → 24 case（c11 / cpp20 / go1 / py3 / rust2024 / minilang 各 4），每 case 含 `broken/`（故障态）+ `fixed/`（参考修复态）+ `meta.json`（`expected_code` 等）。
- 校验器：`bash benchmarks/ai-eval/run_baseline.sh` 三态断言——① broken `utiny check` 非零退出且诊断含 `meta.expected_code`；② 参考补丁可干净应用（case 目录内 `diff -ruN broken fixed` + `patch -p1`）；③ fixed `check` 通过。
- 首期运行结果：**24 passed, 0 failed**（utiny `147d2f8`）。
- 各语言实测故障码（与 meta 记录一致）：c11 `E-C11-DECLARATION`/`E-TYPE-ASSIGN`/`E-C11-CALL-TYPE`/`E-LINK-SIGNATURE-MISMATCH`；cpp20 `E-CPP-BIND`/`E-IR-TYPE`/`E-CPP-OVERLOAD-NO-MATCH`/`E-CPP-REDEF`；go1 `E-GO1-CALL-ARITY`/`E-GO1-BIND`/`E-CHECK-CONST-OVERFLOW`/`E-GO1-UNUSED-LOCAL`；py3 `E-PY-BIND`/`E-PY-TYPE`/`E-PY-CALL-ARGS`；rust2024 `E-RUST-TYPE`/`E-RUST-BIND`；minilang `E-MINILANG-SYNTAX`/`E-MINILANG-BIND`/`E-MINILANG-TYPE-ARG`。入口规则：go1/rust2024 `main` 不得有返回值（`E-IR-ENTRY`）。

## 3. 6 指标基线（2026-12-10 首期实测更新）

首期 AI 修复实验（本会话单代理，逐 case 只读 `broken/`+`meta.json` 后自行修复、`utiny check` 验证，最后才与参考补丁对比）已产出 4 项实测：

| 指标 | 首期值 | 说明 |
| --- | --- | --- |
| Pass@1（AI 一次修复成功率） | **17/24 = 70.8%** | 第一轮 check 即通过的比例。 |
| 任务解决率（含多轮修复） | **24/24 = 100%** | 第二轮全部收敛（翻修根因见下）。 |
| 代码翻修率（返工比例） | **7/24 = 29.2%** | 需二次修复的比例；翻修根因：rust2024 入口无返回值规则（修掉第一层 bind 错误后暴露第二层 E-IR-ENTRY，4 例）、c11_undecl 补 include 被漏、c11/cpp_arity 需补定义翻译单元并同步 manifest files（2 例）。 |
| 验证税（验证开销/任务时长） | **31 次 check / 24 任务 = 1.29 次/任务；总验证时长 1s** | `utiny check` 单次 <1s，验证开销极低；瓶颈在 AI 认知轮而非验证本身。 |
| 底座约束效应 | **已对照实测（2026-12-10）** | T25 协议组（2 个干净上下文 Doer 子代理 + 主线 Reviewer 独立复验，物理删除 `fixed/` 防偷看）解决率同为 **24/24 = 100%**、Reviewer 0 拒收、Doer 自报与实测零偏差；代价为验证税 2.25 轮/例（vs 裸跑 1.29，+74%，源于 Doer 无先验错误码知识）；逐字命中参考 6/24（vs 裸跑 5/24，相当）。**结论：协议不损解决率，验证税 +74% 是独立上下文的合理成本。** |

**实验驱动改进落地（同日）**：两组 Doer 均把 `E-IR-ENTRY-SIGNATURE`（入口签名策略）当二阶陷阱踩中，而其 `--explain` 输出当时只有 `// malformed IR ...` 泛化占位示例。已补权威示例（go1 `func main() int` 反例 + `os.Exit` 正例，note 注明 rust2024 同规则），红→绿落在 `tests/m3_feedback_quality_audit.rs` spot-check（断言不再渲染占位、必须含 `func main()` 与 `no return values`），实现于 `crates/utiny-driver/src/diagnostics/ir_verify.rs`。
| 缺陷逃逸率（漏检 bug/上线缺陷） | UNKNOWN | 需上线周期数据；以全仓 918/0 与四道纯编译器门作代理指标。 |

修复质量对比参考补丁：**语义等价 24/24，语义缺失 0**；其中 5 例源码逐字命中参考（c11_arity/cpp_arity/cpp_redecl/go_arity/ml_arity），其余 19 例语义等价、写法不同（如 rust2024 用 `let _ =` 消费表达式、minilang 全部改写为 `return` 语句形态）。

**诚实性声明（R6）**：实验者即编译器作者，对诊断面深度熟悉（基准生成调试阶段已实测过全部故障码），本次为**作者自测基线、非盲测**；单代理、无 worktree 隔离、无独立 reviewer。数字可作为底线上界参考，不可外推为通用模型指标。

其余采集方法（待人工批准后落地）：

## 4. 边界与留痕

- 本任务全部写入均在 T26 边界内：`docs/verification/`、`benchmarks/ai-eval/`、`docs/tasks/tasks.md`。
- `gen_cases.py` 修正史（防回潮教训）：python 注解必须用 `int`（`i32` 会被前端宽松跳过导致 broken 不红）；minilang 只收 `return` 语句形态（裸尾表达式报 `E-MINILANG-SYNTAX`）；`broken/manifest.json` 只列 broken 文件、`fixed/manifest.json` 列并集（链接需要全部源文件）；`diff` 必须在 case 目录内执行（`-p1` 剥层）。

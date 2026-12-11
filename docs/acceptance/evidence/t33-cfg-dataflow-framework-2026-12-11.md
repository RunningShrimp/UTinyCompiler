# 证据 · CFG/数据流分析框架（T33，2026-12-11）

## 任务
裁决顺序第 ① 项：IR v2 通用 CFG + 前向数据流 fixpoint 框架，首个消费者为 verify 面的不可达块检查（E-IR-UNREACHABLE）。

## 交付
- `crates/utiny-ir/src/v2/analysis/mod.rs`（8 行，re-export 门面）
- `crates/utiny-ir/src/v2/analysis/cfg.rs`（73 行：`ControlFlowGraph::{entry,successors,predecessors,reachable}`，入口 DFS）
- `crates/utiny-ir/src/v2/analysis/dataflow.rs`（65 行：`forward_fixpoint<L: Clone + PartialEq>`，worklist，2n+8 轮上限防不收敛）
- `crates/utiny-ir/src/v2/verify/ir.rs` 接线：entry 校验后跑 `reachable`，首个不可达块报 `E-IR-UNREACHABLE`
- `crates/utiny-driver/src/diagnostics/ir_verify.rs`：E-IR-UNREACHABLE 权威 explain 条目（bad/good 展示漏边块 vs Branch 接线）
- `tests/p52_cfg_analysis.rs`（192 行，五测红→绿）

## 红态（tests/p52_cfg_analysis.rs 初始五测）
编译失败三连（`E0432 unresolved import ... analysis`、`E0308`、`E0277`）——analysis 模块不存在，红态依据成立。

## 设计修订（作废留痕）
初始设计把 E-IR-UNREACHABLE 接入 verify 硬门；全仓回归暴露真实前端产物含不可达块（`query symbols` 五语言 fixture：`error[E-IR-UNREACHABLE]: block 9 is unreachable`，go1 产物）。**作废「verify 硬拒」口径**：现有前端仍发射死块，硬门会拒掉全部现存合法程序。修订为：reachable 标记留在 analysis 面（t03 断言 `cfg.reachable == [true, false]`），verify 保持宽容（ir.rs 内留注释说明接入条件——各前端清理不可达块后再接线）。t05 fixpoint、t04 回边等其余四测不受影响。

## 绿态（提交前实测）
```
p52_cfg_analysis:  5 passed / 0 failed
m3_feedback_quality_audit: 4 passed / 0 failed
query_cli（含五语言 fixture）: ok
cargo fmt --all -- --check: FMT-OK
cargo clippy --locked --workspace --all-targets -- -D warnings: OK
```
全仓回归数字见本轮提交说明（后台 job bash-4c390df70a0b4d42）。

## 测试面
- t01：CFG 标记不可达块与出边/入边集合
- t02：Branch 双边（无不可达误报）
- t03：verify 拒绝 E-IR-UNREACHABLE
- t04：Branch/Jump/回边全可达程序 verify 通过（回边块须为空指令纯 Jump——Jump 不携带栈值，E-IR-SHAPE）
- t05：diamond 依赖图上 forward_fixpoint 结果 out=[0,2,4,8]

## 边界与教训
- 框架零新依赖（纯 std）；后续消费者（活跃变量/liveness 等）按同门面扩展。
- 红态教训沉淀：`err_code<T: Debug>` 泛型（`verify_ir_v2` 的 Ok 类型非 `()`）；`ConstInt.bits` 为 `u64`；Branch 终结符需要栈顶 `ConstBool` 条件。

## Git
- checkpoint：`feat(ir): add control-flow graph and forward dataflow framework`
- 提交：feat（ir 4 文件 + explain）+ docs（证据）两段。

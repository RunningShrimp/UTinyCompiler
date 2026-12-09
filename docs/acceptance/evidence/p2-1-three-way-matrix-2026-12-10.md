# P2-1 三方差分矩阵证据（2026-12-10）

## 交付
- `tests/p2_1_three_way_matrix.rs`（11 测全绿，`cargo test --locked --test p2_1_three_way_matrix` exit 0）。
- 口径（roadmap L199）：非平凡程序（循环控制流 + 累加求和 + 结果分支）三种执行通道结果等价：VM run == Native -O0 == Native -O2。

## 矩阵（12 profile）
| profile | target | VM | Native O0 | Native O2 |
|---|---|---|---|---|
| c11/0.2、c11/0.3、c23/0.4、cpp20/0.1 | utiny-vm64-v2 | ✓ | ✓ | ✓ |
| go1/0.3、go1.27/0.4 | utiny-vm64-v2 | ✓ | ✓ | ✓ |
| rust2024/0.1 | utiny-vm64-v2 | ✓ | ✓ | ✓ |
| py3/0.1 | utiny-vm64-v2 | ✓ | ✓ | ✓ |
| minilang/0.1 | utiny-vm64-v2 | ✓ | ✓ | ✓ |
| c0-safe/0.1 | utiny-vm32-v1 | ✓ | documented skip | documented skip |
| go0/0.1 | utiny-vm32-v1 | ✓ | documented skip | documented skip |

- c0-safe/go0 为 IR v1 兼容基线 profile，钉死 utiny-vm32-v1；native 后端只消费经校验的 IR v2（P0.3 lowering 矩阵）——架构性不可达，非缺陷，测试中以 documented skip 留痕（VM 等价照常断言）。
- go0 方言限制实测：无 `i++`/`+=` 语法糖（纯赋值形态 `i = i + 1`）、无 panic/print 内建——fixture 以冒烟级循环执行落定。
- minilang 方言：无 `mut` 关键字（直接重赋值）。

## c11-emit 复合类型与 #line 半句
已由既有 `tests/backend_p2_4_c11_differential.rs`（P2.4 交付）覆盖，本项不重做；引用为 P2-1 口径第二半句的既有证据。

## 工具链事实（复用价值）
- 根包测试取 CLI 二进制须用 native_m4_cli_target.rs 的 utiny_bin() 形态（option_env + current_exe 回退 + staleness build）；`env!("CARGO_BIN_EXE_utiny")` 在根包（无 bin 目标）编译期即失败。
- `--manifest` 是子命令后置旗标（`utiny build ... --manifest project.json`）；`utiny run` 不接受 --manifest（只吃 artifact）。
- v1 manifest 形态（language_profile/target/files 三字段）即可驱动全部 12 profile 与 native 链，无需 v2 modules 数组。

## 门禁
fmt OK；clippy -D warnings 全仓 0 警告；11 passed / 0 failed（14.5s）。

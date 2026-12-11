# 平台交叉验证矩阵 · aarch64/x86_64/wasm32（2026-12-11）

关联：goal-1ba6d919 阶段②（用户裁决 m10534：先 route A 余量【已证伪留痕 204f4f8】，后平台交叉验证矩阵）。

## 交付

- `tests/platform_cross_matrix.rs`（4 测全绿）：同源 c11 fixture 跨执行通道等价矩阵。
- `crates/utiny-backend/resources/rt_core.c`：wasm freestanding 守卫——`__wasm__` 分支以显式声明替代 `stdio.h/stdlib.h/string.h`（embedder 在链接期提供 libc 符号；SPEC-NATIVE-001 wasm32 freestanding profile）。rt_go.c / rt_poly.c 同守卫。

## 矩阵（真实边界，3 fixture × 4 通道）

| fixture | VM | aarch64 native | wasm32 (node embedder) | x86_64 |
|---|---|---|---|---|
| sum_loop / branch_max / i64_math（含块，触发 rt_go） | ✓ | ✓ | documented skip | documented skip |
| ret（`return 45`，rt_core-free） | ✓ | ✓ | ✓（build→wasm-ld 链→node 跑 `main()`=45） | documented skip |

- 等价口径：**结果等价**（VM `language_result` == aarch64 退出码 == wasm `main()` 返回值），非产物字节等价（ABI 布局随 target 变）。
- VM 通道解析 `utiny run` stdout 的 `language_result:` 行（`run` 进程退出码不承载 main 返回值——P2-1 全零返回码掩盖了这一点，本矩阵修正了该口径）。

## Documented skip 与根因（留痕）

1. **wasm32 × 含块 fixture**：c11 lowering 对任何 `{}` 块下发 `ScopeEnter/ScopeExit`，`required_components` 把它们划入 rt_go（defer/unwind machinery）；rt_go 的 `utiny_ctx_switch` 只有 aarch64/x86_64 asm 端口，wasm32 落 `#error "unsupported architecture"`（实测 probe6 复现）。**修法方向**（后续任务）：lowering 对无 defer 的普通块不下发 scope 指令（VM 层为 no-op，属 IR 冗余），即可让一般 c11 程序的 wasm32 exe 落回 rt_core。
2. **x86_64 全腿**：目标是 `x86_64-unknown-linux-gnu`——本机（Apple silicon + podman applehv）既无 linux glibc sysroot（交叉编 rt 失败于 stdio.h）也无 amd64 执行通道。linux x86_64 容器宿主或 CI 恢复此腿。
3. **宿主 clang 环境缺口**：homebrew llvm clang 在 driver 的 env_clear 钉环境（可复现性设计）下无 macOS SDK 默认值；测试以 wrapper cc（`-isysroot $(xcrun --show-sdk-path)` 显式注入）解决——不改 driver 钉环境语义。
4. **rt freestanding 守卫**是本项的产品修复：wasm32 是 supported target，rt C 源必须能在 freestanding 下编译（此前只有 `return 42` 级 rt_core-free 程序经 p51g 通过，rt 首次在 wasm 下被真实编译即暴露）。

## 验证

- 定向：platform_cross_matrix 4/4；全仓（含并行 T30 线提交 70e34bb/8081d21 之后）：`cargo test --locked --workspace` 0 FAILED / 978 passed。
- fmt `--check` OK；clippy `-D warnings` 0 error。

## 下一步

- rt_go wasm32 ctx_switch 端口 或 c11 scope-lowering 瘦身（二选一可解锁一般程序 wasm32 exe）→ 矩阵 wasm32 腿升级为全等价。
- linux x86_64 CI 宿主接入后恢复 x86_64 双腿。

## 追加（同日）：scope-lowering 修复，wasm32 腿升级为全等价（用户对话框裁决 B）

初版矩阵把含块 fixture 的 wasm32 腿记为 documented skip。后续两轮实测修正：

1. **「删 scope 指令」路线证伪**：c11 直接停发 ScopeEnter/ScopeExit 后 `m3_memory_pointers` 的 `vla_dangle` 用例红（期望 E-VM-DANGLING-PTR 实得 ok）——ScopeExit 承担 VM 栈槽释放语义，不是纯 no-op，删除即语义回归（红态留痕于会话记录）。
2. **落地方案（保留指令、修正归属）**：
   - `runtime.rs required_components`：ScopeEnter/ScopeExit 移出 rt_go 触发集——scope 深度与栈释放是 VM 内建语义；真 cleanup 机制（CleanupPush/TryPush 等）自己会把 rt_go 拉进来。
   - `codegen/emit_inst/misc.rs`：scope 指令仅在函数含 cleanup frame（`needs_cleanup_frame`，cpp RAII / rust drop）时发射 `utiny_scope_enter/exit` 调用，否则 no-op——LLVM 的 alloca 生命周期由插入位置天然表达。
3. **结果**：sum_loop / branch_max 的 wasm32 腿升级为全等价断言并绿（build→wasm-ld→node embedder，结果 42/43）；m3_memory_pointers 11/11 恢复绿；node embedder 以 `Proxy` env 提供 freestanding libc/编译器辅助符号（`__multi3` 以 BigInt 实现精确提供）。
4. **新发现（独立 bug，documented skip 留痕）**：i64_math（`long long` 乘/移位链）wasm32 通道返回 3 ≠ VM/aarch64 的 44——i64 算术在 wasm codegen 路径存在跨端语义分歧（`__multi3` 路径），矩阵以 `assert_cross_wasm(2, None)` 逐次记录实测值而非静默通过；修复后恢复断言。

## 追加（同日）：i64_math wasm32 分歧修复，矩阵 3/3 全等价（用户指令「继续修复」）

4 号 bug 闭环（红→根因→修复→绿全链实证）：

1. **根因（决定性隔离实证）**：driver 默认 `opt_level: 0`（native_build_options.rs）→ `compile_ll_text_to_object` 以 `-O0` 编 IR → **clang wasm32 -O0 把 `llvm.smul.with.overflow.i64` 展开成 i128 mullohi → call `__multi3`**（o0.o 反汇编实证；同一 `.ll` O1/O2 无引用）。链接 `-nostdlib` 无 compiler-rt，`--allow-undefined` 把 `__multi3` 留成 `env:__multi3` JS import；node embedder shim 按 2 参实现而真实 wasm32 ABI 是 4×i64 (a_lo,a_hi,b_lo,b_hi) + multi-value 返回，数值错 → `main()`=3。链接参数无问题（手动复刻全部参数 + O2 编 main.o = 44）。
2. **修复**：
   - `crates/utiny-backend/src/driver/compile.rs`：wasm32 target 编译强制最低 `-O1`（i64 数学内联、语义无损，wasm 对象不再依赖 compiler-rt）。
   - `tests/platform_cross_matrix.rs` NODE_SCRIPT：`__multi3` shim 改正确 4 参 ABI + multi-value 返回（防御未来任何 i128 路径）。
   - 断言恢复：`assert_cross_wasm(2, Some(44))`；`None` 分支翻为 panic（矩阵从此不允许静默 skip 值断言）。
3. **结果**：platform_cross_matrix 4/4 绿（i64_math wasm32=44 == VM/aarch64）；fmt OK；clippy `-D warnings` OK。

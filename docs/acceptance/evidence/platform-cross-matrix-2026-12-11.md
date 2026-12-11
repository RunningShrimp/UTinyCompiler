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

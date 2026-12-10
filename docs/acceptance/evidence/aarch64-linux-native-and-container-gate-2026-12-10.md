# aarch64-unknown-linux-gnu native target 与容器门禁全绿 · 2026-12-10

## 结论

`aarch64-unknown-linux-gnu` 正式加入 native target 面（`SUPPORTED_TARGET_TRIPLES` 四值），
UTinyCompiler 全套 948 项 Rust 测试在 **aarch64 podman 容器**（`rust:1.85-slim` + clang
15.0.6，`utiny-verify:1.85` 镜像）与 **Darwin arm64 宿主**双端全绿：

| 门禁 | 结果 |
| --- | --- |
| 宿主 Darwin arm64（Apple clang 21.0.0） | fmt OK / clippy `-D warnings` OK / 948 passed / 0 failed |
| 容器 aarch64 Linux（clang 15.0.6，`scripts/verify-container.sh` 全链） | FMT-OK / clippy 豁免版 OK / **948 passed / 0 failed**（GATE52） |

兑现 `SPEC-ABI-001` §3.2 修订行与 unknowns `U19`（Linux ELF 生态实测）的承诺。

## 产品修复（跨平台正确性）

1. **`crates/utiny-backend/resources/rt_go.c`**：`utiny_ctx_switch` 的 `__asm__` 块按
   `__ELF__` 分符号名（ELF 无下划线前缀），ELF 路径补
   `.section .note.GNU-stack,"",@progbits`。
2. **`crates/utiny-backend/src/driver.rs`**：`apply_explicit_target` 恒定传
   `-target <discovered triple>`——Debian clang 默认 target 是编译期配置的
   x86_64-linux-gnu（即使运行在 arm64），多架构头解析必然错位；offline 占位 triple
   不传。
3. **`crates/utiny-backend/src/driver/link.rs`**：executable/shared 链接统一补
   `-lm`（ELF 的 sqrt/pow/fmod 在 libm；Darwin 折叠进 libSystem，flag 为 stub），
   wasm32 freestanding 除外。
4. **`crates/utiny-core/src/numerics/big_int.rs`**：`to_i64` 的负数分支改
   `match mag.cmp(...)`（clippy 1.85 `manual_if_else` 家族）。

## 测试修复（平台假设硬编码清除）

- `abi_cc12_parallel_determinism.rs`：ELF 可重定位文件的符号表在 `.symtab`，
  `nm -D`（dynamic symbols）只对 shared/executable 有意义——改 `--defined-only`。
- `abi_mixed_cpp_c.rs`/`abi_mixed_go_c.rs`/`abi_mixed_minilang_c.rs`/`abi_mixed_rust_c.rs`：
  `HOST_TRIPLE` 两分支 → 四分支 match（含 `aarch64-unknown-linux-gnu`）。
- `abi_cc_differential.rs`/`abi_layout_conformance.rs`/`abi_export_cc05.rs`：
  无 multiarch sysroot 的环境 `sysroot_available(triple)` documented-skip。
- `native_p31d_target_triple.rs`：`HOST_TRIPLE` 补 linux/aarch64 与 darwin/x86_64 分支。
- `native_p31d_target_triple.rs:114` 恒真断言（`clippy const_is_empty`）→ 四 triple
  `matches!` 白名单。
- `native_m3e_emit_forms.rs`/`native_m4_cli_target.rs`：Mach-O magic 硬编码 →
  平台分支（ELF magic + ET_REL/ELFCLASS64 断言）。
- `p2_1_three_way_matrix.rs`：`--target-triple` 从硬编码 `aarch64-apple-darwin` 改为
  推断的 host triple（宿主仍绿）。
- `native_m2_c_llvm_ir.rs`：m2_26 fake cc 脚本补 `-target` 对跳过分支（真实 clang
  接受该参数，fake 按新命令形态适配）。
- `native_m3d_dynvalue_deepeq.rs`：自拼 cc 命令补 `-lm`。

## aarch64-unknown-linux-gnu 扩表

- `crates/utiny-core/src/abi.rs`：`abi_target` 加臂（AAPCS64 / little / ptr 8）；
  `SUPPORTED_TARGET_TRIPLES` 3→4；`abi_codegen_profile` datalayout 取自
  rust:1.85 镜像 clang 15.0.6 `--target=aarch64-unknown-linux-gnu -S -emit-llvm`
  实测值。
- `crates/utiny-driver/src/diagnostics/abi.rs:154` help 文案同步四值；
  `tests/abi_target_identity.rs` 与 `compiler_cli.rs:320`（`utiny info` triples 计数）
  同步；`llms.txt`/`llms-full.txt` 已是四值。

## 容器门禁链（P1-4 出口）

- `Dockerfile.verify` / `scripts/verify-container.sh`：podman（宿主无 docker，用户裁决
  改 podman）、全链 build→fmt→clippy→test，clippy 段以 `clippy::` 限定名豁免四条
  1.85 代差规则（`needless_lifetimes`/`comparison_chain`/`nonminimal_bool`/
  `only_used_in_recursion`——最后一条是对 `sema/unify.rs:5` 的老版本误报），宿主 CI
  全量 `-D warnings` 不变。
- VM 侧磁盘清理（podman machine 内 8.3G volume 清理）后跑通全链；失败样本日志
  `/tmp/gate*.log`（VM 内）留痕。

## 残余 UNKNOWN（U19 收窄）

- `x86_64-unknown-linux-gnu` 同深度实跑（镜像需 amd64）。
- `__builtin_add/sub/mul_overflow` 在 GNU gcc（非 clang）链接路径上的行为。
- 容器 clippy 与宿主（新版本）的规则代差四条豁免清单——宿主升级后可回收。

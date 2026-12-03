<!-- SuperProject template v0.1.0 -->
# 主题路线图

> 2026-12-03 修订：与 [范围与路线图](../design/02-scope-and-roadmap.md) 及 [ADR-018](../design/adr/ADR-018-native-compiler-infrastructure-and-six-pillars.md) 保持单一真相源一致。

## Done · 0.1–0.6（已验收主分支基线）

完成从双语言雏形向纯多语言编译核心的演进：C0/Go0/C11/Go1/C23/Go1.27/`minilang` 9 个内置 profile、彻底剥离 Harness/Agent 协议层的纯编译器 CLI、`LanguageFrontend` SPI、`rustc` 级严格静态检查与 100% `--explain`、依赖图、波次并行、跨进程 Early Cutoff 缓存，以及 6 个真实 GitHub C11/Go 开源仓库差分全绿。

## Now · 0.7（当前开发中）

按 `ADR-017` 与 `SPEC-{PY,CPP,RUST}-001` 完成 Python 3.12+（`py3/0.1`）、ISO C++20/23（`cpp20/0.1`）与 Rust 2024（`rust2024/0.1`）三语言高覆盖前端及 9 个 GitHub 仓库差分验收，使内置 profile 达到 12 个并稳定合流。

## Next · 0.8（M0 已批准，0.7 合流后启动）

完成向**原生多语言编译器基础设施**的结构性跃迁：
- **Phase 1（[SPEC-NATIVE-001](../specs/SPEC-NATIVE-001.md)）**：新增 `crates/utiny-backend`、`CodegenBackend` SPI、`ToolchainDriver`（`clang`/`cc`/`ld`/`ar`）、`llvm-ir`（`.ll`）主力后端、DWARF 行表与按需模块化静态运行时（纯 C 零运行时），6 个 GitHub 仓库产出脱离 `utiny` 运行的原生二进制。
- **Phase 2**：新增 `crates/utiny-lir`（HIR → 极简正交 SSA LIR）、中端优化 `PassManager` 与第二后端 `c11-emit`（`.c` → `cc`/`gcc`/`ld`），跑通 `VM(Oracle) == Native(-O0) == Native(-O2)` 自动差分验证。

## Later · 0.9–1.0（六大纵深支柱收官）

- **0.9 Phase 3**：`utiny.abi.v1` 跨语言混编静态校验、统一依赖图与原生外部库 FFI 链接（`-L`/`-l`/系统 `libc`/POSIX）。
- **0.9 Phase 4**：`crates/utiny-query` 红绿微粒度增量引擎与 `utiny-frontends/common` 公共基础设施重构。
- **1.0 Phase 5**：过程间深度静态分析、内置 Miri/Loom 审计引擎（`--miri` / `--explore-concurrency`），以及 `wasm32` / 直接 `.o` 后端评估。

## 排序原则

先确保 `0.7` 稳定合流与既有门禁零回归，再自底向上按“原生主干 → 分层 SSA 优化 → 跨语言 ABI/FFI → Query 增量 → Miri/Loom 深度审计”逐段交付，每一阶段均独立可测、零未批新增第三方依赖。

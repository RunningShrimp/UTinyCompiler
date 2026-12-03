<!-- SuperProject template v0.1.0 -->
# 价值主张

> 2026-12-03 修订：对齐**原生多语言编译器基础设施**定位（`ADR-015` / `ADR-018` / `SPEC-NATIVE-001`）。

| 用户任务 | 当前障碍 | UTinyCompiler 价值 | 依据 / 规格 |
|---|---|---|---|
| 用统一工具链编译多语言源码并生成独立原生程序 | 各语言编译器 CLI、诊断风格、构建系统与链接参数高度割裂 | 统一纯编译器 CLI + 对称双 SPI（`LanguageFrontend` × `CodegenBackend`），经 `clang`/`cc`/`ld` 产出独立原生二进制/库与 DWARF 调试信息 | `ADR-018`、`SPEC-NATIVE-001` |
| 快速精准定位多语言编译与静态安全错误 | 传统工具链报错级联噪音多、静态安全检查尺度不一 | 对标 `rustc` 的多错误恢复、毒化抑制、三格式纯诊断（`short`/`human`/`json`）、100% `--explain` 覆盖与过程间严格静态检查 | `SPEC-FEEDBACK-001`、`SPEC-CHECK-001` |
| 在多语言混合工程中安全互调并链接系统库 | 手写 C FFI 胶水易出现 ABI/布局错配且缺乏跨语言编译期校验 | `utiny.abi.v1` 跨语言强类型静态校验、双端源码精准报错、统一依赖图与 `-L`/`-l` 原生库无缝链接 | `ADR-018` Phase 3、`SPEC-GRAPH-001` |
| 信任优化器与增量构建不会引入隐蔽错误 | 优化 Pass 与增量缓存容易因失效边界出错导致行为漂移 | 分层 SSA LIR 强制逐 Pass 校验、内置 Miri/Loom Oracle 执行 `VM == Native(-O0) == Native(-O2)` 三方差分，以及与 `--full --jobs 1` 字节等价校验 | `ADR-018` Phase 2/4/5、`SPEC-INC-001` |
| 排查隐蔽内存 UB 与并发死锁 | 原生运行时 UB 与竞态难以稳定复现 | 按需调用内置确定性验证引擎（`--miri` 指针溯源全生命周期诊断、`--explore-concurrency` DPOR 调度探索与可回放轨迹） | `ADR-018` Phase 5 |

## 证据等级与 UNKNOWN 诚实边界

- **已实证（2026-12-02 / 2026-12-03）**：`0.1–0.6` 全量 9 个内置 profile、纯编译器四道发布门、50 模块并行/Early Cutoff 压测与 6 个锁定 SHA GitHub C11/Go 仓库差分均已在 macOS arm64 本地通过；本机原生 `Apple clang 21.0.0` 已实测支持现代不透明指针 `.ll` 编译与 `ld` 链接。
- **开发中 / 待实施**：`0.7`（Python/C++20/Rust 2024）处于实现阶段；`0.8+` Phase 1–5 已冻结 M0，待 `0.7` 合流后逐阶段实测验证。
- **待外部补证（`UNKNOWN`）**：真实外部用户采用分布、迁移替代成本、Linux x86_64 ELF/GNU 工具链兼容性与原生性能基准均继续在 [未知项清单](../research/unknowns.md) 中保持显式 `UNKNOWN`。

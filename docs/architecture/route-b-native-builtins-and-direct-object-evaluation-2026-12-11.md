# route B（VM 原生化高频 builtins）与直接 .o 后端评估（2026-12-11）

来源：用户指令「route B（VM 原生化，此前搁置）、直接 .o 后端评估 继续」（2026-12-11）。前序调研：`docs/research/py3-deep-prune-alternatives-2026-12-11.md`（P55 五线调研，B/C 均判不推荐）；`docs/acceptance/evidence/py3-route-c-lazy-2026-12-11.md`（route C 收益≈0 留痕）；`docs/acceptance/evidence/py3-route-a-side-split-2026-12-11.md`（他方会话 route A 复活：主产物 14.98→1.50 MB，**未提交**）；`docs/acceptance/evidence/phase4-5-readiness.md:298-313`（wasm32 两路线，其路线 A 已被平台矩阵线落地）。

## 现状锚点（本轮代码实证）

- CodegenBackend SPI（`crates/utiny-backend/src/spi.rs:124`）：`compile_module_ir(module, emit)`；`EmitKind{LlvmIr, C11, Object, StaticLib}`（spi.rs:54-61）——`Object` 已是一等发射形态，当前经「.ll 文本 → 外部 clang」实现（`crates/utiny-backend/src/pipeline/native_build_options.rs:155`：discover driver → compile .ll → .o → stage runtime；`crates/utiny-backend/src/driver/compile.rs:12` `compile_ll_text_to_object`）。
- 宪法约束：内置 VM 仅作兼容基线与验证 Oracle，不做胖虚拟机；新增第三方依赖须人工批准（AGENTS R5）；T20 已建 crate 依赖白名单与纯 Rust self-check。
- route A side-split（他方会话，**已提交 7f41cfb**，链上另有 449bc81 feat/3fb442c/b196cad）已解除产物体积压力：≤3MB 线恢复达成；伴生 `.lazy` JSON 13.4 MB 是新体积面但无既定验收线。

## route B 重评估（VM 原生化高频 builtins，MicroPython C 实现模式）

| 动机 | 现状判定 |
|---|---|
| 产物体积 | **已消解**：route A side-split 后 340 个驻留 prelude 函数外置 side table，1.50 MB ≤ 3 MB；route B 对主产物收益归零，对伴生 JSON 有减量但无验收线 |
| 执行速度 | 真实但**无验收锚**：py3 经 VM 解释执行，高频 builtins 逐条解释；本项目无 py3 性能验收线，收益不可度量 |
| 哲学冲突 | **仍在**：VM 需懂 Python 语义＝胖虚拟机，与宪法「VM＝纯 IR 验证 Oracle」冲突（P55 判定不变）。侧路线「前端发新 IR 原语＋VM 通用解释」不污染 VM 语义层，但每个 builtin 需 IR 指令＋VM 实现＋前端 emit 三件套，成本无界 |
| 维护成本 | prelude 是 Python 源码（`py_core_rt.py` 1,123 行 76 def），原生化＝把可读 Python 实现翻译成 IR 原语，回归面＝全部 py3 语义测试 |

**判定：维持搁置（不启动）。** 体积动机已消解、速度动机无锚、哲学冲突未解除。若未来出现 py3 执行性能验收需求，以「前端新 IR 原语」形态立项（不动 VM 语义层），逐个 builtin 独立验收。

## 直接 .o 后端评估

目标澄清：`Object` 形态已存在（经 clang）。评估对象＝「绕开外部 clang 直接产出 .o」的第三后端。

1. **llvm-sys / inkwell（进程内 LLVM）**：可直接吃 .ll 文本出机器码 .o；但引入 C 链接依赖，破坏 T20 纯 Rust self-check 纪律，构建需本机 LLVM dev 库（版本耦合），R5＋白名单双门。**不推荐**：收益只是省一次子进程调用。
2. **cranelift-object（纯 Rust AOT）**：wasmtime 系维护、纯 Rust、产原生 .o；需新写「IR v2 → cranelift IR」翻译层（IR v2 为小规模类型化 SSA，翻译面有界但非平凡：值模型/控制流/调用 ABI/重定位）。新依赖 `cranelift-codegen`/`cranelift-object` 仍触发 R5＋白名单。**唯一宪法兼容的绕 clang 路径**，但成本＝一个完整后端工程（数周级）。
3. **现状（clang 编译 .ll）**：平台矩阵线已验证 clang `--target` 跨三端（VM/aarch64/wasm32）；2681cf9 已把 wasm32 编译器噪声钉在 -O1。**推荐维持**。

**判定：维持 clang 管线，不启动直接 .o。** cranelift 路线列为储备设计（仅当用户以 R5 批准依赖为前提时另立设计稿任务）。

## 结论与待裁决

1. route B 维持搁置（本轮不动，本文档即其重评估留痕）。
2. 直接 .o 维持 clang 管线；cranelift 为储备方案。
3. 可选推进项：① cranelift 设计稿任务（纯设计、不装依赖不实现）② route B 性能线立项（先定 py3 性能验收线）。

留痕纪律：本文只评估，未改任何代码。勘误（2026-12-12 00:30）：初稿曾记 route A side-split「证据未提交」，实查 `git log` 证实其链（449bc81/7f41cfb/3fb442c/b196cad）早已在本分支历史中——当时判断依据（status grep 无 route/py3/side 未跟踪项）恰是「已全部提交」的证据，误读为在途；结论不受影响（体积动机已消解的判定成立）。

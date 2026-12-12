# c-xxhash FIX-01 剩余 14 错分解（验证车道 · 2026-12-12 01:02）

来源会话：lead（验证车道）。二进制：`cargo build --locked --workspace` 于 2026-12-12 01:00 完成（含外部会话 tag.rs typedef 别名修复 + 虚拟 stdalign.h）。
复现：`cd acceptance/lang-fixtures/c-xxhash && ../../../target/debug/utiny check --manifest project.json --error-format short`（诊断走 stderr）。

## 现状

`check` 全头文件口径：**14 错 / 14 警**。夹具 driver 运行口径（verify-second-batch.sh）7/7 PASS——driver main 只用基础 API，未触及下列缺口。

## 五类缺口（错误行 → 源形态 → 修复方向）

1. **局部 alignas 声明起始（G-C，2 错）**：`xxhash.h:5605:37`、`xxhash.h:6414:22` 均为函数体内
   `XXH_ALIGN(XXH_ACC_ALIGN) xxh_u64 acc[XXH_ACC_NB] = XXH3_INIT_ACC;`
   `XXH_ALIGN(n)` 经虚拟 stdalign.h 展开为 `alignas(n)`。结构体字段内 alignas 已支持，函数局部声明起始不支持。修复：声明说明符解析接受 decl-start 的 alignment-specifier。
2. **指针→整数强转（G-B，5 错）**：`xxhash.h:2799:27`、`3242:27`（`(size_t)base`，base 为 const void*）、`5329:1`、`5376:17`（void*）、`5783:19`（`align - ((size_t)base & (align-1))`）。全部是 `(size_t)ptr` 形态的 PtrToInt。修复：显式指针→整数 cast 合法化（E-TYPE-ASSIGN 不再拒绝；语义按目标整数宽度截断）。
3. **E-TYPE-INDEX（1 错，疑似 G-B 下游）**：`xxhash.h:5787:53` `XXH_ASSERT((size_t)ptr % align == 0);`——cast 失败后表达式残骸触发。G-B 落地后预计自清，需复测确认。
4. **offsetof 未定义（G-A2，3 错）**：`xxhash.h:5847:57`、`5852:8`、`5853:24`（`XXH3_reset_internal` 内 `offsetof(XXH3_state_t, bufferedSize)` / `offsetof(XXH3_state_t, nbStripesPerBlock) - initStart`）。虚拟 stddef.h 未定义 offsetof 宏。修复：虚拟 stddef.h 加 `#define offsetof(T, M) __builtin_offsetof(T, M)` + 前端把 `__builtin_offsetof` 实现为编译期常量内建（VM 侧 FieldPtr 对 null 基址保持 null，已满足 `&((T*)0)->m` 语义；内建折叠更干净）。夹具已定义 `XXH_STATIC_LINKING_ONLY`，`XXH3_state_t` 完整可见，可编译期折叠。
5. **三元分支不兼容（3 错，疑似 G-B 下游）**：`xxhash.h:5986:18`、`6104:13`、`6600:84`。预计为 `ptr ? … : 0` / 指针与整数分支混合形态。G-B 落地后复测确认是否自清。

## clang 对照事实（金标准 harness，/tmp/clang-xxhash-ref/）

Apple clang 21 ARM 同条件编译 `src/xxhash.c` + 驱动 main 全部通过。两点同构反证：clang C11 模式 `alignas` 也须经 `<stdalign.h>` 宏；`offsetof(XXH3_state_t,…)` 在未定义 `XXH_STATIC_LINKING_ONLY` 时同样报不完整类型。golden 输出（XXH32=32d153ff / XXH64=44bc2cf5ad770999 / XXH3_64=78af5f94892f3950 / XXH128_low=78af5f94892f3950 / XXH128_high=06b05ab6733a6185 / XXH32_stream=fbd4e574 / offsetof_bufferedSize=512 / MAIN_DONE）已存 `/tmp/clang-xxhash-ref/golden_output.txt`，待 utiny 侧 `check` 清零后以 `utiny run` 同一 main 逐字节对比。

## 本轮回归快照（2026-12-12 01:02）

- verify-second-batch.sh：7/7 PASS（含 c-xxhash 运行口径）
- build-mixed-app.sh：MIXED POLYGLOT BASELINE OK（含 2026-12-12 环境漂移修复：`-lpython"$py_ver"` 动态探测，python3 已漂移至 3.15）
- p42b_session_query_wiring：6 passed / 0 failed（早前 22 编译错为并发外部会话编辑中途瞬态，QueryDep/QueryLayers/query_engine 实际存在且已接线）
- 全仓 `cargo build --locked --workspace`：exit 0
- c-xxhash `check`：14 错（本文档分解）；其余 8 夹具 `check` 计数未在本轮复测（上一轮快照与文档基线一致）

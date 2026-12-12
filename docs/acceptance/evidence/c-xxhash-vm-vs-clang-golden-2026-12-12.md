# c-xxhash 真实程序执行 · utiny VM vs clang 金标准对比证据

日期：2026-12-12 02:29 · 执行车道：lead（goal round 3）
结论：**语义等价 11/11 检查点**（哈希值逐位一致）；差异仅为 runtime printf 十六进制格式符未实现（新缺口）。

## 双侧环境

- clang 侧（金标准）：Apple clang（aarch64），`cc -std=c11 -DXXH_STATIC_LINKING_ONLY -I src src/xxhash.c main.c -o golden_ref && ./golden_ref`，工程 `/tmp/clang-xxhash-ref/`，输出 `golden_output_v2.txt`。
- utiny 侧：`utiny build --manifest project.json --out app.utartifact` + `utiny run --artifact app.utartifact`，工程 `/tmp/utiny-xxhash-run/`（夹具 `acceptance/lang-fixtures/c-xxhash/src/{xxhash.c,xxhash.h}` 原样复制 + 同一 `main.c`），BUILD_EXIT=0、RUN_EXIT=0、language_result=0。
- 源程序同步：`main.c` 在 `#include "xxhash.h"` 前补 `#define XXH_STATIC_LINKING_ONLY 1`（clang 侧由 -D 等价传入），并将双变参 printf 拆为两个单参调用（见缺口 N-1）；两侧 main.c 逐字节相同。

## 检查点对比

| 检查点 | clang（格式化后） | utiny（原始输出） | 语义判定 |
|---|---|---|---|
| XXH32("abc") | 32d153ff | 852579327 = 0x32d153ff | 一致 |
| XXH64("abc") | 44bc2cf5ad770999 | 4952883123889572249 = 0x44bc2cf5ad770999 | 一致 |
| XXH3_64bits("abc") | 78af5f94892f3950 | 8696274497037089104 = 0x78af5f94892f3950 | 一致 |
| XXH128 low64 | 78af5f94892f3950 | 8696274497037089104 | 一致 |
| XXH128 high64 | 06b05ab6733a6185 | 481984899792396677 = 0x06b05ab6733a6185 | 一致 |
| state_align_low3 | 0 | 0 | 一致 |
| XXH32 流式(42,"hello world") | fbd4e574 | 4225033588 = 0xfbd4e574 | 一致 |
| offsetof(XXH3_state_t, bufferedSize) | 512 | 512 | 一致 |
| acc_align_low3 | 0 | 0 | 一致 |
| acc0 | 44bc2cf5ad770999 | 4952883123889572249 | 一致 |
| MAIN_DONE / return 0 | ✓ | language_result=0 | 一致 |

换算验证：python `format(dec, "0Nx")` 6/6 逐项 MATCH（含 64 位无符号回绕语义）。

## 新发现缺口（候选修复清单项，本轮未修）

- **N-1 前端 variadic 调用变参上限 1**：`main.c:35` 双变参 printf 报 `E-C11-CALL-TYPE: unsupported variadic printf argument count`（build 期，错误锚 35:5）。现验证程序以拆分 printf 适配。
- **N-2 runtime printf 十六进制格式符未实现**：`%08x`/`%016llx` 输出为十进制整数（如 `852579327` 而非 `32d153ff`）；`%zu`/`%u` 十进制语义正确。VM 数值语义不受影响（见上表逐位一致）。

## 覆盖面说明

本对比覆盖 6600 行真实 C11 库（xxHash v0.8.x 单文件实现：宏元编程、typedef struct 前置声明、offsetof 编译期折叠、流式状态机、128 位聚合返回、alignas 局部数组）经 utiny c11/0.3 → VM64 的完整编译执行链，与 Apple clang 同源程序的原生执行逐位等价。

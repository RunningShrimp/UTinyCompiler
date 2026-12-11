# 开源项目能力边界夹具

本目录收录 **9 个真实开源 C 项目，共 62498 行**，全部**原样入库、零修改**（仅按 utiny 清单要求重组为 `src/` + `include/` 目录，未改动任何源码内容）。

用途：作为 `c11/0.3` 前端对**真实世界代码**兼容性的客观证据。每个夹具的判定结果由 `acceptance/harness` 的 `boundary` 用例组自动重跑，不依赖人工记录。

## 为什么需要它

规格文档声称回补了 C11/C17 核心缺口（`SPEC-STD-001`）。但「规格声称」与「实现支持」是两件事。本目录用工业级代码回答：**哪些真实代码能过，哪些不能，为什么**。

这比自建测试更有说服力 —— 自建工程只会写自己知道能过的语法。

## 实测结果（`utiny check`，2026-12-11）

| 夹具 | 来源 | 行数 | 错误 | 警告 | 结论 |
|---|---|---|---|---|---|
| `cjson` | DaveGamble/cJSON | 3512 | **0** | 0 | **通过** |
| `tiny-aes` | kokke/tiny-AES-c | 663 | **0** | 17 | **通过**（仅隐式窄化警告） |
| `parson` | kgabis/parson | 2768 | 1 | 0 | 缺 `errno.h` |
| `rax` | antirez/rax | 2164 | 1 | 0 | 缺 `errno.h` |
| `tomlc99` | cktan/tomlc99 | 2567 | 1 | 0 | 缺 `errno.h` |
| `lua` | LuaDist/lua 5.2.4 | 20551 | 9 | 0 | 缺 `luaconf.h`/`errno.h`/`setjmp.h` |
| `zlib` | madler/zlib | 23322 | 1 | 0 | `sys/types.h` 超出确定性范围 |
| `stb-ds` | nothings/stb | 1942 | 6 | 0 | 宏展开后语法不支持 |
| `sundown` | vmg/sundown | 5009 | 25 | 0 | `__attribute__` + varargs |

**通过率：2 / 9（按行数计 4175 / 62498 = 6.7%）**

## 失败原因分类

实测揭示的边界，全部经 `clang 21.0.0` 差分确认：

### 1. 虚拟标准库缺口（可补，不涉及前端）

- `errno.h` 缺失 —— parson / rax / tomlc99 各只差这一个头文件
- `setjmp.h` 缺失 —— lua 的错误处理依赖 `setjmp`/`longjmp`，无法绕过
- `strcat` 未声明 —— `string.h` 只有 11 个函数，无 `strcat`/`strstr`/`qsort`/`snprintf`
- `printf` 最多 3 个可变参数 —— `E-C11-CALL-TYPE`
- `sys/types.h` 被显式拒绝 —— `E-UNSUPPORTED-FEATURE`，设计如此（确定性 VM 不暴露宿主类型）

### 2. 前端语法边界（需修前端）

- **`__attribute__` 不支持** —— sundown 的 `struct buf *bufnew(size_t) __attribute__ ((malloc));`
- **计算型 `#include` 不支持** —— rax 的 `#include RAX_MALLOC_INCLUDE`
- **宏展开后复杂声明不过** —— stb-ds 的 `stbds_stralloc(stbds_string_arena *a, ...)`
- **`struct` 内单行多成员声明不支持** —— `int a, b;` 在结构体内报 `E-C11-SYNTAX`，函数体内正常
- **varargs 不支持** —— `E-ABI-VARARGS-UNSUPPORTED`

### 3. 已确认的静默缺陷（最严重）

- **`static` 局部变量跨调用不持久** —— `static int id = 100; id++;` 三次调用返回 101,101,101，clang 返回 101,102,103。**无任何诊断，程序算错。**
- **指针字段不能赋裸 `0`** —— `node->next = 0;` 报 `E-TYPE-ASSIGN`，`NULL` 可用

## 复现

```bash
# 逐个检查
for d in acceptance/boundary/*/; do
  echo "=== $(basename $d) ==="
  ./target/debug/utiny check --root "$d" --max-errors 5
done

# 自动判定（推荐）
cd acceptance/harness && cargo run --quiet -- --group boundary
```

## 维护约定

- **禁止修改夹具源码** —— 一旦改动就失去「真实代码」的证据价值
- 允许的例外：仅当某夹具因目录结构导致误判时，可调整 `project.json` 的 `files`/`include_dirs`
- 新增夹具须在本文件登记来源、许可证、行数与实测结果
- `stb-ds` 的 `src/probe.c` 是**唯一非原样文件** —— 头文件库不实例化就编译为空，会产生虚假通过

## 许可证

各项目许可证随附于各自目录：`cjson/LICENSE`（MIT）、`tiny-aes/README.md`（Unlicense）、`parson/LICENSE`（MIT）、`tomlc99/LICENSE`（MIT）、`rax/README.md`（BSD-2）、`stb-ds/README.md`（Public Domain/MIT）、`sundown/README.markdown`（BSD-2）、`lua/README.md`（MIT）、`zlib/README`（Zlib）。

# 单语言企业级生产就绪度测量报告

- 日期：2026-12-11
- 被测：`target/debug/utiny`（workspace debug 构建）
- 参考工具链：Apple clang/clang++ 21.0.0、go 1.27.3、rustc 1.99.1、Python 3.13.12
- 复现：`bash acceptance/scripts/measure-lang-fixtures.sh`
- 机器可读结果：`acceptance/reports/lang-fixtures-2026-12-11.json`

## 结论先行

**五种语言的 1 万行级真实开源项目，当前全部无法通过 `utiny check`。**
这不是"差一点"，而是各语言前端与虚拟标准库都还停留在**自建测试能过、真实代码过不了**的阶段。

| 夹具 | 语言 | profile | 编译行数 | 错误 | 距离通过 |
|---|---|---|---|---|---|
| `c-expat` | C11 | `c11/0.3` | 16377 | **2** | 2 个根因，其中 1 个是自相矛盾缺陷 |
| `cpp-fmt` | C++20 | `cpp20/0.1` | 16639 | **2** | 2 个虚拟 STL 头缺失 |
| `go-gods` | Go | `go1/0.3` | 8773 | **16** | 2 个标准库包 + 1 个宿主包 |
| `py-click` | Python 3 | `py3/0.1` | 10124 | **64** | 20 个模块缺失 + 1 个误报 |
| `rust-serde` | Rust 2024 | `rust2024/0.1` | 16176 | **≥1024**（截断） | 语法层大面积不支 |

合计入库 **82491 行**，实际编译 **68089 行**。

## 关键方法论：参考工具链先立基准

每个夹具都先用原生工具链验证项目本身健康，排除"项目自己有问题"这一归因：

| 夹具 | 参考命令 | 结果 |
|---|---|---|
| `c-expat` | `clang -std=c11 -fsyntax-only -I include -I src -Wno-implicit-function-declaration src/*.c` | 退出码 0 |
| `cpp-fmt` | `clang++ -std=c++20 -fsyntax-only -I include src/format.cc src/os.cc` | 退出码 0 |
| `go-gods` | `go build ./...` | 退出码 0 |
| `rust-serde` | `rustc --edition 2018 --crate-type=lib --cfg 'feature="std"' src/lib.rs` | 退出码 0 |
| `py-click` | `python3 -c "import click"` | 导入成功，8.1.7 |

**过程中纠正过一次归因错误**：`cpp-fmt` 最初选用 fmt 10.2.1，该版本在 clang 21 下因
`FMT_STRING` consteval 求值失败而无法通过语法检查。这是**参考工具链侧**的失败，
若直接计入 utiny 就是错误归因。改用 11.1.4 后 clang++ 干净通过。

## 四个新确认缺陷（全部经参考工具链差分）

### 缺陷 1：虚拟标准库自相矛盾（最严重）

`crates/utiny-stdlib/resources/c11_headers/limits.h:14` 定义
`#define ULONG_MAX 18446744073709551615UL`，但 utiny 自己的预处理器**无法求值这个宏**：

```c
#include <limits.h>
#if ULONG_MAX > 0     /* error[E-PP-EXPR]: invalid int literal 18446744073709551615UL */
int a = 1;
#endif
```

clang 通过。根因是预处理器 `#if` 表达式的整数上限是 **i64**，超过即报错。
受影响的自带宏共 6 个，分布在 4 个虚拟头中：

- `c11_headers/limits.h`：`ULONG_MAX`、`ULLONG_MAX`
- `c11_headers/stdint.h`：`UINT64_MAX`
- `cpp20_headers/climits.h`：`ULONG_MAX`、`ULLONG_MAX`
- `cpp20_headers/cstdint.h`：`UINT64_MAX`

边界精确测定：`9223372036854775807` 通过，`9223372036854775808` 失败。
仅在 `#if` 表达式中失败，普通上下文（`unsigned long long x = UINT64_MAX;`）正常。

**这是 utiny 用自己的头文件就能触发的自拒，不是外部项目带来的边界。**
任何做 64 位无符号边界判断的 C/C++ 代码都会撞上。

### 缺陷 2：Python 相对导入被误判为循环导入

```python
# pkg/__init__.py:  from .core import Core
# pkg/core.py:      from . import util
```

utiny 报 `error[E-PY-IMPORT-CYCLE]: pkg -> pkg.core -> pkg`；CPython 3.13 正常运行输出 `7`。
`from . import submodule` 是 Python 最常见的包内导入写法，SPEC-PY-001 AC-PY-01 承诺支持
相对导入 `from .mod import x`，实现却把 `.` 解析出的父包算进环路径。

`py-click` 的 5 个 `E-PY-IMPORT-CYCLE` 全部属于此类误报。

### 缺陷 3：Rust 语句级 `#[cfg]` 属性不支持

```rust
fn main() {
    let mut x = 1;
    #[cfg(feature = "std")]
    x += 1;          /* error[E-RUST-SYNTAX]: expected item, found `x` */
    let _ = x;
}
```

去掉 `#[cfg]` 即通过。rustc 对**语句位置**的 `#[cfg]` 是稳定特性（只有表达式位置的属性才是实验性的），
而 utiny 在任何位置都按 item 解析属性。serde 的 `src/de/value.rs` 单文件因此产生 807 个语法错误。

### 缺陷 4：Go 标准库包被误分类为"外部远程导入"

```go
import "encoding/json"
// error[E-IMPORT-EXTERNAL-UNSUPPORTED]: external remote import "encoding/json"
//        is not present in local workspace
```

`encoding/json` 是 Go 标准库，不是远程包。`go vet` 通过。根因在
`crates/utiny-frontend-go/src/go1/packages/import_spec.rs`：虚拟标准库白名单只有 12 个包
（`errors`/`cmp`/`math`/`strings`/`bytes`/`strconv`/`sort`/`slices`/`maps`/`unicode/utf8`/`fmt`），
宿主排除表只列 9 个（`os`/`net`/`time`/`syscall`/`runtime` 等），**既不在白名单也不在排除表的
标准库包一律落入"外部远程导入"分支**。诊断文案把标准库说成远程依赖，会误导用户去 vendor。

`go-gods` 的 15 个 `E-IMPORT-EXTERNAL-UNSUPPORTED` 中，14 个是 `encoding/json`，1 个是 `reflect`。

## 各语言缺口明细

### C11（`c-expat`，16377 行，2 个错误）

| 诊断 | 位置 | 性质 |
|---|---|---|
| `E-PP-EXPR` | `src/internal.h:126` | **缺陷 1**（虚拟 `limits.h` 自拒） |
| `E-PP-INCLUDE-NOT-FOUND` | `src/xmlparse.c:109` `<sys/time.h>` | 设计排除（`E-UNSUPPORTED-FEATURE` 同类，宿主头） |

`expat` 只差这两处即通过。**C11 前端是五种语言里最接近可用的**——
16377 行工业级 XML 解析器，真实错误只有 2 个，且其中 1 个是自家头文件的 bug。

### C++20（`cpp-fmt`，16639 行，2 个错误）

| 诊断 | 位置 | 性质 |
|---|---|---|
| `E-PP-INCLUDE-NOT-FOUND` | `include/fmt/format-inl.h:13` `<cerrno>` | 虚拟 STL 缺 `<cerrno>` |
| `E-PP-INCLUDE-NOT-FOUND` | `include/fmt/format.h:49` `<new>` | 虚拟 STL 缺 `<new>` |

**这两处无法用用户自带头文件绕过**——实测把 `cerrno.h` / `cerrno` / `new.h` / `new`
放进 `include/` 或 `include_dirs` 均无效（头收集按扩展名白名单过滤，无扩展名的 C++ 标准头名
永远命中不到）。虚拟 STL 现有 32 个头，缺 `<cerrno>` 与 `<new>` 两个即可让 fmt 通过。

### Go（`go-gods`，8773 行编译，16 个错误）

| 诊断 | 数量 | 性质 |
|---|---|---|
| `E-IMPORT-EXTERNAL-UNSUPPORTED` | 15 | **缺陷 4**（14× `encoding/json` + 1× `reflect`） |
| `E-UNSUPPORTED-FEATURE` | 1 | `utils/comparator.go` 的 `time` 包，设计排除 |

### Python 3（`py-click`，10124 行，64 个错误）

| 诊断 | 数量 | 性质 |
|---|---|---|
| `E-PY-IMPORT-NOT-FOUND` | 42 | 20 个虚拟标准库模块缺失 |
| `E-PY-UNSUPPORTED` | 11 | `os`/`io`/`time`/`random`/`shutil`/`subprocess` 等，设计排除 |
| `E-PY-BIND` | 6 | `OSError` 不在 27 个内置异常中；`_get_windows_console_stream` 条件定义 |
| `E-PY-IMPORT-CYCLE` | 5 | **缺陷 2** 误报 |

缺失模块按频次：`gettext`×13、`contextlib`×6、`inspect`×3、`errno`×3、`shlex`×2，
其余 `weakref`/`uuid`/`tty`/`textwrap`/`termios`/`stat`/`msvcrt`/`locale`/`importlib`/
`importlib_metadata`/`getpass`/`enum`/`difflib`/`colorama`/`codecs` 各 1。

`OSError` 值得单独说明：SPEC-PY-001 AC-PY-06 只承诺 12 个内置异常，实现提供了 27 个，
`OSError` 不在其中。**这是规格边界内的合理拒绝**，但 `E-PY-BIND: name OSError is not defined`
的文案是误导性的——用户会以为拼错了名字，而真实原因是"该异常不在确定性 profile 内"。

### Rust 2024（`rust-serde`，16176 行，≥1024 个错误，已截断）

| 诊断 | 数量 | 性质 |
|---|---|---|
| `E-RUST-SYNTAX` | 1023 | **缺陷 3** 为主，另有宏实参路径解析失败 |
| `E-RUST-MACRO-EXPAND` | 1 | `tri!` 宏调用点 `access.next_entry::<IgnoredAny, IgnoredAny>()` |

按文件分布：`src/de/value.rs` 807、`src/de/impls.rs` 208、`src/private/de.rs` 4、
`src/de/mod.rs` 3、`src/macros.rs` 1。错误在 1024 处被 `--max-errors` 截断，**真实错误数更高**。

除缺陷 3 外还有两个独立问题：

- 宏实参为限定路径时解析失败：`parse_ip_impl!(net::Ipv4Addr, ...)` 展开后报
  `cannot find net::Ipv4Addr in this scope`（最小复现确认，宏的 `$t:ty` 片段丢失模块路径）
- `tri!` 宏在 `while tri!(...).is_some() {}` 位置报"no rules expected the tokens"，
  即宏展开器不接受 turbofish 实参

## 这些数字说明什么

**"单语言能进入企业级生产"这个命题，当前五种语言都不成立。**

但五种语言的差距层次完全不同：

1. **C11 最接近**：16377 行真实代码只差 2 处，其中 1 处是 utiny 自带头文件的 bug。
   修掉缺陷 1、补一个宿主头策略，`expat` 这类规模的 C 项目就能过。
2. **C++20 差两个虚拟 STL 头**：且这两个头**无法由用户绕过**，只能改编译器。
3. **Go 差标准库覆盖 + 一个误分类**：修掉缺陷 4 的分类逻辑、补 `encoding/json`/`reflect`，
   数量上能清零，但暴露的是"白名单式"标准库策略本身不可持续。
4. **Python 差 20 个模块 + 一个误报**：click 是 CLI 框架，重度依赖宿主 IO，
   属于 SPEC-PY-001 §4 显式排除的类型——**这个夹具选得偏重**，它测的是"排除边界是否被正确执行"
   而非"纯计算代码能否通过"。
5. **Rust 差距最大**：语法层就大面积不支，1024 个错误还在截断。

## 建议的下一步

按"修复成本 / 证据强度"排序：

1. **修缺陷 1**（预处理器 i64 上限）—— 改动局限在 `utiny-frontend-cpreproc` 的字面量解析，
   但它同时解锁 C 与 C++ 两条线，且是 utiny 用自己头文件就能触发的自拒。
2. **修缺陷 4**（Go 标准库误分类）—— 至少把"既非虚拟也非宿主"的标准库包报成
   `E-IMPORT-STDLIB-UNSUPPORTED` 而非"外部远程导入"，诊断诚实性优先于通过率。
3. **补 `<cerrno>` 与 `<new>`** 到虚拟 STL —— 两个头即可让 16639 行的 fmt 通过。
4. **修缺陷 3**（Rust 语句级属性）—— 单个解析点，但解锁 800+ 错误。
5. **修缺陷 2**（Python 相对导入误报）—— 误报比漏报更伤信任度。

## 维护约定

- **禁止修改夹具源码**——一旦改动就失去"真实代码"的证据价值
- 允许的例外：仅当目录结构导致误判时，可调整 `project.json` 的 `files`/`include_dirs`
- 每个夹具的 `SOURCE.md` 记录上游、tag、许可证、收录范围、入库改动与参考工具链基准
- 新增夹具须在 `acceptance/lang-fixtures/README.md` 登记
- 测量脚本同时报告"编译行数"与"入库行数"——Go 夹具因 `go.mod` 发现跳过 `*_test.go`，
  两者不同，不可混用

## 混编复用：这五个项目已在参考工具链上编进同一个进程

除作为语言能力边界夹具外，这五个项目**已经在参考工具链上真实混合编译并跑通**，
工程见 [`../mixed-app/`](../mixed-app/README.md)。

| 夹具 | 混编形态 | 链接方式 | 在混编工程里做的真实工作 |
|---|---|---|---|
| `c-expat` | `libexpat.a` | clang 静态库 | 解析 `catalog.xml`，回调累积 3 条 `(name, weight)` |
| `go-gods` | `libgods.a` | go cgo `c-archive` | 同一批条目进红黑树 / 数组列表 / 哈希表 |
| `rust-serde` | `libserde.rlib` → `libserdemod.a` | rustc staticlib | `SeqDeserializer` 读 `Vec<u64>`，`MapDeserializer` 读 `BTreeMap` |
| `cpp-fmt` | `libfmt.a` | clang++ 静态库 | `fmt::format` 渲染报告串 |
| `py-click` | `-lpython3.13` | CPython 嵌入 | `CliRunner.invoke` 执行真实 click 命令 |

复现：`bash acceptance/scripts/build-mixed-app.sh`（退出码 `0`，输出 `MIXED POLYGLOT OK`）。

需要区分两件事：

- **本目录（`lang-fixtures/`）** 测的是**被测编译器**——原样入库、零修改，看 utiny 前端
  在真实工业代码上能走多远。上面的错误数全部来自这一侧。
- **`mixed-app/`** 证明**这五个项目本身健康、可混编**——同一份源码在 clang / clang++ /
  go / rustc / Python 上编进同一个二进制并跑通，产出 `build/baseline.json`。

两边共用同一份开源源码，但结论互不替代：前者失败说明 utiny 能力不足，
后者成功说明基准可靠。

---

# 第二批夹具（2026-12-11 追加）

七个新项目入库，合计 **71160 行**。这一批的定位与第一批不同：

- **第一批**（expat / fmt / gods / serde / click）选的是各语言**最具代表性**的工业库，
  已在 `../mixed-app/` 中编进同一个进程跑通。
- **第二批**选的是**覆盖互补**的库：压缩、哈希、JSON、UUID、错误处理、迭代器工具。
  目的是让修复任务的验证面更宽，避免只对单一项目过拟合。

七个项目全部在参考工具链上**真实编译并运行通过**（不是仅语法检查）：

| 夹具 | 上游 | 语言 | profile | 行数 | 参考工具链实测输出 |
|---|---|---|---|---|---|
| `c-lz4` | lz4 v1.9.4 | C11 | `c11/0.3` | 10187 | `lz4 roundtrip ok: 256 -> 11 -> 256` |
| `c-xxhash` | xxHash v0.8.2 | C11 | `c11/0.3` | 7801 | `xxhash ok: XXH64=2841106137360471477 XXH32=1452949252` |
| `cpp-nlohmann` | nlohmann/json v3.11.3 | C++20 | `cpp20/0.1` | 24612 | `nlohmann ok: sum=10 dump={"a":1,"b":[2,3],"c":{"d":4}}` |
| `go-uuid` | google/uuid v1.6.0 | Go | `go1/0.3` | 1323 | `uuid ok: sum=1330` |
| `rust-anyhow` | dtolnay/anyhow 1.0.95 | Rust | `rust2024/0.1` | 4269 | `anyhow ok: 21 -> 42, -1 -> -2` |
| `py-moreitertools` | more-itertools v10.5.0 | Python | `py3/0.1` | 6061 | `more-itertools ok: 10.5.0 chunked=[[0,1,2],[3,4,5],[6]]` |
| `py-boltons` | mahmoud/boltons 24.0.0 | Python | `py3/0.1` | 16907 | `boltons ok: chunked=... lru=['b','c'] omd=[1,2]` |

复现：`bash acceptance/scripts/verify-second-batch.sh`（7/7 通过）
机读结果：`acceptance/reports/second-batch-2026-12-11.json`

## 第二批的 utiny 现状

| 夹具 | utiny 错误 | 诊断分布 | 距通过 |
|---|---|---|---|
| `c-xxhash` | **1** | `E-PP-INCLUDE-NOT-FOUND`（`stdalign.h`） | 补一个虚拟头即清零 |
| `cpp-nlohmann` | **1** | `E-PP-INCLUDE-NOT-FOUND`（`iosfwd`） | 补一个虚拟头即清零 |
| `rust-anyhow` | **1** | `E-DEP-CYCLE`（crate 名与模块名同名） | 单个判定点即清零 |
| `py-moreitertools` | 10 | `E-PY-UNSUPPORTED` 4 / `E-PY-BIND` 4 / `E-PY-IMPORT-NOT-FOUND` 2 | 内置异常 + 2 个模块 |
| `py-boltons` | 11 | `E-PY-UNSUPPORTED` 5 / `E-PY-IMPORT-NOT-FOUND` 3 / `E-PY-BIND` 3 | 同上 |
| `go-uuid` | 17 | `E-IMPORT-EXTERNAL-UNSUPPORTED` 14 / `E-UNSUPPORTED-FEATURE` 3 | 标准库误分类 |
| `c-lz4` | 75 | `E-C11-SYNTAX` 69 / `E-TYPE-STRUCT-FIELD` 3 / `E-TYPE-INCOMPLETE` 2 | 结构体不完整类型字段 |

三个夹具只差 1 个错误 —— `c-xxhash`（7801 行）、`cpp-nlohmann`（24612 行）、
`rust-anyhow`（4269 行）合计 **36682 行**，只需各修一处即可清零。

## 修复任务清单

本文档只做测量。**可执行的修复任务见
[`../../docs/acceptance/repair-task-list-2026-12-11.md`](../../docs/acceptance/repair-task-list-2026-12-11.md)**，
含 11 条任务的位置、做法、验证命令与完成判据。

## 12 个夹具总览

| 类别 | 夹具 | 合计行数 |
|---|---|---|
| 第一批（已混编验证） | c-expat / cpp-fmt / go-gods / rust-serde / py-click | 68089（编译） |
| 第二批（参考工具链验证） | c-lz4 / c-xxhash / cpp-nlohmann / go-uuid / rust-anyhow / py-moreitertools / py-boltons | 71160 |
| **合计** | 12 个 | **139249** |

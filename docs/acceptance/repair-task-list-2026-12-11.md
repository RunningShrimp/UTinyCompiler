# UTinyCompiler 修复任务清单

本文档面向**接手修复的 agent**。它不解释为什么要修，只给出：改哪里、怎么验证、
什么算完成。每条任务都能独立领取、独立验证、独立关闭。

## 验收标准（所有任务通用）

一条任务算完成，必须同时满足：

1. **目标夹具的 utiny 错误数下降到任务声明的目标值**（见各任务的"完成判据"）；
2. **参考工具链基线不被破坏** —— `bash acceptance/scripts/verify-second-batch.sh`
   与 `bash acceptance/scripts/build-mixed-app.sh` 仍全部通过；
3. **不新增回归** —— `cargo test --workspace` 全绿；
4. **改动局限在任务声明的文件范围内**，不靠改夹具源码或放宽检查来"通过"。

**禁止用以下方式让错误数下降**：修改 `acceptance/lang-fixtures/*/` 下的开源源码、
往夹具里塞垫片头、给夹具换 profile、降低诊断级别。这些都是伪造。

## 项目地图

| 类别 | 位置 | 说明 |
|---|---|---|
| 混合语言工程 | `acceptance/mixed-app/` | 五个开源项目编进同一进程，参考工具链已跑通 |
| 单语言夹具 | `acceptance/lang-fixtures/` | 12 个开源项目，测各前端能力边界 |
| 验证脚本 | `acceptance/scripts/` | 见下方"复现命令" |
| 前端实现 | `crates/utiny-frontend-{c,cpp,go,rust,python,cpreproc}/` | 修复目标 |
| 虚拟标准库 | `crates/utiny-stdlib/resources/{c11,cpp20}_headers/` | 补头文件 |

## 复现命令

```bash
# 前置：构建被测编译器
cargo build --locked --workspace

# 混合语言工程（五个开源项目在同一进程）
bash acceptance/scripts/build-mixed-app.sh

# 单语言夹具：参考工具链健康度
bash acceptance/scripts/verify-second-batch.sh

# 单语言夹具：utiny 能力边界测量
bash acceptance/scripts/measure-lang-fixtures.sh

# 验收执行器
bash acceptance/scripts/run-acceptance.sh
```

## 当前状态快照

12 个单语言夹具在 utiny 下的错误数（`utiny check --max-errors 1024`）：

| 夹具 | 语言 | 行数 | utiny 错误 | 参考工具链 |
|---|---|---|---|---|
| `c-xxhash` | C11 | 7801 | **1** | PASS |
| `cpp-nlohmann` | C++20 | 24612 | **1** | PASS |
| `rust-anyhow` | Rust | 4269 | **1** | PASS |
| `c-expat` | C11 | 16377 | 2 | PASS |
| `cpp-fmt` | C++20 | 16639 | 2 | PASS |
| `py-moreitertools` | Python | 6061 | 10 | PASS |
| `py-boltons` | Python | 16907 | 11 | PASS |
| `go-gods` | Go | 8773 | 16 | PASS |
| `go-uuid` | Go | 1323 | 17 | PASS |
| `py-click` | Python | 10124 | 64 | PASS |
| `c-lz4` | C11 | 10187 | 75 | PASS |
| `rust-serde` | Rust | 16176 | 1024（截断） | PASS |

混合语言工程 `mixed-app`：参考工具链 **PASS**，退出码 0。

---

# 任务列表

## FIX-01　补 `<stdalign.h>` 到 C11 虚拟标准库

- **难度**：低
- **影响**：`c-xxhash` 7801 行从 1 错降到 **0 错**，可直接清零
- **当前诊断**：`src/xxhash.h:1475:67: error[E-PP-INCLUDE-NOT-FOUND]: header not found: stdalign.h`

### 位置

- 虚拟头目录：`crates/utiny-stdlib/resources/c11_headers/`（现有 15 个头）
- 参考同目录的 `stdbool.h` / `stddef.h` 写法

### 做法

新建 `crates/utiny-stdlib/resources/c11_headers/stdalign.h`，按 C11 §7.15 定义
`alignas` / `alignof`（若该 profile 用宏形式，对齐现有头的风格）。

### 验证

```bash
cd acceptance/lang-fixtures/c-xxhash
../../../target/debug/utiny check --manifest project.json --error-format short
# 期望：0 个 error
```

### 完成判据

`c-xxhash` 错误数 = 0，且 `verify-second-batch.sh` 仍全绿。

---

## FIX-02　补 `<iosfwd>` 到 C++20 虚拟标准库

- **难度**：低
- **影响**：`cpp-nlohmann` 24612 行从 1 错降到 **0 错**，可直接清零
- **当前诊断**：`include/nlohmann/json.hpp:25:18: error[E-PP-INCLUDE-NOT-FOUND]: header not found: iosfwd`

### 位置

- 虚拟头目录：`crates/utiny-stdlib/resources/cpp20_headers/`（现有 29 个头）

### 做法

新建 `iosfwd.h`，提供标准库流类型的前置声明（`basic_ostream` / `basic_istream`
及其 `char` / `wchar_t` 特化）。nlohmann/json 只用它做前置声明，不需要完整定义。

### 验证

```bash
cd acceptance/lang-fixtures/cpp-nlohmann
# 需先建 project.json（该夹具是纯头文件库，无自带翻译单元）
cat > project.json <<'JSON'
{
  "schema_version": 2,
  "language_profile": "cpp20/0.1",
  "target": "utiny-vm64-v2",
  "stdlib": true,
  "include_dirs": ["include"],
  "modules": [
    { "id": "probe", "language_profile": "cpp20/0.1", "files": ["probe.cpp"] }
  ]
}
JSON
cat > probe.cpp <<'CPP'
#include <nlohmann/json.hpp>
int main() { auto j = nlohmann::json::parse("{\"a\":1}"); return j["a"].get<int>() - 1; }
CPP
../../../target/debug/utiny check --manifest project.json --error-format short
```

### 注意

`probe.cpp` 与 `project.json` 是**测量夹具**，不是修复手段 —— 它们不改变 nlohmann
源码。修完后请把这两个文件留在夹具目录（供后续复测），并在 `SOURCE.md` 注明。

### 完成判据

`cpp-nlohmann` 错误数 = 0，且 clang++ 基准仍通过。

---

## FIX-03　Rust crate 名与模块名同名被判为自环依赖

- **难度**：中
- **影响**：`rust-anyhow` 4269 行从 1 错降到 **0 错**，可直接清零
- **当前诊断**：`error[E-DEP-CYCLE]: circular module dependency detected: anyhow -> anyhow`

### 位置

- 诊断定义：`crates/utiny-frontend-go/src/go1/packages/prepare_multi_package_go1_bag_fn.rs`
  与 `crates/utiny-frontend-go/src/adapters/compile_go_workspace_project_fn.rs`
  都命中 `E-DEP-CYCLE`，**先确认 Rust 前端实际走的是哪一条**
- Rust 侧：`crates/utiny-frontend-rust/`

### 现象

`rust-serde` 的 `Cargo.toml` 同样带 `[dependencies]` 且 crate 名 = 模块名，
但**不**报自环；`rust-anyhow` 报。两者差异是定位入口：

```bash
diff <(sed -n '1,40p' acceptance/lang-fixtures/rust-serde/Cargo.toml) \
     <(sed -n '1,40p' acceptance/lang-fixtures/rust-anyhow/Cargo.toml)
```

### 做法

找到 Rust 前端构造依赖图时把 crate 自身计入边的位置，排除"crate → 同名模块"
这条自指边。注意不要误伤真正的循环依赖 —— `rust-serde` 必须继续报 0 个
`E-DEP-CYCLE`。

### 验证

```bash
cd acceptance/lang-fixtures/rust-anyhow
../../../target/debug/utiny check --manifest project.json --error-format short
# 期望：0 个 error

cd ../rust-serde
../../../target/debug/utiny check --root . --max-errors 1024 --error-format short \
  | grep -c "E-DEP-CYCLE"
# 期望：0
```

### 完成判据

`rust-anyhow` 错误数 = 0，`rust-serde` 不新增 `E-DEP-CYCLE`。

---

## FIX-04　预处理器 `#if` 表达式整数上限从 i64 扩到 u64

- **难度**：中
- **影响**：`c-expat` 从 2 错降到 **1 错**；同时修掉"虚拟标准库自拒"
- **当前诊断**：`error[E-PP-EXPR]`，触发点是自家头文件
  `crates/utiny-stdlib/resources/c11_headers/limits.h` 的
  `ULONG_MAX 18446744073709551615UL`

### 位置

- `crates/utiny-frontend-cpreproc/src/pp_expr_parser.rs`

### 已测边界

| 字面量 | 结果 |
|---|---|
| `9223372036854775807` | 通过 |
| `9223372036854775808` | 失败 |
| `18446744073709551615` | 失败 |
| `1u` / `1UL` / `1LL` | 后缀不被接受 |

仅在 `#if` 上下文失败，普通表达式上下文正常。

### 波及范围

4 个虚拟头共 6 个宏：limits.h / climits.h 的 `ULONG_MAX`、`ULLONG_MAX`，
stdint.h / cstdint.h 的 `UINT64_MAX`。

### 验证

```bash
cd acceptance/lang-fixtures/c-expat
../../../target/debug/utiny check --manifest project.json --error-format short
# 期望：E-PP-EXPR 消失
# 剩余 1 个 E-PP-INCLUDE-NOT-FOUND: sys/time.h —— 这是宿主头，属独立问题
# （FIX-04 不负责它，但可在同一 PR 里附带说明）
```

### 完成判据

`c-expat` 错误数 = 1（`E-PP-EXPR` 消除），且 `pp_expr_parser` 相关单测全绿。

---

## FIX-05　C++ 虚拟标准库缺 `<cerrno>` 与 `<new>`

- **难度**：低
- **影响**：`cpp-fmt` 16639 行从 2 错降到 **0 错**，可直接清零
- **当前诊断**：2 个 `E-PP-INCLUDE-NOT-FOUND`

### 位置

- `crates/utiny-stdlib/resources/cpp20_headers/`

### 重要约束（已实测）

**用户无法自己绕过这个缺口。** 把 `cerrno.h` / `cerrno` / `new.h` / `new`
放进 `include/` 或 `include_dirs` 均无效 —— 头收集按扩展名白名单过滤：

```rust
// crates/utiny-frontend-cpp/src/cpp20_frontend.rs:14
header_extensions: vec![".hpp", ".hh", ".hxx", ".h"]
```

无扩展名的 C++ 标准头名永远命中不到。**只能改编译器。**

### 做法

补两个虚拟头。同时评估是否需要放宽 `header_extensions` 让无扩展名头可被用户
覆盖 —— 这是独立决策，不必在本任务内做。

### 验证

```bash
cd acceptance/lang-fixtures/cpp-fmt
../../../target/debug/utiny check --manifest project.json --error-format short
# 期望：0 个 error
```

### 完成判据

`cpp-fmt` 错误数 = 0。

---

## FIX-06　C11 前端不支持结构体内不完整类型字段

- **难度**：高
- **影响**：`c-lz4` 从 75 错降到个位数
- **当前诊断**（3 类，共 75 个）

| 诊断 | 数量 | 示例 |
|---|---|---|
| `E-C11-SYNTAX` | 69 | `src/lz4.c:741:2: expected C11 type specifier` |
| `E-TYPE-STRUCT-FIELD` | 3 | `incomplete or recursive struct LZ4_stream_t_internal` |
| `E-TYPE-INCOMPLETE` | 2 | — |
| `E-PP-INCLUDE-NOT-FOUND` | 1 | `header not found: lz4.c` |

### 位置

- `crates/utiny-frontend-c/src/c11/parse_type_specifier_with_quals_fn.rs`
- `crates/utiny-frontend-c/src/c11/parse_top_level.rs`
- `crates/utiny-frontend-c/src/c11/parse_const_unary_fn.rs`

### 建议拆解顺序

1. 先解决 `E-TYPE-STRUCT-FIELD`：结构体字段为**不完整类型**时应延迟到完整定义
   出现后再校验，而非在声明处报错。
2. 再看 `E-C11-SYNTAX` 的 69 个 —— 大概率是同一个根因的级联。
3. 最后一个 `E-PP-INCLUDE-NOT-FOUND: lz4.c` 是 `#include "lz4.c"`（lz4hc.c 复用
   lz4.c 的实现），属独立问题。

### 验证

```bash
cd acceptance/lang-fixtures/c-lz4
../../../target/debug/utiny check --manifest project.json --max-errors 1024 --error-format short
```

### 完成判据

`E-TYPE-STRUCT-FIELD` 与 `E-TYPE-INCOMPLETE` 归零；总错误数 ≤ 10。

---

## FIX-07　Go 标准库包被误分类为"外部远程导入"

- **难度**：中
- **影响**：`go-gods` 16 → 1，`go-uuid` 17 → 3；诊断诚实性同时修复
- **当前诊断**

`go-uuid` 的 14 个 `E-IMPORT-EXTERNAL-UNSUPPORTED` 全是 Go **标准库**包：

```
hash.go:8:2:  external remote import "crypto/md5" is not present in local workspace
hash.go:9:2:  external remote import "crypto/sha1" is not present in local workspace
node.go:8:2:  external remote import "sync" is not present in local workspace
null.go:9:2:  external remote import "database/sql/driver" is not present in local workspace
```

另有 3 个 `E-UNSUPPORTED-FEATURE`（`net` / `time`），这些是**规格边界内的正确拒绝**。

### 位置

- `crates/utiny-frontend-go/src/go1/packages/prepare_multi_package_go1_bag_fn.rs`
- 判定入口：`crates/utiny-frontend-go/src/go1/packages/import_spec.rs`

### 根因

白名单式策略：虚拟标准库包 12 个 + 宿主排除 9 个，两者都不命中的标准库包
一律落入 remote 分支。`encoding/json` 同样中招。

### 做法

区分三类导入，而不是两类：

1. 虚拟标准库包（已有白名单）
2. 宿主依赖包 → `E-UNSUPPORTED-FEATURE`（保持现状）
3. **其余标准库包** → 新诊断码 `E-IMPORT-STDLIB-UNSUPPORTED`，
   文案说明"该标准库包未在确定性 VM 中实现"，而不是"外部远程导入"

诊断诚实性优先于通过率 —— 即使不实现这些包，也不该把用户引向 vendor。

### 验证

```bash
cd acceptance/lang-fixtures/go-uuid
../../../target/debug/utiny check --root . --error-format short
# 期望：E-IMPORT-EXTERNAL-UNSUPPORTED 归零，剩 3 个 E-UNSUPPORTED-FEATURE
```

### 完成判据

两个 Go 夹具的 `E-IMPORT-EXTERNAL-UNSUPPORTED` 归零，且 `E-UNSUPPORTED-FEATURE`
数量不变（不得把宿主包错误放行）。

---

## FIX-08　Python 相对导入被误判为循环导入

- **难度**：中
- **影响**：`py-click` 的 5 个 `E-PY-IMPORT-CYCLE` 全是误报
- **当前诊断**：`from . import util` 被报 `E-PY-IMPORT-CYCLE`，CPython 正常运行

### 最小复现

```python
# pkg/__init__.py
from .core import Core as Core
# pkg/core.py
from . import util
class Core:
    def v(self) -> int: return util.helper()
# pkg/util.py
def helper() -> int: return 7
```

CPython 正常运行；utiny 报循环导入。

### 位置

- `crates/utiny-frontend-python/src/checker/`

### 完成判据

最小复现不再报 `E-PY-IMPORT-CYCLE`；`py-click` 的 cycle 诊断归零。

---

## FIX-09　Rust 语句级 `#[cfg]` 属性不支持

- **难度**：高
- **影响**：`rust-serde` 单文件 807 个语法错误；解锁最大的一块
- **当前诊断**：`E-RUST-SYNTAX` 1023 个，`src/de/value.rs` 占 807 个

### 最小复现

```rust
fn main() {
    let mut x = 1;
    #[cfg(feature = "std")]
    x += 1;        // utiny 报错；rustc 1.99.1 接受
    let _ = x;
}
```

任何位置的属性都按 item 解析。

### 位置

- `crates/utiny-frontend-rust/src/lexer/`（词法层开始）
- 属性的解析入口需先定位

### 验证

```bash
cd acceptance/lang-fixtures/rust-serde
../../../target/debug/utiny check --root . --max-errors 1024 --error-format short \
  | grep -c "E-RUST-SYNTAX"
```

### 完成判据

最小复现通过；`rust-serde` 的 `E-RUST-SYNTAX` 显著下降（目标 < 200）。

---

## FIX-10　Python 内置异常与模块覆盖不足

- **难度**：中（可拆分）
- **影响**：`py-click` 64 → 约 20，`py-moreitertools` 10 → 5，`py-boltons` 11 → 5

### 当前诊断分布

| 诊断 | 性质 | 示例 |
|---|---|---|
| `E-PY-IMPORT-NOT-FOUND` | 虚拟标准库缺模块 | `contextlib` / `queue` / `weakref` / `codecs` / `hashlib` |
| `E-PY-UNSUPPORTED` | **规格边界内的正确拒绝** | `random` / `time` / `os` / `threading` / `socket`（宿主 IO） |
| `E-PY-BIND` | 内置异常未定义 | `name ImportError is not defined` |

### 建议拆成三个子任务

- **FIX-10a**：补 `ImportError` 等内置异常到 checker 的异常表。
  **注意文案**：`E-PY-BIND: name OSError is not defined` 会让用户以为拼错，
  真实原因是"该异常不在确定性 profile 内"。应改成专门的诊断码或改写文案。
- **FIX-10b**：补纯计算模块到虚拟标准库（`contextlib` / `queue` / `weakref` /
  `codecs` / `hashlib`）—— 这些不涉及宿主 IO，可以实现。
- **FIX-10c**：`E-PY-UNSUPPORTED` 属于 SPEC-PY-001 §4 显式排除，**不要"修"**，
  但应确认诊断文案清楚说明了排除原因。

### 完成判据

`E-PY-BIND` 归零；`E-PY-IMPORT-NOT-FOUND` 中的纯计算模块被补齐。
`E-PY-UNSUPPORTED` 数量不得减少（不得放行宿主 IO 模块）。

---

## FIX-11　混合语言工程接入 utiny 构建

- **难度**：高
- **依赖**：FIX-01 至 FIX-10 中对应语言的任务
- **目标**：让 `acceptance/mixed-app/` 能被 utiny 编译，而非仅参考工具链

### 当前状态

`mixed-app` 只在参考工具链上验证过：

```bash
bash acceptance/scripts/build-mixed-app.sh   # 退出码 0
```

它还没有对应的 `project.json`，utiny 无法直接构建。

### 做法

1. 为 `mixed-app` 写 `project.json`，把五个模块映射到各自 profile；
2. 处理跨语言链接：Go 侧 cgo `//export`、Rust 侧 `#[unsafe(no_mangle)]`、
   C++ 侧 `extern "C"` 在 utiny 的 SPEC-ABI-001 下的对应关系；
3. Python 嵌入（`Py_Initialize` / `PyImport_ImportModule`）在确定性 VM 中
   没有对应物 —— 需要决策：排除该阶段，或提供 VM 内的等价实现。

### 完成判据

`utiny` 能构建 `mixed-app` 并产出一个与参考基准（`build/baseline.json`）
一致的结果，或明确记录哪些阶段被排除及原因。

---

# 建议执行顺序

按"解锁量 / 改动成本"排序：

| 顺序 | 任务 | 理由 |
|---|---|---|
| 1 | FIX-01 | 改一个头文件，7801 行清零 |
| 2 | FIX-02 | 改一个头文件，24612 行清零 |
| 3 | FIX-05 | 改两个头文件，16639 行清零 |
| 4 | FIX-03 | 单个判定点，4269 行清零 |
| 5 | FIX-04 | 预处理器一处，同时解锁 C 与 C++ |
| 6 | FIX-07 | 诊断诚实性，不依赖实现新包 |
| 7 | FIX-08 | 误报比漏报更伤信任 |
| 8 | FIX-10a | 内置异常表 + 文案 |
| 9 | FIX-06 | 结构体不完整类型，级联 69 个错误 |
| 10 | FIX-09 | 单个解析点，解锁 800+ 错误 |
| 11 | FIX-11 | 依赖前面所有任务 |

前四个任务合计可让 **53333 行**开源代码在 utiny 下清零。

# 回归防护

每修完一条任务，请确认以下三项仍通过：

```bash
cargo test --workspace                               # 单元测试
bash acceptance/scripts/verify-second-batch.sh       # 参考工具链健康度
bash acceptance/scripts/build-mixed-app.sh           # 混合语言工程
```

`acceptance/lang-fixtures/*/SOURCE.md` 记录了每个夹具的上游、tag、许可证、
收录范围与入库改动 —— **修复过程中不得修改夹具源码**，一旦改动就失去证据价值。

<!-- SuperProject template v0.1.0 -->
# SPEC-PY-001：Python 3.12+（`py3/0.1`）高覆盖工程标准级前端与虚拟标准库规格

| 字段 | 值 |
|---|---|
| 需求 ID | P7-POLYGLOT-PY（M0–M4） |
| 状态 | M0 已批准（2026-12-03） |
| 验收人 | 用户与首席多语言编译器架构师 |
| 来源 | 多语言高覆盖标准扩展需求（2026-12-03）、`ADR-017`、`SPEC-SPI-001`、`SPEC-CHECK-001`、`SPEC-LINK-001` |
| 发布门 | Compiler Oracle + Diagnostics Quality Oracle + Incremental/Parallel Parity + Frontend SPI Contract |
| 技术约束 | Rust 2024（≥ 1.85）、纯编译器边界（零 Harness/Loop/Agent 协议）、经 `LanguageFrontend` SPI 零侵入接入、`utiny.ir.v2` + `utiny-vm64-v2`、零新增第三方 Rust crate、完全离线确定性 |

## 1. Profile 与目标绑定

- Profile 标识：`py3/0.1`（`language_family: "python"`，`ir_version: V2`，`target: "utiny-vm64-v2"`）。
- 源文件扩展名：`.py`；工作区离线发现入口：`project.json` 或 `pyproject.toml`（含 `src/` 布局与根目录包布局，按规范相对路径字典序冻结不可变 `SnapshotId`，严禁联网拉取 PyPI 或读取工作区外文件）。
- 入口契约：`EntrySignaturePolicy::UnitReturn`——主模块顶层语句降级为合成 `main() -> ()`，所有 `print(...)` / `sys.stdout.write(...)` / `sys.stderr.write(...)` 确定性写入 `utiny-vm64-v2` 输出缓冲区，运行退出码与 stdout/stderr 可与原生 `python3` 逐字节比对。

## 2. EARS 验收需求

- **AC-PY-01（离线工作区发现与多模块导入）**：WHEN 用户通过 `--manifest` 或 `--root`（含 `pyproject.toml`）提交多模块 Python 工程，THEN `py3/0.1` 前端 SHALL 离线发现全部包与模块（支持 `__init__.py`、绝对 `import a.b`、`from a.b import c as d`、相对导入 `from .mod import x`、`from ..pkg import y`），向 `utiny graph` 发射模块间 `imports` 边与虚拟标准库 `links_stdlib` 边；遇到缺失模块报 `E-PY-IMPORT-NOT-FOUND`，遇到循环模块导入报 `E-PY-IMPORT-CYCLE`（附完整有序环路径）。
- **AC-PY-02（缩进敏感词法与恢复式语法解析）**：WHEN 源码包含缩进块（`INDENT`/`DEDENT`）、隐式括号内续行（`()`/`[]`/`{}`）、显式反斜杠续行、f-string（含格式说明符如 `:.2f`）、三引号多行字符串、原始字符串 `r"..."`、字节串 `b"..."` 与数字下划线分隔符，THEN 词法与解析器 SHALL 确定性构造 AST，并在遇到缩进混用/语法错漏时通过同步点（行尾/`DEDENT`/`def`/`class`）有界恢复，单次收集多处独立根因诊断且绝不死循环或 panic。
- **AC-PY-03（核心确定性值模型与容器语义）**：WHEN 执行 Python 标量与容器操作，THEN `py3/0.1` 结合 `utiny.ir.v2` `DynValue` SHALL 提供：
  - 确定性任意精度整数（`DetBigInt`，防溢出且受 65,536 位内存预算保护）、IEEE-754 `float`（规范化 qNaN）、`bool`（`int` 子类行为）、`complex`、`None`、`str`（UTF-8 Unicode 码点索引与切片）、`bytes`；
  - `list`（可变序列、负索引、步长切片 `a[i:j:k]`、切片赋值）、`dict`（Python 3.7+ 确定性插入序、`dict | dict` 合并）、`tuple`（不可变可哈希元组）、`set`（确定性插入序集合与集合运算 `|`/`&`/`-`/`^`）；
  - 星号解包赋值（`a, *mid, b = seq`）、链式比较（`0 <= x < n`）、条件表达式、海象运算符 `:=`、以及列表/字典/集合推导式与生成器表达式。
- **AC-PY-04（函数、闭包、装饰器与生成器）**：WHEN 源码定义函数、默认参数、关键字参数、仅位置/仅关键字参数（`/`、`*`）、`*args`/`**kwargs`、嵌套闭包（`nonlocal`/`global`）、`@decorator` 函数/类装饰器（含带参装饰器）及生成器函数（`yield` / `yield from` / `next()` / `StopIteration` / 迭代协议 `__iter__`·`__next__`），THEN 前端 SHALL 通过确定性闭包与显式状态机降级（见 `ADR-017 §2.2`）精确编译并执行，结果与原生 `python3` 逐字节一致。
- **AC-PY-05（类、多继承 C3 MRO 与运算符魔术方法）**：WHEN 源码定义 `class`（含单继承、多继承菱形层次、`super()`、`@staticmethod`、`@classmethod`、`@property`、`@dataclass` 及魔术方法 `__init__`/`__repr__`/`__str__`/`__eq__`/`__lt__`/`__le__`/`__gt__`/`__ge__`/`__hash__`/`__len__`/`__iter__`/`__next__`/`__getitem__`/`__setitem__`/`__contains__`/`__call__`/`__add__`/`__sub__`/`__mul__`/`__truediv__`/`__floordiv__`/`__mod__`/`__neg__`/`__bool__`/`__enter__`/`__exit__`），THEN 编译器 SHALL 在编译期计算并冻结标准 **C3 线性化 MRO**（若层次无法线性化则静态报 `E-PY-MRO-INCONSISTENT`），支持 `isinstance`/`issubclass` 与 `with` 上下文管理器确定性资源清理。
- **AC-PY-06（结构化异常体系）**：WHEN 源码使用 `try`/`except E as e`/`else`/`finally`/`raise`/`raise ... from ...` 与内置异常层次（`BaseException` → `Exception` → `ValueError`/`TypeError`/`KeyError`/`IndexError`/`ZeroDivisionError`/`AttributeError`/`StopIteration`/`RuntimeError`/`AssertionError`/`NotImplementedError`/`OverflowError`）及自定义异常子类，THEN 前端 SHALL 降级至 `utiny.ir.v2` `TryPush`/`ThrowAt`/`CleanupPush`，保证 `finally` 在正常退出、`return`/`break`/`continue` 与异常传播时均严格执行，未捕获异常以确定性 `E-VM-UNCAUGHT-EXCEPTION`（含源范围与异常类型名）终止。
- **AC-PY-07（渐进严格静态检查与 `rustc` 级诊断）**：WHEN 执行 `utiny check` 或 `utiny build`，THEN 前端 SHALL：
  - 对带 PEP 484 / PEP 604 类型标注（`int`/`float`/`str`/`bool`/`None`/`list[T]`/`dict[K, V]`/`tuple[...]`/`set[T]`/`Callable[...]`/`Optional[T]`/`A | B`/`Any`/类名）的代码执行严格静态类型检查（形参、返回值、赋值、容器元素与属性访问）；
  - 对未标注代码执行保守局部类型推断与静态名称/参数个数/控制流/常量安全检查，绝不对合法动态代码产生误报；
  - 覆盖未定义名称（附编辑距离 ≤ 2 拼写纠错 `help:`）、位置/关键字参数不匹配、不可达代码、未使用局部/形参/导入警告（尊重 `_` 前缀）、带返回标注函数的非穷尽返回路径检查、常量除零与常量定长序列越界拦截；
  - 全部警告在 `--deny-warnings` 下升格为 `error` 且阻止 `.utir` 产物发布；全部错误/警告码 100% 通过 `LanguageFrontend::explain_rules()` 覆盖 `utiny --explain CODE`。
- **AC-PY-08（确定性虚拟核心标准库）**：WHEN Python 代码导入下列虚拟标准库模块，THEN 前端 SHALL 离线解析并提供与 CPython 3.12+ 语义一致的纯计算确定性实现（零宿主 IO/时钟/网络/C 扩展）：
  - `math`：`sqrt`/`floor`/`ceil`/`trunc`/`fabs`/`pow`/`fmod`/`sin`/`cos`/`tan`/`atan2`/`log`/`log2`/`log10`/`exp`/`gcd`/`lcm`/`isqrt`/`factorial`/`comb`/`perm`/`isnan`/`isinf`/`isfinite`/`isclose`/`prod`/`pi`/`e`/`tau`/`inf`/`nan`；
  - `itertools`：`chain`/`chain.from_iterable`/`islice`/`count`/`cycle`/`repeat`/`accumulate`/`compress`/`dropwhile`/`takewhile`/`filterfalse`/`groupby`/`zip_longest`/`product`/`permutations`/`combinations`/`combinations_with_replacement`/`batched`/`pairwise`；
  - `functools`：`reduce`/`partial`/`lru_cache`/`cache`/`wraps`/`cmp_to_key`/`total_ordering`；
  - `collections`：`deque`/`defaultdict`/`Counter`/`OrderedDict`/`namedtuple`；
  - `json`：`loads`/`dumps`（含 `sort_keys`/`indent`/`separators`/`ensure_ascii` 核心参数与 `JSONDecodeError`）；
  - `re`：核心确定性正规引擎子集（`match`/`search`/`fullmatch`/`findall`/`finditer`/`sub`/`split`/`compile`/`escape`，支持字符类、量词、非贪婪、分组捕获、锚点 `^`/`$`/`\b`、常见标志 `IGNORECASE`/`MULTILINE`/`DOTALL`，带回溯步数预算防 ReDoS）；
  - `dataclasses`：`@dataclass`（`frozen`/`order`/`eq`/`default`/`field(default_factory=...)`/`asdict`/`astuple`）；
  - `typing`：`Any`/`Optional`/`Union`/`List`/`Dict`/`Tuple`/`Set`/`Sequence`/`Mapping`/`Iterable`/`Iterator`/`Callable`/`TypeVar`/`Generic`/`Protocol`/`Final`/`Literal`/`NamedTuple`/`ClassVar`/`cast`/`overload`/`TYPE_CHECKING`。
  - 附加基础纯计算辅助：`builtins` 完整核心集、`operator`、`heapq`、`bisect`、`string`、`copy`（`copy`/`deepcopy`）、`sys`（仅确定性纯子集：`stdout`/`stderr` 缓冲、`maxsize`、`version_info`、`recursionlimit`）。
- **AC-PY-09（并行与增量字节级等价）**：WHEN 多模块 `py3/0.1` 项目在 `--jobs 1/2/4/8`、冷全量 `--full` 与跨进程暖增量（Early Cutoff）下编译检查与运行，THEN `.utir` 摘要、`utiny graph` 输出、`short`/`human`/`json` 诊断与 VM stdout/stderr SHALL 逐字节完全一致。

## 3. 严格静态检查错误与警告码表（100% 接入 `--explain`）

| 诊断码 | 默认级别 | `--deny-warnings` | 阶段 | 主范围 / 关联范围 | 触发条件 |
|---|---|---|---|---|---|
| `E-PY-LEX` | `error` | N/A | `lex` | 主：非法字面量/字符 | 未闭合字符串、非法转义、非法数字字面量或非法字符 |
| `E-PY-INDENT` | `error` | N/A | `lex` | 主：缩进异常行；关：所属块首行 | 缩进层级不匹配、混用 Tab 与空格或缺少预期缩进块 |
| `E-PY-SYNTAX` | `error` | N/A | `parse` | 主：语法出错记号 | 违反 Python 3.12+ 文法（支持多错误同步恢复） |
| `E-PY-BIND` | `error` | N/A | `type_check` | 主：未定义名称；关：相似符号声明处（编辑距离 ≤ 2） | 引用未绑定名称、提前读取局部变量（`UnboundLocalError` 静态判定） |
| `E-PY-NONLOCAL` | `error` | N/A | `type_check` | 主：`nonlocal` 声明 | `nonlocal` 未命中任意外层闭包作用域或与参数冲突 |
| `E-PY-TYPE` | `error` | N/A | `type_check` | 主：不兼容表达式；关：目标类型标注处 | PEP 484/604 静态类型标注违背（赋值、运算、容器元素） |
| `E-PY-CALL-ARGS` | `error` | N/A | `type_check` | 主：调用点；关：函数 `def` 签名处 | 实参数量不匹配、缺失必选参数、重复/未知关键字参数或标注类型不符 |
| `E-PY-RETURN-TYPE` | `error` | N/A | `type_check` | 主：`return` 表达式；关：`-> T` 返回标注 | 返回值静态类型与函数 `-> T` 标注不兼容 |
| `E-PY-MISSING-RETURN` | `error` | N/A | `type_check` | 主：函数体末尾；关：`-> T` 返回标注 | 声明非 `None` 返回标注的函数存在隐式落底返回 `None` 路径 |
| `E-PY-IMPORT-NOT-FOUND` | `error` | N/A | `import` | 主：`import` 语句 | 导入模块/符号在工作区及虚拟标准库中均不存在 |
| `E-PY-IMPORT-CYCLE` | `error` | N/A | `import` | 主：`import` 语句；关：环路其余导入边 | 模块间存在静态循环导入（附完整拓扑环路径） |
| `E-PY-MRO-INCONSISTENT` | `error` | N/A | `type_check` | 主：`class` 基类列表；关：冲突基类定义 | 多继承层次违反 C3 线性化一致性 |
| `E-PY-CONST-DIV-ZERO` | `error` | N/A | `type_check` | 主：`/`、`//` 或 `%` 运算符 | 编译期可判定的常量零除数或取模 |
| `E-PY-CONST-BOUNDS` | `error` | N/A | `type_check` | 主：常量下标表达式；关：字面量序列定义 | 编译期可判定的定长元组/字面量列表越界索引 |
| `E-PY-UNSUPPORTED` | `error` | N/A | `type_check` | 主：特性/导入节点 | 命中显式排除边界（标注 `recognized_unsupported`） |
| `W-PY-UNUSED-LOCAL` | `warning` | `error` | `type_check` | 主：变量绑定处 | 声明但从未读取的局部变量（`_` 前缀豁免） |
| `W-PY-UNUSED-PARAM` | `warning` | `error` | `type_check` | 主：形参名 | 函数体中未使用的形参（`self`/`cls`/`_` 前缀豁免） |
| `W-PY-UNUSED-IMPORT` | `warning` | `error` | `type_check` | 主：`import` 名称 | 导入但未在模块内引用的符号（`__init__.py` 重导出豁免） |
| `W-PY-UNREACHABLE` | `warning` | `error` | `type_check` | 主：不可达语句首行；关：前驱 `return`/`raise`/`break`/`continue` | 终止语句后的死代码 |
| `W-PY-CONST-CONDITION` | `warning` | `error` | `type_check` | 主：条件表达式 | `if`/`while` 恒真/恒假常量条件（`while True:` 惯用法豁免） |
| `W-PY-DEFAULT-MUTABLE` | `warning` | `error` | `type_check` | 主：默认参数字面量 | 函数签名使用可变默认参数（`=[]`、`={}`、`=set()`） |

## 4. 显式排除边界（`recognized_unsupported`）

遇到以下特性时编译器 SHALL 稳定返回 `E-PY-UNSUPPORTED`（或 `E-UNSUPPORTED-FEATURE`），严禁静默误编译或触发宿主副作用：
- 动态源码执行：`eval()`、`exec()`、`compile()`、`__import__()` 运行期动态路径；
- 元编程改写类结构：自定义 `metaclass`（`__new__`/`__prepare__` 动态改写类字典）、运行期猴子补丁修改模块全局表 `globals()[...]`；
- CPython C 扩展与 FFI：`ctypes`、`cffi`、`.so`/`.pyd` 扩展模块；
- 宿主非确定性 IO 与并发：`open()` 宿主文件读写、`os`/`pathlib`/`shutil`/`subprocess`/`socket`/`http`/`urllib`/`ssl`/`threading`/`multiprocessing`/`asyncio` 宿主事件循环、`time` 墙钟/`random` 宿主熵源（注：`random.Random(seed)` 如不纳入本期虚拟标准库则统一报 `recognized_unsupported`）。

## 5. Given-When-Then 核心场景

### PY-01：装饰器 + 多继承 C3 MRO + 生成器管道多模块正例
- Given 含 `pyproject.toml` 与 `pkg/memo.py`（`@memoize` 装饰器）、`pkg/hierarchy.py`（菱形多继承 `D(B, C)` 调用 `super()`）、`pkg/stream.py`（`yield` + `yield from` 生成器管道）与 `main.py` 的工程
- When 分别用原生 `python3` 与 `utiny build --root . --out app.utir && utiny run --artifact app.utir` 执行
- Then 两者 stdout 与退出码逐字节一致，且 `utiny graph` 正确展示模块依赖边与虚拟 stdlib 边。

### PY-02：PEP 484 静态类型不匹配 + 循环导入多错误恢复
- Given `a.py` 导入 `b` 且 `def scale(x: int) -> int: return "bad"`，`b.py` 导入 `a`
- When 执行 `utiny check --manifest project.json --error-format human`
- Then 单次编译恢复并报告 `E-PY-IMPORT-CYCLE`（完整 `a -> b -> a` 路径）与 `E-PY-RETURN-TYPE`（标注 `expected: int` / `actual: str` 及返回标注位置），零级联噪声，不发布产物。

### PY-03：结构化异常 `try`/`except`/`else`/`finally` 与嵌套 `raise`
- Given 函数在 `try` 内触发除零并被 `except ZeroDivisionError as e:` 捕获、执行 `finally` 清理并再抛出自定义异常由外层捕获
- When 在 `utiny-vm64-v2` 与原生 `python3` 运行
- Then 事件日志 stdout 与退出码逐字节完全一致。

### PY-04：拼写纠错 + 未使用警告 + `--deny-warnings` + 100% `--explain`
- Given 文件含未定义名称 `totla`（作用域存在 `total`）或仅含未使用局部 `tmp = 1`
- When 执行 `utiny check` 与 `utiny check --deny-warnings` 以及 `utiny --explain E-PY-RETURN-TYPE`
- Then 拼写错误附 `help: a local variable with a similar name exists: 'total'`；仅含警告时默认退出码 0、加 `--deny-warnings` 后退出码 1；所有 `E-PY-*`/`W-PY-*` 均产出含正反例的 `--explain` 文档。

### PY-05：并行与跨进程 Early Cutoff 字节级等价
- Given 多模块 `py3/0.1` 工程
- When 分别以 `--full --jobs 1`、`--jobs 4`、暖增量及私有辅助函数体改动后重编
- Then `.utir` 摘要、`graph` 输出、`short`/`human`/`json` 诊断与运行 stdout 逐字节完全一致，且私有改动不触发下游模块重编。

## 6. 五层规格与验收追溯

- **战略层**：通过 `LanguageFrontend` SPI 为 `UTinyCompiler` 引入高覆盖工程标准级 Python 3.12+ 编译能力，验证动态/缩进敏感语言对平台底座的零侵入适配。
- **范围层**：Python 3.12+ 纯计算确定性核心、渐进严格静态检查与 8 个核心虚拟标准库；排除动态 `eval`/`exec`、元类、C 扩展与宿主 IO。
- **结构层**：`pyproject.toml / project.json -> Py3 Lexer (INDENT/DEDENT) -> Recovery Parser -> Binder & Gradual Type Checker + MRO Solver -> Generator State-Machine & DynValue/Exception IR v2 Lowerer -> verify_ir_v2 -> utiny-vm64-v2`。
- **框架层**：复用 `LanguageFrontend`、`DiagnosticBag`、`utiny.ir.v2`（`ADR-017` `DynValue` + `TryPush`/`ThrowAt`/`CleanupPush`）、`v2/linker.rs`、`parallel.rs` 与 `cache.rs`。
- **表现层**：纯编译器 CLI（`short`/`human`/`json` 与 `--explain`）。
- **验收测试 ID**：`TEST-PY-LEX-01`、`TEST-PY-TYPES-01`、`TEST-PY-GEN-DECOR-01`、`TEST-PY-MRO-EXC-01`、`TEST-PY-STDLIB-01`、`TEST-PY-CHECK-01`、`TEST-PY-MOD-GRAPH-01`、`TEST-PY-PARITY-01`、`TEST-PY-REAL-GITHUB-01`。

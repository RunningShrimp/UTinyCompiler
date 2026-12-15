# ADR-017：`utiny.ir.v2` 与 `utiny-vm64-v2` 多语言正交增量扩展、多 Agent 互斥边界与真实开源项目验收基线

- 状态：M0 已批准（2026-12-03，用户确认 `approve_m0_proceed_m1` + `accept_defaults` + `approve_9_repos_and_autoinstall`）
- 编号说明：原任务提示词将本文件暂称为 `ADR-016-ir-v2-polyglot-extensions.md`；因仓库主分支已冻结并提交 [ADR-016-c23-and-go127-standard-alignment.md](./ADR-016-c23-and-go127-standard-alignment.md)（ISO C23 & Go 1.27，commit `6671866`），为遵循不覆盖既有已批 ADR 原则，本文档顺延编号为 **`ADR-017`**，完整承接 M0 IR v2 多语言增量扩展职责。
- 关联规格：[SPEC-PY-001](../../specs/SPEC-PY-001.md)、[SPEC-CPP-001](../../specs/SPEC-CPP-001.md)、[SPEC-RUST-001](../../specs/SPEC-RUST-001.md)、[SPEC-SPI-001](../../specs/SPEC-SPI-001.md)、[SPEC-CHECK-001](../../specs/SPEC-CHECK-001.md)、[SPEC-TYPE-002](../../specs/SPEC-TYPE-002.md)、[SPEC-LINK-001](../../specs/SPEC-LINK-001.md)

---

## 1. 上下文与向后兼容不可变红线

`UTinyCompiler` 现已稳定支持 9 个内置语言 profile（`c0-safe/0.1`、`go0/0.1` 运行于 `utiny.ir.v1` + `utiny-vm32-v1`；`c11/0.2`、`go1/0.2`、`c11/0.3`、`go1/0.3`、`c23/0.4`、`go1.27/0.4`、`minilang/0.1` 运行于 `utiny.ir.v2` + `utiny-vm64-v2`）。

为以**零侵入核心驱动/CLI**的方式扩展高覆盖工程标准级 **Python 3.12+（`py3/0.1`）**、**ISO C++20/23（`cpp20/0.1`）** 与 **Rust 2024（`rust2024/0.1`）**，本 ADR 冻结对 `utiny.ir.v2`、`utiny-vm64-v2` 与 `utiny-core` 离线发现层的**最小正交、严格向后兼容增量扩展**：

1. **既有线格式 100% 不可变**：
   - `TypeTable::new_v2()` 固定前缀槽 `0..=14`（`Unit`..`String`）**永不更改**；
   - `DATA_MODEL_VERSION`、`TYPE_RULES_VERSION`、`NUMERIC_SEMANTICS_VERSION` 保持不变；
   - 所有新增 `TypeKind`、`InstructionV2`、`VmValue`、`StdlibBuiltinOp`、`DiscoveryMode` 均为纯追加 enum 变体；
   - 既有 9 个 profile 生成的 `.utir` / `.utmod` / `.utlib` 与旧版编码产物 100% 原样解码、校验与运行，零回归。
2. **零新增第三方依赖（R5）**：所有新原语（含任意精度确定性整数 `DetBigInt`）完全使用 Rust 2024 `std` 实现，工作区维持 `serde`、`serde_json`、`sha2`、`rayon` 4 个既有直接依赖。
3. **纯编译器红线（C3 / C8.5 / C10）**：严禁向 IR、Driver、CLI 或 JSON 诊断引入任何 Harness/Loop/Agent 控制信封字段；三门新语言严禁在 `utiny-driver` 或 `utiny-cli` 中添加任何语言特化硬编码分支。

---

## 2. `utiny.ir.v2` 与 `utiny-vm64-v2` 最小正交增量原语设计

### 2.1 原语一：带载荷代数枚举 `TypeKind::TaggedEnum`

服务于 Rust 代数 `enum` / `Option<T>` / `Result<T, E>` 与 C++ `std::optional<T>`。

```rust
// crates/utiny-ir/src/v2/types.rs (增量追加)
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TaggedVariantDef {
    pub name: String,
    pub tag: u32,
    pub payload: Vec<TypeId>, // 空 = 单元变体；1+ = 元组或按声明序展平的结构体变体载荷
}

// TypeKind 新增变体:
TaggedEnum {
    nominal_id: NominalId,
    variants: Vec<TaggedVariantDef>,
}
```

- **布局与递归规则**：
  - `size_of` = `align_up(4 + max_variant_payload_size, 8)`（受 `MAX_BY_VALUE_AGGREGATE_BYTES = 65_536` 约束），`align_of = 8`；
  - 允许经由 `Pointer` / `Rc` / `RefCell` / `Slice` 间接自引用（如 `enum List { Nil, Cons(i32, Box<List>) }`），直接按值递归由 `TypeTable::validate()` 拒绝（`E-IR-TYPE-CYCLE`）；
  - `is_comparable`：当且仅当全部变体的全部 `payload` 类型均可比较时为 `true`；
  - `MemoryStore` 序列化使用 `write_opaque_value` / `read_opaque_value`（带尺寸一致性校验，杜绝伪造非法 tag）。
- **运行时值**：`VmValue::TaggedEnum { ty: TypeId, tag: u32, variant_idx: usize, fields: Vec<VmValue> }`。
- **新增指令（3 条）**：
  - `MakeTaggedEnum { ty: TypeId, variant_idx: usize }`：按序弹出 `variants[variant_idx].payload` 个类型化操作数，压入 `ty`。
  - `TaggedEnumTag { ty: TypeId }`：弹出 `ty`，压入 `u32`（活跃变体的 `tag`）。
  - `TaggedEnumPayloadAt { ty: TypeId, variant_idx: usize, field_idx: usize, source: SourceSpan }`：弹出 `ty`，运行期断言活跃 `variant_idx` 匹配（不匹配确定性触发 `E-VM-ENUM-TAG`），压入载荷字段值。

### 2.2 原语二：确定性装箱动态值 `TypeKind::DynValue`（含纯 `std` `DetBigInt`）

服务于 Python 动态对象模型（任意精度整数、`None`/`bool`/`float`/`complex`/`str`/`bytes`/`list`/`tuple`/`dict` 确定性插入序/`set`/`object`+C3 MRO/装箱可调用对象）。

- **类型表条目**：`TypeKind::DynValue`（固定 `size = 8`，`align = 8`；`is_comparable = false`，防止误用作静态 Go `Map` 键；`zero_value = VmValue::Dyn(DynVal::Null)`；内存中以 `write_opaque_value`/`read_opaque_value` 存储）。
- **纯 Rust 确定性任意精度整数 `DetBigInt`**（新建 `crates/utiny-ir/src/v2/bigint.rs`，零第三方 crate）：
  - 符号位 + 小端 base-`2^32` limbs 规范表示（零值恒正、无前导零 limb）；
  - 实现确定性加/减/乘/地板除（Python `//` 向负无穷舍入）与地板取模（`%` 与除数同号）/幂/位运算/移位/比较/十进制与十六进制互转；
  - 硬上限 `MAX_BIGINT_BITS = 65_536`（超限确定性触发 `E-VM-MEMORY-BUDGET`）。
- **运行时值 `VmValue::Dyn(DynVal)`**（所有可变容器存放于 `VmState` 确定性递增 ID 竞技场，计入 `max_memory_bytes`）：
  - `Null` | `Bool(bool)` | `Int(DetBigInt)` | `Float(u64)`（规范 qNaN）| `Complex { re_bits: u64, im_bits: u64 }` | `Str(Vec<u8>)` | `Bytes(Vec<u8>)` | `Tuple(Vec<DynVal>)` | `List(u64)` | `Dict(u64)`（**严格保留插入序**的 `Vec<(DynHashKey, DynVal)>` + 键索引）| `Set(u64)`（确定性插入序）| `Object { class_id: u32, attrs: u64 }` | `Func { function: usize, env: Option<PtrHandle> }`。
- **新增指令（6 条正交指令）**：
  1. `DynBox { from_ty: TypeId }`：将已校验标量/`String`/`Func`/`TaggedEnum` 装箱为 `DynValue`。
  2. `DynUnboxAt { to_ty: TypeId, source: SourceSpan }`：校验运行期标签与整型范围后拆箱为 `to_ty`（否则确定性报 `E-VM-DYN-TYPE`）。
  3. `DynConst { lit: DynLiteral }`：压入常量 `Null`/`Bool`/`BigInt(String)`/`Float(u64)`/`Complex(u64, u64)`/`Str(Vec<u8>)`/`Bytes(Vec<u8>)`。
  4. `DynUnaryAt { op: DynUnaryOp, source: SourceSpan }`：`Neg`/`Pos`/`BitNot`/`Not`/`Truthy`（→ `Bool`）/`TypeTag`（→ `i32`）/`Len`（→ `i64`）/`ToStr`（→ `String`）/`Repr`（→ `String`）/`Clone`。
  5. `DynBinaryAt { op: DynBinaryOp, source: SourceSpan }`：`Add`/`Sub`/`Mul`/`TrueDiv`/`FloorDiv`/`Mod`/`Pow`/`BitAnd`/`BitOr`/`BitXor`/`Shl`/`Shr`/`Eq`/`Ne`/`Lt`/`Le`/`Gt`/`Ge`/`Is`/`Contains`/`GetItem`。
  6. `DynContainerAt { op: DynContainerOp, arity: usize, source: SourceSpan }`：构造 `Tuple`/`List`/`Set`/`Dict`/`Object(class_id)`、列表/字典/集合/属性读写增删改查、切片读写与动态调用 `CallDyn(arg_count)`。
- **架构裁决——Python 生成器（`yield`/`yield from`）前端状态机降级**：
  - 生成器不在 VM 中引入栈式协程（避免与单线程 goroutine 调度器及异常展开栈产生双栈复杂度），而是由 `py3` 前端在编译期转换为显式堆帧对象（保存 `state_pc: i32`、提升局部变量、子迭代器槽）+ 确定性步进函数 `step(gen_obj) -> DynValue`（耗尽时通过 `ThrowAt` 抛出 `StopIteration`）。该方案 100% 复用 `DynValue` + `ThrowAt` + `verify_ir_v2`，完全支持嵌套 `yield from` 与生成器内 `try`/`finally`。

### 2.3 原语三：结构化异常展开（`TryPush`/`TryPop`/`ThrowAt`/`CatchValue`/`RethrowAt`/`ClearException`）与确定性作用域清理钩子（`CleanupPush`）

统一服务于 C++ RAII + `try`/`catch`/`throw`、Python `try`/`except`/`finally`/`raise` 与 Rust `Drop` RAII + `panic!` 展开（与既有 Go `DeferPush`/`DeferRun`/`PanicAt`/`Recover` 严格正交共存，零干扰）。

- **帧状态扩展（`FrameV2`）**：
  - `cleanups: Vec<(usize, usize, Option<PtrHandle>)>`：`(scope_depth, fn_idx, env_ptr)` LIFO 栈；
  - `try_handlers: Vec<TryHandler { catch_block: usize, exc_ty: TypeId, scope_depth: usize, stack_height: usize }>`；
  - `caught_exception: Option<(TypeId, VmValue, SourceSpan)>`；
  - `in_cleanup_unwind: bool`（检测析构/清理期间二次抛出）。
- **新增指令（7 条）**：
  1. `CleanupPush { func_ty: TypeId }`：弹出 0 参 0 返回的已校验 `Func`/`Closure`，绑定当前 `scope_depth` 压入 `frame.cleanups`。
     - 正常 `ScopeExit`：先严格按 **LIFO（构造逆序）** 执行当前 `scope_depth` 的所有清理函数，再释放该作用域栈内存；
     - 正常 `Return`：先严格按 LIFO 执行当前帧全部剩余清理函数，再弹出调用帧；
     - 异常展开 `ThrowAt`：在跳往 `catch_block` 或跨帧向调用方传播前，严格按 LIFO 执行目标 `scope_depth` 之上的全部清理函数！
     - 条件移动/所有权转移（Rust drop flag、C++ 移动掏空）：由前端在局部槽或对象头维护确定性 `bool` 存活标志，清理闭包读取该标志决定是否执行析构体，零须动态改写清理栈。
  2. `TryPush { catch_block: usize, exc_ty: TypeId }`：登记当前块的异常处理器（`catch_block < blocks.len()`，非 `Unit` `exc_ty`）。
  3. `TryPop`：正常离开 `try` 区域时弹出栈顶异常处理器（下溢报 `E-VM-TRY-UNDERFLOW`）。
  4. `ThrowAt { exc_ty: TypeId, source: SourceSpan }`：弹出异常对象并启动确定性栈展开；若已在清理函数展开过程中再次抛出未捕获异常 → 确定性触发 `E-VM-DOUBLE-THROW`（对应 C++ `std::terminate`）；若展开至顶层仍无处理器 → 确定性触发 `E-VM-UNCAUGHT-EXCEPTION`（绑定原始抛出 `SourceSpan`）。
  5. `CatchValue { exc_ty: TypeId }`：在 `catch` 处理器内读取当前捕获的异常值并校验其 `TypeId` 匹配 `exc_ty`（否则报 `E-VM-EXCEPTION-TYPE`）。
  6. `RethrowAt { source: SourceSpan }`：在无匹配 `catch`/`except` 分支或裸 `throw;`/`raise` 时保留原异常对象继续向外层展开。
  7. `ClearException`：异常被 `catch`/`except` 成功处理后清除当前帧的捕获状态。

### 2.4 原语四：确定性引用计数（`TypeKind::Rc`）与内部可变运行期借用检查（`TypeKind::RefCell`）

统一服务于 Rust `Rc<T>` / `RefCell<T>` 与 C++ `std::shared_ptr<T>`。

```rust
// TypeKind 新增变体:
Rc { elem: TypeId },      // size = 8, align = 8, opaque handle
RefCell { elem: TypeId }, // size = 8, align = 8, opaque handle
```

- **`Rc` 运行时语义**：每个非空 `RcCell` 在 `MemoryStore` 中拥有独立 `AllocKind::RcBacking` 分配与 `strong: usize` 计数器（支持可选析构钩子），支持 6 条指令：
  - `RcNewAt { rc_ty: TypeId, mutable: bool, source: SourceSpan }`：弹出 `elem` 写入新分配，`strong = 1`；
  - `RcClone { rc_ty: TypeId }`：`strong += 1`（允许克隆空句柄用于 C++ 空 `shared_ptr`）；
  - `RcDropAt { rc_ty: TypeId, source: SourceSpan }`：`strong -= 1`（若对已释放/计数为 0 的句柄执行 → `E-VM-DOUBLE-FREE`）；`strong == 0` 时标记 `RcBacking` 分配死亡并回收 `live_bytes`（此后任何泄露裸指针解引用确定性触发 `E-VM-DANGLING-PTR`）；
  - `RcDerefAt { rc_ty: TypeId, source: SourceSpan }`：读取 `elem` 值（空句柄报 `E-VM-NULL-DEREF`，已释放报 `E-VM-DANGLING-PTR`）；
  - `RcAsPtrAt { rc_ty: TypeId, out_ptr_ty: TypeId, source: SourceSpan }`：返回指向 `RcBacking` 分配的 `PtrHandle`（服务于 C++ `shared_ptr<T>::operator->` 与 Rust `&T` 解引用）；
  - `RcStrongCount { rc_ty: TypeId }`：返回 `u64` 强引用计数（空句柄返回 `0`）。
- **`RefCell` 运行时语义**：每个 `RefCellState` 维护 `storage: PtrHandle` 与 `borrow_state: i64`（`0` 未借用、`>0` 共享借用数、`-1` 独占可变借用），支持 3 条指令：
  - `RefCellNewAt { cell_ty: TypeId, source: SourceSpan }`：弹出 `elem` 分配存储，`borrow_state = 0`；
  - `RefCellBorrowAt { cell_ty: TypeId, ptr_ty: TypeId, mutable: bool, source: SourceSpan }`：检查借用不变量并更新 `borrow_state`，返回只读或可变 `PtrHandle`；**冲突时确定性返回 `E-VM-REFCELL-BORROW`**（共享+可变、可变+共享、可变+可变）；
  - `RefCellReleaseAt { cell_ty: TypeId, mutable: bool, source: SourceSpan }`：释放借用计数（由 Rust `Ref`/`RefMut` 的 `CleanupPush` 自动保证在作用域退出与展开时执行；不匹配释放报 `E-VM-REFCELL-BORROW`）。

### 2.5 原语五：扩展确定性 `StdlibBuiltinOp` 与 `utiny-core` 离线发现

- `StdlibBuiltinOp` 纯追加确定性原语（纯 `std` 实现，零宿主 IO/时钟）：
  - 数学：`MathLog`、`MathExp`、`MathTan`、`MathAtan2`、`MathRound`、`MathTrunc`；
  - 格式化与 UTF-8：`FormatU64`、`FormatF64Prec`、`Utf8CharLen`、`Utf8DecodeChar`、`Utf8EncodeChar`。
- `crates/utiny-core/src/{project.rs, workspace.rs}` 增量扩展（M1 范围）：
  - 常量 `PY3_PROFILE = "py3/0.1"`、`CPP20_PROFILE = "cpp20/0.1"`、`RUST2024_PROFILE = "rust2024/0.1"`；
  - `DiscoveryMode` 追加 `PyProject`、`CMake`、`CargoToml`；
  - `discover_auto_root` 离线静态识别优先级：`project.json` → `go.mod` → `Cargo.toml` → `pyproject.toml` → `compile_commands.json`（按文件扩展名/标准标志自动区分为 `c11/0.3` 或 `cpp20/0.1`）→ `CMakeLists.txt`；严禁目录逃逸、符号链接与联网拉包。
- **跨模块链接器同步（`crates/utiny-ir/src/v2/{module.rs, linker.rs}`）**：
  - `format_canonical_type`、`merge_type_table` 与 `relocate_function` 完整支持 `TaggedEnum`、`DynValue`、`Rc`、`RefCell` 及所有新增指令的 `TypeId`、`function` 索引与 `catch_block` 重定位。

---

## 3. `verify_ir_v2` / `verify_module_ir_v2` 强制校验负例矩阵（M1 严格 TDD 红→绿）

任何未通过以下校验的 IR 绝不允许进入 `utiny-vm64-v2` 或发布为 `.utir`/`.utmod`：

| 序号 | 负例场景 | 预期稳定诊断码 |
|---|---|---|
| V-01 | `TaggedEnum` 变体列表为空、存在重名变体或重复 `tag` | `E-IR-TAGGED-ENUM` |
| V-02 | `TaggedEnum` 载荷包含越界 `TypeId` 或 `Unit` 类型 | `E-IR-TYPE-ID` / `E-IR-TYPE` |
| V-03 | `TaggedEnum` 存在直接按值自引用循环（`enum Bad { A(Bad) }`）或载荷超 64 KiB | `E-IR-TYPE-CYCLE` / `E-IR-AGGREGATE-SIZE` |
| V-04 | `MakeTaggedEnum` / `TaggedEnumPayloadAt` 的 `variant_idx`/`field_idx` 越界或目标类型非 `TaggedEnum` | `E-IR-TAGGED-ENUM` |
| V-05 | `TaggedEnumTag` 应用于非 `TaggedEnum` 类型或操作数栈类型失配 | `E-IR-TAGGED-ENUM` / `E-IR-STACK` |
| V-06 | `DynBox`/`DynUnboxAt` 使用 `Unit` 或不支持装箱类型，或操作数栈非 `DynValue` | `E-IR-DYN` / `E-IR-STACK` |
| V-07 | `DynContainerAt` 参数个数（`arity`）与操作数栈深度不匹配或缺失有效 `SourceSpan` | `E-IR-DYN` / `E-IR-SOURCE-SPAN` |
| V-08 | `CleanupPush` 提供的 `func_ty` 不是 0 参数 0 返回值的 `TypeKind::Func` | `E-IR-CLEANUP` |
| V-09 | `TryPush` 的 `catch_block` 越界、`exc_ty` 为 `Unit` 或越界、或在非零操作数栈深度上压入处理器 | `E-IR-EXCEPTION` |
| V-10 | `CatchValue` 位于不可达自任何 `TryPush` 的块，或 `exc_ty` 越界/`Unit` | `E-IR-EXCEPTION` |
| V-11 | 经 `TryPush` 跳转至 `catch_block` 时读取仅在 `try` 内部才初始化的局部变量（未在 `TryPush` 前初始化） | `E-IR-UNINIT-LOCAL` |
| V-12 | `Rc`/`RefCell` 元素类型为 `Unit` 或越界 `TypeId` | `E-IR-RC` / `E-IR-REFCELL` / `E-IR-TYPE-ID` |
| V-13 | `RcAsPtrAt` / `RefCellBorrowAt` 的 `out_ptr_ty` 指向元素与 `Rc`/`RefCell` 的 `elem` 类型不匹配，或不可变借用请求可变非 const 指针规则违背 | `E-IR-RC` / `E-IR-REFCELL` |
| V-14 | 运行期 `TaggedEnumPayloadAt` 变体不匹配 | `E-VM-ENUM-TAG` |
| V-15 | 运行期未捕获异常 / 清理中二次抛出 / `RefCell` 借用冲突 / `Rc` 释放后悬垂指针解引用 / 重复释放 | `E-VM-UNCAUGHT-EXCEPTION` / `E-VM-DOUBLE-THROW` / `E-VM-REFCELL-BORROW` / `E-VM-DANGLING-PTR` / `E-VM-DOUBLE-FREE` |
| V-16 | 既有 `utiny.ir.v1` 与既有 9 个 profile `utiny.ir.v2` 产物向后兼容回归 | 100% 零回归 PASS |

---

## 4. 多 Agent 分阶段互斥所有权边界表

| 阶段 / 角色 | 独占可写目录 / 文件 | 只读依赖目录 | 严禁修改范围 |
|---|---|---|---|
| **M1 主控（波次 1）** | `crates/utiny-ir/src/v2/`、`crates/utiny-core/src/{project.rs, workspace.rs}`、`crates/utiny-driver/src/diagnostics.rs`（仅注册 IR/VM 通用核心码，零语言码）、`tests/polyglot_ir_v2.rs` | 全仓只读 | 既有 9 语言前端逻辑、`utiny-cli`、`Cargo.toml`/`Cargo.lock` |
| **M2 子 Agent P（Python）** | `crates/utiny-frontends/src/py3/`、`crates/utiny-frontends/src/stdlib/py3_stdlib.rs`、`tests/py3_*.rs` | `crates/utiny-core`、`crates/utiny-ir`、`crates/utiny-frontends/src/spi.rs` | `utiny-ir`、`utiny-driver`、`utiny-cli`、`cpp20/`、`rust2024/`、`registry.rs`、`lib.rs`、`stdlib/mod.rs`、`Cargo.toml` |
| **M2 子 Agent C（C++）** | `crates/utiny-frontends/src/cpp20/`、`crates/utiny-frontends/src/stdlib/cpp20_stdlib.rs`、`tests/cpp20_*.rs` | `crates/utiny-core`、`crates/utiny-ir`、`crates/utiny-frontends/src/{spi.rs, c11/preproc.rs}`（只读复用） | `utiny-ir`、`utiny-driver`、`utiny-cli`、`c11/`、`py3/`、`rust2024/`、`registry.rs`、`lib.rs`、`stdlib/mod.rs`、`Cargo.toml` |
| **M2 子 Agent R（Rust）** | `crates/utiny-frontends/src/rust2024/`、`crates/utiny-frontends/src/stdlib/rust2024_stdlib.rs`、`tests/rust2024_*.rs` | `crates/utiny-core`、`crates/utiny-ir`、`crates/utiny-frontends/src/spi.rs` | `utiny-ir`、`utiny-driver`、`utiny-cli`、`py3/`、`cpp20/`、`registry.rs`、`lib.rs`、`stdlib/mod.rs`、`Cargo.toml` |
| **M3 主控（合流同步点）** | `crates/utiny-frontends/src/{lib.rs, registry.rs, stdlib/mod.rs}`（仅模块声明与 `FrontendRegistry::builtin()` 注册 3 行）、`tests/{frontend_spi_contract,rustc_diagnostics_parity,compiler_oracle,incremental_parity}.rs` | 全仓只读 | 核验 `crates/utiny-driver/src/`（除通用 IR/VM 码外零语言逻辑）与 `crates/utiny-cli/src/` 零语言硬编码（SHA-256 校验） |
| **M4 主控（差分验收与终审）** | `scripts/acceptance/polyglot-real-projects.sh`、`docs/project/INSTANCE.md`、`docs/research/unknowns.md` | 外部临时目录克隆的 GitHub 仓库（严禁进主仓库） | 严禁篡改第三方开源核心逻辑；严禁未批新增依赖 |

---

## 5. GitHub 真实开源验收项目冻结清单（2026-12-03 实时校验锁定）

所有仓库均在 M4 独立脚本 `scripts/acceptance/polyglot-real-projects.sh` 中按锁定 `commit SHA` 浅克隆至临时目录（`${TMPDIR}/utiny-polyglot-repos`），**严禁提交进本仓库**，并逐项校验原生参考工具链 vs `utiny`（`--full --jobs 1`、`--jobs 4`、暖增量与私有改动 Early Cutoff）的退出码与确定性 stdout/stderr 逐字节等价：

| 编号 | Profile | 仓库 URL | 锁定 `commit SHA`（2026-12-03 实测） | 许可证 | 项目形态与核心验收入口驱动 | 外部原生工具链 |
|---|---|---|---|---|---|---|
| **Py-1** | `py3/0.1` | `https://github.com/TheAlgorithms/Python.git` | `30507bbe41397065728167fb09aa820f9fce8dc7` | MIT | 多模块算法库（`sorts/`、`searches/`、`dynamic_programming/`、`graphs/`、`maths/`）：驱动调用快排/归并、二分、DP、图最短路与数学模块，验证 PEP 484 标注、推导式、生成器、类与虚拟 `math`/`collections` | `python3`（3.12+） |
| **Py-2** | `py3/0.1` | `https://github.com/keon/algorithms.git` | `bd1d152f9ec7331c69be662831610b003b10fc7a` | MIT | 分层多包 Python 工程（`algorithms/{sort,dp,strings,tree,graph}`）：驱动通过包导入 `from algorithms... import ...` 验证多模块拓扑、生成器 `yield`、切片、字典/集合与 `itertools` | `python3`（3.12+） |
| **Py-3** | `py3/0.1` | `https://github.com/hukkin/tomli.git` | `43a86ade8b795c6ef9b4ec53372a607cd1ed426f` | MIT | 含真实 `pyproject.toml` 的多模块纯 Python TOML 解析器（`src/tomli/{__init__,_parser,_re,_types}.py`）：驱动执行离线 `pyproject.toml` 发现并解析嵌套表/数组/字符串/整型/布尔/浮点 TOML 文档与异常错误捕获（日期时间分支按排除边界隔离） | `python3`（3.12+） |
| **Cpp-1** | `cpp20/0.1` | `https://github.com/dropbox/json11.git` | `2df9473fb3605980db55ecddf34392a2e832ad35` | MIT | 含 `CMakeLists.txt` 的多文件生产级 C++ JSON 库（`json11.hpp` + `json11.cpp`）：驱动解析嵌套 JSON、遍历 `object_items`/`array_items` 并序列化 `dump()`，验证 `namespace`、`virtual`/`override`/`final`、`shared_ptr`、`std::move`、RAII 与 `<vector>`/`<map>`/`<string>` | `clang++ -std=c++20` + `cmake` |
| **Cpp-2** | `cpp20/0.1` | `https://github.com/nemtrif/utfcpp.git` | `161c216be03e671dbc0ee8cace084d3d82b18932` | BSL-1.0 | 含 `CMakeLists.txt` 的多头文件 UTF-8 编解码库（`source/utf8/{core,checked,unchecked}.h`）：驱动执行合法 UTF-8 迭代解码/码点往返及非法序列触发 `utf8::invalid_utf8` 异常捕获，验证模板单态化与异常 RAII 逆序析构 | `clang++ -std=c++20` + `cmake` |
| **Cpp-3** | `cpp20/0.1` | `https://github.com/TheAlgorithms/C-Plus-Plus.git` | `2871d800879f6d0042cc6e6700756e4b033da3df` | MIT | 多文件现代 C++ 算法集合（排序/图/DP/数据结构/数学）：驱动跨 TU 链接多个算法实现并输出校验和，验证函数/类模板、命名空间与 `<vector>`/`<array>`/`<algorithm>`/`<cmath>`/`<iostream>` | `clang++ -std=c++20` |
| **Rust-1** | `rust2024/0.1` | `https://github.com/TheAlgorithms/Rust.git` | `976f1cdcdab3fab85301c38b28c28e6c5c503e9a` | MIT | 多模块 `Cargo.toml` 算法工程（零外部依赖子模块 `sorting`/`searching`/`dynamic_programming`/`data_structures`/`graph`/`string`/`math`）：驱动跨模块调用泛型排序/图/DP/字符串算法，验证泛型、Trait 约束、所有权/借用、切片与迭代器 | `rustc --edition 2024` / `cargo` |
| **Rust-2** | `rust2024/0.1` | `https://github.com/rhysd/tinyjson.git` | `2311a07955cca199c73e84ae95b811994767c923` | MIT | 零外部依赖、零 `unsafe` 多文件 Rust JSON 解析与生成器（`Cargo.toml` + `src/{lib,json_value,parser,generator}.rs`）：驱动解析与回写 JSON 文本并校验结构化字段与错误分支，验证代数 `enum`、穷尽 `match`、`Result`/`?`、`macro_rules!`、Trait 与迭代器 | `rustc --edition 2024` / `cargo` |
| **Rust-3** | `rust2024/0.1` | `https://github.com/rust-lang/rustc-demangle.git` | `4023665a9bafb7cd9808033fd76fa50f83b9542c` | MIT / Apache-2.0 | 官方零依赖安全 Rust 符号反修饰器（`Cargo.toml` + 零 `unsafe` 子集 `src/{lib,legacy}.rs`）：驱动反修饰多组 Rust legacy 符号并校验格式化输出，验证多模块 `mod`/`use`、代数 `enum`、切片解析、`Display` Trait 与 `Result`/`?` | `rustc --edition 2024` / `cargo` |

---

## 6. M0 宿主外部工具链探测快照（2026-12-03，macOS arm64）

| 工具 | 当前本机状态 | M4 自动安装策略 |
|---|---|---|
| `git` | 已安装：`git version 2.54.0 (Apple Git-157)` | 就绪 |
| `python3` | 已安装：`Python 3.9.6`（低于目标 3.12+ 语法基线） | M4 脚本自动检测 `< 3.12`，优先经 `brew` 或官方独立构建安装 Python 3.12+ 至临时工具目录（若需交互提权或受阻则暂停上报） |
| `clang++` / `g++` | 已安装：`Apple clang version 21.0.0`（完整支持 `-std=c++20`） | 就绪 |
| `rustc` / `cargo` | 已安装：`rustc 1.98.1` / `cargo 1.98.1`（完整支持 `--edition 2024`） | 就绪 |
| `cmake` | **未安装（MISSING）** | M4 脚本按宿主 OS（`brew install cmake` / `apt-get` / 官方便携 tarball 至 `${UTINY_TOOLS_DIR}`）自动非交互安装 |
| `cargo-llvm-cov` + `llvm-tools-preview` | 已安装：`llvm-tools-aarch64-apple-darwin` + `cargo-llvm-cov` | 就绪 |

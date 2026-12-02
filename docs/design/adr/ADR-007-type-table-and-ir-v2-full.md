# ADR-007：全量 `TypeTable + TypeId`、版本化 IR v2 与校验器规则

## 状态

已批准，2026-12-02（用户 M0 裁决批准）。扩展并承接 `ADR-005`（已批准的 `0.2` 首批设计），不改变 `utiny.ir.v1`、`c0-safe/0.1` 与 `go0/0.1`。

## 背景

`ADR-005` 确立了 `TypeTable + TypeId + IR v2` 的方向，但仅覆盖 `f32`、固定数组和命名结构体。扩展到完整 C11 与 Go 类型系统（多宽度整型、`f64`、复数、位域、柔性数组、联合体、枚举、VLA、安全指针、函数指针、字符串、切片、映射、闭包、接口、通道、泛型）后，必须在不破坏 `utiny.ir.v1` 且保持“非 SSA 类型化 CFG + 强制前置校验”架构纪律的前提下，完整冻结 `TypeTable` 递归定义、IR v2 指令集、校验器负例集合以及增量缓存失效键。

## 决策

### 1. 严格双版本隔离（`utiny.ir.v1` vs `utiny.ir.v2`）

- `utiny.ir.v1` 结构体（`ProgramIr`、`ValueType`、`Instruction`、`verify_ir`、`verify_ir_go0`、`vm::execute`）保持原样，继续服务 `c0-safe/0.1`、`go0/0.1` 与 `utiny-vm32-v1`。
- `utiny.ir.v2` 以独立模块（如 `utiny_ir::v2`）与独立产物格式标识 `"utiny.ir.v2"` 落地，服务 `c11/0.2`、`go1/0.2` 与 `utiny-vm64-v2`。
- `Artifact::decode_and_verify` 根据外层 `format` 字段路由至 v1 或 v2 校验器；严禁将 v2 载荷混入 v1 格式或跳过摘要验证。

### 2. 确定性 `TypeTable` 与 `TypeId` 结构

`TypeId(u32)` 仅在单个快照/产物内有效，跨快照语义匹配与增量比较使用规范化类型签名摘要与限定名，不比较裸 `TypeId` 序号。

`TypeTable` 按确定性拓扑/字典序序列化（内置标量固定在保留前缀槽位，用户与派生类型按 `(kind_tag, canonical_key, definition_file, definition_span_start)` 排序并去重），其规范字节的 SHA-256 记为 `type_table_digest`，聚合布局表的 SHA-256 记为 `aggregate_layout_digest`。

```rust
pub struct TypeId(pub u32);

pub enum TypeKind {
    Unit,
    Bool,
    Int { width: IntWidth, signed: bool },         // I8/U8/I16/U16/I32/U32/I64/U64
    Float { width: FloatWidth },                   // F32/F64
    Complex { elem: FloatWidth },                  // Complex64/Complex128
    String,                                        // Go immutable UTF-8 byte view
    Array { elem: TypeId, len: u64 },              // Fixed [N]T / T[N]
    Slice { elem: TypeId },                        // Go []T
    Struct {
        nominal_id: NominalId,                     // (profile, file/pkg, qualified_name, def_digest)
        fields: Vec<StructFieldDef>,               // name, ty, byte_offset, bitfield: Option<BitFieldSpec>, embedded: bool
        size: u64,
        align: u64,
        has_flex_array: bool,
    },
    Union {
        nominal_id: NominalId,
        fields: Vec<UnionFieldDef>,                // name, ty
        size: u64,
        align: u64,
    },
    Enum {
        nominal_id: NominalId,
        underlying: TypeId,                        // Int type
        variants: Vec<(String, i128)>,
    },
    Pointer {
        target: TypeId,                            // Unit allowed only for C void*
        qualifiers: Qualifiers,                    // const, volatile, restrict, atomic
        allow_arithmetic: bool,                    // true for C object T*, false for C void*/func* and Go *T
    },
    Func {
        params: Vec<TypeId>,
        results: Vec<TypeId>,                      // 0..N results (Go multi-return)
        is_closure: bool,
    },
    Interface {
        nominal_id: NominalId,
        methods: Vec<InterfaceMethodSig>,          // sorted by method name
    },
    Map {
        key: TypeId,                               // verifier enforces is_comparable(key)
        value: TypeId,
    },
    Chan {
        elem: TypeId,
        dir: ChanDir,                              // Both | SendOnly | RecvOnly
    },
    Named {
        nominal_id: NominalId,
        underlying: TypeId,                        // Go `type A B`
        methods: Vec<MethodBinding>,               // (method_name, func_idx, pointer_receiver)
    },
}
```

#### 关键类型映射约定

- **C `typedef` 与 Go 类型别名（`type A = B`）**：在 `TypeTable` 中解析至同一底层 `TypeId`（保持类型同一性），同时在 `AnalysisFacts` 保留别名声明与引用节点，供 `query` 与诊断显示用户源级类型名。
- **Go 泛型（`type Box[T C]`, `func F[T C](...)`）**：在前端完成约束求解（接口方法集、类型并集、`~T` 底层类型匹配、`comparable` 内置约束）与类型推导后，执行**确定性单态化（Monomorphization）**——按规范化类型实参签名生成具体 `TypeId` 与具体 `FunctionIrV2`，避免将未实例化的多态表示渗入 IR v2 与 VM。
- **递归类型规则**：允许经由间接类型（`Pointer`、`Slice`、`Map`、`Chan`、`Func`、`Interface`）形成类型图环；禁止纯按值边（`Array`、`Struct` 非指针成员、`Union`、`Named`）形成有向环。

### 3. `ProgramIrV2` 与指令集

`ProgramIrV2` 包含：
- 元数据：`target`（`utiny-vm64-v2`）、`snapshot_id`、`data_model_version`、`type_rules_version`、`numeric_semantics_version`、`type_table_digest`、`aggregate_layout_digest`。
- `type_table: TypeTable`
- `string_pool: Vec<Vec<u8>>`（C 字符串字面量与 Go 不可变字符串常量池）
- `globals: Vec<GlobalDef>`（包级/翻译单元级静态变量，含初始化表达式或常量字节、`is_const` 标志与初始化顺序）
- `itables: Vec<ITableDef>`（已验证的 `(interface_ty, concrete_ty) -> Vec<func_idx>` 静态虚表）
- `functions: Vec<FunctionIrV2>`（支持多返回值 `results: Vec<TypeId>`、闭包环境类型、局部槽表与基本块 CFG）

指令集按能力域分组（所有可能触发运行时陷阱的指令均强制携带 `source: SourceSpan`）：

1. **标量与常量**：`ConstUnit`、`ConstBool(bool)`、`ConstInt { ty, bits: u64 }`、`ConstFloat { ty, bits: u64 }`、`ConstComplex { ty, re_bits: u64, im_bits: u64 }`、`ConstString(u32)`、`ConstNull(TypeId)`、`ConstFunc(u32)`、`ZeroInit(TypeId)`。
2. **局部槽、全局与栈**：`Local(slot, TypeId)`、`LoadLocal(slot)`、`StoreLocal(slot)`、`LocalAddr(slot)`、`LoadGlobal(gid)`、`StoreGlobal(gid)`、`GlobalAddr(gid)`、`Drop`、`Dup`。
3. **数值运算与显式转换**：`IntOpAt { ty, op, overflow, source }`、`FloatOpAt { ty, op, source }`、`ComplexOpAt { ty, op, source }`、`CompareAt { ty, op, source }`、`Not`、`CastAt { from, to, mode, source }`。
4. **值聚合与位域/联合**：`MakeArray { ty, len }`、`MakeStruct { ty }`、`MakeUnion { ty, field_idx }`、`IndexArrayAt { source }`、`SetArrayElemAt { source }`、`ProjectField { field_idx }`、`SetField { field_idx }`、`ProjectBitField { field_idx }`、`SetBitField { field_idx }`、`ReadUnionFieldAt { field_idx, source }`、`WriteUnionFieldAt { field_idx, source }`。
5. **确定性内存、作用域与指针**：`ScopeEnter`、`ScopeExit`、`StackAlloc { ty, count_on_stack: bool, source }`（支持 C VLA）、`HeapAlloc { ty, count_on_stack: bool, source }`、`HeapFreeAt { source }`、`LoadPtrAt { ty, volatile, atomic, source }`、`StorePtrAt { ty, volatile, atomic, source }`、`AtomicRmwAt { ty, op, source }`、`PtrAddAt { elem_ty, source }`、`PtrDiffAt { elem_ty, source }`、`FieldPtr { field_idx }`、`ElemPtrAt { source }`。
6. **字符串与切片**：`SliceMakeAt { elem_ty, source }`、`SliceSubAt { has_max: bool, source }`、`SliceLen`、`SliceCap`、`SliceGetAt { source }`、`SliceSetAt { source }`、`SliceAppendAt { elem_ty, source }`、`SliceCopyAt { source }`、`StringLen`、`StringIndexAt { source }`、`StringSliceAt { source }`、`StringConcatAt { source }`、`StringDecodeRuneAt { source }`。
7. **映射**：`MapMake { map_ty }`、`MapGetAt { source }`（压入 `value, ok`）、`MapSetAt { source }`、`MapDeleteAt { source }`、`MapLen`、`MapIterNew`、`MapIterNext`（按确定性键序产出 `key, value, has_next`）。
8. **调用、闭包与接口动态派发**：`MakeClosure { func_idx, capture_types }`、`CallDirect { func_idx }`、`CallIndirectAt { sig_ty, source }`、`MakeInterface { iface_ty, concrete_ty, itable_idx }`、`CallInterfaceAt { method_idx, source }`、`TypeAssertAt { target_ty, checked: bool, source }`、`InterfaceTypeId`。
9. **确定性协程与通道**：`ChanMakeAt { chan_ty, source }`、`ChanSendAt { source }`、`ChanRecvAt { checked: bool, source }`、`ChanCloseAt { source }`、`ChanLen`、`ChanCap`、`SpawnGoroutineAt { func_idx, arg_count, source }`、`SelectAt { cases, has_default, source }`。
10. **终结符**：`Return { count }`、`Jump { target }`、`Branch { if_true, if_false }`、`SwitchInt { ty, targets, default }`、`TrapAt { code, message, source }`。

### 4. IR v2 校验器强制拦截规则（禁止未校验 IR 进入 VM）

| 校验项 | 规则 | 稳定错误码 |
|---|---|---|
| 目标与元数据 | `target == "utiny-vm64-v2"`、版本字段有效、`type_table_digest` / `aggregate_layout_digest` 与内容一致 | `E-IR-TARGET` / `E-IR-DIGEST` |
| `TypeId` 边界与规模 | 所有引用 `TypeId` 均 `< type_table.len()`；表项数 ≤ `65_536` | `E-IR-TYPE-ID` |
| 按值无环与深度 | 按值边构成有向无环图；类型嵌套深度 ≤ `64` | `E-IR-TYPE-CYCLE` / `E-IR-TYPE-DEPTH` |
| 按值聚合载荷上限 | 按值传递/存储的数组或结构体大小 ≤ `64 KiB`（延续 `ADR-005` 决策）；`StackAlloc`/`HeapAlloc`/切片受 VM 内存预算控制 | `E-IR-AGGREGATE-SIZE` |
| 字段、位域与柔性数组 | 字段索引合法、偏移对齐与 `ADR-006` 一致、位域宽度合法、柔性数组仅在末尾且不嵌套 | `E-IR-FIELD` / `E-IR-BITFIELD` / `E-IR-FLEX-ARRAY` |
| 指针与限定符 | `PtrAddAt`/`PtrDiffAt` 仅允许 `allow_arithmetic == true`；`void*` 禁止直接解引用 | `E-IR-PTR-ARITH` / `E-IR-TYPE` |
| 映射可比较性 | `Map.key` 必须递归满足 Go 可比较性（拒绝 slice/map/func 及含其的聚合） | `E-IR-MAP-KEY` |
| 接口与 ITable | ITable 中的 `concrete_ty` 存在、`methods.len()` 与接口一致、每个 `func_idx` 签名精确匹配接口方法 | `E-IR-ITABLE` |
| 通道方向 | `ChanSendAt` 拒绝 `RecvOnly`；`ChanRecvAt` 拒绝 `SendOnly`；`ChanCloseAt` 拒绝 `RecvOnly` | `E-IR-CHAN-DIR` |
| 显式转换合法性 | `CastAt` 的 `(from, to, mode)` 组合必须属于合法转换矩阵 | `E-IR-CAST` |
| 栈形、局部槽与初始化 | 每基本块入口/出口操作数栈严格平衡；槽索引 `< MAX_LOCAL_SLOTS (1024)`；所有路径定初始化校验；`ScopeEnter`/`ScopeExit` 配对平衡 | `E-IR-SHAPE` / `E-IR-LOCAL` / `E-IR-UNINITIALIZED` / `E-IR-SCOPE` |
| 来源范围与摘要 | 全部 `*At` 指令的 `SourceSpan` 满足 `start <= end` 且为合法项目相对路径；产物字节 ≤ `16 MiB` | `E-IR-SOURCE-SPAN` / `E-ARTIFACT-SIZE` |

### 5. 增量缓存失效边界扩展

- 词法缓存键（`utiny.lex.v2`）：增加 `language_profile`、`target`、`lex_schema_version`。
- Session 函数体/语义缓存键：在现有 `environment + file + source_digest + function + emit_ir + collect_facts` 基础上，将 `declaration_environment` 扩展为覆盖：全部函数签名、全局变量声明、命名类型/`struct`/`union`/`enum`/`interface`/方法集/泛型定义摘要，以及 `data_model_version`、`type_rules_version`、`numeric_semantics_version`、`type_table_digest`、`aggregate_layout_digest`。
- 任一类型定义、字段顺序、位域宽度、接口方法、泛型约束或数值版本变化，均导致依赖键不匹配并触发保守重算；损坏或版本不符条目按 miss 回退。

## 备选方案

| 议题 | 备选方案 | 优点 | 风险/代价 | 结论 |
|---|---|---|---|---|
| IR 架构 | 直接改为 SSA IR（如 Cranelift 风格） | 利于未来原生优化 | 破坏现有 CFG 校验器、来源回溯与 M1–M6 交付节奏 | 不采用；保持非 SSA 类型化 CFG，与 `ADR-002` 一致 |
| Go 泛型表示 | 在 IR v2 中引入多态类型参数与运行时字典 | 减少单态化代码膨胀 | 大幅增加 IR 校验器与 VM 动态布局复杂度 | 不采用；前端确定性单态化，保持 IR v2 具体类型可静态校验 |
| `utiny.ir.v1` 处理 | 直接升级 v1 结构体字段并加 `#[serde(default)]` | 单套类型定义 | 容易无意破坏 `0.1` 产物摘要、校验规则或向后兼容红线 | 不采用；v1 与 v2 物理模块隔离 |
| C11 隐式转换 | 由 VM 在算术指令内部隐式提升 | 前端代码略少 | 把 C11 语义耦合进共享 VM，破坏前端/IR 职责分离 | 不采用；前端全部降级为显式 `CastAt` |

## 后果

- 正面后果：`utiny.ir.v1` 零风险保留；`utiny.ir.v2` 的每一条新能力（内存、接口、映射、通道、泛型）均可被校验器做完备负例拦截；增量失效键天然覆盖全部类型与布局变化。
- 代价：`utiny-ir` 代码量随 M1–M5 渐进增长，需要按子模块（`v2::types`、`v2::inst`、`v2::verify`、`v2::artifact`）清晰拆分，保持单文件可读性与高行覆盖率（≥ 80%）。

## 验证

- 每个里程碑在 `tests/ir_vm.rs`（或新增 `tests/ir_v2_verify.rs`）中先写 IR v2 校验器负例（红态）再实现（绿态），逐项验证上表全部 12 类 `E-IR-*` 规则。
- 通过 `tests/artifact.rs` 验证 `utiny.ir.v1` 产物解码不受影响且 `utiny.ir.v2` 篡改摘要/类型表均被拒绝。
- 通过 `tests/incremental_parity.rs` 验证全类型变更编辑序列下增量与 `--full` 的严格规范化等价。

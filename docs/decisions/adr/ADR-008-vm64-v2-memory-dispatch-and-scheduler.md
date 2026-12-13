# ADR-008：`utiny-vm64-v2` 确定性句柄内存模型、动态派发与单线程协程调度器

## 状态

已批准，2026-12-02（用户 M0 裁决批准）。定义 `utiny-vm64-v2` 的确定性运行时架构，全程仅使用 Rust `std` 与现有依赖（不引入第三方 crate），并保持 `utiny-vm32-v1` 完整不变。

## 背景

`utiny-vm32-v1` 仅支持栈上按值标量（`I32`/`Bool`），无堆内存、无指针、无动态派发、无并发原语。要完整执行 C11 指针/VLA/联合体/函数指针与 Go 切片/字符串/映射/闭包/接口/通道/协程，同时坚守宪法 C4（绝对确定性、零宿主地址泄露、零随机哈希种子、零宿主线程调度竞态）与安全红线（所有越界、空指针、悬垂指针、死锁均转为可定位运行时诊断而非 Rust panic），必须设计一套自包含的确定性虚拟机运行时。

## 决策

### 1. 确定性句柄 + 偏移内存模型（零宿主地址泄露）

VM 维护一个独立的 `MemoryStore`，按严格单调递增的 `alloc_id: u64`（从 `1` 起；`0` 保留为 `NULL`/`nil`）分配虚拟对象：

```rust
pub struct PtrHandle {
    pub alloc_id: u64,    // 0 = NULL / nil
    pub offset: i64,      // 相对该分配起始的字节偏移（允许 C 尾后一元素指针）
    pub generation: u64,  // 与目标 Allocation::generation 匹配以检测悬垂
}

pub struct Allocation {
    pub alloc_id: u64,
    pub generation: u64,
    pub kind: AllocKind,  // StackScope { gid, frame_id, scope_depth } | Global | Heap | StringConst | SliceBacking | ClosureEnv
    pub readonly: bool,   // true for C const objects, string literals, Go strings
    pub size: usize,
    pub align: usize,
    pub alive: bool,
    pub bytes: Vec<u8>,
    pub provenance: BTreeMap<usize, PtrHandle>, // 8 字节对齐槽位的指针溯源表
}
```

#### 内存安全与生命周期规则

1. **访问前置五重检查**（任一失败立即返回绑定 `SourceSpan` 的确定性 `E-VM-*` 诊断）：
   - 非空检查：`ptr.alloc_id != 0` → 否则 `E-VM-NULL-DEREF`；
   - 存活与代次检查：`alloc.alive && alloc.generation == ptr.generation` → 否则 `E-VM-DANGLING-PTR`；
   - 边界检查：`ptr.offset >= 0 && (ptr.offset as usize).checked_add(access_size).is_some_and(|end| end <= alloc.size)` → 否则 `E-VM-PTR-BOUNDS`；
   - 对齐检查：`(ptr.offset as usize) % access_align == 0` → 否则 `E-VM-PTR-ALIGN`；
   - 只读检查（写操作）：`!alloc.readonly` → 否则 `E-VM-CONST-WRITE`。
2. **指针算术与溯源保护**：
   - C11 允许形成指向数组末尾之后一字节（`offset == alloc.size`）的指针用于比较与回退，但禁止解引用（解引用触发 `E-VM-PTR-BOUNDS`）；算术偏移溢出会触发 `E-VM-PTR-BOUNDS`。
   - 指针相减与大小比较（`<`/`<=`/`>`/`>=`）要求两个指针属于同一存活 `alloc_id`（`NULL == NULL` 相等比较除外），否则触发 `E-VM-PTR-PROVENANCE`。
   - 写入指针值时，在 `bytes` 写入确定性虚拟编码并在 `provenance` 记录真实 `PtrHandle`；向该字节区间写入普通标量字节会清除覆盖范围内的 `provenance` 条目；从无有效 `provenance` 的字节中读取指针并尝试解引用触发 `E-VM-PTR-PROVENANCE`（彻底杜绝通过 `union` 或整数强转伪造指针）。
3. **栈作用域释放与确定性 GC**：
   - **C11 局部变量取址与 VLA**：分配为 `AllocKind::StackScope`；当 `ScopeExit` 或函数 `Return` 时立即置 `alive = false`，使任何逃逸指针立刻变为悬垂指针，后续解引用确定性触发 `E-VM-DANGLING-PTR`。
   - **C11 显式堆释放（若经 `HeapFreeAt`）**：仅允许释放 `AllocKind::Heap` 且 `offset == 0` 且 `alive == true`，否则触发 `E-VM-DOUBLE-FREE`。
   - **Go 逃逸对象/切片底层数组/闭包捕获单元/映射/通道**：分配为 `Heap`/`SliceBacking`/`ClosureEnv`；当自上次回收后累计分配达到固定确定性阈值（`GC_ALLOC_INTERVAL = 1024` 次分配或已占字节 ≥ `max_memory_bytes / 2`）时，在安全点同步执行**确定性标记-清除 GC**（遍历全部活跃协程栈、帧局部槽、全局表、存活通道缓冲区与可达分配的 `provenance`），从不依赖宿主时间或 OS 内存压力。

### 2. 确定性 `map[K]V` 存储与迭代

- 使用 Rust `std::collections::BTreeMap<CanonicalMapKey, VmValue>` 实现（严禁 `HashMap` 与随机哈希种子）。
- `CanonicalMapKey` 对 Go 所有可比较类型定义严格全序：
  - `Bool`、`Int`、`String`（字节字典序）、`PtrHandle`（按 `(alloc_id, offset)`）、`Array`/`Struct`（按元素/字段字典序）、`Chan`/`Interface`（按动态类型 ID 与内容）。
  - 浮点键特殊处理（遵循 Go 规范）：`-0.0` 与 `+0.0` 归并同一键（按 `+0.0` 规范化）；`NaN` 键写入时附带单调 `nan_seq: u64`（确保每次 `m[NaN] = v` 保留独立条目且 `m[NaN]` 查找永不命中，同时迭代序完全确定）。
- 迭代顺序：严格按 `CanonicalMapKey` 升序遍历。Go 规范允许任意迭代顺序，本目标在 `capabilities` 中显式声明 `go1.map_iteration_order = "canonical_sorted"` 以保证比特级可复现。
- `nil` map 读取返回零值与 `ok = false`，`len(nil)` 为 `0`，`delete(nil, k)` 为无操作，写入 `nil` map 触发 `E-VM-NIL-MAP-WRITE`。

### 3. 动态派发（接口、闭包与函数指针）

- **接口值**：表示为 `InterfaceValue { concrete_ty: TypeId, itable_idx: Option<u32>, payload: Box<VmValue> }`（`concrete_ty == TypeId(0)` 表示 `nil` 接口）。
- **方法调用（`CallInterfaceAt`）**：检查非 `nil`（否则 `E-VM-NIL-INTERFACE`），按 `program.itables[itable_idx].methods[method_idx]` 直接定位目标 `func_idx`，压入接收者与实参，进入普通函数调用帧。
- **类型断言（`TypeAssertAt`）**：
  - 断言具体类型：比对 `concrete_ty == target_ty`；
  - 断言目标接口：查预计算的 `(target_iface_ty, concrete_ty)` 静态 ITable 映射；
  - `checked == true`（`v, ok := x.(T)`）失败时返回 `(zero(T), false)`；`checked == false` 失败时触发 `E-VM-TYPE-ASSERT`。
- **闭包与函数指针**：
  - Go 闭包表示为 `ClosureValue { func_idx, env: PtrHandle }`（`func_idx == 0` 为 `nil`），捕获变量存放在 `ClosureEnv` 堆单元中，支持多闭包共享同一可变捕获槽及 Go 1.22+ `for` 循环逐迭代独立捕获槽。
  - C 函数指针表示为 `FuncPtrValue(Option<u32>)`；`CallIndirectAt` 检查非空（`E-VM-NULL-CALL`）与签名匹配（`E-VM-FUNC-SIG`）。

### 4. 单线程确定性协程调度器与通道（`chan` / `select`）

为在零 OS 线程条件下提供完整、可复现的 Go 并发语义，VM 内置协作式单线程调度器：

1. **协程状态**：每个协程拥有单调 `gid: u64`（`main` 固定为 `0`）、独立调用帧栈与操作数栈，状态为 `Ready | BlockedSend(chan_id, val, span) | BlockedRecv(chan_id, checked, span) | BlockedSelect(cases, span) | Finished`。
2. **调度算法**：
   - `ready_queue: VecDeque<u64>` 采用严格 FIFO 轮转。
   - 每个调度轮次运行当前协程最多 `quantum_steps = 64` 步（可在 `RunLimitsV2` 配置并写入 `ExecutionKey` 证据）；时间片耗尽时将当前协程放回 `ready_queue` 队尾。
   - `SpawnGoroutineAt` 分配新 `gid` 并推入 `ready_queue` 队尾（不立即抢占当前协程，顺序完全确定）。
   - `gid == 0`（`main`）正常返回时，按 Go 规范立即结束整个程序执行。
3. **通道实现**：
   - `Channel { id: u64, cap: usize, closed: bool, buffer: VecDeque<VmValue>, send_waiters: VecDeque<Waiter>, recv_waiters: VecDeque<Waiter> }`。
   - 无缓冲（`cap == 0`）：发送方与接收方直接配对交接并唤醒对端推入 `ready_queue`；若无对端则阻塞入队。
   - 有缓冲（`cap > 0`）：未满可直接入缓冲，非空可直接出缓冲，并在状态变化时按 FIFO 唤醒等待者。
   - `close(ch)`：`nil` 通道触发 `E-VM-CLOSE-NIL-CHAN`；重复关闭触发 `E-VM-CLOSE-CLOSED-CHAN`；唤醒全部阻塞接收者（返回零值与 `ok = false`），阻塞发送者与后续发送均触发 `E-VM-SEND-CLOSED-CHAN`。
4. **`select` 确定性选择**：
   - 当多个 `select` 分支同时就绪时，使用纯 `std` 的 **SplitMix64 确定性伪随机索引**，种子仅由 `(total_steps, current_gid, select_site_id)` 派生——既在循环中提供公平性避免饥饿，又在跨主机/跨运行间保持 100% 比特级一致。
   - 无分支就绪且存在 `default` 时执行 `default`；无 `default` 时将协程同时登记到各通道等待队列，首个就绪通道将其原子摘除其余队列并唤醒。
5. **全阻塞死锁即时检测**：
   - 每次切换协程时，若 `ready_queue.is_empty()` 且 `main`（`gid == 0`）尚未 `Finished`（处于阻塞状态），调度器**立即终止**，返回 `E-VM-DEADLOCK`：
     - `primary` 指向 `main`（若 `main` 阻塞）或最小 `gid` 阻塞协程的源范围；
     - `related` 按 `gid` 升序列出所有阻塞协程的阻塞源范围；
     - 绝不挂起进程或依赖超时。

### 5. 有界资源预算（`RunLimitsV2`）

| 预算项 | 默认值 | 上限 | 耗尽诊断码 |
|---|---|---|---|
| `max_steps` | `1_000_000` | `10_000_000` | `E-VM-BUDGET` |
| `max_frames`（单协程） | `256` | `1_024` | `E-VM-FRAME-BUDGET` |
| `max_memory_bytes` | `16 MiB` | `64 MiB` | `E-VM-MEMORY-BUDGET` |
| `max_goroutines` | `256` | `4_096` | `E-VM-GOROUTINE-BUDGET` |
| `quantum_steps` | `64` | `1_024` | 非法配置报 `E-VM-BUDGET` |

## 备选方案

| 议题 | 备选方案 | 优点 | 风险/代价 | 结论 |
|---|---|---|---|---|
| 内存模型 | 线性平坦字节数组（模拟裸整数地址） | 贴近物理机 | 难以区分相邻对象的越界、悬垂指针与跨分配算术；无法精确拦截 `union` 伪造指针 | 不采用；采用 `(alloc_id, offset, gen)` + 溯源表 |
| `map` 存储 | 固定种子自定义 SipHash `HashTable` | 均摊 \(O(1)\) 查找 | 需自行维护哈希表扩容与迭代顺序，复杂度高 | 不采用；优先采用纯 `std` `BTreeMap`，零新依赖、天然有序确定性 |
| `select` 就绪选择 | 总是选择源码顺序第一个就绪分支 | 最简单 | 循环中易导致后续通道饥饿 | 不采用；采用 `(total_steps, gid, site_id)` 驱动的确定性 SplitMix64 |
| 并发执行 | Rust `std::thread` 真实多线程 | 真实并行 | 彻底破坏确定性与可复现证据，死锁难以精确归因 | 否决；违背宪法 C4 |

## 后果

- 正面后果：零宿主地址泄露、零随机种子、零线程竞态、零第三方依赖；全部安全违例与死锁均转化为携带源码位置与快照 ID 的确定性诊断；完美满足 Compiler oracle 与 Agent Harness 的复验要求。
- 代价：内存读写与 `BTreeMap` 查找相比本机指针/哈希存在解释器常量倍开销，受 `RunLimitsV2` 预算护栏控制，定位为确定性语义与验证执行器而非高性能生产运行时。

## 验证

- M3：正反例验证 `E-VM-NULL-DEREF`、`E-VM-DANGLING-PTR`、`E-VM-PTR-BOUNDS`、`E-VM-PTR-ALIGN`、`E-VM-PTR-PROVENANCE`、`E-VM-CONST-WRITE`、`E-VM-DOUBLE-FREE` 与 `E-VM-MEMORY-BUDGET`，并断言重复运行 10 次输出与摘要完全一致。
- M4：验证 `map` 确定性排序迭代、`NaN` 键语义、闭包逐迭代捕获、接口动态派发与 `E-VM-TYPE-ASSERT`/`E-VM-NIL-MAP-WRITE`/`E-VM-NIL-INTERFACE`。
- M5：验证无缓冲/缓冲通道、单向通道、`close`、`select` 确定性复现、`E-VM-DEADLOCK` 即时终止与 `E-VM-GOROUTINE-BUDGET`。

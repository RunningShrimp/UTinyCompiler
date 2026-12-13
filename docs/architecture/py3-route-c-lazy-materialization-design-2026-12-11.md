# py3 route C 设计稿：惰性函数物化（lazy materialization）

- 日期：2026-12-11
- 状态：**DRAFT — 待用户复审后才可实施**（VM/artifact 双改，属大改前置设计）
- 来源：P55 调研（`docs/research/py3-deep-prune-alternatives-2026-12-11.md`）路线 C；用户 2026-12-11 对话框裁决选定
- 基线：HEAD `d2d9bdd`，全仓 152 块 968 passed / 0 failed

## 1. 问题与收益上限（实测）

minimal py3 程序（`def add + print`）的 `.utir` artifact：

| 指标 | 实测值 |
|---|---|
| artifact 字节数 | 14,776,003（14.8 MB） |
| `functions` 数组 | **391 个函数，389 个为 `builtins:` 前缀 prelude**；用户代码仅 `main` + `main:add` |
| 体积主体 | 函数体序列化（JSON 文本 16.5 MB > 文件 14.8 MB，payload 为压缩/二进制编码） |

P55 已裁定：静态闭包裁剪不可行——方法表/类构造器/运算符分派网把全部 prelude def 织进可达集。route C 不再试图「不生成」，改为**不一次加载**。

## 2. 三形态裁定

| 形态 | 思路 | 裁定 |
|---|---|---|
| C1 存储侧惰性 | artifact 主 `functions` 只携带可达集；被 `<builtins>` dict 常量引用的 prelude 函数体移入 side table，VM 首次命中 stub 时物化 | **采纳**（详见 §3） |
| C2 运行时前端回调 | VM miss 时调宿主编译器现场编译源码 | 否决：违反「artifact 只含 IR」与 VM 纯执行器约束；交叉/离线运行环境无编译器 |
| C3 前端两遍保守裁剪 | 编译期按方法表入口做闭包再注入 | 否决：P55 已实测该方法不可判定（类构造器织网），收益回到 392 |

## 3. C1 方案

### 3.1 数据结构

- `ArtifactV2` 增加可选 `lazy_functions: BTreeMap<String, FunctionIrV2>`（键 = prelude 函数全名，如 `builtins:_str_join`；BTreeMap 保证序列化定序 → R4 字节等价可保持）。
- 主 `functions` 数组中，被惰性化的函数替换为 **stub**：`FunctionIrV2 { name: "__lazy:<key>", entry 指向单指令 LazyLoad { key } 块 }`。`LazyLoad` 为新 `InstructionV2` 变体（或复用现有 trap 变体 + 元数据，实施期定）。
- digest 链：`payload_digest` 覆盖 side table；`lazy_functions` 为空表时 artifact 与现行 v2 **字节等价**（向后兼容）。

### 3.2 生命周期

1. 前端 lower 后、serialize 前：`prune_unreachable_functions` 照常执行；随后 `lazy_partition` 把「仅被 dict 常量（ConstFunc→DynBox 注册条目）引用」的函数移入 side table 并留 stub。判定规则 = 引用来源过滤（ConstFunc 边 → lazy 候选；CallDirect/MakeClosure 边 → 必须驻留主表）。驻留集仍需覆盖 `main` 闭包内的真实调用链（现 prune 可达集 ∩ 非 ConstFunc-only）。
2. `verify_ir_v2` 放宽：主表允许 `__lazy:` stub（单指令块白名单）；side table 内函数在**物化时**逐个 verify（校验成本转移，不消失）。
3. VM `step_call` 命中 stub：从 side table 取函数 → verify → 原地替换主表槽位 + 全局索引 remap（stub 槽位即目标槽位，无重排）→ 继续执行。物化是幂等单调的，goroutine 并发物化由 VM 已有锁步模型串行化。

### 3.3 语义保证

- 所有函数体始终在 artifact 内——只是加载时机不同，**运行语义严格无损**（区别于 P55 route A 的窄化）。
- `utiny check`/`graph`/`query` 只看主表：stub 元数据带 `lazy_of: <key>` 供查询层透出；`utiny run` 后结果与现行完全一致（现套件 968 passed 即回归安全网）。

### 3.4 预期收益（估算）

- minimal 程序主表 391 → 约 20–40（main + 真实 CallDirect 链 + stub 壳），side table 350+；artifact 体积随主表近乎线性下降，**估算 14.8 MB → 1–3 MB**（side table 高压缩冗余，单独压缩块收益更高——是否对 side table 独立 zstd 压缩列为实施期决策，涉第三方依赖须 R5 审批，默认不压缩）。
- 大型用户程序收益趋零（用户代码本体占主表）。

### 3.5 改动面（实施清单，TDD 顺序）

1. `crates/utiny-ir/src/v2/artifact_format_v2.rs`：side table 字段 + digest + 向后兼容读取（红态：无 side table 的旧 artifact 仍可读；新格式往返等价）。
2. `crates/utiny-frontend-python/src/lower/lazy_partition_fn.rs`（新）：ConstFunc-only 判定 + 分区 + stub 发射（红态：minimal 程序主表 ≤ 阈值 + side table 非空）。
3. `crates/utiny-ir/src/v2/verify.rs`：stub 白名单（红态：含 stub 的 program verify 通过、任意非 stub 非法体仍拒绝）。
4. `crates/utiny-ir/src/v2/vm/step_call.rs`：物化钩子（红态：LazyLoad 命中后 CallDirect 语义与全量加载逐字节一致——用同一程序全量版/惰性版双跑对拍）。
5. 增量/并行等价回归（R4）：`incremental_parity` + `v03_m5_parallel_incremental` 全绿。
6. 全仓回归 + 容器链。

### 3.6 风险与开放问题

- **R-1**：goroutine 闭包捕获 stub 指针——`MakeClosure` 边按 §3.1 规则留在主表，理论上不触及；实施期需专项对拍测试。
- **R-2**：`--explore-concurrency`/`--miri` 模式读取 functions 的路径（P5.1a/b 套件）需覆盖 stub 物化语义。
- **R-3**：side table 函数的 span/诊断定位（物化时 panic 栈回溯）——stub 元数据需携带原始 `explain_id`/span 摘要。
- **R-4**：verify 放宽是否削弱「只执行经校验 IR」承诺（R4 规则）——物化时逐函数 verify 保留同等强度，但需在 SPEC（diagnostic/spec）同步登记该白名单。
- **开放**：side table 是否随 artifact 加密/签名要求同步演进——当前 artifact 无签名层，暂不涉及。

## 4. 验收计划（实施后）

1. ~~minimal py3 程序 artifact ≤ 3 MB（现 14.8 MB）~~ **作废修订（2026-12-11 实施期实测）**：`__py_mod_builtins`（模块 init）以 **217 条 CallDirect** 执行性调用 prelude 函数（非 ConstFunc 注册），这些被调函数必须驻留主表；级联不动点分区（已实现）只能释放其中 **50** 个函数进 side table。体积主体是 340 个驻留函数（约 43KB/个），side table 仅 17.7KB，stub 化省下的字节被 side table 结构开销抵消——**实测 artifact 14,776,003 → 14,773,907 字节（−2.1KB），收益≈0**。§3.4 的「14.8 MB → 1–3 MB」估算把体积归因于 side table 压缩冗余，与实测（体积归因于 init 执行链驻留函数）不符，按留痕纪律作废。修订后验收：机制正确性（分区/side table 持久化/VM 级联物化/防御诊断/native+LIR 物化）+ 语义无损（双跑逐字节一致）+ `PY3_NO_LAZY=1` 等价开关；体积收益线撤销，待「module init 执行性调用语义收窄」（route A 领地，P55 已证不可判定）有新突破时重启评估。
2. 全仓 ≥968 passed / 0 failed；fmt + clippy `-D warnings` + self-check 绿；容器链 exit 0。
3. `incremental_parity`/并行等价绿；双跑对拍（全量 vs 惰性）确定性一致。
4. 证据文档 `docs/acceptance/evidence/py3-route-c-lazy-<date>.md`。

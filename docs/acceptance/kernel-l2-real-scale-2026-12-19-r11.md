# L2 真实规模验证报告（Linux 7.3.8 + TinyCore 17.1）· r11 · 2026-12-19

- 集成对象：`integrate/l2-fixes-r11` @ `a1f4ab8`（r10 `3a57d52` + 12 个提交：编排者卡 `w9lbd` 的 3 个线性提交，加上工人卡 `w9la` / `w9lc` / `w9le` 的 9 个 cherry-pick；没有合并提交）；验证分支 `verify/linux-7.3.8-tinycore-17.1` 由 `443e9c1`（r10 报告）前进到合并提交 `11a8703`（本轮代码并入）再加本报告提交；本轮标签 `l2-r11`（本地，未推送）。
- 事实来源：各卡证据目录 `fix/w9la`、`fix/w9lc`、`fix/w9le`、`fix/w9lbd`，集成门日志 `fix/i11/`，探针 `rp15/`，编排者底稿 `fix/v08/`，以及第 8.8 节的证据文件。标注：**实测**＝编排者脚本量过；**卡自报并经编排者复核**＝提交说明里的数字，编排者用逐修复红态复核与全量套件独立核对过；**推断**＝有旁证但未直接量；**UNKNOWN**＝没有可靠数据。
- 执行方式：子代理内置通道仍坏；本轮三张修复卡（W9L-A / C / E）由三个显式指定模型的根会话完成（14:11–14:43 提交），编排者完成 W9L-B / D 并负责集成、门禁、验收、探针与报告。

> **L2 门禁（链接产出可引导镜像）未达成。** r11 调试二进制在 810 个 config-l3 C TU 上通过 25 个（与 r10 相同，无回退）。r10 的首错墙 `signal.h:739`（含 550 个 TU）、`cpumask.h:1117`（677）、`ioport.h:363`（587）、`fs.h:2501`（522）、`ratelimit.h:21`（606）、`rbtree_latch.h:72`（563）、`_Generic` 无匹配（650）作为错误已全部消失；通过数没有增加，是因为每个 TU 里都还叠着后面的墙，目前最宽的是 `__builtin_object_size` 未声明（565 个 TU）、变参函数定义（527）、`&extern` 接口对象族（52–667）。新增一项实测：25 个通过前端/中端的 TU 走无入口目标文件通道只产出 5 个 `.o`（8.9）。验收矩阵抓到 r11 引入的一处回归（合法 C 被拒，内核 TU 影响 0），修复已在进行，属 r12。L3、L4 未开始。

## 1. 环境基线表

| 项 | 值 | 来源 |
|---|---|---|
| 宿主 | Windows 10.0.26300 x64，24 逻辑核，15 GB 内存 | 沿用 r10 报告（未重测） |
| Linux 环境 | WSL2 发行版 `Ubuntu` 26.04.1，用户 `admi`；ext4 根 1007 GB，16:18 剩 772 GB | 实测（磁盘） |
| Windows C: / D: 盘 | 沿用 r10 报告（D: 上有 `pagefile.sys`，空闲随宿主内存压力摆动） | 未重测 |
| Rust 工具链 | rustc 1.99.1（`RUSTUP_TOOLCHAIN=1.99.1`） | 实测（门日志） |
| 本机 C 编译器 | Ubuntu clang 21.1.8（经 `ccshim` 让 `cc` 指向它） | 实测 |
| 构建环境变量 | `CARGO_BUILD_JOBS=4`（门禁）/`6`（构建）、`CARGO_PROFILE_DEV_DEBUG=0`、`CARGO_PROFILE_TEST_DEBUG=0`、`CARGO_PROFILE_RELEASE_DEBUG=0`，每棵树单独 `CARGO_TARGET_DIR` | 沿用 r10 报告 |
| 仓库 | 主检出 `F:\workSpace-self\UTinyCompiler`（`main` @ `9d0e22b`，未动）；ext4 克隆 `/home/admi/utiny-work/UTinyCompiler`；验证分支见 8.7 | 实测 |
| 被测对象 | Linux 7.3.8 源码（探针用的是 `orch-probe/kcopy` 下的副本，Makefile 为 `VERSION = 7 PATCHLEVEL = 3 SUBLEVEL = 8`）；config-l3 配置沿用 r9 报告；TinyCore 17.1 | 实测 / 沿用 |
| 内核构建口径 | `clang -std=gnu11 --target=x86_64-linux-gnu`，三个强制包含，都在探针清单的 `forced_includes` 里 | 沿用 r9 报告 |
| 本轮二进制 | 调试 `f313d88e6e34f030`（52,965,008 字节，`bin/utiny-r11-dbg`，15:11:07）；发布 `157bf836679e65eb`（24,686,400 字节，`bin/utiny-r11`，15:16:21） | 实测 |

## 2. 编排台账

### 2.1 集成轮次（r2–r7 沿用 r8 报告第 2.1 节，未重测）

| 轮次 | 头提交 | 发布二进制（字节 / sha16） | 全量测试（目标/通过/失败/忽略） | 行覆盖 |
|---|---|---|---|---|
| r8 | `2cd3f65` | 24502912 / `c0a99f530c65e43d` | 243 / 1675 / 0 / 4 | 82.18% |
| r9 | `39e44f0` | 24645360 / `4684ad43a6d06399` | 252 / 1760 / 0 / 4 | 82.28% |
| r10 | `3a57d52` | 24653760 / `b13c36985356df59` | 258 / 1784 / 0 / 4 | 82.32% |
| r11 | `a1f4ab8` | 24686400 / `157bf836679e65eb` | 268 / 1831 / 0 / 4（15:11:21 → 15:15:44，单次调用） | **82.39%**（130,869 / 158,840；AGENTS.md 原样的单次 `cargo llvm-cov`，391 秒，插桩下同样 268 / 1831 / 0 / 4、`could-not-compile=0`；`fix/i11/lcov-r11.info`） |

### 2.2 本轮修复卡台账（2026-12-19 13:33 – 14:50）

| 卡（分支） | 执行方 | 提交 | 内容 | 集成提交 |
|---|---|---|---|---|
| `w9lbd`（`fix/w9lbd-conversions-addr-of-family`） | 编排者 | `680fb2e` | W9L-B1：指针与函数指针隐式转 `_Bool` | 同哈希（线性） |
| | | `4086745` | W9L-B2：void 函数里 `return <void 表达式>;` | 同哈希 |
| | | `c5ada1d` | W9L-B3：取复合字面量的地址 | 同哈希 |
| `w9lc`（`fix/w9lc-bitfield-store-array-param-offsetof`） | 根会话 C | `a7a5a43` | W9L-C1：经 `->` 再经 `.` 给位域成员赋值 | `4231938` |
| | | `b0771e8` | W9L-C2：typedef 数组类型的形参调整为指针 | `9302ce8` |
| | | `9448640` | W9L-C3：运行期下标的 `__builtin_offsetof` | `23140ee` |
| `w9le`（`fix/w9le-stmt-expr-type-generic-static-assert`） | 根会话 E | `9067852` | W9L-E1：语句表达式按末句定型，`_Generic` 控制表达式委托共享静态定型器 | `aa6f0c7` |
| | | `c3b04f8` | W9L-E2：函数体 `_Static_assert` 条件里的 `sizeof(表达式)` | `c9433ce` |
| | | `8d6a5cb` | 纯测试：更正 W9L-E2 的定位（非内核缺口） | `368c334` |
| | | `547a7bb` | 纯测试：`_Generic` 语句表达式用例改用内核原样拼写 | `a1f4ab8` |
| `w9la`（`fix/w9la-typeof-compound-literal-stmt-expr`） | 根会话 A | `0cb4bba` | W9L-A1：`typeof` 里的复合字面量实参 | `a4c5b85` |
| | | `54740f9` | W9L-A2：`typeof` 的语句表达式操作数 | `5662176` |

四张卡都走编排者的提交门禁（300 行棘轮、卫生、fmt、构建、定向测试、这些目标上的 clippy `-D warnings`），门输出在各卡的 `gate-*.out`。

### 2.3 过程事件（如实）

1. **工人通道**：三个根会话 14:03 起在执行（由谁放行 UNKNOWN，见 r10 报告 2.3 第 2 条），14:11–14:43 各自完成卡并提交，证据齐全。这是第一轮由工人会话完成并落地的修复卡。
2. **验收矩阵抓到一处 r11 回归（BROKE `w9e_e1`，15:50 发现）**：内核 `__is_constexpr` 惯用法用在函数体 `_Static_assert` 里时，r11 把非常量操作数判成“常量”——合法程序被拒（`E-C11-STATIC-ASSERT: static assertion failed: const!`），假断言反而通过；r10 两者都正确。用 r10、r11 与四张卡的二进制二分：只有含 W9L-E2（`c9433ce`）的二进制出错。根因见 4.3。内核影响实测为 0（RP14 与 RP15 的 810 个 TU 都没有 `E-C11-STATIC-ASSERT`）。修复 W9M-4a 已在卡 `w9m4` 上写好（基于 r11），属 r12。
3. **W9L-B4 首次尝试被全量套件否决**：为修 `mm.h:1126…` 的数组成员（R11），第一次尝试把“后面跟 `.` 的标识符”一律登记为取地址，红绿都过，但卡工作树上的全量套件 262 目标 / 1794 通过 / **8 失败**（7 个目标）。补丁存为 `fix/w9lbd/b4-attempt1-rejected.patch`，工作树复原。失败暴露出三条独立的缺口：位域成员经指针赋值（W9L-C1 已修）、内存路径赋值不做指针转换、数组在条件语境不退化（后两条即 W9M-1）。
4. **红态证据的基线**：回归修正是 r10 基线的卡 `w9lbd` 上开始写的，而引入回归的提交只在 r11 里。为了让红态落在真正出错的代码上，16:09 把未提交的测试与修复搬到基于 r11 的新卡 `w9m4`（同一工作树、同一目标目录）。
5. **`kernel/user` 的首错前移**：`signal.h:739`（r10）→ `sections.h:159`（r11，`cannot convert char[1] to unsigned long`，即 R13）；错误数仍是 201（采集上限，饱和数）。
6. **侦察中作废的探测（编排者自己的错）**：R6 的前置探测第一版把类型名当表达式用进宏（clang 报 `expected expression`），且 `g` 的返回类型与成员不符，13 条结果作废后重写；r07/r12 两个类推程序本身不是合法 C，已弃用；p03 只在 rc≠0 时打印，漏看了 clang 的 `-Wpedantic` 警告（B2 的说明已据此改写：`return <void 表达式>;` 是 GNU 扩展，严格 profile 保持报错）。
7. **目标文件通道是第一次量**：r10 及之前的报告只量到前端/中端（`check`）。本轮加了 EP1（8.9），发现通过 `check` 的 25 个 TU 里只有 5 个能经 c11-emit 产出 `.o`。
8. **RP15 与 cargo 不重叠**：RP15 期间没有跑任何 cargo（卡都等 `RP15-DONE` 标记），计时数据干净（第 6 节）。

### 2.4 对 r10 报告的勘误

1. **R6 的根因写错了**。r10 报告 4.1 写“解引用‘指向函数指针的指针’后类型没少一层……成因推断为同一处（未读码确认）”。实测（16:15，13 个 clang 全通过的探针）：r11 上**没有任何拼法能声明出“指向函数指针的指针”类型的变量**——`rcu_callback_t *pp` 被原生 profile 的 `parse_pointer_stars` 折叠成函数指针类型（注释原文："Function typedefs model the function type as a function pointer; a `*` over one denotes the function pointer itself"），于是 `&(rhp->func)` 转不进去，报 `cannot convert void (*)(struct callback_head*)* to void (*)(struct callback_head*)`；另一条路 `typeof(&(gh->func))` 被声明通道 `typeof` 定型器的 `&` 规则（操作数是 `FuncPtr` 就保持不变）同样折叠。根因是类型模型把“函数类型”和“函数指针类型”都表示成 `C11Type::FuncPtr`，两处定型各自用了一条猜语义的规则。r10 的说法作废。
2. **R12 的依据写错了**。r10 报告 4.1 R12 写“`return <void 表达式>;` 未按 C11 6.8.6.4p1 接受”。C11 6.8.6.4p1 不允许这种写法；clang 与 gcc 把它当扩展接受，`-std=c11 -pedantic` 给出 `void function should not return void expression` 警告。r11 只在原生（GNU）profile 下接受，严格 profile 保持报错。
3. **r10 报告 2.3 第 10 条的后续**：发给 W9L-E 会话的更正被采纳（`368c334` 把函数体 `_Static_assert` 的 `sizeof(表达式)` 明确为非内核缺口）；但为它写的修复（W9L-E2）引入了 2.3 第 2 条的回归。内核影响为 0 的结论不变。
4. **结构性问题（审查债，r10 未记）**：同一套 C 规则现在有三份实现——声明通道的常量求值器、声明通道的 `typeof` 定型器、函数体静态定型器 `expr_static_ty`，三者的三元式指针规则互不相同（只有第一份是对的）；W9L-A2 与 W9L-E1 各带一个 token 级的语句扫描器。回归正是从这个裂缝里出来的。

## 3. 分级进度表

| 级别 | 状态 | 依据 |
|---|---|---|
| L0 环境探测与基线复现 | 完成 | 第 1 节环境表 |
| L1 单 TU 压力探测 | 完成 | K 系列缺口清单与最小复现 |
| L2 整树接入 | **部分** | 前端/中端：config-l3 的 810 个 C TU，r10 通过 25 个（RP14），r11 通过 25 个（RP15，freestanding 清单，0 panic / 0 超时）；目标文件通道：25 个里产出 5 个 `.o`（EP1）；**链接产出可引导镜像：未达成** |
| L3 可启动内核 | 未开始 | 被 L2 门禁阻断 |
| L4 用户态与桌面 | 未开始 | 同上 |

L2 门禁未达成的阻断（RP15 实测；“首错”＝该 TU 第一条非 asm goto/变参错误，共 701 个 image+boot TU；“含”＝全量诊断里出现该错误的 TU 数，取自逐 TU 诊断而不是前 60 条的截断）：

1. `__builtin_object_size` 未声明（`uaccess.h:399/496/543/567`、`ucopysize.h:47`）：含 **565** 个。未侦察。
2. 变参函数定义（`fs.h:2414` `super_set_sysfs_name_generic(…, const char *fmt, …)`，连带 `__builtin_va_end` 与 `use of uninitialized local variable args`）：含 **527** 个。已裁决支持，未实现（`fix/va1/PLAN.md`）。
3. `&extern` 接口对象族（R9）：`sched.h:2490/2505` 的 `runqueues` 含 667、`fs.h:2485` / `mnt_idmapping.h:30` 的 `nop_mnt_idmap` 含 521、`pid.h:320/326` 的 `init_pid_ns` 含 319、`cred.h:397` 的 `init_user_ns` 含 275（首错 **72**）、`bio.h:366` 的 `fs_bio_set` 含 52（首错 8）。W9M-3 在修。
4. R6 `rcupdate.h:1197`（`READ_ONCE` 作用于函数指针成员）：首错 38 + 38，含 **663**。
5. R11 `mm.h:1126…1272` 局部结构体的数组成员：含 464（按消息 475）。
6. R13 `sections.h:159…`（`extern char _sdata[]` 转整数）：首错 **154**，含 419。W9M-2 在修。
7. `mm.h:4169` `conflicting types for '__init_begin'`：含 369；`seq_file.h:129` `__builtin_strlen` 未声明：含 356。均未侦察（报告位置在函数边界附近，真实位置 UNKNOWN）。
8. R15 `__builtin_return_address`（`ftrace.h:1177`、`sockptr.h:122/136`）含 204、`__builtin_frame_address`（`stacktrace.h:96`、`perf_event.h:1602`）含 128（首错 **74**）。需要 IR 支持。
9. `irq_work.h:32` `struct __call_single_node has no field u_flags`：含 215；`uio.h:376` `struct iov_iter has no field ubuf`：含 130。未侦察。
10. `__func__` 未声明（`unknown identifier __func__`）：含 66（其中 7 个 TU 以它为首错）。
11. `apic.h:253` `E-CHECK-MISSING-RETURN`（`static inline u32 native_apic_msr_read(u32 reg) { BUG(); }`，`BUG()` 不返回）：首错 **28**，含 42；另有 `rmap.h:295/307`、`swapops.h:346` 各含 50。
12. `pci.h:625` `array designator index 20 out of bounds for length 6`：首错 16，含 24。未侦察。
13. 小聚类（未侦察）：`efi.h:1127`（7）、`node.h:53`（5）、`filter.h:1846`（4）、`memory-tiers.h:111`（3）、`hdreg.h:58`、`ipv6.h:1030`、`sha3.h:119`、`realmode.h:86`（各 2）。
14. 只剩 asm goto / 变参错误的 TU：38 个（image 35、boot 2、vdso 1；r10 为 30）——AG-3 与变参落地后才可能通过。
15. 接入项：宿主工具 41 个 TU（39 个缺 libc 头文件路径，2 个 `E-UNSUPPORTED-FEATURE`）与 vdso 5 个。

## 4. 缺口清单

### 4.1 r10 报告的 15 条根因在本轮的状态

| ID | 构造 | 状态（RP15 实测，含该错误的 TU 数 r10 → r11） |
|---|---|---|
| R1 | `typeof(_do_alloc) _res;`，实参里有 `(kmalloc_token_t){}` | 已修（W9L-A1）：错误 179 → 0（171 个 TU 在同一位置仍有 `W-UNUSED-PARAM` 警告） |
| R2 | `typeof(({ … }))`（`container_of(READ_ONCE(ptr), …)`） | 已修（W9L-A2）：550 → 0 |
| R3 | 指针 / 函数指针 → `_Bool` | 已修（W9L-B1）：587 / 522 → 0 |
| R4 | 经 `->` / `.` 给位域成员赋值 | 已修（W9L-C1）：538 → 34（剩余形状未侦察） |
| R5 | `_Generic` 控制表达式为语句表达式 | 已修（W9L-E1）：含 `E-C11-GENERIC-NO-MATCH` 的 TU 650 → 0 |
| R6 | `rcu_callback_t func = READ_ONCE(rhp->func);` | 未修：663 → 663；根因已更正（2.4 第 1 条），编排者卡 `w9m4` 的第二个提交（W9M-4b） |
| R7 | typedef 数组类型作形参 | 已修（W9L-C2）：677 → 0 |
| R8 | `&(struct path){…}` | 已修（W9L-B3）：522 → 0 |
| R9 | `&nop_mnt_idmap`、`&runqueues` 等 extern 接口对象 | 未修：不变；W9M-3（K1） |
| R10 | 文件作用域初始化式引用 extern 接口对象 | 未修；W9M-3（K2） |
| R11 | 局部结构体的数组成员在初始化式里退化 | 未修：464 → 464；W9M-1 只修它暴露出的两条侧缺口（内存路径赋值的指针转换、数组在条件语境退化），主缺口待做 |
| R12 | `return void_fn(…);` | 已修（W9L-B2）：606 / 57 → 0；依据更正见 2.4 第 2 条 |
| R13 | `(unsigned long)_sdata` | 未修：419 → 419；W9M-2 |
| R14 | `offsetof(T, node[idx])` | 已修（W9L-C3）：563 → 0 |
| R15 | `__builtin_frame_address` / `__builtin_return_address` | 未修：128 / 204，不变；需要 IR 支持 |

### 4.2 本轮新量出的墙（RP15 全量诊断；均未侦察，位置取自内核副本 `orch-probe/kcopy`）

| ID | 位置 | 内核代码 | 含的 TU 数 | 备注 |
|---|---|---|---|---|
| N1 | `uaccess.h:400`、`:497`，`ucopysize.h:47` | `WARN_ON_ONCE(ksize > __builtin_object_size(dst, 1))`、`int sz = __builtin_object_size(addr, 0);` | 565 | 内建未声明；内核只在 `sz >= 0 && sz < bytes` 一类条件里用它的结果 |
| N2 | `fs.h:2414` | `static inline void super_set_sysfs_name_generic(…, const char *fmt, …)` | 527 | 变参函数定义（已裁决，未实现） |
| N3 | `mm.h:4169` | `conflicting types for '__init_begin'` | 369 | 真实位置 UNKNOWN |
| N4 | `seq_file.h:129` | `seq_write(m, s, __builtin_strlen(s));` | 356 | 函数体里的 `__builtin_strlen` 未声明 |
| N5 | `irq_work.h:32`、`uio.h:376` | `*work = IRQ_WORK_INIT(func);`、`*i = (struct iov_iter){ .iter_type = ITER_UBUF, … }` | 215 / 130 | 匿名成员 `u_flags`、`ubuf` 被报为不存在的字段 |
| N6 | 多处 | `__func__` | 66 | 预定义标识符未实现 |
| N7 | `pci.h:625` | `array designator index 20 out of bounds for length 6` | 24 | 真实位置 UNKNOWN |

### 4.3 r11 引入的回归：函数体 `_Static_assert` 里的 `__is_constexpr`（W9M-4a 在修）

- 现象：`int f(int l, int h) { _Static_assert(!__is_constexpr((l) > (h)), "const!"); … }`（`include/linux/const.h` 原样宏）在 r11 上报 `E-C11-STATIC-ASSERT: static assertion failed: const!`；clang rc=0，r10 rc=0。反过来 `_Static_assert(__is_constexpr((l) > (h)), "fires")` 应当失败，r11 却通过。
- 根因（读码确认）：W9L-E2 把函数体 `_Static_assert` 里的 `sizeof(<表达式>)` 交给函数体静态定型器 `expr_static_ty` 折叠；它的 `static_ternary_ty` 与三元下降 `lower_ternary_branches` 对“两个指针分支”用的是同一条错规则——先取对象指针类型让它压过 `void *`，再判空指针常量。于是 `8 ? (void *)((long)(x) * 0l) : (int *)8` 不论 `x` 是否常量都被定成 `int *`（解引用得 4），而 C11 6.5.15p6 与 clang 21.1.8 实测是：空指针常量取另一支的类型，其余 `void *` 与对象指针的混合取 `void *`（解引用得 1）。声明通道的常量求值器本来就是对的，所以 r10 和文件作用域不受影响。
- 影响：内核 TU 0（RP15 无 `E-C11-STATIC-ASSERT`）；片段矩阵 780 条里 BROKE 1 条。
- 修法（卡 `w9m4`，未提交）：两处共用一个“两个指针分支的结果类型”函数，按 clang 实测的顺序调用。声明通道 `typeof` 定型器的 ISO 三元式只取 then 支的类型（`typeof(c ? (int *)q : p)` 得 `int *`），是另一处独立缺口，本次不改。

### 4.4 其余缺口（沿用并更新）

1. 变参（N2）；asm goto 的 LIR 与 c11-emit 渲染（AG-3）；SPEC-STD-001 的 asm goto 条款修订；无入口 `--emit obj` 的规格条目；16 位 realmode 目标；宿主工具清单的 libc 头文件路径；寄存器钉扎不被任何 codegen 遵守。
2. r11 上仍红的 clang 干净片段 12 个（源码与首错见 `kernel-l2-r11-snippets.txt`；r10 为 13 个，`w9t_12` 已通过）：`w9t_01`（`struct folio*` → `struct list_head*`）、`w9t_03`（`E-IR-SHAPE`）、`w9t_14` / `w9t_20`（`extern __typeof__(f) alias;`）、`w9s_07` / `w9s_08`（`(const char (*)[32])p` 抽象声明符）、`w9s_15`（`__builtin_va_arg`）、`w9s_18`（数组成员作实参，同 R11）、`w9s_20`（文件作用域初始化式里的 extern 数组，同 R10 / R13）、`w9s_21`（经匿名结构的位域）、`w9m_11`（匿名 union 里的标量成员）、`w9_39`（局部槽位上限 1024）。
3. 目标文件通道（c11-emit / LIR）的墙（8.9 首测）：间接调用与函数值（25 个 TU 里 13 个）、动态文件作用域初始化式（4 个）、生成的 C 被 clang 拒绝（3 个）；此前还量到位域结构体成员与返回聚合体的调用不可下降到 LIR（`E-LIR-UNSUPPORTED-TYPE`）。只量未修，需立项。
4. 已知差异（未变）：`(struct point){1,2}.y` 语法错误；数组成员的初始化式不支持花括号省略；`p ? p : b`、`p == b`、`p + b`（数组与指针混用）clang 接受、utiny 拒绝且不带位置；数组 → `_Bool` / 整数的隐式转换；`typeof((T){…})` 的数组长度不随初始化式补全；`typeof` 定型器的二元合成对混合类型一律给 `int`。

## 5. 修复提交列表

`3a57d52..integrate/l2-fixes-r11` 共 **12** 个提交（清单与改动量见证据 `kernel-l2-r11-commits.txt`）；Cargo.toml / Cargo.lock 相对 r10 无变化（diff 0 行）。

| 提交 | 内容 | 测试目标（用例数） | 红态复核：放到父提交上失败/总数 |
|---|---|---|---|
| `680fb2e` | W9L-B1 指针与函数指针隐式转 `_Bool` | `c_ptr_to_bool`（4） | 3 / 4 |
| `4086745` | W9L-B2 void 函数里 `return <void 表达式>;` | `c_return_void_expr`（6） | 3 / 6 |
| `c5ada1d` | W9L-B3 取复合字面量的地址 | `c_addr_of_compound_literal`（4） | 3 / 4 |
| `a4c5b85` | W9L-A1 `typeof` 里的复合字面量实参 | `c_typeof_compound_literal_arg`（4） | 3 / 4 |
| `5662176` | W9L-A2 `typeof` 的语句表达式操作数 | `c_typeof_stmt_expr`（6） | 5 / 6 |
| `4231938` | W9L-C1 位域成员经 `->` / `.` 赋值 | `c_bitfield_store_through_pointer`（5） | 4 / 5 |
| `9302ce8` | W9L-C2 typedef 数组类型的形参 | `c_array_typedef_param`（5） | 4 / 5 |
| `23140ee` | W9L-C3 运行期下标的 `__builtin_offsetof` | `c_offsetof_runtime_index`（5） | 4 / 5 |
| `aa6f0c7` | W9L-E1 语句表达式定型，`_Generic` 委托 | `c_generic_stmt_expr_ctrl`（4） | 4 / 4 |
| `c9433ce` | W9L-E2 函数体 `_Static_assert` 的 `sizeof(表达式)` | `c_static_assert_sizeof_expr`（4） | 4 / 4（本提交引入 4.3 的回归） |
| `368c334` | 纯测试：更正 W9L-E2 的定位 | — | 不适用（不改编译器） |
| `a1f4ab8` | 纯测试：`_Generic` 用例改内核原样拼写 | — | 不适用（不改编译器） |

红态复核（8.5）：10 个改了编译器的提交全部 RED，`could-not-compile=0`。

## 6. 性能与体积对照表

| 轮次 | 发布二进制（字节） | 全量测试 | 行覆盖 |
|---|---|---|---|
| r8 | 24502912 | 243 / 1675 / 0 / 4 | 82.18% |
| r9 | 24645360 | 252 / 1760 / 0 / 4 | 82.28% |
| r10 | 24653760 | 258 / 1784 / 0 / 4 | 82.32% |
| r11 | 24686400 | 268 / 1831 / 0 / 4 | 82.39% |

| 性能项 | 数值 | 来源 |
|---|---|---|
| RP15 整轮墙钟（r11 debug，6 个 worker） | 49 分钟（15:33:41 → 16:23:01，810 个 TU） | 实测 |
| 单 TU 耗时（debug，全部 810 个 TU） | 中位数 22.0 秒，p90 38.3 秒，p99 50.5 秒，最大 61.3 秒（`kernel/sched/core.o`）；合计 17,587 秒 | 实测 |
| r11 全量测试（单次调用） | 263 秒（15:11:21 → 15:15:44，268 个目标） | 实测 |
| r11 构建（调试）+ fmt + 点名测试 | 43 秒（15:10:38 → 15:11:21） | 实测 |
| r11 clippy（全部目标）+ 发布构建 | 38 秒（15:15:44 → 15:16:22） | 实测 |
| r11 覆盖率（单次命令） | 391 秒（15:16:22 → 15:23:00，目标目录先清空） | 实测 |
| 验收（98 片段 × 3 个二进制、18-TU 回归集、780 片段矩阵） | 10 分钟（15:23:33 → 15:33:40） | 实测 |
| 逐修复红态复核（12 个提交）+ 自检 + R8 | 43 秒（16:23:01 → 16:23:44） | 实测 |
| EP1 目标文件通道探针（25 个 TU） | 5 秒（16:23:44 → 16:23:49） | 实测 |
| RP14 整轮墙钟（r10 debug，对照） | 50 分钟 | 实测（r10 报告） |

## 7. 结论

验证到 L2（部分）。

- r11（`a1f4ab8`）门禁实测：全量测试 268 目标 / 1831 通过 / 0 失败 / 4 忽略；行覆盖 82.39%（130,869 / 158,840，门槛 80%）；clippy 与发布构建 rc=0；`self-check` PASS；R8 四道门通过（8.3）。
- 前端/中端整树探针（RP15，freestanding 清单，810 个 config-l3 C TU）：通过 25、失败 785、0 panic、0 超时；对比 RP14（r10）25 → 25，新增通过 0，回退 0；其它错误减少的 TU 679 个、不变 106 个、变多 0 个。r10 报告 4.1 的 R1、R2、R3、R5、R7、R8、R12、R14 八条作为错误已清零，R4 从 540 个 TU 降到 36 个。
- 目标文件通道（EP1，首测）：25 个通过 `check` 的 TU 里 5 个产出 `.o`；其余 20 个卡在 c11-emit 的间接调用 / 函数值（13）、动态文件作用域初始化式（4）、生成的 C 被 clang 拒绝（3）。这是 L2“链接产出可引导镜像”门前排在语法墙之后的一层，需要立项。
- 验收矩阵抓到 r11 的一处回归（合法 C 被拒，内核影响 0），已定位到提交与代码行，修复在 r12。
- 18-TU 回归集：r10 与 r11 发布二进制都是 17/17；98 片段期望返回码矩阵三个二进制各 98/98。
- **L2 门禁（链接产出可引导镜像）未达成**：当前最宽的墙是 `__builtin_object_size`（565）、变参定义（527）、`&extern` 接口对象族（52–667）、R6（663）、R11（464）、R13（419）。
- L3 可启动内核、L4 用户态与桌面未开始。

## 8. 验证报告

**8.1 r11 集成验收（编排者实测，2026-12-19 15:10 – 15:33）**

- 集成：`integrate/l2-fixes-r11` @ `a1f4ab8`（工作树 `wt/i03`；r10 + 12 个提交线性，无合并提交）；卫生检查：Cargo diff 0 行、新增 allow/ignore 0、超 300 行的 crate 文件 0、冲突标记 0；fmt rc=0；点名测试 22 个目标全部通过（含 R8 的 `compiler_oracle`、`rustc_diagnostics_parity`、`frontend_spi_contract`、`incremental_parity`）。
- 全量测试单次调用（`--no-fail-fast`，机器级 `fulltest.lock`）：268 个目标，1831 通过，0 失败，4 忽略（15:11:21 → 15:15:44）。clippy（全部目标，`-D warnings`）rc=0；发布构建 rc=0。
- 98 片段期望返回码矩阵：r10 发布（对照）98/98、r11 发布 98/98、r11 debug 98/98，mismatch 均为 none。
- 18-TU 回归集（RP5 的 17 个通过 TU + `kernel/user`）：r10 发布、r11 发布都是 17/17；`kernel/user` 两个都是 rc=1、201 个错误（采集上限）、无 panic。
- 全片段矩阵（orch-probe 的 780 个片段，`utiny check`，全新缓存目录）：r10 发布 → r11 发布，保持通过 581、保持失败 195、**新增通过 3**（`w9e_e2`、`w9t_12`、`ww30`）、**回退 1**（`w9e_e1`，即 4.3 的回归，不是裁决）。
- r11 上仍红的 clang 干净片段 12 个（4.4 第 2 条）。

**8.2 内核探针 RP15（r11 debug `f313d88e6e34f030`，810 个 TU，`stdlib=false`，15:33:41 → 16:23:01）**

- 结果：**25 通过 / 785 失败 / 0 panic / 0 超时**；按桶 boot 16、image 7、host 2；通过的 25 个与 RP14 完全相同。
- 对比 RP14（r10）同 810 个 TU：`fail->fail fewer other` 679、`same count` 106、`MORE other` 0；新增通过 0，回退 0。
- 首错分布（其它错误的 TU 共 747 个）：`E-TYPE-ASSIGN` 272、`E-C11-DECLARATION` 207、`E-C11-SYNTAX` 128、`E-PP-INCLUDE-NOT-FOUND` 41、`E-CHECK-MISSING-RETURN` 29、`E-CHECK-UNINIT-READ` 25、`E-TYPE-ARRAY-INIT` 16。
- 只剩 asm goto / 变参错误的 TU：38 个（image 35、boot 2、vdso 1）。
- 首错聚类与横跨数百个 TU 的墙见第 3 节；完整聚类见 `kernel-l2-r11-rp15-summary.txt`。首错位置沿用 utiny 的报告位置，常落在函数声明处；定位根因以宏展开字段与 clang 干净的最小片段为准。

**8.3 自检与 R8 四道门（2026-12-19 16:23，`fix/v08/selfcheck-r11.log` / `gates-r11.txt` / `evidence-r11.txt`）**

- `bash scripts/self-check.sh` 输出 `PASS: self-check`（rc=0；`schema_self_check` 4 通过、`llms_txt_sync` 5 通过）。
- 在 r11 全量测试单次调用日志里逐个核对：Compiler Oracle（`compiler_oracle` 33 通过）、Diagnostics Quality Oracle（`rustc_diagnostics_parity` 7 通过）、Incremental/Parallel Parity（`incremental_parity` 5 通过、`v03_m5_parallel_incremental` 4 通过）、Frontend SPI Contract（`frontend_spi_contract` 4 通过），以及 `compiler_cli` 14、`pure_compiler_cli_contract` 3、`ir_vm` 23、`fixture_known_red_ratchet` 2，全部 0 失败。

**8.4 覆盖率门禁（AGENTS.md 原样单次命令，15:16:22 → 15:23:00，391 秒，目标目录先清空）**

- rc=0；插桩下 268 个目标、1831 通过、0 失败、4 忽略，与未插桩全量门禁一致（`could-not-compile=0`）；行覆盖 130,869 / 158,840 = **82.39%**（门槛 80%），函数覆盖 6,402 / 7,408 = 86.42%，1037 个 profraw（`fix/i11/lcov-r11.info`）。
- 按 crate 的行覆盖：`utiny-frontend-c` 86.03%（17,556 / 20,407，r10 为 85.58%）、`utiny-frontend-cpreproc` 86.54%、`utiny-driver` 92.77%、`utiny-cli` 87.67%、`utiny-frontend-spi` 85.02%、`utiny-lir` 84.26%、`utiny-core` 83.58%、`utiny-ir` 82.76%、`utiny-frontend-go` 82.27%、`utiny-backend` 81.36%；最低为 `utiny-frontend-minilang` 72.47%、`utiny-frontend-rust` 76.28%、`utiny-frontend-cpp` 77.22%（门槛是工作区整体）。

**8.5 逐修复红态复核（`fix/v08/red-recheck-r11.txt`，16:23:01 → 16:23:42）**

r10..r11 的 12 个提交，把其新增或修改的测试文件放回各自父提交（源码取父提交、测试取修复）：10 个改编译器的提交全部失败（数字见第 5 节），2 个纯测试提交不适用；`could-not-compile=0`，`checkout errors recorded: 0`。

**8.6 用户裁决记录**

r10 报告 8.6 的九条沿用，本轮新增 0 条。

**8.7 分支与仓库状态**

`verify/linux-7.3.8-tinycore-17.1` 由 `443e9c1` 前进到合并提交 `11a8703`（`integrate/l2-fixes-r11` @ `a1f4ab8` 并入验证分支）再加本报告提交；标签 `l2-r11`（annotated）打在报告提交上，`l2-r10` 是它的祖先。没有 push；`main` 仍是 `9d0e22b`；F: 主检出只接收分支引用与标签。

**8.8 证据清单（仓库内 `docs/acceptance/evidence/`，均为小体积文本）**

| 文件 | 内容 |
|---|---|
| `kernel-l2-r11-fulltest-summary.txt` | 全量测试单次调用的全部 `Running` / `test result` 行 + 汇总 |
| `kernel-l2-r11-commits.txt` | r10..r11 提交清单（12 条）与改动量 |
| `kernel-l2-r11-acceptance.txt` | 98 片段矩阵、18-TU 回归集、全片段矩阵（`r11-accept.sh` 输出，含 BROKE 行） |
| `kernel-l2-r11-rp15-summary.txt` | RP15 汇总与聚类（对 RP14） |
| `kernel-l2-r11-selfcheck.txt` | 自检、R8 四道门、二进制身份 |
| `kernel-l2-r11-coverage.txt` | 规范单次覆盖率运行 + 按 crate |
| `kernel-l2-r11-red-recheck.txt` | 逐修复红态复核 |
| `kernel-l2-r11-snippets.txt` | r11 上仍红的 clang 干净片段 |
| `kernel-l2-r11-regression-e2.txt` | 回归的最小复现：三个二进制上的 `__is_constexpr` 变体 + clang 基准 |
| `kernel-l2-r11-emit-probe.txt` | EP1 目标文件通道探针 |

仓库外证据位置：集成门 `fix/i11/{build,named,fulltest,clippy,release,coverage-canonical}.log`、`fix/i11/lcov-r11.info`、`fix/v08/i11chain.out`；卡 `fix/w9la`、`fix/w9lc`、`fix/w9le`、`fix/w9lbd`（红绿输出、提交门 `gate-*.out`）；RP15 `/home/admi/utiny-work/rp15/res/*.json`、`diag/*.out`、聚类 `fix/v08/rp15-cluster.txt`、链输出 `fix/v08/r11probe.out`；验收 `fix/v08/r11accept.out`；EP1 `fix/v08/r11-emit.txt`；墙计数脚本输出见本报告第 3 节（脚本 `D:\Temp\utiny-orch\r11-walls2.sh`）；编排脚本 `D:\Temp\utiny-orch\*.sh`。

**8.9 EP1：目标文件通道（首测，r11 发布二进制 `157bf836679e65eb`，16:23:44 → 16:23:49）**

- 做法：对 RP15 里通过 `check` 的 25 个 TU，逐个执行 `utiny build --emit obj --target native --target-triple x86_64-unknown-linux-gnu --backend c11-emit --cc-arg -O0 --safety-checks off`（无入口，用户已追认该语义）。
- 结果：**产出目标文件 5 / 25**：`arch/x86/kernel/cpu/capflags.o`（34,464 字节）、`arch/x86/lib/misc.o`（6,800）、`drivers/tty/vt/consolemap_deftbl.o`（1,680）、`scripts/mod/empty.o`（664）、`tools/objtool/libsubcmd/subcmd-config.o`（1,440）。
- 失败 20 个，按原因：
  1. **13 个** `E-NATIVE-UNSUPPORTED-INST: backend c11-emit cannot lower a closure or indirect call; function values are outside the c11-emit subset`——`io_delay` 是函数指针，调用它的 8 个 boot TU（`cmdline`、`cpucheck`、`early_serial_console`、`edd`、`memory`、`regs`、`version`、`tty`）、`empty_8042`（`a20.o`）、`in_idx`（`video-bios` / `-mode` / `-vga` / `-vesa`）。
  2. **4 个** `E-LIR-UNSUPPORTED-INST: a dynamic file-scope global initializer`——`kernel/time/timecounter.o`、`lib/bcd.o`、`lib/math/int_pow.o`（"a file-scope global of an unsupported type"）、`lib/ctype.o`（初始化式含 `IntOpAt`）。
  3. **3 个** `E-NATIVE-TOOLCHAIN-FAILED`：下游 clang 拒绝了生成的 C——`arch/x86/boot/compressed/cpuflags.c:2298:43`、`arch/x86/boot/cpuflags.c:2266:43`（内联汇编约束，具体原因未侦察）、`arch/x86/boot/string.c`（`conflicting types for 'memcmp'`，生成的声明与内核声明不一致）。
- 结论：L2 的“链接”门前，在前端/中端墙之后还有一层 c11-emit / LIR 的墙；本轮只量不修，立项见 4.4。

**8.10 UNKNOWN 与保留意见汇总**

- 三个工人会话 14:03 前由谁放行 UNKNOWN（沿用 r10 报告）；内置子代理通道故障的原因 UNKNOWN。
- TinyCore 根文件系统落盘路径 UNKNOWN；r2–r7 的全量测试目标数与覆盖率沿用 r8 报告的 UNKNOWN。
- 第 3 节第 7、12 条（`mm.h:4169`、`pci.h:625`）的真实出错位置 UNKNOWN；4.2 的 N1–N7 只有位置与 TU 数，根因都未侦察。
- R4 清到 34 个 TU 后剩下的形状、R11 的精确判据（哪些结构体局部量需要栈单元）未侦察。
- EP1 第 3 类（生成的 C 被 clang 拒绝）的原因未侦察；产出的 5 个 `.o` 没有与 gcc 基线做字节或符号对照。
- 4.3 的回归修复（W9M-4a）在本报告提交时尚未提交，它的效果不在本报告的验证范围内；第十一波三张卡（W9M-1 / 2 / 3）同样没有提交。

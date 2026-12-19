# L2 真实规模验证报告（Linux 7.3.8 + TinyCore 17.1）· r10 · 2026-12-19

- 集成对象：`integrate/l2-fixes-r10` @ `3a57d52`（r9 `39e44f0` + 6 个提交；卡分支在 r9 上是线性的，集成分支直接建在卡头，没有 cherry-pick）；验证分支 `verify/linux-7.3.8-tinycore-17.1` 由 `6ac82ec`（r9 报告）合并本轮代码（`6ba4555`）与报告；本轮标签 `l2-r10`（本地，未推送）。
- 事实来源：各卡证据目录 `fix/w9j`、集成门日志 `fix/i10/`、探针 `rp14/`、编排者底稿 `fix/v08/` 与第 8 节的证据文件；侦察笔记与片段 `fix/w9k/`。标注：**实测**＝编排者脚本量过；**推断**＝有旁证但未直接量；**UNKNOWN**＝没有可靠数据。本轮没有“卡自报”类的数字：全部修复与侦察都由编排者亲自完成。
- 执行方式（与 r9 相同）：子代理通道故障未恢复，本轮由编排者实现并走同一条 TDD + 提交门禁路径（见 2.3 第 1、2 条）。

> **L2 门禁（链接产出可引导镜像）未达成。** r10 调试二进制在 810 个 config-l3 C TU 上通过 25 个（与 r9 相同，无回退）。r9 的最大首错墙 `fs.h:3665`（215 个 TU）已被清掉，r10 的首错墙换成 `signal.h:739`（247 个 TU）与 `bpf.h:2505`（109 个 TU）；首错背后横跨约 500–650 个 TU 的墙是 `_Generic` 控制表达式为语句表达式、数组类型形参、位域经指针赋值、指针转 `_Bool`、变参与取地址族。本轮用 clang 与二进制逐条坐实了 16 条根因（第 4.1 节），第十波修复卡已按根因拆好。L3、L4 未开始。

## 1. 环境基线表

| 项 | 值 | 来源 |
|---|---|---|
| 宿主 | Windows 10.0.26300 x64，24 逻辑核，15 GB 内存 | 实测 |
| Linux 环境 | WSL2 发行版 `Ubuntu` 26.04.1，内核 6.18.58.1-microsoft-standard-WSL2，用户 `admi`；ext4 根 1007 GB，报告时已用 176 GB、剩 781 GB | 实测 |
| Windows C: / D: 盘 | C: 753 GB，剩 466 GB（39%）；D: 201 GB，剩 12 GB（95%，上面有 `pagefile.sys`，空闲随宿主内存压力摆动） | 实测 |
| Rust 工具链 | rustc 1.99.1（Rust 2024；`RUSTUP_TOOLCHAIN=1.99.1`；发行版默认工具链是 1.100.1，不用） | 实测 |
| 本机 C 编译器 | Ubuntu clang 21.1.8（经 `ccshim` 让 `cc` 指向它；探针与值对照的基准）；gcc 15.2 仅作对照基线 | 实测 |
| 覆盖率工具 | cargo-llvm-cov 0.9.4 | 沿用 r9 报告（未重测） |
| 构建环境变量 | `CARGO_BUILD_JOBS=4`（门禁）/`6`（构建）、`CARGO_PROFILE_DEV_DEBUG=0`、`CARGO_PROFILE_TEST_DEBUG=0`、`CARGO_PROFILE_RELEASE_DEBUG=0`，每棵树单独 `CARGO_TARGET_DIR` | 实测 |
| 仓库 | 主检出 `F:\workSpace-self\UTinyCompiler`（`main` @ `9d0e22b`，未动）；ext4 克隆 `/home/admi/utiny-work/UTinyCompiler`；验证分支见 8.7 | 实测 |
| 被测对象 | Linux 7.3.8 源码树；gcc 基线树与 config-l3 配置沿用 r9 报告；TinyCore 17.1 | 路径沿用 r9 报告；TinyCore 根文件系统的落盘路径 UNKNOWN |
| 内核构建口径 | `clang -std=gnu11 --target=x86_64-linux-gnu`，三个强制包含，全部在探针清单的 `forced_includes` 里 | 沿用 r9 报告 |
| 本轮二进制 | 调试 `dc3d914a3c0d2b37`（52,909,152 字节，`bin/utiny-r10-dbg`）；发布 `b13c36985356df59`（24,653,760 字节，`bin/utiny-r10`） | 实测 |

## 2. 编排台账

### 2.1 集成轮次（r2–r7 沿用 r8 报告第 2.1 节，未重测）

| 轮次 | 头提交 | 发布二进制（字节 / sha16） | 全量测试（目标/通过/失败/忽略） | 行覆盖 |
|---|---|---|---|---|
| r8 | `2cd3f65` | 24502912 / `c0a99f530c65e43d` | 243 / 1675 / 0 / 4 | 82.18% |
| r9 | `39e44f0` | 24645360 / `4684ad43a6d06399` | 252 / 1760 / 0 / 4 | 82.28% |
| r10 | `3a57d52` | 24653760 / `b13c36985356df59` | 258 / 1784 / 0 / 4（12:23:56 → 12:27:35，单次调用） | **82.32%**（130,262 / 158,239；AGENTS.md 原样的单次 `cargo llvm-cov`，342 秒，插桩下同样 258 / 1784 / 0 / 4、`could-not-compile=0`；`fix/i10/lcov-r10.info`） |

### 2.2 本轮修复卡台账（2026-12-19 10:40 – 12:21）

卡 `w9j`（分支 `fix/w9j-small-walls-register-asm-restrict-esc-array`，工作树 `wt/k06`），执行方：编排者。

| 提交 | 内容 | 集成提交 |
|---|---|---|
| `8c2bde0` | W9-J1：块作用域 `register` 变量的 asm 寄存器子句 | 同哈希（线性） |
| `7782705` | W9-J3：字符常量的 GNU `\e` 转义 | 同哈希 |
| `fd14482` | W9-J2：GNU `__restrict__` / `__restrict` 按 `restrict` 关键字处理 | 同哈希 |
| `763ac4e` | W9-J4：文件作用域 `t[][N]` 的不定长外层数组 | 同哈希 |
| `045b4d5` | W9-J5：不定长数组的长度随指定初始化式取位 | 同哈希 |
| `3a57d52` | W9-J7：`sizeof` 里对未声明函数的调用报错，无签名内建按返回类型定型（用户裁决 W9-H6） | 同哈希 |

### 2.3 过程事件（如实）

1. **WSL 实例重启**：实例在 12:16:20 重新启动（原因 UNKNOWN），此前的一切后台进程都没了——提交前全量套件跑到第 109 个目标（109/109 通过）被杀、保活会话消失。工作树完好（J7 未提交改动都在、stash 为空、锁空闲）；12:17 重跑全量套件得到 258 / 1784 / 0 / 4。
2. **后台代理通道**：内置子代理在实例重启后仍坏（12:17 只读探针在首次模型请求即报 "Model request failed"，原因 UNKNOWN；用户级与项目级都没有 `.zcode/agents/` 定义文件）。另一条通道可用：显式指定模型的新建根会话能完成只读探针（12:20）。12:25 用它派了 3 张只读侦察卡，全部停在第一个工具调用的权限审批上（新会话按默认权限模式运行）；12:35 的对话框没有得到答复，侦察改由编排者完成（12:55–13:33）。13:33 把这 3 个会话改派为第十波修复卡 W9L-A / C / E，13:52 仍在等权限批准；14:03 复查时三个会话都已在执行（各自工作树里有未提交的测试与修复草稿，W9L-A 已留下一组红/绿证据），报告提交时没有提交。编排者自己的卡 W9L-B/D 在 `wt/k06` 进行中。
3. **J7 的诊断打磨**：`sizeof((*fp)())`（`fp` 未声明）起初报的是不带名字的通用错误；把 `sizeof` 操作数的报错构造拆进 `eval_sizeof_expr/sizeof_operand_error_fn.rs` 后报名字，测试同时收紧为只接受 `E-C11-DECLARATION`。
4. **行为收紧前先跑全量**：J7 把“静默取 int”改成报错，提交前在卡的工作树上先跑了全量套件（258 / 1784 / 0 / 4），确认没有测试钉住被收紧的旧值。
5. **片段矩阵的一条“回退”是裁决本身**：`w9h3_p4` 在 r9 上 rc=0、r10 上 rc=1。片段正文就是 `sizeof(undeclared_fn(d)) == 4`——W9-H3 当时用来记录“未声明调用在 `sizeof` 里静默取 4”的探针；r9 的 rc=0 是静默错值。r10 报 `E-C11-DECLARATION function undeclared_fn is not declared at this point`，clang 同样报 `call to undeclared function`（rc=1）；函数声明后两者都 rc=0。不是缺陷。
6. **r9 报告的一处根因推断作废**：`fs.h:3665`（`vfs_empty_path` 的 get_user 链）在 r9 报告里被推断为“常量语境 `sizeof(*(p))`”；实测它由 J1（语句表达式里块作用域 `register` 变量的 asm 子句）修复，片段 `w9t_05` 在 r10 上 rc=0。
7. **RP14 里“错误数变多”的 3 个 TU 不是回退**：`arch/x86/kernel/cet.o`、`drivers/tty/vt/consolemap.o`、`lib/string_helpers.o` 在 RP13 各只有 1–2 个早期错误（`cet.c:20:27`、`consolemap.c:41:37` 的 `expected symbol ;`，`string_helpers.c:275:8` 的 `invalid character literal`——后者就是 `'\e'`），r10 越过了这些点，于是列出后面的全部已知墙（分别 106、99、94 条）。没有 TU 由通过变失败。
8. **`kernel/user` 的 201 条错误是饱和数**：回归集脚本对它用 `--max-errors 200`，201 不代表总数；r9 与 r10 的首错不同（`fs.h:3665` → `signal.h:739`），与第 6 条一致。
9. **侦察中修正过的假设**：`READ_ONCE` 链（k11、k12）在 r10 上通过，`signal.h:739` 的真凶是 `typeof(语句表达式)`；函数体里的 `_Generic` 对普通指针控制表达式正常（k29 的 10 个形状全过），失败的是控制表达式为语句表达式（k10 的函数 g）；完整类型的 `&extern` 对象（k20、k21）通过，`nop_mnt_idmap` 的问题是“类型在本 TU 不完整的 extern 对象”（k25）。
10. **侦察中作废的一条根因（报告提交前的核对抓到）**：编排者片段 k16/k26/k27 把内核的 `compiletime_assert` 写成了 `_Static_assert`，据此把 `rcupdate.h:1197`（约 494 个 TU）记成“`_Static_assert` 条件里 `sizeof(p->next)` 解析失败”，并按这个结论给 W9L-E 派了第二个任务。核对 RP14 诊断：含 `expected symbol )` 的 TU 只有 24 个，宏是 `kzalloc_node` 等，没有一个在 `READ_ONCE` 下；内核的 `compiletime_assert` 是 `do { … } while (0)` 或 `((void)(condition))`（`compiler_types.h:673-701`）。按真实宏定义重写的片段 k30 在 r10 上复现内核在那里的两条错误，属于 R6（4.1）。已向 W9L-E 会话发更正（第二个任务作废；消息处于排队状态，报告提交时该会话正在做第一个任务）。

### 2.4 核验与作废记录（如实）

1. RP13 与 RP14 口径一致（都是每 TU 最多 1024 条、都带 `n_other`），两轮的“其它错误条数”可比；聚类脚本 E 段的数字本轮可以直接读。
2. r9 报告对 `fs.h:3665` 的根因推断作废（2.3 第 6 条）。
3. r9 报告把“声明通道 `typeof` 定型器”（W9-H4）按三元/算术操作数评估为内核影响约 0；本轮发现同一定型器的另两类形状（复合字面量实参、语句表达式操作数）是 r10 最宽的两道首错墙。
4. 侦察片段 `k01` 的无实参形状 `default_gfp()` 展开成 `sizeof()`，clang 与 utiny 都报错，不是缺口。
5. 侦察笔记初稿的第 6 条（`READ_ONCE` 的 `_Static_assert`）作废，改记为 4.1 的 R6（2.3 第 10 条）；原第 14 条并入 R6，其后各条顺次前移一位，共 15 条。

## 3. 分级进度表

| 级别 | 状态 | 依据 |
|---|---|---|
| L0 环境探测与基线复现 | 完成 | 第 1 节环境表 |
| L1 单 TU 压力探测 | 完成 | K 系列缺口清单与最小复现 |
| L2 整树接入 | **部分** | 前端/中端：config-l3 的 810 个 C TU，r9 通过 25 个（RP13），r10 通过 25 个（RP14，freestanding 清单，0 panic / 0 超时）；**链接产出可引导镜像：未达成** |
| L3 可启动内核 | 未开始 | 被 L2 门禁阻断 |
| L4 用户态与桌面 | 未开始 | 同上 |

L2 门禁未达成的阻断（RP14 实测；“首错”＝该 TU 的第一条非 asm goto/变参错误，共 709 个 image+boot TU；“含”＝错误列表里出现的 TU 数）：

1. `include/linux/sched/signal.h:739:44 expected expression in typeof(...)`：首错 **247** 个，含 548 个。
2. `include/linux/bpf.h:2505:40 expected ',' or ')' in typeof(...) call arguments`：首错 **109** 个；长尾里另有数十个 TU 以同一条消息在各自的 `.c` 位置首错（`8250_*.c`、`alps.c`、`amd*.c`、`argv_split.c`、`aspm.c`、`async.c`、`atkbd.c` 等）。
3. `include/linux/cpumask.h:1117:15 cannot convert struct cpumask* to struct cpumask[1]`：首错 70 个，含 656 个。
4. `_Generic` 的控制表达式无匹配（`local_lock.h:84/88/91`、`idr.h:189`、`radix-tree.h:259`）：各含 497–608 个。
5. `include/linux/ioport.h:363:34 cannot convert struct resource* to _Bool`：含 551 个；函数指针形 `fs.h:2044/2046`：含 497 / 495 个。
6. `cannot take address of a bit-field`（`device.h:1009/1019/1025/1038`、`pm_wakeup.h:128…`）：各含 428–513 个。
7. `include/linux/rcupdate.h:1197:51`（`READ_ONCE` 作用于函数指针成员）：各含 493–494 个；变参 `fs.h:2414/2418`：各含约 493 个（已裁决，未实现）。
8. `&` 族：`fs.h:2501` 取复合字面量的地址（490）、`fs.h:2485` / `mnt_idmapping.h:30` 的 `nop_mnt_idmap`（490 / 442）、`sched.h:2490/2505` 的 `runqueues`（473 / 452）、`mm.h:1126…1272` 局部结构体的数组成员（398–418）。
9. `ratelimit.h:21` / `clockchips.h:201` 的 `void function cannot return a value`（468 个含，首错 4 个）、`sections.h:159…` 的 `char[1] to unsigned long`（各 404–405 个）、`rbtree_latch.h:72`（401–416 个）。
10. `arch/x86/include/asm/apic.h:253:51 E-CHECK-MISSING-RETURN`：首错 11 个（推断：`BUG()` 的函数体不被当成“不返回”）。
11. 只剩 asm goto / 变参错误的 TU：30 个（image 27、boot 2、vdso 1）——AG-3 与变参落地后才可能通过。
12. 接入项：宿主工具 41 个 TU（39 个是缺 libc 头文件路径）与 vdso 5 个。

## 4. 缺口清单

### 4.1 大墙根因侦察（编排者实测，2026-12-19 12:55 – 13:33）

方法：从 RP13 诊断里的宏展开字段（`spans[0].expansion`）找到触发它的内核宏，读宏原文，写自包含的最小片段；每条都以 clang 21.1.8 `-std=gnu11 -Wall -Wextra` 通过、r10 调试二进制复现同一条错误为准。片段在 `/home/admi/utiny-work/fix/w9k/recon-orch/`，笔记 `stage/w9k-recon-notes.md`。

| ID | 位置（RP14 含有的 TU 数） | 构造 | 根因 | 修复卡 |
|---|---|---|---|---|
| R1 | `bpf.h:2505` 等（`kzalloc`/`kmalloc` 链） | `typeof(_do_alloc) _res;`，实参里有 `((kmalloc_token_t){})` | 声明通道 `typeof` 定型器把 `(T)` 当强制转换解析完就返回，没消费复合字面量的 `{…}` | W9L-A |
| R2 | `signal.h:739`（548） | `typeof(({ … }))`（`container_of(READ_ONCE(ptr), …)`） | 同一定型器没有语句表达式分支 | W9L-A |
| R3 | `ioport.h:363`（551）、`fs.h:2044/2046`（497/495） | `return res->parent;`、`bool has_mmap = file->f_op->mmap;` | 指针/函数指针 → `_Bool` 的隐式转换在 return 与初始化里不支持 | W9L-B |
| R4 | `device.h:1019/1025/1038`、`desc.h:84–91`（约 510） | `dev->kobj.uevent_suppress = val;` | 经 `->` 给位域成员赋值走了取地址路径 | W9L-C |
| R5 | `local_lock.h:84/88/91`、`idr.h:189`（497–608） | `_Generic((lock), …)`，`lock` = `this_cpu_ptr(…)` 语句表达式 | 函数体通道对语句表达式的控制表达式写死 `int` | W9L-E |
| R6 | `rcupdate.h:1197`（493–494） | `rcu_callback_t func = READ_ONCE(rhp->func);`（函数指针成员） | 解引用“指向函数指针的指针”后类型没少一层（k28 的最小形状单独复现；`void * const volatile *` 与结构体指针形状正常）；外层语句表达式的版本另报 `cannot convert void to void (*)(struct callback_head*)`，成因推断为同一处（未读码确认） | W9L-B |
| R7 | `cpumask.h:1117`（656） | `void f(cpumask_var_t mask)`，`cpumask_var_t` = `struct cpumask[1]` | typedef 的数组类型作形参时没按 C11 6.7.6.3p7 调整为指针 | W9L-C |
| R8 | `fs.h:2501`（490） | `file_open_root(&(struct path){…}, …)` | 取复合字面量的地址 | W9L-D |
| R9 | `fs.h:2485`、`sched.h:2490`、`mnt_idmapping.h:30`（442–490） | `&nop_mnt_idmap`、`&runqueues` | 类型在本 TU 不完整的 extern 对象按既有约定不占全局槽（`variable_decl.rs`：“no globals slot at all”） | 待设计 |
| R10 | static_call（`apic.h:398…`） | `__ADDRESSABLE`：文件作用域 `static void *… = &(__SCT__x);` | 文件作用域静态对象的初始化式里取 extern 对象的地址 | W9L-D |
| R11 | `mm.h:1126…1272`（398–418） | `unsigned long *p = dst.__vma_flags;` | 局部结构体的数组成员在初始化式里退化时，该局部量不是栈单元 | W9L-D |
| R12 | `ratelimit.h:21`、`clockchips.h:201`（468） | `return void_fn(…);` | `return <void 表达式>;` 未按 C11 6.8.6.4p1 接受 | W9L-B |
| R13 | `sections.h:159…`（约 405） | `(unsigned long)_sdata`，`extern char _sdata[];` | extern 数组（链接符号）转整数 | W9L-D |
| R14 | `rbtree_latch.h:72`（401–416） | `offsetof(T, node[idx])` | 成员指定符带运行期下标（GNU 扩展） | W9L-C |
| R15 | `stacktrace.h:96` | `__builtin_frame_address(0)` | `__builtin_frame_address` / `__builtin_return_address` 未实现 | W9L-D |

侦察中作废的一条：编排者片段 k16/k26/k27 把内核的 `compiletime_assert` 写成了 `_Static_assert`，于是把“函数体里 `_Static_assert` 条件中的 `sizeof(p->next)` 解析失败”误判为 `READ_ONCE` 的墙。内核的 `compiletime_assert` 是 `do { … if (!(condition)) …(); } while (0)` 或 `((void)(condition))`（`compiler_types.h:673-701`），RP14 里没有 TU 因 `READ_ONCE` 报 `expected symbol )`（含该错误的 TU 只有 24 个，宏是 `kzalloc_node` 等）。换回真实定义的片段 `k30` 复现的是上表 R6。`_Static_assert(sizeof(<经指针的成员>))` 仍是 utiny 相对 clang 的一个缺口，但内核影响为 0（见 4.2 第 7 条）。

修复卡（报告提交时的状态，14:03 实测）：W9L-A、W9L-C、W9L-E 派给了三个根会话，三个会话都在执行，工作树里各有未提交的测试或修复草稿（`wt/k07`：`parse_typeof_expr_fn.rs` 改动 + `tests/c_typeof_compound_literal_arg.rs`；`wt/k08`：`tests/c_bitfield_store_through_pointer.rs`；`wt/k09`：尚无改动），都没有提交；W9L-B 与 W9L-D 同属编排者的卡 `w9lbd`（分支 `fix/w9lbd-conversions-addr-of-family`，工作树 `wt/k06`），R3 的测试与修复已写、尚未跑红绿，其余未开始。这些卡的产出属于下一轮（r11），不在本报告的验证范围内。R9 需要设计裁决（既有约定“不完整类型的 extern 对象不占全局槽”是否有意为之、是否为取地址开放），不派卡。

### 4.2 其余缺口（沿用 r9 报告并更新）

1. 变参（已裁决，未实现，计划在 `fix/va1/PLAN.md`）；asm goto 的 LIR 与 c11-emit 渲染（AG-3）；SPEC-STD-001 的 asm goto 条款修订。
2. 语句表达式作 `typeof` 操作数之外的两条仍红片段：`w9t_01`（`struct folio*` → `struct list_head*`）、`w9t_12`；`extern __typeof__(f) alias;` 被丢弃（`w9t_14/20`）；`(const char (*)[32])p` 抽象声明符（`w9s_07/08`）；`__builtin_va_arg`（`w9s_15`，属变参）；数组成员作实参（`w9s_18`，同 R11）；文件作用域初始化式里的 extern 数组（`w9s_20`，同 R13）；经匿名结构的位域 `x.b0`（`w9s_21`，同 R4）；匿名 union 里的标量成员（`w9m_11`）；局部槽位上限 1024（`w9_39`）。
3. `apic.h:253`（`{ BUG(); }` 的缺失返回）、`efi.h:1127`、`filter.h:1846`、`hdreg.h:58`、`ipv6.h:1030`、`page_64.h:25` 等各 1–4 个 TU 的小聚类未侦察。
4. 16 位 realmode 目标（已立项）；宿主工具清单的 libc 头文件路径。
5. 寄存器钉扎不被任何 codegen 遵守（L3 前必须补）；局部槽位上限 1024（先量实际需求再提请裁决）。
6. 已知小项：`sizeof` 操作数是更大的表达式且内含未声明调用时（`sizeof(1 + f(d))`）只报通用错误、不带函数名。
7. 函数体里的 `_Static_assert`（片段 k26）：条件里的 `sizeof(p->next)` 报 `expected symbol )`；语句表达式里声明的局部量对 `sizeof` 不可见（`expected type name or declared identifier after sizeof(`），而同一语句里的 `sizeof(x)` 可以。clang 通过。内核的 `compiletime_assert` 不是 `_Static_assert`，RP14 里没有 TU 因此失败，内核影响为 0。

已记录的已知差异（r9 报告第 4 节所列）未变，另增：`typeof((T){…})` 里的数组长度不随初始化式补全（R1 修复后的已知差异，若 W9L-A 落地）。

## 5. 修复提交列表

`39e44f0..integrate/l2-fixes-r10` 共 **6** 个提交（清单与改动量见证据 `docs/acceptance/evidence/kernel-l2-r10-commits.txt`）；Cargo.toml / Cargo.lock 相对 r9 无变化（diff 0 行）。逐个经编排者的提交门禁（300 行棘轮、卫生、fmt、构建、定向测试、这些目标上的 clippy `-D warnings`）：

| 提交 | 内容 | 验收要点 |
|---|---|---|
| `8c2bde0` | W9-J1 块作用域 `register` 变量的 asm 寄存器子句 | `tests/c_gnu_register_asm_local.rs`（5）；`get_user` 链形状；门禁抓到原生通道的可变文件作用域对象问题后把对象挪进函数 |
| `7782705` | W9-J3 字符常量的 `\e` | `tests/c_gnu_char_escape_e.rs`（3） |
| `fd14482` | W9-J2 `__restrict__` / `__restrict` | `tests/c_gnu_restrict_spellings.rs`（4）；clang 拒绝的 `int __restrict__ = 1;` 仍拒绝 |
| `763ac4e` | W9-J4 文件作用域 `t[][N]` | `tests/c_array_unsized_outer_dim.rs`（3） |
| `045b4d5` | W9-J5 不定长数组长度随指定初始化式取位 | `tests/c_array_unsized_designators.rs`（4）；`[5] = 1` 得 6 个元素（clang 一致）；越界指定式仍拒绝 |
| `3a57d52` | W9-J7 `sizeof` 里的未声明调用报错；无签名内建按返回类型定型 | `tests/c_sizeof_undeclared_call.rs`（4）+ `tests/c_gnu_builtins_constexpr.rs` 新增负断言；11 行矩阵对 clang（`__builtin_expect` 得 8 等） |

红态复核（8.5）：6 个提交的测试放到各自父提交上全部失败，没有“没红”的提交。

## 6. 性能与体积对照表

| 轮次 | 发布二进制（字节） | 全量测试 | 行覆盖 |
|---|---|---|---|
| r8 | 24502912 | 243 / 1675 / 0 / 4 | 82.18% |
| r9 | 24645360 | 252 / 1760 / 0 / 4 | 82.28% |
| r10 | 24653760 | 258 / 1784 / 0 / 4 | 82.32% |

r10 二进制（实测）：调试 `dc3d914a3c0d2b37` 52,909,152 字节；发布 `b13c36985356df59` 24,653,760 字节。

| 性能项 | 数值 | 来源 |
|---|---|---|
| RP14 整轮墙钟（r10 debug） | 50 分钟（12:49:33 → 13:39:43，810 个 TU，6 个 worker） | 实测 |
| 单 TU 耗时（debug，RP14 有其它错误的 709 个 image/boot TU） | 中位数 24.7 秒，p90 39.3 秒，最大 62.4 秒（每 TU 最多采集 1024 条错误） | 实测 |
| r10 全量测试（单次调用） | 约 3.6 分钟（12:23:56 → 12:27:35，258 个目标） | 实测 |
| r10 clippy（全部目标）+ 发布构建 | 33 秒（12:27:35 → 12:28:08，增量） | 实测 |
| r10 覆盖率（单次命令） | 342 秒（12:28:08 → 12:33:56，目标目录先清空） | 实测 |
| 逐修复红态复核（6 个提交） | 34 秒（13:39:44 → 13:40:18，目标目录是热的） | 实测 |
| 卡工作树上的全量套件（J7 提交前） | 224 秒（12:17:05 → 12:20:49，258 个目标） | 实测 |
| RP13 整轮墙钟（r9 debug，对照） | 47 分钟 | 实测（r9 报告） |

## 7. 结论

验证到 L2（部分）。

- r10（`3a57d52`）门禁实测：全量测试 258 目标 / 1784 通过 / 0 失败 / 4 忽略；行覆盖 82.32%（130,262 / 158,239，门槛 80%）；clippy 与发布构建 rc=0；`self-check` PASS；R8 四道门通过（8.3）。
- 前端/中端整树探针（RP14，freestanding 清单，810 个 config-l3 C TU）：通过 25、失败 785、0 panic、0 超时；对比 RP13（r9）25 → 25，新增通过 0，回退 0；其它错误减少的 TU 523 个、不变 259 个、变多 3 个（越过早期阻塞点后列出了后面的墙，2.3 第 7 条）。r9 的最大首错墙 `fs.h:3665`（215 个 TU）已消失。
- 18-TU 回归集：r9 与 r10 发布二进制都是 17/17；98 片段期望返回码矩阵三个二进制各 98/98。
- **L2 门禁（链接产出可引导镜像）未达成**：首错墙是 `signal.h:739`（247 个）与 `bpf.h:2505`（109 个），其后横跨约 500–650 个 TU 的墙见第 3 节；15 条根因已逐条用 clang 干净的最小片段复现（4.1；其中 R6 的语句表达式部分与 R9 的定性是推断），修复卡已拆好并开始执行，报告提交时尚无提交。
- L3 可启动内核、L4 用户态与桌面未开始。

## 8. 验证报告

**8.1 r10 集成验收（编排者实测，2026-12-19 12:22 – 12:47）**

- 集成：`integrate/l2-fixes-r10` @ `3a57d52`（工作树 `wt/i03`，等于卡头，6 个提交线性落在 r9 上）；卫生检查：Cargo diff 0 行、新增 allow/ignore 0、超 300 行的 crate 文件 0、冲突标记 0；fmt rc=0；点名测试 44 个目标全部通过（含 R8 的 `compiler_oracle`、`rustc_diagnostics_parity`、`frontend_spi_contract`、`incremental_parity`）。
- 全量测试单次调用（`--no-fail-fast`，机器级 `fulltest.lock`）：258 个目标，1784 通过，0 失败，4 忽略（12:23:56 → 12:27:35）。clippy（全部目标，`-D warnings`）rc=0；发布构建 rc=0。
- 98 片段期望返回码矩阵：r9 发布（对照）98/98、r10 发布 98/98、r10 debug 98/98，mismatch 均为 none。
- 18-TU 回归集（RP5 的 17 个通过 TU + `kernel/user`）：r9 发布、r10 发布都是 17/17；`kernel/user` 两个都是 rc=1、201 个错误（采集上限）、无 panic。
- 全片段矩阵（orch-probe 的 780 个片段，`utiny check`，全新缓存目录）：r9 发布 → r10 发布，保持通过 573、保持失败 197、**新增通过 9**（`h1`、`w9s_03/04/06/17/27`、`w9t_05/07/13`）、“回退” 1（`w9h3_p4`，见 2.3 第 5 条）。
- r10 上仍红的 clang 干净片段 13 个（源码与首错见 `kernel-l2-r10-snippets.txt`）：`w9t_01/03/12/14/20`、`w9s_07/08/15/18/20/21`、`w9m_11`、`w9_39`。

**8.2 内核探针 RP14（r10 debug `dc3d914a3c0d2b37`，810 个 TU，`stdlib=false`，12:49:33 → 13:39:43）**

- 结果：**25 通过 / 785 失败 / 0 panic / 0 超时**；按桶 boot 16、image 7、host 2。
- 对比 RP13（r9）同 810 个 TU：通过 25 → 25；`fail->fail fewer other` 523、`same count` 259、`MORE other` 3（2.3 第 7 条）。
- 首错分布（其它错误的 TU 共 755 个）：`E-C11-SYNTAX` 595、`E-TYPE-ASSIGN` 79、`E-PP-INCLUDE-NOT-FOUND` 41（宿主工具与 vdso）、`E-CHECK-MISSING-RETURN` 11、`E-TYPE-INCOMPLETE` 9、`E-TYPE-RETURN` 4、`E-TYPE-BITFIELD` 3，其余零散。
- 只剩 asm goto / 变参错误的 TU：30 个（image 27、boot 2、vdso 1）。
- 首错聚类与横跨数百个 TU 的墙见第 3 节；完整聚类见 `kernel-l2-r10-rp14-summary.txt`。首错位置沿用 utiny 的报告位置，可能落在函数边界附近；定位根因以宏展开字段与 clang 干净的最小片段为准（4.1）。

**8.3 自检与 R8 四道门（2026-12-19 13:40，`fix/v08/selfcheck-r10.log` / `gates-r10.txt` / `evidence-r10.txt`）**

- `bash scripts/self-check.sh` 输出 `PASS: self-check`（rc=0；`schema_self_check` 4 通过、`llms_txt_sync` 5 通过）。
- 在 r10 全量测试单次调用日志里逐个核对：Compiler Oracle（`compiler_oracle` 33 通过）、Diagnostics Quality Oracle（`rustc_diagnostics_parity` 7 通过）、Incremental/Parallel Parity（`incremental_parity` 5 通过、`v03_m5_parallel_incremental` 4 通过）、Frontend SPI Contract（`frontend_spi_contract` 4 通过），以及 `compiler_cli` 14、`pure_compiler_cli_contract` 3、`ir_vm` 23、`fixture_known_red_ratchet` 2，全部 0 失败。

**8.4 覆盖率门禁（AGENTS.md 原样单次命令，12:28:08 → 12:33:56，342 秒，目标目录先清空）**

- rc=0；插桩下 258 个目标、1784 通过、0 失败、4 忽略，与未插桩全量门禁一致（`could-not-compile=0`）；行覆盖 130,262 / 158,239 = **82.32%**（门槛 80%），函数覆盖 6,375 / 7,386 = 86.31%，1027 个 profraw（`fix/i10/lcov-r10.info`）。
- 按 crate 的行覆盖：`utiny-frontend-c` 85.58%（16,949 / 19,806）、`utiny-frontend-cpreproc` 86.54%、`utiny-backend` 81.36%、`utiny-lir` 84.26%、`utiny-ir` 82.76%、`utiny-driver` 92.77%、`utiny-core` 83.58%、`utiny-cli` 87.67%；最低为 `utiny-frontend-minilang` 72.47%、`utiny-frontend-rust` 76.28%、`utiny-frontend-cpp` 77.22%（门槛是工作区整体，不是单个 crate）。

**8.5 逐修复红态复核（`fix/v08/red-recheck-r10.txt`，13:39:44 → 13:40:18）**

r9..r10 的 6 个提交，把其新增或修改的测试文件放回各自父提交（源码取父提交、测试取修复），全部失败，没有“没红”的提交（失败数/总数）：J1 4/5、J3 2/3、J2 4/4、J4 3/3、J5 3/4、J7 4/14（两个目标合计）。`checkout errors recorded: 0`。

**8.6 用户裁决记录**

r9 报告 8.6 的九条沿用，本轮新增 0 条。第 9 条（`sizeof` 里的未声明调用报错）已由 `3a57d52` 落地。

**8.7 分支与仓库状态**

`verify/linux-7.3.8-tinycore-17.1` 由 `6ac82ec` 前进到合并提交 `6ba4555`（`integrate/l2-fixes-r10` @ `3a57d52` 并入验证分支）再加本报告提交；标签 `l2-r10`（annotated）打在报告提交上，`l2-r9` 是它的祖先。没有 push；`main` 仍是 `9d0e22b`；F: 主检出只接收分支引用与标签（工作树与索引未动）。

**8.8 证据清单（仓库内 `docs/acceptance/evidence/`，均为小体积文本）**

| 文件 | 内容 |
|---|---|
| `kernel-l2-r10-fulltest-summary.txt` | 全量测试单次调用的全部 `Running` / `test result` 行 + 汇总 |
| `kernel-l2-r10-commits.txt` | r9..r10 提交清单（6 条）与改动量 |
| `kernel-l2-r10-acceptance.txt` | 98 片段矩阵、18-TU 回归集、全片段矩阵（`r10-accept.sh` 输出） |
| `kernel-l2-r10-rp14-summary.txt` | RP14 汇总与聚类 |
| `kernel-l2-r10-selfcheck.txt` | 自检、R8 四道门、二进制身份 |
| `kernel-l2-r10-coverage.txt` | 规范单次覆盖率运行 + 按 crate |
| `kernel-l2-r10-red-recheck.txt` | 逐修复红态复核 |
| `kernel-l2-r10-snippets.txt` | r10 上仍红的 clang 干净片段 |

仓库外证据位置：集成门 `fix/i10/{build,named,fulltest,clippy,release,coverage-canonical}.log`、`fix/i10/lcov-r10.info`、`fix/v08/r10chain.out`；卡 `fix/w9j/`（红绿输出 `red-J*.txt` / `green-J*.txt`、提交门 `gate-J*.out`、全量 `fullsuite.log`）；RP14 `/home/admi/utiny-work/rp14/res/*.json`、`diag/*.out`、聚类 `fix/v08/rp14-cluster.txt`、链输出 `fix/v08/r10probe.out`；验收 `fix/v08/r10accept.out`；自检与红态复核 `fix/v08/selfcheck-r10.log`、`gates-r10.txt`、`evidence-r10.txt`、`red-recheck-r10.txt`；侦察片段 `/home/admi/utiny-work/fix/w9k/recon-orch/`；编排脚本 `D:\Temp\utiny-orch\*.sh`。

**8.9 UNKNOWN 与保留意见汇总**

- WSL 实例重启的原因 UNKNOWN；子代理通道故障的原因 UNKNOWN；三个修复会话 13:52 还停在权限审批、14:03 复查时已在执行，其间由谁以何种方式放行 UNKNOWN（编排者没有代为批准）。
- TinyCore 根文件系统落盘路径 UNKNOWN；r2–r7 的全量测试目标数与覆盖率沿用 r8 报告的 UNKNOWN。
- 4.1 的“根因”列分两类：代码落点已读码确认的是 R1（`typeof_expr_paren`）、R5（`infer_generic_ctrl_fn` 末尾的 `StatementExpression => Int`）、R7（`parse_fn_param_list_fn`）、R8（`lower_addr_of.rs` 没有复合字面量分支）、R9（`variable_decl.rs` 的“no globals slot at all”）、R11（`lower_impl_fn.rs` 只溢出 `addressed` 里的形参）、R12（`return_stmt.rs`）；其余（R3、R4、R6、R10、R13、R14、R15）是由错误消息与 clang 干净的最小片段得出的行为层结论，代码落点要在修复卡里读码确认。R9 涉及“extern 接口对象不占全局槽”的既有设计，修法未定。
- 第 3 节第 10 条（`apic.h:253`）的根因是推断。
- 第十波修复卡在报告提交时没有提交（三个会话与编排者的卡都已有未提交的草稿）；它们的实际解锁效果要等下一轮的全量重探。

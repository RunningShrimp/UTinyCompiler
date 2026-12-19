# L2 真实规模验证报告（Linux 7.3.8 + TinyCore 17.1）· r9 · 2026-12-19

- 集成对象：`integrate/l2-fixes-r9` @ `39e44f0`（r8 `2cd3f65` + 13 个提交）；验证分支 `verify/linux-7.3.8-tinycore-17.1` 由 `ffb3ac6`（r8 报告）合并本轮代码与报告；本轮标签 `l2-r9`（本地，未推送）。
- 事实来源：编排者底稿 `/home/admi/utiny-work/fix/v08/facts.md`、各卡证据目录 `fix/w9a…w9h3`、集成门日志 `fix/i09/` 与第 8 节的证据文件；本报告不引入这些来源之外的数字。标注：**实测**＝编排者脚本量过；**卡自报**＝来自修复卡的回报或提交说明、编排者未逐项复核；**推断**＝有旁证但未直接量；**UNKNOWN**＝没有可靠数据。
- 执行方式（本轮与 r8 不同）：05:00–06:16 的卡由子代理交付并经编排者的提交门禁；06:16 起子代理通道故障（新建子代理在首次模型请求即失败，09:43 复测仍失败，原因 UNKNOWN），此后 W9-H2、W9-H3 由编排者亲自实现，走同一条 TDD + 提交门禁路径。

> **L2 门禁（链接产出可引导镜像）未达成。** 决定性阻断（RP13，r9 调试二进制，810 个 config-l3 C TU，通过 25 个）：首错聚类是 `fs.h:3665` 的 get_user 链（215 个 TU）、`bpf.h:2505` 的 `typeof(...)` 实参解析（100 个）、`cpumask.h:1117` 的类型转换（69 个首错，653 个 TU 含）、`signal.h:739` 的语句表达式 `typeof`（27 个首错，545 个 TU 含）；首错背后横跨约 480–600 个 TU 的墙是 `_Generic` 控制表达式被定型成 `int`、位域取地址、函数指针转换、变参 `va_start` 与 `&` 全局变量。另有 28 个 TU 只剩 asm goto（LIR 与 c11-emit 渲染 AG-3 未做）与变参错误。L3、L4 未开始。

## 1. 环境基线表

| 项 | 值 | 来源 |
|---|---|---|
| 宿主 | Windows 10.0.26300 x64，24 逻辑核，15 GB 内存 | 实测 |
| Linux 环境 | WSL2 发行版 `Ubuntu` 26.04.1，用户 `admi`；VHD 在 C: 盘（sparse）；ext4 根 1007 GB，报告时已用 174 GB、剩 783 GB | 实测 |
| Windows C: / D: 盘 | C: 753 GB，剩 466 GB（39%）；D: 201 GB，剩 7.8 GB（97%），上面有 `pagefile.sys`，空闲随宿主内存压力摆动（本轮最低见到 0.77 GB） | 实测 |
| Rust 工具链 | rustc 1.99.1（Rust 2024；`RUSTUP_TOOLCHAIN=1.99.1`） | 实测 |
| 本机 C 编译器 | Ubuntu clang 21.1.8（经 `ccshim` 让 `cc` 指向它；探针与值对照的基准）；gcc 15.2 仅作对照基线 | 实测 |
| 覆盖率工具 | cargo-llvm-cov 0.9.4 | 实测 |
| 构建环境变量 | `CARGO_BUILD_JOBS=4`、`CARGO_PROFILE_DEV_DEBUG=0`、`CARGO_PROFILE_TEST_DEBUG=0`、`CARGO_PROFILE_RELEASE_DEBUG=0`，每棵树单独 `CARGO_TARGET_DIR` | 实测 |
| 仓库 | 主检出 `F:\workSpace-self\UTinyCompiler`（`main` @ `9d0e22b`，未动）；ext4 克隆 `/home/admi/utiny-work/UTinyCompiler`；验证分支见 8.7 | 实测 |
| 被测对象 | Linux 7.3.8 源码树；gcc 基线树 `/home/admi/utiny-work/kernel-baseline/linux-7.3.8`（tinyconfig）与 `/home/admi/utiny-work/kernel-l3/build-l3`（config-l3）；TinyCore 17.1 | 路径实测；TinyCore 根文件系统的落盘路径 UNKNOWN |
| 内核构建口径 | `clang -std=gnu11 --target=x86_64-linux-gnu`，三个强制包含，全部在探针清单的 `forced_includes` 里 | 实测 |
| 本轮二进制 | 调试 `6d057b2b963bd857`（52,887,144 字节，`bin/utiny-r9-dbg`）；发布 `4684ad43a6d06399`（24,645,360 字节，`bin/utiny-r9`） | 实测 |

## 2. 编排台账

### 2.1 集成轮次（r2–r7 沿用 r8 报告第 2.1 节，未重测）

| 轮次 | 头提交 | 发布二进制（字节 / sha16） | 全量测试（目标/通过/失败/忽略） | 行覆盖 |
|---|---|---|---|---|
| r7 | `448fb33` | 24484744 / `e7eabf48ede67b0a` | 235 / 1602 / 0 / 4 | 未测（UNKNOWN） |
| r8 | `2cd3f65` | 24502912 / `c0a99f530c65e43d` | 243 / 1675 / 0 / 4 | 82.18%（129,490 / 157,577） |
| r9 | `39e44f0` | 24645360 / `4684ad43a6d06399` | 252 / 1760 / 0 / 4（09:20:13 → 09:24:38，单次调用） | **82.28%**（130,088 / 158,095；AGENTS.md 原样的单次 `cargo llvm-cov`，444 秒，插桩下同样 252 / 1760 / 0 / 4、`could-not-compile=0`；`fix/i09/lcov-r9.info`） |

### 2.2 第九波修复卡台账（2026-12-19 05:00 – 09:18）

| 卡 | 执行方 | 卡提交 → 集成提交 | 内容 |
|---|---|---|---|
| W9-A | 子代理 | `a24bf0d` → `84e7a48` | `check --help` 删去解析器不接受的 `--profile/--target/--target-triple` |
| W9-B / W9-B2 | 子代理 | `2f6df24` → `143aa43`；`34291cb` → `31d25f6` | 函数指针取值族；补登记 `E-VM-FUNC-PTR-CAST` |
| W9-C | 子代理 | `21b27c4` → `cc5eb6c` | `typeof` 操作数经匿名联合/结构成员 |
| W9-D | 子代理 | `f9837cf` → `4ffa0a5` | 函数体下降通道的 `__builtin_types_compatible_p` |
| W9-E | 子代理 | `7d663fa` → `de8cdd7` | 常量语境 `sizeof(*(void *)e)` 按 GNU 折叠为 1 |
| AG-2 | 前两片子代理；第三片执行方 UNKNOWN（06:20–06:25 完成） | `3b900da`、`61f6965`、`06035d7` → `c71f2f0`、`2824d91`、`ca32269` | `asm goto`：解析 + IR 终止指令、跳转边定值合流、诊断解释与过时文本 |
| W9-F | 执行方 UNKNOWN（05:58–06:23） | `22e14ef` → `013f768` | `->` 数组成员在显式转换与值语境退化 |
| W9-H2 | 编排者 | `97667ff`、`523acc0` → `00f98f8`、`02a2d30` | 常量语境 `sizeof(*E)` 由共享定型器回退；静态局部量初始化式的常量判定折叠 `sizeof(expr)` |
| W9-H3 | 编排者 | `c6e9c1f` → `39e44f0` | 函数体 `sizeof(expr)` 按操作数静态类型取值 |

各卡的调用数与 tokens：子代理卡 UNKNOWN（没有集中记账）；编排者实现的部分没有单独计量。

### 2.3 第九波过程事件（如实）

1. **子代理通道故障**（06:16 起）：每个新建子代理在首次模型请求即报 "Model request failed"，09:43 用只读小任务复测仍失败，原因 UNKNOWN。此后不再派卡，W9-H2（两个提交）、W9-H3 由编排者亲自做。
2. **RP12 用错了二进制**：RP12 跑在宽松 `asm goto` 探针二进制上（结果记录 `tag = lenient`），它的聚类不代表 r9 的墙。编排者一度按 "r9@02a2d30" 读了其中三类，未据此派卡。r9 的真实墙以 RP13 为准（第 8.2 节）。
3. **W9-H3 门禁抓到一个静默错值**（实测）：提交门禁的 `fixture_known_red_ratchet`（lz4 基线 0 错误）变红——r9@02a2d30 把 lz4 "干净"编译了，但声明符在自己的初始化式里不可见，`sizeof(*ctx)` 取了 `int` 的 4（探针 p6/p7 在 r9 上返回 3，clang 0）。根因是声明路径先下降初始化式再登记局部量；修法是下降期间把类型临时登记进 `env.local_type_scopes`（`mirror_pending_type`），静态定型器优先取这面镜像。全量套件、78 个 `c*.rs` 目标、13 个相关目标与探针矩阵均绿后才提交。
4. **W9-H3 两次返工**：显式给下降器加字段的方案让 `lower_impl_fn.rs` 到 301 行（棘轮 300）且 `cargo fmt` 后补丁锚点失效，回退改用 env 镜像；`card.env` 的 `TESTS=` 没加引号，门禁把第二个测试名当命令执行并中止，修正后重跑。
5. **扫描面过窄**：先只扫了 `tests/c*.rs`（78 个目标 661/0），漏了夹具目标；此后提交前改跑全量套件（252 / 1760 / 0 / 4），并把 `fixture_known_red_ratchet` 列入每张卡的 TESTS。
6. **用户裁决**（05:45–05:58，对话框）：八项，见 8.6；`asm goto` 由 "待裁决" 变为并入。10:25 又裁决一项（`sizeof` 内的未声明调用改为报错，8.6 第 9 条）。
7. **推送被拒**：宿主默认 SSH 密钥对应的 GitHub 账号 `journey-M` 对 `RunningShrimp/UTinyCompiler` 无写权限；用户选择暂不推送。本轮只做本地标签与 F: 同步。
8. **片段有效性**：`w9g_01/02/12/13/14`、`w9n_21`、`w9p_06`、`w9t_19`、`w9s_02/23/26`、`w9_25/27/33/34/34b/40/51/53/54/55` 被 clang 拒绝或自身有笔误，不作证据；报告只引用 clang rc=0 的片段。
9. **被 clang 否定的假设**：`register long v asm("rdx") __attribute__((unused))` 及相反顺序 clang 21.1.8 都拒绝（子句必须紧跟声明符），下一轮的修复不写属性/子句任意顺序的容错循环。
10. **验证链的等待脚本**：`r9-verify-chain.sh` 以驱动的 `RPDRV rp13 finished` 行为完成信号（不是输出里的 `=== EXIT=` 行），本轮没有再出现"把运行中的探针当成已完成"。

### 2.4 核验与作废记录（如实）

1. r8 报告 2.4 节的三条作废（红态复核首版、覆盖率运行脚本首版、拆分覆盖率跑法）沿用，本轮未再犯：覆盖率仍是 AGENTS.md 原样的单次命令，插桩计数与未插桩门禁逐项相等。
2. RP12（`tag = lenient`）作废，不作 r9 的证据；RP13 取代。
3. W9-H3 的第一版修法（下降器显式字段）作废，未提交。
4. 红态复核脚本首版漏掉 W9-A：它只查工作区 `tests/`，而 W9-A 的测试在 `crates/utiny-cli/tests/`；脚本已改为两种路径都查并补查（8.5）。
5. W9-H4（声明通道的 `typeof` 定型器）：13 行探针实测错 9 行（clang 0），根因是 `combine_binary` 不带运算符也不带 env、二元循环无优先级、一元不提升、三元只取 then 分支。内核影响实测约 0（`include/` 与 `arch/x86` 预处理展开里没有三元/算术 `typeof` 操作数），暂不立项。

## 3. 分级进度表

| 级别 | 状态 | 依据 |
|---|---|---|
| L0 环境探测与基线复现 | 完成 | 第 1 节环境表 |
| L1 单 TU 压力探测 | 完成 | K 系列缺口清单与最小复现（`fix/k35p/REPROS.md` 等） |
| L2 整树接入 | **部分** | 前端/中端：config-l3 的 810 个 C TU，r8 通过 21 个（RP10），r9 通过 25 个（RP13，freestanding 清单，0 panic / 0 超时）；**链接产出可引导镜像：未达成** |
| L3 可启动内核 | 未开始 | 被 L2 门禁阻断 |
| L4 用户态与桌面 | 未开始 | 同上 |

L2 门禁未达成的阻断（按规模排序，RP13 实测；"首错"＝该 TU 的第一条非 asm goto/变参错误，"含"＝错误列表里出现的 TU 数）：

1. `include/linux/fs.h:3665:4 expected symbol ;`（get_user 链里的常量语境 `sizeof(*(p))`，片段 w9t_05 的形状——根因为推断）：首错 215 个 TU。
2. `include/linux/bpf.h:2505:40 expected ',' or ')' in typeof(...) call arguments`：首错 100 个 TU。
3. `include/linux/cpumask.h:1117:15 cannot convert struct cpumask* to struct …`（`E-TYPE-ASSIGN`）：首错 69 个，含 653 个。
4. `include/linux/sched/signal.h:739:44 expected expression in typeof(...)`（语句表达式作 `typeof` 操作数，w9t_03）：首错 27 个，含 545 个。
5. `_Generic` 的控制表达式被定型成 `int` 而无匹配分支（`E-C11-GENERIC-NO-MATCH`，`local_lock.h:84/88/91`、`idr.h:189`、`radix-tree.h:259`）：各含 480–603 个。
6. `cannot take address of a bit-field`（`device.h:1009/1019/1025/1038`、`pm_wakeup.h`）：各含约 406–507 个。
7. 函数指针转换（`fs.h:2044/2046 cannot convert int (*)(struct file*, …)`、`rcupdate.h:1197`）：各含约 475–491 个。
8. 变参（`fs.h:2414/2418` 的 `__builtin_va_start` / `__builtin_va_end` 未声明）：各含约 487–489 个——已裁决，未实现。
9. `&` 全局变量报 `unknown local`（`fs.h:2485 nop_mnt_idmap`、`sched.h:2490 runqueues`、`mnt_idmapping.h:30`）：各含 435–485 个（推断：带属性/section 的 extern 声明没有登记成全局，同 W9-B 修复前 `&func` 的形状）。
10. `operand of '&' must be an addressable lvalue` / `cannot take address of non-addressable local`（`fs.h:2501`、`mm.h:1126` 等，w9s_18 的形状）：各含 396–486 个。
11. `arch/x86/include/asm/apic.h:253:51 E-CHECK-MISSING-RETURN`（推断：`extern __typeof__(f) alias;` 声明被丢弃，w9t_14/20 的形状）：首错 11 个。
12. 只剩 asm goto / 变参错误的 TU：28 个（image 25、boot 2、vdso 1）——AG-3 与变参落地后才可能通过。
13. 接入项：宿主工具 41 个 TU（39 个是缺 libc 头文件路径的 `E-PP-INCLUDE-NOT-FOUND`）与 vdso 5 个。
14. 长尾：首错只出现在 1–4 个 TU 里的约 40 类（`efi.h:1127`、`filter.h:1846` 嵌套指定初始化、`sections.h:159` extern 数组转整数、`clockchips.h:201` void 函数返回值、`init.c:31`、`boot/main.c:22`、`page_64.h:25`、`rbtree_latch.h:72` 等）。

## 4. 缺口清单

编译器缺口（RP13 实测；根因未逐条最小复现的标"推断"）：

1. 常量语境的 `sizeof(*(p))` 落在 `__builtin_choose_expr` 条件里 / 裸块里的两参 `_Static_assert`（`fs.h:3665`，w9t_05）。
2. `typeof(...)` 实参里的语句表达式与更复杂的实参（`signal.h:739` w9t_03、`bpf.h:2505`）。
3. `_Generic` 控制表达式的定型（第三个定型器对未知形状取 `int`，与 W9-H4 同族）。
4. `cpumask.h:1117` 的结构体指针转换（推断：percpu 一族宏展开后的形状）。
5. 位域取地址（`device.h:1009` 等）与函数指针转换（`fs.h:2044`）：推断为成员/函数类型解析错误，未最小复现。
6. 变参（已裁决，未实现）；asm goto 的 LIR 与 c11-emit 渲染（AG-3）；SPEC-STD-001 的 asm goto 条款修订。
7. `extern __typeof__(f) alias;` 声明被静默丢弃（w9t_14/20）。
8. 文件作用域 `&` 全局变量报 `unknown local`（`nop_mnt_idmap`、`runqueues`；推断）。
9. 数组成员作实参 / 取地址（w9s_18）；extern 数组转整数（`sections.h:159`，w9s_20）；匿名成员位域（w9s_21）；匿名 union 里的标量成员（w9m_11）。
10. 局部 `register T v asm("reg")`、参数 `__restrict__`、字符 `'\e'`、文件作用域 `t[][N]`、`(const char (*)[32])p` 抽象声明符（w9t_07/13、w9s_06、w9s_17、w9s_03/04/27、w9s_07/08）。
11. 16 位 realmode 目标（已立项）；宿主工具清单的 libc 头文件路径。
12. 声明通道的 `typeof` 定型器（W9-H4，内核影响约 0，暂缓）。
13. `sizeof` 内的未声明函数调用静默取 `int`（W9-H6；10:25 已裁决为报错，修复在下一轮）。
14. 寄存器钉扎不被任何 codegen 遵守（W5-B 的文件作用域形式起即如此；L3 前必须补）。
15. 局部槽位上限 1024（`arch/x86/lib/inat-tables.c`，`E-LOCAL-SLOT-LIMIT`）——放宽是预算决定，先量实际需求再提请裁决。

已记录的已知差异（行为与 clang 不同，r8 报告第 4 节所列未变）：非常量 `case` 标签被接受并在运行期求值；带内建调用的块作用域数组变成 VLA；负数字面量实参的静态初始化式仍被拒；文件作用域内建调用初始化、可变文件作用域全局在原生通道 `E-LIR-UNSUPPORTED-INST`；抽象声明符；typedef 顶层 const 不强制；块作用域不能遮蔽；`sizeof s` 无括号；未知转义静默接受；诊断位置落在预处理后文本的字节偏移上会错位。函数指针与 0 比较已在 r9 修复。

本轮新测得的差异（实测，clang 21.1.8 对照）：`int __restrict__ = 1;` 被 r9 接受而 clang 拒绝（GNU 拼写未映射为关键字）；`int a[] = { [5] = 1 }` 被判成长度 1 并以 `E-TYPE-ARRAY-INIT` 误拒（clang：6 个元素），块作用域同；`register T v asm("reg")` 的寄存器钉扎没有任何 codegen 遵守。

## 5. 修复提交列表

`2cd3f65..integrate/l2-fixes-r9` 共 **13** 个提交（清单与改动量见证据 `docs/acceptance/evidence/kernel-l2-r9-commits.txt`）；Cargo.toml / Cargo.lock 相对 r8 无变化（diff 0 行）。逐个经编排者的提交门禁（300 行棘轮、卫生、fmt、构建、定向测试、这些目标上的 clippy `-D warnings`）：

| r9 提交 | 卡 | 内容 | 验收要点 |
|---|---|---|---|
| `84e7a48` | W9-A | `check --help` 去掉三个不被接受的选项 | 新增帮助一致性测试（真实二进制探测每个长选项） |
| `143aa43` | W9-B | `&func`、函数指针↔整数、`fp == 0` | 四层（取地址、显式转换、比较、IR 转换规则）各补一块；内核 `ptrace.h:264` 形状（卡自报 142 个 TU） |
| `31d25f6` | W9-B2 | 登记 `E-VM-FUNC-PTR-CAST` | `utiny --explain` 由未知码变为可解释 |
| `cc5eb6c` | W9-C | `typeof` 操作数的匿名成员查找 | `msr.h:278` 一族（卡自报 570+ 个 TU 含该形状） |
| `4ffa0a5` | W9-D | 函数体的 `__builtin_types_compatible_p` | 对照 clang 的兼容性矩阵；顺带 `__builtin_unreachable()` 返回 Void |
| `de8cdd7` | W9-E | 常量 `sizeof(*(void *)e)` = 1 | `BUILD_BUG_ON_ZERO` 链 |
| `c71f2f0` | AG-2 | 接受 `asm goto`：解析、`TerminatorV2::AsmGoto`、通道的结构化拒绝 | 不含 `asm goto` 的程序 IR 字节不变；LIR 与 c11-emit 渲染（AG-3）未做，到达这两条通道时仍是结构化拒绝 |
| `2824d91` | AG-2 | `asm goto` 跳转边的定值状态并入标签 | 前向边快照合流；向后边不回扫 |
| `ca32269` | AG-2 | 补 `E-IR-ASM-GOTO` 解释、`E-C11-ASM-GOTO-LABEL` 示例，同步过时文本 | 集成门的两个解释注册表审计 |
| `013f768` | W9-F | `->` 数组成员按 C11 6.3.2.1p3 退化 | `(&obj)->x`、调用/算术结果作 base 的形状；`boot_cpu_has` 展开形状（卡自报 503 个 TU） |
| `00f98f8` | W9-H2 | 常量语境 `sizeof(*E)` 回退到共享定型器 | `fs.h:3665` get_user 的 `sizeof(*(path))`；含三目的未完成形状仍报错 |
| `02a2d30` | W9-H2 | 静态局部量初始化式的常量判定折叠 `sizeof(expr)` | `video-vga.c:241` 的 `mode_count` |
| `39e44f0` | W9-H3 | 函数体 `sizeof(expr)` 按操作数静态类型取值 | 矩阵两通道对 clang（修复前 `sizeof(1.0 + 1)` 等全是 4）；匿名成员下钻；门禁抓到的 lz4 静默错值（2.3 第 3 条） |

红态复核（8.5）：13 个提交的测试放到各自父提交上全部失败，没有"没红"的提交。

## 6. 性能与体积对照表

| 轮次 | 发布二进制（字节） | 全量测试 | 行覆盖 |
|---|---|---|---|
| r7 | 24484744 | 235 / 1602 / 0 / 4 | 未测（UNKNOWN） |
| r8 | 24502912 | 243 / 1675 / 0 / 4 | 82.18% |
| r9 | 24645360 | 252 / 1760 / 0 / 4 | 82.28% |

r9 二进制（实测）：debug `6d057b2b963bd857` 52,887,144 字节；发布 `4684ad43a6d06399` 24,645,360 字节。

| 性能项 | 数值 | 来源 |
|---|---|---|
| RP13 整轮墙钟（r9 debug） | 47 分钟（09:44:45 → 10:31:45，810 个 TU，6 个 worker） | 实测 |
| 单 TU 耗时（debug，RP13 有其它错误的 711 个 image/boot TU） | 中位数 22.9 秒，p90 37.3 秒，最大 61.1 秒（每 TU 最多采集 1024 条错误；RP7/RP9 的中位数 12.4 / 13.9 秒是在更少的错误条数下测的） | 实测 |
| r9 全量测试（单次调用） | 约 4.4 分钟（09:20:13 → 09:24:38，252 个目标） | 实测 |
| r9 覆盖率（单次命令） | 444 秒（09:25:16 → 09:32:46，目标目录先清空） | 实测 |
| r9 clippy（全部目标）+ 发布构建 | 38 秒（09:24:38 → 09:25:16，增量） | 实测 |
| 逐修复红态复核（13 个提交） | 54 秒（10:32:16 → 10:33:10；首个提交冷构建 45 个 crate 19.9 秒，之后增量） | 实测 |
| RP10 整轮墙钟（r8，对照） | 45 分钟（02:33:19 → 03:18:47，810 个 TU，6 个 worker） | 实测 |

## 7. 结论

验证到 L2（部分）。

- r9（`39e44f0`）门禁实测：全量测试 252 目标 / 1760 通过 / 0 失败 / 4 忽略；行覆盖 82.28%（130,088 / 158,095，门槛 80%）；clippy 与发布构建 rc=0；`self-check` PASS；R8 四道门通过（8.3）。
- 前端/中端整树探针（RP13，freestanding 清单，810 个 config-l3 C TU）：通过 25、失败 785、0 panic、0 超时；对比 RP10（r8）21 → 25，新增通过 4 个，回退 0。
- 18-TU 回归集：r8 与 r9 发布二进制都是 17/17；`kernel/user` 两个都是 rc=1、201 个错误、无 panic。
- **L2 门禁（链接产出可引导镜像）未达成**：首错聚类见第 3 节（`fs.h:3665` 215 个、`bpf.h:2505` 100 个、`cpumask.h:1117` 69 个、`signal.h:739` 27 个），加上约 480–600 个 TU 共有的 `_Generic` 定型、位域取地址、函数指针转换、变参；变参与 asm goto 渲染（AG-3）已有裁决、尚未实现。
- L3 可启动内核、L4 用户态与桌面未开始。

## 8. 验证报告

**8.1 r9 集成验收（编排者实测，2026-12-19 09:20 – 10:19）**

- 集成：`integrate/l2-fixes-r9` @ `39e44f0`（工作树 `wt/i03`，13 个提交逐个 cherry-pick，见 `i09-commits.txt`）；clippy（全部目标，`-D warnings`）rc=0；发布构建 rc=0；Cargo 相对 r8 无清单变化（diff 0 行）。
- 全量测试单次调用（`--no-fail-fast`，机器级 `fulltest.lock`）：252 个目标，1760 通过，0 失败，4 忽略（09:20:13 → 09:24:38）。
- 98 片段期望返回码矩阵：r8 发布（对照）98/98、r9 发布 98/98、r9 debug 98/98，mismatch 均为 none。
- 18-TU 回归集（RP5 的 17 个通过 TU + `kernel/user`）：r8 发布、r9 发布都是 17/17；`kernel/user` 两个都是 rc=1、201 个错误、无 panic（r9 首错 `include/linux/fs.h:3665 E-C11-SYNTAX expected symbol ;`，r8 是 `cpufeature.h:99` asm goto）。
- 全片段矩阵（orch-probe 的 780 个片段，`utiny check`，全新缓存目录）：r8 发布 → r9 发布，保持通过 487、保持失败 206、**新增通过 87**、回退 0。新增通过的是 `ag_01`–`ag_14`（asm goto）、`w9f_*`（函数指针）、`w9c_*`（匿名成员 `typeof`）、`w9m_*` / `w9p_*` / `w9e_*`、`v5/v7/v8/v9`、`z1`–`z3`、`a6/a9/a10` 等。
- r9 上仍红的 clang 干净片段（21 个，源码与首错见 `kernel-l2-r9-snippets.txt`）：局部 `register T v asm("reg")`（w9t_07/13）、含语句表达式或链式 `typeof` 的操作数（w9t_01/03/12、w9t_05）、`extern __typeof__(f) alias;` 被丢弃（w9t_14/20）、文件作用域 `t[][N]`（w9s_03/04/27）、`__restrict__` 形参（w9s_06）、`(const char (*)[32])p`（w9s_07/08）、`__builtin_va_arg`（w9s_15，属变参工作）、`'\e'`（w9s_17）、数组成员作实参 `consume(cd.name)`（w9s_18）、文件作用域初始化式里的 extern 数组 `char *HEAP = _end;`（w9s_20）、经匿名结构的位域 `x.b0`（w9s_21）、匿名 union 里的 `unsigned int l, h;`（w9m_11）、局部槽位上限 1024（w9_39，`inat-tables.c`）。

**8.2 内核探针 RP13（r9 debug `6d057b2b963bd857`，810 个 TU，`stdlib=false`，09:44:45 → 10:31:45）**

- 结果：**25 通过 / 785 失败 / 0 panic / 0 超时**；按桶 boot 16、image 7、host 2。对比 RP10（r8）同 810 个 TU：21 → 25，新增通过 4 个（`arch/x86/boot/video-vga.o`、`kernel/time/timecounter.o`、`lib/bcd.o`、`lib/math/int_pow.o`），回退 0。
- 口径说明：RP10 每 TU 最多采集 100 条错误（实测其记录的 `nerr` 最大值为 100）且结果记录没有 `n_other` 字段；RP13 采集 1024 条（实测单 TU 最多 391 条）。因此"其它错误的条数"在两轮之间不可比——聚类脚本 E 段的 `fail->fail MORE other: 757` 是这个口径差异，不是回退。
- 首错分布（其它错误的 TU 共 757 个）：`E-C11-SYNTAX` 598、`E-TYPE-ASSIGN` 78、`E-PP-INCLUDE-NOT-FOUND` 41（宿主工具与 vdso，缺 libc 头文件路径）、`E-CHECK-MISSING-RETURN` 11、`E-TYPE-INCOMPLETE` 9、`E-TYPE-RETURN` 4、`E-TYPE-BITFIELD` 3、`E-C11-DECLARATION` 3，其余 10 个 TU 分属 1–2 条的零散类别。
- 只剩 asm goto / 变参错误的 TU：28 个（image 25、boot 2、vdso 1）。
- 首错聚类（image+boot，711 个 TU）与横跨数百个 TU 的墙见第 3 节；完整聚类见 `kernel-l2-r9-rp13-summary.txt`。
- 首错位置沿用 utiny 的报告位置，宏展开处可能落在注释行或上一个 `#define` 的末尾（r8 报告已记），定位根因须以预处理展开与 clang 干净的最小片段为准。

**8.3 自检与 R8 四道门（2026-12-19 10:33，`fix/v08/selfcheck-r9.log` / `gates-r9.txt` / `evidence-r9.txt`）**

- `bash scripts/self-check.sh` 输出 `PASS: self-check`（rc=0；`schema_self_check` 4 通过、`llms_txt_sync` 5 通过）。
- 在 r9 全量测试单次调用日志里逐个核对：Compiler Oracle（`compiler_oracle` 33 通过）、Diagnostics Quality Oracle（`rustc_diagnostics_parity` 7 通过）、Incremental/Parallel Parity（`incremental_parity` 5 通过、`v03_m5_parallel_incremental` 4 通过）、Frontend SPI Contract（`frontend_spi_contract` 4 通过），以及 `compiler_cli` 14、`pure_compiler_cli_contract` 3、`ir_vm` 23、`fixture_known_red_ratchet` 2，全部 0 失败。

**8.4 覆盖率门禁（AGENTS.md 原样单次命令，09:25:16 → 09:32:46，444 秒，目标目录先清空）**

- rc=0；插桩下 252 个目标、1760 通过、0 失败、4 忽略，与未插桩全量门禁一致（`could-not-compile=0`）；行覆盖 130,088 / 158,095 = **82.28%**（门槛 80%），函数覆盖 6,362 / 7,375 = 86.26%，1021 个 profraw（`fix/i09/lcov-r9.info`）。
- 按 crate 的行覆盖：`utiny-frontend-c` 85.33%（16,777 / 19,662）、`utiny-frontend-cpreproc` 86.54%、`utiny-backend` 81.36%、`utiny-lir` 84.26%、`utiny-ir` 82.76%、`utiny-driver` 92.77%、`utiny-core` 83.56%、`utiny-cli` 87.67%；最低为 `utiny-frontend-minilang` 72.47%、`utiny-frontend-rust` 76.28%、`utiny-frontend-cpp` 77.22%（门槛是工作区整体，不是单个 crate）。

**8.5 逐修复红态复核（`fix/v08/red-recheck-r9.txt`，10:32–10:33，W9-A 补查 10:44）**

r8..r9 的 13 个提交，把其新增或修改的测试文件放回各自父提交（源码取父提交、测试取修复），全部失败，没有"没红"的提交：W9-B 8/8、W9-B2 1/5、W9-C 17/21、W9-D 6/9、W9-E 5/8、AG-2 第一片 13/20、AG-2 第二片 1/15、AG-2 第三片 1/27（三个目标合计）、W9-F 7/7、W9-H2 第一提交 6/6、W9-H2 第二提交 1/7、W9-H3 6/8、W9-A 2/2（失败数/总数）。W9-A 的测试在 `crates/utiny-cli/tests/subcommand_help_parity.rs`，首版复核脚本只查工作区 `tests/`，补查后同样是 RED-ASSERT。

**8.6 用户裁决记录（2026-12-19 05:45–05:58 与 10:25，对话框；取代 r8 报告 8.6 的待裁决项）**

1. `asm goto`：**并入并继续**（AG-2 已并入 r9；LIR + c11-emit 渲染 AG-3 与 SPEC-STD-001 条款修订待做）。
2. 变参：**调用和定义都支持**（ABI-CC-07 由拒绝改为支持；实现未做，计划在 `fix/va1/PLAN.md`）。
3. 引导方式：**PVH，并为 realmode 立项 16 位**（64 位 `vmlinux` + PVH note；4 个 realmode 单元用新立项的 16 位目标，新目标三元组为此获批）。
4. 陷阱策略：**内核构建关检查**（现有 `--safety-checks off`，调用级）。
5. 宿主工具：**也必须经 utiny**（objtool/kconfig/relocs 约 41 个 TU；清单需要宿主 libc 头文件）。
6. 无入口 `--emit obj`：**追认现有语义**（入口检查只属于链接；写进规格待做）。
7. 收尾：同步回 F: 主检出（已完成）、fstrim 回收 C 盘（已完成）、推送并打 tag（tag `l2-r8`/`l2-r9` 仅本地；推送因 GitHub 权限被用户搁置）。
8. L4 口径：**C++ 组件也经 utiny**（SPEC-CPP-001）。
9. `sizeof` 内对未声明函数的调用：**报错**（10:25）——与求值路径一致报 `E-C11-DECLARATION`，同时给无签名的内建调用补返回类型，并把钉住旧行为的严格 profile 测试改成 `__typeof__` 形状加负断言；行为收紧。修复在下一轮。

**8.7 分支与仓库状态**

`verify/linux-7.3.8-tinycore-17.1` 由 `ffb3ac6` 前进到合并提交（`integrate/l2-fixes-r9` @ `39e44f0` 并入验证分支）再加本报告提交；标签 `l2-r9`（annotated）打在报告提交上，`l2-r8` 是它的祖先。没有 push；`main` 仍是 `9d0e22b`；F: 主检出只接收了分支引用与标签（工作树与索引未动）。

**8.8 证据清单（仓库内 `docs/acceptance/evidence/`，均为小体积文本）**

| 文件 | 字节 | 内容 |
|---|---|---|
| `kernel-l2-r9-fulltest-summary.txt` | 55774 | 全量测试单次调用的全部 `Running` / `test result` 行 + 汇总 |
| `kernel-l2-r9-commits.txt` | 2700 | r8..r9 提交清单（13 条）与卡提交映射 |
| `kernel-l2-r9-acceptance.txt` | 4422 | 98 片段矩阵、18-TU 回归集、全片段矩阵（`r9-accept.sh` 输出） |
| `kernel-l2-r9-rp13-summary.txt` | 14977 | RP13 汇总与聚类 |
| `kernel-l2-r9-selfcheck.txt` | 3023 | 自检、R8 四道门、二进制身份 |
| `kernel-l2-r9-coverage.txt` | 1612 | 规范单次覆盖率运行 + 按 crate |
| `kernel-l2-r9-red-recheck.txt` | 2960 | 逐修复红态复核 |
| `kernel-l2-r9-snippets.txt` | 7389 | r9 上仍红的 clang 干净片段 |

仓库外证据位置：集成门 `fix/i09/{fulltest,clippy,release,coverage-canonical}.log`、`fix/i09/lcov-r9.info`、`fix/v08/i09chain4.out`；各卡 `fix/w9a…w9h3/`（红绿输出、提交门日志）；RP13 `/home/admi/utiny-work/rp13/res/*.json`、聚类 `fix/v08/rp13-cluster.txt`；验收 `fix/v08/r9accept.out`；自检与红态复核 `fix/v08/selfcheck-r9.log`、`gates-r9.txt`、`evidence-r9.txt`、`red-recheck-r9.txt`、`red9-*.log`；探针片段与清单 `/home/admi/utiny-work/orch-probe/snip/*.c`、`m-*.json`、`kcopy/rp10-*.json`；编排脚本 `D:\Temp\utiny-orch\*.sh`。

**8.9 UNKNOWN 与保留意见汇总**

- 子代理卡的调用数与 tokens UNKNOWN；W9-F 与 AG-2 第三片的执行方 UNKNOWN；TinyCore 根文件系统落盘路径 UNKNOWN；r2–r7 的全量测试目标数与覆盖率沿用 r8 报告的 UNKNOWN；子代理通道故障原因 UNKNOWN。
- 卡提交里的 TU 计数（142、503、570+）是卡自报，编排者只复核了片段与回归集，未逐个 TU 重数。
- RP13 与二进制验收 `r9-accept.sh` 的前半段（98 片段矩阵、18-TU 回归集）时间上重叠，后者是单进程、未跑 cargo；RP13 的单 TU 耗时统计受此影响的程度 UNKNOWN（整轮 IO 压力 `some avg10` 低于 1）。
- 第 3 节第 9、10 条的根因是推断（未最小复现）；其余墙的根因须由预处理展开确认后才能派卡。

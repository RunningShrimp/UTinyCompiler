# L2 真实规模验证报告（Linux 7.3.8 + TinyCore 17.1）· r18 · 2026-12-25

- 集成对象：`integrate/l2-fixes-r18` @ `14fb3b4d`（r17 `2ae166f` + 102 个提交；线性、无合并提交；390 个文件，+52,841 / −1,714 行）；验证分支 `verify/linux-7.3.8-tinycore-17.1` 由 `f763379`（r17 报告）前进到合并提交 `e8e55c9`（本轮代码并入）再加本报告提交；本轮标签 `l2-r18`（本地，未推送）。
- 事实来源：卡证据目录 `fix/r18*`（108 个），集成门日志 `fix/i18/`，探针 `rp22/`（对照 `rp21/`），对象车道 `rp22/emit/` 与 `fix/v08/emit18*.out`，编排者底稿 `fix/v08/`，独立验证目录 `verify/r18-*/`，分析报告 `orch-probe/r18-kernel-analysis/`、`r18-l2-analysis/`、`r18-l2-freestanding/` 下的 `REPORT.md`，以及第 8.8 节的证据文件。标注：**实测**＝编排者脚本量过；**推断**＝有旁证但未直接量；**UNKNOWN**＝没有可靠数据。
- 执行方式：卡片由子代理工人执行、独立验证代理复核，编排者负责分派、审查与验收；子代理通道多次超出调用与令牌上限，若干卡在预算耗尽后改由新卡或编排者脚本接手（2.3）。所有提交经同一提交门禁（300 行棘轮、卫生、fmt、构建、定向测试、目标 clippy `-D warnings`）。
- **探针输入分两条通道，RP21→RP22 不是整体同一输入的对照。** 767 个内核通道 TU（`stdlib=false`）的清单自 2026-12-20 起未变；43 个宿主通道 TU（41 个宿主工具 + 2 个 vdso）的清单在 2026-12-21 07:00 被重新生成为 `stdlib=true` 并补充宿主 include 路径（宿主工具通道）。两条通道在本报告里分开计数。清单仍缺 Kbuild 的 `-fshort-wchar` 与 `-funsigned-char` 语义（2.4 第 1 条）。
> **L2 门禁（链接产出可引导镜像）未达成。** r18 最终头 `14fb3b4d` 调试二进制在 810 个 config-l3 C TU 上通过 **805** 个（r17 RP21 为 690），失败 5 个。内核通道 767 个 TU（与 RP21 同一清单）：pass→pass 690、fail→PASS 72、pass→FAIL **0**、fail→fail 5；宿主通道 43 个 TU 全部 fail→PASS，但输入与编译器同时变化，各自贡献 UNKNOWN。r17 报告列出的墙除 `E-CHECK-UNINIT-READ`（含 37→5）外全部清零。
> 最终头门禁全绿（全量测试 415 目标 / 2972 通过 / 0 失败 / 4 忽略；行覆盖 83.04%（145,326 / 174,999，708 秒单次规范命令）；clippy、release、fmt rc=0；self-check PASS；R8 四道门通过）。验收（期望表按 clang 裁定更正后重跑）：98 片段期望返回码矩阵 r18 发布/调试均 **98 / 98**（r17 对照 96 / 98，差在 `c9`/`c20`）；18-TU 回归集 17 / 17，`kernel/user` 在 r18 上 rc=0（r17 rc=1）；807 片段矩阵 FIXED 6 / BROKE 2（两处 BROKE 均经 clang 裁定为 r17 的漏报）/ 其它变化 0。逐提交红态复核 100 个提交：97 个 RED-ASSERT；**c51 没有测试层面的行为红态证据**（8.5）。
> 对象车道按本轮确立的“可链接对象”标准（utiny 对象的未定义符号必须是对同一清单输入编译的 clang 对象的子集）实测：内核配置下 805 个通过 check 的 TU 中产出 `.o` **18** 个，其中可链接 **8** 个（脚本判定 7 个，另 1 个宿主通道对象经宿主 clang 基线补测后可链接）。未产出对象的 787 个 TU 里 585 个卡在 asm 聚合操作数、117 个卡在 `asm goto` 的 LIR 降低、74 个被下游 clang 拒绝。L3、L4 未开始。

## 1. 环境基线表

| 项 | 值 | 来源 |
|---|---|---|
| 宿主 / Linux 环境 | 沿用 r14–r17 报告（Windows 10.0.26300 x64、WSL2 Ubuntu 26.04.1、ext4 1007 GB、VHD 在 F: 机械盘） | 沿用 |
| 页缓存回收与 I/O | `.wslconfig` 的 `autoMemoryReclaim=disabled`（是否被本机 WSL 采用 **UNKNOWN**，见 8.10）；本轮集成链、验收、RP22、EP9、逐提交红态复核全程串行；RP22 期间以 `fix/v08/CARGO-HALT` 阻止 cargo/rustc 并发 | 实测（脚本） |
| Rust / 本机 C | rustc 1.99.1（`RUSTUP_TOOLCHAIN=1.99.1`）；Ubuntu clang 21.1.8（经 `ccshim`；下游为 `/usr/bin/clang`） | 实测 |
| 构建环境变量 | 门禁/覆盖率 `CARGO_BUILD_JOBS=4`，构建 `6`；`CARGO_PROFILE_DEV_DEBUG=0`、`CARGO_PROFILE_TEST_DEBUG=0`、`CARGO_PROFILE_RELEASE_DEBUG=0`；`target-i04`（集成/门禁）、`target-cov18`（覆盖率）、`target-red`（红态复核，临时） | 实测 |
| 仓库 | 主检出 `F:\workSpace-self\UTinyCompiler`（`main` @ `9d0e22b`，未动）；ext4 克隆 `/home/admi/utiny-work/UTinyCompiler`；集成工作树 `wt/i03`；文档工作树 `wt/i04` | 实测 |
| 被测对象 | Linux 7.3.8（`orch-probe/kcopy`）；config-l3；TinyCore 17.1 | 实测 / 沿用 |
| 内核构建口径 | `clang -std=gnu11 --target=x86_64-linux-gnu`，三个强制包含；内核通道清单沿用 r14–r17 的 `__OPTIMIZE__=1`；宿主通道清单 `stdlib=true`（r18 起） | 实测 |
| 本轮二进制（最终头 `14fb3b4d`） | 调试 `b482e55636d95833`（57,843,832 字节，`bin/utiny-r18-dbg`，2026-12-25 06:33:46）；发布 `a4a941801bd5441e`（26,666,672 字节，`bin/utiny-r18`，2026-12-25 06:34:42） | 实测 |

## 2. 编排台账

### 2.1 集成轮次（r2–r12 沿用 r13 报告第 2.1 节，未重测）

| 轮次 | 头提交 | 发布二进制（字节 / sha16） | 全量测试（目标/通过/失败/忽略） | 行覆盖 |
|---|---|---|---|---|
| r13 | `f2a7420` | 25037744 / `7fa114fd8a74227b` | 282 / 1929 / 0 / 4 | 82.44%（132,283 / 160,454） |
| r14 | `62685c7` | 25180704 / `45df73f39eb02f47` | 300 / 1974 / 0 / 4 | 82.49%（133,548 / 161,893） |
| r15 | `70c28fb` | 25288648 / `a520fde69d5fc3b5` | 323 / 2009 / 0 / 4 | 82.50%（134,270 / 162,743） |
| r16 | `cd309e8` | 25329744 / `650bf2fed821fea9` | 327 / 2029 / 0 / 4 | 82.50%（134,558 / 163,104） |
| r17 | `2ae166f` | 25338488 / `ba486e60949cc6d9` | 338 / 2053 / 0 / 4 | 82.50%（134,756 / 163,343） |
| r18 | `14fb3b4` | 26666672 / `a4a941801bd5441e` | 415 / 2972 / 0 / 4 | 83.04%（145,326 / 174,999） |

### 2.2 本轮修复台账（2026-12-21 至 2026-12-25，102 个提交，按主题分组）

完整提交清单与改动量见证据 `kernel-l2-r18-commits.txt`；逐卡红/绿/门禁日志汇总见 `kernel-l2-r18-card.txt`。

| 主题 | 提交（卡） | 内容 |
|---|---|---|
| 宿主工具通道 | `fe87b0b`、`fa81c41`、`4d2e966`、`d2e39b7`、`b308bda`、`100e225`、`3904d29` | 从已配置 include 接受宿主同名头文件；清单 `"."` 作为 include 目录；宿主 POSIX 虚拟头与通用 stdio 变参；宿主工具参数属性、深层 `typeof`、自类型局部变量、解引用数组左值；POSIX/ELF 头声明补全；宿主工具入口、`noreturn`、变参 stdio、数组参数与联合初始化语义；hosted 类型重映射、受旗标保护的初始化、`_Bool` 常量与空指针解引用分析 |
| LIR 降低 | `3f2d2b3`、`65157da` | 聚合返回值函数经隐藏 sret 指针降低（r17 EP7 的 491 个 TU 墙）；结构体位域降低为带移位与掩码的字节读写（r17 EP7 的 147 个 TU 墙） |
| C11 语义 | `c6e95f5`、`d4ae438`、`97a086f`、`e2d26d7`、`e224199`、`dfae4dc`、`8be2660` | 聚合类型初始化表达式不做花括号省略；所有声明符的不定长数组由初始化式补全；文件作用域初始化前绑定全部全局单元；函数指针空指针三元与 GNU void 条件臂；freestanding 入口允许 `void main`；无 `break` 的 `do-while(1)` 视为终止；枚举指针转换到底层整数指针 |
| 未初始化读分析（守卫、别名、循环） | `884ae5b`（c17）至 `f01b479`（c80），约 55 个提交 | `Aligned` 包装透明解包；分支守卫关联与路径敏感旗标蕴含；守卫令牌失效与地址逃逸别名分析；循环携带/首轮守卫；恒真 `for` 循环按可达 `break` 判定终止及其类型/遮蔽/volatile 边界；字段级守卫失效与别名写入；别名条件守卫归一化；cast/复合解引用/解引用深度漏洞；常量分支死代码；嵌套块与 `switch` 内可达标签流；`\|\|` 右侧 truthy 事实；语句表达式条件写扫描；重复位掩码/比较条件守卫复用；`goto` 标签初始化合并与基于值事实的 init guard；循环入口空指针守卫的配对初始化不变量；早期退出条件事实持久化；遮蔽退出状态恢复；循环/标签守卫与死状态诊断一致性；`for`-post 死区；按类型与生命周期复用函数局部/临时槽（修 intel core 槽耗尽）；作用域槽所有权；嵌套循环首迭代别名守卫初始化证明 |
| 类型与声明 | `86e3de7`、`de00ef5`、`dc4dc10`、`868f7f8`、`cff6039`、`ce920d6`、`0215994`、`bd5fdfd`、`7040115`、`1dc4ce6`、`826bbd7`、`5873de4` | 块作用域 extern 不完全数组按元素指针 decay；变参尾实参保留 const 限定符；显式 enum→指针/整数强转；`aligned` 字符数组成员的字符串字面量初始化；`typeof(offsetof)` 的运行时数组下标；常量三元表达式参与局部数组长度折叠；匿名 union 内匿名 struct 多字段指定初始化合并；GNU 柔性数组成员结构体数组；局部未定长数组与宏 `sizeof` 的静态类型求值；块作用域 struct tag；hid-core 的 IR 操作数类型；`typeof` 函数类型二级指针声明符 |
| 全局初始化与柔性数组 | `71f64ef`、`4103ff5`、`fa79ce1`、`3e9e355` | `extern const void` 符号的 `GlobalCell`；拆分全局初始化函数并按常量折叠大表指针初始化；柔性数组成员静态初始化与点号访问；backend 渲染柔性数组全局尾部与字节偏移指针 |
| 128 位 | `00556d3`、`a0b1644` | 128 位内存左值成对加载；u128 指针步长与 128 位内存写的实现/拒绝 |
| swapfile 与谓词摘要 | `054791c`（c86）、`6303060`（c87） | 无循环函数的谓词摘要与 `goto` 路径事实（清 `mm/swapfile.o`）；整数转换、`__builtin_expect` 的 long 语义与 volatile 参数拒绝 |
| 回归修复 | `a69e5c3`（c88）至 `efe2531`（c92） | 全局初始化分段 / C23 属性 / 双精度 printf 回归并恢复全 workspace 测试绿；全局 const 判定；浮点 printf 格式；极端浮点格式化；可变全局返回逃逸（taint 泄露）三连修 |
| 窄入口模拟器与合成 init 名 | `f501790`（c94）、`7c00d81`（c95）、`88052c1`（c96）、`a332168`（c97）、`441cbe8`（c98） | 以窄入口只读指令模拟器替代可变全局 taint；修模拟器四类绕过；保留严格合成 init 名并拒绝 const 组帧地址；以模块级不变量识别合成 init（`E-MOD-FORMAT`）并修正成员声明符误拒；保留名判定收窄到必要范围并拒绝空标签表的 `asm goto` |
| K1 / U1 / U2 | `8786534`（K1）、`b617e62`（U1a）、`d74393e`（U1c）、`c8bbbcb`（U1d）；`a8f78b3`、`859e17b`、`2e31858` 被 `e310d1b`、`59b1f31`、`14fb3b4` 撤回 | 指针赋值来源与条件冲突消去证明受守卫指针（清 `block/bio.o`）；守卫事实仅接受裸整数字面量并移除折叠求值；`goto` 标签合并按声明绑定身份对齐遮蔽状态；`check` 与构建对 WholeProjectV2 整程序校验一致（go1/0.2）；条件表达式分支的条件赋值合并初始化状态——**已撤回**，漏报改记为已知缺口（4.5 第 1 条） |

### 2.3 过程事件（如实）

1. **子代理通道的预算失控**：本轮多张卡的工人超出调用上限（一张集成卡 638 次调用；U1 工人 460 次调用、1.7 亿令牌，上限 200 次），另有新派发的子代理在首个模型请求即失败的情形。处置：每卡重新派发新代理而不续用已结束的代理；卡内写明效率上限；集成、门禁、探针与收口由编排者脚本完成。
2. **被驳回的卡**：c81–c85（swapfile 链）连续 5 次未通过独立验证，已归档到 `archive/r18-swapfile-c81-c85`，不在集成分支历史中；该 TU 最终由 c86/c87 以谓词摘要清除。c95、c96 被独立验证驳回（见第 3 条）。c97 仅因工人自行把保留名扩展到 Python/Rust/MiniLang 的命名空间叶段而被驳回，由 c98 收窄。
3. **静默错编译一类问题的关闭过程**：c94 的窄入口模拟器带来四类绕过（c95 修）。c95 被独立验证驳回：严格名字匹配留下静默错编译，并误拒 `__func__` 与 const 复合字面量。c96 改为 C 层保留名，同样被驳回：自 c95 起链接器前缀形式 `__mN___utiny_globals_init` 的初始化函数在模块对象里被静默清空，另有 Go 裸名与 C++ `extern "C"` 的静默错编译，并误拒 union/struct 的函数指针成员。c97 改为 IR 模块级不变量，21 个对抗变体在 VM、llvm-ir、c11 三个通道全部被拒绝且无产物、无静默错编译。
4. **K1 被驳回与 U1/U2**：合并复核发现 K1 自带的常量求值把 `(~0u)/2u` 算成 0，造成漏报；同时发现两个预存漏报（条件表达式操作数内的赋值不被视为条件赋值；`check` 对 go1/0.2 不跑 `verify_ir_v2`）。U1 的 A/C/D 修正了这三处；U1 的 B/E/F（条件表达式赋值）经两次追加修正后全量 RP22 仍有 6 个 pass→fail（799/11），U2 以三个 revert 撤回，回到 805/5。复核代理报告的“嵌套 include 遮蔽”是误报：外层 `p` 是文件作用域暂定定义，按 C11 零初始化。
5. **回归与修复**：c86/c87 之后 workspace 测试一度不绿，c88 恢复并随后续 c89–c92 修正全局 const 判定、浮点格式化与可变全局返回逃逸；本轮还修掉了经 typedef 引入 const 限定的对象赋值漏报（片段 `c9`、`c20`），该行为出现在 c50–c61 之间，具体提交没有中间二进制可定位，**UNKNOWN**。
6. **最终头集成链（`14fb3b4d`，2026-12-25）**：卫生 Cargo diff 0、allow/ignore 0、冲突标记 0、超 300 行 0；debug 构建与 fmt rc=0（06:25:03 → 06:25:30）；全量测试单次调用 415 目标 / 2972 通过 / 0 失败 / 4 忽略（06:25:30 → 06:33:46，496 秒）；clippy `-D warnings` rc=0、release 构建 rc=0（06:33:46 → 06:34:42，56 秒）；调试二进制 `bin/utiny-r18-dbg` sha16 `b482e55636d95833` 与 U2 探针所用二进制逐位一致（可复现构建）；规范覆盖率单次命令 rc=0（708 秒，06:34:42 → 06:46:30，行 83.04%，函数 87.41%）。
7. **验收的首轮与更正**：首轮验收（06:46:30 起，与自检、redlist 合计 10 分 09 秒）在 98 片段矩阵上给出 r18 发布/调试各 94/98、807 片段矩阵 BROKE 2。逐项用 clang 裁定后确认四处 mismatch 与两处 BROKE 都是期望表过时，不是回归（2.4 第 3 条）。验收摘要脚本另有两处匹配模式在从 r17 派生时未被替换，漏掉了全部 r18 行。修正期望表与摘要脚本后重跑验收（08:33:31 → 08:43:31）：r18 发布/调试 **98 / 98**（r17 对照在新表下 96 / 98：`c9`、`c20` 被它放行），18-TU 回归集 r18 17 / 17 且 `kernel/user` rc=0，807 片段矩阵与首轮逐行相同（FIXED 6、BROKE 2）。首轮输出保留为 `fix/v08/r18accept-run1.out`。
8. **EP9 脚本的两个缺陷（均在出结果前或出结果后修正）**：启动前演练发现导出到子进程的函数里清单目录变量未导出，clang 基线会全部缺失，已修复并复验；运行后发现输出文件名与证据脚本的约定不一致（`emitr18.out`、摘要缺 `.txt`），内容完整，收口前按约定名字补了一份副本。
9. **编排者的一次操作失误**：默认模式的 EP9 步骤运行期间，编排者修改了正在被执行的脚本文件。bash 按字节偏移续读脚本，前部多出的 56 字节会让该步骤在 xargs 返回后从错位处继续读，按偏移推算可能带着 `> "$OUT.jsonl"` 重定向执行半截命令并截空结果文件。发现后在步骤结束前把文件逐字节还原；该步骤随后从正确位置续读，汇总完整输出，逐 TU 结果 805 行齐全（`r18-emit-on.jsonl`）。

### 2.4 对 r17 报告的勘误与输入说明

1. **探针清单的字符模型差异（沿用 r15–r17，未修正）**：`rp10-*.json` 清单仍缺内核 Kbuild 的 `-fshort-wchar` 与 `-funsigned-char` 语义；修正后的通过数与 RP22 的精确差异 **UNKNOWN**。
2. **宿主通道清单在 r18 内变更**：43 个宿主工具/vdso TU 的清单于 2026-12-21 07:00 重新生成为 `stdlib=true` 并补宿主 include 路径。r17 报告把这 43 个中的 41 个记为“`E-PP-INCLUDE-NOT-FOUND`，清单未给宿主 libc 头文件路径”的输入口径问题；r18 同时改了输入与编译器，因此这 43 个 fail→PASS **不能**记作同一输入下的编译器进步。
3. **98 片段期望表的四处过时项**：`c9`/`c20`（经 typedef 引入 const 限定的对象赋值，clang rc=1）原登记为期望 0，那是“utiny 不强制 typedef const”的旧行为基线，r18 起改为 1；`y10`/`y13`（clang rc=0）原登记为期望 1，utiny 自 r16 起已接受，r18 起改为 0。裁定记录在 `fix/v08/r18-broke-adjudication.txt`。`w5` 仍是登记在表的已知缺口，期望值保持 utiny 行为，本轮未重新裁定。
4. **r17 报告 8.9 的命令描述有误**：原文称 EP7 命令带 `--safety-checks off`，而 `r11-emit-probe.sh` 实际没有传该参数。r17 的“15 个对象”是默认安全检查配置下产出的，且未经可链接性判定。
5. **回归集脚本的 `errors=` 字段**：`regress18.sh` 按输出中以 `{` 开头的行数统计，警告行也计入；`N-DIAG-TRUNCATED` 来自脚本把诊断上限设在 200。r18 上 `kernel/user` 的 201 行全是警告。
6. **“产出对象数”不等于进展**：EP8 抽样的“17 / 155 产出对象”高估了对象车道——这些对象引用仅宿主 libc 才有的符号与 utiny 自有的未定义符号。本轮起以“可链接对象”为该通道的完成标准（见第 3 节）。

## 3. 分级进度表

| 级别 | 状态 | 依据 |
|---|---|---|
| L0 环境探测与基线复现 | 完成 | 第 1 节环境表 |
| L1 单 TU 压力探测 | 完成 | K 系列缺口清单与最小复现（沿用） |
| L2 整树接入 | **部分** | 前端/中端：config-l3 的 810 个 C TU，r18 通过 **805** 个（内核通道 762/767，宿主通道 43/43；0 panic，0 超时）；目标文件通道（可链接对象）：**8 / 805**；**链接产出可引导镜像：未达成** |
| L3 可启动内核 | 未开始 | 被 L2 门禁阻断 |
| L4 用户态与桌面 | 同上 | 同上 |

L2 门禁未达成的阻断（RP22 与 EP9 实测）：

1. **前端/中端：5 个 TU 只剩 `E-CHECK-UNINIT-READ`，共 17 个报错点**（全部在内核通道）：`arch/x86/lib/insn-eval.o` 5 处（`modrm_mod`、`modrm_reg`、`modrm_rm`、`sib_scale`、`sib_index`）、`drivers/tty/serial/8250/8250_pci.o` 4 处（`tcr`、`quot`、`cpr`×2）、`kernel/sched/fair.o` 4 处（`task_util`、`util_min`、`util_max`、`best_energy_cpu`）、`drivers/virtio/virtio_ring.o` 2 处（`head_flags`×2）、`mm/vmscan.o` 2 处（`ci`×2）。只含 asm goto/变参错误的 TU 为 0。
2. **对象车道第一道墙：asm 聚合操作数**，585 个 TU（`"m"` 582、`"+m"` 3）：`crates/utiny-lir/src/lower/asm.rs` 拒绝任何聚合类型的 asm 操作数。
3. **对象车道第二道墙：`asm goto` 的 LIR 降低**，117 个 TU：`TerminatorV2::AsmGoto` 没有贯穿目标，前端接受而本通道不降低。
4. **对象车道第三道墙：下游 clang 拒绝生成的 C**，74 个 TU（51 种不同消息，`conflicting types` 为主）；EP8 抽样分析的子类：序言里的宿主头文件与内核原型冲突、asm 模板换行未转义、符号操作数名丢失、函数指针初始化式类型、不完整数组元素类型。
5. **可链接性**：产出的 18 个对象里 10 个不可链接——6 个仅多引用内核自带的 `memcpy`/`memset`；1 个（`vdso64/vgetrandom.o`）仅多引用 13 个未折叠的 `__compiletime_assert_*`；`arch/x86/boot/cpu.o` 与 `cpucheck.o` 引用仅宿主 libc 才有的 `calloc`/`exit`/`fprintf`/`malloc`/`stderr`，前者还带 utiny 自有的未定义符号 `__utiny_sl_cpu_name_buf`；`arch/x86/boot/memory.o` 多引用 `memcpy`/`memset` 并带 `__utiny_sl_detect_memory_e820_buf`。另有 `E-LIR-UNSUPPORTED-INST` 9 个、`E-NATIVE-UNSUPPORTED-INST` 2 个。

RP21→RP22 逐 TU 迁移（`rp22-movement.txt`、`rp22-facts.txt`）：690 个 RP21 通过 TU 全部保持通过；fail→PASS 115（内核通道 72、宿主通道 43）；fail→fail 5 个中含错数减少 1（`virtio_ring.o`：`E-C11-SYNTAX` 281 行清除后显露 `head_flags`）、不变 3、变多 1（`8250_pci.o`：`E-TYPE-ASSIGN` 1148 行清除后显露 `tcr` 等四处，仍为失败 TU，不是通过状态回退）。

## 4. 缺口清单

### 4.1 r17 报告的缺口/墙在 r18 的状态

| 条目 | RP21 含 | RP22 含 | 状态 |
|---|---|---|---|
| `E-PP-INCLUDE-NOT-FOUND` | 41 | 0 | 清零；其中宿主通道部分输入已变（2.4 第 2 条），vdso 的 2 个同样在宿主通道 |
| `E-CHECK-UNINIT-READ` | 37 | 5 | 首错 26→5；见第 3 节第 1 条 |
| `E-C11-SYNTAX` | 9 | 0 | 清零（`clocksource.c`、`virtio_ring.c` 的 typeof 成员等） |
| `E-TYPE-OPERATOR` / `E-TYPE-ASSIGN` | 9 / 10 | 0 / 0 | 清零 |
| `E-CHECK-MISSING-RETURN` / `E-IR-TYPE` / `E-CHECK-NULL-DEREF` | 4 / 4 / 4 | 0 / 0 / 0 | 清零 |
| `E-TYPE-STRUCT-INIT` / `E-UNSUPPORTED-FEATURE` | 2 / 2 | 0 / 0 | 清零 |
| `E-C11-DECLARATION` / `E-TYPE-UNKNOWN-FIELD` / `E-LOCAL-SLOT-LIMIT` / `E-TYPE-ARRAY-LENGTH` | 7 / 5 / 3 / 3 | 0 | 清零 |
| `E-C11-LVALUE` | 6 | 0 | 清零 |
| `E-TYPE-QUALIFIER-DISCARD`、`E-TYPE-INCOMPLETE`、`E-TYPE-INDEX`、`E-IR-CAST`、`E-IR-ENTRY`、`E-TYPE-UNION-INIT`、`E-C11-STATIC-ASSERT`、`E-C11-TYPE`、`E-CHECK-ARRAY-BOUNDS`、`E-TYPE-FLEX-ARRAY`、`E-TYPE-STRUCT-FIELD` | 各 1–2 | 0 | 清零 |
| `kernel/user.c:40`（嵌套匿名联合体初始化） | 1 | 0 | 清零（c31）；该 TU 在 r18 上 rc=0 |

### 4.2 本轮量出的墙

| ID | 位置 | 错误 / 现象 | 数量 | 已有设计 |
|---|---|---|---|---|
| R1 | `insn-eval.c`、`8250_pci.c`、`fair.c`、`virtio_ring.c`、`vmscan.c` | `E-CHECK-UNINIT-READ` | 5 TU / 17 处 | `orch-probe/r18-kernel-analysis/REPORT.md`：`8250_pci` 值域 + const 表 + 循环首轮必赋；`fair` `best_energy_cpu` 值域 + 同块耦合初始化，`task_util` 零参谓词 + 参数使用守卫（静态键在函数内稳定的假设，用户裁决）；`vmscan` 只读谓词表 + 字段写效果；`virtio_ring` TU 内契约推断（用户裁决）；`insn-eval` 无裁决（TU 内无调用者，解码器在 `arch/x86/lib/insn.c`） |
| R2 | `crates/utiny-lir/src/lower/asm.rs:36-40` | asm 聚合操作数 `"m"`/`"+m"` 被拒 | 585 TU | 卡 C2：`aggregate_bytes` + `*(unsigned char (*)[n])vR`，仅限内存约束 |
| R3 | `TerminatorV2::AsmGoto` | 无贯穿目标，`E-C11-ASM-GOTO` | 117 TU | 卡 C5：贯穿边 + `LirTerminator::AsmGoto` + 源标签别名；依赖 C1（模板转义、`[name]` 操作数名、空标签表拒绝） |
| R4 | 下游 clang | `E-NATIVE-TOOLCHAIN-FAILED` | 74 TU | 卡 C3（freestanding 序言）、C4（函数指针初始化式类型）、C6、C7；`orch-probe/r18-l2-analysis/REPORT.md` |
| R5 | 生成的 C 的序言与运行时 | 对象引用 `fprintf`/`stderr`/`exit`/`malloc`/`calloc`、多引用 `memcpy`/`memset`、utiny 自有未定义符号 `__utiny_sl_*`、`__compiletime_assert_*` 未折叠；默认安全检查下序言的 `utiny_trap` 让除 6 个外的全部产出对象引用 `exit`/`fprintf`/`stderr` | 不可链接的产出对象：内核配置 10 个、默认配置 12 个 | `orch-probe/r18-l2-freestanding/REPORT.md`：F1 把 `stdlib` 接入 `CodegenOptions`；F2 无 libc 序言；F3 字符串字面量编译期块；F4 在对象内定义 `__utiny_sl_*`；F5 基线子集门禁 |
| R6 | LIR / native | `E-LIR-UNSUPPORTED-INST` 9、`E-NATIVE-UNSUPPORTED-INST` 2 | 11 TU | 未设计 |

### 4.3 本轮引入并已修的回归/缺陷

1. **无 pass→FAIL**：RP22 对 RP21 的 690 个通过 TU 全部保持通过。
2. **U1 条件表达式赋值（已撤回）**：引入 6 个 pass→fail，U2 撤回后恢复；留下的漏报记为已知缺口。
3. **K1 的常量求值漏报（已修）**：U1a 改为只接受裸整数字面量。
4. **合成 init 名的静默错编译（已修）**：c95、c96 两版各留一类，c97 的 IR 模块级不变量关闭；c98 把保留名范围收窄到可能真正碰撞的名字（Go 裸名、C/C++ `extern "C"`）。
5. **workspace 测试不绿（已修）**：c86/c87 之后出现，c88 恢复，c89–c92 清理余下回归。
6. **`asm goto` 空标签表被接受且对象照常产出（已修）**：c98 拒绝，`E-C11-ASM-GOTO-LABEL`。
7. **go1/0.2 的 `check` 与 `build` 校验不一致（已修）**：U1d 让 `check` 同样跑 `verify_ir_v2`。

### 4.4 验收矩阵（最终头 `14fb3b4d`）

- 807 行片段矩阵（`utiny-r17` 发布 → `utiny-r18` 发布，两次运行结果相同）：保持通过 658、保持失败 141、**FIXED 6**（`i10`、`i3`、`p1`、`p3`、`rcp`、`rcp2`）、**BROKE 2**（`c9`、`c20`）、其它变化 0。两处 BROKE 是赋值给经 typedef 引入 const 限定的对象：clang 21.1.8 `-std=gnu11 -fsyntax-only` 对两者均 rc=1（`cannot assign to variable … with const-qualified type`），r17 放行（漏报），r18 报 `E-TYPE-CONST-WRITE`——是修复，不是回归（`fix/v08/r18-broke-adjudication.txt`）。
- 98 片段期望返回码矩阵（期望表按 clang 裁定更正后重跑）：`utiny-r18` 发布 **98 / 98**、`utiny-r18-dbg` **98 / 98**；`utiny-r17` 对照 96 / 98（`c9=0(exp 1)`、`c20=0(exp 1)`）。首轮用未更正的表时 r18 两个二进制为 94 / 98（`fix/v08/r18accept-run1.out`）。
- 18-TU 回归集：`utiny-r17` 与 `utiny-r18` 都是 17 / 17；`kernel/user` 在 r17 上 rc=1、201 条错误、首错 `kernel/user.c:40 E-TYPE-UNION-INIT`，在 r18 上 **rc=0**（输出的 201 条 JSON 诊断全是警告，加一条 `N-DIAG-TRUNCATED`）。回归集 18 个 TU 在 r18 上全部通过 check。

- 仍红的 clang 干净片段 **3** 个，与 r17 相同：`w9t_01`（`E-TYPE-ASSIGN`）、`w9m_11`（`E-C11-SYNTAX`）、`w9_39`（`E-LOCAL-SLOT-LIMIT`，1024 槽上限）；另 18 个探测片段为绿（`fix/v08/w9-redlist-r18.txt`）。

### 4.5 其他缺口与已知问题

1. **条件表达式操作数内的赋值不被视为条件赋值（已知缺口）**：`c ? (p = get_void()) : 0; use(p);` 不报未初始化读；记录在 `tests/u1_uninit_flow_soundness.rs` 的 `known_gap_conditional_expression_assignment_is_not_reported`。再尝试之前需要一个能为任意条件表达式赋值与循环条件上下文命名誉卫的设计。
2. **`insn-eval.o` 没有裁决**：用户 2026-12-24 裁定“TU 内跨过程契约推断”，但该 TU 内没有可推断的调用者；追问对话框未获回答。
3. **探针清单字符模型差异**：见 2.4 第 1 条。
4. **c11-emit 的 WholeProgram 模式拒绝所有可变文件作用域单元**（`E-LIR-UNSUPPORTED-INST`），llvm-ir 通道可以处理；这决定 L4 的 native 通道选型，未裁决。
5. **c11-emit 的 `--safety-checks on` 只发出空指针解引用、除零、溢出陷阱，不发指针越界陷阱**，而帮助文本与生成的头文件承诺与 VM 等价的陷阱；至少应修正措辞，未处理。
6. **EP9 的 clang 基线对宿主通道 TU 不完整**：基线用 `-nostdinc -ffreestanding` 编译，`tools/objtool/libctype.o` 的基线因此缺失。编排者按宿主方式补测（`fix/v08/r18-libctype-baseline.txt`）：clang 对象与 utiny 对象（1,024 字节）的未定义符号均为空，可链接。EP9 脚本对 `stdlib=true` 的清单应改用宿主基线，本轮未改。
7. **用户裁决未实现项**（沿用）：`--emit obj` 无入口的规格条目、16 位 realmode 目标、`.S` 预处理管线扩展、寄存器钉扎不被任何 codegen 遵守。
8. **已知差异**（沿用 r12–r17，本轮未重测）：`(struct point){1,2}.y` 语法错误；数组到 `_Bool`/整数隐式转换；`typeof` 二元合成混合类型一律给 `int` 等。

## 5. 修复提交列表

`2ae166f..integrate/l2-fixes-r18` 共 **102** 个提交（390 个文件、+52,841 / −1,714 行；清单见证据 `kernel-l2-r18-commits.txt`），按主题分组见 2.2。`Cargo.toml` / `Cargo.lock` 相对 r17 无变化（diff 0 行），无新增第三方依赖。逐提交红态复核见 8.5。

## 6. 性能与体积对照表

| 轮次 | 发布二进制（字节） | 全量测试 | 行覆盖 |
|---|---|---|---|
| r13 | 25037744 | 282 / 1929 / 0 / 4 | 82.44% |
| r14 | 25180704 | 300 / 1974 / 0 / 4 | 82.49% |
| r15 | 25288648 | 323 / 2009 / 0 / 4 | 82.50% |
| r16 | 25329744 | 327 / 2029 / 0 / 4 | 82.50% |
| r17 | 25338488 | 338 / 2053 / 0 / 4 | 82.50% |
| r18 | 26666672 | 415 / 2972 / 0 / 4 | 83.04% |

| 性能项 | 数值 | 来源 |
|---|---|---|
| r18 构建 + fmt（最终头，热目标目录） | 27 秒（06:25:03 → 06:25:30） | 实测 |
| r18 全量测试（单次调用） | 496 秒（06:25:30 → 06:33:46，415 个目标） | 实测 |
| r18 clippy（全部目标）+ 发布构建 | 56 秒（06:33:46 → 06:34:42） | 实测 |
| r18 覆盖率（单次命令，清空 `target-cov18`） | 708 秒（06:34:42 → 06:46:30；插桩下 415 / 2972 / 0 / 4，`could-not-compile=0`，行 83.04%，函数 87.41%，1426 profraw） | 实测 |
| 验收 + 自检/R8 + redlist（首轮） | 10 分 09 秒（06:46:30 → 06:56:39） | 实测 |
| RP22 整轮墙钟（最终头 debug `b482e55636d95833`，6 个 worker） | 56 分 49 秒（06:56:39 → 07:53:28；结果文件首末 06:56:40 → 07:53:06） | 实测 |
| RP22 单 TU 耗时（debug，810 个 TU） | 中位数 25.70 秒，p90 42.20 秒，p99 57.80 秒，最大 67.2 秒（`kernel/events/core.o`）；合计 20,077 秒（平均 24.79 秒） | 实测 |
| EP9 内核配置（805 个通过 check 的 TU，4 并发） | 1193 秒（07:53:28 → 08:13:21） | 实测 |
| EP9 默认安全检查（805 个 TU，4 并发） | 1172 秒（08:13:21 → 08:32:53） | 实测 |
| 逐提交红态复核（`2ae166f..14fb3b4d`，100 个提交，冷目标目录） | 336 秒（08:32:53 → 08:38:29） | 实测 |

## 7. 结论

验证到 L2（部分）。

- r18（`14fb3b4d`）门禁实测：全量测试 415 目标 / 2972 通过 / 0 失败 / 4 忽略；行覆盖 83.04%（145,326 / 174,999，门槛 80%），函数覆盖 87.41%（7,536 / 8,621）；clippy `-D warnings` 与发布构建 rc=0；`cargo fmt --all -- --check` rc=0；`self-check` PASS；R8 四道门通过。
- 前端/中端整树探针（RP22，810 个 config-l3 C TU，最终调试二进制 `b482e55636d95833`）：通过 **805**、失败 **5**、0 panic、0 超时。内核通道 767 个 TU 与 RP21 同一清单：pass→pass 690、fail→PASS **72**、pass→FAIL **0**、fail→fail 5。宿主通道 43 个 TU 全部由失败转为通过，但清单在 r18 内变更，输入与编译器各自的贡献 **UNKNOWN**。r17 报告的墙除 `E-CHECK-UNINIT-READ`（含 37→5）外全部清零。
- 剩余 5 个 TU 全部卡在 `E-CHECK-UNINIT-READ`（17 处）；其中 `insn-eval` 没有裁决。
- 对象车道按“可链接对象”标准：内核配置下 805 个通过 check 的 TU 产出 `.o` **18** 个，可链接 **8** 个（脚本判定 7 个，`tools/objtool/libctype.o` 经宿主 clang 基线补测后可链接）；r17 的聚合返回值（491）与位域字段（147）两道 LIR 墙已清除，后面是 asm 聚合操作数（585）、`asm goto` 降低（117）与下游 clang 拒绝（74）。
- 验收：98 片段期望返回码矩阵 r18 发布/调试均 98 / 98（期望表四处过时项已按 clang 裁定更正；r17 对照 96 / 98）；18-TU 回归集 17 / 17，`kernel/user` rc=0；807 片段矩阵 FIXED 6（`i10`、`i3`、`p1`、`p3`、`rcp`、`rcp2`）/ BROKE 2（`c9`、`c20`，经 clang 裁定为 r17 的漏报）/ 其它变化 0。
- 逐提交红态复核（102 个提交）：**97 个 RED-ASSERT**，2 个没有测试文件，2 个 NOT-RED（一个 revert；c88 的红态是修复前的全量日志 11 失败），1 个 INVALID（c51）。**c51 没有测试层面的行为红态证据**，其行为变化只有内核探针层面的佐证（8.5）。
- **L2 门禁（链接产出可引导镜像）未达成**：前端/中端 99.4% 的 TU 通过，但对象车道只有 8 个可链接对象，链接与引导未开始。L3、L4 未开始。

## 8. 验证报告

**8.1 r18 集成验收（编排者实测，最终头 `14fb3b4d`，2026-12-25）**

- 集成：`integrate/l2-fixes-r18` @ `14fb3b4d`（工作树 `wt/i03`；r17 `2ae166f` + 102 个提交，线性无合并）；卫生：Cargo diff 0 行、新增 allow/ignore 0、冲突标记 0、改动 crate 文件超 300 行 0（`fix/v08/r18final.out`）；`cargo fmt --all -- --check` rc=0。
- 全量测试单次调用（`--no-fail-fast`，`fix/i18/fulltest.log`，06:25:30 → 06:33:46，496 秒）：415 个目标，2972 通过，0 失败，4 忽略。
- clippy（全部目标，`-D warnings`）rc=0；发布构建 rc=0（56 秒）；`bin/utiny-r18` sha16 `a4a941801bd5441e`、26,666,672 字节；调试二进制 `bin/utiny-r18-dbg` sha16 `b482e55636d95833`（06:33:46 刷新）。
- 验收（首轮 06:46:30 起；期望表更正后重跑 08:33:31 → 08:43:31）：98 片段期望返回码矩阵 `utiny-r18` 发布与 `utiny-r18-dbg` 均 98 / 98，`utiny-r17` 对照 96 / 98（`c9`、`c20` 被 r17 放行）；18-TU 回归集 r17 与 r18 都是 17 / 17，`kernel/user` 在 r17 上 rc=1（201 条错误，首错 `kernel/user.c:40 E-TYPE-UNION-INIT`），在 r18 上 rc=0；807 片段矩阵 FIXED 6（`i10`、`i3`、`p1`、`p3`、`rcp`、`rcp2`）/ BROKE 2（`c9`、`c20`，clang 均判非法，r17 为漏报）/ 其它变化 0（保持通过 658、保持失败 141）。
- 日志：门禁链 `fix/v08/r18final.out`；验收 `fix/v08/r18accept.out`（首轮 `r18accept-run1.out`）；摘要 `fix/v08/accept-r18-summary.txt`；裁定 `fix/v08/r18-broke-adjudication.txt`；覆盖率日志 `fix/i18/coverage-canonical.log`。

**8.2 内核探针 RP22（最终头 debug `b482e55636d95833`，810 个 TU，清单分两条通道）**

- 结果：**805 通过 / 5 失败 / 0 panic / 0 超时**（`rp22/res/*.json` 810/810）；通过按桶 boot 31、image 725、vdso 6、host 43；失败全部在 image 桶。
- 按通道（清单 `stdlib` 标志）：内核通道 767 个 TU（`stdlib=false` + `__OPTIMIZE__=1`，清单自 2026-12-20 未变）762 通过 / 5 失败；宿主通道 43 个 TU（`stdlib=true`，清单 2026-12-21 07:00 重新生成）43 通过。
- 对比 RP21（r17）：内核通道 pass→pass 690、fail→PASS **72**、pass→FAIL **0**、fail→fail 5（含错数减少 1、不变 3、变多 1）；宿主通道 fail→PASS 43（输入已变，不计入编译器对照）；合计 fail→PASS 115。只含 asm goto/变参错误的 TU 为 0。
- 首错分布（全部 5 个失败 TU）：`E-CHECK-UNINIT-READ` 5。含错计数：r17 报告列出的 26 个错误码在 RP22 里 25 个为 0，`E-CHECK-UNINIT-READ` 为 5。
- 耗时：整轮 **56 分 49 秒**；单 TU 合计 20,077 秒、平均 24.79 秒、中位数 25.70 秒、p90 42.20 秒、p99 57.80 秒、最大 67.2 秒。
- 说明：内核通道清单与 RP21 相同；清单与 Kbuild 的 `-fshort-wchar` / `-funsigned-char` 差异仍在（2.4 第 1 条），对 RP22 的影响 **UNKNOWN**。

**8.3 自检与 R8 四道门（`fix/v08/selfcheck-r18.log` / `gates-r18.txt` / `evidence-r18.txt`）**

- `bash scripts/self-check.sh` 输出 `PASS: self-check`（rc=0）。
- 在最终头 `14fb3b4d` 的全量测试单次调用日志里逐个核对：Compiler Oracle（`compiler_oracle` 33 通过）、Diagnostics Quality Oracle（`rustc_diagnostics_parity` 7 通过）、Incremental/Parallel Parity（`incremental_parity` 5 通过、`v03_m5_parallel_incremental` 4 通过）、Frontend SPI Contract（`frontend_spi_contract` 4 通过），以及 `compiler_cli` 14、`pure_compiler_cli_contract` 3、`ir_vm` 23、`fixture_known_red_ratchet` 2，全部 0 失败。

**8.4 覆盖率门禁（AGENTS.md 原样单次命令，目标目录先清空）**

- rc=0；插桩下 415 个目标、2972 通过、0 失败、4 忽略，与未插桩全量门禁一致（`could-not-compile=0`）；行覆盖 145,326 / 174,999 = **83.04%**（门槛 80%），函数覆盖 7,536 / 8,621 = **87.41%**，1426 个 profraw（`fix/i18/lcov-r18.info`）。
- 单次命令耗时 **708 秒**；按 crate 的行覆盖见 `kernel-l2-r18-coverage.txt`（最低三项：`utiny-frontend-minilang` 72.49%、`utiny-frontend-rust` 76.32%、`utiny-frontend-cpp` 77.23%；门槛是工作区整体）。

**8.5 逐提交红态复核（`fix/v08/red-recheck-r18.txt`，最终头 `14fb3b4d`）**

- `verify-red.sh 2ae166f integrate/l2-fixes-r18`：`checked=100 red-assert=97 red-compile=0 not-red=2 invalid=1`，`checkout errors recorded: 0`（08:32:53 → 08:38:29）。逐提交日志 `fix/v08/red18-<hash>.log`：首个提交为冷构建（44 个 crate），其余每个提交都在父提交上真实增量构建后运行，例如 `633c4d1` 重新编译 `utiny-frontend-c` → `utiny-frontends` → `utiny-driver` → `utiny-compiler` 后 `8 passed; 21 failed`。逐条结论见证据 `kernel-l2-r18-red-recheck.txt`。
- NOT-RED 两个：
  - `e310d1b`（U1f 的 revert）：revert 把测试文件一并还原，还原后的测试在父提交上 13 通过 / 0 失败，这是 revert 的性质；被它撤回的 `2e31858` 本身是 RED-ASSERT。
  - `a69e5c3`（c88，修复回归并恢复 workspace 测试绿）：它改动的 `backend_spi_contract`、`native_obj_global_defs` 在父提交上通过（25 / 0）。它的红态是修复前的全量日志：405 目标 / 2849 通过 / **11 失败**（`fix/r18c88/baseline-full.log`、`baseline-targeted.log`），修复后 2860 通过 / 0 失败（`final-full.log`）。verify-red 只跑该提交改动的测试文件，量不到这类提交，以卡证据为准。
- INVALID 一个：`fa79ce1`（c51，柔性数组成员静态初始化与点号访问）。该提交改动了 20 个测试文件，其中 4 个目标在父提交上编译不过。编排者补做的独立运行（`fix/v08/r18-c51-independent-red.log`）：只取该提交的 `tests/c_flexible_array_init.rs` 在父提交 `4103ff5` 上运行，同样编译不过——测试要读取本提交新增的 `TypeKind::Struct.flex_member` 字段，按 verify-red 的分类属 RED-COMPILE。卡内的 `red.log` 保存的是更早的 8 测试版本，在基线上是 **8 通过 / 0 失败**，没有红。因此 **c51 没有测试层面的行为红态证据**；它的行为变化只有内核探针层面的佐证：`kernel/pid.o`（`kernel/pid.c:50`）与 `mm/init-mm.o`（`mm/init-mm.c:33`）在 RP21 报 `E-TYPE-UNKNOWN-FIELD`，RP22 通过。这是本轮 100 个提交里唯一一个 TDD 红态不完整的提交。
- 没有测试文件的提交：`859e17b`（U1b 回归修正）与它的 revert `59b1f31`；U1b 回归修正的行为由 U2 整体撤回。

**8.6 用户裁决记录**

r17 报告 8.6 的条目沿用。本轮新增（2026-12-24，AskUserQuestion）：

1. `insn-eval` / `virtio_ring`：采用 **TU 内跨过程契约推断**；不采用“接受 808/810”，不采用标注文件。`insn-eval` 的 TU 内没有调用者，追问对话框未获回答，该 TU **没有裁决**。
2. 四个可证明的 TU（`block/bio`、`8250_pci`、`fair`、`vmscan`）：**全修**，顺序 bio → 8250_pci + fair 值域 → vmscan，每卡独立验证，连续驳回后停下记录。
3. `fair` 的 `sched_asym_cpucapacity` 静态键可在函数内假定稳定（内核惯例）；在报告里标注。

编排者自己的判断（对话框未获回答，不构成用户裁决）：`stdlib:false` 时向下游命令加 `-ffreestanding` 并纳入指纹；freestanding 下陷阱用 `__builtin_trap()`；F5 基线子集门禁保持严格、不设白名单。

**8.7 分支与仓库状态**

`verify/linux-7.3.8-tinycore-17.1` 由 `f763379`（r17 报告）前进到合并提交 `e8e55c9`（`integrate/l2-fixes-r18` @ `14fb3b4d` 并入验证分支）再加本报告提交；标签 `l2-r18`（annotated）打在报告提交上，`l2-r17` 是它的祖先。没有 push；`main` 仍是 `9d0e22b`；F: 主检出只接收分支引用与标签。

**8.8 证据清单（仓库内 `docs/acceptance/evidence/`，均为文本）**

| 文件 | 内容 |
|---|---|
| `kernel-l2-r18-fulltest-summary.txt` | 全量测试单次调用的全部 `Running` / `test result` 行 + 汇总 |
| `kernel-l2-r18-commits.txt` | r17..r18 提交清单（102 条）与改动量 |
| `kernel-l2-r18-acceptance.txt` | 98 片段矩阵、18-TU 回归集、807 片段矩阵（重跑后的 `r18accept.out` + 摘要） |
| `kernel-l2-r18-rp22-summary.txt` | RP22 汇总、聚类（对 RP21）、逐 TU 迁移、耗时 |
| `kernel-l2-r18-selfcheck.txt` | 自检、R8 四道门、二进制身份、提交清单 |
| `kernel-l2-r18-coverage.txt` | 规范单次覆盖率运行 + 按 crate |
| `kernel-l2-r18-red-recheck.txt` | 逐修复红态复核 |
| `kernel-l2-r18-snippets.txt` | r18 上仍红的 clang 干净片段 |
| `kernel-l2-r18-walls.txt` | RP21 → RP22 全量诊断含计数与首错分布 |
| `kernel-l2-r18-emit-probe.txt` | EP9 对象车道（内核配置全文摘要 + 默认配置摘要行） |
| `kernel-l2-r18-card.txt` | 108 个卡证据目录里红/绿/门禁日志的汇总 |
| `kernel-l2-r18-movement.txt` | RP21 → RP22 迁移细节：首错去向、pass/fail 迁移、首错码分布 |

仓库外证据位置：集成门 `fix/i18/{build,fulltest,clippy,release,coverage-canonical}.log`、`fix/i18/lcov-r18.info`、`fix/v08/r18final.out`；卡 `fix/r18*/`（红/绿/门禁）与独立验证 `verify/r18-*/`；探针目录 `/home/admi/utiny-work/rp22/`（`res/*.json`、`diag/*.out`、`emit/base/` 下的 clang 基线）、对照 `rp21/`；底稿 `fix/v08/rp22-{cluster,facts,walls,movement}.txt`、`fix/v08/rp22.out`；验收 `fix/v08/r18accept.out`、`r18accept-run1.out`、`accept-r18-summary.txt`、`r18-broke-adjudication.txt`；EP9 `fix/v08/emit18.out`、`emit18-on.out`、`r18-emit.jsonl`、`r18-emit-on.jsonl`、`r18-emit-linkable.txt`、`r18-emit-linkable-on.txt`；编排脚本 `D:\Temp\utiny-orch\r18-*.sh`。

**8.9 EP9：目标文件通道（最终头发布二进制 `a4a941801bd5441e`）**

- 做法：对 RP22 里通过 `check` 的 **805** 个 TU，逐个执行 `utiny build --emit obj --target native --target-triple x86_64-unknown-linux-gnu --backend c11-emit --safety-checks off --cc-arg -O0`（内核配置，无入口语义沿用用户追认）；产出对象的，取 `nm -u`，与同一清单输入的 clang 对象比较（`clang -E -undef -nostdinc` 后 `clang -c -O0 -ffreestanding`；`-O2` 子集另计，仅供参考）；耗时 1193 秒（07:53:28 → 08:13:21，4 并发；`fix/v08/emit18.out` / `r18-emit.jsonl`）。
- 产出目标文件 **18 / 805**；未产出 787 个：`E-LIR-UNSUPPORTED-TYPE` 585（asm 聚合操作数 `"m"` 582、`"+m"` 3）、`E-C11-ASM-GOTO` 117、`E-NATIVE-TOOLCHAIN-FAILED` 74、`E-LIR-UNSUPPORTED-INST` 9、`E-NATIVE-UNSUPPORTED-INST` 2。
- **可链接 7 / 18（脚本判定）**：`arch/x86/boot/edd.o`（824 字节）、`arch/x86/boot/regs.o`（5,160）、`arch/x86/boot/version.o`（1,000）、`arch/x86/kernel/cpu/capflags.o`（34,464）、`drivers/tty/vt/consolemap_deftbl.o`（1,680）、`scripts/mod/empty.o`（664）、`tools/objtool/libsubcmd/subcmd-config.o`（1,440）；对 clang `-O2` 基线的子集为 6 个。另 1 个 `tools/objtool/libctype.o`（1,024 字节）的 clang 基线在脚本里缺失（宿主通道 TU，基线的 `-nostdinc` 解析不了系统头文件）；编排者按宿主方式补测后两者的未定义符号均为空，可链接（`fix/v08/r18-libctype-baseline.txt`），内核配置下的可链接数为 **8 / 18**。
- 不可链接 10 个：仅多引用 `memcpy`/`memset`（内核自带）的 6 个——`arch/x86/boot/{compressed/cpuflags,cmdline,a20,cpuflags}.o`、`arch/x86/lib/{inat,misc}.o`；`arch/x86/boot/memory.o` 另有 utiny 自有未定义符号 `__utiny_sl_detect_memory_e820_buf`；`arch/x86/boot/cpu.o`（`calloc`、`exit`、`fprintf`、`malloc`、`stderr`、`memcpy`、`memset`、`__utiny_sl_cpu_name_buf`）与 `arch/x86/boot/cpucheck.o`（`calloc`、`exit`、`fprintf`、`malloc`、`stderr`、`memcpy`、`hdr`）引用仅宿主 libc 才有的符号；`arch/x86/entry/vdso/vdso64/vgetrandom.o` 多引用 13 个 `__compiletime_assert_*`（常量分支未折叠）。
- 默认安全检查配置（`--cc-arg -O0`，与 EP7/EP8 的口径可比；`fix/v08/emit18-on.out` / `r18-emit-on.jsonl`）：产出目标文件同样 **18 / 805**，失败分布与内核配置一致；可链接 **6 / 18**（对 clang `-O2` 基线的子集 6 个）。`arch/x86/boot/regs.o` 在该配置下多引用 `exit`/`fprintf`/`stderr` 而不可链接；`tools/objtool/libctype.o` 的基线同样缺失，未在该配置下补测。除可链接的 6 个外，每个产出对象都引用 `exit`/`fprintf`/`stderr`——默认配置的序言 `utiny_trap` 所致（11 个 TU）。按类别：引用仅宿主 libc 才有符号的 11 个 TU、其他多余符号 10 个、utiny 自有符号 2 个。
- 与 r17 EP7 对照：r17 在 690 个通过 check 的 TU 上产出 15 个对象，其中 638 个 TU 停在聚合返回值（491）与位域字段（147）两道 LIR 墙；r18 这两道墙已清除，产出的对象仍是同一量级（18 个），墙移到了 asm 聚合操作数、`asm goto` 与下游 clang。

**8.10 UNKNOWN 与保留意见汇总**

- 宿主通道 43 个 TU 的 fail→PASS 中，清单变更与编译器改进各自的贡献 **UNKNOWN**。
- 探针清单缺 Kbuild 的 `-fshort-wchar` / `-funsigned-char` 语义：修正清单后的通过数与 RP22 的精确差异 **UNKNOWN**。
- `insn-eval.o` 的处理方式没有裁决。
- `c9`/`c20` 的正确拒绝由 c50–c61 之间的哪个提交引入 **UNKNOWN**（留存的中间二进制只到 c49 头与 c62 父提交）。
- `.wslconfig` 的 `autoMemoryReclaim=disabled` 是否被本机 WSL 采用 **UNKNOWN**（沿用 r13）。
- 覆盖率单次命令本轮 708 秒（r17 574 秒、r16 576 秒、r15 1275 秒、r14 1416 秒；差异原因 **UNKNOWN**）。
- 可链接判定的 clang 基线取 `-O0`（与 utiny 下游同优化级别）；基线自身受 `-O2` 内联与死代码消除影响，`-O2` 子集数仅作参考。
- RP22 的 `rp22/diag/*.out` 每 TU 上限 1024 条错误、`rp22/res/*.json` 的 `other` 上限 60 条；EP9 的 `r18-emit*.jsonl` 每个 TU 最多列出 16 个多余符号（`n_extra` 为完整计数）。

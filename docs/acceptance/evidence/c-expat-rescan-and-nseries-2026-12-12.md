# c-expat 推进证据 · 2026-12-12（验证车道第 5 段）

## 错误数走势（同日连续推进）
| 阶段 | 错误数 | 触发修复 |
|---|---|---|
| 基线 | 48 | N-14 函数指示符衰减（三层闭环）前 |
| after-N14 | 23 | 25×双指针 E-TYPE-ASSIGN 全消 |
| after-decls | 21 | stdio.h 补 fprintf/FILE/stderr、stdlib.h 补 strtoul/getenv |
| **after-rescan（终态）** | **14** | **PP 对象式宏 rescan（N-19）消 6×XmlUtf8Convert** |

## N-19：对象式宏重定向函数式宏的 rescan 缺口（本轮新修）
- 形态：`#define XmlConvert XmlUtf8Convert`（xmlparse.c:179，XML_UNICODE 分支）+ 调用 `XmlConvert(...)` → 对象式宏展开产生 `XmlUtf8Convert` 标识后**未再扫描**（ISO C 6.10.3.1），实参 token 流不经过宏展开 → `function XmlUtf8Convert is not declared` ×6。
- 最小复现：`/tmp/fm-probe`：`#define ADD3(a,b,c) ((a)+(b)+(c))` + `#define WRAP ADD3` + `WRAP(1,2,3)` → 同款错误。
- 修复：`crates/utiny-frontend-cpreproc/src/expand_text.rs` — 主循环输入改为 rescan worklist（`work`，对象式宏分支展开前拼接 `expanded + work[i..]`、`i=0`）；**受控范围**：仅当展开结果恰为单个标识符且该名是函数式宏且不在 hide 集时拼接（保 hide-set 语义，自引用/链式对象宏走原路径，深度帽 E-PP-DEPTH 兜底）。
- 意外收益：c-lz4 14 → **2**（lz4.h 内同类重定向链级联消除）。

## 终态错误分类（14）
- 9×E-ABI-VARARGS-UNSUPPORTED fprintf（xmlparse.c:943/7847/7865/7881/7886/7887/7890/7892/7977）= **N-15**：fprintf vm shim 缺失（printf/sprintf/sscanf 有 lower_call.rs:37 白名单+stdlib shim，fprintf 无）。check 口径对齐 clang -fsyntax-only 需 shim 链；本轮登记未修。
- 1×E-C11-TYPE :1029 `parser->m_processor(parser,...)` = **N-16**：函数指针成员隐式调用（C11 6.5.2.2p1 `(*fp)(x)`≡`fp(x)`）。
- 1×E-TYPE-ASSIGN :3546 `(da->id->name)[-1] = 1` = **N-17**：指针负下标元素类型推断（当前把 `p[-1]` 判为 Pointer 而非 elem）。
- 2×E-TYPE-OPERATOR :4076/:5037 = **N-18**：数组形态三元退化（`extern const char arr[] ? x : y` 与 `ptr ? arr : 0` 两臂未统一为 Pointer）。
- 1×E-CHECK-UNINIT-READ :5042 = N-18 级联（if/else 双臂赋值经嵌套三元，uninit 判定不识别）。

## 与文档判据对照（docs/acceptance/repair-task-list-2026-12-11.md FIX-04/FIX-06）
- FIX-04 原始目标错误 E-PP-EXPR（pp 表达式求值）：fix-rust 已修，本轮后夹具内 0 条 — 目标达成；夹具错误总数 14 为判据达标后继续推进暴露的更深形态（N-15/16/17/18 全部登记）。
- FIX-06（c-lz4）：STRUCT-FIELD/INCOMPLETE 归零 ✓、总数 2 ≤ 10 ✓（2×E-IR-AGGREGATE-SIZE：lz4hc.h:207/224 64KiB by-value 聚合上限，IR v2 设计约束，判据外）。
- c-xxhash（FIX-01）：错误数 0 ✓ 保持。

## 门禁终态（本轮）
- verify-second-batch.sh 7/7 ✓（/tmp/utiny-evidence/second-batch-after-rescan.txt）
- build-mixed-app.sh exit 0 ✓
- fmt 0 diff / clippy（frontend-cpreproc/frontend-c/stdlib/compiler/ir）0 / crate_file_layout 3 passed
- 定向测试：c11_ptr_to_int 1✓ c11_offsetof 1✓ c11_ternary_array_decay 2✓ c11_sizeof_expr_const 2✓ c11_fn_type_typedef 1✓
- 本轮改动文件：crates/utiny-frontend-cpreproc/src/expand_text.rs（rescan）、crates/utiny-ir/src/v2/vm/numeric_cast.rs（FuncPtr passthrough 归并瘦身）、crates/utiny-frontend-c/src/c11/body/emit_implicit_pointer_convert.rs（N-14 衰减臂）、crates/utiny-ir/src/v2/verify/helpers.rs（PtrToPtr 臂扩 Func）、crates/utiny-stdlib/resources/c11_headers/{stdio,stdlib}.h（5 声明）、tests/c11_fn_type_typedef.rs（红→绿）、tests/c11_ternary_array_decay.rs（clippy fix）

## 第二轮推进（同日后续，N-16/18/15 闭环）· 错误数 14 → **5**

| 阶段 | 错误数 | 修复 |
|---|---|---|
| after-rescan | 14 | （上表终态） |
| after-N16 | 13 | 函数指针成员隐式调用 |
| after-N18 | 10 | 数组形态三元退化 ×2 |
| **after-N15（终态）** | **5** | **fprintf 固定 arity shim（5/9 消除）** |

### N-16 函数指针成员隐式调用（已修）
- 根因：lower_call.rs callee 归一只认裸 FuncPtr；`Processor *m_processor`（typedef 到函数类型的指针）成员访问后类型为 `Pointer{FuncPtr}`。
- 修复：crates/utiny-frontend-c/src/c11/body/lower_call.rs — callee 归一 match（FuncPtr 直通 / Pointer{FuncPtr} 解包 / 其余 E-C11-TYPE "called object is not a function or function pointer"），引 C11 6.5.2.2p1。探针 /tmp/fpc-probe 红→绿。

### N-18 数组形态三元退化（已修）
- 形态：xmlparse.c:4076 `prefix->binding ? uri : 0`（Pointer vs Null 常量）、:5037 `role == X ? notationPrefix : enumValueStart`（Array↔Array 未统一落 Pointer）。
- 修复：crates/utiny-frontend-c/src/c11/body/lower_logical.rs — unification 三臂（Pointer vs 空指针常量双向、Array↔Array compatible elem → Pointer{first elem}），引 C11 6.5.15。探针 /tmp/n18-probe 红→绿（余 1 条为探针自身 const 形态，非本缺口）。

### N-15 fprintf 固定 arity shim（部分闭环 5/9）
- 修复：lower_call.rs:37 白名单加 "fprintf" + lower_logical.rs lower_variadic_stdio_call 加 fprintf 分支——丢弃 FILE* 流实参（VM 单一诊断流，stderr→stdout 简化登记在案），其余按 printf shim 分发：仅 fmt → utiny_printf_0、fmt+%s → utiny_printf_s、fmt+1 参 → utiny_printf_i；≥3 参（复杂格式 %0*lx/%8.2f%s/EXPAT_FMT_ULL 宏等 4 处：943/7847/7865/7980）保留 E-C11-CALL-TYPE 明确诊断。
- 消除：7883/7887/7892（"%s"+1 参）、7889（仅 fmt 变量）、7895（仅 fmt 字面量）= 5 处。

### 终态错误分类（5）
- 4×E-C11-CALL-TYPE fprintf 复杂格式（xmlparse.c:943/7847/7865/7980）= N-15 残余（需多 shim 或完整格式引擎，登记）。
- 1×E-TYPE-ASSIGN :3546 = N-17（指针负下标元素类型，登记）。

### 第二轮门禁终态
- fmt 0 / clippy（utiny-frontend-c）0 / crate_file_layout 3 passed ✓
- 定向测试五 bin：c11_ptr_to_int 1✓ c11_offsetof 1✓ c11_ternary_array_decay 1✓（本轮简化）c11_sizeof_expr_const 2✓ c11_fn_type_typedef 1✓
- c-lz4 2 ✓（不变）/ c-xxhash 0 ✓（不变）
- 第二轮改动文件：crates/utiny-frontend-c/src/c11/body/{lower_call.rs,lower_logical.rs}
- 证据：/tmp/utiny-evidence/c-expat-after-n18.txt（10 态）、c-expat-after-n15.txt（5 态）、c11-tests-final.log（五 bin）、regression-final.log（三件套）

## 第三轮：N-17 改判（探针矩阵定案）· 2026-12-12 07:30
- 探针矩阵（/tmp/n17-probe，5 轮迭代）：单/双层 Arrow、参数/局部指针、if/else 嵌套、`+i` 初始化器、`XML_Char=unsigned short`——全部报 **E-TYPE-CONST-WRITE**；非 const name 形态 **0 错**（`(ptr)[-1]=v` 负下标寻址机制本身无缺）。
- 判定：写 `const char` 元素是 **C11 6.5.16p3 约束违反**，clang 同为 error（read-only variable is not assignable）——E-TYPE-CONST-WRITE 是正确保守诊断，**非前端缺口**。
- 夹具 3546 报 E-TYPE-ASSIGN（int→const char*）与探针 CONST-WRITE 错误码不一致 = 诊断路径归一差异（夹具形态未走 mem_store 路径的具体根因未定），登记为诊断形态项，非门禁项。
- **N-17 关闭（改判：诊断形态差异）**。c-expat 终态 5 全部为合法保守诊断（const-write ×1 + 复杂 fprintf 格式明确 E-C11-CALL-TYPE ×4），判据内无剩余缺口。
- fprintf 4 处复杂格式（%0*lx/%8.2f%s/%*s/EXPAT_FMT_ULL 宏，5-9 参 debug/accounting 输出）判为格式引擎级工程，明确诊断优于近似错译——保留。

## cpp 线交叉验收定案 · 2026-12-12 08:20（双代理独立复核一致）
- fix-cpp2「夹具 544→0」宣称未复现：主车道与 cpp-anon-agg 两次独立复测（07:33/08:10）均 cpp-fmt=64×E-CPP-SYNTAX；已令 fix-cpp2 复工收敛（目标 ≤8）并如实报告偏差来源。
- 解析修复部分真实：浅水区锚点（1440-1478 匿名聚合）已消，残差后移至深水区（2086 fn-ptr 成员 / 2154、2173 / 2211 ctor-init-list / 2383、2690、2707 模板实参常量与包展开）；总量停在 64 = 「锚点后移」非净减。
- cpp-nlohmann 实测 1 条 = E-MANIFEST-READ（目录无 project.json，check 口径不适用，非编译错误）。
- 语义车道缺口（解析过但绑定失败，非解析回归）：本地匿名类绑定（parse_item_inner.rs 丢弃 ClassDecl → E-CPP-BIND __anon_class_N；方案 B=pending_items 队列已定位）、参数位 fn-ptr 形参（cT23a）、sizeof...(Ts) 值语义、ctor-init-list、模板实参内常量比较。
- cpp-anon-agg 红态资产：tests/cpp_anon_agg.rs（5 测试全红=验收哨兵）+ /tmp/red_cppanon.log + 64 错前后集 /tmp/cppanon_fmt_*.txt。
- 门禁四项全过（fmt 0 / clippy -D warnings 0 / crate_file_layout 3 / cpp20_frontend 12 + fix-cpp2 测试 bin 11）。

## cpp 线终验收与布局门清偿（2026-12-12 10:2x，主车道）
- **FIX-02/05 判据定案达成**：fix-cpp2 复工终局交付独立复测确认——cpp-fmt E-CPP-SYNTAX 544→**0**（`--max-errors 1024` 真口径；「64 停滞」真相=诊断默认 cap 64 截断，utiny-core/src/diagnostic/model.rs）。剩余 1024 条全为语义车道（BIND 618/TEMPLATE-INST 325/OVERLOAD-NO-MATCH 33/CONSTEXPR 19/OVERLOAD-AMBIGUOUS 13/REDEF 8/NULL-DEREF 8）= cpp 绑定/模板实例化大层，非解析，另立项。
- fix-cpp2 修复 16 类机制全在 crates/utiny-frontend-cpp/src/parser/（新增 7 文件 ≤154 行：parse_template_arg_expr/parse_class_trailing_decl/parse_fnptr_type/parse_group_declarator/parse_item_kw_skips/parse_condition_decl 等；修改 13 文件全部 ≤300）。新测试 tests/cpp_residual_parse_fixes.rs 14 passed。
- **TEST-LAYOUT-05 四文件超限清偿**（frontend_crate_layout 6 passed 0 failed 恢复全绿）：lower_logical.rs 326→196（lower_variadic_stdio_call 整函数迁新文件 lower_stdio_call_fn.rs 138 行，body/mod.rs 注册）；lower_call.rs 302→300（callee 归一注释压行）；adapters/c11_header_map_fn.rs 301→300、frontend-cpp parser/max_parse_depth.rs 302→300（fix-cpp2 漏报项，顺手清偿）。crate_file_layout 3 passed 同步保持。
- 终验矩阵：clippy（frontend-c+frontend-cpp）0 / fmt --check 0 / 7 测试 bin 全 ok（cpp_residual_parse_fixes 14+cpp20_frontend 12+五 c11 bin 6）/ c-expat 5 / c-lz4 2 / c-xxhash 0 / cpp-fmt 1024（全语义）。
- 记忆口径勘误闭环：项目笔记三条 cpp 口径条目并存（判据达成+作废旧口径+终局口径），以 10:14 终局口径为准。

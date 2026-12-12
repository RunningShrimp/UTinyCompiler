# repair-task-list-2026-12-11 终盘点（2026-12-12 03:55）

统一快照：HEAD 39856cc 之后工作树（本会话 G 系列 + FIX-06 主体 + 三子代理 FIX-02/03/04/05/08/09/10 全部落地）。
全仓门禁：`cargo test --locked --workspace --all-targets --no-fail-fast` **SUITE_EXIT=0，159/159 target 通过**（证据 /tmp/utiny-evidence/workspace-fulltest-r7.txt）。
程序运行验收：`verify-second-batch.sh` **7/7 PASS**；`measure-lang-fixtures.sh` 五夹具与 `build-mixed-app.sh` 退出 0。
四工具链对比（本 goal 前置环节）：clang 11/11、go 6/6、cpython 6/6、rustc 4/4 语义等价，证据见 docs/acceptance/evidence/*golden*。

## 逐项状态

| FIX | 判据（文档原文要点） | 实测 | 结论 |
|---|---|---|---|
| 01 stdalign.h | c-xxhash 错误数 = 0 | c-xxhash check **0** | ✅ 达标（本会话 G-A2/G-A3/G-A4 连带闭环） |
| 02 iosfwd | cpp-nlohmann 错误数 = 0 且 clang++ 基准过 | E-PP=0（12 头落地）；manifest 工程口径 1 错；真实目录口径解析残差 64（E-CPP-SYNTAX×544 类，模板高级构造） | ⚠️ 头文件维度达标；解析层残差使判据 0 未达 → 已登记 N-7/N-8 素材 |
| 03 rust crate 名=模块名自环 | E-DEP-CYCLE 消除 | 两夹具 E-DEP-CYCLE=0；rust-anyhow 1 错（判据 1） | ✅ |
| 04 #if u64 | pp_expr_parser 单测绿 + c-expat 错误数=1 | c-expat 3 错（sys/time.h POSIX 头 + ns×2=N-13 静态变量取地址）；N-10 函数 typedef、N-12 单单元 include 已闭 | ⚠️ 单测绿；c-expat 判据 1 未达（差 2，N-13 超出文档范围） |
| 05 cerrno/new | cpp-nlohmann 同 FIX-02 | E-PP=0 | ⚠️ 同 FIX-02 口径 |
| 06 结构体不完整类型 | STRUCT-FIELD/INCOMPLETE 归零 + c-lz4 ≤10 | STRUCT-FIELD/INCOMPLETE **归零** ✓；c-lz4 **2**（N-9a/b/c 局部类型定义三层修复后 14→2；剩 lz4hc.c:66 PP include "lz4.c" 自包含单单元惯用法 + lz4.c:1497 pp 恢复锚定行） | ✅ 达标（2026-12-12 04:10 闭环：局部纯类型声明 + const 括号强转回退 + 局部枚举重名遮蔽；证据 /tmp/lz4-after-n9c.txt） |
| 07 go 导入三分类 | go 两夹具 E-IMPORT-EXTERNAL-UNSUPPORTED 归零、UNSUPPORTED 不变 | go-uuid EXTERNAL **0**（14→STDLIB 新码）+ FEATURE 3 不变 ✓；go-gods EXTERNAL **0**（15→STDLIB）+ FEATURE 1 不变 ✓ | ✅ 达标（2026-12-12 04:05 闭环：is_remote_module_path 首段含点判定远程；新码 E-IMPORT-STDLIB-UNSUPPORTED 注册 explain 规则；v03/v04 测试 5+5 绿；go+driver 定向 37/37） |
| 08 py 相对导入 | E-PY-BIND 归零；IMPORT-NOT-FOUND 纯计算模块补齐；UNSUPPORTED 不减 | py-click E-PY-BIND/CYCLE=0 ✓；总 64（IMPORT-NOT-FOUND×34 + UNSUPPORTED×21 + …） | 🟡 主判据达成（B/C 类清零）；总数未动 |
| 09 rust 语句级 #[cfg] | rust-serde E-RUST-SYNTAX grep 口径下降；单测 | 1024→1014；FIX-09 单测 6+9 绿；rust-anyhow 1 | ✅ |
| 10 py 内置异常/模块 | FIX-10a 异常表；10b 纯计算模块；10c UNSUPPORTED 不放行 | moreitertools 10→**4**；boltons 11→**5**；E-PY-UNSUPPORTED 21 未减 ✓ | ✅ |
| 11 mixed-app 接入 | utiny 构建 mixed-app 与 baseline.json 一致或记录排除项 | manifest v2 落地（project.json 五模块→四模块）；`utiny check` 19 条诊断全为外部依赖/FFI 边界类（**语言层 0 错误**）；五阶段排除项逐条记录 | ✅ 达标（2026-12-12 04:35 判据第二支闭环：docs/acceptance/evidence/fix11-mixed-app-utiny-integration-2026-12-12.md；py3 ABI-BOUND-16 嵌入宿主不可虚拟化已固化） |

## 汇总

- 达标 7：FIX-01/03/06/07/09/10/**11**
- 部分达成 3：FIX-02/05（头维度✅，解析残差未达 0）、FIX-04（单测✅，c-expat 差 2，残差=N-13）、FIX-08（主判据✅，总数未动）

## 登记的新素材（超出文档的发现）

- N-7：cpp20_frontend.rs:94-109 双路径不一致（真实目录 64 错 vs 软链直连 0 错）——R4 等价纪律相悖，修复口径前先统一测量路径
- N-8：rust 宏调用项缺口（compile_error! 顶层 + impl 块内宏调用 ~996 条）——rust-serde 1014 的主体
- go 夹具无 project.json（--root go.mod 口径）；cpp-nlohmann 无 manifest（仅参考工具链脚本）——FIX-02 判据「错误数=0」需先固化 utiny 侧测量工程
- N-9 已知近似：局部枚举常量注册进全局 enum_consts 表，块退出后泄漏（C11 6.8.2 应块作用域；夹具场景无影响，严格化需块级影子层 + 6 查询点改造：parse_const_unary:160、local.rs:214、access.rs:77、lower_call.rs:165、eval_sizeof_expr.rs:15、type_specifier:128）
- c-lz4 剩余 2 错定位：lz4hc.c:66 include "lz4.c"（单单元翻译惯用法，需 PP include 非 .h 放行策略）；lz4.c:1497:39 锚在 #endif 行（pp 恢复锚定行为，非真实发射行——教训：归因前先 sed 原行核实）

## 下一步（优先级序）

1. FIX-04 c-expat 差 2（残差=N-13 文件级 static const 取地址 + sys/time.h POSIX 虚拟头，均超出文档判据范围）
2. FIX-02/05 解析层残差（依赖 N-7 口径统一后定 FIX 提案）
3. N-8 rust 宏调用项（rust-serde 1014 主体）转提案
4. py3 前端 module-compilable（ABI-BOUND-16）提案——FIX-11 排除项回补路径

## 已闭

- FIX-07（04:05 三分类闭环）· FIX-06（04:10 N-9 闭环）· FIX-11（04:35 判据第二支闭环，证据 fix11-mixed-app-utiny-integration-2026-12-12.md）

## 追加记录 2026-12-12 04:42（goal round 13）

- N-10 直函数类型 typedef 闭环（parse_declarator_impl_fn.rs direct-fn 分支 + parse_fn_param_list_fn.rs 抽取），探针绿、tests/c11_fn_type_typedef.rs 绿；连带 N-11 登记（FuncPtr==0 比较 E-TYPE-OPERATOR，ISO C 6.5.9）。
- N-12 单单元 include 闭环（c11_header_map_fn.rs 模块源注入 PP 文本池 + adapters/c11_unit_inlining_fn.rs collect_inlined_units + compile_c_unit 跳过）；c-expat 4→3；新登记 N-13（文件级 static const 聚合取地址 unknown local，emit_unary_arith.rs:98）。
- 五定向 c11 测试全绿（ptr_to_int/offsetof/ternary/sizeof_expr/fn_type_typedef）、crate_file_layout 3 passed、clippy 0、fmt 0。
- 回归三件套全绿：verify-second-batch VS=0（七夹具 PASS）、build-mixed-app BM=0、measure-lang-fixtures ML=0（c-expat 3 / cpp-fmt 658=fix-cpp 头落地后解析层暴露 / go-gods 16 / rust-serde 1014（fix-rust 收益 −10）/ py-click 64）。
- cpp-fmt 错误口径说明：前基线 2 错为 E-PP 短路（解析未运行）；现 658 错为 PP 全通后解析层真实缺口暴露（E-CPP-SYNTAX×544 + E-CPP-BIND×114），非劣化，属 FIX-02 已声明的解析残差素材。
- 证据：/tmp/utiny-evidence/verify-r13.txt；排障教训三连已录 memory_log（E0277 旧二进制误判、.utiny 缓存两处、pp 恢复锚定假锚）。

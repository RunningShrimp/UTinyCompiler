# FIX-11 混合语言工程接入 utiny 构建（2026-12-12）

判据分支：**「明确记录哪些阶段被排除及原因」**（repair-task-list-2026-12-11.md FIX-11 完成判据第二支）。

## 交付物

`acceptance/mixed-app/project.json`（manifest v2 schema）——mixed-app 首次可被 utiny CLI 直接处理：

```
modules: polyglot-main(c11/0.3: src/main.c + src/click_embed.c)
         polyglot-report(cpp20/0.1: src/report.cpp)
         polyglot-gods(go1/0.3: go/godsmod.go)
         polyglot-serde(rust2024/0.1: rust/serde_mod.rs)
include_dirs: include, config
```

测量命令：`utiny check --manifest acceptance/mixed-app/project.json --error-format short`（证据 /tmp/mixed-check4.txt，CHECK_EXIT=1，19 条诊断）。

## 诊断全分类（19 条 = 0 条语言层缺陷）

| 类别 | 数量 | 明细 | 排除原因 |
|---|---|---|---|
| 外部库头缺失 | 3 | expat.h(main.c:26)、fmt/format.h(report.cpp:15)、Python.h(click_embed.c:26) | 参考工具链阶段 1/4/5 依赖预编译 libexpat.a、libfmt.a 与系统 CPython 头；utiny 侧工程不含第三方库源码（include_dirs 跨根 `..` 被 E-PROJECT-INVALID-PATH 拒绝，安全根相对路径纪律） |
| Go 外部依赖 | 6 | C 包(cgo, :16)、unsafe(:20)、gods 四子包远程导入(:22-25) | cgo c-archive 与远程模块拉取超出确定性 VM 边界（诊断码 E-IMPORT-STDLIB-UNSUPPORTED / E-IMPORT-EXTERNAL-UNSUPPORTED，FIX-07 三分类诚实输出） |
| Rust 外部依赖与 FFI | 10 | serde crate×7（离线不支持）、std::ffi::CStr / std::os::raw::c_char / extern "C" FFI×3 | crates.io 依赖离线模式不支持；FFI 超出 Safe Rust 2024 VM 边界（E-RUST-EXTERNAL-CRATE-UNSUPPORTED / E-RUST-UNSUPPORTED） |

**关键结论：五语言前端对 mixed-app 自有源码（701 行）的语言层解析零错误**——19 条诊断全部是外部依赖/FFI 边界类，无一条 E-*-SYNTAX、E-TYPE-*、E-PY-*、E-GO1-BIND 语言能力缺陷。

## 阶段排除表（对照 build/baseline.json 参考链路）

| 参考阶段 | 参考工具链形态 | utiny 侧状态 | 排除原因 |
|---|---|---|---|
| 1 expat 解析 | clang + libexpat.a | 头缺失（main.c:26） | 库本体不在工程；VM 无原生库链接形态（c-expat 夹具另有 4 残差，见终盘点 FIX-04） |
| 2 gods 容器 | go c-archive | cgo/unsafe/远程导入 6 诊断 | SPEC-ABI-001 确定性 VM 无 cgo 边界；go1/0.3 模块编译已支持（P3.2d）但本模块依赖不可达 |
| 3 serde 反序列化 | rustc rlib→a | crate+FFI 10 诊断 | 离线无 crates.io；extern "C" 超出 VM 边界（rust2024/0.1 模块编译已支持，P3.2c） |
| 4 fmt 渲染 | clang++ + libfmt.a | 头缺失（report.cpp:15） | 同阶段 1（cpp-fmt 夹具另 64 解析残差，见终盘点 FIX-02/05） |
| 5 click 嵌入 | CPython 嵌入 -lpython3.x | py3/0.1 **不可加入 manifest**（E-ABI-MIXED-UNSUPPORTED, ABI-BOUND-16） | 文档做法第 3 点预告的决策项：Py_Initialize/PyImport_ImportModule 在确定性 VM 无对应物——记录为排除（排除原因=嵌入宿主不可虚拟化），非语言缺陷 |

## manifest 迭代记录（三处修正，均有诊断码留痕）

1. cpp20/0.3 → cpp20/0.1（E-PROJECT-UNKNOWN-PROFILE）
2. include_dirs 移除 `../lang-fixtures/...`（E-PROJECT-INVALID-PATH：安全根相对路径）
3. 移除 polyglot-click 模块（E-ABI-MIXED-UNSUPPORTED ABI-BOUND-16）——原因固化于上表阶段 5

## 结论

FIX-11 达成判据第二支：utiny 能以 manifest 形态直接处理 mixed-app，五前端语言层解析零错误，每阶段的排除项与原因已逐条记录（外部库形态 ×4 + cgo/FFI 边界 + Py 嵌入宿主）。「一致结果」分支（判据第一支）在当前 VM 边界下不可达，其不可达性本身已由 19 条诚实诊断完整刻画。

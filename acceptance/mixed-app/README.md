# 五语言混编验收工程（mixed-app）

本工程把 `../lang-fixtures/` 里的**五个真实开源项目**编进**同一个原生进程**并跑通，用来证明这五个项目在 clang / clang++ / go / rustc / Python 上可以真实地混合编译与协同执行。

它不是把五个项目各自编译一遍然后拼个报告 —— 五个库的代码在**同一个二进制**里被同一次运行调用，数据在五种语言之间真实传递。

## 一句话结论

```
bash acceptance/scripts/build-mixed-app.sh
```

输出 `MIXED POLYGLOT BASELINE OK`，退出码 `0`。

```
expat items = 3
gods value  = 48
serde value = 45
fmt report  = items=3 go=48 rust=45
click out   = click-ok items=3 go=48 rust=45
MIXED POLYGLOT OK
```

## 五个项目如何进到同一个进程

| 阶段 | 开源项目 | 语言 | 工具链 | 形态 | 真实工作内容 |
|---|---|---|---|---|---|
| 1 | expat R_2_6_4 | C11 | clang | `libexpat.a` | 解析 `config/catalog.xml`，回调累积出 3 条 `(name, weight)` |
| 2 | gods v1.18.1 | Go | go 1.27.3 + cgo | `libgods.a`（c-archive） | 同一批条目进红黑树 / 数组列表 / 哈希表三种容器 |
| 3 | serde v1.0.219 | Rust | rustc 1.99.1 | `libserde.rlib` → `libserdemod.a` | `SeqDeserializer` 读 `Vec<u64>`，`MapDeserializer` 读 `BTreeMap` |
| 4 | fmt 11.1.4 | C++20 | clang++ | `libfmt.a` | `fmt::format` 渲染报告串 |
| 5 | click 8.1.7 | Python | CPython 3.13.12 嵌入 | `-lpython3.13` | `CliRunner.invoke` 在隔离环境里执行一个真实 click 命令 |

数据流是单向的，每一步都消费上一步的产出：

```
catalog.xml ──expat──▶ (name, weight)×3
                          │
                    ┌─────┴─────┐
                    ▼           ▼
              gods 容器      serde 反序列化
              → 48           → 45
                    └─────┬─────┘
                          ▼
                    fmt::format ──▶ "items=3 go=48 rust=45"
                          ▼
                    click CliRunner ──▶ "click-ok items=3 go=48 rust=45"
```

## 各阶段期望值怎么来的

`config/catalog.xml` 有三条：`alpha=3`、`beta=7`、`gamma=11`，权重和 21。

- **gods = 48**：红黑树按名字有序遍历的权重和 `21`，乘 2 得 42，加数组列表长度 3、哈希表规模 3。
- **serde = 45**：`Vec<u64>` 序列和 21，加 `BTreeMap` 值和 21，加序列长度 3。
- **fmt / click**：把上面两个数字渲染成固定文本，逐字节比对。

## 为什么不是空壳

`src/main.c` 为每个阶段定义了独立失败码。实测五个反证，每个都精确落在预期的失败码上：

| 变异 | 实际输出 | 退出码 |
|---|---|---|
| 权重 `11` → `13` | `go stage = 52, expected 48` | `25` FAIL_GO |
| 删掉 `gamma` 一条 | `expected 3 items, parsed 2` | `23` FAIL_XML_COUNT |
| 配置路径不存在 | `cannot read /tmp/nonexistent.xml` | `21` FAIL_XML_OPEN |
| 不给 Python 路径 | `MIXED_PY_DIR / MIXED_CLICK_SRC not set` | `28` FAIL_CLICK |
| XML 标签不匹配 | `expat error at line 1: mismatched tag` | `22` FAIL_XML_PARSE |

符号层面同样确认过，不是"链了个空库"：

```
nm -gU build/mixed-app | grep -cE "T _(XML_ParserCreate|XML_Parse|XML_ParserFree)$"   → 3
nm -gU build/mixed-app | grep -E "T _GoTreeChecksum"                                   → 有
nm -gU build/mixed-app | grep -E "T _rust_serde_fold"                                  → 有
nm    build/mixed-app | grep -c "fmt3v11"                                              → 359
otool -L build/mixed-app | grep python                                                 → @rpath/libpython3.13.dylib
```

## 目录结构

```
mixed-app/
├── include/polyglot_api.h     五语言共享的 C 导出面（extern "C" 包裹）
├── config/
│   ├── catalog.xml            输入数据：3 条 (name, weight)
│   └── expat_config.h         混编专用 expat 构建配置（原因见下）
├── src/
│   ├── main.c                 C 入口：expat 解析 + 驱动五个阶段 + 自校验
│   ├── report.cpp             C++：fmt 渲染
│   └── click_embed.c          C：CPython C API 桥接
├── go/godsmod.go              Go：cgo //export + gods 三种容器
├── rust/serde_mod.rs          Rust：no_mangle extern "C" + serde 两个反序列化器
└── py/polyglot_click.py       Python：click 命令 + CliRunner 执行
```

自产代码 731 行；被链入的五个开源项目 68089 行（见 `../lang-fixtures/README.md`）。

## 关于 config/expat_config.h

混编工程**没有**沿用 `lang-fixtures/c-expat/include/expat_config.h`，因为那个头把 `HAVE_GETRANDOM` 定义成 `0`：

```c
#define HAVE_GETRANDOM 0        /* 夹具里的写法 */
```

而 expat 的判定是 `#if defined(HAVE_GETRANDOM)` —— 定义成 0 仍然为真，于是源码走 `<sys/random.h>` + `getrandom()` 分支。macOS 没有这个符号，语法检查能过（隐式声明只是告警），**链接必然失败**。

混编用的配置头按 macOS/arm64 + Apple clang 21 的真实能力改用 `HAVE_ARC4RANDOM_BUF 1`（BSD / macOS ≥ 10.7 原生提供）。这属于构建期配置，不是对上游源码的修改 —— `lang-fixtures/c-expat/src/` 下的 20 个文件逐字节未动。

## 复现

```bash
bash acceptance/scripts/build-mixed-app.sh
```

脚本做七步：expat 静态库 → fmt 静态库 → gods c-archive → serde rlib + 模块 staticlib → 混编模块目标文件 → 链接 → 运行并写 `build/baseline.json`。

产物与基准：

- `acceptance/mixed-app/build/mixed-app` —— 3.8 MB，五个库全部链入
- `acceptance/mixed-app/build/baseline.json` —— 期望退出码、各阶段值、五个库版本、四种工具链版本

## 与 lang-fixtures 的关系

`lang-fixtures/` 是**语言能力边界夹具**：原样入库、零修改，专门用来看 utiny 前端在真实工业代码上能走多远。

`mixed-app/` 是**参考工具链混编验证**：同样五个项目，在 clang / clang++ / go / rustc / Python 上编进一个进程跑通。

两者共用同一份开源源码，但目的相反 —— 前者测被测编译器，后者证明这五个项目本身健康、可混编、可作为基准。

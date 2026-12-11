/*
 * polyglot_api.h —— 五语言混编验收应用的导出面。
 *
 * 本工程只面向参考工具链（clang / clang++ / go / rustc / python3），用来证明
 * 五个真实开源项目可以在同一个原生进程里混合编译并协同执行：
 *
 *   expat (C)      解析 XML 配置，产出条目表
 *   gods  (Go)     红黑树 / 数组列表 / 哈希表聚合
 *   serde (Rust)   反序列化同一批条目并求和
 *   fmt   (C++)    渲染最终报告字符串
 *   click (Python) 嵌入解释器，经 CliRunner 执行命令并回传输出
 *
 * 所有符号都是显式 C 名字：Go 侧靠 cgo `//export`，Rust 侧靠
 * `#[unsafe(no_mangle)] extern "C"`，C++ 侧靠 `extern "C"` 包装。
 *
 * 64 位宽度统一用 `long long`，与各语言侧的 int64 对齐。
 */

#ifndef UTINY_MIXED_API_H
#define UTINY_MIXED_API_H

#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/* 一条目录条目：名字 + 权重。名字指向调用方持有的、以 NUL 结尾的缓冲。 */
typedef struct {
    const char *name;
    long long weight;
} mixed_item;

/*
 * go1 —— gods 容器聚合。
 *
 * `packed` 是以 '\n' 分隔、以 '\n' 结尾的名字序列，与 `weights[0..n)` 一一对应。
 * 返回值：红黑树按键序遍历的权重和 * 2 + 数组列表长度 + 哈希表大小。
 */
long long GoTreeChecksum(const char *packed, const long long *weights, int n);

/*
 * rust2024 —— serde 反序列化聚合。
 *
 * `packed` 格式同 Go 侧。serde 经 `SeqDeserializer` 把 `weights` 读成
 * `Vec<u64>`，再经 `MapDeserializer` 把 (name, weight) 读成 `BTreeMap`。
 * 返回值：序列和 + 映射值和 + 序列长度。
 */
long long rust_serde_fold(const char *packed, const long long *weights, size_t n);

/*
 * cpp20 —— fmt 渲染。
 *
 * 把三项统计格式化成一行文本写入 `out`，以 NUL 结尾。
 * 返回写入的字节数（不含 NUL）；容量不足返回 -1，格式化异常返回 -2。
 */
int cpp_format_report(char *out, size_t cap, int item_count,
                      long long go_value, long long rust_value);

/*
 * py3 —— 嵌入 CPython，经 click 的 CliRunner 执行一个命令。
 *
 * `report` 是 cpp_format_report 产出的文本；命令输出写回 `out`。
 * 返回 0 表示 click 命令以 0 退出且输出已回传，非 0 为各阶段失败码。
 */
int py_click_report(const char *report, char *out, size_t cap);

/* 验收常量：五个阶段全部自洽时 main() 才返回 0。 */
#define MIXED_EXPECTED_ITEMS 3
#define MIXED_EXPECTED_GO 48
#define MIXED_EXPECTED_RUST 45
#define MIXED_EXPECTED_REPORT "items=3 go=48 rust=45"
#define MIXED_EXPECTED_CLICK "click-ok items=3 go=48 rust=45"

/* 各阶段失败码，main() 用它们定位出错环节。 */
#define FAIL_XML_OPEN 21
#define FAIL_XML_PARSE 22
#define FAIL_XML_COUNT 23
#define FAIL_XML_SHAPE 24
#define FAIL_GO 25
#define FAIL_RUST 26
#define FAIL_FMT 27
#define FAIL_CLICK 28

#ifdef __cplusplus
} /* extern "C" */
#endif

#endif /* UTINY_MIXED_API_H */

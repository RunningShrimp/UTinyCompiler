# 首版语法参考

本页定义 UTiny C0（`c0-safe/0.1`）和 UTiny Go0（`go0/0.1`）的首版语法。名称解析、类型检查、跨文件绑定和运行语义见[语言子集矩阵](./03-language-subsets.md)。示例给出设计预期，供评审批注。

## 类型、声明与控制流速查

| 项目 | C0 | Go0 |
| --- | --- | --- |
| 值类型 | `int`，有符号 32 位。布尔判断使用整数 | `int` 为有符号 32 位，`bool` 为独立类型 |
| 函数结果 | 一个 `int` 或 `void`；`void` 不能声明变量或普通参数 | 无结果，或一个显式的 `int` 或 `bool` 结果 |
| 函数及参数 | `int sum(int a, int b)`；无参写 `(void)`；支持声明原型 | `func sum(a, b int) int`；支持 `(a int, ok bool)`；无参写 `()` |
| 局部声明 | `int x = 1;`；每条只声明一个名字，必须初始化 | `var x int`、`var x int = 1` 或 `x := 1`；省略初值时为 `0` 或 `false` |
| 更新与调用 | `x = x + 1;`、`sum(x, 1);` | `x = x + 1`、`sum(x, 1)` |
| 分支 | `if (x) return 1; else return 0;`；可用块或单条语句 | `if x != 0 { return 1 } else { return 0 }`；分支体用块，支持 `else if` |
| 循环 | `while (x)`、`for (int i = 0; i < 3; i = i + 1)`、`for (;;)` | `for x != 0 {}`、`for i := 0; i < 3; i = i + 1 {}`、`for {}` |
| 循环控制 | 最近一层循环的无标签 `break;` 与 `continue;` | 最近一层循环的无标签 `break` 与 `continue` |
| 返回 | `return x;` 或无结果函数内的 `return;` | `return x` 或无结果函数内的 `return` |
| 可执行入口 | `int main(void)`，自然结束返回 0 | `package main` 中的 `func main()`，无参数、无结果 |

变量赋值要求目标已声明，左侧只允许局部变量或形参的名字。普通表达式不能单独成为语句，直接函数调用可以，返回值可以丢弃。空语句和独立块均可用。三段循环的 `continue` 先执行后置赋值再检查条件。

## 源文件与字面量

- 源文件为无 BOM 的 UTF-8。标识符使用 ASCII 字母、数字和下划线，首字符不能是数字。上游语言的关键字均为保留字，包括首版排除的特性所用的关键字。Go0 另排除单独的 `_`，并保留 `int`、`bool`、`true` 和 `false`。
- 两语言支持 `//` 行注释和不嵌套的 `/* ... */` 块注释。整数只接受十进制 `0` 或非零数字打头的数字串，负号是一元运算符。Go0 另有字面值 `true`、`false`。
- C0 的分号按文法显式书写。Go0 在换行或文件结束时执行 Go 的分号插入规则。标识符、字面量、`break`、`continue`、`fallthrough`、`return`、`++`、`--`、`)`、`]` 和 `}` 为触发项，其中部分构造超出 P0。额外保留的四个预声明名按标识符触发。含换行的块注释等效于一个换行，其他块注释等效于空格。结束 `}` 前的最终语句可省分号。同一行的相邻语句需要分号。
- Go0 的 `else` 要紧接上一分支的 `}`，两者之间不能触发分号插入。函数签名和语句块的 `{` 也不能用会触发插入的换行分隔。多行参数或实参列表中，如果最终项后换行才闭合 `)`，用末尾逗号避免插入分号。

## 简化文法

下列记法中，双引号表示原样 token，`[ ... ]` 表示可选，`{ ... }` 表示零次或多次，`|` 表示选择。`name` 是合法标识符，`expr` 按下文定义。文法列出可写形状，接受判定还需通过类型、作用域和入口等约束。

### C0

```ebnf
file        = function { function } .
function    = result name "(" parameters ")" ( ";" | block ) .
result      = "int" | "void" .
parameters  = "void" | parameter { "," parameter } .
parameter   = "int" name .
block       = "{" { local ";" | statement } "}" .
local       = "int" name "=" expr .
assignment  = name "=" expr .
statement   = block | ";" | assignment ";" | call ";"
            | "if" "(" expr ")" statement [ "else" statement ]
            | "while" "(" expr ")" statement
            | "for" "(" [ local | assignment ] ";" [ expr ] ";"
                        [ assignment ] ")" statement
            | "break" ";" | "continue" ";" | "return" [ expr ] ";" .
```

`else` 绑定最近可匹配的 `if`。声明只能出现在块内或 `for` 初始化位置，单条分支体或循环体若要声明变量，使用块。跨文件调用在调用点之前需要可见且兼容的原型；同一目标内被调用函数必须有唯一定义。

### Go0

```ebnf
file        = "package" name ";" { function ";" } .
function    = "func" name "(" [ parameters ] ")" [ type ] block .
parameters  = parameter { "," parameter } [ "," ] .
parameter   = name { "," name } type .
type        = "int" | "bool" .
block       = "{" { [ statement ] ";" } [ statement ] "}" .
local       = "var" name type [ "=" expr ] .
short_decl  = name ":=" expr .
assignment  = name "=" expr .
if_stmt     = "if" expr block [ "else" ( if_stmt | block ) ] .
for_stmt    = "for" [ expr | for_clause ] block .
for_clause  = [ short_decl | assignment ] ";" [ expr ] ";" [ assignment ] .
statement   = block | local | short_decl | assignment | call
            | if_stmt | for_stmt | "break" | "continue" | "return" [ expr ] .
```

Go0 文法在分号插入之后使用。同一构建目标的文件包名一致；同包函数可跨文件直接调用，无需原型。`:=` 在其作用域中必须引入新名字，参数与函数体最外层共享作用域。三段 `for` 的初始化位置接受单名短声明或赋值。`var` 声明可在循环前或循环体内写。

Go0 有结果时只写裸类型，如 `func count() int`，括号化的单结果 `(int)`、命名结果、空结果列表和多结果列表均超出首版语法。两语言的带结果函数都要求 `return` 带表达式，无结果函数中的显式 `return` 只接受无表达式形式。

## 表达式与运算符

基本表达式为字面量、局部或形参引用、括号表达式和具名直接调用 `f(e1, e2)`。调用目标必须是裸函数名，`(f)(1)` 超出子集。调用可以无实参。Go0 允许参数和实参列表的末尾逗号，C0 不允许。无结果调用只可作语句。

| 优先级从高到低 | C0 | Go0 |
| --- | --- | --- |
| 基本表达式 | 字面量、名字、括号、直接调用 | 同左 |
| 一元 | `+ - !` | `+ - !` |
| 乘除余 | `* / %` | `* / %` |
| 加减 | `+ -` | `+ -` |
| 比较 | `< <= > >=` 高于 `== !=` | `< <= > >= == !=` 同级 |
| 逻辑与 | `&&` | `&&` |
| 逻辑或 | `||` | `||` |

同级二元运算从左结合，一元运算可嵌套。`&&` 和 `||` 短路。C0 的比较及逻辑结果是整数 0 或 1；Go0 的比较及逻辑结果是布尔值。Go0 的算术和顺序比较接收整数，等值比较接收同类整数或布尔值，逻辑运算和条件接收布尔值。无类型常量的物化、溢出及除零规则见[可观察语义](./03-language-subsets.md#可观察语义与虚拟目标)。

## 完整程序示例

C0 的 `main` 返回 6。函数 `sum_to` 在入口后定义，因此入口前写明原型。

```c
int sum_to(int n);

int main(void) {
    return sum_to(3);
}

int sum_to(int n) {
    int total = 0;
    for (int i = 1; i <= n; i = i + 1) {
        total = total + i;
    }
    return total;
}
```

Go0 的入口正常退出。验证计划可单独调用 `sumTo(3)` 并断言结果为类型 `int` 的值 6。

```go
package main

func main() {
    var ok bool = sumTo(3) == 6
    if ok {
        return
    }
}

func sumTo(n int) int {
    total := 0
    for i := 1; i <= n; i = i + 1 {
        total = total + i
    }
    return total
}
```

## 拒绝示例

| 输入片段 | P0 拒绝原因 | 可用写法 |
| --- | --- | --- |
| C0 `int x;`、`void v;` | 局部变量必须初始化，值类型只有 `int` | `int x = 0;` |
| C0 `int f() { return 1; }` | 无参数签名要求 `(void)` | `int f(void) { return 1; }` |
| C0 `if (x) int y = 1;` | 声明不能直接作为语句体 | `if (x) { int y = 1; }` |
| Go0 `if 1 { return }` | 条件要求 `bool` | `if 1 != 0 { return }` |
| Go0 `var x = 1`、`x, y := 1, 2` | `var` 要写类型，短声明只接收一个名字和值 | `var x int = 1` 或分别短声明 |
| Go0 在 `}` 后换行再写 `else` | 分号插入终结了上一条语句 | 将 `}` 和 `else` 写在同一行 |
| Go0 `func pair() (int, bool)` | 多返回值超出首版范围 | 按业务意义拆为两个单结果函数 |
| Go0 `for var i int = 0; i < 3; i = i + 1 {}` | 首部使用短声明或赋值 | `for i := 0; i < 3; i = i + 1 {}` |
| 两语言的 `i++`、`i += 1` | 自增和复合赋值延期 | `i = i + 1`，C0 加分号 |

两语言暂不支持浮点、字符串、数组、聚合类型、指针、类型转换、全局变量、间接调用、`switch`、`goto`、标准库或宿主 I/O。C0 还没有 `#include`、宏和 `do ... while`；Go0 还没有 `import`、`range`、切片、映射、接口、泛型和并发语法。识别得到的特性可通过[能力查询和诊断](./05-agent-facing-compiler.md)定位其支持状态。

上游语法参考：[WG14 N1570](https://www.open-std.org/jtc1/sc22/wg14/www/../n1570.pdf) 的 6.5、6.8、6.9 节及 [Go 语言规范](https://go.dev/ref/spec)。

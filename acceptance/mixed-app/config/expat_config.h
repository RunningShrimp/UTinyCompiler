/* 混编验收应用专用的 expat 构建配置头。
 *
 * 为什么不用 acceptance/lang-fixtures/c-expat/include/expat_config.h：
 * 那个头把 HAVE_GETRANDOM 定义成 0，但 expat 用的是
 * `#if defined(HAVE_GETRANDOM)` —— 定义成 0 仍然为真，于是源码走
 * `<sys/random.h>` + getrandom() 分支，而 macOS 没有这个符号，
 * 语法检查能过（隐式声明只是告警），链接必然失败。
 *
 * 这里按 macOS/arm64 + Apple clang 21 的真实能力配置：熵源走
 * arc4random_buf（BSD / macOS >= 10.7 原生提供），不触碰 getrandom。
 * 这不是对上游源码的修改，只是构建期配置。
 */
#ifndef EXPAT_CONFIG_H
#define EXPAT_CONFIG_H 1

#define BYTEORDER 1234
#define HAVE_STDINT_H 1
#define HAVE_STDLIB_H 1
#define HAVE_STRING_H 1
#define HAVE_MEMMOVE 1

/* 熵源：arc4random_buf，macOS 原生提供，无需额外链接。 */
#define HAVE_ARC4RANDOM_BUF 1

#define XML_CONTEXT_BYTES 1024
#define XML_DTD 1
#define XML_NS 1
#define XML_GE 1

#endif /* EXPAT_CONFIG_H */

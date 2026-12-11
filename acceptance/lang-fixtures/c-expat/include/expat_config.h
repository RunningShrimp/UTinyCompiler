/* 构建配置头（不属于上游源码）。
 * 上游由 CMake `configure_file` 从 expat_config.h.cmake 生成；此处按
 * 「最小确定性配置」固化，值对应 macOS/arm64 + clang 21.0.0 参考工具链。
 * 关闭 getrandom（确定性 VM 不暴露宿主熵源）与 XML_GE 之外的全部可选特性。 */
#ifndef EXPAT_CONFIG_H
#define EXPAT_CONFIG_H 1

#define BYTEORDER 1234
#define HAVE_STDINT_H 1
#define HAVE_STDLIB_H 1
#define HAVE_STRING_H 1
#define HAVE_MEMMOVE 1
#define HAVE_GETRANDOM 0
#define XML_CONTEXT_BYTES 1024
#define XML_DTD 1
#define XML_NS 1
#define XML_GE 1

#endif /* EXPAT_CONFIG_H */

// C++ 模块：{fmt} 11.1.4 的报告渲染（clang++ -std=c++20）。
//
// 只用 fmt 的编译期格式串检查与 std::string 输出，不触碰 iostream，
// 让 C 侧拿到的是一段确定的、以 NUL 结尾的缓冲。

#include "polyglot_api.h"

#include <cstring>
#include <exception>
#include <string>

#include <fmt/format.h>

extern "C" int cpp_format_report(char *out, size_t cap, int item_count,
                                 long long go_value, long long rust_value) {
    if (out == nullptr || cap == 0) {
        return -1;
    }

    try {
        const std::string text =
            fmt::format("items={} go={} rust={}", item_count, go_value, rust_value);
        if (text.size() + 1 > cap) {
            return -1;
        }
        std::memcpy(out, text.c_str(), text.size() + 1);
        return static_cast<int>(text.size());
    } catch (const std::exception &) {
        // fmt 抛 format_error 时不越过 C ABI 边界，转成失败码。
        return -2;
    }
}

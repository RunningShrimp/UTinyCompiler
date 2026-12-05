#pragma once
#include <cstddef>
extern "C" {
    int putchar(int c);
}
namespace std {
    inline int putchar(int c) { return ::putchar(c); }
}

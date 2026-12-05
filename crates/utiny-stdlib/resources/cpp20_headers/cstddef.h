#pragma once
typedef unsigned long size_t;
typedef long ptrdiff_t;
#ifndef NULL
#define NULL nullptr
#endif
namespace std {
    using size_t = unsigned long;
    using ptrdiff_t = long;
    using nullptr_t = decltype(nullptr);
}

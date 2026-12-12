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

// Transitive visibility: libstdc++/libc++ <cstddef> pulls in the C standard
// allocation interface through internal headers; fmt's malloc-allocator branch
// relies on it without including <cstdlib> (N-65).
extern "C" {
void* malloc(size_t size);
void* calloc(size_t count, size_t size);
void* realloc(void* ptr, size_t size);
void free(void* ptr);
}

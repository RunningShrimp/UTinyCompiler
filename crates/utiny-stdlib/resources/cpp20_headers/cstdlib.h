#pragma once
#include <cstddef>
extern "C" {
    void* malloc(size_t size);
    void* calloc(size_t count, size_t size);
    void* realloc(void* ptr, size_t size);
    void free(void* ptr);
    int abs(int x);
    long labs(long x);
}
namespace std {
    inline void* malloc(size_t size) { return ::malloc(size); }
    inline void* calloc(size_t count, size_t size) { return ::calloc(count, size); }
    inline void* realloc(void* ptr, size_t size) { return ::realloc(ptr, size); }
    inline void free(void* ptr) { ::free(ptr); }
    inline int abs(int x) { return x < 0 ? -x : x; }
    inline long abs(long x) { return x < 0 ? -x : x; }
}

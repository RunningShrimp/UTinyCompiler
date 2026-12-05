#pragma once
#include <cstddef>
extern "C" {
    void* memcpy(void* dst, const void* src, size_t n);
    void* memmove(void* dst, const void* src, size_t n);
    void* memset(void* dst, int c, size_t n);
    int memcmp(const void* a, const void* b, size_t n);
    size_t strlen(const char* s);
    int strcmp(const char* a, const char* b);
    int strncmp(const char* a, const char* b, size_t n);
}
namespace std {
    inline void* memcpy(void* dst, const void* src, size_t n) { return ::memcpy(dst, src, n); }
    inline void* memmove(void* dst, const void* src, size_t n) { return ::memmove(dst, src, n); }
    inline void* memset(void* dst, int c, size_t n) { return ::memset(dst, c, n); }
    inline int memcmp(const void* a, const void* b, size_t n) { return ::memcmp(a, b, n); }
    inline size_t strlen(const char* s) { return ::strlen(s); }
    inline int strcmp(const char* a, const char* b) { return ::strcmp(a, b); }
    inline int strncmp(const char* a, const char* b, size_t n) { return ::strncmp(a, b, n); }
}

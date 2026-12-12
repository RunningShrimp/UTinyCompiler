#pragma once
#include <cstddef>
struct _IO_FILE;
typedef struct _IO_FILE FILE;
extern FILE* stderr;
size_t fwrite(const void* ptr, size_t size, size_t count, FILE* stream);
int fprintf(FILE* stream, const char* fmt, ...);
int fputs(const char* s, FILE* stream);
namespace std {
typedef struct _IO_FILE FILE;
extern FILE* stderr;
size_t fwrite(const void* ptr, size_t size, size_t count, FILE* stream);
int fprintf(FILE* stream, const char* fmt, ...);
int fputs(const char* s, FILE* stream);
}

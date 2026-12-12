#pragma once
#include <stddef.h>
int putchar(int c);
int puts(const char *s);
int utiny_print_int(long x);
int utiny_sprintf_0(char *buf, const char *fmt);
int utiny_sprintf_i(char *buf, const char *fmt, long val);
int utiny_sprintf_d(char *buf, const char *fmt, double val);
int utiny_sprintf_iii(char *buf, const char *fmt, long a, long b, long c);
int utiny_sscanf_d(const char *s, const char *fmt, double *out);
int utiny_printf_0(const char *fmt);
int utiny_printf_s(const char *fmt, const char *s);
int utiny_printf_i(const char *fmt, long val);
int printf(const char *fmt, ...);
int sprintf(char *buf, const char *fmt, ...);
int sscanf(const char *s, const char *fmt, ...);
typedef struct FILE FILE;
extern FILE *stderr;
int fprintf(FILE *stream, const char *fmt, ...);

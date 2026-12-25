#pragma once
#include <stddef.h>
#include <stdarg.h>
#include <sys/types.h>
#define EOF (-1)
#ifndef SEEK_SET
#define SEEK_SET 0
#define SEEK_CUR 1
#define SEEK_END 2
#endif
#define BUFSIZ 8192
#define FILENAME_MAX 4096
#define _IOFBF 0
#define _IOLBF 1
#define _IONBF 2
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
int utiny_printf_d(const char *fmt, double val);
int printf(const char *fmt, ...);
int sprintf(char *buf, const char *fmt, ...);
int sscanf(const char *s, const char *fmt, ...);
typedef struct FILE FILE;
extern FILE *stdin;
extern FILE *stdout;
extern FILE *stderr;
int fputc(int c, FILE *stream);
int putc(int c, FILE *stream);
int fgetc(FILE *stream);
int getc(FILE *stream);
int ungetc(int c, FILE *stream);
char *fgets(char *s, int size, FILE *stream);
int fputs(const char *s, FILE *stream);
FILE *fopen(const char *pathname, const char *mode);
FILE *freopen(const char *pathname, const char *mode, FILE *stream);
FILE *fdopen(int fd, const char *mode);
int fclose(FILE *stream);
size_t fread(void *ptr, size_t size, size_t nmemb, FILE *stream);
size_t fwrite(const void *ptr, size_t size, size_t nmemb, FILE *stream);
int fseek(FILE *stream, long offset, int whence);
long ftell(FILE *stream);
void rewind(FILE *stream);
int fflush(FILE *stream);
int feof(FILE *stream);
int ferror(FILE *stream);
void clearerr(FILE *stream);
int fileno(FILE *stream);
int setvbuf(FILE *stream, char *buf, int mode, size_t size);
void setbuf(FILE *stream, char *buf);
void perror(const char *s);
int remove(const char *pathname);
int rename(const char *oldpath, const char *newpath);
ssize_t getline(char **lineptr, size_t *n, FILE *stream);
ssize_t getdelim(char **lineptr, size_t *n, int delim, FILE *stream);
int fprintf(FILE *stream, const char *fmt, ...);

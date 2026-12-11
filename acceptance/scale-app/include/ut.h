/* ut.h - shared definitions for the scale acceptance application.
 *
 * Every module in this project returns an int status code: UT_OK on success,
 * one of the UT_ERR_* values on failure. No module aborts; allocation failure
 * and argument errors propagate to the caller.
 */
#ifndef UT_H
#define UT_H

#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#define UT_OK 0
#define UT_ERR_NULL 1
#define UT_ERR_ARG 2
#define UT_ERR_NOMEM 3
#define UT_ERR_RANGE 4
#define UT_ERR_NOTFOUND 5
#define UT_ERR_DUP 6
#define UT_ERR_STATE 7
#define UT_ERR_OVERFLOW 8
#define UT_ERR_EMPTY 9

/* Portable single-value logging. Under the utiny c11/0.3 frontend printf()
 * accepts at most three variadic arguments, so the single-value form goes
 * through utiny_printf_i; a stock clang reference build uses printf. */
#ifdef UTINY_BUILD
extern int utiny_printf_i(const char *fmt, long val);
#define UT_LOG(fmt, v) utiny_printf_i((fmt), (long)(v))
#else
#include <stdio.h>
#define UT_LOG(fmt, v) printf((fmt), (long)(v))
#endif

#define UT_MIN(a, b) ((a) < (b) ? (a) : (b))
#define UT_MAX(a, b) ((a) > (b) ? (a) : (b))

/* Self-test assertion: returns `code` from the enclosing function on failure. */
#define UT_CHECK(cond, code)                                                   \
    do {                                                                       \
        if (!(cond)) {                                                         \
            return (code);                                                     \
        }                                                                      \
    } while (0)

#endif /* UT_H */

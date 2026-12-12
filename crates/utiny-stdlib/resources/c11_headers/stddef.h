#pragma once
typedef unsigned long size_t;
typedef long ptrdiff_t;
#ifndef NULL
#define NULL ((void *)0)
#endif
#if __STDC_VERSION__ >= 202311L
typedef typeof(nullptr) nullptr_t;
#endif
/* C11 7.19: offsetof expands to the frontend builtin, folded at parse time
 * from the interned IR struct layout (StructFieldDef.byte_offset). */
#define offsetof(t, m) __builtin_offsetof(t, m)

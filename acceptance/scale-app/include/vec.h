/* vec.h - generic dynamically grown array of fixed-size elements. */
#ifndef UT_VEC_H
#define UT_VEC_H

#include "ut.h"

typedef struct ut_vec {
    unsigned char *data;
    size_t elem_size;
    size_t len;
    size_t cap;
} ut_vec;

/* Comparator: negative / zero / positive, like the C standard qsort contract. */
typedef int (*ut_vec_cmp)(const void *lhs, const void *rhs);

int ut_vec_init(ut_vec *v, size_t elem_size);
void ut_vec_free(ut_vec *v);
size_t ut_vec_len(const ut_vec *v);
size_t ut_vec_cap(const ut_vec *v);
int ut_vec_reserve(ut_vec *v, size_t want);
int ut_vec_push(ut_vec *v, const void *elem);
int ut_vec_pop(ut_vec *v, void *out);
void *ut_vec_get(const ut_vec *v, size_t index);
int ut_vec_set(ut_vec *v, size_t index, const void *elem);
int ut_vec_insert(ut_vec *v, size_t index, const void *elem);
int ut_vec_remove(ut_vec *v, size_t index, void *out);
int ut_vec_clear(ut_vec *v);
int ut_vec_find(const ut_vec *v, const void *elem, ut_vec_cmp cmp, size_t *out_index);
int ut_vec_sort(ut_vec *v, ut_vec_cmp cmp);
int ut_vec_shrink(ut_vec *v);
int ut_vec_selftest(void);

#endif /* UT_VEC_H */

/* vec.c - generic dynamically grown array.
 *
 * Elements are stored inline in one contiguous block. Growth doubles the
 * capacity so that N pushes cost O(N) amortised rather than O(N^2).
 */
#include "vec.h"

int ut_vec_init(ut_vec *v, size_t elem_size) {
    if (v == NULL || elem_size == 0) {
        return UT_ERR_ARG;
    }
    v->data = NULL;
    v->elem_size = elem_size;
    v->len = 0;
    v->cap = 0;
    return UT_OK;
}

void ut_vec_free(ut_vec *v) {
    if (v == NULL) {
        return;
    }
    free(v->data);
    v->data = NULL;
    v->len = 0;
    v->cap = 0;
}

size_t ut_vec_len(const ut_vec *v) { return v == NULL ? 0 : v->len; }

size_t ut_vec_cap(const ut_vec *v) { return v == NULL ? 0 : v->cap; }

/* Grows capacity to at least `want`. Rejects sizes whose byte length would
 * overflow size_t, so a hostile element count cannot wrap the allocation. */
int ut_vec_reserve(ut_vec *v, size_t want) {
    if (v == NULL) {
        return UT_ERR_NULL;
    }
    if (want <= v->cap) {
        return UT_OK;
    }
    if (want > ((size_t)-1) / v->elem_size) {
        return UT_ERR_OVERFLOW;
    }
    size_t cap = v->cap == 0 ? 8 : v->cap;
    while (cap < want) {
        if (cap > ((size_t)-1) / 2) {
            return UT_ERR_OVERFLOW;
        }
        cap *= 2;
    }
    if (cap > ((size_t)-1) / v->elem_size) {
        return UT_ERR_OVERFLOW;
    }
    unsigned char *grown = (unsigned char *)realloc(v->data, cap * v->elem_size);
    if (grown == NULL) {
        return UT_ERR_NOMEM;
    }
    v->data = grown;
    v->cap = cap;
    return UT_OK;
}

int ut_vec_push(ut_vec *v, const void *elem) {
    if (v == NULL || elem == NULL) {
        return UT_ERR_NULL;
    }
    if (v->len == ((size_t)-1) / v->elem_size) {
        return UT_ERR_OVERFLOW;
    }
    int rc = ut_vec_reserve(v, v->len + 1);
    if (rc != UT_OK) {
        return rc;
    }
    memcpy(v->data + (v->len * v->elem_size), elem, v->elem_size);
    v->len += 1;
    return UT_OK;
}

int ut_vec_pop(ut_vec *v, void *out) {
    if (v == NULL) {
        return UT_ERR_NULL;
    }
    if (v->len == 0) {
        return UT_ERR_EMPTY;
    }
    v->len -= 1;
    if (out != NULL) {
        memcpy(out, v->data + (v->len * v->elem_size), v->elem_size);
    }
    return UT_OK;
}

void *ut_vec_get(const ut_vec *v, size_t index) {
    if (v == NULL || index >= v->len) {
        return NULL;
    }
    return (void *)(v->data + (index * v->elem_size));
}

int ut_vec_set(ut_vec *v, size_t index, const void *elem) {
    if (v == NULL || elem == NULL) {
        return UT_ERR_NULL;
    }
    if (index >= v->len) {
        return UT_ERR_RANGE;
    }
    memcpy(v->data + (index * v->elem_size), elem, v->elem_size);
    return UT_OK;
}

int ut_vec_insert(ut_vec *v, size_t index, const void *elem) {
    if (v == NULL || elem == NULL) {
        return UT_ERR_NULL;
    }
    if (index > v->len) {
        return UT_ERR_RANGE;
    }
    int rc = ut_vec_reserve(v, v->len + 1);
    if (rc != UT_OK) {
        return rc;
    }
    size_t tail = v->len - index;
    if (tail > 0) {
        memmove(v->data + ((index + 1) * v->elem_size),
                v->data + (index * v->elem_size), tail * v->elem_size);
    }
    memcpy(v->data + (index * v->elem_size), elem, v->elem_size);
    v->len += 1;
    return UT_OK;
}

int ut_vec_remove(ut_vec *v, size_t index, void *out) {
    if (v == NULL) {
        return UT_ERR_NULL;
    }
    if (index >= v->len) {
        return UT_ERR_RANGE;
    }
    if (out != NULL) {
        memcpy(out, v->data + (index * v->elem_size), v->elem_size);
    }
    size_t tail = v->len - index - 1;
    if (tail > 0) {
        memmove(v->data + (index * v->elem_size),
                v->data + ((index + 1) * v->elem_size), tail * v->elem_size);
    }
    v->len -= 1;
    return UT_OK;
}

int ut_vec_clear(ut_vec *v) {
    if (v == NULL) {
        return UT_ERR_NULL;
    }
    v->len = 0;
    return UT_OK;
}

int ut_vec_find(const ut_vec *v, const void *elem, ut_vec_cmp cmp, size_t *out_index) {
    if (v == NULL || elem == NULL || cmp == NULL) {
        return UT_ERR_NULL;
    }
    for (size_t i = 0; i < v->len; i++) {
        const void *slot = (const void *)(v->data + (i * v->elem_size));
        if (cmp(slot, elem) == 0) {
            if (out_index != NULL) {
                *out_index = i;
            }
            return UT_OK;
        }
    }
    return UT_ERR_NOTFOUND;
}

/* Insertion sort: stable, in place, no auxiliary allocation, so it cannot fail
 * midway and leave the array in a half-sorted state. */
int ut_vec_sort(ut_vec *v, ut_vec_cmp cmp) {
    if (v == NULL || cmp == NULL) {
        return UT_ERR_NULL;
    }
    if (v->len < 2) {
        return UT_OK;
    }
    unsigned char tmp[64];
    if (v->elem_size > sizeof(tmp)) {
        return UT_ERR_ARG;
    }
    for (size_t i = 1; i < v->len; i++) {
        memcpy(tmp, v->data + (i * v->elem_size), v->elem_size);
        size_t j = i;
        while (j > 0) {
            const void *prev = (const void *)(v->data + ((j - 1) * v->elem_size));
            if (cmp(prev, (const void *)tmp) <= 0) {
                break;
            }
            memcpy(v->data + (j * v->elem_size), prev, v->elem_size);
            j -= 1;
        }
        memcpy(v->data + (j * v->elem_size), tmp, v->elem_size);
    }
    return UT_OK;
}

/* Releases capacity above the current length, keeping at least `len` slots. */
int ut_vec_shrink(ut_vec *v) {
    if (v == NULL) {
        return UT_ERR_NULL;
    }
    if (v->len == v->cap) {
        return UT_OK;
    }
    if (v->len == 0) {
        free(v->data);
        v->data = NULL;
        v->cap = 0;
        return UT_OK;
    }
    unsigned char *shrunk = (unsigned char *)realloc(v->data, v->len * v->elem_size);
    if (shrunk == NULL) {
        return UT_ERR_NOMEM;
    }
    v->data = shrunk;
    v->cap = v->len;
    return UT_OK;
}

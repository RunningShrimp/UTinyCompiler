/* vec_selftest.c - behavioural checks for the dynamic array.
 *
 * Kept separate from vec.c so that both files stay within the project's
 * 300-line file ratchet. */
#include "vec.h"

static int vec_cmp_int(const void *lhs, const void *rhs) {
    int a = *(const int *)lhs;
    int b = *(const int *)rhs;
    return (a > b) - (a < b);
}

int ut_vec_selftest(void) {
    ut_vec v;
    UT_CHECK(ut_vec_init(&v, sizeof(int)) == UT_OK, 101);
    UT_CHECK(ut_vec_len(&v) == 0, 102);

    /* Growth and element fidelity. */
    long long sum = 0;
    for (int i = 0; i < 1000; i++) {
        UT_CHECK(ut_vec_push(&v, &i) == UT_OK, 103);
    }
    UT_CHECK(ut_vec_len(&v) == 1000, 104);
    for (size_t i = 0; i < 1000; i++) {
        int *slot = (int *)ut_vec_get(&v, i);
        UT_CHECK(slot != NULL, 105);
        sum += *slot;
    }
    UT_CHECK(sum == 499500, 106);

    /* Out-of-range reads must return NULL rather than a wild pointer. */
    UT_CHECK(ut_vec_get(&v, 1000) == NULL, 107);
    UT_CHECK(ut_vec_get(&v, (size_t)-1) == NULL, 108);

    /* Insert at head shifts every element. */
    int head = -7;
    UT_CHECK(ut_vec_insert(&v, 0, &head) == UT_OK, 109);
    UT_CHECK(*(int *)ut_vec_get(&v, 0) == -7, 110);
    UT_CHECK(*(int *)ut_vec_get(&v, 1) == 0, 111);
    UT_CHECK(ut_vec_len(&v) == 1001, 112);

    /* Remove from the middle and from the tail. */
    int taken = 0;
    UT_CHECK(ut_vec_remove(&v, 1, &taken) == UT_OK, 113);
    UT_CHECK(taken == 0, 114);
    UT_CHECK(*(int *)ut_vec_get(&v, 1) == 1, 115);
    UT_CHECK(ut_vec_pop(&v, &taken) == UT_OK, 116);
    UT_CHECK(taken == 999, 117);

    /* Boundary errors. */
    UT_CHECK(ut_vec_insert(&v, v.len + 1, &head) == UT_ERR_RANGE, 118);
    UT_CHECK(ut_vec_remove(&v, v.len, &taken) == UT_ERR_RANGE, 119);
    UT_CHECK(ut_vec_set(&v, v.len, &head) == UT_ERR_RANGE, 120);

    /* Search, both hit and miss. */
    int needle = 500;
    size_t at = 0;
    UT_CHECK(ut_vec_find(&v, &needle, vec_cmp_int, &at) == UT_OK, 121);
    UT_CHECK(*(int *)ut_vec_get(&v, at) == 500, 122);
    int missing = 123456;
    UT_CHECK(ut_vec_find(&v, &missing, vec_cmp_int, &at) == UT_ERR_NOTFOUND, 123);

    /* Sort a deliberately reversed sequence. */
    ut_vec rev;
    UT_CHECK(ut_vec_init(&rev, sizeof(int)) == UT_OK, 124);
    for (int i = 50; i >= 0; i--) {
        UT_CHECK(ut_vec_push(&rev, &i) == UT_OK, 125);
    }
    UT_CHECK(ut_vec_sort(&rev, vec_cmp_int) == UT_OK, 126);
    for (size_t i = 0; i < rev.len; i++) {
        UT_CHECK(*(int *)ut_vec_get(&rev, i) == (int)i, 127);
    }
    ut_vec_free(&rev);

    /* Empty-pop must report emptiness, not corrupt state. */
    ut_vec tiny;
    UT_CHECK(ut_vec_init(&tiny, sizeof(int)) == UT_OK, 128);
    UT_CHECK(ut_vec_pop(&tiny, &taken) == UT_ERR_EMPTY, 129);
    ut_vec_free(&tiny);

    /* Invalid construction: both a null vector and a zero element size are
     * rejected as argument errors. */
    ut_vec bad;
    UT_CHECK(ut_vec_init(&bad, 0) == UT_ERR_ARG, 130);
    UT_CHECK(ut_vec_init(NULL, sizeof(int)) == UT_ERR_ARG, 131);

    UT_CHECK(ut_vec_clear(&v) == UT_OK, 132);
    UT_CHECK(ut_vec_len(&v) == 0, 133);
    UT_CHECK(ut_vec_shrink(&v) == UT_OK, 134);
    UT_CHECK(ut_vec_cap(&v) == 0, 135);
    ut_vec_free(&v);
    return UT_OK;
}

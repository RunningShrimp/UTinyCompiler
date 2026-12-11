/* list_selftest.c - behavioural checks for the doubly linked list. */
#include "list.h"

int ut_list_selftest(void) {
    ut_list l;
    UT_CHECK(ut_list_init(&l, sizeof(int)) == UT_OK, 201);
    UT_CHECK(ut_list_len(&l) == 0, 202);
    UT_CHECK(ut_list_front(&l) == NULL, 203);
    UT_CHECK(ut_list_back(&l) == NULL, 204);

    /* Empty removal must report emptiness. */
    int out = 0;
    UT_CHECK(ut_list_pop_front(&l, &out) == UT_ERR_EMPTY, 205);
    UT_CHECK(ut_list_pop_back(&l, &out) == UT_ERR_EMPTY, 206);

    /* Push back then front, verify ordering. */
    for (int i = 1; i <= 5; i++) {
        UT_CHECK(ut_list_push_back(&l, &i) == UT_OK, 207);
    }
    int head = -1;
    UT_CHECK(ut_list_push_front(&l, &head) == UT_OK, 208);
    UT_CHECK(ut_list_len(&l) == 6, 209);
    UT_CHECK(*(int *)ut_list_front(&l) == -1, 210);
    UT_CHECK(*(int *)ut_list_back(&l) == 5, 211);

    /* Walk forward and backward; both directions must agree. The payload is
     * accumulated with an offset so the sentinel value -1 stays positive. */
    long long fwd = 0;
    long long bwd = 0;
    for (ut_list_node *c = l.head.next; c != &l.head; c = c->next) {
        fwd = fwd * 10 + (*(int *)c->payload + 2);
    }
    for (ut_list_node *c = l.head.prev; c != &l.head; c = c->prev) {
        bwd = bwd * 10 + (*(int *)c->payload + 2);
    }
    UT_CHECK(fwd == 134567, 212);
    UT_CHECK(bwd == 765431, 213);

    /* Positional insert and remove. */
    int mid = 99;
    UT_CHECK(ut_list_insert_at(&l, 3, &mid) == UT_OK, 214);
    UT_CHECK(ut_list_len(&l) == 7, 215);
    UT_CHECK(ut_list_remove_at(&l, 3, &out) == UT_OK, 216);
    UT_CHECK(out == 99, 217);
    UT_CHECK(ut_list_len(&l) == 6, 218);

    /* Range guards. */
    UT_CHECK(ut_list_insert_at(&l, 7, &mid) == UT_ERR_RANGE, 219);
    UT_CHECK(ut_list_remove_at(&l, 6, &out) == UT_ERR_RANGE, 220);

    /* Reverse then confirm the new order. */
    UT_CHECK(ut_list_reverse(&l) == UT_OK, 221);
    UT_CHECK(*(int *)ut_list_front(&l) == 5, 222);
    UT_CHECK(*(int *)ut_list_back(&l) == -1, 223);
    UT_CHECK(ut_list_len(&l) == 6, 224);

    /* Copy into a second list and compare lengths and endpoints. */
    ut_list copy;
    UT_CHECK(ut_list_init(&copy, sizeof(int)) == UT_OK, 225);
    UT_CHECK(ut_list_copy(&copy, &l) == UT_OK, 226);
    UT_CHECK(ut_list_len(&copy) == ut_list_len(&l), 227);
    UT_CHECK(*(int *)ut_list_front(&copy) == 5, 228);
    UT_CHECK(*(int *)ut_list_back(&copy) == -1, 229);

    /* Mismatched element sizes must be refused. */
    ut_list other;
    UT_CHECK(ut_list_init(&other, sizeof(long long)) == UT_OK, 230);
    UT_CHECK(ut_list_copy(&other, &l) == UT_ERR_ARG, 231);
    ut_list_free(&other);
    ut_list_free(&copy);

    /* Pop everything from the front; order must follow the reversed list. */
    int expected[6] = {5, 4, 3, 2, 1, -1};
    for (int i = 0; i < 6; i++) {
        UT_CHECK(ut_list_pop_front(&l, &out) == UT_OK, 232);
        UT_CHECK(out == expected[i], 233);
    }
    UT_CHECK(ut_list_len(&l) == 0, 234);
    UT_CHECK(ut_list_pop_front(&l, &out) == UT_ERR_EMPTY, 235);

    /* Invalid construction. */
    ut_list bad;
    UT_CHECK(ut_list_init(&bad, 0) == UT_ERR_ARG, 236);
    UT_CHECK(ut_list_init(NULL, sizeof(int)) == UT_ERR_ARG, 237);

    UT_CHECK(ut_list_clear(&l) == UT_OK, 238);
    ut_list_free(&l);
    return UT_OK;
}

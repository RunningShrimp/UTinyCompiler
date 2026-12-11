/* list.h - doubly linked list with an intrusive sentinel node.
 *
 * Nodes hold a fixed-size payload copied on insert. Using a sentinel removes
 * every null check from the hot path and makes iteration uniform.
 */
#ifndef UT_LIST_H
#define UT_LIST_H

#include "ut.h"

typedef struct ut_list_node {
    struct ut_list_node *prev;
    struct ut_list_node *next;
    unsigned char payload[1];
} ut_list_node;

typedef struct ut_list {
    ut_list_node head;
    size_t elem_size;
    size_t len;
} ut_list;

int ut_list_init(ut_list *l, size_t elem_size);
void ut_list_free(ut_list *l);
size_t ut_list_len(const ut_list *l);
int ut_list_push_front(ut_list *l, const void *elem);
int ut_list_push_back(ut_list *l, const void *elem);
int ut_list_pop_front(ut_list *l, void *out);
int ut_list_pop_back(ut_list *l, void *out);
void *ut_list_front(const ut_list *l);
void *ut_list_back(const ut_list *l);
int ut_list_insert_at(ut_list *l, size_t index, const void *elem);
int ut_list_remove_at(ut_list *l, size_t index, void *out);
int ut_list_clear(ut_list *l);
int ut_list_reverse(ut_list *l);
int ut_list_copy(ut_list *dst, const ut_list *src);
int ut_list_selftest(void);

#endif /* UT_LIST_H */

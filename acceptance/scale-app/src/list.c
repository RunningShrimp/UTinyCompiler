/* list.c - doubly linked list with an intrusive sentinel. */
#include "list.h"

static void link_between(ut_list_node *n, ut_list_node *prev, ut_list_node *next) {
    n->prev = prev;
    n->next = next;
    prev->next = n;
    next->prev = n;
}

static void unlink_node(ut_list_node *n) {
    n->prev->next = n->next;
    n->next->prev = n->prev;
    n->prev = NULL;
    n->next = NULL;
}

static ut_list_node *node_at(const ut_list *l, size_t index) {
    ut_list_node *cur = l->head.next;
    for (size_t i = 0; i < index; i++) {
        cur = cur->next;
    }
    return cur;
}

static ut_list_node *alloc_node(const ut_list *l, const void *elem) {
    /* One allocation carries both the node header and the payload. */
    ut_list_node *n =
        (ut_list_node *)malloc(sizeof(ut_list_node) + l->elem_size);
    if (n == NULL) {
        return NULL;
    }
    memcpy(n->payload, elem, l->elem_size);
    return n;
}

static void *payload_of(ut_list_node *n) { return (void *)n->payload; }

int ut_list_init(ut_list *l, size_t elem_size) {
    if (l == NULL || elem_size == 0) {
        return UT_ERR_ARG;
    }
    l->head.prev = &l->head;
    l->head.next = &l->head;
    l->elem_size = elem_size;
    l->len = 0;
    return UT_OK;
}

void ut_list_free(ut_list *l) {
    if (l == NULL) {
        return;
    }
    ut_list_node *cur = l->head.next;
    while (cur != &l->head) {
        ut_list_node *nxt = cur->next;
        free(cur);
        cur = nxt;
    }
    l->head.prev = &l->head;
    l->head.next = &l->head;
    l->len = 0;
}

size_t ut_list_len(const ut_list *l) { return l == NULL ? 0 : l->len; }

int ut_list_push_front(ut_list *l, const void *elem) {
    if (l == NULL || elem == NULL) {
        return UT_ERR_NULL;
    }
    ut_list_node *n = alloc_node(l, elem);
    if (n == NULL) {
        return UT_ERR_NOMEM;
    }
    link_between(n, &l->head, l->head.next);
    l->len += 1;
    return UT_OK;
}

int ut_list_push_back(ut_list *l, const void *elem) {
    if (l == NULL || elem == NULL) {
        return UT_ERR_NULL;
    }
    ut_list_node *n = alloc_node(l, elem);
    if (n == NULL) {
        return UT_ERR_NOMEM;
    }
    link_between(n, l->head.prev, &l->head);
    l->len += 1;
    return UT_OK;
}

int ut_list_pop_front(ut_list *l, void *out) {
    if (l == NULL) {
        return UT_ERR_NULL;
    }
    if (l->len == 0) {
        return UT_ERR_EMPTY;
    }
    ut_list_node *n = l->head.next;
    if (out != NULL) {
        memcpy(out, n->payload, l->elem_size);
    }
    unlink_node(n);
    free(n);
    l->len -= 1;
    return UT_OK;
}

int ut_list_pop_back(ut_list *l, void *out) {
    if (l == NULL) {
        return UT_ERR_NULL;
    }
    if (l->len == 0) {
        return UT_ERR_EMPTY;
    }
    ut_list_node *n = l->head.prev;
    if (out != NULL) {
        memcpy(out, n->payload, l->elem_size);
    }
    unlink_node(n);
    free(n);
    l->len -= 1;
    return UT_OK;
}

void *ut_list_front(const ut_list *l) {
    if (l == NULL || l->len == 0) {
        return NULL;
    }
    return payload_of(l->head.next);
}

void *ut_list_back(const ut_list *l) {
    if (l == NULL || l->len == 0) {
        return NULL;
    }
    return payload_of(l->head.prev);
}

int ut_list_insert_at(ut_list *l, size_t index, const void *elem) {
    if (l == NULL || elem == NULL) {
        return UT_ERR_NULL;
    }
    if (index > l->len) {
        return UT_ERR_RANGE;
    }
    ut_list_node *n = alloc_node(l, elem);
    if (n == NULL) {
        return UT_ERR_NOMEM;
    }
    ut_list_node *at = node_at(l, index);
    link_between(n, at->prev, at);
    l->len += 1;
    return UT_OK;
}

int ut_list_remove_at(ut_list *l, size_t index, void *out) {
    if (l == NULL) {
        return UT_ERR_NULL;
    }
    if (index >= l->len) {
        return UT_ERR_RANGE;
    }
    ut_list_node *n = node_at(l, index);
    if (out != NULL) {
        memcpy(out, n->payload, l->elem_size);
    }
    unlink_node(n);
    free(n);
    l->len -= 1;
    return UT_OK;
}

int ut_list_clear(ut_list *l) {
    if (l == NULL) {
        return UT_ERR_NULL;
    }
    ut_list_node *cur = l->head.next;
    while (cur != &l->head) {
        ut_list_node *nxt = cur->next;
        free(cur);
        cur = nxt;
    }
    l->head.prev = &l->head;
    l->head.next = &l->head;
    l->len = 0;
    return UT_OK;
}

/* Reverses in place by swapping each node's links, then re-anchoring the
 * sentinel. O(n) time, O(1) extra space, no allocation. */
int ut_list_reverse(ut_list *l) {
    if (l == NULL) {
        return UT_ERR_NULL;
    }
    ut_list_node *cur = l->head.next;
    while (cur != &l->head) {
        ut_list_node *nxt = cur->next;
        ut_list_node *prv = cur->prev;
        cur->next = prv;
        cur->prev = nxt;
        cur = nxt;
    }
    ut_list_node *old_first = l->head.next;
    l->head.next = l->head.prev;
    l->head.prev = old_first;
    return UT_OK;
}

int ut_list_copy(ut_list *dst, const ut_list *src) {
    if (dst == NULL || src == NULL) {
        return UT_ERR_NULL;
    }
    if (dst->elem_size != src->elem_size) {
        return UT_ERR_ARG;
    }
    int rc = ut_list_clear(dst);
    if (rc != UT_OK) {
        return rc;
    }
    for (ut_list_node *cur = src->head.next; cur != &src->head; cur = cur->next) {
        rc = ut_list_push_back(dst, cur->payload);
        if (rc != UT_OK) {
            return rc;
        }
    }
    return UT_OK;
}

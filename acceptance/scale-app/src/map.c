/* map.c - open-addressing hash map from 64-bit keys to fixed-size values.
 *
 * Linear probing with tombstones. Deletion marks a slot rather than shifting
 * the cluster, which keeps removal O(1) and preserves probe sequences.
 */
#include "hash.h"

#define UT_MAP_EMPTY 0
#define UT_MAP_OCCUPIED 1
#define UT_MAP_TOMBSTONE 2

/* Grows when occupied+tomstone slots exceed three quarters of capacity. */
static int map_needs_grow(const ut_map *m) {
    return m->used * 4 >= m->cap * 3;
}

static size_t map_slot_for(const ut_map *m, uint64_t key, int *found) {
    size_t mask = m->cap - 1;
    size_t i = (size_t)(ut_mix32((uint32_t)(key ^ (key >> 32))) & mask);
    size_t first_tomb = (size_t)-1;
    *found = 0;
    for (size_t probe = 0; probe < m->cap; probe++) {
        ut_map_entry *e = &m->entries[i];
        if (e->state == UT_MAP_EMPTY) {
            return first_tomb != (size_t)-1 ? first_tomb : i;
        }
        if (e->state == UT_MAP_TOMBSTONE) {
            if (first_tomb == (size_t)-1) {
                first_tomb = i;
            }
        } else if (e->key == key) {
            *found = 1;
            return i;
        }
        i = (i + 1) & mask;
    }
    return first_tomb;
}

static void map_free_values(ut_map *m) {
    for (size_t i = 0; i < m->cap; i++) {
        free(m->entries[i].value);
        m->entries[i].value = NULL;
    }
}

int ut_map_init(ut_map *m, size_t elem_size) {
    if (m == NULL || elem_size == 0) {
        return UT_ERR_ARG;
    }
    m->entries = NULL;
    m->elem_size = elem_size;
    m->cap = 0;
    m->len = 0;
    m->used = 0;
    return UT_OK;
}

void ut_map_free(ut_map *m) {
    if (m == NULL) {
        return;
    }
    map_free_values(m);
    free(m->entries);
    m->entries = NULL;
    m->cap = 0;
    m->len = 0;
    m->used = 0;
}

size_t ut_map_len(const ut_map *m) { return m == NULL ? 0 : m->len; }

/* Rebuilds the table at `new_cap`, dropping tombstones. Called on growth and
 * when the table is tombstone-heavy but not actually full. */
int ut_map_rehash(ut_map *m, size_t new_cap) {
    if (m == NULL) {
        return UT_ERR_NULL;
    }
    if (new_cap < 8) {
        new_cap = 8;
    }
    /* Capacity must stay a power of two: the probe step masks with cap-1. */
    size_t cap = 8;
    while (cap < new_cap) {
        if (cap > ((size_t)-1) / 2) {
            return UT_ERR_OVERFLOW;
        }
        cap *= 2;
    }
    ut_map_entry *fresh = (ut_map_entry *)calloc(cap, sizeof(ut_map_entry));
    if (fresh == NULL) {
        return UT_ERR_NOMEM;
    }
    ut_map_entry *old = m->entries;
    size_t old_cap = m->cap;
    m->entries = fresh;
    m->cap = cap;
    m->len = 0;
    m->used = 0;
    for (size_t i = 0; i < old_cap; i++) {
        if (old[i].state != UT_MAP_OCCUPIED) {
            continue;
        }
        int found = 0;
        size_t slot = map_slot_for(m, old[i].key, &found);
        fresh[slot].key = old[i].key;
        fresh[slot].value = old[i].value;
        fresh[slot].state = UT_MAP_OCCUPIED;
        m->len += 1;
        m->used += 1;
    }
    free(old);
    return UT_OK;
}

int ut_map_reserve(ut_map *m, size_t want) {
    if (m == NULL) {
        return UT_ERR_NULL;
    }
    if (want * 4 < m->cap * 3) {
        return UT_OK;
    }
    return ut_map_rehash(m, want * 2);
}

int ut_map_put(ut_map *m, uint64_t key, const void *value) {
    if (m == NULL || value == NULL) {
        return UT_ERR_NULL;
    }
    if (m->cap == 0 || map_needs_grow(m)) {
        int rc = ut_map_rehash(m, m->cap == 0 ? 8 : m->cap * 2);
        if (rc != UT_OK) {
            return rc;
        }
    }
    int found = 0;
    size_t slot = map_slot_for(m, key, &found);
    ut_map_entry *e = &m->entries[slot];
    if (found) {
        memcpy(e->value, value, m->elem_size);
        return UT_OK;
    }
    unsigned char *stored = (unsigned char *)malloc(m->elem_size);
    if (stored == NULL) {
        return UT_ERR_NOMEM;
    }
    memcpy(stored, value, m->elem_size);
    if (e->state == UT_MAP_EMPTY) {
        m->used += 1;
    }
    e->key = key;
    e->value = stored;
    e->state = UT_MAP_OCCUPIED;
    m->len += 1;
    return UT_OK;
}

void *ut_map_get(const ut_map *m, uint64_t key) {
    if (m == NULL || m->cap == 0) {
        return NULL;
    }
    int found = 0;
    size_t slot = map_slot_for(m, key, &found);
    if (!found) {
        return NULL;
    }
    return (void *)m->entries[slot].value;
}

int ut_map_has(const ut_map *m, uint64_t key) {
    return ut_map_get(m, key) != NULL;
}

int ut_map_remove(ut_map *m, uint64_t key) {
    if (m == NULL || m->cap == 0) {
        return UT_ERR_NULL;
    }
    int found = 0;
    size_t slot = map_slot_for(m, key, &found);
    if (!found) {
        return UT_ERR_NOTFOUND;
    }
    free(m->entries[slot].value);
    m->entries[slot].value = NULL;
    m->entries[slot].state = UT_MAP_TOMBSTONE;
    m->len -= 1;
    return UT_OK;
}

int ut_map_clear(ut_map *m) {
    if (m == NULL) {
        return UT_ERR_NULL;
    }
    map_free_values(m);
    for (size_t i = 0; i < m->cap; i++) {
        m->entries[i].state = UT_MAP_EMPTY;
    }
    m->len = 0;
    m->used = 0;
    return UT_OK;
}

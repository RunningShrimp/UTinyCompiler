/* hash.h - non-cryptographic hashes and a open-addressing hash map.
 *
 * The hashes are deterministic and endian-independent by construction, so a
 * digest computed on one platform matches the same input on another.
 */
#ifndef UT_HASH_H
#define UT_HASH_H

#include "ut.h"

/* FNV-1a over a byte range. */
uint32_t ut_fnv1a32(const void *data, size_t len);
uint64_t ut_fnv1a64(const void *data, size_t len);

/* FNV-1a over a NUL-terminated string. */
uint32_t ut_fnv1a32_str(const char *s);
uint64_t ut_fnv1a64_str(const char *s);

/* CRC-32 (IEEE 802.3 polynomial, reflected). */
uint32_t ut_crc32(const void *data, size_t len);
uint32_t ut_crc32_update(uint32_t crc, const void *data, size_t len);

/* Adler-32, as used by zlib. */
uint32_t ut_adler32(const void *data, size_t len);

/* Murmur3-style 32-bit finaliser, useful for integer keys. */
uint32_t ut_mix32(uint32_t x);

/* Hash map from 64-bit keys to fixed-size values, linear probing. */
typedef struct ut_map_entry {
    uint64_t key;
    unsigned char *value;
    unsigned char state; /* 0 empty, 1 occupied, 2 tombstone */
} ut_map_entry;

typedef struct ut_map {
    ut_map_entry *entries;
    size_t elem_size;
    size_t cap;
    size_t len;
    size_t used; /* occupied + tombstones */
} ut_map;

int ut_map_init(ut_map *m, size_t elem_size);
void ut_map_free(ut_map *m);
size_t ut_map_len(const ut_map *m);
int ut_map_put(ut_map *m, uint64_t key, const void *value);
void *ut_map_get(const ut_map *m, uint64_t key);
int ut_map_has(const ut_map *m, uint64_t key);
int ut_map_remove(ut_map *m, uint64_t key);
int ut_map_clear(ut_map *m);
int ut_map_reserve(ut_map *m, size_t want);
int ut_map_rehash(ut_map *m, size_t new_cap);
int ut_hash_selftest(void);

#endif /* UT_HASH_H */

/* hash.c - deterministic non-cryptographic hashes. */
#include "hash.h"

#define UT_FNV32_OFFSET 2166136261u
#define UT_FNV32_PRIME 16777619u
#define UT_FNV64_OFFSET 1469598103934665603ull
#define UT_FNV64_PRIME 1099511628211ull

uint32_t ut_fnv1a32(const void *data, size_t len) {
    const unsigned char *p = (const unsigned char *)data;
    uint32_t h = UT_FNV32_OFFSET;
    for (size_t i = 0; i < len; i++) {
        h ^= (uint32_t)p[i];
        h *= UT_FNV32_PRIME;
    }
    return h;
}

uint64_t ut_fnv1a64(const void *data, size_t len) {
    const unsigned char *p = (const unsigned char *)data;
    uint64_t h = UT_FNV64_OFFSET;
    for (size_t i = 0; i < len; i++) {
        h ^= (uint64_t)p[i];
        h *= UT_FNV64_PRIME;
    }
    return h;
}

uint32_t ut_fnv1a32_str(const char *s) {
    if (s == NULL) {
        return UT_FNV32_OFFSET;
    }
    uint32_t h = UT_FNV32_OFFSET;
    for (const unsigned char *p = (const unsigned char *)s; *p != 0; p++) {
        h ^= (uint32_t)*p;
        h *= UT_FNV32_PRIME;
    }
    return h;
}

uint64_t ut_fnv1a64_str(const char *s) {
    if (s == NULL) {
        return UT_FNV64_OFFSET;
    }
    uint64_t h = UT_FNV64_OFFSET;
    for (const unsigned char *p = (const unsigned char *)s; *p != 0; p++) {
        h ^= (uint64_t)*p;
        h *= UT_FNV64_PRIME;
    }
    return h;
}

uint32_t ut_mix32(uint32_t x) {
    x ^= x >> 16;
    x *= 0x85ebca6bu;
    x ^= x >> 13;
    x *= 0xc2b2ae35u;
    x ^= x >> 16;
    return x;
}

/* CRC-32 uses the bitwise definition rather than a 256-entry lookup table.
 *
 * A file-scope table would normally be filled once and cached, but writes to
 * static-storage objects from a non-main function do not persist on the
 * c11/0.3 VM (see the boundary fixtures), so a cached table reads back as
 * zero and silently yields a wrong digest. Computing each byte's CRC with the
 * reflected polynomial is 8x slower per byte but needs no shared state and is
 * correct on every toolchain. */
static uint32_t crc32_byte(uint32_t c, unsigned char byte) {
    c ^= (uint32_t)byte;
    for (int k = 0; k < 8; k++) {
        c = (c & 1u) ? (0xEDB88320u ^ (c >> 1)) : (c >> 1);
    }
    return c;
}

uint32_t ut_crc32_update(uint32_t crc, const void *data, size_t len) {
    const unsigned char *p = (const unsigned char *)data;
    uint32_t c = crc ^ 0xFFFFFFFFu;
    for (size_t i = 0; i < len; i++) {
        c = crc32_byte(c, p[i]);
    }
    return c ^ 0xFFFFFFFFu;
}

uint32_t ut_crc32(const void *data, size_t len) {
    return ut_crc32_update(0u, data, len);
}

uint32_t ut_adler32(const void *data, size_t len) {
    const unsigned char *p = (const unsigned char *)data;
    uint32_t a = 1;
    uint32_t b = 0;
    /* Process in blocks so the sums cannot overflow 32 bits for any input
     * length: 5552 is the largest block that keeps b below 2^32. */
    while (len > 0) {
        size_t block = len < 5552 ? len : 5552;
        for (size_t i = 0; i < block; i++) {
            a += p[i];
            b += a;
        }
        a %= 65521u;
        b %= 65521u;
        p += block;
        len -= block;
    }
    return (b << 16) | a;
}

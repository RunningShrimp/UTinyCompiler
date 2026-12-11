/* hash_selftest.c - behavioural checks for the hash functions and hash map.
 *
 * The expected digests were produced by an independent clang build of the
 * same algorithms, so a mismatch here means a real divergence rather than a
 * mis-typed constant.
 */
#include "hash.h"

int ut_hash_selftest(void) {
    /* FNV-1a: the empty input must yield the published offset basis. */
    UT_CHECK(ut_fnv1a32("", 0) == 2166136261u, 301);
    UT_CHECK(ut_fnv1a32("a", 1) == 3826002220u, 302);
    UT_CHECK(ut_fnv1a32("hello", 5) == 1335831723u, 303);
    UT_CHECK(ut_fnv1a64("hello", 5) == 25347132070217633ull, 304);

    /* The string form must agree with the explicit-length form. */
    UT_CHECK(ut_fnv1a32_str("hello") == ut_fnv1a32("hello", 5), 305);
    UT_CHECK(ut_fnv1a64_str("hello") == ut_fnv1a64("hello", 5), 306);

    /* A NULL string hashes to the offset basis rather than crashing. */
    UT_CHECK(ut_fnv1a32_str(NULL) == 2166136261u, 307);

    /* CRC-32 of the standard check string. */
    UT_CHECK(ut_crc32("", 0) == 0u, 308);
    UT_CHECK(ut_crc32("123456789", 9) == 3421780262u, 309);

    /* Incremental CRC must match the one-shot result. */
    uint32_t part = ut_crc32_update(0u, "12345", 5);
    UT_CHECK(ut_crc32_update(part, "6789", 4) == 3421780262u, 310);

    /* Adler-32. */
    UT_CHECK(ut_adler32("", 0) == 1u, 311);
    UT_CHECK(ut_adler32("hello", 5) == 103547413u, 312);

    /* An input longer than the 5552-byte Adler block boundary exercises the
     * block-wise modulo path. The length is kept modest because the VM caps
     * execution at 10,000,000 steps and every self-test shares that budget. */
    unsigned char big[6000];
    for (size_t i = 0; i < 6000; i++) {
        big[i] = (unsigned char)(i & 0xFF);
    }
    uint32_t big_adler = ut_adler32(big, 6000);
    UT_CHECK((big_adler >> 16) < 65521u, 313);
    UT_CHECK((big_adler & 0xFFFFu) < 65521u, 314);

    /* The finaliser is a bijection on the values checked here. */
    UT_CHECK(ut_mix32(0u) == 0u, 315);
    UT_CHECK(ut_mix32(1u) == 1364076727u, 316);
    UT_CHECK(ut_mix32(0xdeadbeefu) == 233162409u, 317);

    /* --- hash map --- */
    ut_map m;
    UT_CHECK(ut_map_init(&m, sizeof(int)) == UT_OK, 318);
    UT_CHECK(ut_map_len(&m) == 0, 319);
    UT_CHECK(ut_map_get(&m, 1) == NULL, 320);
    UT_CHECK(ut_map_has(&m, 1) == 0, 321);

    /* Insert enough keys to force several rehashes. */
    for (uint64_t k = 0; k < 300; k++) {
        int v = (int)(k * 3);
        UT_CHECK(ut_map_put(&m, k, &v) == UT_OK, 322);
    }
    UT_CHECK(ut_map_len(&m) == 300, 323);

    /* Every key must read back its own value after the rehashes. */
    for (uint64_t k = 0; k < 300; k++) {
        int *got = (int *)ut_map_get(&m, k);
        UT_CHECK(got != NULL, 324);
        UT_CHECK(*got == (int)(k * 3), 325);
    }

    /* Overwriting must replace the value without growing the table. */
    int replaced = -1;
    UT_CHECK(ut_map_put(&m, 150, &replaced) == UT_OK, 326);
    UT_CHECK(ut_map_len(&m) == 300, 327);
    UT_CHECK(*(int *)ut_map_get(&m, 150) == -1, 328);

    /* Removal must leave neighbours reachable through the tombstone. */
    UT_CHECK(ut_map_remove(&m, 150) == UT_OK, 329);
    UT_CHECK(ut_map_len(&m) == 299, 330);
    UT_CHECK(ut_map_get(&m, 150) == NULL, 331);
    UT_CHECK(*(int *)ut_map_get(&m, 151) == 453, 332);
    UT_CHECK(ut_map_remove(&m, 150) == UT_ERR_NOTFOUND, 333);

    /* A key absent from the table must not be found. */
    UT_CHECK(ut_map_get(&m, 999999) == NULL, 334);

    /* Reinserting a removed key must succeed and restore the count. */
    int again = 7;
    UT_CHECK(ut_map_put(&m, 150, &again) == UT_OK, 335);
    UT_CHECK(ut_map_len(&m) == 300, 336);
    UT_CHECK(*(int *)ut_map_get(&m, 150) == 7, 337);

    /* Clearing empties the table but keeps it usable. */
    UT_CHECK(ut_map_clear(&m) == UT_OK, 338);
    UT_CHECK(ut_map_len(&m) == 0, 339);
    UT_CHECK(ut_map_get(&m, 1) == NULL, 340);
    int fresh = 11;
    UT_CHECK(ut_map_put(&m, 1, &fresh) == UT_OK, 341);
    UT_CHECK(*(int *)ut_map_get(&m, 1) == 11, 342);

    /* Invalid construction. */
    ut_map bad;
    UT_CHECK(ut_map_init(&bad, 0) == UT_ERR_ARG, 343);
    UT_CHECK(ut_map_init(NULL, sizeof(int)) == UT_ERR_ARG, 344);

    ut_map_free(&m);
    return UT_OK;
}

/* main.c - scale acceptance application entry point.
 *
 * Runs every module self-test in a fixed order and reports the first failing
 * module. Exit code 0 means every check passed.
 */
#include "ut.h"
#include "vec.h"
#include "list.h"
#include "hash.h"

typedef struct ut_module {
    const char *name;
    int (*selftest)(void);
} ut_module;

/* The table length is written out explicitly rather than derived with
 * sizeof(modules) / sizeof(modules[0]): the c11/0.3 frontend reports
 * sizeof() of a struct array element as the size of its first member, which
 * silently yields a wrong length. Recorded as a known defect in the boundary
 * fixtures; an explicit constant is correct on every toolchain. */
static const ut_module modules[] = {
    {"vec", ut_vec_selftest},
    {"list", ut_list_selftest},
    {"hash", ut_hash_selftest},
};

#define MODULE_COUNT 3
static const size_t module_count = MODULE_COUNT;

int main(void) {
    for (size_t i = 0; i < module_count; i++) {
        int rc = modules[i].selftest();
        if (rc != UT_OK) {
            UT_LOG("FAIL module_index=%ld\n", (long)i);
            UT_LOG("FAIL code=%ld\n", (long)rc);
            return 1;
        }
    }
    UT_LOG("ALL_PASS modules=%ld\n", (long)module_count);
    return 0;
}

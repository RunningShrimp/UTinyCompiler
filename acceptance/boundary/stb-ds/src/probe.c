/* Boundary probe: instantiate stb_ds so the header is actually exercised.
 * A header-only library compiles to nothing unless its macros are used, so
 * without this the fixture would report a vacuous pass. */
#include "stb_ds.h"
int main(void) {
    int *arr = NULL;
    arrput(arr, 10);
    arrput(arr, 20);
    int n = arrlen(arr);
    arrfree(arr);
    return n == 2 ? 0 : 1;
}

/*
 * c11/0.3 module: the reference computation of the acceptance application.
 *
 * This is the only module compiled by the same frontend as the entry point,
 * so it anchors the value every other language module is measured against.
 */

#include "api.h"

int c_base(int v) {
    return v + 1;
}

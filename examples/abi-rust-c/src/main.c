#include "api.h"

int main(void) {
    if (rust_checksum(20) != 41) {
        return 1;
    }
    return 0;
}

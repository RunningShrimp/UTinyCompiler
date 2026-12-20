#pragma once
#include <stdlib.h>
void *memalign(size_t alignment, size_t size);
void *valloc(size_t size);
int posix_memalign(void **memptr, size_t alignment, size_t size);
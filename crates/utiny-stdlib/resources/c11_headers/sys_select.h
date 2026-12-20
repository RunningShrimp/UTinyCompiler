#pragma once
#include <sys/types.h>
#include <sys/time.h>
#define FD_SETSIZE 1024
typedef struct {
    unsigned long fds_bits[16];
} fd_set;
#define FD_ZERO(set) do { int __utiny_fd_i; for (__utiny_fd_i = 0; __utiny_fd_i < 16; __utiny_fd_i = __utiny_fd_i + 1) (set)->fds_bits[__utiny_fd_i] = 0; } while (0)
#define FD_SET(fd, set) ((set)->fds_bits[(fd) / 64] |= (1UL << ((fd) % 64)))
#define FD_CLR(fd, set) ((set)->fds_bits[(fd) / 64] &= ~(1UL << ((fd) % 64)))
#define FD_ISSET(fd, set) (((set)->fds_bits[(fd) / 64] & (1UL << ((fd) % 64))) != 0)
int select(int nfds, fd_set *readfds, fd_set *writefds, fd_set *exceptfds, struct timeval *timeout);
#pragma once
#include <stddef.h>
#ifndef __utiny_type_ssize_t
#define __utiny_type_ssize_t
typedef long ssize_t;
#endif
#ifndef __utiny_type_posix_ids
#define __utiny_type_posix_ids
typedef int pid_t;
typedef unsigned int uid_t;
typedef unsigned int gid_t;
typedef unsigned int mode_t;
typedef unsigned long ino_t;
typedef unsigned long dev_t;
typedef unsigned long nlink_t;
typedef long off_t;
typedef long blksize_t;
typedef long blkcnt_t;
typedef long time_t;
typedef long clock_t;
typedef int clockid_t;
typedef int id_t;
#endif
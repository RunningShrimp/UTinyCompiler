#pragma once
#include <stdint.h>
#define __LITTLE_ENDIAN_BITFIELD 1
#ifndef __LITTLE_ENDIAN
#define __LITTLE_ENDIAN 1234
#endif
#ifndef __BIG_ENDIAN
#define __BIG_ENDIAN 4321
#endif
#ifndef __BYTE_ORDER
#define __BYTE_ORDER __LITTLE_ENDIAN
#endif
static inline unsigned short __utiny_swab16(unsigned short v)
{
    return (unsigned short)(((v & 0x00ffU) << 8) | ((v & 0xff00U) >> 8));
}
static inline unsigned int __utiny_swab32(unsigned int v)
{
    return ((v & 0x000000ffU) << 24) | ((v & 0x0000ff00U) << 8) |
           ((v & 0x00ff0000U) >> 8) | ((v & 0xff000000U) >> 24);
}
static inline unsigned long long __utiny_swab64(unsigned long long v)
{
    return ((unsigned long long)__utiny_swab32((unsigned int)v) << 32) |
           (unsigned long long)__utiny_swab32((unsigned int)(v >> 32));
}
#define __cpu_to_le16(x) ((unsigned short)(x))
#define __le16_to_cpu(x) ((unsigned short)(x))
#define __cpu_to_le32(x) ((unsigned int)(x))
#define __le32_to_cpu(x) ((unsigned int)(x))
#define __cpu_to_le64(x) ((unsigned long long)(x))
#define __le64_to_cpu(x) ((unsigned long long)(x))
#define __cpu_to_be16(x) __utiny_swab16((unsigned short)(x))
#define __be16_to_cpu(x) __utiny_swab16((unsigned short)(x))
#define __cpu_to_be32(x) __utiny_swab32((unsigned int)(x))
#define __be32_to_cpu(x) __utiny_swab32((unsigned int)(x))
#define __cpu_to_be64(x) __utiny_swab64((unsigned long long)(x))
#define __be64_to_cpu(x) __utiny_swab64((unsigned long long)(x))
#define cpu_to_le16 __cpu_to_le16
#define le16_to_cpu __le16_to_cpu
#define cpu_to_le32 __cpu_to_le32
#define le32_to_cpu __le32_to_cpu
#define cpu_to_le64 __cpu_to_le64
#define le64_to_cpu __le64_to_cpu
#define cpu_to_be16 __cpu_to_be16
#define be16_to_cpu __be16_to_cpu
#define cpu_to_be32 __cpu_to_be32
#define be32_to_cpu __be32_to_cpu
#define cpu_to_be64 __cpu_to_be64
#define be64_to_cpu __be64_to_cpu
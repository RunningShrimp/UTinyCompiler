#pragma once
#include <stddef.h>
#include <stdint.h>
typedef int atomic_int;
typedef unsigned int atomic_uint;
typedef long atomic_long;
typedef unsigned long atomic_ulong;
typedef size_t atomic_size_t;
typedef _Bool atomic_bool;
typedef int memory_order;
#define memory_order_relaxed 0
#define memory_order_consume 1
#define memory_order_acquire 2
#define memory_order_release 3
#define memory_order_acq_rel 4
#define memory_order_seq_cst 5
#ifndef __ATOMIC_RELAXED
#define __ATOMIC_RELAXED 0
#define __ATOMIC_CONSUME 1
#define __ATOMIC_ACQUIRE 2
#define __ATOMIC_RELEASE 3
#define __ATOMIC_ACQ_REL 4
#define __ATOMIC_SEQ_CST 5
#endif
#define atomic_init(obj, val) (*(obj) = (val))
#define atomic_load(obj) (*(obj))
#define atomic_load_explicit(obj, order) (*(obj))
#define atomic_store(obj, val) (*(obj) = (val))
#define atomic_store_explicit(obj, val, order) (*(obj) = (val))
static int __utiny_atomic_fetch_add_int(int *obj, int arg) {
    int old = *obj;
    *obj = old + arg;
    return old;
}
static int __utiny_atomic_fetch_sub_int(int *obj, int arg) {
    int old = *obj;
    *obj = old - arg;
    return old;
}
static int __utiny_atomic_exchange_int(int *obj, int val) {
    int old = *obj;
    *obj = val;
    return old;
}
#define atomic_fetch_add(obj, arg) __utiny_atomic_fetch_add_int((int *)(obj), (int)(arg))
#define atomic_fetch_add_explicit(obj, arg, order) __utiny_atomic_fetch_add_int((int *)(obj), (int)(arg))
#define atomic_fetch_sub(obj, arg) __utiny_atomic_fetch_sub_int((int *)(obj), (int)(arg))
#define atomic_fetch_sub_explicit(obj, arg, order) __utiny_atomic_fetch_sub_int((int *)(obj), (int)(arg))
#define atomic_exchange(obj, val) __utiny_atomic_exchange_int((int *)(obj), (int)(val))
#define atomic_exchange_explicit(obj, val, order) __utiny_atomic_exchange_int((int *)(obj), (int)(val))

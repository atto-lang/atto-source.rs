#include <stdint.h>
/* 0: left intermediate trap; 1: final trap; 2: value. */
int32_t checked_reassoc(int64_t a,int64_t b,int64_t c,int32_t right) {
    int64_t middle, total;
    if (right) {
        if (__builtin_add_overflow(b,c,&middle)) return 0;
        if (__builtin_add_overflow(a,middle,&total)) return 1;
    } else {
        if (__builtin_add_overflow(a,b,&middle)) return 0;
        if (__builtin_add_overflow(middle,c,&total)) return 1;
    }
    return 2;
}
int64_t checked_reassoc_value(int64_t a,int64_t b,int64_t c,int32_t right) {
    int64_t middle, total;
    if (right) {
        if (__builtin_add_overflow(b,c,&middle) || __builtin_add_overflow(a,middle,&total)) return 0;
    } else {
        if (__builtin_add_overflow(a,b,&middle) || __builtin_add_overflow(middle,c,&total)) return 0;
    }
    return total;
}

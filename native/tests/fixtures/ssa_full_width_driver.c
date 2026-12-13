#include <errno.h>
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

extern int64_t scalar_sum(int64_t, int64_t);
extern int64_t scalar_delta(int64_t, int64_t);

static int parse(const char *s, int64_t *out) {
    char *end;
    errno = 0;
    intmax_t v = strtoimax(s, &end, 10);
    if (errno || end == s || *end || v < INT64_MIN || v > INT64_MAX) return 0;
    *out = (int64_t)v;
    return 1;
}

int main(int argc, char **argv) {
    int64_t a, b, result;
    if (argc != 4 || !parse(argv[2], &a) || !parse(argv[3], &b)) return 2;
    if (!strcmp(argv[1], "sum")) result = scalar_sum(a, b);
    else if (!strcmp(argv[1], "delta")) result = scalar_delta(a, b);
    else return 2;
    printf("%" PRId64 "\n", result);
    return 0;
}

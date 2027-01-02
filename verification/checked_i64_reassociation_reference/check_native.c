// Checks reference.c against an independent wide-integer oracle and writes the
// same cases for the Wasm check. Usage: check_native cases.json
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

int32_t checked_reassoc(int64_t a, int64_t b, int64_t c, int32_t right);
int64_t checked_reassoc_value(int64_t a, int64_t b, int64_t c, int32_t right);

static int fits(__int128 v) { return v >= INT64_MIN && v <= INT64_MAX; }

static int oracle(int64_t a, int64_t b, int64_t c, int right, int64_t *value) {
    __int128 middle = right ? (__int128)b + c : (__int128)a + b;
    __int128 total = (__int128)a + b + c;
    *value = 0;
    if (!fits(middle)) return 0;
    if (!fits(total)) return 1;
    *value = (int64_t)total;
    return 2;
}

int main(int argc, char **argv) {
    const int64_t vals[] = {INT64_MIN, INT64_MIN + 1, -2, -1, 0, 1, 2, INT64_MAX - 1, INT64_MAX};
    const int n = sizeof vals / sizeof *vals;
    int orders = 0, asymmetric = 0, count[3] = {0, 0, 0};
    FILE *out = argc == 2 ? fopen(argv[1], "w") : NULL;
    if (!out) { fputs("usage: check_native cases.json\n", stderr); return 2; }
    fputc('[', out);
    for (int i = 0; i < n; i++) for (int j = 0; j < n; j++) for (int k = 0; k < n; k++) {
        int64_t a = vals[i], b = vals[j], c = vals[k], ignored;
        asymmetric += (oracle(a, b, c, 0, &ignored) == 2) != (oracle(a, b, c, 1, &ignored) == 2);
        for (int right = 0; right < 2; right++) {
            int64_t value;
            int status = oracle(a, b, c, right, &value);
            if (checked_reassoc(a, b, c, right) != status || checked_reassoc_value(a, b, c, right) != value) {
                fprintf(stderr, "mismatch: %lld %lld %lld order %d\n", (long long)a, (long long)b, (long long)c, right);
                return 1;
            }
            count[status]++;
            fprintf(out, "%s[\"%lld\",\"%lld\",\"%lld\",%d,%d,\"%lld\"]", orders ? "," : "",
                (long long)a, (long long)b, (long long)c, right, status, (long long)value);
            orders++;
        }
    }
    fputs("]\n", out);
    if (fclose(out)) return 1;
    printf("triples=%d orders=%d native_assertions=%d status_counts=%d,%d,%d asymmetric_triples=%d\n",
        orders / 2, orders, 2 * orders, count[0], count[1], count[2], asymmetric);
    return 0;
}

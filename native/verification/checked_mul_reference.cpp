// Backend-neutral native reference, not execution of an Atto compiler.
#include <cstdint>
#include <cstdlib>
#include <iostream>
#include <limits>
#include <bit>
using I = std::int64_t;
using U = std::uint64_t;
constexpr I low = std::numeric_limits<I>::min();
constexpr I high = std::numeric_limits<I>::max();
// Guard each sign quadrant before evaluating the signed product.
static bool guarded(I a, I b, I& out) {
    if (a > 0) {
        if ((b > 0 && a > high / b) || (b < 0 && b < low / a)) return false;
    } else if (a < 0) {
        if ((b > 0 && a < low / b) || (b < 0 && a < high / b)) return false;
    }
    out = a * b;
    return true;
}
static U next(U& state) {
    state ^= state << 13; state ^= state >> 7; state ^= state << 17;
    return state;
}
int main() {
    unsigned count = 0, accepted = 0, rejected = 0;
    auto check = [&](I a, I b) {
        const __int128_t wide = static_cast<__int128_t>(a) * b;
        const bool fit = wide >= low && wide <= high;
        I output = 42;
        const bool ok = guarded(a, b, output);
        if (ok != fit || (ok && output != wide) || (!ok && output != 42)) std::abort();
        I intrinsic = 0;
        const bool builtin = !__builtin_mul_overflow(a, b, &intrinsic);
        if (builtin != fit || (builtin && intrinsic != wide)) std::abort();
        ++count; if (fit) ++accepted; else ++rejected;
    };
    for (I a = -128; a <= 127; ++a) for (I b = -128; b <= 127; ++b) check(a, b);
    constexpr I values[] = {low, low+1, low/2-1, low/2, low/2+1, -3037000500LL, -3037000499LL, -2, -1, 0, 1, 2, 3037000499LL, 3037000500LL, high/2, high/2+1, high-1, high};
    for (I a : values) for (I b : values) check(a, b);
    U state = 0x123456789abcdef0ULL;
    for (unsigned i = 0; i < 100000; ++i) {
        const I a = std::bit_cast<I>(next(state));
        const I b = std::bit_cast<I>(next(state));
        check(a, b); check(a, static_cast<I>(b % 257));
    }
    std::cout << "CHECKED_MUL_REFERENCE_PASS cases=" << count << " accepted=" << accepted << " rejected=" << rejected << '\n';
}

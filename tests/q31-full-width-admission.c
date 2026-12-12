#include <inttypes.h>
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wreturn-type"
#define main q31_existing_reference_main
#include "q31-chunk-merge-reference.c"
#undef main
#pragma GCC diagnostic pop

/* Uniform bit patterns without implementation-defined unsigned-to-signed casts. */
static int64_t signed_bits(uint64_t u) {
    if (u <= (uint64_t)INT64_MAX) return (int64_t)u;
    return INT64_MIN + (int64_t)(u - (UINT64_C(1) << 63));
}
static struct acc arbitrary(void) {
    const int64_t h=signed_bits(next());
    const int64_t r=signed_bits(next());
    const int64_t n=signed_bits(next());
    return (struct acc){h,r,n};
}
static struct acc boundary(void) {
    int64_t n = (int64_t)(next() % (MAX_COUNT + 1));
    int64_t lo = -(B-1)*n, hi = B*n;
    const int64_t hs[] = {lo-1,lo,lo+1,-1,0,1,hi-1,hi,hi+1,INT64_MIN,INT64_MAX};
    const int64_t rs[] = {-1,0,1,B-1,B,INT64_MIN,INT64_MAX};
    const int64_t ns[] = {-1,n,n,n,MAX_COUNT+1,INT64_MIN,INT64_MAX};
    const size_t hi_idx=next()%11;
    const size_t r_idx=next()%7;
    const size_t n_idx=next()%7;
    return (struct acc){hs[hi_idx],rs[r_idx],ns[n_idx]};
}
static uint64_t admitted, rejected, states, aliases;
static void verify_pair(struct acc a, struct acc b) {
    const struct acc sentinel = {INT64_MIN,INT64_MAX,-1};
    struct acc out = sentinel, aa = a, bb = b;
    const int va=oracle_valid(a), vb=oracle_valid(b);
    require(valid(a)==va && valid(b)==vb);
    states += 2;
    const int ok = va && vb && (__int128)a.n+b.n<=MAX_COUNT;
    require(merge(a,b,&out)==ok);
    if (ok) {
        __int128 x=exact(a)+exact(b);
        require(valid(out) && eq(out,from(x,a.n+b.n)) && finish(out)==reference(x));
        ++admitted;
    } else { require(eq(out,sentinel)); ++rejected; }
    require(merge(aa,b,&aa)==ok && eq(aa,ok?out:a));
    require(merge(a,bb,&bb)==ok && eq(bb,ok?out:b));
    aliases += 2;
}
int main(void) {
    rng=UINT64_C(0xd1b54a32d192ed03);
    for (unsigned i=0;i<50000;++i) {
        struct acc a=arbitrary();
        struct acc b=arbitrary();
        verify_pair(a,b);
        a=boundary(); b=boundary(); verify_pair(a,b);
        int64_t n=(int64_t)(next()%(MAX_COUNT+1));
        int64_t m=(int64_t)(next()%(MAX_COUNT+1-n));
        a=random_acc(n); b=random_acc(m); verify_pair(a,b);
        n=1+(int64_t)(next()%MAX_COUNT);
        m=MAX_COUNT-n+1+(int64_t)(next()%n);
        a=random_acc(n); b=random_acc(m); verify_pair(a,b);
    }
    require(admitted>=50000 && rejected>=100000 && states==400000 && aliases==400000);
    printf("Q31_FULL_WIDTH_PASS states=%" PRIu64 " pairs=%" PRIu64 " admitted=%" PRIu64 " rejected=%" PRIu64 " aliases=%" PRIu64 "\n",states,admitted+rejected,admitted,rejected,aliases);
    return 0;
}

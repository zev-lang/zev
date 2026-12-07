#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

static uint64_t lcg_bench(int64_t iters) {
    uint64_t x = 123456789ULL;
    uint64_t acc = 0ULL;
    for (int64_t i = 0; i < iters; i++) {
        x = x * 6364136223846793005ULL + 1442695040888963407ULL;
        acc += x ^ (x >> 17);
    }
    return acc;
}

static int64_t fib(int64_t n) {
    if (n <= 1) return n;
    return fib(n - 1) + fib(n - 2);
}

static int64_t vec_bench(int64_t n) {
    size_t cap = 8, len = 0;
    int64_t *ptr = (int64_t *)malloc(cap * sizeof(int64_t));
    for (int64_t i = 0; i < n; i++) {
        if (len == cap) {
            cap *= 2;
            ptr = (int64_t *)realloc(ptr, cap * sizeof(int64_t));
        }
        ptr[len++] = i * 3 + 1;
    }
    int64_t sum = 0;
    for (size_t j = 0; j < len; j++) {
        sum += ptr[j];
    }
    free(ptr);
    return sum;
}

int main(void) {
    uint64_t b1 = lcg_bench(200000000);
    int64_t b2 = fib(40);
    int64_t b3 = vec_bench(2000000);
    printf("%llu\n%lld\n%lld\n", (unsigned long long)b1, (long long)b2, (long long)b3);
    return 0;
}

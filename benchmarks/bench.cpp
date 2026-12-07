#include <cstdint>
#include <iostream>
#include <vector>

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
    std::vector<int64_t> v;
    for (int64_t i = 0; i < n; i++) {
        v.push_back(i * 3 + 1);
    }
    int64_t sum = 0;
    for (int64_t val : v) {
        sum += val;
    }
    return sum;
}

int main() {
    uint64_t b1 = lcg_bench(200000000);
    int64_t b2 = fib(40);
    int64_t b3 = vec_bench(2000000);
    std::cout << b1 << "\n" << b2 << "\n" << b3 << "\n";
    return 0;
}

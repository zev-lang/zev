#include <stdint.h>
#include <stdio.h>

int main(void) {
    uint64_t x = 123456789ULL;
    uint64_t acc = 0ULL;
    for (int64_t i = 0; i < 200000000; i++) {
        x = x * 6364136223846793005ULL + 1442695040888963407ULL;
        acc += x ^ (x >> 17);
    }
    printf("%llu\n", (unsigned long long)acc);
    return 0;
}

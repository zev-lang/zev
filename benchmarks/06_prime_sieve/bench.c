#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static size_t sieve(size_t limit) {
    unsigned char *is_prime = (unsigned char *)malloc(limit + 1);
    memset(is_prime, 1, limit + 1);
    is_prime[0] = 0;
    is_prime[1] = 0;
    for (size_t p = 2; p * p <= limit; p++) {
        if (is_prime[p]) {
            for (size_t m = p * p; m <= limit; m += p) {
                is_prime[m] = 0;
            }
        }
    }
    size_t count = 0;
    for (size_t k = 2; k <= limit; k++) {
        if (is_prime[k]) count++;
    }
    free(is_prime);
    return count;
}

int main(void) {
    printf("%zu\n", sieve(10000000));
    return 0;
}

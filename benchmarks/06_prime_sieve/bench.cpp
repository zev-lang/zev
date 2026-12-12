#include <iostream>
#include <vector>

static size_t sieve(size_t limit) {
    std::vector<unsigned char> is_prime(limit + 1, 1);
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
    return count;
}

int main() {
    std::cout << sieve(10000000) << "\n";
    return 0;
}

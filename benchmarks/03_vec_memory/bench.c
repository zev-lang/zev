#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

int main(void) {
    size_t cap = 8, len = 0;
    int64_t *ptr = (int64_t *)malloc(cap * sizeof(int64_t));
    for (int64_t i = 0; i < 5000000; i++) {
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
    printf("%lld\n", (long long)sum);
    return 0;
}

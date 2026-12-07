#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int main(void) {
    size_t cap = 16, len = 0;
    char *buf = (char *)malloc(cap);
    const char *chunk = "zev-lang!";
    const size_t clen = 9;
    for (int i = 0; i < 500000; i++) {
        if (len + clen + 1 > cap) {
            while (len + clen + 1 > cap) cap *= 2;
            buf = (char *)realloc(buf, cap);
        }
        memcpy(buf + len, chunk, clen);
        len += clen;
    }
    buf[len] = '\0';
    uint64_t sum = 0;
    for (size_t j = 0; j < len; j++) {
        sum += (uint8_t)buf[j];
    }
    free(buf);
    printf("%zu\n%llu\n", len, (unsigned long long)sum);
    return 0;
}

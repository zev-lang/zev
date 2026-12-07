#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int main(void) {
    const size_t plen = 32768 * 32;
    char *payload = (char *)malloc(plen + 1);
    const char *chunk = "0123456789abcdef0123456789abcdef";
    for (size_t k = 0; k < 32768; k++) {
        memcpy(payload + k * 32, chunk, 32);
    }
    payload[plen] = '\0';

    const char *path = "/tmp/zev_bench_io_c.txt";
    uint64_t total_bytes = 0;
    for (int r = 0; r < 30; r++) {
        FILE *wf = fopen(path, "wb");
        fwrite(payload, 1, plen, wf);
        fclose(wf);

        FILE *rf = fopen(path, "rb");
        fseek(rf, 0, SEEK_END);
        long sz = ftell(rf);
        fseek(rf, 0, SEEK_SET);
        char *buf = (char *)malloc((size_t)sz + 1);
        size_t rn = fread(buf, 1, (size_t)sz, rf);
        fclose(rf);
        total_bytes += rn;
        free(buf);
    }
    remove(path);
    free(payload);
    printf("%llu\n", (unsigned long long)total_bytes);
    return 0;
}

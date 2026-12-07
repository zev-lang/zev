#include <cstdint>
#include <cstdio>
#include <fstream>
#include <iostream>
#include <sstream>
#include <string>

int main() {
    std::string payload;
    payload.reserve(32768 * 32);
    for (int k = 0; k < 32768; k++) {
        payload.append("0123456789abcdef0123456789abcdef");
    }
    const char *path = "/tmp/zev_bench_io_cpp.txt";
    uint64_t total_bytes = 0;
    for (int r = 0; r < 30; r++) {
        {
            std::ofstream wf(path, std::ios::binary);
            wf.write(payload.data(), payload.size());
        }
        {
            std::ifstream rf(path, std::ios::binary);
            std::ostringstream ss;
            ss << rf.rdbuf();
            total_bytes += ss.str().size();
        }
    }
    std::remove(path);
    std::cout << total_bytes << "\n";
    return 0;
}

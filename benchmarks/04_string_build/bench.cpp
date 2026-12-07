#include <cstdint>
#include <iostream>
#include <string>

int main() {
    std::string s;
    for (int i = 0; i < 500000; i++) {
        s.append("zev-lang!");
    }
    uint64_t sum = 0;
    for (unsigned char b : s) {
        sum += b;
    }
    std::cout << s.size() << "\n" << sum << "\n";
    return 0;
}

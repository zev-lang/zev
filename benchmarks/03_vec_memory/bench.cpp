#include <cstdint>
#include <iostream>
#include <vector>

int main() {
    std::vector<int64_t> v;
    for (int64_t i = 0; i < 5000000; i++) {
        v.push_back(i * 3 + 1);
    }
    int64_t sum = 0;
    for (int64_t val : v) {
        sum += val;
    }
    std::cout << sum << "\n";
    return 0;
}

const std = @import("std");

fn sieve(allocator: std.mem.Allocator, limit: usize) !usize {
    var is_prime = try allocator.alloc(u8, limit + 1);
    defer allocator.free(is_prime);
    @memset(is_prime, 1);
    is_prime[0] = 0;
    is_prime[1] = 0;
    var p: usize = 2;
    while (p * p <= limit) : (p += 1) {
        if (is_prime[p] == 1) {
            var m = p * p;
            while (m <= limit) : (m += p) {
                is_prime[m] = 0;
            }
        }
    }
    var count: usize = 0;
    for (is_prime) |v| {
        if (v == 1) count += 1;
    }
    return count;
}

pub fn main() !void {
    const out = try sieve(std.heap.c_allocator, 10_000_000);
    std.debug.print("{d}\n", .{out});
}

const std = @import("std");

fn lcg_bench(iters: i64) u64 {
    var x: u64 = 123456789;
    var acc: u64 = 0;
    var i: i64 = 0;
    while (i < iters) : (i += 1) {
        x = x *% 6364136223846793005 +% 1442695040888963407;
        acc +%= x ^ (x >> 17);
    }
    return acc;
}

fn fib(n: i64) i64 {
    if (n <= 1) return n;
    return fib(n - 1) + fib(n - 2);
}

fn vec_bench(allocator: std.mem.Allocator, n: i64) !i64 {
    var v = std.ArrayList(i64).empty;
    defer v.deinit(allocator);
    var i: i64 = 0;
    while (i < n) : (i += 1) {
        try v.append(allocator, i * 3 + 1);
    }
    var sum: i64 = 0;
    for (v.items) |val| {
        sum += val;
    }
    return sum;
}

pub fn main() !void {
    const b1 = lcg_bench(200_000_000);
    const b2 = fib(40);
    const b3 = try vec_bench(std.heap.c_allocator, 2_000_000);
    std.debug.print("{d}\n{d}\n{d}\n", .{ b1, b2, b3 });
}

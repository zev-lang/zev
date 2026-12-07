const std = @import("std");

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
    const sum = try vec_bench(std.heap.c_allocator, 5_000_000);
    std.debug.print("{d}\n", .{sum});
}

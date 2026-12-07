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

pub fn main() void {
    std.debug.print("{d}\n", .{lcg_bench(200_000_000)});
}

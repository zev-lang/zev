const std = @import("std");

pub fn main() !void {
    const alloc = std.heap.c_allocator;
    var s = std.ArrayList(u8).empty;
    defer s.deinit(alloc);
    var i: usize = 0;
    while (i < 500_000) : (i += 1) {
        try s.appendSlice(alloc, "zev-lang!");
    }
    var sum: u64 = 0;
    for (s.items) |b| {
        sum += b;
    }
    std.debug.print("{d}\n{d}\n", .{ s.items.len, sum });
}

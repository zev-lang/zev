const std = @import("std");

fn printI64(v: i64) void {
    var buf: [64]u8 = undefined;
    const s = std.fmt.bufPrint(&buf, "{d}\n", .{v}) catch return;
    _ = std.os.linux.write(1, s.ptr, s.len);
}

fn makeTree(alloc: std.mem.Allocator, depth: i64, lefts: *std.ArrayList(i64), rights: *std.ArrayList(i64)) !i64 {
    if (depth <= 0) return -1;
    const l = try makeTree(alloc, depth - 1, lefts, rights);
    const r = try makeTree(alloc, depth - 1, lefts, rights);
    const id: i64 = @intCast(lefts.items.len);
    try lefts.append(alloc, l);
    try rights.append(alloc, r);
    return id;
}

fn checkTree(id: i64, lefts: []const i64, rights: []const i64) i64 {
    if (id < 0) return 1;
    const u: usize = @intCast(id);
    return 1 + checkTree(lefts[u], lefts, rights) + checkTree(rights[u], lefts, rights);
}

pub fn main() !void {
    const page = std.heap.page_allocator;
    const least: i64 = 4;
    const most: i64 = 18;
    var total: i64 = 0;

    {
        var arena = std.heap.ArenaAllocator.init(page);
        defer arena.deinit();
        const a = arena.allocator();
        var tl = try std.ArrayList(i64).initCapacity(a, 524288);
        var tr = try std.ArrayList(i64).initCapacity(a, 524288);
        const top = try makeTree(a, most + 1, &tl, &tr);
        total += checkTree(top, tl.items, tr.items);
    }

    {
        var kept_arena = std.heap.ArenaAllocator.init(page);
        defer kept_arena.deinit();
        const ka = kept_arena.allocator();
        var kl = try std.ArrayList(i64).initCapacity(ka, 262144);
        var kr = try std.ArrayList(i64).initCapacity(ka, 262144);
        const kept = try makeTree(ka, most, &kl, &kr);

        var work_arena = std.heap.ArenaAllocator.init(page);
        defer work_arena.deinit();

        var depth = least;
        while (depth <= most) : (depth += 2) {
            const rounds = @as(i64, 1) << @intCast(most - depth + least);
            const cap: usize = @as(usize, 1) << @intCast(depth);
            var r: i64 = 0;
            while (r < rounds) : (r += 1) {
                const wa = work_arena.allocator();
                var nl = try std.ArrayList(i64).initCapacity(wa, cap);
                var nr = try std.ArrayList(i64).initCapacity(wa, cap);
                const node = try makeTree(wa, depth, &nl, &nr);
                total += checkTree(node, nl.items, nr.items);
                _ = work_arena.reset(.retain_capacity);
            }
        }

        total += checkTree(kept, kl.items, kr.items);
    }

    printI64(total);
}

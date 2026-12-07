const std = @import("std");
const c = std.c;

extern "c" fn fseek(stream: *c.FILE, offset: c_long, whence: c_int) c_int;
extern "c" fn ftell(stream: *c.FILE) c_long;
extern "c" fn remove(path: [*:0]const u8) c_int;

pub fn main() !void {
    const alloc = std.heap.c_allocator;
    var payload = std.ArrayList(u8).empty;
    defer payload.deinit(alloc);
    var k: usize = 0;
    while (k < 32768) : (k += 1) {
        try payload.appendSlice(alloc, "0123456789abcdef0123456789abcdef");
    }
    try payload.append(alloc, 0);
    const plen = payload.items.len - 1;
    const path = "/tmp/zev_bench_io_zig.txt";

    var total_bytes: u64 = 0;
    var round: usize = 0;
    while (round < 30) : (round += 1) {
        const wf = c.fopen(path, "wb") orelse return error.OpenFailed;
        _ = c.fwrite(payload.items.ptr, 1, plen, wf);
        _ = c.fclose(wf);

        const rf = c.fopen(path, "rb") orelse return error.OpenFailed;
        _ = fseek(rf, 0, c.SEEK.END);
        const sz: usize = @intCast(ftell(rf));
        _ = fseek(rf, 0, c.SEEK.SET);
        const buf = try alloc.alloc(u8, sz);
        const rn = c.fread(buf.ptr, 1, sz, rf);
        _ = c.fclose(rf);
        total_bytes += rn;
        alloc.free(buf);
    }
    _ = remove(path);
    std.debug.print("{d}\n", .{total_bytes});
}

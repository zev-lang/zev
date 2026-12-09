# `std` (v0.0.0)

The Zev Standard Library package (`module std`, `version: "0.0.0"`).

## Modules

| Module | Purpose |
| --- | --- |
| `std.algo` | Slice search, min/max, and sorting helpers |
| `std.bytes` | Byte buffer utilities and `ByteSlice` |
| `std.cli` | Command-line flag and argument parsing |
| `std.cmp` | `Ordering`, `Eq`, and `Ord` comparison traits |
| `std.console` | Console stdout/stderr, status helpers (`info`, `success`, `warn`, `error`), and `read_line` |
| `std.env` | Process environment variable access |
| `std.ffi` | C ABI type aliases (`c_int`, `c_str`, etc.), null-pointer checks, and allocator helpers |
| `std.fs` | File & directory operations (`mkdir_all`, `is_dir`, `read_to_string`, `copy_file`, etc.) |
| `std.hash` | `Hash` trait and implementations for primitives, `str`, and `String` |
| `std.json` | Lightweight JSON inspection helpers |
| `std.hashmap` | Generic `HashMap<K, V>` |
| `std.hashset` | Generic `HashSet<T>` |
| `std.math` | Math functions and numeric helpers |
| `std.mem` | Region/arena memory helpers |
| `std.net` | TCP and HTTP request/response helpers |
| `std.option` | `Option<T>` enum and combinators |
| `std.os` | OS & process environment (`pid`, `cwd`, `set_cwd`, `home_dir`, `temp_dir`, `exit_process`) |
| `std.path` | Path manipulation (`join`, `filename`, `parent`, `extension`, `stem`, `is_abs`) |
| `std.pkg` | Compile-time `pkg.*` metadata and runtime `ModFile` (`zev.mod`) parser |
| `std.process` | Subprocess execution (`run`, `output`) |
| `std.rand` | Pseudo-random number generation |
| `std.str` | C-string helpers, `StrView`, `String`, and shared string buffer utilities |
| `std.time` | Clocks, timestamps, and sleep helpers |
| `std.vec` | Growable `Vec<T>` container with `Drop` |

## Testing

```bash
zev test std
```

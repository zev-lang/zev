# `std` (v0.0.0)

The Zev Standard Library package (`module std`, `version: "0.0.0"`).

## Modules

| Module | Purpose |
| --- | --- |
| `std.algo` | Slice search, min/max, and sorting helpers |
| `std.bytes` | Byte buffer utilities and `ByteSlice` |
| `std.cli` | Command-line flag and argument parsing |
| `std.env` | Process environment variable access |
| `std.fs` | File existence, reading, and writing |
| `std.json` | Lightweight JSON inspection helpers |
| `std.map` | Hash/string map utilities |
| `std.math` | Math functions and numeric helpers |
| `std.mem` | Region/arena memory helpers |
| `std.net` | TCP and HTTP request/response helpers |
| `std.option` | `Option<T>` enum and combinators |
| `std.pkg` | Compile-time `pkg.*` metadata and runtime `ModFile` (`zev.mod`) parser |
| `std.rand` | Pseudo-random number generation |
| `std.str` | C-string helpers, `StrView`, and `OwnedString` |
| `std.time` | Clocks, timestamps, and sleep helpers |
| `std.vec` | Growable `Vec<T>` container with `Drop` |

## Testing

```bash
zev test std
```

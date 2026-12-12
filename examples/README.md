# Zev Examples

A curated set of runnable examples and `@test` suites for Zev `v0.1.0`.

## Core Language & Memory Safety

| Example | Highlights |
|---|---|
| [`hello_errors`](./hello_errors/) | Multi-file modules (`use errors`), `T ! E`, `?`, `From<E>` auto-conversion, `Display`, `defer`, `@test` |
| [`region_arena`](./region_arena/) | Multi-file (`use arena_ops`), scoped `region r = Arena.new(4096)?`, zero-initialized `r.alloc<T>` |
| [`iterators`](./iterators/) | Custom `Fibonacci` iterator, `for..in`, `Vec<i64>.from([...])`, `VecDeque`, `HashMap`, `HashSet` |
| [`zev_showcase`](./zev_showcase/) | `Drop`, `requires`/`ensures` contracts, `Vec.from`, `Option`, `@gpu` fallback, `task.scope` |

## Systems, Concurrency & Performance

| Example | Highlights |
|---|---|
| [`simd_vector_math`](./simd_vector_math/) | `Simd<4, i32>` vectorized arithmetic and reductions |
| [`concurrent_workers`](./concurrent_workers/) | Structured concurrency with `task.scope` and `Channel<T>` |
| [`fs_file_manager`](./fs_file_manager/) | File I/O (`std.fs`), error handling, and roundtrip tests |
| [`process_runner`](./process_runner/) | Running external processes (`std.process`) and checking exit status |

## Real-World Applications

| Example | Highlights |
|---|---|
| [`cli_tool`](./cli_tool/) | CLI argument parsing (`std.os`), structured logging (`std.log`), formatted output |
| [`json_config`](./json_config/) | JSON parsing and typed config extraction (`std.json`) |
| [`http_request_parser`](./http_request_parser/) | Parsing raw HTTP requests and status codes (`std.net`) |
| [`http_json_server`](./http_json_server/) | Multi-route HTTP + JSON server (`std.net`, `std.json`, `std.pkg`) |

## Running Any Example

```bash
cd zev/examples/<example>
zev run
zev test
```

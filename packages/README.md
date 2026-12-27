# Zev First-Party Packages (`packages/`)

Heavy protocol & driver packages kept separate from the built-in SDK (`std/`). Everyday utilities live in **`std/`** (`base64`, `crypto`, `http`, `json`, `toml`, `uuid`, etc.) so apps don't need to install tons of small packages.

All packages stay at **`v0.1.0`** until the API stabilizes.

Bare imports resolve automatically in order:
1. Local project (`./<name>.zev`)
2. Built-in SDK (`std/<name>.zev`)
3. First-party packages (`packages/<name>/src/main.zev`)

| Package | Version | Status | Description |
|---|---|---|---|
| [`tls`](./tls) | `0.1.0` | `pre-alpha` | Pure-Zev TLS 1.3 (RFC 8446) record framing & protocol constants (*unaudited — not for production*) |
| [`kv`](./kv) | `0.1.0` | `alpha` | Embedded arena-backed key-value store (O(1) bulk free, zero GC) |
| [`ws`](./ws) | `0.1.0` | `alpha` | WebSocket (RFC 6455) frame header encode/decode & mask XOR |
| [`redis`](./redis) | `0.1.0` | `alpha` | Redis RESP2/RESP3 command encoder & response parser |

## Planned First-Party Protocol Packages
- `sql` / `sqlite` — typed SQL query builder & SQLite binding
- `pg` — PostgreSQL v3 wire-protocol client
- `otel` — OTLP HTTP/JSON tracing & metrics exporter

## Running Tests
```bash
zev test packages/tls/src/main.zev
zev test packages/kv/src/main.zev
zev test packages/ws/src/main.zev
zev test packages/redis/src/main.zev
```

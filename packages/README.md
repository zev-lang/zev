# Zev First-Party Packages (`packages/`)

Protocol, crypto, archive, and driver packages kept separate from the built-in SDK (`std/`). Everyday core utilities stay in **`std/`** (`algo`, `base64`, `bits`, `char`, `cli`, `env`, `fs`, `hash`, `io`, `json`, `map`, `math`, `net`, `path`, `process`, `set`, `sort`, `str`, `time`, `toml`, `url`, `uuid`).

All packages stay at **`v0.1.0`** until the API stabilizes.

Bare imports resolve automatically in order:
1. Local project (`./<name>.zev`)
2. Built-in SDK (`std/<name>.zev`)
3. First-party packages (`packages/<name>/src/main.zev`)

| Package | Version | Status | Description |
|---|---|---|---|
| [`http`](./http) | `0.1.0` | `alpha` | HTTP/1.1 parser, response builder, headers, query & router |
| [`crypto`](./crypto) | `0.1.0` | `alpha` | SHA-256, HMAC, HKDF, ChaCha20-Poly1305 AEAD |
| [`regex`](./regex) | `0.1.0` | `alpha` | Lightweight regular expression matcher |
| [`csv`](./csv) | `0.1.0` | `alpha` | CSV reader/writer |
| [`tls`](./tls) | `0.1.0` | `pre-alpha` | Pure-Zev TLS 1.3 (RFC 8446) record framing & protocol constants (*unaudited — not for production*) |
| [`kv`](./kv) | `0.1.0` | `alpha` | Embedded arena-backed key-value store (O(1) bulk free, zero GC) |
| [`ws`](./ws) | `0.1.0` | `alpha` | WebSocket (RFC 6455) frame header encode/decode & mask XOR |
| [`redis`](./redis) | `0.1.0` | `alpha` | Redis RESP2/RESP3 command encoder & response parser |
| [`gzip`](./gzip) | `0.1.0` | `planned` | Gzip/deflate (RFC 1951 / RFC 1952) compression *(scaffold)* |
| [`tar`](./tar) | `0.1.0` | `planned` | POSIX ustar tar reader/writer with path-traversal guards *(scaffold)* |
| [`sqlite`](./sqlite) | `0.1.0` | `planned` | Typed SQLite binding & query builder *(scaffold)* |

## Running Tests
```bash
zev test std
zev test packages/http/src/main.zev
zev test packages/crypto/src/main.zev
zev test packages/regex/src/main.zev
zev test packages/csv/src/main.zev
zev test packages/tls/src/main.zev
zev test packages/kv/src/main.zev
zev test packages/ws/src/main.zev
zev test packages/redis/src/main.zev
```

# Zev First-Party Packages (`packages/`)

Modular, zero-dependency, pure-Zev first-party packages inspired by modern native language ecosystems. Kept separate from the compiler core so binaries only pay for what they import.

| Package | Status | Description |
|---|---|---|
| [`crypto`](./crypto) | `alpha` | Pure-Zev SHA-256 (FIPS 180-4) and HMAC-SHA256 (RFC 2104) verified against official test vectors |
| [`tls`](./tls) | `pre-alpha` | Pure-Zev TLS 1.3 record framing, constants, and handshake scaffolding (*unaudited — not for production*) |
| [`http`](./http) | `alpha` | HTTP/1.1 request-line parsing, status codes, and `Content-Length` JSON response builders |
| [`base64`](./base64) | `alpha` | Pure-Zev RFC 4648 Base64 encoding & decoding |
| [`toml`](./toml) | `alpha` | Pure-Zev TOML section/string/bool reader for `zev.toml` & `kax.toml` |
| [`uuid`](./uuid) | `alpha` | Pure-Zev RFC 9562 UUIDv7 canonical formatter |

## Planned Roadmap
- `kv` — embedded append-only key-value store backed by `region` arenas
- `regex` — zero-backtracking NFA regex engine
- `sql` / `sqlite` — typed SQL query builder & SQLite binding

## Running Package Tests
```bash
zev test packages/crypto/src/main.zev
zev test packages/tls/src/main.zev
zev test packages/http/src/main.zev
zev test packages/base64/src/main.zev
zev test packages/toml/src/main.zev
zev test packages/uuid/src/main.zev
```

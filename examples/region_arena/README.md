# Region Arena

Demonstrates Zev's scoped region arenas (`region r = Arena.new(4096)?`), zero-initialized `r.alloc<T>`, multi-file module imports (`use arena_ops`), and implicit `ok(())` fallthrough in `! AllocError` functions.

## Run

```bash
zev run
zev test
```

## Expected Output

```text
region_arena: count=4, total=100
```

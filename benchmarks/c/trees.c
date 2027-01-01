#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

typedef struct {
    int64_t *data;
    int64_t len;
    int64_t cap;
} I64Vec;

static I64Vec vec_with_cap(int64_t cap) {
    I64Vec v;
    v.data = (int64_t *)malloc((size_t)cap * sizeof(int64_t));
    v.len = 0;
    v.cap = cap;
    return v;
}

static void vec_free(I64Vec *v) {
    free(v->data);
    v->data = NULL;
    v->len = 0;
    v->cap = 0;
}

static void vec_push(I64Vec *v, int64_t val) {
    if (v->len == v->cap) {
        int64_t new_cap = v->cap * 2;
        v->data = (int64_t *)realloc(v->data, (size_t)new_cap * sizeof(int64_t));
        v->cap = new_cap;
    }
    v->data[v->len++] = val;
}

static int64_t make_tree(int64_t depth, I64Vec *lefts, I64Vec *rights) {
    if (depth <= 0) return -1;
    int64_t l = make_tree(depth - 1, lefts, rights);
    int64_t r = make_tree(depth - 1, lefts, rights);
    int64_t id = lefts->len;
    vec_push(lefts, l);
    vec_push(rights, r);
    return id;
}

static int64_t check_tree(int64_t id, const I64Vec *lefts, const I64Vec *rights) {
    if (id < 0) return 1;
    int64_t l = lefts->data[id];
    int64_t r = rights->data[id];
    return 1 + check_tree(l, lefts, rights) + check_tree(r, lefts, rights);
}

int main(void) {
    const int64_t least = 4;
    const int64_t most = 18;
    int64_t total = 0;

    {
        I64Vec tl = vec_with_cap(524288);
        I64Vec tr = vec_with_cap(524288);
        int64_t top = make_tree(most + 1, &tl, &tr);
        total += check_tree(top, &tl, &tr);
        vec_free(&tl);
        vec_free(&tr);
    }

    {
        I64Vec kl = vec_with_cap(262144);
        I64Vec kr = vec_with_cap(262144);
        int64_t kept = make_tree(most, &kl, &kr);

        for (int64_t depth = least; depth <= most; depth += 2) {
            int64_t rounds = 1LL << (most - depth + least);
            int64_t cap = 1LL << depth;
            for (int64_t r = 0; r < rounds; r++) {
                I64Vec nl = vec_with_cap(cap);
                I64Vec nr = vec_with_cap(cap);
                int64_t node = make_tree(depth, &nl, &nr);
                total += check_tree(node, &nl, &nr);
                vec_free(&nl);
                vec_free(&nr);
            }
        }

        total += check_tree(kept, &kl, &kr);
        vec_free(&kl);
        vec_free(&kr);
    }

    printf("%lld\n", (long long)total);
    return 0;
}

fn lcg_bench(iters: i64) -> u64 {
    let mut x: u64 = 123456789;
    let mut acc: u64 = 0;
    let mut i: i64 = 0;
    while i < iters {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        acc = acc.wrapping_add(x ^ (x >> 17));
        i += 1;
    }
    acc
}

fn fib(n: i64) -> i64 {
    if n <= 1 {
        return n;
    }
    fib(n - 1) + fib(n - 2)
}

fn vec_bench(n: i64) -> i64 {
    let mut v: Vec<i64> = Vec::new();
    let mut i: i64 = 0;
    while i < n {
        v.push(i * 3 + 1);
        i += 1;
    }
    let mut sum: i64 = 0;
    for &val in &v {
        sum += val;
    }
    sum
}

fn main() {
    let b1 = lcg_bench(200_000_000);
    let b2 = fib(40);
    let b3 = vec_bench(2_000_000);
    println!("{b1}\n{b2}\n{b3}");
}

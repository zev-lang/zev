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

fn main() {
    println!("{}", lcg_bench(200_000_000));
}

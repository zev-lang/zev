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
    println!("{}", vec_bench(5_000_000));
}

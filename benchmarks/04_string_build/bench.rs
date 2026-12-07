fn main() {
    let mut s = String::new();
    for _ in 0..500_000 {
        s.push_str("zev-lang!");
    }
    let sum: u64 = s.as_bytes().iter().map(|&b| b as u64).sum();
    println!("{}\n{}", s.len(), sum);
}

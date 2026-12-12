fn sieve(limit: usize) -> usize {
    let mut is_prime = vec![1u8; limit + 1];
    is_prime[0] = 0;
    is_prime[1] = 0;
    let mut p = 2;
    while p * p <= limit {
        if is_prime[p] == 1 {
            let mut m = p * p;
            while m <= limit {
                is_prime[m] = 0;
                m += p;
            }
        }
        p += 1;
    }
    is_prime.iter().filter(|&&x| x == 1).count()
}

fn main() {
    println!("{}", sieve(10_000_000));
}

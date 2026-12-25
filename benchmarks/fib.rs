fn fib(n: i64) -> i64 {
    if n <= 1 { return n; }
    fib(n - 1) + fib(n - 2)
}
fn main() { std::process::exit((fib(38) % 256) as i32); }

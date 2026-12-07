use std::fs;

fn main() {
    let mut payload = String::with_capacity(32768 * 32);
    for _ in 0..32768 {
        payload.push_str("0123456789abcdef0123456789abcdef");
    }
    let path = "/tmp/zev_bench_io_rs.txt";
    let mut total_bytes: u64 = 0;
    for _ in 0..30 {
        fs::write(path, &payload).unwrap();
        let read_back = fs::read_to_string(path).unwrap();
        total_bytes += read_back.len() as u64;
    }
    let _ = fs::remove_file(path);
    println!("{total_bytes}");
}

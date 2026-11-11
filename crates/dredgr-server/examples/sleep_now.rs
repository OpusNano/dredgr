//! How long `tokio::time::sleep_until(now)` takes (the host queue's wait when the turn is free).
use std::time::Instant as Std;
#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() {
    let mut v = Vec::new();
    for _ in 0..500 {
        let t = Std::now();
        tokio::time::sleep_until(tokio::time::Instant::now()).await;
        v.push(t.elapsed().as_secs_f64() * 1e3);
    }
    v.sort_by(f64::total_cmp);
    println!("sleep_until(now): p50 {:.3} ms, p99 {:.3} ms", v[250], v[495]);
}

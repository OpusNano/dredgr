//! How late a wait ends (D-051, V12-l / D-422): `tokio::time::sleep_until(now)` (the host
//! queue's wait when the turn is free), and the wait for a turn a few ms ahead (a spaced turn)
//! through tokio's timer and through `timer::sleep_until`, which the host queue uses.
use std::time::{Duration, Instant as Std};
use tokio::time::Instant;

fn line(what: &str, mut v: Vec<f64>) {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    println!("{what}: p50 {:.3} ms, p99 {:.3} ms, max {:.3} ms", v[n / 2], v[n * 99 / 100], v[n - 1]);
}

/// The late wake of `n` waits for an instant 2 to 5 ms ahead, as `sleep` does them.
async fn late<F: std::future::Future<Output = ()>>(n: u64, sleep: impl Fn(Instant) -> F) -> Vec<f64> {
    let mut v = Vec::new();
    for i in 0..n {
        let at = Instant::now() + Duration::from_micros(2000 + i * 6007 % 3000);
        sleep(at).await;
        let now = Instant::now();
        assert!(now >= at, "woke early");
        v.push((now - at).as_secs_f64() * 1e3);
    }
    v
}

#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() {
    let mut v = Vec::new();
    for _ in 0..500 {
        let t = Std::now();
        tokio::time::sleep_until(Instant::now()).await;
        v.push(t.elapsed().as_secs_f64() * 1e3);
    }
    line("sleep_until(now)", v);
    line("late wake, tokio::time::sleep_until", late(500, tokio::time::sleep_until).await);
    line("late wake, timer::sleep_until", late(500, dredgr_server::timer::sleep_until).await);
}

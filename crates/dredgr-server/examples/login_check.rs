//! How long one check of the GUI's login takes (D-382): `auth::Hash::verify` at the 210,000
//! iterations of a new hash, and a new hash itself. `cargo run --release -j 2 --example login_check`.
use std::time::Instant;
fn main() {
    let hash = dredgr_server::auth::Hash::new("a password of usual length").expect("hash");
    let mut v = Vec::new();
    for _ in 0..21 {
        let t = Instant::now();
        assert!(hash.verify("a password of usual length"));
        v.push(t.elapsed().as_secs_f64() * 1e3);
    }
    v.sort_by(f64::total_cmp);
    let t = Instant::now();
    let _ = dredgr_server::auth::Hash::new("another").expect("hash");
    println!("verify: min {:.1} ms, p50 {:.1} ms, max {:.1} ms (21 runs); a new hash {:.1} ms", v[0], v[10], v[20], t.elapsed().as_secs_f64() * 1e3);
}

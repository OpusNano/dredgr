//! What a definition with `preprocessingfilters` costs per search (D-127): the search on a page
//! of 96 torrents made from `rig/pages/probepre-main.html`'s four, then each filter alone.
//!
//! `cargo run --release -p dredgr-engine --example pre_cost -- <definition.yml> rig/pages/probepre-main.html [n]`
//! (upstream amigosshare or `rig/defs/dredgrprobepre.yml`).
use dredgr_engine::date::{Clock, Timestamp, UTC};
use dredgr_engine::login::Session;
use dredgr_engine::search::{CompiledDefinition, Config, Query, Response, run_blocking};
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let def = std::fs::read_to_string(&args[1]).unwrap();
    let page = std::fs::read_to_string(&args[2]).unwrap();
    // 96 torrents: the page's four, repeated with fresh ids.
    let start = page.find("\"data\":[").unwrap() + 8;
    let end = page.find("],\"first_page_url\"").unwrap();
    let four = &page[start..end];
    let mut rows = Vec::new();
    for k in 0..24 {
        rows.push(four.replace("{\"id\":10", &format!("{{\"id\":{}", 1000 + k * 10)));
    }
    let big = format!("{}{}{}", &page[..start], rows.join(","), &page[end..]);
    let compiled = CompiledDefinition::compile(&def).unwrap();
    let config = Config::new(&compiled.definition, "http://127.0.0.1/site/x/");
    let query = Query::default();
    let clock = Clock { now: Timestamp(1_794_700_000), zone: &UTC };
    let n: usize = args.get(3).map_or(200, |s| s.parse().unwrap());
    let mut times = Vec::new();
    let mut releases = 0;
    for _ in 0..n {
        let mut session = Session::new();
        let t = Instant::now();
        let o = run_blocking(compiled.search(&config, &mut session, &query, clock), |_| Response { status: 200, headers: vec![("content-type".into(), "text/html".into())], body: big.clone().into_bytes() }).unwrap();
        times.push(t.elapsed().as_secs_f64() * 1e6);
        releases = o.releases.len();
    }
    times.sort_by(f64::total_cmp);
    // The filters alone.
    struct NoVars;
    impl dredgr_engine::template::Context for NoVars {
        fn var(&self, _: &dredgr_engine::template::Var) -> Result<dredgr_engine::template::Value<'_>, dredgr_engine::template::RenderError> {
            Err(dredgr_engine::template::RenderError("no vars".into()))
        }
    }
    let env = dredgr_engine::filter::Env { ctx: &NoVars, clock, encoding: dredgr_engine::encoding::lookup("UTF-8").unwrap() };
    for (i, f) in compiled.definition.search.preprocessing_filters.iter().enumerate() {
        let mut ft = Vec::new();
        let input = compiled.definition.search.preprocessing_filters[..i].iter().fold(big.clone(), |s, f| f.compiled.as_ref().unwrap().apply(s, &env).unwrap());
        for _ in 0..n {
            let s = input.clone();
            let t = Instant::now();
            let out = f.compiled.as_ref().unwrap().apply(s, &env).unwrap();
            ft.push(t.elapsed().as_secs_f64() * 1e6);
            std::hint::black_box(out);
        }
        ft.sort_by(f64::total_cmp);
        println!("filter {i} {}: input {} bytes, p50 {:.0} us", f.name, input.len(), ft[n / 2]);
    }
    println!("page {} bytes, {releases} releases, search p50 {:.0} us, p90 {:.0} us", big.len(), times[n / 2], times[n * 9 / 10]);
}

//! dredgr-engine's search flow on a page: arbitrary page bytes answered to a few fixed rig
//! definitions (HTML, JSON and XML answers) that between them use most filters, templates,
//! selectors and date formats. No panic or stack overflow; libFuzzer's `-timeout` bounds the
//! time. The input's first byte picks the definition and whether the search has keywords, the
//! rest is the body of every response.

use std::sync::OnceLock;

use dredgr_engine::date::{Clock, Timestamp, UTC};
use dredgr_engine::login::Session;
use dredgr_engine::search::{CompiledDefinition, Config, Query, Response, run_blocking};

const SITE: &str = "http://127.0.0.1:18100/site/x/";

const DEFINITIONS: [&str; 8] = [
    include_str!("../../rig/defs/dredgrtrainhtml.yml"),
    include_str!("../../rig/defs/dredgrtrainjson.yml"),
    include_str!("../../rig/defs/dredgrprobexml.yml"),
    include_str!("../../rig/defs/dredgrprobepre.yml"),
    include_str!("../../rig/defs/dredgrprobehtml.yml"),
    include_str!("../../rig/defs/dredgrprobejson.yml"),
    include_str!("../../rig/defs/dredgrprobefilter.yml"),
    include_str!("../../rig/defs/dredgrprobeselres.yml"),
];

fn compiled() -> &'static [CompiledDefinition] {
    static COMPILED: OnceLock<Vec<CompiledDefinition>> = OnceLock::new();
    COMPILED.get_or_init(|| {
        DEFINITIONS
            .iter()
            .map(|text| CompiledDefinition::compile(text).unwrap_or_else(|d| panic!("a rig definition: {d:?}")))
            .collect()
    })
}

/// Panics when the search panics.
pub fn check(input: &[u8]) {
    let Some((&pick, body)) = input.split_first() else { return };
    let defs = compiled();
    let def = &defs[usize::from(pick) % defs.len()];
    let query = Query { q: (pick & 0x80 != 0).then(|| "The Show S01E02 1080p".to_string()), ..Query::default() };
    let config = Config::new(&def.definition, SITE);
    let clock = Clock { now: Timestamp(1_731_000_000), zone: &UTC };
    let _ = run_blocking(def.search(&config, &mut Session::new(), &query, clock), |_| Response {
        status: 200,
        headers: Vec::new(),
        body: body.to_vec(),
    });
}

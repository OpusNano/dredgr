//! Knaben: the model of its API and the case table in its golden. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/Knaben.cs` speaks it: a public meta-search engine, no login. Every search
//! is `POST https://api.knaben.org/v1` whatever address the indexer is added at (the harness's
//! [`super::FIXED_API`]: the groups run one after another at that name), a JSON body
//! (`order_by`, `order_direction`, `from`, `size`, `hide_unsafe`, then `search_type`,
//! `search_field`, `query` for a term and `categories`), answered with `{"hits": [..]}`. The site
//! was not visited: the answer's fields beyond what Prowlarr's reader takes (`id`, `tracker`,
//! `category`, `total`) and the dates' form are assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "knaben",
    implementation: "Knaben",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: true,
};

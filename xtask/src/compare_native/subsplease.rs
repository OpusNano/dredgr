//! SubsPlease: the model of its API and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/SubsPlease.cs` speaks it (read as data, custom-code rule):
//! a public site, no login. A search is `GET <base>api/?tz=UTC&f=search&s=<term>` (the latest
//! releases: `f=latest`), answered with a JSON object keyed by release (`[]` or nothing when
//! there are none) whose values hold `show`, `episode`, `release_date`, `image_url`, `page` and
//! `downloads`, one `{res, magnet}` per resolution; each download is a release, its magnet the
//! only link. The site was not visited (no traffic to a live tracker): the values beyond what
//! Prowlarr's reader takes (`time`, `xdcc`) and the date's form are assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "subsplease",
    implementation: "SubsPlease",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

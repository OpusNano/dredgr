//! Anilibria: the model of its JSON API (v1) and the case table in its golden, recorded against Jackett only
//! (Prowlarr dropped it). The API as its OpenAPI document and py-aniliberty's recorded answers
//! (2026-10-16) show it, read outside the site: `GET api/v1/anime/torrents?limit=..` the newest
//! torrents as `{"data": [..], "meta": ..}`; `GET api/v1/anime/torrents/rss?limit=..` RSS 2.0 whose
//! items carry `torrentId`; `GET api/v1/anime/torrents/<id>` one torrent; `GET
//! api/v1/app/search/releases?query=..` a bare list of releases; `GET
//! api/v1/anime/torrents/release/<id>` a release's torrents; files at
//! `api/v1/anime/torrents/<hash>/file`. Every torrent holds its release. Jackett asks the RSS feed
//! and then each torrent, dredgr the list; both are served the same torrents.
//!
//! Labels as the site writes them (`<name> - AniLiberty.TOP [<type>
//! <quality>][<codec>][<episodes>]`, some without episodes); names as the site has them (`english`
//! mostly romaji, a sequel's with `2nd Season`). Hashes are fake.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "anilibria",
    implementation: "Anilibria",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

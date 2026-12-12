//! TorrentPotato: the model of its API and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/TorrentPotato/*.cs` speaks it (read as data, custom-code
//! rule): CouchPotato's torrent provider API, no site of its own (the indexer's address is the
//! API URL, `{BASE}api/potato` here), no login. A search is `GET <API URL>?passkey=..&user=..
//! [&imdbid=tt..]&search=<term>`, answered with `{"results": [..], "total_results": n}` or
//! `{"error": ".."}`, each result's `release_name`, `torrent_id`, `details_url`,
//! `download_url`, `imdb_id`, `freeleech`, `type`, `size` (MB), `leechers`, `seeders` and
//! `publish_date`. No live provider was asked (no traffic to a live tracker): the dates'
//! form (`yyyy-MM-dd HH:mm:ss`, CouchPotato's), the extra fields and the error's text are
//! assumed; the recording shows what Prowlarr does with them.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "torrentpotato",
    implementation: "TorrentPotato",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

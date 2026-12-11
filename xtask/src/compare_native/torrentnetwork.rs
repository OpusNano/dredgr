//! TorrentNetwork: the model of its JSON API and the case table in its golden, recorded against Jackett only
//! (Prowlarr has no indexer for it). The protocol as Jackett 0.25.103's `TorrentNetwork.cs`
//! speaks it (read as data, custom-code rule): a login `POST api/auth` with
//! `{"username": .., "password": ..}` answering `{"token": ..}`; `POST api/curuser` with the
//! token as the whole `Authorization` header, answering the user with its `passkey`; searches
//! `GET api/browse?orderC=4&orderD=desc&start=0&length=100[&genre=..][&search=..]&cats=<ids>`
//! with the token, answering `{"data": [[..], ..]}`, a torrent a list of values by position;
//! files at `sdownload/<id>/<passkey>`, the token not needed.
//!
//! No account and no public API page. From Jackett's issues (#5414, #5972): a token the site
//! no longer takes is answered `{"error": "no access"}` (its status assumed 200, as a browser
//! showed it), and a new login fixes it; a file without the passkey is the site's HTML 404
//! (#2224). Assumed: the answer's other keys (DataTables'), a refused login's answer, the
//! types of a torrent's values (numbers as numbers), what positions 12 to 14 hold.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "torrentnetwork",
    implementation: "TorrentNetwork",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

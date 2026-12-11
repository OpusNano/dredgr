//! MejorTorrent: the model of its pages and the case table in its golden, recorded against Jackett only
//! (Prowlarr never had it). The site's pages are written in the shape Jackett 0.25.103's
//! `MejorTorrent.cs` reads (nothing was read from the site): the newest torrents at `torrents`,
//! rows in the first block of the first column of its `.gap-y-3` (a date, then a link holding the
//! title and its quality in a nested element); a search at `busqueda/page/<n>?q=<term>`, rows in
//! `.w-11/12` (the link, then the site's category), a `span.relative a.relative[rel=next]` link
//! while another page follows; a movie's page with its download link `.ml-2` and its year in
//! `div.py-4:nth-child(2) > p:nth-child(2) > a:nth-child(2)`; a series' page with a `tr.border`
//! per episode (number, episode, date, the download link in the last cell). Links to pages are
//! absolute, as the site writes them. Every term finds every row; the torrents are fake.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "mejortorrent",
    implementation: "MejorTorrent",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

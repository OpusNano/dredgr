//! 1TamilMV: the model of its pages and the case table in its golden, recorded against Jackett only (Prowlarr
//! never had it). The site's pages are written in the shape Jackett 0.25.103's `TamilMV.cs`
//! reads (nothing was read from the site): the home page's `.banger-container` boxes, "TOP
//! RELEASES" and "RECENTLY ADDED", of links to topics from the site's root; the forum's search
//! API at `search/api/search.php`, JSON `results[]` with `tid`, `title` and `starter_role`, every
//! topic for any term (the site's search is loose; the term's words are matched by the client);
//! each topic at `index.php?/forums/topic/<tid>-<slug>/`, Invision's page: a breadcrumb to its
//! forum, the first post's `time[datetime]`, the post's headings, `.torrent` attachments
//! (`a[data-fileext=torrent]` to `attachment.php?id=<n>`) and magnets. The torrents are fake.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "tamilmv",
    implementation: "TamilMV",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

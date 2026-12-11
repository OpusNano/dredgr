//! LostFilm: the model of its pages and the case table in its golden, recorded against Jackett only
//! (Prowlarr never had it). The site's pages are written in the shape Jackett 0.25.103's
//! `LostFilm.cs` reads (nothing was read from the site): `ajaxik.php` taking the login
//! (`type=login`, answering `{"success":true}` with the session's cookie, or an `error` code),
//! the logout and the series search (`type=search`, `val` the words, answering
//! `{"data":{"series":[..]}}` or `{"data":false}`); the newest episodes at `new` (`div.row`s,
//! each linking an episode's page); a series' page per season and for every season, a
//! `div.serie-block` per season with its whole-season button and the episodes' table; an
//! episode's page with its button and its dates; `v_search.php?c=..&s=..&e=..` answering a
//! `meta` refresh to `V/?..`, the files page, one `div.inner-box--item` per quality linking
//! `td.php?s=..`. Pages that need the session answer the guests' page (`href="/login"`)
//! without it. Every other search finds no series; the torrents are fake.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "lostfilm",
    implementation: "LostFilm",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

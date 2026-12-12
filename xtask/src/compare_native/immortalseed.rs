//! ImmortalSeed: the model of its pages and the case table in its golden. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/ImmortalSeed.cs` speaks it: a login by form, `POST <base>takelogin.php`
//! with `username` and `password`, redirects followed; logged in when the page holds `logout.php`,
//! otherwise "ImmortalSeed Auth Failed". Every search is `GET
//! <base>browse.php?category=0&include_dead_torrents=yes&sort=added &order=desc`, a term adding
//! `do=search&keywords=<term>&search_type=t_name` (the term's runs of space to `.` and `_` one
//! space), the site categories asked `selectedcats2=<id>,<id>`; a page without `logout.php` means
//! the session ended (log in, ask once more). Rows: `table#sortabletable > tbody > tr` with a
//! details link, cells by position: the category link (`browse.php?category=<id>`), the name cell
//! (the details link in a `div`, the tooltip's first `div` the whole name and its second the
//! genres, the free leech images, the date in the last `div`, `yyyy-MM-dd hh:mm tt`), the download
//! link, comments, size, snatches, seeders and leechers; free leech, silver and x2 from images'
//! `title`. No account and no public page here: the markup beyond what Prowlarr's parser reads is
//! assumed.
//!
//! The credentials and cookies are fake.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "immortalseed",
    implementation: "ImmortalSeed",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use super::super::Phase;
    use super::super::dicmusic::tests::{golden, statuses, step};

    /// What the replay does not compare: the statuses the site answered Prowlarr's requests with,
    /// the login's redirect followed.
    #[test]
    fn immortalseed_statuses_as_observed() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        assert_eq!(statuses(step(&doc, "login", "search", Some("first"))), [200, 302, 200, 200]);
    }
}

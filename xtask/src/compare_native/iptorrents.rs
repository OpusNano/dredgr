//! IPTorrents: the model of its pages and the case table in its golden. The protocol as Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/IPTorrents.cs` speaks it: no login; the user's browser cookie (a setting)
//! and user agent (a setting) on every request; a search is `GET
//! <base>t?<cat>=&..[&free=on][&o=<sort>][&q=+(<imdb>)&qf=all][&q=+(<term>)][&p=<page>]`, answered
//! with an HTML page whose `table#torrents` holds the rows. A page without `lout.php` (the logout
//! link) is a refused cookie. Rows: the title link `a.hv`, the file link
//! `a[href^="/download.php/"]`, `div.sub` (`<tags> | <time ago> by <uploader>`), the category
//! icon's link `?<id>` in the first cell, size, files, snatches, seeders and leechers in cells
//! found by the header's `Sort by ..` texts or by position. No account and no public page of the
//! site: the markup beyond what Prowlarr's parser reads is assumed.
//!
//! The cookie is fake.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "iptorrents",
    implementation: "IPTorrents",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &["cookie", "user-agent"],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use super::super::Phase;
    use super::super::dicmusic::tests::{backoffs, golden};

    /// The back-off of a failure, which the replay does not compare: a page without `lout.php`
    /// is a refused cookie whatever its status; with it a 429 is an hour.
    #[test]
    fn iptorrents_backoffs_as_observed() {
        let clock = golden(&super::TRACKER, Phase::Clocked);
        backoffs(
            &clock,
            &[
                ("c-logged-out", 60),
                ("c-429", 60),
                ("c-429-lout", 3600),
                ("c-429-after", 300),
                ("c-503-lout", 60),
                ("c-cat-text", 60),
            ],
        );
    }
}

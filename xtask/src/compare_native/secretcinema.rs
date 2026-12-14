//! SecretCinema: the model of its site and the case table in its golden, the first tracker on the
//! Gazelle base itself (`GazelleBase` with `GazelleSettings`; DICMusic and BrokenStones share
//! it). The protocol as Prowlarr 2.7.0.5723's `SecretCinema.cs` and
//! `Indexers/Definitions/Gazelle/*.cs` speak it (read as data, custom-code rule): a login by
//! form, `POST <base>login.php` with `username`, `password` and `keeplogged=1`, whose cookies are
//! the session (no cookie setting here); every search is `GET <base>ajax.php?action=browse&
//! order_by=time&order_way=desc[&searchstr=..][&filter_cat[n]=1][&cataloguenumber=tt..]
//! [&artistname=..][&groupname=..][&recordlabel=..]`, redirects not followed (a redirect, `"bad
//! credentials"` or a group named `wrong-creds` means the session ended); the answer
//! `{"status": "success", "response": {"results": [..]}}` in `GazelleApi.cs`'s types read by
//! Newtonsoft: a group with `torrents` (movies, whose director is the `artist`, and music), or
//! one row a group. A torrent's link is `torrents.php?action=download&id=<id>` with `&useToken=1`
//! (capital T) whenever tokens are preferred or required, fetched with the session's cookies. No
//! account and no public API page here: Gazelle's usual answers are assumed (a login answered
//! `302` to `index.php` with the `session` cookie, a wrong one the login page again; pages
//! without a session `302` to `login.php`; numbers as numbers, the time `yyyy-MM-dd HH:mm:ss`,
//! which Prowlarr reads as UTC+2); the recording shows only what Prowlarr does with them.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "secretcinema",
    implementation: "SecretCinema",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use super::super::Phase;
    use super::super::dicmusic::tests::{item, one};
    use super::super::greatposterwall::{FILES, PASS, USER};
    use super::super::lookup::{all, golden, step, upstream};

    /// What the replay does not compare of the requests: the first search of a custom category
    /// asked as written, the login form, a grab with tokens preferred asked with `useToken=1`
    /// and one refused asked no more.
    #[test]
    fn secretcinema_facts_the_replay_skips_in_requests() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let custom = step(&doc, "cats-b", "search", Some("custom"));
        assert_eq!(upstream(custom)[0], one("&filter_cat[1]=1")[0]);
        assert_eq!(
            step(&doc, "modes-a", "search", Some("rss"))["upstream"][1]["body"],
            format!("username={USER}&password={PASS}&keeplogged=1")
        );
        let grabs = all(&doc, "token-preferred", "grab");
        assert_eq!(upstream(grabs[2]), [("GET".to_string(), format!("/{FILES}?action=download&id=9101&useToken=1"))]);
        assert_eq!((grabs[3]["status"].as_u64(), upstream(grabs[3])), (Some(429), vec![]));
    }

    /// The values the replay does not compare of the rows: the titles of ten releases in the
    /// default search, a time read as UTC+2 (a `Z` ignored, an offset first made Prowlarr's
    /// local time), a group time of fraction digits, and seeders below 0 and peers past 32 bits.
    #[test]
    fn secretcinema_facts_the_replay_skips_in_rows() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let rss = step(&doc, "rows", "search", Some("rss"));
        let titles: Vec<&str> = [9102, 9303, 9106, 9107, 9108, 9206, 9202, 9201, 9301, 9103]
            .iter()
            .map(|&id| item(rss, id)["title"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(
            titles,
            [
                "Some Film (2024) COMPLETE BLURAY / Criterion & Co",
                "Simon & Garfunkel - Café <Live> \"Quoted\" (2022) [FLAC &amp; x 24bit] [Vinyl]",
                "Spaced & Film.2024.720p",
                "Some Film (2024) HD-DVD / Director's Cut",
                "Some.Film.1999.DVD [Cue]",
                "Other Director - SD Gundam & bdmv Story (2023) [x264 MKV] [WEB]",
                "DVDRip Gundam & COMPLETE BLURAY Story (2023) DVD",
                "DVDRip Gundam & COMPLETE BLURAY Story (2023) COMPLETE BLURAY / DVDRip Edition",
                "Simon & Garfunkel - Café <Live> \"Quoted\" (2022) [FLAC Lossless] [CD] [Cue]",
                "Some Film (2024) DVDRip",
            ]
        );
        let one = |g: &str, id: i64| item(step(&doc, g, "search", Some(g)), id).clone();
        for (g, date) in
            [("time-z", "Tue, 10 Nov 2026 10:34:56 +0000"), ("time-offset", "Tue, 10 Nov 2026 09:34:56 +0000")]
        {
            assert_eq!(one(g, 9101)["pubDate"], date, "{g}");
        }
        assert_eq!(one("s-gt-fraction", 9501)["pubDate"], "Sun, 22 Aug 2528 08:26:45 +0000");
        assert_eq!(one("seed-neg", 9101)["attr:seeders"], "-3");
        assert_eq!(one("leech-sum", 9101)["attr:peers"], "-2147483631");
    }
}

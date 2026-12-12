//! Speed.CD: the model of its pages and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/SpeedCD.cs` speaks it (read as data, custom-code rule): a
//! login in two steps, `POST <base>checkpoint/API` with `username` answering JSON whose escaped
//! HTML holds the form's token (`name=\"a\" value=\"<token>\"`), then `POST <base>checkpoint/`
//! with `pwd` and `a`; logged in when the answer holds `/browse.php`, otherwise the first `h5`
//! (or `Wrong Captcha!`) is the error. Every search is `GET <base>browse/<segments>`: the site's
//! category ids, `freeleech`, `norar`, `deep` (an IMDb id), `q/<term>`, `p/<page>`, answered
//! with an HTML page; a page without `/browse.php` means the session ended (log in, ask once
//! more). Rows: `div.boxContent > table > tbody > tr`, fields by `td:nth-child(n)`: the
//! category link's last path segment, the title link `/t/<id>` and the date's `title`
//! (`dddd, MMMM d, yyyy at h:mmtt`, UTC) in the second, the download link in the fourth, size,
//! snatches, seeders and leechers in the sixth to ninth; `[Freeleech]` in a span of the second.
//! No account and no public page here: the markup beyond what Prowlarr's parser reads is
//! assumed. The searches' paths vary, so the site answers them as its `fallback` (any path no
//! route has, the session needed).

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "speedcd",
    implementation: "SpeedCD",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use super::super::Phase;
    use super::super::dicmusic::tests::{golden, step};

    const PASS: &str = "dredgr-pass-fake-0000-0007";

    const TOKEN: &str = "dredgr-token-fake-0001";

    const USER: &str = "dredgr-user";

    /// What the replay does not compare of Prowlarr's session (a search answered without
    /// `/browse.php` logs in in two steps and asks once more): the first request's URI and the
    /// two forms.
    #[test]
    fn speedcd_facts_the_replay_skips() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let ups = step(&doc, "login", "search", Some("renewed"))["upstream"].as_array().expect("upstream").clone();
        assert_eq!(ups[0]["uri"], "/browse/q/Some+Film");
        assert_eq!(ups[1]["body"].as_str(), Some(format!("username={USER}").as_str()));
        assert_eq!(ups[2]["body"].as_str(), Some(format!("pwd={PASS}&a={TOKEN}").as_str()));
    }
}

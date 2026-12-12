//! Shazbat: the model of its pages and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/Shazbat.cs` speaks it (read as data, custom-code rule): a
//! login by form, `POST <base>login` with `referer`, `query`, `tv_timezone=0`, `username` and
//! `password`; an answer redirected to the login, holding `sign in now`, or `fullRedirect` and
//! `login` means the session is gone. The latest releases are `GET <base>torrents`, a search
//! `GET <base>search?search=<term>&portlet=true` (the term's `S01`, `E02`, a trailing year or
//! date cut, lower case), which lists shows (`div.show[data-id]`): the first two (the setting
//! `showPagesFetchLimit`, 1 to 5) are fetched, `GET <base>show?id=<id>&show_mode=torrents&
//! portlet=true&tab=true`. Every page's rows are `tr.eprow`: the title the third cell's first
//! text, `(<bytes>) :<seeders> / :<leechers>` the fourth's end, the fifth's `load_torrent?` and
//! `torrent_info?` links, `.datetime[data-timestamp]` (Unix seconds), `label.label-tag` genres;
//! `Freeleech until:` with a `span.datetime` makes every row free. No account and no page of
//! the site was read: the markup beyond what Prowlarr's parser reads is assumed (a login
//! answered `200` with the logged-in page and the session cookie; a page without a session the
//! login page, `Sign in now`; a search's answer sets the session cookie again).

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "shazbat",
    implementation: "Shazbat",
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

    const SESSION2: &str = "shazbat_session=dredgr-session-fake-0022";

    /// What the replay does not compare: the first request of a search that logs in, the headers
    /// of a show's tab (the session, `XMLHttpRequest`, the show's page as `Referer`), and the
    /// request of a term cleaned of its season and of a date.
    #[test]
    fn shazbat_facts_the_replay_skips() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        let uri = |g: &str, case: &str, i: usize| {
            step(&doc, g, "search", Some(case))["upstream"][i]["uri"].as_str().expect("uri").to_string()
        };
        assert_eq!(uri("login", "renewed", 0), "/search?search=some%20show&portlet=true");
        assert_eq!(uri("modes-b", "q-season", 0), "/search?search=some%20show&portlet=true");
        assert_eq!(uri("modes-c", "q-date", 0), "/search?search=show%20name&portlet=true");
        let tab = &step(&doc, "login", "search", Some("renewed"))["upstream"][3];
        let header = |name: &str| {
            tab["headers"]
                .as_array()
                .and_then(|h| h.iter().find(|kv| kv[0] == name))
                .and_then(|kv| kv[1].as_str())
                .map(str::to_string)
        };
        assert_eq!(
            (header("cookie").as_deref(), header("x-requested-with").as_deref()),
            (Some(SESSION2), Some("XMLHttpRequest"))
        );
        assert!(header("referer").is_some_and(|r| r.ends_with("/show?id=11")));
    }
}

//! dredgr's own feed answers in the replays, byte for byte. The replays compare dredgr's
//! releases with Prowlarr's field by field; this pins every byte of what dredgr answers for each
//! recorded case (status, content type and body) as a digest in a committed list,
//! `verify/feeds/<list>.tsv`, so any change in what dredgr sends shows up as a changed line.
//!
//! A replay test collects its cases in an [`Answers`] and adds what [`Answers::check`] finds to
//! its own differences: the list must match. `cargo xt feeds` runs those tests with [`WRITE_VAR`] set, which rewrites the lists
//! instead; nothing else writes them.
//!
//! The native replays ask the server itself; their sealed links and two run-dependent values
//! are made stable first (`compare_native::replay::stable_body`). The definition and Generic
//! Torznab/Newznab replays run the engines without the server: [`Answers::feed`] writes their
//! answer as the feed route does.
//!
//! The native replays also keep, per group, a digest of every request dredgr sent the site in
//! each step (`<step number>:<digest>`; method, URI, headers sorted, body) in
//! `verify/requests/<list>.tsv` ([`Answers::requests`]), logins with their landing pages and
//! redirects included, so a change in what dredgr asks of a tracker shows up too.

use std::process::Command;

use crate::rig;

/// Set (to anything) by `cargo xt feeds`: the replay tests write their lists instead of
/// checking them.
pub(crate) const WRITE_VAR: &str = "DREDGR_WRITE_FEEDS";

/// The directory of the lists, from the checkout's root.
pub(crate) const DIR: &str = "verify/feeds";

/// The directory of the request lists, from the checkout's root.
const REQUESTS_DIR: &str = "verify/requests";

/// The directory of the lists of dredgr's own API answers (`answers`), from the checkout's root.
const ANSWERS_DIR: &str = "verify/answers";

/// The replay tests that keep a list.
const TESTS: &[&str] = &[
    "compare::replay::golden_answers_replay_without_differences",
    "corpus::replay::corpus_requests_equal_prowlarrs",
    "compare_newznab::replay::generic_goldens_replay",
    "compare_native::replay::every_group_answers_as_prowlarr",
    "compare_native::replay::clocked_groups_answer_as_prowlarr",
    "compare_jackett::replay::every_group_answers_as_jackett",
    "answers::replay::own_api_answers_match_the_lists",
];

/// `cargo xt feeds`: rewrites every list from the replays; their diff is the change in dredgr's
/// answers. False when a replay failed (its list is then not written).
pub fn run() -> bool {
    let root = rig::root();
    let status = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .current_dir(&root)
        .env(WRITE_VAR, "1")
        .args(["test", "-p", "xtask", "--quiet", "--", "--exact"])
        .args(TESTS)
        .status();
    match status {
        Ok(s) if s.success() => {
            eprintln!("feeds: lists written in {DIR}, {REQUESTS_DIR} and {ANSWERS_DIR} of {}", root.display());
            true
        }
        Ok(s) => {
            eprintln!("feeds: a replay failed ({s}): its list was not written");
            false
        }
        Err(e) => {
            eprintln!("feeds: cargo: {e}");
            false
        }
    }
}

#[cfg(test)]
/// The 12 first hex digits of the SHA-1 of the status, the content type and the body.
pub(crate) fn digest(status: u16, content_type: &str, body: &[u8]) -> String {
    let mut all = Vec::with_capacity(body.len() + content_type.len() + 8);
    all.extend_from_slice(format!("{status}\n{content_type}\n").as_bytes());
    all.extend_from_slice(body);
    dredgr_engine::sha1::sha1(&all)[..6].iter().map(|b| format!("{b:02x}")).collect()
}

/// The key download links are sealed with: fixed, so the links' bytes are stable.
#[cfg(test)]
const LINK_KEY: [u8; dredgr_server::links::KEY_LEN] = [7; dredgr_server::links::KEY_LEN];

/// One replay's answers, by case.
#[cfg(test)]
pub(crate) struct Answers {
    dir: &'static str,
    list: &'static str,
    lines: std::collections::BTreeMap<String, String>,
}

#[cfg(test)]
impl Answers {
    pub(crate) fn new(list: &'static str) -> Answers {
        Answers { dir: DIR, list, lines: Default::default() }
    }

    /// A list of the requests sent per group, in [`REQUESTS_DIR`]; [`Answers::add_line`]
    /// records each group's line.
    pub(crate) fn requests(list: &'static str) -> Answers {
        Answers { dir: REQUESTS_DIR, list, lines: Default::default() }
    }

    /// A list of dredgr's own API answers, in [`ANSWERS_DIR`].
    pub(crate) fn api(list: &'static str) -> Answers {
        Answers { dir: ANSWERS_DIR, list, lines: Default::default() }
    }

    /// Records one case's answer. Panics when the case is already recorded: each case has
    /// one answer.
    pub(crate) fn add(&mut self, case: &str, status: u16, content_type: &str, body: &[u8]) {
        self.add_line(case, digest(status, content_type, body));
    }

    /// Records one case's line as it is. Panics when the case is already recorded, or when
    /// either holds a tab or a line end.
    pub(crate) fn add_line(&mut self, case: &str, line: String) {
        assert!(!case.contains(['\t', '\n']), "{case:?}: no tabs or line ends in a case name");
        assert!(!line.contains(['\t', '\n']), "{case}: {line:?}: no tabs or line ends in a line");
        if let Some(old) = self.lines.insert(case.to_string(), line) {
            panic!("{}: case {case} recorded twice (first {old})", self.list);
        }
    }

    /// Records the answer dredgr's feed route gives for a search's outcome: the feed, its
    /// download links sealed as the server seals them (`dredgr_server::links::FeedLinks`), or
    /// the error document of the failure.
    #[allow(clippy::too_many_arguments, reason = "the parts of a feed answer, as the server has them")]
    pub(crate) fn feed(
        &mut self,
        case: &str,
        indexer: &dredgr_server::torznab::FeedIndexer<'_>,
        site_base: &str,
        prefer_magnet: bool,
        outcome: Result<&dredgr_engine::release::Releases, &str>,
        zone: &dyn dredgr_engine::date::Zone,
    ) {
        use dredgr_server::torznab;
        let mut body = String::new();
        match outcome {
            Ok(releases) => {
                let key = dredgr_server::links::LinkKey::from_bytes(LINK_KEY);
                let base = format!("http://localhost:9696/{}/download", indexer.id);
                let mut links = dredgr_server::links::FeedLinks::new(&key, &base, indexer.id, site_base, prefer_magnet);
                torznab::write_feed(&mut body, indexer, releases, &mut |r, l| links.write(r, l), zone);
            }
            Err(message) => torznab::write_error(&mut body, 900, message),
        }
        self.add(case, 200, torznab::CONTENT_TYPE, body.as_bytes());
    }

    /// The differences from the committed list, one line per case whose answer changed, is
    /// new or is gone (at most 40, then a count), and a last line saying how to accept them;
    /// none when the list matches. Under [`WRITE_VAR`] it writes the list instead, only when
    /// the rest of the replay passed (`replay_passed`), and gives none.
    pub(crate) fn check(self, replay_passed: bool) -> Vec<String> {
        let path = rig::root().join(self.dir).join(format!("{}.tsv", self.list));
        let shown = format!("{}/{}.tsv", self.dir, self.list);
        if std::env::var_os(WRITE_VAR).is_some() {
            if replay_passed {
                let text: String = self.lines.iter().map(|(case, line)| format!("{case}\t{line}\n")).collect();
                std::fs::create_dir_all(path.parent().expect("dir")).expect("feeds dir");
                std::fs::write(&path, text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            }
            return Vec::new();
        }
        let committed = std::fs::read_to_string(&path).unwrap_or_default();
        let theirs: std::collections::BTreeMap<&str, &str> =
            committed.lines().filter_map(|l| l.split_once('\t')).collect();
        let mut out = Vec::new();
        for (case, line) in &self.lines {
            match theirs.get(case.as_str()) {
                Some(old) if old == line => {}
                Some(old) => out.push(format!("{shown}: {case}: changed ({old} -> {line})")),
                None => out.push(format!("{shown}: {case}: not in the list")),
            }
        }
        out.extend(
            theirs
                .keys()
                .filter(|c| !self.lines.contains_key(**c))
                .map(|c| format!("{shown}: {c}: in the list, not replayed")),
        );
        if out.is_empty() {
            return out;
        }
        let n = out.len();
        out.truncate(40);
        if n > 40 {
            out.push(format!("{shown}: and {} more", n - 40));
        }
        out.push(format!(
            "{shown}: {n} of {} answer(s) differ; if the change is intended, run `cargo xt feeds` and commit the list",
            self.lines.len()
        ));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_covers_status_type_and_every_byte() {
        let a = digest(200, "application/rss+xml", b"<rss/>");
        assert_eq!(a.len(), 12);
        assert_ne!(a, digest(201, "application/rss+xml", b"<rss/>"));
        assert_ne!(a, digest(200, "application/xml", b"<rss/>"));
        assert_ne!(a, digest(200, "application/rss+xml", b"<rss />"));
        assert_eq!(a, digest(200, "application/rss+xml", b"<rss/>"));
    }

    /// A replay adds these lines to its own differences: they must name the case, also when the
    /// rest of the replay failed.
    #[test]
    fn differences_name_the_case() {
        let mut a = Answers::new("no-such-list");
        a.add("site/case", 200, "application/rss+xml", b"<rss/>");
        let lines = a.check(false);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(lines[0], "verify/feeds/no-such-list.tsv: site/case: not in the list");
        assert!(lines[1].contains("1 of 1 answer(s) differ"), "{lines:?}");
    }
}

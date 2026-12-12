//! SceneHD: the model of its JSON API and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/SceneHD.cs` speaks it (read as data, custom-code rule): no
//! login; the user's passkey (32 characters) in every search's query; a search is
//! `GET <base>browse.php?api=&passkey=<key>&search=[<imdb> ]<term>[&cat=<id>,<id>..]`, answered
//! with a JSON list of torrents read field by field as Newtonsoft's `Value<T>` converts them
//! (`id`, `name`, `added`, `is_freeleech`, `category`, `size`, `times_completed`, `numfiles`,
//! `seeders`, `leechers`, `imdbid`). A file is `download.php?id=<id>&passkey=<key>`, no cookie.
//! No account and no public page of the site: the shapes of the site's values (texts or numbers)
//! and its answer to a wrong passkey (a text naming it, which Prowlarr's parser looks for) are
//! assumed.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "scenehd",
    implementation: "SceneHD",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

#[cfg(test)]
mod tests {
    use super::super::Phase;
    use super::super::dicmusic::tests::{backoffs, golden, step, upstream};

    /// What the replay does not compare: the one request of a search whose list holds the
    /// refusal, and the back-off a row Prowlarr cannot read leaves.
    #[test]
    fn scenehd_facts_the_replay_skips() {
        let doc = golden(&super::TRACKER, Phase::Cases);
        assert_eq!(upstream(step(&doc, "refused-in-list", "search", Some("keyword"))).len(), 1);
        backoffs(&golden(&super::TRACKER, Phase::Clocked), &[("c-row-bad", 60)]);
    }
}

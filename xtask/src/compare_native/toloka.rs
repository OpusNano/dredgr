//! Toloka.to: the model of its pages and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/Toloka.cs` speaks it (read as data, custom-code rule): a
//! login by form, `POST <base>login.php` with `username`, `password`, `autologin=on`, `ssl=on`,
//! `redirect=` and `login=Вхід`, redirects followed; a page without `logout=true` means the
//! session is gone, and a search's answer without it logs in and asks once more. A search is
//! `GET <base>tracker.php?o=1&s=2&nm=<term>[&sds=1][&f[]=<id>...]` (the term sanitized, each `-`
//! a space, a TV season ` Сезон <n>`), answered with a UTF-8 page whose `table.forumline > tbody
//! > tr[class*=prow]` rows hold the torrents by column: the forum (2nd, `f=`), the title link
//! (3rd), the file (6th), the size's text (7th), grabs (9th), seeders and leechers in a `b`
//! (10th, 11th), the date's text (13th); a gold, authors', silver or bronze image the download
//! factor. The title goes through Prowlarr's Toloka title parser (TV rules in Ukrainian and
//! English, Cyrillic letters stripped by default, leading tags moved to the end). The file is
//! `<base>download.php?id=<n>` with the session. No account and no page of the site was read:
//! the markup beyond what Prowlarr's parser reads is assumed (a login answered `302` to
//! `index.php` with the session cookie; pages without a session are the guest page).

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "toloka",
    implementation: "Toloka",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

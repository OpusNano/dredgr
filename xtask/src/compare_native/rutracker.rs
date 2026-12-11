//! RuTracker: the model of its pages and the case table in its golden. The protocol as Prowlarr
//! 2.7.0.5723's `Indexers/Definitions/RuTracker.cs` speaks it (read as data, custom-code rule): a
//! login by form, `POST <base>forum/login.php` with `login_username`, `login_password`,
//! `login=Login`, `redirect=index.php` (windows-1251), redirects followed; a page without
//! `id="logged-in-username"` means the session is gone, and a search's answer without it logs in
//! and asks once more. A search is `GET <base>forum/tracker.php?nm=<term>[&f=<ids>]` (the term's
//! runs of other characters than Latin and Russian letters and digits each one `%`, a season `
//! ТВ | Сезон: <n>`; at most 200 forum ids a request), answered with a windows-1251 page whose
//! `table#tor-tbl > tbody > tr` rows hold the torrents: `td.f-name-col > div.f-name > a` (the
//! forum, `f=`), `td.t-title-col > div.t-title > a.tLink` (title and topic), `td.tor-size`
//! (`data-ts_text` bytes, `a.tr-dl` the file), the 7th to 10th cells (seeders in a `b`, or `N
//! дн`; leechers; grabs; the date's `data-ts_text`, Unix seconds). The title goes through
//! Prowlarr's title parser (TV and movie rules, the settings' tag moves, `RUS`, Russian letters
//! stripped). The file is `<base>forum/dl.php?t=<id>` with the session; with `useMagnetLinks` the
//! topic's page and its `table.attach a.magnet-link`. No account and no page of the site was read:
//! the markup beyond what Prowlarr's parser reads is assumed (a login answered `302` to
//! `index.php` with the session cookie; pages without a session are the guest page).
//!
//! The credentials and cookies are fake; their dashes keep them from looking like secrets to the
//! pre-push check.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "rutracker",
    implementation: "RuTracker",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};

//! `cargo xt arr switch` (IM-c; grown into FEATURES' test by AC-b3a, D-268): the switch from
//! Prowlarr to dredgr rehearsed as a user does it.
//! Prowlarr with eleven indexers (the Cardigann bench sites of `cargo xt arr`, 1 and 2; Generic
//! Torznab synctv, 3, with priority and seed settings; syncmovies, 4, with an "Interactive" sync
//! profile; Newznab syncnzb, 5; Generic Torznab syncall, 6; a definition with a login, 7, one with
//! a `download` block, 8, the native PassThePopcorn tracker, 9, a Generic Torznab site behind an
//! HTTP proxy with credentials, 10, one behind FlareSolverr, 11: [`LOGIN`]) syncs real Sonarr 4 (full sync) and
//! Radarr 6 (add and remove only) on F3's seeded databases, and the apps use it: their test of
//! every entry, an RSS sync, an interactive search and a grab through every entry (Torrent and
//! Usenet Blackhole download clients). Then Prowlarr makes its backup and stops;
//! `dredgr import` takes the backup, dredgr starts on Prowlarr's address with no key of its own
//! (Prowlarr's, imported) and the apps carry on, untouched.
//!
//! What must hold:
//! - the download links the apps still hold from Prowlarr (R9: their grab history, a release
//!   waiting in a delay profile, the last release of each RSS sync; read from their databases)
//!   are served by dredgr with Prowlarr's imported key as Prowlarr served them (D-290): the same
//!   status, file length and redirect, the site asked what Prowlarr asked or less (a download
//!   block's repeats left out, EXPLAINED `download-block-requests`);
//! - the release waiting in the delay profile, grabbed at the next RSS sync through its held
//!   link, its site no longer listing it, is grabbed (the site's file in the folder, the site
//!   asked once, no failure, no longer pending) and not grabbed again once the site lists it;
//! - dredgr's first sync writes nothing to either app (the entries carry the digest of
//!   Prowlarr's key, D-191 (3)) and the entries stay as they were;
//! - through dredgr every entry passes the app's test, every RSS-enabled entry's feed is asked,
//!   the interactive search finds per entry the same releases as through Prowlarr, and the grab
//!   through every entry writes the site's file (a torrent fetched by dredgr, an nzb the app
//!   fetches from the site after dredgr's redirect); no app records an indexer failure.
//!
//! The release in the delay profile needs two minutes of real time ([`DELAY_MIN`]). A record goes
//! to `.rig/run/arr-switch.json`; nothing to `verify/` or `bench/`. Loopback only, inside the rig
//! namespace; `sqlite3` (F3's seeds).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::arr::{self, add_blackhole, api, release_id, rss_sync};
use crate::arr_sync::{call, feed_of, settle, values};
use crate::baseline::{log_mark, mock_log_since, set_site};
use crate::compare_newznab::RSS;
use crate::compare_sync::{self as recorded, Generic, Log, PROWLARR_URL, Proxy, SITE_KEY, set_field};
use crate::http;
use crate::rig::{self, Arr};

/// The Generic sites, by their index in `compare_sync::generic_sites`, in Prowlarr's id order
/// from 3.
const GENERIC: [usize; 4] = [0, 1, 3, 4];

/// The fresh releases, which wait in the apps' delay profile: (site, item number, app, title).
/// A torrent and an nzb for each app, for another episode or movie each.
const FRESH: [(&str, u32, &str, &str); 4] = [
    ("syncall", 3, "sonarr", "Mock.Release.0003.S01E05.1080p.WEB-DL.x264-FRESH"),
    ("syncall", 4, "radarr", "Mock.Release.0003.2026.1080p.WEB-DL.x264-FRESH"),
    ("syncnzb", 5, "sonarr", "Mock.Release.0003.S01E06.1080p.WEB-DL.x264-FRESHNZB"),
    ("syncnzb", 6, "radarr", "Mock.Release.0004.2026.1080p.WEB-DL.x264-FRESHNZB"),
];

/// The apps' torrent and Usenet delay (minutes): the fresh releases wait this long from their
/// publication, dated when the apps start using Prowlarr; both apps' RSS syncs must come within
/// it (Sonarr's turn with nine entries takes ~45 s).
const DELAY_MIN: u64 = 2;

/// The kinds `cargo xt arr` and the Generic sites leave out (AC-b3a), Prowlarr's ids from 7 in
/// this order, each site at a loopback address of its own (no other xtask uses 127.0.15.x): a
/// definition with a login (`dredgrbenchlogin`), one with a `download` block (`dredgrbenchdl`),
/// the native PassThePopcorn tracker (the mock's PTP site at its own host; movies only, so
/// Radarr's alone), a Generic Torznab site behind an HTTP proxy with credentials, and one behind
/// FlareSolverr (the mock's bot check and solver).
const LOGIN: (&str, &str) = ("acclogin", "127.0.15.1");
const DL: (&str, &str) = ("accdl", "127.0.15.2");
const PTP: (&str, &str) = ("accptp", "127.0.15.3");
const PROXIED: (&str, &str) = ("accproxy", "127.0.15.4");
const FLARED: (&str, &str) = ("accflare", "127.0.15.5");
/// The mock HTTP proxy (127.0.21.50) and its credentials; the mock FlareSolverr.
const PROXY: &str = "127.0.21.50";
const PROXY_CRED: (&str, &str) = ("accuser", "accpass1");
const SOLVER: &str = "127.0.22.50";
/// The login site's session cookie; the bot check's clearance cookie (bound to the solver's agent).
const LOGIN_COOKIE: &str = "accsid=acc1";
const CLEARANCE: &str = "cf_clearance=acc1";
/// The entries Prowlarr's sync makes: Sonarr one per indexer with TV categories (not
/// syncmovies, not PTP), Radarr one per indexer with movie ones (not synctv).
const ENTRIES: [usize; 2] = [9, 10];

fn site_at(host: &str, name: &str) -> String {
    format!("http://{host}:{}/site/{name}/", rig::MOCK_PORT)
}

/// A Generic Torznab site of the rehearsal's own, with syncall's categories.
fn acc_generic(name: &'static str) -> Generic {
    let caps = recorded::generic_sites().into_iter().find(|g| g.name == "syncall").expect("syncall").caps;
    Generic { name, implementation: "Torznab", caps }
}

/// The mock's sites, proxy and solver for the kinds of [`LOGIN`] to [`FLARED`], and their
/// indexers' records.
fn more_sites() -> Vec<Indexer> {
    use crate::compare::mock;
    set_site(LOGIN.0, crate::baseline::login_site(LOGIN_COOKIE, 100));
    set_site(DL.0, crate::baseline::dl_site());
    set_site(PTP.0, json!({"style": "ptp", "host": PTP.1, "total": 100, "torrent_bytes": arr::GRAB_BYTES}));
    set_site(PROXIED.0, site_config(&acc_generic(PROXIED.0), &site_at(PROXIED.1, PROXIED.0), None));
    let mut flared = site_config(&acc_generic(FLARED.0), &site_at(FLARED.1, FLARED.0), None);
    let challenge = json!({"status": 403, "headers": [["Server", "cloudflare"]], "body": crate::compare_flare::JUST_A_MOMENT});
    flared["clearance"] = json!({"cookie": CLEARANCE, "user_agent": crate::compare_flare::SOLVER_UA, "challenge": challenge});
    set_site(FLARED.0, flared);
    // The ping Prowlarr's proxy test asks (through the proxy: the mock serves it), the proxy and
    // the solver.
    let (host, path, body) = crate::compare_proxy::PING;
    let ping = json!({"kind": "json", "host": host, "record": true, "routes": [{"path": path, "content_type": "application/json", "body": body}]});
    assert_eq!(mock("PUT", "/__mock/sites/ping", Some(&ping.to_string())).status, 200);
    let cred = json!({"username": PROXY_CRED.0, "password": PROXY_CRED.1});
    assert_eq!(mock("PUT", &format!("/__mock/proxies/{PROXY}"), Some(&cred.to_string())).status, 200);
    let solver = json!({"user_agent": crate::compare_flare::SOLVER_UA});
    assert_eq!(mock("PUT", &format!("/__mock/solvers/{SOLVER}"), Some(&solver.to_string())).status, 200);
    let bench = |id, (name, host): (&str, &str), kind, pass| Indexer { id, site: name.into(), url: site_at(host, name), kind, newznab: false, via: None, pass };
    vec![
        bench(7, LOGIN, Kind::Html, vec![("Cookie", LOGIN_COOKIE)]),
        bench(8, DL, Kind::Dl, Vec::new()),
        Indexer { id: 9, site: PTP.0.into(), url: format!("http://{}:{}/", PTP.1, rig::MOCK_PORT), kind: Kind::Ptp, newznab: false, via: None, pass: Vec::new() },
        Indexer::generic(10, PROXIED.0, site_at(PROXIED.1, PROXIED.0), false, Some(PROXY)),
        Indexer::generic(11, FLARED.0, site_at(FLARED.1, FLARED.0), false, None),
    ]
}

/// Prowlarr's indexers 7 to 11 ([`more_sites`]), added as a user adds them: the proxy and the
/// solver each with a tag, the Generic indexers with their tag; the rest tested on add.
fn add_more(pk: &str, schema: &[Value], more: &[Indexer]) {
    let base = rig::prowlarr_url("");
    let p = |method: &str, path: &str, body: &Value| api(&base, pk, method, path, Some(&body.to_string()));
    let tag = |label: &str| p("POST", "/api/v1/tag", &json!({"label": label})).json()["id"].as_u64().expect("tag id");
    let (px, fs) = (tag("accproxy"), tag("accflare"));
    let pschema = api(&base, pk, "GET", "/api/v1/indexerproxy/schema", None).json().as_array().cloned().expect("proxy schema");
    let r = p("POST", "/api/v1/indexerproxy", &crate::compare_proxy::proxy_item(&pschema, "acchttp", "Http", PROXY, rig::MOCK_PROXY_PORT, PROXY_CRED, &[px]));
    assert_eq!(r.status, 201, "Prowlarr: the proxy: {:.400}", r.body);
    let r = p("POST", "/api/v1/indexerproxy", &crate::compare_flare::solver_item(&pschema, "accfs", &format!("http://{SOLVER}:{}/", rig::MOCK_PORT), None, &[fs]));
    assert_eq!(r.status, 201, "Prowlarr: the solver: {:.400}", r.body);
    for ix in more {
        let (item, force) = match ix.kind {
            Kind::Html | Kind::Dl => {
                let def = if ix.kind == Kind::Html { "dredgrbenchlogin" } else { "dredgrbenchdl" };
                let mut item = schema.iter().find(|i| i["definitionName"] == def).unwrap_or_else(|| panic!("{def} not in Prowlarr's schema")).clone();
                item["enable"] = json!(true);
                item["appProfileId"] = json!(1);
                item["priority"] = json!(25);
                item["name"] = json!(ix.site);
                set_field(&mut item, "baseUrl", json!(ix.url));
                if ix.kind == Kind::Html {
                    for (k, v) in crate::baseline::LOGIN_SETTINGS {
                        set_field(&mut item, k, json!(v));
                    }
                }
                (item, false)
            }
            Kind::Ptp => {
                let mut item = schema.iter().find(|i| i["implementation"] == "PassThePopcorn").expect("PassThePopcorn in Prowlarr's schema").clone();
                item["enable"] = json!(true);
                item["appProfileId"] = json!(1);
                item["priority"] = json!(25);
                item["name"] = json!(ix.site);
                set_field(&mut item, "baseUrl", json!(ix.url));
                for (_, k, v) in crate::baseline::PTP_SETTINGS {
                    set_field(&mut item, k, json!(v));
                }
                (item, false)
            }
            Kind::Json | Kind::Generic => {
                let mut item = crate::compare_newznab::generic_item(schema, "Torznab", &ix.site, &ix.url, None, None);
                item["tags"] = json!([if ix.via.is_some() { px } else { fs }]);
                (item, true)
            }
        };
        let r = p("POST", if force { "/api/v1/indexer?forceSave=true" } else { "/api/v1/indexer" }, &item);
        assert_eq!((r.status, r.json()["id"].as_u64()), (201, Some(ix.id)), "Prowlarr: adding {}: {:.400}", ix.site, r.body);
    }
    // Prowlarr keeps no session from the test on add (the indexer has no id yet), and the apps'
    // tests of their new entries, side by side, race its login: one search goes without the
    // cookie while the other logs in, the site sends it to the login page and the app refuses
    // the entry (seen twice in three runs). A Prowlarr in use holds a session: one search first.
    let login = more.iter().find(|i| i.site == LOGIN.0).expect("the login indexer");
    let r = api(&base, pk, "GET", &format!("/api/v1/search?query=mock&indexerIds={}&type=search", login.id), None);
    assert_eq!(r.status, 200, "Prowlarr: a search through {}: {:.300}", LOGIN.0, r.body);
}

const OLD_DATE: &str = "Tue, 10 Nov 2026 10:00:00 +0000";

/// The apps' seeds, beyond F3's: Sonarr's series 2 ("Mock Release 0003") and its episodes 5 and
/// 6, Radarr's movie 2 ("Mock Release 0003", 2026) and a movie 3 ("Mock Release 0004", 2026)
/// monitored, so that an RSS sync wants the fresh releases.
pub(crate) const SONARR_SQL: &str = "UPDATE Series SET Monitored = 1 WHERE Id = 2; UPDATE Episodes SET Monitored = 1 WHERE SeriesId = 2 AND EpisodeNumber IN (5, 6);";
const RADARR_SQL: &str = "UPDATE Movies SET Monitored = 1 WHERE Id = 2;
INSERT INTO MovieMetadata (Id, TmdbId, ImdbId, Images, Genres, Title, SortTitle, CleanTitle, OriginalTitle, CleanOriginalTitle, OriginalLanguage, Status, LastInfoSync, Runtime, InCinemas, PhysicalRelease, DigitalRelease, Year, Ratings, Recommendations, Certification, Studio, Overview, Website, Popularity, Keywords) VALUES (3, 990003, 'tt9900003', '[]', '[]', 'Mock Release 0004', 'mock release 0004', 'mockrelease0004', 'Mock Release 0004', 'mockrelease0004', 1, 3, '2026-11-14 00:00:00Z', 110, '2026-01-09 00:00:00Z', '2026-04-14 00:00:00Z', '2026-03-24 00:00:00Z', 2026, '{}', '[]', '', 'Mock', '', '', 0, '[]');
INSERT INTO Movies (Id, Path, Monitored, QualityProfileId, Added, Tags, MovieFileId, MinimumAvailability, MovieMetadataId) VALUES (3, '/movies/Mock Release 0004 (2026)', 1, 1, '2026-11-14 00:00:00Z', '[]', 0, 3, 3);";

/// One release a Generic site lists: its number (`details/{n}`, `dl/{n}.torrent` or `.nzb`).
struct Item {
    n: u32,
    title: String,
    cat: u32,
    size: u64,
    fresh: bool,
}

fn items(site: &str) -> Vec<Item> {
    let group = site.to_uppercase();
    let tv = || Item { n: 1, title: format!("Mock.Release.0002.S01E02.1080p.WEB-DL.x264-{group}"), cat: 5040, size: 2_000_000_000, fresh: false };
    let movie = || Item { n: 2, title: format!("Mock.Release.0002.2026.1080p.WEB-DL.x264-{group}"), cat: 2040, size: 4_000_000_000, fresh: false };
    let mut out = match site {
        "synctv" => vec![tv()],
        "syncmovies" => vec![movie()],
        _ => vec![tv(), movie()],
    };
    for (_, n, app, title) in FRESH.iter().filter(|f| f.0 == site) {
        let (cat, size) = if *app == "sonarr" { (5040, 2_000_000_000) } else { (2040, 4_000_000_000) };
        out.push(Item { n: *n, title: title.to_string(), cat, size, fresh: true });
    }
    out
}

/// The path under the site of an item's file.
fn file_path(n: u32, newznab: bool) -> String {
    format!("dl/{n}.{}", if newznab { "nzb" } else { "torrent" })
}

/// A small valid torrent (ASCII only, so it travels as a mock route's text).
pub(crate) fn torrent(site: &str, n: u32) -> String {
    let name = format!("{site}-{n}.mkv");
    let announce = "http://127.0.0.1:1/announce";
    let pieces: String = format!("{site}{n}").chars().cycle().take(20).collect();
    format!("d8:announce{}:{announce}4:infod6:lengthi1000e4:name{}:{name}12:piece lengthi16384e6:pieces20:{pieces}ee", announce.len(), name.len())
}

/// A small nzb the apps' validation accepts (a root `nzb` with a file).
fn nzb(site: &str, n: u32) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<nzb xmlns=\"http://www.newzbin.com/DTD/2003/nzb\">\n<file poster=\"mock@example.invalid\" date=\"1762768800\" subject=\"{site}-{n}.mkv (1/1)\">\n<groups><group>alt.binaries.test</group></groups>\n<segments><segment bytes=\"1000\" number=\"1\">{site}{n}@example.invalid</segment></segments>\n</file>\n</nzb>\n"
    )
}

/// RFC 822 date of a Unix time, as feeds write `pubDate`.
pub(crate) fn rfc822(unix: u64) -> String {
    let days = (unix / 86_400) as i64;
    let (y, m, d) = dredgr_engine::date::civil_from_days(days);
    let s = unix % 86_400;
    let wd = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][(days % 7) as usize];
    let mon = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][m as usize - 1];
    format!("{wd}, {d:02} {mon} {y} {:02}:{:02}:{:02} +0000", s / 3600, s / 60 % 60, s % 60)
}

pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The mock site of a Generic indexer: its caps, a feed of its items (the fresh ones dated
/// `fresh`, or left out when `None`) as the answer to every search, and each item's file.
fn site_config(g: &Generic, url: &str, fresh: Option<&str>) -> Value {
    let newznab = g.implementation == "Newznab";
    let (ns, prefix, mime) = if newznab {
        ("xmlns:newznab=\"http://www.newznab.com/DTD/2010/feeds/attributes/\"", "newznab", "application/x-nzb")
    } else {
        ("xmlns:torznab=\"http://torznab.com/schemas/2015/feed\"", "torznab", "application/x-bittorrent")
    };
    let mut feed = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\" xmlns:atom=\"http://www.w3.org/2005/Atom\" {ns}>\n<channel>\n<title>{}</title>\n<link>{url}</link>\n", g.name);
    let mut routes = vec![json!({"path": "api", "query": if newznab { format!("t=caps&apikey={SITE_KEY}") } else { "t=caps".into() }, "content_type": "application/xml", "body": g.caps})];
    for it in items(g.name) {
        let path = file_path(it.n, newznab);
        let (body, content_type) = if newznab { (nzb(g.name, it.n), "application/x-nzb") } else { (torrent(g.name, it.n), "application/x-bittorrent") };
        routes.push(json!({"path": path, "content_type": content_type, "body": body}));
        let date = match (it.fresh, fresh) {
            (false, _) => OLD_DATE,
            (true, Some(d)) => d,
            (true, None) => continue,
        };
        let seeds = if newznab { String::new() } else { format!("  <{prefix}:attr name=\"seeders\" value=\"50\"/>\n  <{prefix}:attr name=\"peers\" value=\"60\"/>\n") };
        feed += &format!(
            "<item>\n  <title>{t}</title>\n  <guid>{url}details/{n}</guid>\n  <comments>{url}details/{n}</comments>\n  <link>{url}{path}</link>\n  <pubDate>{date}</pubDate>\n  <size>{size}</size>\n  <enclosure url=\"{url}{path}\" length=\"{size}\" type=\"{mime}\"/>\n  <{prefix}:attr name=\"category\" value=\"{cat}\"/>\n  <{prefix}:attr name=\"size\" value=\"{size}\"/>\n{seeds}</item>\n",
            t = it.title,
            n = it.n,
            size = it.size,
            cat = it.cat,
        );
    }
    feed += "</channel>\n</rss>\n";
    json!({"kind": "xml", "total": 0, "record": true, "routes": routes, "fallback": {"status": 200, "content_type": RSS, "body": feed}})
}

/// The Usenet Blackhole download client, writing grabbed nzbs into `folder`.
fn add_usenet_blackhole(app: &Arr, folder: &Path) {
    let watch = folder.with_extension("watch");
    for d in [folder, &watch] {
        let _ = std::fs::remove_dir_all(d);
        std::fs::create_dir_all(d).expect("blackhole folder");
    }
    let schema = api(&app.url(""), &app.key, "GET", "/api/v3/downloadclient/schema", None).json();
    let mut item = schema.as_array().and_then(|a| a.iter().find(|i| i["implementation"] == "UsenetBlackhole")).expect("UsenetBlackhole in the app's schema").clone();
    item["name"] = json!("nzb blackhole");
    item["enable"] = json!(true);
    set_field(&mut item, "nzbFolder", json!(folder));
    set_field(&mut item, "watchFolder", json!(watch));
    let r = api(&app.url(""), &app.key, "POST", "/api/v3/downloadclient", Some(&item.to_string()));
    assert_eq!(r.status, 201, "{}: adding the Usenet Blackhole: {} {:.400}", app.name, r.status, r.body);
}

/// The app's default delay profile: torrents and nzbs wait [`DELAY_MIN`] from their publication, whatever
/// their quality.
fn delay_torrents(app: &Arr) {
    let mut p = api(&app.url(""), &app.key, "GET", "/api/v3/delayprofile/1", None).json();
    p["enableTorrent"] = json!(true);
    p["torrentDelay"] = json!(DELAY_MIN);
    p["enableUsenet"] = json!(true);
    p["usenetDelay"] = json!(DELAY_MIN);
    p["bypassIfHighestQuality"] = json!(false);
    p["bypassIfAboveCustomFormatScore"] = json!(false);
    let r = api(&app.url(""), &app.key, "PUT", "/api/v3/delayprofile/1", Some(&p.to_string()));
    assert_eq!(r.status / 100, 2, "{}: the delay profile: {} {:.300}", app.name, r.status, r.body);
}

pub(crate) fn entries(app: &Arr) -> Vec<Value> {
    api(&app.url(""), &app.key, "GET", "/api/v3/indexer", None).json().as_array().expect("indexer list").iter().map(recorded::entry).collect()
}

/// The manager's indexer id of an entry at Prowlarr's (later dredgr's) address.
pub(crate) fn indexer_of(e: &Value) -> Option<u64> {
    feed_of(e).strip_prefix(&format!("{PROWLARR_URL}/"))?.strip_suffix('/')?.parse().ok()
}

/// What an indexer of the rehearsal is, as far as its grabs go.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The bench JSON site (`dredgrbenchjson`): the file at `download/{id}.torrent`.
    Json,
    /// The bench HTML site (`dredgrbenchhtml`, `dredgrbenchlogin`): `download.php?id={id}`.
    Html,
    /// `dredgrbenchdl`: the download block's `before` POST, the details page, the file it links.
    Dl,
    /// The native PassThePopcorn tracker on the mock's PTP site, at a host of its own.
    Ptp,
    /// Generic Torznab and Newznab: the item's `dl/{n}.torrent` or `.nzb`.
    Generic,
}

/// One indexer of the rehearsal: its id in both managers, its site, and the requests a grab
/// makes there.
pub(crate) struct Indexer {
    pub id: u64,
    pub site: String,
    pub url: String,
    pub kind: Kind,
    pub newznab: bool,
    /// The mock proxy every request to the site goes through (its address).
    pub via: Option<&'static str>,
    /// Headers that get past the site's login, to fetch a file to compare.
    pub pass: Vec<(&'static str, &'static str)>,
}

impl Indexer {
    fn generic(id: u64, site: &str, url: String, newznab: bool, via: Option<&'static str>) -> Self {
        Self { id, site: site.into(), url, kind: Kind::Generic, newznab, via, pass: Vec::new() }
    }

    /// `http://host:port` and the path of the site's pages under it (`/site/<name>/`, `/`).
    fn origin_and_root(&self) -> (&str, &str) {
        let at = self.url.match_indices('/').nth(2).map_or(self.url.len(), |(i, _)| i);
        self.url.split_at(at)
    }

    /// The Generic site's item of a release, by title.
    fn item(&self, release: &Value) -> Option<u32> {
        let title = release["title"].as_str()?;
        items(&self.site).iter().find(|i| i.title == title).map(|i| i.n)
    }

    /// The site's requests a grab of `release` makes, in order: method and URI as the mock logs
    /// them (a URI may go on with `&` and more of its query: PTP's keys).
    fn grab_requests(&self, release: &Value) -> Option<Vec<(&'static str, String)>> {
        let root = self.origin_and_root().1;
        let id = || release["infoUrl"].as_str().and_then(release_id);
        Some(match self.kind {
            Kind::Json => vec![("GET", format!("{root}download/{}.torrent", id()?))],
            Kind::Html => vec![("GET", format!("{root}download.php?id={}", id()?))],
            Kind::Dl => {
                let id = id()?;
                vec![("POST", format!("{root}thanks.php")), ("GET", format!("{root}details.php?id={id}")), ("GET", format!("{root}download/{id}.torrent"))]
            }
            Kind::Ptp => {
                let info = release["infoUrl"].as_str()?;
                let id: u64 = info.rsplit_once("torrentid=")?.1.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()?;
                vec![("GET", format!("{root}torrents.php?action=download&id={id}"))]
            }
            Kind::Generic => vec![("GET", format!("{root}{}", file_path(self.item(release)?, self.newznab)))],
        })
    }

    /// The file the site serves for `release` at `uri`: made here for the Generic sites (one may
    /// be behind a bot check), else fetched from the mock with [`Indexer::pass`].
    fn site_file(&self, uri: &str, release: &Value) -> Vec<u8> {
        if self.kind == Kind::Generic {
            let n = self.item(release).expect("the release's item");
            return if self.newznab { nzb(&self.site, n).into_bytes() } else { torrent(&self.site, n).into_bytes() };
        }
        let url = format!("{}{uri}", self.origin_and_root().0);
        let (r, bytes) = http::request_bytes("GET", &url, &self.pass, None, 10).unwrap_or_else(|e| panic!("the site's file {url}: {e}"));
        assert_eq!(r.status, 200, "the site's file {url}");
        bytes
    }
}

/// The app's search ("episodeId=2" or "movieId=1") and its target, as `arr::grabs` asks it.
fn target(app: &Arr) -> (&'static str, u64) {
    if app.name == "sonarr" { ("episodeId", 2) } else { ("movieId", 1) }
}

/// What one manager's turn with one app came to, per entry: its test, whether the RSS sync asked
/// its feed, the releases the interactive search found through it, the grab.
pub(crate) fn use_app(app: &Arr, manager: &str, indexers: &[Indexer], list: &[Value], folders: &(PathBuf, PathBuf), findings: &mut Vec<String>) -> Value {
    let label = format!("{} through {manager}", app.name);
    let mut per_entry = serde_json::Map::new();
    // The app's test of every entry.
    let r = api(&app.url(""), &app.key, "POST", "/api/v3/indexer/testall", None);
    let tests = r.json();
    let tests = tests.as_array().cloned().unwrap_or_else(|| panic!("{label}: testall {} {}", r.status, r.body));
    for t in tests.iter().filter(|t| t["isValid"] != true) {
        findings.push(format!("{label}: entry {} fails its test: {}", t["id"], t["validationFailures"]));
    }
    std::thread::sleep(Duration::from_millis(2100));
    // An RSS sync.
    let sync = rss_sync(app);
    eprintln!("  {label}: {} entries tested; RSS sync {} in {:.1} s, {:?} reports", tests.len(), sync.status, sync.took.as_secs_f64(), sync.found);
    if sync.status != "completed" || !sync.found.is_some_and(|f| f > 0) {
        findings.push(format!("{label}: RSS sync {}, {:?} reports", sync.status, sync.found));
    }
    // The interactive search, then a grab through every entry that searches interactively.
    std::thread::sleep(Duration::from_millis(2100));
    let (what, query) = target(app);
    let r = http::request("GET", &app.url(&format!("/api/v3/release?{what}={query}")), &[("X-Api-Key", &app.key)], None, 120).expect("the app's search");
    assert_eq!(r.status, 200, "{label}: search {} {:.300}", r.status, r.body);
    let releases = r.json().as_array().cloned().unwrap_or_default();
    for e in list {
        let id = e["id"].as_u64().expect("entry id");
        let ix = indexer_of(e).and_then(|i| indexers.iter().find(|x| x.id == i)).unwrap_or_else(|| panic!("{label}: entry {id} is not at an indexer of the run"));
        let tested = tests.iter().find(|t| t["id"] == id).is_some_and(|t| t["isValid"] == true);
        let rss_asked = e["enableRss"] != true || sync.requests.iter().any(|r| r.starts_with(&feed_of(e)));
        if !rss_asked {
            findings.push(format!("{label}: the RSS sync did not ask {} ({})", e["name"], feed_of(e)));
        }
        let mut found: Vec<String> = releases.iter().filter(|r| r["indexerId"].as_u64() == Some(id)).filter_map(|r| r["title"].as_str().map(str::to_string)).collect();
        found.sort();
        let mut grab = Value::Null;
        if e["enableInteractiveSearch"] == true {
            grab = grab_through(app, id, ix, &releases, folders, &label);
            if grab["ok"] != true {
                findings.push(format!("{label}: the grab through {} failed: {}", e["name"], grab["problems"]));
            }
        }
        per_entry.insert(id.to_string(), json!({"name": e["name"], "indexer": ix.id, "tested": tested, "rssAsked": rss_asked, "found": found, "grab": grab}));
    }
    findings.extend(arr::indexer_failures(app).into_iter().map(|f| format!("{label}: {f}")));
    json!({"rss": {"status": sync.status, "found": sync.found, "requests": sync.requests}, "entries": per_entry})
}

/// The files in the two blackhole folders.
pub(crate) fn files_in(folders: &(PathBuf, PathBuf)) -> Vec<PathBuf> {
    [&folders.0, &folders.1].iter().flat_map(|d| std::fs::read_dir(d).expect("blackhole folder").map(|e| e.expect("entry").path())).collect()
}

pub(crate) fn empty(folders: &(PathBuf, PathBuf)) {
    for f in files_in(folders) {
        std::fs::remove_file(f).expect("empty the blackhole folder");
    }
}

/// A grab through the app's entry `entry` of the release it found there first by title (Sonarr:
/// of the searched episode), for the searched episode or movie; checked: the app's answer, the
/// requests at the mock (the release's own site, through the indexer's proxy if any, each as
/// [`Indexer::grab_requests`] says), one file in the blackhole folders equal to the site's.
fn grab_through(app: &Arr, entry: u64, ix: &Indexer, releases: &[Value], folders: &(PathBuf, PathBuf), label: &str) -> Value {
    let (what, query) = target(app);
    let pick = releases
        .iter()
        .filter(|r| r["indexerId"].as_u64() == Some(entry))
        .filter(|r| app.name != "sonarr" || r["title"].as_str().is_some_and(|t| t.starts_with("Mock.Release.0002.S01E02.")))
        .min_by_key(|r| r["title"].as_str().unwrap_or("").to_string());
    let Some(pick) = pick else {
        return json!({"ok": false, "problems": [format!("no release to grab through entry {entry}")]});
    };
    let title = pick["title"].as_str().unwrap_or("").to_string();
    let Some(due) = ix.grab_requests(pick) else {
        return json!({"ok": false, "title": title, "problems": ["the release's file is not known"]});
    };
    empty(folders);
    std::thread::sleep(Duration::from_millis(2100));
    let mark = log_mark();
    let r = api(&app.url(""), &app.key, "POST", "/api/v3/release", Some(&json!({"guid": pick["guid"], "indexerId": entry, what: query}).to_string()));
    // Prowlarr's proxy health checks ask the ping site now and then: not the grab's.
    let mut hits: Vec<Value> = mock_log_since(mark).into_iter().filter(|e| e["site"] != "ping").collect();
    // An HTTP proxy is asked for the whole URL: the mock logs it so.
    for e in &mut hits {
        if let Some(path) = e["uri"].as_str().and_then(|u| u.split_once("://")).and_then(|(_, rest)| rest.find('/').map(|i| rest[i..].to_string())) {
            e["uri"] = json!(path);
        }
    }
    // Prowlarr asks a download block's file twice, once to check it is bencode (EXPLAINED
    // `download-block-requests`): the repeat is let pass and left out of the comparison.
    if ix.kind == Kind::Dl && hits.len() == due.len() + 1 && hits[hits.len() - 1]["uri"] == hits[hits.len() - 2]["uri"] {
        hits.pop();
    }
    let shown: Vec<String> = hits
        .iter()
        .map(|e| {
            let via = e["via"].as_str().map(|v| format!(" via {v}")).unwrap_or_default();
            format!("{} {} {} -> {}{via}", e["site"].as_str().unwrap_or("?"), e["method"].as_str().unwrap_or("?"), e["uri"].as_str().unwrap_or("?"), e["status"])
        })
        .collect();
    let mut problems = Vec::new();
    if r.status != 200 {
        problems.push(format!("the app answered {} {:.300}", r.status, r.body));
    }
    let as_due = hits.len() == due.len()
        && hits.iter().zip(&due).all(|(e, (method, want))| {
            let uri = e["uri"].as_str().unwrap_or("");
            e["site"] == ix.site.as_str() && e["method"] == *method && (uri == want || uri.starts_with(&format!("{want}&"))) && e["status"] == 200 && e["via"].as_str() == ix.via
        });
    if !as_due {
        let via = ix.via.map(|v| format!(" via {v}")).unwrap_or_default();
        problems.push(format!("the mock saw {shown:?}, due {:?}", due.iter().map(|(m, u)| format!("{} {m} {u} -> 200{via}", ix.site)).collect::<Vec<_>>()));
    }
    let files = files_in(folders);
    let file = match files.as_slice() {
        [f] => {
            let bytes = std::fs::read(f).expect("grabbed file");
            let want = hits.last().and_then(|e| e["uri"].as_str()).filter(|_| as_due).map(|uri| ix.site_file(uri, pick));
            if want.as_ref().is_some_and(|w| *w != bytes) {
                problems.push(format!("the file ({} bytes) is not the site's", bytes.len()));
            }
            json!(f.file_name().unwrap_or_default().to_string_lossy())
        }
        _ => {
            problems.push(format!("{} files in the blackhole folders, due 1", files.len()));
            Value::Null
        }
    };
    eprintln!("    {label}: grab {title} through entry {entry}: {} {}", r.status, if problems.is_empty() { "ok".to_string() } else { problems.join("; ") });
    json!({"ok": problems.is_empty(), "title": title, "file": file, "site": shown, "problems": problems})
}

/// Every download link at Prowlarr's address the app holds, from its database: (where, link).
/// Grab history, releases waiting in a delay profile, each indexer's last RSS release.
pub(crate) fn held_links(app: &Arr) -> Vec<(String, String)> {
    use dredgr_server::store::rusqlite::{Connection, OpenFlags};
    let db = Connection::open_with_flags(app.data.join(format!("{}.db", app.name)), OpenFlags::SQLITE_OPEN_READ_ONLY).expect("the app's database");
    let mut out = Vec::new();
    for (table, column) in [("History", "Data"), ("PendingReleases", "Release"), ("IndexerStatus", "LastRssSyncReleaseInfo")] {
        let mut q = db.prepare(&format!("SELECT {column} FROM {table} WHERE {column} IS NOT NULL")).unwrap_or_else(|e| panic!("{} {table}.{column}: {e}", app.name));
        let rows: Vec<String> = q.query_map([], |r| r.get::<_, String>(0)).expect("rows").collect::<Result<_, _>>().expect("row");
        for text in rows {
            let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            let mut links = Vec::new();
            strings(&v, &mut links);
            for l in links.into_iter().filter(|l| l.starts_with(&format!("{PROWLARR_URL}/")) && l.contains("/download")) {
                if !out.iter().any(|(t, x)| t == table && *x == l) {
                    out.push((table.to_string(), l));
                }
            }
        }
    }
    out
}

fn strings(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|x| strings(x, out)),
        Value::Object(o) => o.values().for_each(|x| strings(x, out)),
        _ => {}
    }
}

/// A held link asked as the app asks it: the status, `Location`, body length and the site
/// requests it caused.
pub(crate) fn ask_link(link: &str) -> Value {
    let mark = log_mark();
    let (r, body) = http::request_bytes("GET", link, &[("Accept", "application/x-bittorrent")], None, 60).unwrap_or_else(|e| panic!("{link}: {e}"));
    let hits: Vec<String> = mock_log_since(mark)
        .iter()
        .map(|e| {
            let via = e["via"].as_str().map(|v| format!(" via {v}")).unwrap_or_default();
            format!("{} {} -> {}{via}", e["site"].as_str().unwrap_or("?"), e["uri"].as_str().unwrap_or("?"), e["status"])
        })
        .collect();
    json!({"status": r.status, "location": r.header("location"), "bytes": body.len(), "siteRequests": hits})
}

/// Whether a site request `ask_link` recorded is a bot check's rather than the grab's: an answer
/// that is a challenge (403 or 503 from the mock's check) or a page the solver's browser fetched.
/// Prowlarr's clearance and the solver's agent do not come over the switch, so dredgr's first
/// request to such a site solves the check once (EXPLAINED `solver-clearance-after-the-switch`;
/// the check itself is compared by `cargo xt compare flare`).
fn bot_check(request: &str) -> bool {
    request.contains(" -> 403") || request.contains(" -> 503") || request.contains(" via solver ")
}

/// Why dredgr's answer to a held link is not Prowlarr's (`ask_link`'s), if it is not: the same
/// status, file length and redirect, and dredgr's site requests Prowlarr's or fewer, in its
/// order (a download block's repeats left out, EXPLAINED `download-block-requests`), none only
/// where Prowlarr asked none; a bot check's requests ([`bot_check`]) aside.
pub(crate) fn served_alike(prowlarr: &Value, dredgr: &Value) -> Option<String> {
    for field in ["status", "bytes", "location"] {
        if prowlarr[field] != dredgr[field] {
            return Some(format!("{field} differs"));
        }
    }
    let list = |v: &Value| -> Vec<Value> { v["siteRequests"].as_array().map(|a| a.iter().filter(|r| !r.as_str().is_some_and(bot_check)).cloned().collect()).unwrap_or_default() };
    let (theirs, ours) = (list(prowlarr), list(dredgr));
    let mut rest = theirs.iter();
    if !ours.iter().all(|r| rest.any(|t| t == r)) {
        return Some("site requests not Prowlarr's or a part of them in order".into());
    }
    (ours.is_empty() != theirs.is_empty()).then(|| "the site asked by one and not the other".into())
}

/// How many grabs of `title` the app's history holds.
fn grabs_of(app: &Arr, title: &str) -> i64 {
    use dredgr_server::store::rusqlite::{Connection, OpenFlags};
    let db = Connection::open_with_flags(app.data.join(format!("{}.db", app.name)), OpenFlags::SQLITE_OPEN_READ_ONLY).expect("the app's database");
    db.query_row("SELECT COUNT(*) FROM History WHERE EventType = 1 AND SourceTitle = ?1", [title], |r| r.get(0)).expect("History")
}

/// The app's releases waiting in a delay profile: their titles.
fn pending(app: &Arr) -> Vec<String> {
    use dredgr_server::store::rusqlite::{Connection, OpenFlags};
    let db = Connection::open_with_flags(app.data.join(format!("{}.db", app.name)), OpenFlags::SQLITE_OPEN_READ_ONLY).expect("the app's database");
    let mut q = db.prepare("SELECT Title FROM PendingReleases").expect("PendingReleases");
    q.query_map([], |r| r.get::<_, String>(0)).expect("rows").collect::<Result<_, _>>().expect("row")
}

/// An entry's values but its key, which the apps never show.
pub(crate) fn keyless(e: &Value) -> Vec<(String, Value)> {
    values(e).into_iter().filter(|(k, _)| k != "apiKey").collect()
}

/// The two turns compared per app and entry: tests, RSS, releases found, grabs.
pub(crate) fn compare_turns(app: &str, before: &Value, after: &Value, findings: &mut Vec<String>) {
    let (b, a) = (before["entries"].as_object().expect("entries"), after["entries"].as_object().expect("entries"));
    if b.keys().ne(a.keys()) {
        findings.push(format!("{app}: entries used through Prowlarr {:?}, through dredgr {:?}", b.keys().collect::<Vec<_>>(), a.keys().collect::<Vec<_>>()));
    }
    for (id, p) in b {
        let Some(d) = a.get(id) else { continue };
        for k in ["tested", "rssAsked", "found"] {
            if p[k] != d[k] {
                findings.push(format!("{app}: entry {id} ({}): {k} through Prowlarr {} | through dredgr {}", p["name"], p[k], d[k]));
            }
        }
        for k in ["ok", "title", "site"] {
            if p["grab"][k] != d["grab"][k] {
                findings.push(format!("{app}: entry {id} ({}): grab {k} through Prowlarr {} | through dredgr {}", p["name"], p["grab"][k], d["grab"][k]));
            }
        }
    }
}

/// The newest file named `name` under `dir` (Prowlarr's backup on disk).
fn find(dir: &Path, name: &str) -> Option<PathBuf> {
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        if p.is_dir() {
            if let Some(f) = find(&p, name) {
                return Some(f);
            }
        } else if p.file_name().is_some_and(|n| n == name) {
            return Some(p);
        }
    }
    None
}

/// Prowlarr's own backup: its `Backup` command, then the zip it wrote into its data directory
/// (what a user downloads from its System > Backup page).
pub(crate) fn prowlarr_backup(key: &str, data: &Path) -> PathBuf {
    let base = rig::prowlarr_url("");
    let r = api(&base, key, "POST", "/api/v1/command", Some(&json!({"name": "Backup"}).to_string()));
    assert_eq!(r.status / 100, 2, "Prowlarr's backup command: {} {:.300}", r.status, r.body);
    let id = r.json()["id"].as_u64().expect("command id");
    let started = Instant::now();
    loop {
        let c = api(&base, key, "GET", &format!("/api/v1/command/{id}"), None).json();
        match c["status"].as_str() {
            Some("completed") => break,
            Some("failed" | "aborted" | "cancelled" | "orphaned") => panic!("Prowlarr's backup: {c}"),
            _ => {}
        }
        assert!(started.elapsed() < Duration::from_secs(60), "Prowlarr's backup did not end");
        std::thread::sleep(Duration::from_millis(100));
    }
    let list = api(&base, key, "GET", "/api/v1/system/backup", None).json();
    let newest = list.as_array().and_then(|b| b.iter().max_by_key(|b| b["id"].as_i64())).unwrap_or_else(|| panic!("no backup listed: {list}"));
    let name = newest["name"].as_str().expect("backup name");
    find(data, name).unwrap_or_else(|| panic!("{name} not under {}", data.display()))
}

pub fn run() -> bool {
    rig::ensure_contained();
    let _mock = rig::start_mock();
    let cardigann = arr::sites();
    for s in &cardigann {
        set_site(&s.name, json!({"kind": s.kind, "total": 100, "torrent_bytes": arr::GRAB_BYTES}));
    }
    let generic = recorded::generic_sites();
    let mut fresh_at = unix_now();
    let mut fresh_date = rfc822(fresh_at);
    for &g in &GENERIC {
        set_site(generic[g].name, site_config(&generic[g], &recorded::site_url(g, generic[g].name), Some(&fresh_date)));
    }
    let mut indexers: Vec<Indexer> = cardigann
        .iter()
        .map(|s| Indexer { id: s.id, site: s.name.clone(), url: s.url.clone(), kind: if s.kind == "json" { Kind::Json } else { Kind::Html }, newznab: false, via: None, pass: Vec::new() })
        .collect();
    for (n, &g) in GENERIC.iter().enumerate() {
        let site = &generic[g];
        indexers.push(Indexer::generic(n as u64 + 3, site.name, recorded::site_url(g, site.name), site.implementation == "Newznab", None));
    }
    let more = more_sites();
    let dir = rig::run_dir().join("arrswitch");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("run dir");

    let log: Log = Arc::default();
    Proxy::start("sonarr", 18989, 8989, Arc::clone(&log));
    Proxy::start("radarr", 17878, 7878, Arc::clone(&log));
    let apps = [
        crate::arr_bench::start_seeded_with("sonarr", &dir.join("sonarr"), SONARR_SQL),
        crate::arr_bench::start_seeded_with("radarr", &dir.join("radarr"), RADARR_SQL),
    ];
    let folders: Vec<(PathBuf, PathBuf)> = apps.iter().map(|a| (dir.join(format!("{}-blackhole", a.name)), dir.join(format!("{}-nzb", a.name)))).collect();
    for (a, f) in apps.iter().zip(&folders) {
        add_blackhole(a, &f.0);
        add_usenet_blackhole(a, &f.1);
        delay_torrents(a);
    }

    // Prowlarr, its indexers and the two apps, synced.
    let prowlarr = arr::start_prowlarr_with(&cardigann, &[("dredgrbenchlogin", &more[0].url), ("dredgrbenchdl", &more[1].url)]);
    eprintln!("Prowlarr {} is up", prowlarr.version);
    let pk = prowlarr.key.clone();
    let base = rig::prowlarr_url("");
    let schema = api(&base, &pk, "GET", "/api/v1/indexer/schema", None).json().as_array().cloned().expect("schema array");
    let profile = api(&base, &pk, "POST", "/api/v1/appprofile", Some(&json!({"name": "Interactive", "enableRss": false, "enableAutomaticSearch": false, "enableInteractiveSearch": true, "minimumSeeders": 7}).to_string())).json();
    let profile = profile["id"].as_u64().unwrap_or_else(|| panic!("Prowlarr's sync profile: {profile}"));
    for (n, &g) in GENERIC.iter().enumerate() {
        let site = &generic[g];
        let key = (site.implementation == "Newznab").then_some(SITE_KEY);
        let mut item = crate::compare_newznab::generic_item(&schema, site.implementation, site.name, &recorded::site_url(g, site.name), key, None);
        match site.name {
            "synctv" => {
                item["priority"] = json!(10);
                set_field(&mut item, "torrentBaseSettings.seedRatio", json!(2.5));
                set_field(&mut item, "torrentBaseSettings.seedTime", json!(60));
                set_field(&mut item, "torrentBaseSettings.packSeedTime", json!(120));
                set_field(&mut item, "torrentBaseSettings.appMinimumSeeders", json!(3));
            }
            "syncmovies" => item["appProfileId"] = json!(profile),
            _ => {}
        }
        let r = api(&base, &pk, "POST", "/api/v1/indexer?forceSave=true", Some(&item.to_string()));
        assert_eq!(r.json()["id"].as_u64(), Some(n as u64 + 3), "Prowlarr's id for {}: {} {:.300}", site.name, r.status, r.body);
    }
    add_more(&pk, &schema, &more);
    indexers.extend(more);
    let app_schema = api(&base, &pk, "GET", "/api/v1/applications/schema", None).json();
    for (a, level, port) in [(&apps[0], "fullSync", 18989), (&apps[1], "addOnly", 17878)] {
        let implementation = if a.name == "sonarr" { "Sonarr" } else { "Radarr" };
        let mut item = app_schema.as_array().and_then(|s| s.iter().find(|i| i["implementation"] == implementation)).expect("app in Prowlarr's schema").clone();
        item["name"] = json!(implementation);
        item["syncLevel"] = json!(level);
        set_field(&mut item, "prowlarrUrl", json!(PROWLARR_URL));
        set_field(&mut item, "baseUrl", json!(format!("http://127.0.0.1:{port}")));
        set_field(&mut item, "apiKey", json!(a.key));
        let r = api(&base, &pk, "POST", "/api/v1/applications", Some(&item.to_string()));
        assert_eq!(r.status, 201, "Prowlarr: adding {implementation}: {:.300}", r.body);
    }
    // Prowlarr's syncs: each app ends with an entry for each indexer whose categories it takes
    // ([`ENTRIES`]). Prowlarr may go quiet before its last sync starts: wait for the entries,
    // then for quiet.
    let started = Instant::now();
    while apps.iter().zip(ENTRIES).any(|(a, n)| entries(a).len() < n) {
        if started.elapsed() > Duration::from_secs(120) {
            for a in &apps {
                eprintln!("  {}: entries for Prowlarr's indexers {:?}", a.name, entries(a).iter().map(indexer_of).collect::<Vec<_>>());
            }
            for e in mock_log_since(0).iter().filter(|e| e["site"] == LOGIN.0) {
                eprintln!("  {} {} {} -> {} cookie {:?}", e["recv_us"], e["method"], e["uri"], e["status"], e["headers"].as_array().and_then(|h| h.iter().find(|h| h[0].as_str().is_some_and(|n| n.eq_ignore_ascii_case("cookie")))).map(|h| h[1].clone()));
            }
            panic!("Prowlarr's syncs did not make {ENTRIES:?} entries");
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    recorded::settle(&pk, &log);
    eprintln!("Prowlarr's syncs settled after {:.1} s", started.elapsed().as_secs_f64());
    let synced: Vec<Vec<Value>> = apps.iter().map(entries).collect();
    for (a, e) in apps.iter().zip(&synced) {
        eprintln!("  {}: entries for Prowlarr's indexers {:?}", a.name, e.iter().map(indexer_of).collect::<Vec<_>>());
    }

    // The apps use Prowlarr: test, RSS (the fresh releases, published now, wait in the delay
    // profile), search, grab.
    fresh_at = unix_now();
    fresh_date = rfc822(fresh_at);
    for &g in GENERIC.iter().filter(|&&g| FRESH.iter().any(|f| f.0 == generic[g].name)) {
        set_site(generic[g].name, site_config(&generic[g], &recorded::site_url(g, generic[g].name), Some(&fresh_date)));
    }
    let mut findings = Vec::new();
    let mut through_prowlarr = Vec::new();
    for (n, a) in apps.iter().enumerate() {
        through_prowlarr.push(use_app(a, "Prowlarr", &indexers, &synced[n], &folders[n], &mut findings));
        let mut waiting = pending(a);
        waiting.sort();
        let mut fresh: Vec<&str> = FRESH.iter().filter(|f| f.2 == a.name).map(|f| f.3).collect();
        fresh.sort();
        eprintln!("  {}: releases waiting in the delay profile: {waiting:?}", a.name);
        assert_eq!(waiting, fresh, "{}: the fresh releases must wait in the delay profile for this check", a.name);
    }
    // The links the apps hold, asked through Prowlarr while it still runs.
    let mut held: Vec<Vec<Value>> = Vec::new();
    for a in &apps {
        let links = held_links(a);
        let sources: Vec<&str> = links.iter().map(|(t, _)| t.as_str()).collect();
        for t in ["History", "PendingReleases", "IndexerStatus"] {
            assert!(sources.contains(&t), "{}: no Prowlarr link held in {t}: the check needs one", a.name);
        }
        held.push(
            links
                .into_iter()
                .map(|(t, l)| {
                    std::thread::sleep(Duration::from_millis(2100));
                    json!({"in": t, "link": l.replace(&pk, "{APIKEY}"), "prowlarr": ask_link(&l), "url": l})
                })
                .collect(),
        );
    }
    let (backup, before) = (prowlarr_backup(&pk, &rig::run_dir().join("arr/prowlarr")), apps.iter().map(entries).collect::<Vec<_>>());
    drop(prowlarr);
    eprintln!("Prowlarr made its backup ({}) and stopped", backup.display());

    // `dredgr import` and dredgr on Prowlarr's address, without a key of its own.
    let config = json!({"listen": format!("127.0.0.1:{}", rig::PROWLARR_PORT), "data_dir": dir.join("dredgr"), "definitions_url": "", "definitions": [rig::root().join("rig/defs")]});
    let config_path = dir.join("dredgr.json");
    std::fs::write(&config_path, config.to_string()).expect("dredgr config");
    let bin = rig::dredgr_bin();
    let out = std::process::Command::new(&bin).arg("import").arg(&backup).arg("--config").arg(&config_path).output().expect("dredgr import");
    let report = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    eprintln!("dredgr import:\n{report}");
    assert!(out.status.success(), "dredgr import failed");
    let mut sut = rig::start_dredgr_at(&bin, &config_path, "arr-switch-dredgr.log");
    sut.key = pk.clone();
    eprintln!("dredgr {} is up on Prowlarr's address ({})", sut.version, bin.display());

    // The held links through dredgr, served with Prowlarr's imported key as Prowlarr served them
    // (D-290); the release waiting in the delay profile is asked last by the app, not here.
    for (a, links) in apps.iter().zip(held.iter_mut()) {
        for l in links.iter_mut() {
            let url = l["url"].as_str().expect("url").to_string();
            let answer = ask_link(&url);
            if let Some(why) = served_alike(&l["prowlarr"], &answer) {
                findings.push(format!("{}: the held link in {} answers {answer} at dredgr, Prowlarr's {}: {why}", a.name, l["in"], l["prowlarr"]));
            }
            l["dredgr"] = answer;
            l.as_object_mut().expect("link").remove("url");
        }
    }

    // The releases in the delay profile, their delay over, grabbed at the next RSS sync through
    // their held links, the sites no longer listing them: the files are still there, so dredgr
    // serves them (a torrent fetched by dredgr, an nzb the app fetches after dredgr's redirect),
    // nothing counted against an indexer.
    let ready = fresh_at + DELAY_MIN * 60 + 5;
    let wait = ready.saturating_sub(unix_now());
    eprintln!("waiting {wait} s for the delay profile's minute");
    std::thread::sleep(Duration::from_secs(wait));
    let fresh_sites = |listed: bool| {
        for &g in GENERIC.iter().filter(|&&g| FRESH.iter().any(|f| f.0 == generic[g].name)) {
            set_site(generic[g].name, site_config(&generic[g], &recorded::site_url(g, generic[g].name), listed.then_some(fresh_date.as_str())));
        }
    };
    fresh_sites(false);
    let site_files = |mark: u64| -> Vec<String> { mock_log_since(mark).iter().filter_map(|e| e["uri"].as_str()).filter(|u| u.contains("/dl/")).map(str::to_string).collect() };
    let mut delayed = Vec::new();
    for (n, a) in apps.iter().enumerate() {
        empty(&folders[n]);
        let from = arr::app_log_len(a);
        let mark = log_mark();
        let sync = rss_sync(a);
        let hits = site_files(mark);
        let log = arr::app_log(a, from);
        let (files, waiting, failures) = (files_in(&folders[n]).len(), pending(a), arr::indexer_failures(a));
        let due = FRESH.iter().filter(|f| f.2 == a.name).count();
        if files != due || !waiting.is_empty() || !failures.is_empty() {
            findings.push(format!("{}: the held releases: {files} files (due {due}), site file requests {hits:?}, still waiting {waiting:?}, indexer failures {failures:?}", a.name));
        }
        let contents: Vec<Vec<u8>> = files_in(&folders[n]).iter().map(|f| std::fs::read(f).expect("grabbed file")).collect();
        let mut each = Vec::new();
        for (site, item, _, title) in FRESH.iter().filter(|f| f.2 == a.name) {
            let lines: Vec<String> = log.lines().filter(|l| l.contains(title) && (l.contains("|Warn|") || l.contains("|Error|") || l.contains("|Info|"))).map(|l| l.chars().take(240).collect()).collect();
            let gone = lines.iter().any(|l| l.contains("no longer"));
            let grabbed = grabs_of(a, title);
            let newznab = *site == "syncnzb";
            let want = if newznab { nzb(site, *item).into_bytes() } else { torrent(site, *item).into_bytes() };
            let path = format!("/site/{site}/{}", file_path(*item, newznab));
            let (got, asked) = (contents.contains(&want), hits.iter().filter(|h| **h == path).count());
            eprintln!("  {}: {title} held at the RSS sync ({}): file {got}, site asked {asked} times, dropped as gone {gone}, recorded as grabbed {grabbed}", a.name, sync.status);
            if gone || grabbed != 1 || !got || asked != 1 {
                findings.push(format!("{}: {title} held: file {got}, site asked {asked} times, dropped as gone {gone}, recorded as grabbed {grabbed}, due the file, one request, one grab: {lines:?}", a.name));
            }
            each.push(json!({"title": title, "file": got, "siteRequests": asked, "droppedAsGone": gone, "recordedAsGrabbed": grabbed, "log": lines}));
        }
        delayed.push(json!({"app": a.name, "rss": sync.status, "files": files, "siteFileRequests": hits, "waiting": waiting, "failures": failures, "releases": each}));
    }
    // The sites list them again: grabbed already through the held links, the next RSS sync
    // grabs none of them again.
    fresh_sites(true);
    for (n, a) in apps.iter().enumerate() {
        empty(&folders[n]);
        std::thread::sleep(Duration::from_millis(2100));
        let mark = log_mark();
        let sync = rss_sync(a);
        let hits = site_files(mark);
        let files: Vec<Vec<u8>> = files_in(&folders[n]).iter().map(|f| std::fs::read(f).expect("grabbed file")).collect();
        let mut again = Vec::new();
        for (k, (site, item, _, title)) in FRESH.iter().filter(|f| f.2 == a.name).enumerate() {
            let newznab = *site == "syncnzb";
            let want = if newznab { nzb(site, *item).into_bytes() } else { torrent(site, *item).into_bytes() };
            let path = format!("/site/{site}/{}", file_path(*item, newznab));
            let (got, asked) = (files.contains(&want), hits.iter().filter(|h| **h == path).count());
            eprintln!("  {}: {title} at the next RSS sync ({}): grabbed {got}, site asked {asked} times", a.name, sync.status);
            let due = delayed[n]["releases"][k]["recordedAsGrabbed"] == 0;
            if due && (!got || asked != 1) {
                findings.push(format!("{}: {title} not grabbed through dredgr at the RSS sync: file {got}, {asked} site requests ({hits:?})", a.name));
            }
            if !due && (got || asked != 0) {
                findings.push(format!("{}: {title} grabbed again at the RSS sync: file {got}, {asked} site requests ({hits:?})", a.name));
            }
            again.push(json!({"title": title, "grabbed": got, "siteRequests": asked, "due": due}));
        }
        delayed[n]["listedAgain"] = json!(again);
    }

    // dredgr's first sync: nothing to write.
    let from = log.lock().expect("log").len();
    let listed = call(&pk, "GET", "/apps", None).1;
    for a in listed.as_array().expect("apps") {
        let (status, answer) = call(&pk, "POST", &format!("/apps/{}/sync", a["id"]), None);
        assert_eq!(status, 200, "dredgr's sync of {}: {answer}", a["name"]);
    }
    let took = settle(&pk, &log);
    eprintln!("dredgr's first syncs settled after {:.1} s", took.as_secs_f64());
    let sent: Vec<Value> = log.lock().expect("log")[from..].to_vec();
    for r in sent.iter().filter(|r| r["method"] != "GET" && r["path"] != "/api/v3/indexer/test") {
        findings.push(format!("dredgr's first sync sent {} {} {}", r["app"], r["method"], r["path"]));
    }
    let after: Vec<Vec<Value>> = apps.iter().map(entries).collect();
    for (n, a) in apps.iter().enumerate() {
        let ids = |v: &[Value]| v.iter().map(|e| (e["id"].clone(), e["name"].clone(), keyless(e))).collect::<Vec<_>>();
        if ids(&before[n]) != ids(&after[n]) {
            findings.push(format!("{}: the entries changed over the switch: {:?} to {:?}", a.name, ids(&before[n]), ids(&after[n])));
        }
    }

    // The apps use dredgr as they used Prowlarr.
    let mut through_dredgr = Vec::new();
    for (n, a) in apps.iter().enumerate() {
        let turn = use_app(a, "dredgr", &indexers, &after[n], &folders[n], &mut findings);
        compare_turns(a.name, &through_prowlarr[n], &turn, &mut findings);
        through_dredgr.push(turn);
    }
    drop(sut);

    let record = json!({
        "import": report,
        "entries": {"sonarr": before[0], "radarr": before[1]},
        "throughProwlarr": {"sonarr": through_prowlarr[0], "radarr": through_prowlarr[1]},
        "heldLinks": {"sonarr": held[0], "radarr": held[1]},
        "delayed": delayed,
        "firstSync": sent,
        "throughDredgr": {"sonarr": through_dredgr[0], "radarr": through_dredgr[1]},
        "findings": findings,
    });
    let path = rig::run_dir().join("arr-switch.json");
    std::fs::write(&path, serde_json::to_string_pretty(&record).expect("json").replace(&pk, "{APIKEY}")).expect("write the record");
    for f in &findings {
        eprintln!("DIFFERENT: {f}");
    }
    let ok = findings.is_empty();
    eprintln!(
        "\n{}; the run's record: {}",
        if ok { "the switch works: the apps use dredgr as they used Prowlarr; the links they held from Prowlarr are served as Prowlarr served them, the releases waiting on them grabbed" } else { "the switch FAILED (see above)" },
        path.display()
    );
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_links_served_alike() {
        let at = |status: u16, bytes: u64, requests: &[&str]| json!({"status": status, "location": null, "bytes": bytes, "siteRequests": requests});
        let prowlarr = at(200, 51200, &["accdl /thanks.php -> 200", "accdl /details.php?id=1 -> 200", "accdl /1.torrent -> 200", "accdl /1.torrent -> 200"]);
        assert_eq!(served_alike(&prowlarr, &prowlarr), None);
        assert_eq!(served_alike(&prowlarr, &at(200, 51200, &["accdl /thanks.php -> 200", "accdl /details.php?id=1 -> 200", "accdl /1.torrent -> 200"])), None, "repeats left out");
        assert!(served_alike(&prowlarr, &at(200, 51200, &["accdl /1.torrent -> 200", "accdl /thanks.php -> 200"])).is_some(), "out of order");
        assert!(served_alike(&prowlarr, &at(200, 51200, &["accdl /other -> 200"])).is_some());
        assert!(served_alike(&prowlarr, &at(200, 51200, &["accdl /thanks.php -> 200", "accdl /details.php?id=1 -> 500", "accdl /1.torrent -> 200"])).is_some(), "another status");
        // The bot check solved on the first request after the switch: the grab's request alike.
        let flare = at(200, 140, &["accflare /dl/1.torrent -> 200"]);
        let solved = at(200, 140, &["accflare /dl/1.torrent -> 403", "accflare /dl/1.torrent -> 403 via solver 127.0.22.50", "accflare /dl/1.torrent -> 200 via solver 127.0.22.50", "accflare /dl/1.torrent -> 200"]);
        assert_eq!(served_alike(&flare, &solved), None);
        assert!(served_alike(&flare, &at(200, 140, &["accflare /dl/1.torrent -> 403"])).is_some(), "only the check: the grab not asked");
        assert!(served_alike(&prowlarr, &at(200, 51200, &[])).is_some(), "not asked");
        assert!(served_alike(&prowlarr, &at(404, 0, &[])).is_some());
        assert!(served_alike(&prowlarr, &at(200, 140, &["accdl /1.torrent"])).is_some(), "another file");
        let moved = json!({"status": 301, "location": "http://127.0.0.1:1/dl/5.nzb", "bytes": 0, "siteRequests": []});
        assert_eq!(served_alike(&moved, &moved), None);
        assert!(served_alike(&moved, &json!({"status": 301, "location": "http://127.0.0.1:1/dl/6.nzb", "bytes": 0, "siteRequests": []})).is_some());
    }

    #[test]
    fn dates_and_files() {
        assert_eq!(rfc822(1_762_768_800), "Mon, 10 Nov 2025 10:00:00 +0000");
        assert_eq!(rfc822(0), "Thu, 01 Jan 1970 00:00:00 +0000");
        let t = torrent("syncall", 3);
        assert!(t.starts_with("d8:announce27:http://127.0.0.1:1/announce4:infod"), "{t}");
        assert!(t.contains("4:name13:syncall-3.mkv12:piece lengthi16384e6:pieces20:syncall3syncall3sync"), "{t}");
        assert!(t.is_ascii());
    }

    /// The requests a grab makes at each kind of site, as the mock logs their URIs.
    #[test]
    fn grab_requests_per_kind() {
        let ix = |kind, url: &str| Indexer { id: 1, site: "s".into(), url: url.into(), kind, newznab: false, via: None, pass: Vec::new() };
        let path = "http://127.0.15.2:18100/site/accdl/";
        assert_eq!(ix(Kind::Dl, path).origin_and_root(), ("http://127.0.15.2:18100", "/site/accdl/"));
        let release = json!({"infoUrl": format!("{path}details.php?id=7"), "title": "x"});
        assert_eq!(
            ix(Kind::Dl, path).grab_requests(&release),
            Some(vec![("POST", "/site/accdl/thanks.php".into()), ("GET", "/site/accdl/details.php?id=7".into()), ("GET", "/site/accdl/download/7.torrent".into())])
        );
        assert_eq!(ix(Kind::Html, path).grab_requests(&release), Some(vec![("GET", "/site/accdl/download.php?id=7".into())]));
        assert_eq!(ix(Kind::Json, path).grab_requests(&json!({"infoUrl": format!("{path}details/12")})), Some(vec![("GET", "/site/accdl/download/12.torrent".into())]));
        let ptp = ix(Kind::Ptp, "http://127.0.15.3:18100/");
        assert_eq!(ptp.origin_and_root(), ("http://127.0.15.3:18100", "/"));
        let film = json!({"infoUrl": "http://127.0.15.3:18100/torrents.php?id=40000&torrentid=3"});
        assert_eq!(ptp.grab_requests(&film), Some(vec![("GET", "/torrents.php?action=download&id=3".into())]));
        assert_eq!(ptp.grab_requests(&json!({"infoUrl": "http://127.0.15.3:18100/torrents.php?id=40000"})), None);
        let generic = Indexer::generic(10, "accproxy", "http://127.0.15.4:18100/site/accproxy/".into(), false, Some(PROXY));
        assert_eq!(generic.grab_requests(&json!({"title": "Mock.Release.0002.2026.1080p.WEB-DL.x264-ACCPROXY"})), Some(vec![("GET", "/site/accproxy/dl/2.torrent".into())]));
        assert_eq!(generic.grab_requests(&json!({"title": "another"})), None);
        assert_eq!(generic.site_file("/site/accproxy/dl/2.torrent", &json!({"title": "Mock.Release.0002.2026.1080p.WEB-DL.x264-ACCPROXY"})), torrent("accproxy", 2).into_bytes());
    }
}

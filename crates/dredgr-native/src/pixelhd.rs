//! PiXELHD, an HD movie tracker, whose protocol Prowlarr 2.7.0.5723's
//! `Indexers/Definitions/PixelHD.cs` speaks (read as data, the custom-code rule); no page of the
//! site could be read without an account. Checked against Prowlarr in the mock: goldens
//! `native/pixelhd.json` and `pixelhd-clock.json` (`cargo xt compare native pixelhd`), replayed
//! by `compare_native::replay`.
//!
//! - No login: every search carries the user's browser cookie and its user agent (settings);
//!   a grab the cookie alone.
//! - Search: `GET <base>torrents.php?order_by=time&order_way=desc`, then `imdbid=<tt..>` (movie
//!   searches) and `groupname=<term>`. Movies and plain searches only; one page.
//! - Answer ([`read`]): UTF-8 pages; every `div.browsePoster` a film (its heading's text, its IMDb
//!   link), its torrents every `tr.group_torrent` holding a `torrents.php?id=` link, cells by
//!   position. Every torrent Movies and Movies/HD, free, ratio 1, 72 h.
//! - Differences: a login form instead of the results is a refused cookie and fails (EXPLAINED
//!   `pixelhd-cookie-refused`; Prowlarr: no releases); a download link rooted or absolute is
//!   read, a torrent without one left out (`pixelhd-download-link`); an IMDb link with a query
//!   or a sub-page read (`pixelhd-imdb-link`); rows Prowlarr fails on are left out
//!   (`rows-left-out`).

use std::time::Duration;

use dredgr_engine::categories::{CategoryMap, Mapping};
use dredgr_engine::css::Selector;
use dredgr_engine::date::{Clock, DateFormat};
use dredgr_engine::definition::Privacy;
use dredgr_engine::html::{DOCUMENT, Document, NodeId};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases};
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, SearchType, Step};

use crate::iptorrents::{GrabRun, MAX_REDIRECTS, cookie_header};
use crate::{Rows, Setting, SettingKind, Spec, push_pair, term};

const SETTINGS: &[Setting] = &[
    Setting {
        name: "cookie",
        label: "Cookie",
        kind: SettingKind::Password,
        help: "The site's cookie, as your browser sends it",
        required: true,
        default: "",
    },
    Setting {
        name: "userAgent",
        label: "Cookie User-Agent",
        kind: SettingKind::Text,
        help: "The user agent of the browser the cookie came from",
        required: true,
        default: "",
    },
];

pub const SPEC: Spec = Spec {
    id: "pixelhd",
    name: "PiXELHD",
    implementation: "PixelHD",
    description: "PixelHD (PxHD) is a ratioless Private Torrent Tracker for HD .MP4 MOVIES / TV",
    language: "en-US",
    links: &["https://pixelhd.me/"],
    legacy: &[],
    privacy: Privacy::Private,
    settings: SETTINGS,
    compared_with: "3.1.0.5799",
    declared: &[
        "native-force-save",
        "native-add-empty",
        "rows-left-out",
        "pixelhd-cookie-refused",
        "pixelhd-download-link",
        "pixelhd-imdb-link",
    ],
    pages: false,
    lengths: &[],
    query_limit: None,
};

/// Prowlarr's spacing between requests to the site (its default).
pub const SPACING: Duration = Duration::from_secs(2);

/// The ratio and seed time Prowlarr writes for every torrent.
const MINIMUM_RATIO: f64 = 1.0;
const MINIMUM_SEED_TIME: u64 = 259_200;

/// Every torrent's categories: Movies and Movies/HD.
const CATEGORIES: [u32; 2] = [2000, 2040];

/// What a search says of a login form instead of the results.
const REFUSED: &str = "PiXELHD answered with its login form: the cookie is not taken (expired or wrong)";

#[derive(Debug)]
pub struct PixelHd {
    pub(crate) base: String,
    cookie: String,
    agent: String,
    pub(crate) caps: Caps,
}

impl PixelHd {
    /// The cookie and agent required (Prowlarr's validator: checked by the [`Spec`]).
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> PixelHd {
        let mappings = vec![Mapping { tracker: "1".into(), standard: 2040, custom: None, desc: None, default: false }];
        let caps = Caps {
            search: Mode { params: vec!["q"] },
            movie: Mode { params: vec!["q", "imdbid"] },
            map: CategoryMap { mappings },
            ..Caps::default()
        };
        PixelHd { base, cookie: get("cookie").to_string(), agent: get("userAgent").to_string(), caps }
    }

    pub(crate) fn secrets(&self) -> Vec<&str> {
        vec![self.cookie.as_str()]
    }

    /// The search's address; none when the site is not asked (a mode the caps lack, a category
    /// it does not have).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) || !matches!(q.kind, SearchType::Search | SearchType::Movie) {
            return None;
        }
        let mut query = String::new();
        push_pair(&mut query, "order_by", "time");
        push_pair(&mut query, "order_way", "desc");
        if q.kind == SearchType::Movie
            && let Some(id) = term::imdb(q)
        {
            push_pair(&mut query, "imdbid", &id);
        }
        let words = term::sanitized(q.q.as_deref().unwrap_or(""));
        let words = words.trim();
        if !words.is_empty() {
            push_pair(&mut query, "groupname", words);
        }
        Some(format!("{}/torrents.php?{query}", self.base.trim_end_matches('/')))
    }

    pub(crate) fn search<'a>(&'a self, query: &Query, clock: Clock<'a>) -> SearchRun<'a> {
        let url = self.search_url(query);
        SearchRun {
            t: self,
            clock,
            state: if url.is_some() { State::Ask } else { State::Done },
            url,
            hops: 0,
            result: None,
            categories: query.categories.clone(),
        }
    }

    /// A torrent's file, fetched with the cookie (not the agent: observed `rows`).
    pub(crate) fn grab(&self, link: &str) -> GrabRun<'_> {
        GrabRun::with_cookie(&self.cookie, link)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

/// A PiXELHD search in progress: one request, its redirects followed with the cookie.
pub struct SearchRun<'a> {
    t: &'a PixelHd,
    clock: Clock<'a>,
    url: Option<String>,
    state: State,
    hops: u32,
    result: Option<Result<Outcome, SearchError>>,
    categories: Vec<u32>,
}

impl SearchRun<'_> {
    pub fn step(&mut self) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                let headers = vec![
                    ("Accept".into(), "text/html".into()),
                    ("Cookie".into(), cookie_header(&self.t.cookie)),
                    ("User-Agent".into(), self.t.agent.clone()),
                ];
                Step::Request(Request {
                    method: Method::Get,
                    url: self.url.clone().unwrap_or_default(),
                    headers,
                    body: None,
                })
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait => panic!("PiXELHD: stepped while an answer is owed"),
        }
    }

    pub fn feed(&mut self, resp: Response) {
        assert_eq!(self.state, State::Wait, "PiXELHD: an answer nobody asked for");
        self.state = State::Done;
        if let (300..=399, Some(location)) =
            (resp.status, resp.header("location").map(str::trim).filter(|l| !l.is_empty()))
            && self.hops < MAX_REDIRECTS
        {
            self.hops += 1;
            self.url = Some(dredgr_engine::release::resolve_url(self.url.as_deref().unwrap_or(""), location));
            self.state = State::Ask;
            return;
        }
        self.result = Some(match resp.status {
            200 => read(self.t, &String::from_utf8_lossy(&resp.body), &self.clock, &self.categories),
            s => Err(SearchError::Status(s)),
        });
    }

    pub fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

/// .NET's `string.Trim()`: white space as .NET has it, both ends.
fn net_trim(s: &str) -> &str {
    s.trim_matches(char::is_whitespace)
}

struct Selectors {
    poster: Selector,
    head: Selector,
    imdb: Selector,
    rows: Selector,
    details: Selector,
    download: Selector,
    time: Selector,
    cell: [Selector; 8],
    password: Selector,
}

fn selectors() -> &'static Selectors {
    static S: std::sync::OnceLock<Selectors> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let s = |t: &str| Selector::new(t).expect("PiXELHD's selectors compile");
        Selectors {
            poster: s("div.browsePoster"),
            head: s("strong:has(a[title=\"View Torrent\"])"),
            imdb: s("a[href*=\"imdb.com/title/tt\"]"),
            rows: s("tr.group_torrent:has(a[href^=\"torrents.php?id=\"])"),
            details: s("a[href^=\"torrents.php?id=\"]"),
            download: s("a[href*=\"torrents.php?action=download\"]"),
            time: s("td:nth-child(3) span[class=\"time\"]"),
            cell: std::array::from_fn(|i| s(&format!("td:nth-child({})", i + 1))),
            password: s("input[type=password]"),
        }
    })
}

/// A torrent's date in its `title`: `Nov 21 2026, 18:45`, the site's wall clock.
fn date_format() -> &'static DateFormat {
    static F: std::sync::OnceLock<DateFormat> = std::sync::OnceLock::new();
    F.get_or_init(|| DateFormat::new("MMM dd yyyy, HH:mm").expect("PiXELHD's date format compiles"))
}

/// The page's releases, in the site's order.
fn read(t: &PixelHd, text: &str, clock: &Clock<'_>, requested: &[u32]) -> Result<Outcome, SearchError> {
    let doc = Document::parse(text);
    let sel = selectors();
    let posters: Vec<NodeId> = sel.poster.select_all(&doc, DOCUMENT);
    if posters.is_empty() && sel.password.select_first(&doc, DOCUMENT).is_some() {
        // A login form and no films: a refused cookie (EXPLAINED `pixelhd-cookie-refused`;
        // Prowlarr: no releases).
        return Err(SearchError::Response(REFUSED.into()));
    }
    let mut releases = Releases::default();
    let mut tally = Rows::default();
    let mut seen = std::collections::HashSet::new();
    for poster in posters {
        // The film's name: the heading's text as it is, ` ]` made `]` (its year's bracket).
        let name = sel.head.select_first(&doc, poster).map(|h| doc.text(h).replace(" ]", "]"));
        let imdb = sel.imdb.select_first(&doc, poster).and_then(|a| doc.attr(a, "href")).and_then(imdb_id);
        let rows: Vec<NodeId> = sel.rows.select_all(&doc, poster);
        releases.reserve(rows.len(), 256);
        for row in rows {
            if let Some(Some((release, peers))) =
                tally.count(torrent(t, &doc, row, name.as_deref(), imdb, clock, requested, &mut seen))?
            {
                releases.push_with_peers(&release, peers);
            }
        }
    }
    tally.end(releases)
}

/// An IMDb link's id: the digits after `imdb.com/title/tt`, up to the path's next part, its
/// query or its end (`../tt0111161/?ref_=..` and `../tt0111161/reviews` too: EXPLAINED
/// `pixelhd-imdb-link`; Prowlarr reads the path's last part alone and has none there); 0 is none.
fn imdb_id(href: &str) -> Option<u64> {
    let (_, after) = href.split_once("imdb.com/title/tt")?;
    let end = after.find(|c: char| !c.is_ascii_digit()).unwrap_or(after.len());
    let (digits, rest) = after.split_at(end);
    if digits.is_empty() || !(rest.is_empty() || rest.starts_with(['/', '?', '#'])) {
        return None;
    }
    digits.parse().ok().filter(|&n| n > 0)
}

/// A count as Prowlarr's `CoerceInt` reads it.
fn count(text: &str) -> Result<u64, SearchError> {
    dredgr_engine::release::parse_count(text).map_err(|e| SearchError::Row(e.to_string()))
}

#[allow(clippy::too_many_arguments, reason = "the film's heading and IMDb id and the search's state are lent apart")]
fn torrent(
    t: &PixelHd,
    doc: &Document,
    row: NodeId,
    name: Option<&str>,
    imdb: Option<u64>,
    clock: &Clock<'_>,
    requested: &[u32],
    seen: &mut std::collections::HashSet<String>,
) -> Result<Option<(Release, Option<u64>)>, SearchError> {
    let sel = selectors();
    let missing = |what: &str| SearchError::Row(format!("a row without its {what}"));
    let cell = |i: usize| sel.cell[i - 1].select_first(doc, row).ok_or_else(|| missing("cells"));
    let link = sel.details.select_first(doc, row).ok_or_else(|| missing("details link"))?;
    let details = format!("{}{}", t.base, doc.attr(link, "href").unwrap_or(""));
    let title_text = doc.text(link);
    let title = net_trim(&format!("{} {}", name.unwrap_or(""), net_trim(&title_text))).to_string();
    let seeders = count(&doc.text(cell(7)?))?;
    let leechers = count(net_trim(&doc.text(cell(8)?)))?;
    let size = dredgr_engine::release::parse_size(net_trim(&doc.text(cell(4)?)))
        .map_err(|e| SearchError::Row(e.to_string()))?;
    let grabs = count(&doc.text(cell(6)?))?;
    let stamp = sel
        .time
        .select_first(doc, row)
        .and_then(|s| doc.attr(s, "title"))
        .and_then(|d| date_format().parse(net_trim(d), clock).ok());
    let published = match stamp {
        Some(p) => p,
        None => {
            let ago = doc.text(cell(3)?);
            let ago = net_trim(&ago);
            dredgr_engine::date::timeago(ago, clock)
                .map_err(|_| SearchError::Row(format!("a date that cannot be read: {ago:?}")))?
        }
    };
    // The first download link, read against the site's address (a rooted or absolute one too);
    // a torrent without one is no release (EXPLAINED `pixelhd-download-link`; Prowlarr reads
    // only `torrents.php?action=download..` as written and links the site's address otherwise).
    let Some(file) = sel.download.select_first(doc, row).and_then(|a| doc.attr(a, "href")) else {
        return Ok(None);
    };
    // A torrent listed twice is one release (the first kept).
    if !seen.insert(details.clone()) {
        return Ok(None);
    }
    if !dredgr_engine::categories::wanted(&CATEGORIES, requested) {
        return Ok(None);
    }
    let release = Release {
        title,
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(dredgr_engine::release::resolve_url(&t.base, net_trim(file))),
        categories: CATEGORIES.to_vec(),
        size: Some(size),
        grabs: Some(grabs),
        seeders: Some(seeders),
        leechers: Some(leechers),
        published,
        download_volume_factor: Some(0.0),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(MINIMUM_RATIO),
        minimum_seed_time: Some(MINIMUM_SEED_TIME),
        imdb,
        ..Release::default()
    };
    Ok(Some((release, Some(seeders + leechers))))
}

#[cfg(test)]
mod tests {
    use dredgr_engine::date::{Clock, FixedZone, Timestamp};
    use dredgr_engine::search::{Query, SearchError, SearchType};

    use super::{PixelHd, REFUSED, imdb_id, read};

    const BASE: &str = "https://pixelhd.me/";
    const NOW: Timestamp = Timestamp(1_795_000_000);
    const LOCAL: FixedZone = FixedZone(3600);

    fn px() -> PixelHd {
        PixelHd::new(BASE.into(), |n| match n {
            "cookie" => "session=s-fake",
            "userAgent" => "Agent/1",
            _ => "",
        })
    }

    fn q(kind: SearchType, text: &str, imdb: &str, categories: Vec<u32>) -> Query {
        let some = |v: &str| (!v.is_empty()).then(|| v.to_string());
        Query { kind, q: some(text), imdbid: some(imdb), categories, ..Query::default() }
    }

    /// The requests as Prowlarr's (golden `native/pixelhd.json`, `modes-*`, `cats`): sorted by
    /// time, the IMDb id (movies only) before the cleaned term, no category; TV, music and books
    /// not asked, nor a category the site lacks.
    #[test]
    fn requests_are_prowlarrs() {
        let t = px();
        let at = |rest: &str| Some(format!("{BASE}torrents.php?order_by=time&order_way=desc{rest}"));
        assert_eq!(t.search_url(&q(SearchType::Search, "", "", vec![])), at(""));
        assert_eq!(
            t.search_url(&q(SearchType::Search, "  lead  and   trail  ", "", vec![])),
            at("&groupname=lead++and+++trail")
        );
        assert_eq!(t.search_url(&q(SearchType::Search, " -._ ", "", vec![])), at("&groupname=-._"));
        assert_eq!(
            t.search_url(&q(SearchType::Movie, "Some Film", "tt0111161", vec![])),
            at("&imdbid=tt0111161&groupname=Some+Film")
        );
        assert_eq!(t.search_url(&q(SearchType::Movie, "", "111161", vec![2000])), at("&imdbid=tt0111161"));
        assert_eq!(t.search_url(&q(SearchType::Movie, "Some Film", "", vec![5000, 2040])), at("&groupname=Some+Film"));
        for (kind, cats) in [
            (SearchType::Tv, vec![]),
            (SearchType::Music, vec![]),
            (SearchType::Book, vec![]),
            (SearchType::Search, vec![2045]),
            (SearchType::Search, vec![5000]),
            (SearchType::Search, vec![100_001]),
        ] {
            assert_eq!(t.search_url(&q(kind, "Some Film", "", cats.clone())), None, "{kind:?} {cats:?}");
        }
    }

    fn row(name: &str, time: &str, cells: &str) -> String {
        format!("<tr class=\"group_torrent groupid_1\"><td></td><td>{name}</td><td>{time}</td>{cells}</tr>")
    }

    fn links(id: u32, text: &str) -> String {
        format!(
            "<a href=\"torrents.php?action=download&amp;id={id}&amp;torrent_pass=p\">DL</a> <a href=\"torrents.php?id=1&amp;torrentid={id}\">{text}</a>"
        )
    }

    const CELLS: &str = "<td>8.74 GB</td><td>3</td><td>1,234</td><td> 7 </td><td>-</td>";
    const AT: &str = "<span class=\"time\" title=\"Nov 21 2026, 18:45\">1 week ago</span>";

    fn page(head: &str, imdb: &str, rows: &str) -> String {
        format!(
            "<html><body><div class=\"browsePoster\"><strong>{head}</strong><a href=\"{imdb}\">IMDb</a><table><tr class=\"group_torrent edition\"><td colspan=\"8\">Standard</td></tr>{rows}</table></div><table>{}</table></body></html>",
            row(&links(9, "Stray"), AT, CELLS)
        )
    }

    const HEAD: &str = "<a href=\"torrents.php?id=1\" title=\"View Torrent\">Some Film</a> [2020 ]";

    /// Rows as Prowlarr reads them (golden `native/pixelhd.json`, `rows` and the variants): the
    /// film's heading before the torrent's link text, its IMDb id on every torrent, the date
    /// from the `title` else the text as time ago, counts and sizes as Prowlarr's; a torrent
    /// twice once; rows Prowlarr fails on left out; a download link rooted or absolute read, a
    /// row without one left out.
    #[test]
    fn rows_are_read_as_observed() {
        let clock = Clock { now: NOW, zone: &LOCAL };
        let rows = [
            row(&links(1, " 1080p / MP4 "), AT, CELLS),
            row("<a href=\"/torrents.php?action=download&amp;id=2\">DL</a><a href=\"torrents.php?id=1&amp;torrentid=2\">720p</a>", "<span class=\"time tooltip\" title=\"Nov 21 2026, 18:45\">2 hours ago</span>", CELLS),
            row(&links(1, "Twice"), AT, CELLS),
            row(&links(3, "Bad Date"), "2 fortnights ago", CELLS),
            row("<a href=\"torrents.php?id=1&amp;torrentid=4\">No File</a>", AT, CELLS),
            row(&links(5, "Short"), AT, "<td>1 GB</td>"),
            row(&links(6, "Big"), AT, &CELLS.replace(" 7 ", "3000000000")),
        ]
        .concat();
        let out =
            read(&px(), &page(HEAD, "https://www.imdb.com/title/tt0111161/?ref_=x", &rows), &clock, &[]).expect("read");
        let r: Vec<_> = out.releases.iter().map(|x| x.to_owned()).collect();
        assert_eq!(
            r.iter().map(|x| x.title.as_str()).collect::<Vec<_>>(),
            ["Some Film [2020] 1080p / MP4", "Some Film [2020] 720p"]
        );
        assert_eq!(
            (r[0].published, r[0].categories.clone(), r[0].size, r[0].imdb),
            (Timestamp(1_795_283_100), vec![2000, 2040], Some(9_384_503_541), Some(111_161))
        );
        assert_eq!(
            (r[0].guid.as_deref(), r[0].download.as_deref()),
            (
                Some("https://pixelhd.me/torrents.php?id=1&torrentid=1"),
                Some("https://pixelhd.me/torrents.php?action=download&id=1&torrent_pass=p")
            )
        );
        assert_eq!((r[0].grabs, r[0].seeders, r[0].leechers), (Some(1234), Some(7), Some(0)));
        assert_eq!(
            (r[0].download_volume_factor, r[0].upload_volume_factor, r[0].minimum_ratio, r[0].minimum_seed_time),
            (Some(0.0), Some(1.0), Some(1.0), Some(259_200))
        );
        assert_eq!(
            (r[1].published, r[1].download.as_deref()),
            (Timestamp(NOW.0 - 7200), Some("https://pixelhd.me/torrents.php?action=download&id=2"))
        );
        assert_eq!(out.unread.as_ref().map(|u| u.rows), Some(3));
        assert!(read(&px(), &page(HEAD, "", &rows), &clock, &[5000]).expect("read").releases.is_empty());
        // No heading: the torrent's text alone; no IMDb link: no id.
        let bare =
            read(&px(), &page("Some Film", "https://example.test/", &row(&links(1, "1080p"), AT, CELLS)), &clock, &[])
                .expect("read");
        assert_eq!(
            (
                bare.releases.iter().next().map(|x| x.to_owned().title),
                bare.releases.iter().next().and_then(|x| x.to_owned().imdb)
            ),
            (Some("1080p".into()), None)
        );
    }

    /// IMDb ids from the film's link (golden `imdb-*`; `pixelhd-imdb-link` for a query or a
    /// sub-page).
    #[test]
    fn imdb_ids_from_links() {
        for (href, want) in [
            ("https://www.imdb.com/title/tt0111161/", Some(111_161)),
            ("https://www.imdb.com/title/tt0111161", Some(111_161)),
            ("https://m.imdb.com/title/tt12345678/", Some(12_345_678)),
            ("https://www.imdb.com/title/tt0111161/?ref_=fn", Some(111_161)),
            ("https://www.imdb.com/title/tt0111161/reviews", Some(111_161)),
            ("https://www.imdb.com/title/ttabc/", None),
            ("https://www.imdb.com/title/tt0000000/", None),
            ("https://www.imdb.com/title/tt0111161x/", None),
        ] {
            assert_eq!(imdb_id(href), want, "{href}");
        }
    }

    /// A login form instead of the results fails (EXPLAINED `pixelhd-cookie-refused`); any
    /// other page without films has no releases (observed `maintenance`, `no-results`, `json`),
    /// and a page with films and a form is read (`login-form-and-results`).
    #[test]
    fn a_login_form_is_a_refused_cookie() {
        let clock = Clock { now: NOW, zone: &LOCAL };
        let login = "<html><form action=\"login.php\" method=\"post\"><input name=\"username\"><input type=\"password\" name=\"password\"></form></html>";
        assert!(matches!(read(&px(), login, &clock, &[]), Err(SearchError::Response(m)) if m == REFUSED));
        for page in [
            "<html>Site maintenance</html>",
            "",
            "{\"status\":\"failure\"}",
            "<html><h2>Your search did not match anything.</h2></html>",
        ] {
            assert!(read(&px(), page, &clock, &[]).expect("read").releases.is_empty(), "{page}");
        }
        let both = format!("{login}{}", page(HEAD, "", &row(&links(1, "1080p"), AT, CELLS)));
        assert_eq!(read(&px(), &both, &clock, &[]).expect("read").releases.len(), 1);
    }
}

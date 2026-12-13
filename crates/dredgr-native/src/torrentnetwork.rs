//! Torrent Network (tntracker.org), a private German tracker with a small JSON API. Prowlarr has
//! no indexer for it; its protocol is the one Jackett 0.25.103's `TorrentNetwork.cs` speaks
//! (read as data, the custom-code rule), and Jackett's issues about it (#2224, #5414, #5972); no
//! API documentation could be read without an account. Checked against Jackett in the mock:
//! golden `jackett-0.25.103/native/torrentnetwork.json` (`cargo xt compare jackett
//! torrentnetwork`), replayed by `compare_jackett::replay`.
//!
//! - Login: `POST api/auth` with `{"username": .., "password": ..}` as JSON, answering
//!   `{"token": ..}`; then `POST api/curuser` with the token as the whole `Authorization` header
//!   (and the body `null`, as Jackett sends it), answering the user with its `passkey`. Both are
//!   the session. A refused login says the site's `error`.
//! - Search: `GET api/browse?orderC=4&orderD=desc&start=0&length=100[&genre=..][&search=..]
//!   &cats=<ids>` with the token and the site as referer: the term sanitized with the episode
//!   after it; the genre in the TV, movie, music and book searches (a basic search takes none:
//!   EXPLAINED `torrentnetwork-search-genre`); the mapped categories, every category of the site
//!   when none is asked. One page of 100, newest first (`orderC=4`), cut to the search's limit;
//!   no later pages. A search answered `{"error": ..}` (an old token: `no access`), 401 or 403
//!   logs in again once and asks again (EXPLAINED `torrentnetwork-relogin`: Jackett fails until
//!   the user saves the indexer again); then the site's message is the answer.
//! - Answer: `{"data": [[..], ..]}`, a torrent a list read by position: 0 category, 1 name, 2 id,
//!   3 added (Unix seconds), 5 size, 6 seeders, 7 leechers, 9 genres between commas, 10 the
//!   freeleech kind (2 nothing counts down, 1 half, else all), 11 grabs. Anything else than such
//!   an object, or an answer that is not JSON, fails. A torrent that cannot be read is left out
//!   (`rows-left-out`; Jackett fails the search), as is one of a category the site's list lacks
//!   (no category the apps could use). The freeleech-only setting keeps torrents where nothing
//!   counts down.
//! - Links: details and guid `torrent/<id>`; the file `sdownload/<id>/<passkey>`, the passkey
//!   added only when the file is fetched (a link without it is the site's 404, Jackett #2224),
//!   so no link dredgr hands out holds it and a new passkey does not break old links. The
//!   site's ratio rule as Jackett states it: minimum ratio 0.8, seed time 48 hours.

use std::time::Duration;

use dredgr_engine::date::Clock;
use dredgr_engine::login::{LoginError, Session};
use dredgr_engine::newznab::{Caps, Mode};
use dredgr_engine::release::{Release, Releases, resolve_url};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError};
use serde_json::Value;

use crate::asker::Asker;
use crate::{Rows, Setting, Spec, Tracker, TrackerRun, push_pair, term};

pub const SPEC: Spec = Spec {
    id: "torrentnetwork",
    name: "Torrent Network",
    implementation: "TorrentNetwork",
    description: "Torrent Network (TN) is a GERMAN Private site for TV / MOVIES / GENERAL",
    language: "de-DE",
    links: &["https://tntracker.org/"],
    settings: &[
        Setting::USERNAME,
        Setting::PASSWORD,
        Setting::checkbox("freeleech", "Freeleech only", "Show only torrents where nothing counts down"),
    ],
    compared_with: "0.25.103",
    declared: &["native-add-empty", "rows-left-out", "torrentnetwork-relogin", "torrentnetwork-search-genre"],
    ..Spec::DEFAULT
};

/// Least time between two requests (no limit is known; the private trackers' usual).
pub const SPACING: Duration = Duration::from_secs(2);

/// The torrents the site is asked for, the most the caps offer.
const PAGE: u32 = 100;

/// Redirects a file's link may take on the site.
const MAX_REDIRECTS: u32 = 4;

/// The session's names for the login's token and the user's passkey.
const TOKEN: &str = "token";
const PASSKEY: &str = "passkey";

/// The site's ratio rule (Jackett's).
const MINIMUM_RATIO: f64 = 0.8;
const MINIMUM_SEED_TIME: u64 = 172_800;

/// The site's categories: its id, the standard category, its name (Jackett's list).
const CATEGORIES: &[(&str, u32, &str)] = &[
    ("24", 2030, "Movies GER/SD"),
    ("18", 2040, "Movies GER/720p"),
    ("17", 2040, "Movies GER/1080p"),
    ("20", 2045, "Movies GER/2160p"),
    ("45", 2020, "Movies GER/Remux"),
    ("19", 2050, "Movies GER/BluRay"),
    ("34", 5070, "Movies GER/Anime"),
    ("36", 2060, "Movies GER/3D"),
    ("22", 2030, "Movies ENG/SD"),
    ("35", 2040, "Movies ENG/720p"),
    ("43", 2040, "Movies ENG/1080p"),
    ("48", 2045, "Movies ENG/2160p"),
    ("46", 2020, "Movies ENG/Remux"),
    ("38", 2050, "Movies ENG/BluRay"),
    ("39", 5070, "Movies ENG/Anime"),
    ("27", 5030, "Series GER/SD"),
    ("28", 5040, "Series GER/HD"),
    ("2", 5070, "Series GER/Anime"),
    ("16", 5000, "Series GER/Pack"),
    ("6", 5080, "Docu/SD"),
    ("7", 5080, "Docu/HD"),
    ("29", 5030, "Series ENG/SD"),
    ("40", 5040, "Series ENG/HD"),
    ("41", 5070, "Series ENG/Anime"),
    ("42", 5000, "Series ENG/Pack"),
    ("31", 5060, "Sport"),
    ("10", 4050, "Games/Win"),
    ("12", 1030, "Games/Wii"),
    ("13", 1180, "Games/PSX"),
    ("14", 1040, "Games/XBOX"),
    ("4", 4030, "Apps/Mac"),
    ("5", 4010, "Apps/Win"),
    ("1", 3030, "Misc/aBook"),
    ("8", 7000, "Misc/eBook"),
    ("30", 8000, "Misc/Sonstiges"),
    ("44", 3040, "Musik/Flac"),
    ("25", 3010, "Musik/MP3"),
    ("26", 3020, "Musik/Video"),
    ("32", 6000, "XXX/XXX"),
    ("33", 6000, "XXX/XXX|HD"),
];

#[derive(Debug)]
pub struct TorrentNetwork {
    pub(crate) base: String,
    username: String,
    password: String,
    freeleech: bool,
    pub(crate) caps: Caps,
}

impl TorrentNetwork {
    pub(crate) fn new<'s>(base: String, get: impl Fn(&str) -> &'s str) -> TorrentNetwork {
        let caps = Caps {
            limits: Some((PAGE, PAGE)),
            search: Mode { params: vec!["q"] },
            tv: Mode { params: vec!["q", "season", "ep", "genre"] },
            movie: Mode { params: vec!["q", "genre"] },
            music: Mode { params: vec!["q", "genre"] },
            book: Mode { params: vec!["q", "genre"] },
            map: crate::category_map(CATEGORIES),
            ..Caps::default()
        };
        TorrentNetwork {
            base,
            username: get("username").to_string(),
            password: get("password").to_string(),
            freeleech: get("freeleech") == "true",
            caps,
        }
    }

    /// The search's address; none when the site is not asked (a mode, parameter or category the
    /// caps lack).
    pub fn search_url(&self, q: &Query) -> Option<String> {
        if self.caps.answers_empty(q) {
            return None;
        }
        let mut url = format!("{}api/browse?", self.base);
        for (k, v) in [("orderC", "4"), ("orderD", "desc"), ("start", "0"), ("length", "100")] {
            push_pair(&mut url, k, v);
        }
        if let Some(genre) = q.genre.as_deref().filter(|g| !g.trim().is_empty()) {
            push_pair(&mut url, "genre", genre);
        }
        let mut words = term::sanitized(q.q.as_deref().unwrap_or("")).trim().to_string();
        if let Some(ep) = q.episode_string() {
            words.push(' ');
            words.push_str(&ep);
        }
        let words = words.trim();
        if !words.is_empty() {
            push_pair(&mut url, "search", words);
        }
        let cats = self.caps.map.tracker_categories(&q.categories);
        if cats.is_empty() {
            push_pair(&mut url, "cats", &CATEGORIES.iter().map(|c| c.0).collect::<Vec<_>>().join(","));
        } else {
            push_pair(&mut url, "cats", &cats.join(","));
        }
        Some(url)
    }

    /// The login's first request: the name and password as Newtonsoft writes them.
    fn auth_request(&self) -> Request {
        let text = |s: &str| serde_json::to_string(s).unwrap_or_default();
        let body = format!("{{\"username\":{},\"password\":{}}}", text(&self.username), text(&self.password));
        self.api(Method::Post, "auth", None, Some(body))
    }

    /// A request to the API: the token when there is one, the site as referer, a body as JSON.
    fn api(&self, method: Method, endpoint: &str, token: Option<&str>, body: Option<String>) -> Request {
        let mut headers = Vec::with_capacity(3);
        if let Some(t) = token {
            headers.push(("Authorization".to_string(), t.to_string()));
        }
        headers.push(("Referer".into(), self.base.clone()));
        if body.is_some() {
            headers.push(("Content-Type".into(), "application/json".into()));
        }
        Request { method, url: format!("{}api/{endpoint}", self.base), headers, body }
    }
}

impl Tracker for TorrentNetwork {
    caps_and_base!();
    fn search<'a>(&'a self, session: &'a mut Session, query: &'a Query, _clock: Clock<'a>) -> TrackerRun<'a> {
        // The site is asked for 100 whatever the limit: the limit cuts its answer (Jackett's).
        let limit = query.limit.filter(|&l| l > 0).map(|l| l as usize);
        let url = self.search_url(query);
        TrackerRun::code(move |asker| async move {
            let Some(url) = url else { return Ok(Outcome::default()) };
            let mut logged_in = log_in_when_due(self, &asker, session, false).await?;
            loop {
                let headers = vec![
                    ("Authorization".to_string(), get(session, TOKEN).unwrap_or("").to_string()),
                    ("Referer".into(), self.base.clone()),
                ];
                let resp = asker.ask(Request { method: Method::Get, url: url.clone(), headers, body: None }).await;
                // The site's error (an old token: `no access`), or its refusal, logs in again once.
                let error = site_error(&resp.body);
                if (error.is_some() || matches!(resp.status, 401 | 403)) && !logged_in {
                    logged_in = log_in_when_due(self, &asker, session, true).await?;
                    continue;
                }
                return match (resp.status, error) {
                    (200, Some(e)) => Err(SearchError::SiteSays(e)),
                    (200, None) => read(self, &resp.body, &query.categories, limit),
                    (s @ (401 | 403), _) => Err(SearchError::LoggedOut(s)),
                    (s, _) => Err(SearchError::Status(s)),
                };
            }
        })
    }

    /// The login when there is no passkey, then the link with the passkey after it, redirects
    /// on the site followed.
    fn grab<'a>(&'a self, session: &'a mut Session, link: &str) -> Option<TrackerRun<'a>> {
        let link = link.to_string();
        Some(TrackerRun::code(move |asker| async move {
            log_in_when_due(self, &asker, session, false).await?;
            let mut url = format!("{}/{}", link.trim_end_matches('/'), get(session, PASSKEY).unwrap_or(""));
            let mut hops = 0;
            loop {
                let headers = vec![("Referer".into(), self.base.clone())];
                let resp = asker.ask(Request { method: Method::Get, url: url.clone(), headers, body: None }).await;
                let location = resp.header("location").map(str::trim).filter(|l| !l.is_empty()).map(str::to_string);
                let grabbed = match (resp.status, location) {
                    (300..=399, Some(l)) if l.len() > 7 && l[..7].eq_ignore_ascii_case("magnet:") => Grabbed::Magnet(l),
                    (300..=399, Some(l)) if hops < MAX_REDIRECTS => {
                        hops += 1;
                        url = resolve_url(&url, &l);
                        continue;
                    }
                    (300..=399, _) => {
                        return Err(SearchError::Redirects(format!(
                            "the site redirected the file more than {MAX_REDIRECTS} times"
                        )));
                    }
                    (200..=299, _) => Grabbed::File(resp),
                    (s, _) => return Err(SearchError::Status(s)),
                };
                return Ok(crate::grabbed(grabbed));
            }
        }))
    }
}

fn get<'s>(session: &'s Session, name: &str) -> Option<&'s str> {
    session.cookies().iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str()).filter(|v| !v.is_empty())
}

/// A JSON object's text field, trimmed; none when missing, not text or blank.
fn field<'v>(v: &'v Value, k: &str) -> Option<&'v str> {
    v.get(k)?.as_str().map(str::trim).filter(|s| !s.is_empty())
}

/// What the site says went wrong: the answer's `error`, when it is a JSON object holding one.
fn site_error(body: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(body).ok()?;
    match v.get("error")? {
        Value::Null => None,
        Value::String(s) => Some(s.trim().to_string()),
        other => Some(other.to_string()),
    }
}

/// The login when `relogin` or when `session` lacks the token or the passkey, until it holds
/// both (an adopted session may not). Whether a login ran or was adopted.
async fn log_in_when_due(
    t: &TorrentNetwork,
    asker: &Asker,
    session: &mut Session,
    mut relogin: bool,
) -> Result<bool, SearchError> {
    let mut logged_in = false;
    while relogin || get(session, TOKEN).is_none() || get(session, PASSKEY).is_none() {
        asker.log_in(session, log_in(t, asker)).await?;
        logged_in = true;
        relogin = false;
    }
    Ok(logged_in)
}

/// The login: the token, then the user for the passkey. The session holding both.
async fn log_in(t: &TorrentNetwork, asker: &Asker) -> Result<Session, SearchError> {
    let refused = |why: String| SearchError::Login(LoginError::Rejected(why));
    let auth = login_answer(&asker.ask(t.auth_request()).await)?;
    let token = field(&auth, "token").ok_or_else(|| {
        refused(field(&auth, "error").map_or_else(|| "the site's login answer holds no token".into(), str::to_string))
    })?;
    let mut session = Session::new();
    session.set(TOKEN, token);
    let user = login_answer(&asker.ask(t.api(Method::Post, "curuser", Some(token), Some("null".into()))).await)?;
    let passkey = field(&user, PASSKEY).ok_or_else(|| {
        refused(
            field(&user, "error")
                .map_or_else(|| "the site's user has no passkey".into(), |e| format!("the site refused the user: {e}")),
        )
    })?;
    session.set(PASSKEY, passkey);
    Ok(session)
}

/// A login answer's JSON object; a refusal with the site's message (429 is its limit), another
/// status or an answer that is not a JSON object the login's error.
fn login_answer(resp: &Response) -> Result<Value, SearchError> {
    let json: Option<Value> = serde_json::from_slice(&resp.body).ok().filter(Value::is_object);
    match json {
        Some(v) if (200..300).contains(&resp.status) => Ok(v),
        Some(v) if (400..500).contains(&resp.status) && resp.status != 429 && field(&v, "error").is_some() => {
            Err(SearchError::Login(LoginError::Rejected(field(&v, "error").unwrap_or_default().to_string())))
        }
        _ if !(200..300).contains(&resp.status) => Err(SearchError::Login(LoginError::Status(resp.status))),
        _ => Err(SearchError::Login(LoginError::Rejected("the site's login answer is not JSON".into()))),
    }
}

/// A search's answer read: its torrents in the site's order (newest first, as asked), the first
/// `limit` of those kept.
fn read(t: &TorrentNetwork, body: &[u8], requested: &[u32], limit: Option<usize>) -> Result<Outcome, SearchError> {
    let answer: Value = serde_json::from_slice(body)
        .map_err(|e| SearchError::Response(format!("TorrentNetwork's answer is not JSON as expected: {e}")))?;
    let data = answer
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| SearchError::Response("TorrentNetwork's answer has no `data` list".into()))?;
    let mut rows = Rows::default();
    let mut releases = Releases::default();
    releases.reserve(data.len(), 256);
    for row in data {
        if let Some(Some((release, peers))) = rows.count(torrent(t, row, requested))? {
            releases.push_with_peers(&release, Some(peers));
            if limit.is_some_and(|l| releases.len() >= l) {
                break;
            }
        }
    }
    rows.end(releases)
}

/// A whole number at `i`: a number, or a text of one.
fn number(row: &[Value], i: usize) -> Result<i64, SearchError> {
    let v = row.get(i).ok_or_else(|| SearchError::Row(format!("a torrent without value {i}")))?;
    let n = match v {
        Value::Number(n) => {
            n.as_i64().or_else(|| n.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 9.0e18).map(|f| f as i64))
        }
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    };
    n.ok_or_else(|| SearchError::Row(format!("a torrent's value {i} {v} is not a whole number")))
}

/// A count at `i`: below 0 is 0.
fn count(row: &[Value], i: usize) -> Result<u64, SearchError> {
    number(row, i).map(|n| u64::try_from(n).unwrap_or(0))
}

/// A value at `i` as text: a string as it is, a number as written.
fn text(row: &[Value], i: usize) -> Option<String> {
    match row.get(i)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// One torrent: its release and peers; none when the categories asked or the freeleech setting
/// leave it out.
fn torrent(t: &TorrentNetwork, row: &Value, requested: &[u32]) -> Result<Option<(Release, u64)>, SearchError> {
    let row = row.as_array().ok_or_else(|| SearchError::Row(format!("a torrent that is not a list: {row}")))?;
    let id = number(row, 2)?;
    let title = text(row, 1)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| SearchError::Row(format!("torrent {id} has no name")))?;
    let added = number(row, 3)?;
    let published = crate::redacted::in_years(added)
        .ok_or_else(|| SearchError::Row(format!("torrent {id}'s date {added} is out of range")))?;
    let size = number(row, 5)?;
    let seeders = count(row, 6)?;
    let leechers = count(row, 7)?;
    let grabs = count(row, 11)?;
    let dvf = match number(row, 10)? {
        2 => 0.0,
        1 => 0.5,
        _ => 1.0,
    };
    if t.freeleech && dvf != 0.0 {
        return Ok(None);
    }
    let categories = text(row, 0).map(|c| t.caps.map.release_categories(c.trim())).unwrap_or_default();
    if !dredgr_engine::categories::wanted(&categories, requested) {
        return Ok(None);
    }
    let genres: Vec<&str> =
        row.get(9).and_then(Value::as_str).unwrap_or("").split(',').map(str::trim).filter(|g| !g.is_empty()).collect();
    let details = format!("{}torrent/{id}", t.base);
    let release = Release {
        title,
        guid: Some(details.clone()),
        details: Some(details),
        download: Some(format!("{}sdownload/{id}", t.base)),
        categories,
        size: Some(size),
        grabs: Some(grabs),
        seeders: Some(seeders),
        published,
        description: (!genres.is_empty()).then(|| format!("Genres: {}", genres.join(","))),
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        download_volume_factor: Some(dvf),
        upload_volume_factor: Some(1.0),
        minimum_ratio: Some(MINIMUM_RATIO),
        minimum_seed_time: Some(MINIMUM_SEED_TIME),
        ..Release::default()
    };
    Ok(Some((release, seeders.saturating_add(leechers))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dredgr_engine::date::{Timestamp, UTC};
    use dredgr_engine::search::{Run, Step};
    use serde_json::json;

    fn json(status: u16, body: &serde_json::Value) -> Response {
        Response { status, headers: Vec::new(), body: body.to_string().into_bytes() }
    }

    fn logged_in() -> Session {
        let mut s = Session::new();
        s.set(TOKEN, "tok-1");
        s.set(PASSKEY, "pk-1");
        s
    }

    fn url(step: Step) -> String {
        let Step::Request(r) = step else { panic!("done early") };
        r.url
    }

    fn done(step: Step) -> Result<Outcome, SearchError> {
        let Step::Done(d) = step else { panic!("asked instead of ending") };
        d
    }

    #[test]
    fn logins_adopted_sessions_and_grabs_the_replays_miss() {
        let t = TorrentNetwork::new("https://tn.test/".into(), |k| if k == "username" { "user" } else { "pw" });
        let q = Query::default();
        let clock = || Clock { now: Timestamp(1_800_000_000), zone: &UTC };
        for (resp, want) in [
            (json(401, &json!({"error": "denied"})), SearchError::Login(LoginError::Rejected("denied".into()))),
            (json(503, &json!({"error": "maintenance"})), SearchError::Login(LoginError::Status(503))),
        ] {
            let mut session = Session::new();
            let mut run = t.search(&mut session, &q, clock());
            url(run.step());
            run.feed(resp);
            assert_eq!(done(run.step()).unwrap_err(), want);
        }

        let mut session = Session::new();
        let mut run = t.search(&mut session, &q, clock());
        run.adopt_session(logged_in());
        url(run.step());
        run.feed(json(200, &json!({"error": "no access"})));
        assert_eq!(done(run.step()).unwrap_err(), SearchError::SiteSays("no access".into()), "no second login");

        let mut session = Session::new();
        let mut run = t.grab(&mut session, "https://tn.test/sdownload/5").unwrap();
        url(run.step());
        run.feed(json(200, &json!({"token": "tok-9"})));
        url(run.step());
        run.feed(json(200, &json!({"passkey": "pk-9"})));
        assert_eq!(url(run.step()), "https://tn.test/sdownload/5/pk-9");
        let moved =
            Response { status: 302, headers: vec![("Location".into(), "/files/5.torrent".into())], body: Vec::new() };
        run.feed(moved);
        assert_eq!(url(run.step()), "https://tn.test/files/5.torrent");
        run.feed(json(404, &json!({})));
        assert_eq!(done(run.step()).unwrap_err(), SearchError::Status(404));
    }
}

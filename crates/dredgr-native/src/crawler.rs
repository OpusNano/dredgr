//! The base of the public sites read by crawling their HTML (DonTorrent, MejorTorrent): a list
//! page (a search's or the newest torrents'), then the page of each row it keeps for the row's
//! download links, then the next list page of a search. What a row's page shows is kept for
//! the next searches ([`crate::kept`]). Members give their requests, readers, categories and
//! release names; the run, its limits and failures are the same for all.
//!
//! - A list page answered other than 2xx fails the search; a POST answered 503 is asked once
//!   more (the transport does not repeat a POST). Redirects are followed on the site with a GET,
//!   as browsers do after a POST, at most [`MAX_REDIRECTS`] for one page.
//! - A row is kept when its categories are wanted, it is a series or documentary when a season
//!   is asked, and its title holds the plan's words; each row's page is asked once per search.
//! - A row's page gone (404, 410) or failing (500), or that its member cannot read, leaves the
//!   row out (`rows-left-out`); any other status fails the search.
//! - Releases are taken in the lists' order, each link once, until the query's offset and limit
//!   are filled.

use std::collections::HashSet;
use std::sync::Arc;

use dredgr_engine::categories::wanted;
use dredgr_engine::date::{Clock, Timestamp};
use dredgr_engine::newznab::Caps;
use dredgr_engine::release::{Release, Releases, resolve_url};
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError};

use crate::asker::Asker;
use crate::kept::Kept;
use crate::mejortorrent::words;
use crate::shared::{is_page, redirect_target};
use crate::{Rows, Session, TrackerRun};

/// Redirects followed on the site for one page or grab.
pub(crate) const MAX_REDIRECTS: u32 = 4;

/// What a row is, by its category or its page's address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Movie,
    Series,
    Documentary,
    Music,
}

impl Kind {
    /// Whether the row's page lists episodes: only these rows are kept when a season is asked.
    fn episodic(self) -> bool {
        matches!(self, Kind::Series | Kind::Documentary)
    }

    /// How long a row's page is kept: a day, an hour for one listing episodes, as it gains them
    /// (the list shows the row the same way meanwhile).
    fn life(self) -> i64 {
        if self.episodic() { 3600 } else { 24 * 3600 }
    }
}

/// A list's row, its page still to be read.
#[derive(Debug)]
pub(crate) struct Row {
    pub(crate) kind: Kind,
    pub(crate) title: String,
    pub(crate) quality: String,
    pub(crate) details: String,
    /// The list's date of the row.
    pub(crate) date: Option<Timestamp>,
}

impl Row {
    /// The row as the list shows it: a page kept for it is read again when this changes.
    fn shown(&self) -> String {
        format!("{}\n{}\n{:?}", self.title, self.quality, self.date)
    }
}

/// What a row's page shows, kept between searches ([`Kept`]): the same for every search that
/// lists the row, which the row's title, quality and the query make releases of.
#[derive(Debug)]
pub(crate) enum Page {
    Movie {
        link: String,
        year: Option<String>,
        size: Option<i64>,
    },
    /// The episode rows that have a download link.
    Episodes(Vec<Episode>),
    /// A row whose page is its download ([`Crawler::pageless`]): never asked.
    Own,
}

#[derive(Debug)]
pub(crate) struct Episode {
    pub(crate) link: String,
    /// The episode's cell, as its member reads it.
    pub(crate) cell: String,
    pub(crate) date: Option<Timestamp>,
}

/// What a search asks and keeps, from its query.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Plan {
    /// The term asked of the site; none: the newest torrents.
    pub(crate) term: Option<String>,
    /// A year the term ended with.
    pub(crate) year: Option<String>,
    pub(crate) season: Option<u32>,
    pub(crate) episode: Option<u32>,
    /// The words a row's title must hold.
    pub(crate) words: Vec<String>,
}

impl Plan {
    /// What `q` asks, its term and year read from the query's by `read`; none when the site is
    /// not asked: a mode, parameter or category the caps lack, or a term of fewer than `least`
    /// characters. With `match_words`, the term's words above two characters are the plan's.
    pub(crate) fn of(
        caps: &Caps,
        match_words: bool,
        q: &Query,
        least: usize,
        read: impl FnOnce(&str) -> (String, Option<String>),
    ) -> Option<Plan> {
        if caps.answers_empty(q) {
            return None;
        }
        let raw = q.q.as_deref().unwrap_or("");
        let (term, year) = read(raw);
        if !raw.trim().is_empty() && term.chars().count() < least {
            return None;
        }
        let number = |v: &Option<String>| v.as_deref().and_then(|s| s.trim().parse::<u32>().ok()).filter(|&n| n > 0);
        let season = number(&q.season);
        let episode = season.and(number(&q.ep));
        let words =
            if match_words { words(&term).into_iter().filter(|w| w.chars().count() > 2).collect() } else { Vec::new() };
        Some(Plan { term: Some(term).filter(|t| !t.is_empty()), year, season, episode, words })
    }
}

/// Whether a search has a list page after the one read.
pub(crate) enum Next {
    /// The page links to another (and shows rows).
    Linked(bool),
    /// The page shows `items` rows of every kind; the first page states the search's `total`.
    Counted { items: u32, total: Option<u32> },
}

/// A list page read: its rows in the site's order (each read or why not), and what follows.
pub(crate) type List = (Vec<Result<Row, SearchError>>, Next);

/// A site crawled for its releases.
pub(crate) trait Crawler: crate::Tracker {
    /// The site's pages kept between searches.
    fn kept(&self) -> &Kept<Page>;
    /// The search pages asked at most.
    fn pages(&self) -> u32;
    /// The request of a list page: the search's page `page` (from 1), or the newest torrents.
    fn list_request(&self, plan: &Plan, page: u32) -> Request;
    /// A list page's rows; an error fails the search.
    fn read_list(&self, page: &str, newest: bool) -> Result<List, SearchError>;
    /// The categories of a row's releases.
    fn categories(&self, row: &Row) -> Vec<u32>;
    /// The page of a row; an error leaves the row out.
    fn read_page(&self, row: &Row, page: &str) -> Result<Page, SearchError>;
    /// The releases of a row and its page that `plan` keeps, `now` the search's time.
    fn releases_of(&self, plan: &Plan, now: Timestamp, row: &Row, page: &Page) -> Vec<Release>;
    /// A link as the site writes it (absolute, or from its root), under the site's address.
    fn link(&self, href: &str) -> String {
        resolve_url(self.base_url(), href.trim())
    }
    /// Whether a row's page is its download, its releases made with [`Page::Own`].
    fn pageless(&self, _row: &Row) -> bool {
        false
    }
}

/// A page's request, asking for HTML.
pub(crate) fn get(url: String) -> Request {
    Request { method: Method::Get, url, headers: vec![("Accept".into(), "text/html".into())], body: None }
}

/// The run of `t`'s search for `query` as `plan` asks it; none: answered empty without asking.
/// Each search page's rows are kept by [`keeps`], then read from their pages (asked one by one
/// unless kept or the row has none) until the query's limit is reached.
pub(crate) fn search<'a>(
    t: &'a dyn Crawler,
    plan: Option<Plan>,
    _: &'a mut Session,
    query: &'a Query,
    clock: Clock<'a>,
) -> TrackerRun<'a> {
    TrackerRun::code(move |asker| async move {
        let Some(plan) = plan else { return Ok(Outcome::default()) };
        let wanted = query.limit.filter(|&l| l > 0).map(|l| l as usize + query.offset.unwrap_or(0) as usize);
        let enough = |releases: &Releases| wanted.is_some_and(|n| releases.len() >= n);
        let (mut releases, mut tally) = (Releases::default(), Rows::default());
        // The rows' pages already kept this search, and the releases' links.
        let (mut seen, mut guids) = (HashSet::new(), HashSet::new());
        // The search's rows as the first page states them, and those read so far of every kind.
        let (mut total, mut read) = (None, 0u32);
        let mut page = 1;
        loop {
            let request = t.list_request(&plan, page);
            let mut asked_again = false;
            let resp = loop {
                let (resp, direct) = follow(&asker, request.clone()).await?;
                if resp.status == 503 && direct && request.method == Method::Post && !asked_again {
                    asked_again = true;
                } else {
                    break resp;
                }
            };
            if !(200..=299).contains(&resp.status) {
                return Err(SearchError::Status(resp.status));
            }
            let (list, next) = t.read_list(&String::from_utf8_lossy(&resp.body), plan.term.is_none())?;
            let more = match next {
                Next::Linked(more) => more,
                Next::Counted { items, total: stated } => {
                    if page == 1 {
                        total = stated;
                    }
                    read = read.saturating_add(items);
                    items > 0 && total.is_some_and(|n| read < n)
                }
            };
            let mut rows = Vec::new();
            // A kept row is counted when its page is read; one left out by a filter, as read.
            for row in list {
                match row {
                    Ok(row) if keeps(t, &plan, query, &row) && seen.insert(row.details.clone()) => rows.push(row),
                    Ok(_) => _ = tally.count(Ok(()))?,
                    Err(e) => _ = tally.count::<()>(Err(e))?,
                }
            }
            for row in &rows {
                if enough(&releases) {
                    break;
                }
                let kept = if t.pageless(row) {
                    Some(Arc::new(Page::Own))
                } else {
                    t.kept().get(&row.details, &row.shown(), clock.now)
                };
                let page = match kept {
                    Some(page) => Ok(page),
                    None => {
                        let (resp, _) = follow(&asker, get(row.details.clone())).await?;
                        match resp.status {
                            200..=299 => t.read_page(row, &String::from_utf8_lossy(&resp.body)).map(|page| {
                                let page = Arc::new(page);
                                t.kept().put(
                                    row.details.clone(),
                                    row.shown(),
                                    clock.now,
                                    row.kind.life(),
                                    Arc::clone(&page),
                                );
                                page
                            }),
                            404 | 410 | 500 => {
                                Err(SearchError::Row(format!("the page {} answered HTTP {}", row.details, resp.status)))
                            }
                            s => return Err(SearchError::Status(s)),
                        }
                    }
                };
                // A row's releases into the answer (each link once), or the row left out.
                for r in tally.count(page.map(|page| t.releases_of(&plan, clock.now, row, &page)))?.unwrap_or_default()
                {
                    if guids.insert(r.guid.clone().unwrap_or_default()) {
                        releases.push(&r);
                    }
                }
            }
            if enough(&releases) || !more || page >= t.pages() {
                break;
            }
            page += 1;
        }
        if let Some(n) = wanted {
            releases.truncate(n);
        }
        tally.end(releases)
    })
}

/// The answer to `request` once the site's redirects are followed, each with a GET as browsers
/// do after a POST; and whether it answers `request` itself.
async fn follow(asker: &Asker, mut request: Request) -> Result<(Response, bool), SearchError> {
    let mut hops = 0;
    loop {
        let resp = asker.ask(request.clone()).await;
        match redirect_target(&request.url, &resp) {
            None => return Ok((resp, hops == 0)),
            Some(Err(e)) => return Err(e),
            Some(Ok(_)) if hops >= MAX_REDIRECTS => {
                return Err(SearchError::Redirects(format!(
                    "the site redirected the search more than {MAX_REDIRECTS} times"
                )));
            }
            Some(Ok(url)) => (request, hops) = (get(url), hops + 1),
        }
    }
}

/// Whether a row is wanted before its page is read: its category, the season asked, the term's
/// words.
fn keeps(t: &dyn Crawler, plan: &Plan, query: &Query, row: &Row) -> bool {
    if !wanted(&t.categories(row), &query.categories) {
        return false;
    }
    if plan.season.is_some() && !row.kind.episodic() {
        return false;
    }
    if plan.term.is_none() || plan.words.is_empty() {
        return true;
    }
    let title = words(&row.title);
    plan.words.iter().all(|w| title.contains(w))
}

/// What a grab's answer at `url` gives: a magnet or file, or a failure; none: a redirect on
/// the site, `url` moved to it and `hops` counted. A web page fails the grab.
pub(crate) fn grab_answer(url: &mut String, hops: &mut u32, resp: Response) -> Option<Result<Grabbed, SearchError>> {
    if (300..=399).contains(&resp.status) {
        let Some(location) = resp.header("location").map(str::trim).filter(|l| !l.is_empty()) else {
            return Some(Err(SearchError::Status(resp.status)));
        };
        if location.len() > 7 && location[..7].eq_ignore_ascii_case("magnet:") {
            return Some(Ok(Grabbed::Magnet(location.to_string())));
        }
        if *hops >= MAX_REDIRECTS {
            return Some(Err(SearchError::Redirects(format!(
                "the site redirected the grab more than {MAX_REDIRECTS} times"
            ))));
        }
        *hops += 1;
        *url = resolve_url(url, location);
        return None;
    }
    Some(match resp.status {
        200..=299 if is_page(&resp) => Err(SearchError::NoLink("the download link answered a web page".into())),
        200..=299 => Ok(Grabbed::File(resp)),
        // The torrent is gone: this grab fails, the indexer is fine.
        404 | 410 => Err(SearchError::NoLink(format!("the download link answered HTTP {}", resp.status))),
        s => Err(SearchError::Status(s)),
    })
}

/// What a grab of the file at `url` got, redirects on the site followed ([`grab_answer`]).
pub(crate) async fn fetch(asker: &Asker, mut url: String) -> Result<Grabbed, SearchError> {
    let mut hops = 0;
    loop {
        let resp = asker.ask(Request { method: Method::Get, url: url.clone(), headers: Vec::new(), body: None }).await;
        if let Some(result) = grab_answer(&mut url, &mut hops, resp) {
            return result;
        }
    }
}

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
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError, Step};

use crate::kept::Kept;
use crate::mejortorrent::words;
use crate::shared::{is_page, redirect_target};
use crate::{Rows, Session, Steps, TrackerRun};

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
pub(crate) fn search<'a>(
    t: &'a dyn Crawler,
    plan: Option<Plan>,
    session: &'a mut Session,
    query: &'a Query,
    clock: Clock<'a>,
) -> TrackerRun<'a> {
    let (state, request) = match &plan {
        Some(p) => (State::Ask, t.list_request(p, 1)),
        None => (State::Done, get(String::new())),
    };
    let run = SearchRun {
        t,
        query,
        plan: plan.unwrap_or_default(),
        state,
        request,
        hops: 0,
        asked_again: false,
        page: 1,
        total: None,
        read: 0,
        more: false,
        rows: Vec::new(),
        next_row: 0,
        seen: HashSet::new(),
        guids: HashSet::new(),
        releases: Releases::default(),
        tally: Rows::default(),
        result: None,
        clock,
    };
    TrackerRun::no_login(run, session)
}

#[derive(Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

/// A search in progress.
pub struct SearchRun<'a> {
    t: &'a dyn Crawler,
    query: &'a Query,
    plan: Plan,
    state: State,
    request: Request,
    hops: u32,
    /// Whether the list page now asked was answered 503 once already.
    asked_again: bool,
    page: u32,
    /// The search's rows as the first page states them.
    total: Option<u32>,
    /// The search's rows read so far, of every kind.
    read: u32,
    /// Whether another search page is to be asked.
    more: bool,
    rows: Vec<Row>,
    /// The row whose page is asked or next to ask; `rows.len()`: the list page is asked.
    next_row: usize,
    /// The rows' pages already kept this search.
    seen: HashSet<String>,
    guids: HashSet<String>,
    releases: Releases,
    tally: Rows,
    result: Option<Result<Outcome, SearchError>>,
    clock: Clock<'a>,
}

impl Steps for SearchRun<'_> {
    fn step(&mut self, _: &mut Session) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                Step::Request(self.request.clone())
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait => panic!("a crawl stepped while an answer is owed"),
        }
    }

    fn feed(&mut self, _: &mut Session, resp: Response) {
        assert_eq!(self.state, State::Wait, "a crawl's answer nobody asked for");
        if let Some(to) = redirect_target(&self.request.url, &resp) {
            match to {
                Ok(_) if self.hops >= MAX_REDIRECTS => self.finish(Err(SearchError::Redirects(format!(
                    "the site redirected the search more than {MAX_REDIRECTS} times"
                )))),
                Ok(url) => {
                    self.hops += 1;
                    self.request = get(url);
                    self.state = State::Ask;
                }
                Err(e) => self.finish(Err(e)),
            }
            return;
        }
        self.hops = 0;
        if self.next_row < self.rows.len() {
            self.read_details(resp);
        } else {
            if resp.status == 503 && self.request.method == Method::Post && !self.asked_again {
                self.asked_again = true;
                self.state = State::Ask;
                return;
            }
            self.asked_again = false;
            self.read_list(resp);
        }
        if self.state == State::Wait {
            self.advance();
        }
    }

    fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

impl SearchRun<'_> {
    fn read_list(&mut self, resp: Response) {
        if !(200..=299).contains(&resp.status) {
            return self.finish(Err(SearchError::Status(resp.status)));
        }
        let page = String::from_utf8_lossy(&resp.body);
        let (rows, next) = match self.t.read_list(&page, self.plan.term.is_none()) {
            Ok(r) => r,
            Err(e) => return self.finish(Err(e)),
        };
        self.more = match next {
            Next::Linked(more) => more,
            Next::Counted { items, total } => {
                if self.page == 1 {
                    self.total = total;
                }
                self.read = self.read.saturating_add(items);
                items > 0 && self.total.is_some_and(|n| self.read < n)
            }
        };
        self.rows.clear();
        self.next_row = 0;
        // A kept row is counted when its page is read; one left out by a filter, as read.
        for read in rows {
            let counted = match read {
                Ok(row) if self.keeps(&row) && !self.seen.contains(&row.details) => {
                    self.seen.insert(row.details.clone());
                    self.rows.push(row);
                    continue;
                }
                Ok(_) => self.tally.count(Ok(())),
                Err(e) => self.tally.count::<()>(Err(e)),
            };
            if let Err(e) = counted {
                return self.finish(Err(e));
            }
        }
    }

    /// Whether a row is wanted before its page is read: its category, the season asked, the
    /// term's words.
    fn keeps(&self, row: &Row) -> bool {
        if !wanted(&self.t.categories(row), &self.query.categories) {
            return false;
        }
        if self.plan.season.is_some() && !row.kind.episodic() {
            return false;
        }
        if self.plan.term.is_none() || self.plan.words.is_empty() {
            return true;
        }
        let title = words(&row.title);
        self.plan.words.iter().all(|w| title.contains(w))
    }

    fn read_details(&mut self, resp: Response) {
        let row = &self.rows[self.next_row];
        let read = match resp.status {
            200..=299 => self.t.read_page(row, &String::from_utf8_lossy(&resp.body)).map(|page| {
                let page = Arc::new(page);
                self.t.kept().put(row.details.clone(), row.shown(), self.clock.now, row.kind.life(), Arc::clone(&page));
                self.t.releases_of(&self.plan, self.clock.now, row, &page)
            }),
            404 | 410 | 500 => Err(SearchError::Row(format!("the page {} answered HTTP {}", row.details, resp.status))),
            s => return self.finish(Err(SearchError::Status(s))),
        };
        self.next_row += 1;
        self.keep(read);
    }

    /// A row's releases into the answer (each link once), or the row left out.
    fn keep(&mut self, read: Result<Vec<Release>, SearchError>) {
        match self.tally.count(read) {
            Ok(Some(list)) => {
                for r in list {
                    if self.guids.insert(r.guid.clone().unwrap_or_default()) {
                        self.releases.push(&r);
                    }
                }
            }
            Ok(None) => {}
            Err(e) => self.finish(Err(e)),
        }
    }

    /// The next request: the page of the next row not kept, the rows before it answered from
    /// what is kept; else the next search page, else the end.
    fn advance(&mut self) {
        let wanted = self.query.limit.filter(|&l| l > 0).map(|l| l as usize + self.query.offset.unwrap_or(0) as usize);
        let enough = |run: &Self| wanted.is_some_and(|n| run.releases.len() >= n);
        while !enough(self) && self.next_row < self.rows.len() {
            let row = &self.rows[self.next_row];
            let page = if self.t.pageless(row) {
                Arc::new(Page::Own)
            } else {
                match self.t.kept().get(&row.details, &row.shown(), self.clock.now) {
                    Some(page) => page,
                    None => {
                        self.request = get(row.details.clone());
                        self.state = State::Ask;
                        return;
                    }
                }
            };
            let releases = self.t.releases_of(&self.plan, self.clock.now, row, &page);
            self.next_row += 1;
            self.keep(Ok(releases));
            if self.state == State::Done {
                return;
            }
        }
        if !enough(self) && self.more && self.page < self.t.pages() {
            self.page += 1;
            self.rows.clear();
            self.next_row = 0;
            self.request = self.t.list_request(&self.plan, self.page);
            self.state = State::Ask;
            return;
        }
        let mut releases = std::mem::take(&mut self.releases);
        if let Some(n) = wanted {
            releases.truncate(n);
        }
        let tally = std::mem::take(&mut self.tally);
        self.finish(tally.end(releases));
    }

    fn finish(&mut self, result: Result<Outcome, SearchError>) {
        self.state = State::Done;
        self.result = Some(result);
    }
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

/// A grab's end as a step: its file or magnet, or its failure.
pub(crate) fn grabbed(result: Result<Grabbed, SearchError>) -> Step {
    Step::Done(result.map(|g| Outcome { releases: Releases::default(), grabbed: Some(g), unread: None }))
}

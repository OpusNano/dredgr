//! The search of a tracker that asks one request: its redirects followed, an answer asked again
//! where the tracker's client does, the answer to it read by the tracker.

use dredgr_engine::date::Clock;
use dredgr_engine::search::{Method, Outcome, Query, Request, Response, SearchError, Step};

use crate::{Session, Steps, TrackerRun};

/// Redirects followed for one request, as .NET's client allows.
pub(crate) const MAX_REDIRECTS: u32 = 5;

/// A tracker whose search is one request.
pub(crate) trait OneRequest: Sync {
    /// The search's request; none when the site is not asked.
    fn request(&self, q: &Query) -> Option<Request>;
    /// Whether a redirect with this status is followed: any 3xx unless the tracker says
    /// otherwise.
    fn follows(&self, status: u16) -> bool {
        (300..=399).contains(&status)
    }
    /// Times a request answered with `status` is asked in all, at least 1.
    fn asks(&self, _status: u16) -> u32 {
        1
    }
    /// Whether an answer that is no redirect followed is read; one that is not fails on its
    /// status. A 200 unless the tracker says otherwise.
    fn reads(&self, resp: &Response) -> bool {
        resp.status == 200
    }
    /// Whether a 200 with this content type is read; one that is not fails as not JSON. Any
    /// type unless the tracker says otherwise.
    fn answers_json(&self, _content_type: Option<&str>) -> bool {
        true
    }
    /// An answer's outcome; `url` the request's, after its redirects.
    fn read(&self, resp: Response, url: &str, query: &Query, clock: &Clock<'_>) -> Result<Outcome, SearchError>;
}

/// The run of `t`'s search for `query`; `name` the tracker's, in messages (`Knaben`).
pub(crate) fn search<'a>(
    t: &'a dyn OneRequest,
    name: &'static str,
    session: &'a mut Session,
    query: &'a Query,
    clock: Clock<'a>,
) -> TrackerRun<'a> {
    let request = t.request(query);
    let run = SearchRun {
        t,
        name,
        state: if request.is_some() { State::Ask } else { State::Done },
        request: request.unwrap_or_else(|| get(String::new(), "")),
        hops: 0,
        asked: 0,
        result: None,
        query,
        clock,
    };
    TrackerRun::no_login(run, session)
}

/// A GET of `url` that accepts `accept`.
pub(crate) fn get(url: String, accept: &str) -> Request {
    Request { method: Method::Get, url, headers: vec![("Accept".into(), accept.into())], body: None }
}

/// A POST of the JSON `body` to `url` that accepts JSON.
pub(crate) fn post_json(url: String, body: String) -> Request {
    let json = || "application/json".to_string();
    Request {
        method: Method::Post,
        url,
        headers: vec![("Accept".into(), json()), ("Content-Type".into(), json())],
        body: Some(body),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ask,
    Wait,
    Done,
}

/// A search of a [`OneRequest`] tracker in progress.
pub struct SearchRun<'a> {
    t: &'a dyn OneRequest,
    name: &'static str,
    /// The next request: the search's, then a redirect's; none sent by a run that starts done.
    request: Request,
    hops: u32,
    /// Times the current request was asked.
    asked: u32,
    state: State,
    result: Option<Result<Outcome, SearchError>>,
    query: &'a Query,
    clock: Clock<'a>,
}

impl Steps for SearchRun<'_> {
    fn step(&mut self, _: &mut Session) -> Step {
        match self.state {
            State::Ask => {
                self.state = State::Wait;
                self.asked += 1;
                Step::Request(self.request.clone())
            }
            State::Done => Step::Done(self.result.take().unwrap_or_else(|| Ok(Outcome::default()))),
            State::Wait => panic!("{}: stepped while an answer is owed", self.name),
        }
    }

    fn feed(&mut self, _: &mut Session, resp: Response) {
        assert_eq!(self.state, State::Wait, "{}: an answer nobody asked for", self.name);
        self.state = State::Done;
        if let Some(location) = resp.header("location").map(str::trim).filter(|l| !l.is_empty())
            && self.t.follows(resp.status)
            && self.hops < MAX_REDIRECTS
        {
            self.hops += 1;
            self.asked = 0;
            self.request.url = dredgr_engine::release::resolve_url(&self.request.url, location);
            // .NET's client follows a 301, 302 or 303 with a GET and no body (observed Knaben's
            // `redirect-away`).
            if (301..=303).contains(&resp.status) && self.request.method == Method::Post {
                self.request.method = Method::Get;
                self.request.body = None;
                self.request.headers.retain(|(name, _)| !name.eq_ignore_ascii_case("content-type"));
            }
            self.state = State::Ask;
            return;
        }
        if self.asked < self.t.asks(resp.status) {
            self.state = State::Ask;
            return;
        }
        self.result = Some(if !self.t.reads(&resp) {
            Err(SearchError::Status(resp.status))
        } else if resp.status == 200 && !self.t.answers_json(resp.header("content-type")) {
            Err(SearchError::Response(format!(
                "{} answered {}, not JSON",
                self.name,
                resp.header("content-type").unwrap_or("no content type")
            )))
        } else {
            self.t.read(resp, &self.request.url, self.query, &self.clock)
        });
    }

    fn failed(&self) -> bool {
        matches!(self.result, Some(Err(_)))
    }
}

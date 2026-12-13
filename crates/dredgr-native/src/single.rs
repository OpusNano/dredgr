//! The search of a tracker that asks one request: its redirects followed, an answer asked again
//! where the tracker's client does, the answer to it read by the tracker.

use dredgr_engine::date::Clock;
use dredgr_engine::search::{Grabbed, Method, Outcome, Query, Request, Response, SearchError};

use crate::asker::Asker;
use crate::{Session, TrackerRun};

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
    /// The outcome kept from an earlier answer to a request for `url`, which is then not sent;
    /// none unless the tracker keeps answers.
    fn kept(&self, _url: &str, _query: &Query, _clock: &Clock<'_>) -> Option<Outcome> {
        None
    }
    /// An answer's outcome.
    fn read(&self, resp: Response, urls: Urls<'_>, query: &Query, clock: &Clock<'_>) -> Result<Outcome, SearchError>;
    /// An answer's outcome and why the indexer would be refused at its add, from that answer
    /// (the run's [`Steps::refusal`]); none unless the tracker says otherwise.
    fn read_refusal(
        &self,
        resp: Response,
        urls: Urls<'_>,
        query: &Query,
        clock: &Clock<'_>,
    ) -> (Result<Outcome, SearchError>, Option<String>) {
        (self.read(resp, urls, query, clock), None)
    }
}

/// The URL of the request an answer is to.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Urls<'a> {
    /// As the tracker built it.
    pub built: &'a str,
    /// After its redirects.
    pub answered: &'a str,
}

/// The run of `t`'s search for `query`; `name` the tracker's, in messages (`Knaben`).
pub(crate) fn search<'a>(
    t: &'a dyn OneRequest,
    name: &'static str,
    _: &'a mut Session,
    query: &'a Query,
    clock: Clock<'a>,
) -> TrackerRun<'a> {
    TrackerRun::code(move |asker| async move {
        let Some(mut request) = t.request(query) else { return Ok(Outcome::default()) };
        if let Some(kept) = t.kept(&request.url, query, &clock) {
            return Ok(kept);
        }
        let mut built = None;
        let mut hops = 0;
        let mut asked = 0;
        let resp = loop {
            asked += 1;
            let resp = asker.ask(request.clone()).await;
            if let Some(location) = resp.header("location").map(str::trim).filter(|l| !l.is_empty())
                && t.follows(resp.status)
                && hops < MAX_REDIRECTS
            {
                hops += 1;
                asked = 0;
                let next = dredgr_engine::release::resolve_url(&request.url, location);
                built.get_or_insert(std::mem::replace(&mut request.url, next));
                // .NET's client follows a 301, 302 or 303 with a GET and no body (observed
                // Knaben's `redirect-away`).
                if (301..=303).contains(&resp.status) && request.method == Method::Post {
                    request.method = Method::Get;
                    request.body = None;
                    request.headers.retain(|(name, _)| !name.eq_ignore_ascii_case("content-type"));
                }
            } else if asked >= t.asks(resp.status) {
                break resp;
            }
        };
        if !t.reads(&resp) {
            return Err(SearchError::Status(resp.status));
        }
        if resp.status == 200 && !t.answers_json(resp.header("content-type")) {
            let kind = resp.header("content-type").unwrap_or("no content type");
            return Err(SearchError::Response(format!("{name} answered {kind}, not JSON")));
        }
        let urls = Urls { built: built.as_deref().unwrap_or(&request.url), answered: &request.url };
        let (result, refusal) = t.read_refusal(resp, urls, query, &clock);
        if let Some(why) = refusal {
            asker.refuse(why);
        }
        result
    })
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

/// A grab of the file at a link: its redirects followed, a magnet given as it is (observed
/// IPTorrents' `grab-magnet`).
pub struct GrabRun {
    headers: Vec<(String, String)>,
    /// The site whose session's cookies each hop on it is asked with, beside `headers`.
    site: Option<String>,
    url: String,
    max_hops: u32,
}

impl GrabRun {
    /// The file at `link`, asked with `headers`; more than `max_hops` redirects fail it.
    pub(crate) fn new(link: &str, headers: Vec<(String, String)>, max_hops: u32) -> GrabRun {
        GrabRun { headers, site: None, url: link.to_string(), max_hops }
    }

    /// The file at `link`, asked with `header` as the `Cookie` header.
    pub(crate) fn with_cookie(header: String, link: &str) -> GrabRun {
        GrabRun::new(link, vec![("Cookie".into(), header)], MAX_REDIRECTS)
    }

    /// The file at `link`, each hop on the site at `base` asked with the session's cookies;
    /// more than `max_hops` redirects fail it.
    pub(crate) fn with_session(base: &str, link: &str, max_hops: u32) -> GrabRun {
        GrabRun { site: Some(base.to_string()), ..GrabRun::new(link, Vec::new(), max_hops) }
    }

    /// The grab's run, with the indexer's session.
    pub(crate) fn run(self, session: &mut Session) -> TrackerRun<'_> {
        TrackerRun::code(move |asker| async move { self.fetch(&asker, session).await.map(crate::grabbed) })
    }

    /// What the grab got, its requests asked through `asker` with the indexer's session.
    pub(crate) async fn fetch(self, asker: &Asker, session: &mut Session) -> Result<Grabbed, SearchError> {
        let mut url = self.url;
        let mut hops = 0;
        let grabbed = loop {
            let mut request = match &self.site {
                Some(base) => crate::formlogin::session_get(base, &url, session),
                None => Request { method: Method::Get, url: url.clone(), headers: Vec::new(), body: None },
            };
            request.headers.extend(self.headers.iter().cloned());
            let resp = asker.ask(request).await;
            if (200..=299).contains(&resp.status) {
                break Grabbed::File(resp);
            }
            let location = resp.header("location").map(str::trim).filter(|l| !l.is_empty());
            let Some(location) = location.filter(|_| (300..=399).contains(&resp.status)) else {
                return Err(SearchError::Status(resp.status));
            };
            if location.len() > 7 && location[..7].eq_ignore_ascii_case("magnet:") {
                break Grabbed::Magnet(location.to_string());
            }
            if hops >= self.max_hops {
                let why = format!("the site redirected the grab more than {} times", self.max_hops);
                return Err(SearchError::Redirects(why));
            }
            hops += 1;
            url = dredgr_engine::release::resolve_url(&url, location);
        };
        Ok(grabbed)
    }
}

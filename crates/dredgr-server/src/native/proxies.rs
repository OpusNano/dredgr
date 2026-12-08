//! Proxies in dredgr's own API: `/proxies`. A proxy carries the requests of the
//! indexers that share a tag with it (the one of lowest id, when several do; a proxy without
//! tags carries nothing: Prowlarr's rule); a config file's proxy carries the file's
//! indexers it names. Kept in the store (`store::proxies`) and in `System::proxies`; a change
//! rebuilds, under the edit lock, the indexers whose proxy it changes (`Indexer::through`,
//! taking over their back-off, session and uses), so the next request goes the new way.
//! A password is written and never shown. A proxy is tested before it is saved, unless the
//! request says `forceSave`: not by Servarr's ping, as Prowlarr's test, but on
//! the sites it is to carry ([`test`]).
//! A FlareSolverr is one of them (kind `flaresolverr`): bound by tags as a
//! proxy but chosen apart from the proxies (the lowest id of its kind), it gets the
//! indexer's requests past a site's bot check (`crate::solver`), whether or not a proxy carries
//! them too.

use std::sync::Arc;

use hyper::StatusCode;

use super::{Call, NoContent, Problem, ProblemType};
use crate::config::Source;
use crate::openapi::{DateTime, api_enum, api_input, api_object};
use crate::proxy::{Configured, Kind, Proxies, Via};
use crate::store::proxies::Error;

api_enum! {
    /// The protocol the proxy speaks.
    pub enum ProxyKind {
        /// An HTTP proxy: plain sites' requests in absolute form, HTTPS sites through `CONNECT`.
        Http = "http",
        /// SOCKS4: dredgr resolves the site's name (IPv4 only).
        Socks4 = "socks4",
        /// SOCKS5: the proxy resolves the site's name.
        Socks5 = "socks5",
    }
}

impl ProxyKind {
    pub(super) fn of(kind: Kind) -> ProxyKind {
        match kind {
            Kind::Http => ProxyKind::Http,
            Kind::Socks4 => ProxyKind::Socks4,
            Kind::Socks5 => ProxyKind::Socks5,
        }
    }

    pub(super) fn kind(self) -> Kind {
        match self {
            ProxyKind::Http => Kind::Http,
            ProxyKind::Socks4 => Kind::Socks4,
            ProxyKind::Socks5 => Kind::Socks5,
        }
    }
}

api_enum! {
    /// What the proxy is: a proxy of one of three protocols, or a FlareSolverr.
    pub enum ProxyOrSolverKind {
        /// An HTTP proxy: plain sites' requests in absolute form, HTTPS sites through `CONNECT`.
        Http = "http",
        /// SOCKS4: dredgr resolves the site's name (IPv4 only).
        Socks4 = "socks4",
        /// SOCKS5: the proxy resolves the site's name.
        Socks5 = "socks5",
        /// A FlareSolverr: the indexers it carries reach their sites without a proxy of their
        /// own (the global proxy's way); a request a site's bot check (Cloudflare's,
        /// DDoS-Guard's) stops is solved by it and sent again with its user agent and cookies.
        Flaresolverr = "flaresolverr",
    }
}

impl ProxyOrSolverKind {
    fn of(via: &Via) -> ProxyOrSolverKind {
        match via {
            Via::Proxy(p) => match p.kind {
                Kind::Http => ProxyOrSolverKind::Http,
                Kind::Socks4 => ProxyOrSolverKind::Socks4,
                Kind::Socks5 => ProxyOrSolverKind::Socks5,
            },
            Via::Solver(_) => ProxyOrSolverKind::Flaresolverr,
        }
    }

    /// The protocol of a proxy; None: a FlareSolverr.
    fn kind(self) -> Option<Kind> {
        match self {
            ProxyOrSolverKind::Http => Some(Kind::Http),
            ProxyOrSolverKind::Socks4 => Some(Kind::Socks4),
            ProxyOrSolverKind::Socks5 => Some(Kind::Socks5),
            ProxyOrSolverKind::Flaresolverr => None,
        }
    }
}

api_enum! {
    /// Where the proxy was made, which decides where it is changed.
    pub enum ProxySource {
        /// Listed in the config file: changed there (written to dredgr's store at each start).
        File = "file",
        /// Added through this API.
        Api = "api",
    }
}

api_object! {
    /// A proxy that carries indexers' requests to their sites (searches, logins, grabs, caps),
    /// or a FlareSolverr that gets them past the sites' bot checks.
    pub struct Proxy {
        /// The proxy's id, given by dredgr (or the config file) and never given again: when
        /// several proxies (FlareSolverrs too) share tags with an indexer, the one of lowest id
        /// carries it.
        pub id: u32,
        pub name: String,
        pub kind: ProxyOrSolverKind,
        /// A proxy's host: a name or an IP address (an IPv6 one without brackets); null for a
        /// FlareSolverr.
        pub host: Option<String>,
        /// A proxy's port; null for a FlareSolverr.
        pub port: Option<u16>,
        /// The user name sent to the proxy; empty: none (always, for a FlareSolverr).
        pub username: String,
        /// Whether a password is set (it is never shown).
        pub password_set: bool,
        /// A FlareSolverr's base URL (its API's `v1` is under it); null for a proxy.
        pub url: Option<String>,
        /// How long a FlareSolverr may take to solve a challenge, in seconds; null for a proxy.
        pub timeout_seconds: Option<u32>,
        /// The tags it holds, by id (`/tags`): it carries the indexers sharing one of them.
        pub tags: Vec<u32>,
        /// The indexers the config file names for it (the file's indexers hold no tags); empty
        /// for the API's proxies.
        pub named_indexer_ids: Vec<u32>,
        /// The indexers it carries now, by id: those it binds that no other of its kind (proxy
        /// or FlareSolverr) of lower id binds. An indexer can have one of each.
        pub indexer_ids: Vec<u32>,
        pub source: ProxySource,
        pub status: ReachStatus,
    }
}

api_object! {
    /// What dredgr has seen of a proxy, FlareSolverr or webhook since it started (or since it
    /// was changed: a changed one starts unseen): from every connection through a proxy, every
    /// call to a FlareSolverr, every sending to a webhook, and their tests. A proxy fails when
    /// dredgr cannot get its way to the site through it (no connection, no answer in time, its
    /// credentials refused, an answer that is not its protocol); a site it refuses is the site's
    /// failure. Kept in memory only.
    pub struct ReachStatus {
        /// The first failure since it last worked; null while it works (or nothing was seen).
        pub failing_since: Option<DateTime>,
        /// When it last failed, kept after it works again; null when it has not failed.
        pub last_failure: Option<DateTime>,
        /// Why it last failed; null with `lastFailure`.
        pub last_failure_reason: Option<String>,
        /// When it was last seen working or failing; null when it has not been used or tested.
        pub last_check: Option<DateTime>,
        /// Whether it worked then; null with `lastCheck`.
        pub last_check_ok: Option<bool>,
    }
}

pub(super) fn reach_of(seen: crate::proxy::Seen) -> ReachStatus {
    use super::indexers::at;
    let (last_failure, last_failure_reason) =
        seen.last_failure.map_or((None, None), |(t, why)| (Some(at(t)), Some(why)));
    ReachStatus {
        failing_since: seen.failing_since.map(at),
        last_failure,
        last_failure_reason,
        last_check: seen.last_check.map(|c| at(c.0)),
        last_check_ok: seen.last_check.map(|c| c.1),
    }
}

api_input! {
    /// A proxy or FlareSolverr as it should be: a new one, or every value of one to change,
    /// except the password, which is kept unless given.
    pub struct ProxyInput {
        /// What to call it; no other proxy may have the same name (letter case aside).
        pub name: String,
        pub kind: ProxyOrSolverKind,
        /// A proxy's: a name or an IP address, without a scheme, port or path. A FlareSolverr
        /// takes none.
        pub host: Option<String>,
        /// A proxy's: its port. A FlareSolverr takes none.
        pub port: Option<u16>,
        /// A FlareSolverr's: its base URL, `http://` or `https://` (`http://localhost:8191/`).
        /// A proxy takes none.
        pub url: Option<String>,
        /// A FlareSolverr's: how long it may take to solve a challenge, 1 to 600 seconds; left
        /// out: 60. A proxy takes none.
        pub timeout_seconds: Option<u32>,
        /// Left out or empty: none. An HTTP proxy's cannot hold `:`.
        pub username: Option<String>,
        /// Left out or null keeps the one the proxy has while its user name stays the same
        /// (none for a new proxy or another user name); empty: none.
        /// SOCKS4 takes none; SOCKS5 takes a user name and a password together.
        pub password: Option<String>,
        /// Tag ids (`/tags`); each must exist. Left out for none: a proxy without tags carries
        /// nothing.
        pub tags: Option<Vec<u32>>,
    }
}

api_object! {
    /// What a test of a proxy found.
    pub struct ProxyTest {
        /// Whether the proxy works: each site it carries was reached through it, or, when it
        /// carries none, the proxy itself; a FlareSolverr: it answered `sessions.list` with its
        /// status ok.
        pub ok: bool,
        /// Why it does not work, when it does not (the first site that failed, or the proxy);
        /// null when it works.
        pub reason: Option<String>,
        /// The sites tried through it, each once: those of the enabled indexers it carries.
        /// Empty when it carries none: then only the proxy itself was tried (a connection to
        /// it, and SOCKS5's greeting with the credentials). Always empty for a FlareSolverr,
        /// whose test opens no page: only its API is asked.
        pub sites: Vec<ProxySiteTest>,
    }
}

api_object! {
    /// One site tried through a proxy.
    pub struct ProxySiteTest {
        /// The site: scheme, host and port, as `https://tracker.example:443`.
        pub site: String,
        /// The enabled indexers on this site that the proxy carries, by id.
        pub indexer_ids: Vec<u32>,
        /// Whether the site was reached through the proxy.
        pub ok: bool,
        /// What was done, or why it failed: a tunnel to the site opened through the proxy (and
        /// TLS spoken with the site through it, for HTTPS), without a request; or, for a plain
        /// site through an HTTP proxy, which has no tunnel, the status of the proxy's answer
        /// to `HEAD` of the indexer's address.
        pub detail: String,
    }
}

fn proxy_of(p: &Configured, all: &Proxies, call: &Call) -> Proxy {
    let (proxy, solver) = (p.via.proxy(), p.via.solver());
    let mut carried: Vec<u32> = call
        .state
        .config
        .with(|c| c.indexers.values().filter(|ix| all.carries(p.id, ix.id, &ix.cfg.tags)).map(|ix| ix.id).collect());
    carried.sort_unstable();
    Proxy {
        id: p.id,
        name: p.name.clone(),
        kind: ProxyOrSolverKind::of(&p.via),
        host: proxy.map(|x| x.host.clone()),
        port: proxy.map(|x| x.port),
        username: proxy.map(|x| x.username.clone()).unwrap_or_default(),
        password_set: proxy.is_some_and(|x| !x.password.is_empty()),
        url: solver.map(|s| s.url.clone()),
        timeout_seconds: solver.map(|s| u32::try_from(s.timeout.as_secs()).unwrap_or(u32::MAX)),
        tags: p.tags.clone(),
        named_indexer_ids: p.indexers.clone(),
        indexer_ids: carried,
        source: if p.source == Source::File { ProxySource::File } else { ProxySource::Api },
        status: reach_of(match &p.via {
            Via::Proxy(x) => call.state.system.global_proxy.seen(x),
            Via::Solver(s) => call.state.system.global_proxy.solver_seen(s),
        }),
    }
}

/// The password a changed proxy gets: the one `given`; left out, the one it has, while its
/// user name stays `username` (a password is the user's: one kept for another user, or none,
/// would only be refused or sent to the wrong account).
pub(super) fn kept_password(given: Option<String>, username: &str, current: Option<&crate::proxy::Proxy>) -> String {
    given.unwrap_or_else(|| {
        current
            .filter(|c| !username.is_empty() && c.username == username)
            .map(|c| c.password.clone())
            .unwrap_or_default()
    })
}

/// A proxy's host as given, trimmed; an IPv6 address may come in brackets, as in a URL.
pub(crate) fn bare_host(host: &str) -> &str {
    let host = host.trim();
    host.strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .filter(|h| h.parse::<std::net::Ipv6Addr>().is_ok())
        .unwrap_or(host)
}

fn bad(detail: impl Into<String>) -> Problem {
    Problem::new(StatusCode::BAD_REQUEST, detail)
}

/// The proxy `input` describes, checked; `current` is the one it changes.
#[inline(never)]
pub(crate) fn configure(input: ProxyInput, current: Option<&Configured>) -> Result<Configured, Problem> {
    let name = input.name.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err(bad("name: give the proxy a name, without control characters."));
    }
    let via = match input.kind.kind() {
        Some(kind) => {
            if input.url.is_some() || input.timeout_seconds.is_some() {
                return Err(bad("url, timeoutSeconds: a FlareSolverr's; a proxy takes a host and a port."));
            }
            let (Some(host), Some(port)) = (input.host, input.port) else {
                return Err(bad("host, port: give the proxy's host and port."));
            };
            let username = input.username.unwrap_or_default();
            let password = kept_password(input.password, &username, current.and_then(|c| c.via.proxy()));
            Via::Proxy(crate::proxy::Proxy { kind, host: bare_host(&host).to_string(), port, username, password })
        }
        None => {
            let given = |o: &Option<String>| o.as_deref().is_some_and(|v| !v.is_empty());
            if input.host.is_some() || input.port.is_some() || given(&input.username) || given(&input.password) {
                return Err(bad(
                    "host, port, username, password: a proxy's; a FlareSolverr takes a url (and a timeoutSeconds).",
                ));
            }
            let Some(url) = input.url else {
                return Err(bad("url: give the FlareSolverr's URL, as http://localhost:8191/."));
            };
            let timeout = input
                .timeout_seconds
                .map_or(crate::solver::DEFAULT_TIMEOUT, |s| std::time::Duration::from_secs(s.into()));
            Via::Solver(crate::solver::Solver { url: url.trim().to_string(), timeout })
        }
    };
    if let Some(why) = via.problem() {
        return Err(bad(format!("{why}.")));
    }
    let mut tags = input.tags.unwrap_or_default();
    tags.sort_unstable();
    tags.dedup();
    Ok(Configured {
        id: current.map_or(0, |c| c.id),
        name: name.to_string(),
        via,
        tags,
        indexers: Vec::new(),
        source: Source::Api,
    })
}

enum Op {
    /// What a save would be refused for (name, tags), before the proxy's test.
    Check(Configured),
    Save(Configured, bool),
    Delete(u32),
}

fn failed(e: impl std::fmt::Display) -> Problem {
    crate::log!(Error, "proxies in the store: {e}");
    Problem::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "The store refused the work; dredgr's log says why. Nothing was changed.",
    )
}

fn missing(raw: impl std::fmt::Display) -> Problem {
    Problem::new(StatusCode::NOT_FOUND, format!("No proxy has the id {raw}."))
}

/// The id the path names; 404 when it cannot be one.
fn id_of(call: &Call) -> Result<u32, Problem> {
    let raw = call.param("id");
    raw.parse::<u32>().ok().filter(|_| !raw.starts_with('+')).ok_or_else(|| missing(raw))
}

/// Run `op` on the store's writer (one call for every route): the id of the proxy saved
/// or deleted and the proxies as the store then holds them; None when the proxy it names is
/// not there.
async fn run(call: &Call, op: Op) -> Result<Option<(u32, Vec<Configured>)>, Problem> {
    let store = super::indexers::store_of(call)?;
    let done = store
        .call(move |c| {
            use crate::store::proxies as stored;
            let found = match op {
                Op::Check(p) => return Ok(stored::check(c, &p).map(|()| None)),
                Op::Save(p, false) => stored::add(c, &p).map(|p| Some(p.id)),
                Op::Save(p, true) => stored::update(c, &p).map(|p| p.map(|p| p.id)),
                Op::Delete(id) => stored::delete(c, id).map(|d| d.then_some(id)),
            };
            Ok(match found {
                Ok(Some(id)) => stored::load(c).map(|all| Some((id, all))).map_err(Error::from),
                Ok(None) => Ok(None),
                Err(e) => Err(e),
            })
        })
        .await
        .map_err(failed)?;
    match done {
        Ok(all) => Ok(all),
        Err(Error::NameTaken(other)) => {
            Err(Problem::new(StatusCode::CONFLICT, format!("name: proxy {other} has this name.")))
        }
        Err(Error::UnknownTag(tag)) => Err(bad(format!("tags: no tag has the id {tag}; `/tags` lists them."))),
        Err(Error::File(id)) => Err(from_file(id)),
        Err(e) => Err(failed(e)),
    }
}

fn from_file(id: u32) -> Problem {
    Problem::new(
        StatusCode::CONFLICT,
        format!(
            "Proxy {id} is listed in the config file, which is written to dredgr's store at each start: change or remove it there, then restart dredgr."
        ),
    )
}

/// Put `all` in use: the indexers whose proxy it changes rebuilt and swapped in, then compiled
/// (their definitions are compiled anew, as after a change of the indexer). Under the edit lock.
async fn rebind(call: &Call, all: Proxies) {
    let sys = &call.state.system;
    let old = std::mem::replace(&mut *sys.proxies.lock().expect("proxies lock"), all);
    let changed: Vec<Arc<crate::indexer::Indexer>> = {
        let new = sys.proxies.lock().expect("proxies lock");
        let route = |p: &Proxies, ix: &crate::indexer::Indexer| p.carriage(ix.id, &ix.cfg.tags);
        call.state
            .config
            .with(|c| c.indexers.values().filter(|ix| route(&old, ix) != route(&new, ix)).cloned().collect())
    };
    let mut rebuilt = Vec::with_capacity(changed.len());
    for ix in changed {
        let new = super::indexers::build(&call.state, ix.cfg.clone(), Some(&ix));
        super::indexers::swap(&call.state, new.id, Some(Arc::clone(&new)));
        rebuilt.push(new);
    }
    forget_unused(sys);
    for ix in rebuilt {
        let by = call.state.system.carriage_for(&ix.cfg);
        let mut how = match &by.proxy {
            None => "straight".to_string(),
            Some(p) => format!("through the {} proxy {}", p.kind.word(), p.address()),
        };
        if let Some(s) = &by.solver {
            how.push_str(&format!(
                ", past bot checks with the FlareSolverr at {}",
                crate::transport::without_query(&s.url)
            ));
        }
        crate::log!(Info, "indexer {} ({}) now reaches its site {how}", ix.id, ix.name);
        super::indexers::compile(&ix).await;
    }
}

/// Forget what was seen of proxies no longer in use, changed or removed.
pub(super) fn forget_unused(sys: &crate::api::System) {
    let all = sys.proxies.lock().expect("proxies lock").clone();
    let global = sys.global_proxy.get();
    let keep: Vec<&crate::proxy::Proxy> =
        all.all().iter().filter_map(|c| c.via.proxy()).chain(global.as_ref().map(|g| &*g.proxy)).collect();
    let solvers: Vec<&crate::solver::Solver> = all.all().iter().filter_map(|c| c.via.solver()).collect();
    sys.global_proxy.keep_seen(&keep, &solvers);
}

fn shown(call: &Call, pick: impl Fn(&Configured) -> bool) -> Vec<Proxy> {
    let all = call.state.system.proxies.lock().expect("proxies lock").clone();
    all.all().iter().filter(|p| pick(p)).map(|p| proxy_of(p, &all, call)).collect()
}

pub(super) async fn list_proxies(call: Call) -> Result<Vec<Proxy>, Problem> {
    Ok(shown(&call, |_| true))
}

pub(super) async fn get_proxy(call: Call) -> Result<Proxy, Problem> {
    let id = id_of(&call)?;
    shown(&call, |p| p.id == id).pop().ok_or_else(|| missing(id))
}

pub(super) async fn create_proxy(call: Call, input: ProxyInput) -> Result<Proxy, Problem> {
    save(call, input, false).await
}

pub(super) async fn update_proxy(call: Call, input: ProxyInput) -> Result<Proxy, Problem> {
    save(call, input, true).await
}

/// Add a proxy, or change the one the path names; then the indexers it carries go through it.
/// Unless the request says `forceSave`, the proxy is tested first ([`test`], on the indexers it
/// would carry), outside the edit lock as an app's test (a test may take the connect limit);
/// a change is saved only if the proxy is still as it was read (else 409).
async fn save(call: Call, input: ProxyInput, change: bool) -> Result<Proxy, Problem> {
    let force = call.flag("forceSave")?;
    let edit = call.state.system.edit.lock().await;
    let held = |call: &Call, id: u32| {
        call.state.system.proxies.lock().expect("proxies lock").all().iter().find(|p| p.id == id).cloned()
    };
    let current = if change {
        let id = id_of(&call)?;
        match held(&call, id) {
            None => return Err(missing(id)),
            Some(p) if p.source == Source::File => return Err(from_file(id)),
            Some(p) => Some(p),
        }
    } else {
        None
    };
    let p = configure(input, current.as_ref())?;
    if current.as_ref() == Some(&p) {
        return shown(&call, |q| q.id == p.id).pop().ok_or_else(|| missing(p.id));
    }
    let edit = if force {
        edit
    } else {
        // As it would be saved: a new proxy's id is above every other's (AUTOINCREMENT).
        let candidate = Configured { id: if change { p.id } else { u32::MAX }, ..p.clone() };
        let all = {
            let held = call.state.system.proxies.lock().expect("proxies lock");
            let mut all: Vec<Configured> = held.all().iter().filter(|q| q.id != candidate.id).cloned().collect();
            all.push(candidate.clone());
            Proxies::new(all)
        };
        run(&call, Op::Check(p.clone())).await?;
        drop(edit);
        let tested = test(&call, &candidate, &all).await;
        if let Some(why) = tested.reason {
            crate::log!(
                Warn,
                "proxy {} not {} through the API: its test failed: {why}",
                p.name,
                if change { "changed" } else { "added" }
            );
            return Err(Problem::typed(
                ProblemType::TestFailed,
                format!(
                    "The proxy's test failed, so it was not saved: {why}. Correct it, or send the request again with ?forceSave=true to save it as it is."
                ),
                why,
            ));
        }
        let edit = call.state.system.edit.lock().await;
        if let Some(c) = &current
            && held(&call, c.id).as_ref() != Some(c)
        {
            return Err(Problem::new(
                StatusCode::CONFLICT,
                "The proxy was changed by another request while this one tested it: nothing was saved. Send the change again.",
            ));
        }
        edit
    };
    let (id, all) = run(&call, Op::Save(p.clone(), change)).await?.ok_or_else(|| missing(p.id))?;
    rebind(&call, Proxies::new(all)).await;
    drop(edit);
    let saved = shown(&call, |q| q.id == id).pop().ok_or_else(|| missing(id))?;
    crate::log!(
        Info,
        "proxy {} ({}) {} through the API{}",
        saved.id,
        saved.name,
        if change { "changed" } else { "added" },
        if force { ", untested (forceSave)" } else { "" }
    );
    Ok(saved)
}

/// The site of `url` as the test names it: scheme, host and port.
fn site_of(url: &str) -> String {
    let tls = url.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://"));
    let host = crate::transport::host_of(url).unwrap_or("");
    let (bare, port) = crate::proxy::split_host(host, tls);
    let bare = if bare.contains(':') { format!("[{bare}]") } else { bare.to_ascii_lowercase() };
    format!("{}://{bare}:{port}", if tls { "https" } else { "http" })
}

/// Test `p`, as one of `all` (which decides the indexers it carries): its tunnel to each site
/// of the enabled indexers it carries, all at once, each within the connect limit (the plain
/// sites of an HTTP proxy: its answer to `HEAD`); or, when it carries none, the proxy alone
/// ([`crate::proxy::greet`]). Nothing is sent to a site but what opening the tunnel takes (TCP,
/// and TLS for HTTPS), and that `HEAD`; nothing is recorded for the indexers.
pub(super) async fn test(call: &Call, p: &Configured, all: &Proxies) -> ProxyTest {
    let proxy = match &p.via {
        Via::Proxy(proxy) => proxy,
        Via::Solver(solver) => return test_solver(call, solver).await,
    };
    let carried: Vec<Arc<crate::indexer::Indexer>> = call.state.config.with(|c| {
        let mut ids: Vec<u32> = c
            .indexers
            .values()
            .filter(|ix| ix.cfg.options.enable && all.carries(p.id, ix.id, &ix.cfg.tags))
            .map(|ix| ix.id)
            .collect();
        ids.sort_unstable();
        ids.iter().filter_map(|id| c.indexers.get(id).cloned()).collect()
    });
    let mut sites: Vec<(String, Vec<u32>, Arc<crate::indexer::Indexer>)> = Vec::new();
    for ix in carried {
        let site = site_of(&ix.cfg.base_url);
        match sites.iter_mut().find(|(s, _, _)| *s == site) {
            Some((_, ids, _)) => ids.push(ix.id),
            None => sites.push((site, vec![ix.id], ix)),
        }
    }
    if sites.is_empty() {
        let limit = crate::transport::Limits::default().connect;
        let reached = crate::proxy::greet(proxy, limit).await;
        let seen = &call.state.system.global_proxy;
        match &reached {
            Ok(()) => seen.worked(proxy, crate::indexer::unix_now()),
            Err(e) => seen.failed(proxy, crate::indexer::unix_now(), e.to_string()),
        }
        return ProxyTest {
            ok: reached.is_ok(),
            reason: reached
                .err()
                .map(|e| format!("{e} (it carries no enabled indexer, so only the proxy itself was tried)")),
            sites: Vec::new(),
        };
    }
    type Reached = Result<Option<u16>, crate::transport::TransportError>;
    type Try<'a> = std::pin::Pin<Box<dyn Future<Output = Reached> + Send + 'a>>;
    let mut tries: Vec<(Option<Try<'_>>, Option<Reached>)> =
        sites.iter().map(|(_, _, ix)| (Some(Box::pin(ix.reach_through(proxy)) as Try<'_>), None)).collect();
    std::future::poll_fn(|cx| {
        let mut waiting = false;
        for (fut, out) in &mut tries {
            if let Some(f) = fut {
                match f.as_mut().poll(cx) {
                    std::task::Poll::Ready(r) => (*fut, *out) = (None, Some(r)),
                    std::task::Poll::Pending => waiting = true,
                }
            }
        }
        if waiting { std::task::Poll::Pending } else { std::task::Poll::Ready(()) }
    })
    .await;
    let outcomes: Vec<_> = tries.into_iter().map(|(_, out)| out.expect("every try finished")).collect();
    let mut tested = Vec::with_capacity(sites.len());
    for ((site, ids, _), tried) in sites.into_iter().zip(outcomes) {
        let (ok, detail) = match tried {
            Ok(None) if site.starts_with("https:") => (
                true,
                "a tunnel to the site opened through the proxy, and TLS spoken with the site through it".to_string(),
            ),
            Ok(None) => (true, "a tunnel to the site opened through the proxy".to_string()),
            // The answers an HTTP proxy gives when it cannot reach the site (or the site's own).
            Ok(Some(status @ (502..=504))) => (
                false,
                format!("the proxy answered HEAD with {status}: it could not reach the site, or the site answered so"),
            ),
            Ok(Some(status)) => (true, format!("the proxy carried HEAD to the site, answered {status}")),
            Err(e) => (false, e.to_string()),
        };
        tested.push(ProxySiteTest { site, indexer_ids: ids, ok, detail });
    }
    let reason = tested.iter().find(|t| !t.ok).map(|t| format!("{}: {}", t.site, t.detail));
    ProxyTest { ok: reason.is_none(), reason, sites: tested }
}

/// Test a FlareSolverr: its API asked `sessions.list` ([`crate::solver::TEST_COMMAND`]) the way
/// its calls go (the global proxy's), within [`crate::solver::TEST_LIMIT`] or its own timeout if
/// shorter; no page opened, no site or third party asked. What it shows is noted for the health
/// check, as a call's.
async fn test_solver(call: &Call, solver: &crate::solver::Solver) -> ProxyTest {
    let sys = &call.state.system;
    let limit = crate::solver::TEST_LIMIT.min(solver.timeout);
    let tested =
        sys.apps.ask_solver(solver, crate::solver::TEST_COMMAND, limit).await.and_then(|a| crate::solver::tested(&a));
    let reason =
        tested.err().map(|why| format!("the FlareSolverr at {} {why}", crate::transport::without_query(&solver.url)));
    match &reason {
        None => sys.global_proxy.solver_worked(solver, crate::indexer::unix_now()),
        Some(why) => sys.global_proxy.solver_failed(solver, crate::indexer::unix_now(), why.clone()),
    }
    ProxyTest { ok: reason.is_none(), reason, sites: Vec::new() }
}

pub(super) async fn test_proxy(call: Call) -> Result<ProxyTest, Problem> {
    let id = id_of(&call)?;
    let all = call.state.system.proxies.lock().expect("proxies lock").clone();
    let p = all.all().iter().find(|p| p.id == id).cloned().ok_or_else(|| missing(id))?;
    let tested = test(&call, &p, &all).await;
    crate::log!(
        Info,
        "proxy {id} ({}) tested through the API: {}",
        p.name,
        tested.reason.as_deref().unwrap_or("works")
    );
    Ok(tested)
}

pub(super) async fn delete_proxy(call: Call) -> Result<NoContent, Problem> {
    let id = id_of(&call)?;
    let _edit = call.state.system.edit.lock().await;
    let (_, all) = run(&call, Op::Delete(id)).await?.ok_or_else(|| missing(id))?;
    rebind(&call, Proxies::new(all)).await;
    crate::log!(Info, "proxy {id} deleted through the API");
    Ok(NoContent)
}

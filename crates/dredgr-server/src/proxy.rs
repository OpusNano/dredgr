//! Reaching a site through a proxy: how each protocol is spoken, as Prowlarr
//! 2.7.0 speaks it to the mock's proxies (`cargo xt compare proxy`; the wire in
//! `compare_proxy::tests::each_protocol_is_spoken_as_recorded`), with one difference.
//!
//! - **HTTP**: a plain site's requests go to the proxy in absolute form (`GET http://host/path`)
//!   on a connection to the proxy, kept alive like a site's; an HTTPS site is reached through a
//!   tunnel the proxy opens on `CONNECT host:port`, TLS inside it. Credentials go as
//!   `Proxy-Authorization: Basic` on every request and `CONNECT`, **unasked**: Prowlarr sends
//!   them only after the proxy's 407, so every request of its costs the proxy two exchanges
//!   (recorded: 407, then the same request again); dredgr's one (EXPLAINED `proxy-credentials-
//!   unasked`). A proxy's 407 to dredgr is then a refusal of the credentials.
//! - **SOCKS4**: the site's name is resolved by dredgr (the protocol carries IPv4 addresses
//!   only; recorded: Prowlarr resolves), the user name as the user id, no password (SOCKS4 has
//!   none).
//! - **SOCKS5**: names are sent as names (the proxy resolves them; recorded), addresses as
//!   addresses; "no authentication" offered, and user name and password (RFC 1929) too when the
//!   proxy has them (recorded: methods `[0]`, or `[0, 2]`).
//!
//! A proxy that refuses (a 407, credentials refused, an answer that is not its protocol) is
//! [`TransportError::Proxy`]; one that refuses the site (a SOCKS rejection of the connection, an
//! HTTP answer to `CONNECT` other than 2xx and 407) is [`TransportError::Unreached`]: neither is
//! retried, as Prowlarr asks a refusing proxy once (recorded `tprefuse`, `tpbadauth`). A proxy
//! that cannot be reached or breaks the connection is a broken connection, retried as a site's.
//!
//! **What dredgr has seen of each proxy** ([`Shared::seen`], the health check
//! `proxiesFailing`): every new connection through a proxy tells, without a request of its own.
//! The proxy failed when dredgr could not get its way to the site from it: no connection to it,
//! no answer in time, its credentials refused, an answer that is not its protocol. It worked
//! when the tunnel opened (an HTTP proxy's plain-site connection: when it took the connection
//! and did not answer 407). A site the proxy refuses is the site's failure, not the proxy's.

use std::net::IpAddr;
use std::sync::Arc;

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::TcpStream;

use crate::transport::TransportError;

/// The protocols a proxy speaks (Prowlarr's `Http`, `Socks4`, `Socks5`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Http,
    Socks4,
    Socks5,
}

impl Kind {
    /// The word the config file, the store and the API use.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Http => "http",
            Kind::Socks4 => "socks4",
            Kind::Socks5 => "socks5",
        }
    }

    pub fn from_word(word: &str) -> Option<Kind> {
        [Kind::Http, Kind::Socks4, Kind::Socks5].into_iter().find(|k| k.word() == word)
    }
}

/// A proxy as a connection needs it. Its password never shows in `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct Proxy {
    pub kind: Kind,
    /// A name, an IPv4 address or an IPv6 address (without brackets).
    pub host: String,
    pub port: u16,
    /// Empty: none.
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for Proxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Proxy")
            .field("kind", &self.kind)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &if self.password.is_empty() { "" } else { "<set>" })
            .finish()
    }
}

impl Proxy {
    /// `host:port` to connect to (IPv6 in brackets).
    pub fn address(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    /// What is wrong with it for its protocol, or None: SOCKS5 carries a user name and a
    /// password of at most 255 bytes each (RFC 1929), and needs both or neither; SOCKS4 takes
    /// no password; HTTP's Basic credentials cannot hold a `:` in the user name (RFC 7617).
    pub fn problem(&self) -> Option<&'static str> {
        if self.host.is_empty() || self.port == 0 {
            return Some("give the proxy's host and port");
        }
        if self.host.parse::<IpAddr>().is_err()
            && !self.host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.' || b == b'_')
        {
            return Some(
                "the host is a name (letters, digits, `-`, `.`) or an IP address, without a scheme, port or path",
            );
        }
        if self.host.len() > 253 {
            return Some("a host name has at most 253 characters");
        }
        if self.username.contains('\0') || self.password.contains('\0') {
            return Some("the credentials cannot hold a NUL character");
        }
        match self.kind {
            Kind::Socks5 if self.username.len() > 255 || self.password.len() > 255 => {
                Some("SOCKS5 takes a user name and a password of at most 255 bytes each")
            }
            Kind::Socks5 if self.username.is_empty() != self.password.is_empty() => {
                Some("SOCKS5 takes a user name and a password together, or neither")
            }
            Kind::Socks4 if !self.password.is_empty() => {
                Some("SOCKS4 takes no password (only a user name, sent as the user id)")
            }
            Kind::Http if self.username.contains(':') => {
                Some("an HTTP proxy's user name cannot hold `:` (Basic credentials, RFC 7617)")
            }
            Kind::Http if self.username.is_empty() && !self.password.is_empty() => {
                Some("give the user name with the password")
            }
            _ => None,
        }
    }

    /// The `Proxy-Authorization` value for an HTTP proxy with credentials; hidden from the
    /// log ([`Proxy::hide_credentials`]), as a proxy may quote it back in a refusal.
    pub fn basic(&self) -> Option<String> {
        self.hide_credentials();
        self.token().map(|t| format!("Basic {t}"))
    }

    fn token(&self) -> Option<String> {
        if self.kind != Kind::Http || self.username.is_empty() {
            return None;
        }
        Some(base64(format!("{}:{}", self.username, self.password).as_bytes()))
    }

    /// Hide its user, password and Basic token from the log, in place of those of the proxy at
    /// the same address before.
    pub fn hide_credentials(&self) {
        let name = format!("proxy {} {}", self.kind.word(), self.address());
        let token = self.token();
        crate::log::hide::keep(
            &name,
            [self.username.as_str(), self.password.as_str()].into_iter().chain(token.as_deref()),
        );
    }

    fn refused(&self, why: impl std::fmt::Display) -> TransportError {
        TransportError::Proxy(format!("the {} proxy {} {why}", self.kind.word(), self.address()))
    }

    /// The proxy answered, but not with a way to the site (it refused the site, or a SOCKS4
    /// proxy cannot be given its address): the site's failure seen through a proxy that works.
    fn unreached(&self, why: impl std::fmt::Display) -> TransportError {
        TransportError::Unreached(format!("the {} proxy {} {why}", self.kind.word(), self.address()))
    }
}

/// What a configured proxy is: a proxy the requests go through, or a FlareSolverr that gets
/// them past a site's bot check (Prowlarr's indexer proxies of either kind).
#[derive(Clone, Debug, PartialEq)]
pub enum Via {
    Proxy(Proxy),
    Solver(crate::solver::Solver),
}

impl Via {
    pub fn proxy(&self) -> Option<&Proxy> {
        match self {
            Via::Proxy(p) => Some(p),
            Via::Solver(_) => None,
        }
    }

    pub fn solver(&self) -> Option<&crate::solver::Solver> {
        match self {
            Via::Solver(s) => Some(s),
            Via::Proxy(_) => None,
        }
    }

    /// The word the config file, the store and the API use for its kind.
    pub fn word(&self) -> &'static str {
        match self {
            Via::Proxy(p) => p.kind.word(),
            Via::Solver(_) => SOLVER_WORD,
        }
    }

    /// What is wrong with it, or None ([`Proxy::problem`], [`crate::solver::Solver::problem`]).
    pub fn problem(&self) -> Option<&'static str> {
        match self {
            Via::Proxy(p) => p.problem(),
            Via::Solver(s) => s.problem(),
        }
    }
}

/// The kind word of a FlareSolverr (config file, store, API).
pub const SOLVER_WORD: &str = "flaresolverr";

/// A proxy as configured: what carries an indexer's requests is the proxy of
/// the lowest id that shares a tag with the indexer (Prowlarr's rule, recorded:
/// `compare_proxy::tests`; a proxy without tags carries nothing) or, for the config file's
/// proxies, names the indexer (the file's indexers hold no tags). A FlareSolverr is one
/// of them, bound the same way but chosen apart from the proxies (recorded:
/// `compare_flare::tests::a_proxy_and_a_solver_carry_an_indexer_together`): an indexer has
/// the proxy of lowest id binding it and the FlareSolverr of lowest id binding it, either,
/// both or neither ([`Carriage`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Configured {
    pub id: u32,
    pub name: String,
    pub via: Via,
    /// The tags it holds, by id, ascending (the API's proxies only).
    pub tags: Vec<u32>,
    /// The indexers it carries by name, by id, ascending (the config file's proxies only).
    pub indexers: Vec<u32>,
    pub source: crate::config::Source,
}

impl Configured {
    /// Whether it carries the indexer `id` holding `tags`, unless a proxy of lower id does.
    pub fn binds(&self, id: u32, tags: &[u32]) -> bool {
        self.indexers.contains(&id) || self.tags.iter().any(|t| tags.contains(t))
    }
}

/// Every configured proxy, in the store's order, by id (`System::proxies`; changed under
/// `System::edit`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Proxies(Vec<Configured>);

impl Proxies {
    /// Their users and passwords are hidden from the log from now on ([`Proxy::hide_credentials`]).
    pub fn new(all: Vec<Configured>) -> Proxies {
        all.iter().filter_map(|c| c.via.proxy()).for_each(Proxy::hide_credentials);
        Proxies(all)
    }

    pub fn all(&self) -> &[Configured] {
        &self.0
    }

    /// What carries the indexer `id` holding `tags`: of the proxies binding it the one of
    /// lowest id, then of the FlareSolverrs binding it the one of lowest id; none, straight to
    /// the site, no solver.
    fn carrying(&self, id: u32, tags: &[u32]) -> impl Iterator<Item = &Configured> {
        let lowest = |solver: bool| {
            self.0.iter().filter(|p| p.via.solver().is_some() == solver && p.binds(id, tags)).min_by_key(|p| p.id)
        };
        lowest(false).into_iter().chain(lowest(true))
    }

    /// Whether the proxy or FlareSolverr `proxy` (by id) carries the indexer `id` holding `tags`.
    pub fn carries(&self, proxy: u32, id: u32, tags: &[u32]) -> bool {
        self.carrying(id, tags).any(|p| p.id == proxy)
    }

    /// The indexer's [`Carriage`].
    pub fn carriage(&self, id: u32, tags: &[u32]) -> Carriage {
        let mut c = Carriage::default();
        for p in self.carrying(id, tags) {
            match &p.via {
                Via::Proxy(x) => c.proxy = Some(x.clone()),
                Via::Solver(s) => c.solver = Some(s.clone()),
            }
        }
        c
    }
}

/// What carries an indexer: the proxy its requests go through (none: straight, or the
/// global proxy's way) and the FlareSolverr that gets them past a site's bot check (none: not
/// passed); the call to the solver does not go through the indexer's proxy (recorded).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Carriage {
    pub proxy: Option<Proxy>,
    pub solver: Option<crate::solver::Solver>,
}

/// The global proxy: it carries the request of every indexer that no proxy of
/// its own carries (an indexer's proxy wins), unless the site's host is on its bypass
/// list or, with `bypass_local`, a local address; those go straight. A service setting
/// (`crate::settings`, `globalProxy`), live: [`Shared`] hands it to every indexer's transport.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Global {
    pub proxy: Arc<Proxy>,
    /// Hosts reached straight: each a name or an address, `*` any run of characters
    /// (`*.example.org`, `192.168.1.*`), letter case aside; no port.
    pub bypass: Vec<String>,
    /// Whether local addresses are reached straight: loopback addresses and names without a
    /// dot (`localhost`, `sonarr`), the two kinds recorded of Prowlarr's rule.
    pub bypass_local: bool,
}

/// The global proxy as the config file and the store write it.
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct GlobalText {
    kind: Kind,
    host: String,
    port: u16,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    username: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    password: String,
    #[serde(default)]
    bypass: Vec<String>,
    #[serde(default = "yes")]
    bypass_local: bool,
}

fn yes() -> bool {
    true
}

impl Global {
    /// From the text the store keeps (JSON: `kind`, `host`, `port`, `username`, `password`,
    /// `bypass`, `bypass_local`, true when left out, as Prowlarr's default), checked.
    /// Its user and password are hidden from the log from now on, before it is read: the
    /// reader's errors quote the values they refuse.
    pub fn from_text(text: &str) -> Result<Global, String> {
        if let Ok(serde_json::Value::Object(o)) = serde_json::from_str(text) {
            let credentials = ["username", "password"].into_iter().filter_map(|k| o.get(k)?.as_str());
            crate::log::hide::keep("global proxy", credentials);
        }
        let t: GlobalText = serde_json::from_str(text).map_err(|e| format!("not a proxy ({e})"))?;
        let g = Global {
            proxy: Arc::new(Proxy {
                kind: t.kind,
                host: t.host,
                port: t.port,
                username: t.username,
                password: t.password,
            }),
            bypass: t.bypass,
            bypass_local: t.bypass_local,
        };
        g.check()?;
        g.proxy.hide_credentials();
        Ok(g)
    }

    /// The text [`Global::from_text`] reads back.
    pub fn text(&self) -> String {
        let p = &*self.proxy;
        let t = GlobalText {
            kind: p.kind,
            host: p.host.clone(),
            port: p.port,
            username: p.username.clone(),
            password: p.password.clone(),
            bypass: self.bypass.clone(),
            bypass_local: self.bypass_local,
        };
        serde_json::to_string(&t).expect("a proxy is JSON")
    }

    /// What is wrong with it, or nothing: the proxy's [`Proxy::problem`]; a bypass entry is a
    /// host pattern, not empty, without a scheme, port, path or white space.
    pub fn check(&self) -> Result<(), String> {
        if let Some(why) = self.proxy.problem() {
            return Err(why.into());
        }
        let bad = |b: &String| {
            b.is_empty()
                || b.len() > 253
                || !b.bytes().all(|c| c.is_ascii_alphanumeric() || b"-._*:".contains(&c))
                || b.contains("://")
        };
        if let Some(b) = self.bypass.iter().find(|b| bad(b)) {
            return Err(format!(
                "the bypass entry {b:?} is not a host pattern (a name or an address, `*` for any run of characters)"
            ));
        }
        Ok(())
    }

    /// Whether it carries a request to `host` (bare: no brackets, no port).
    pub fn carries(&self, host: &str) -> bool {
        !(self.bypass.iter().any(|b| wildcard(b, host)) || self.bypass_local && local(host))
    }
}

/// Whether `pattern` matches all of `host`, `*` any run of characters, letter case aside.
pub fn wildcard(pattern: &str, host: &str) -> bool {
    fn matches(p: &[u8], h: &[u8]) -> bool {
        match p.split_first() {
            None => h.is_empty(),
            Some((b'*', rest)) => (0..=h.len()).any(|i| matches(rest, &h[i..])),
            Some((c, rest)) => h.first().is_some_and(|b| b.eq_ignore_ascii_case(c)) && matches(rest, &h[1..]),
        }
    }
    !host.is_empty() && matches(pattern.as_bytes(), host.as_bytes())
}

/// A local address as the global proxy's `bypass_local` takes it: a loopback address, or a
/// name without a dot (recorded: `127.0.20.1`, `localhost`).
pub fn local(host: &str) -> bool {
    host.parse::<IpAddr>().map_or(!host.contains('.'), |ip| ip.to_canonical().is_loopback())
}

/// What dredgr has seen of a proxy since it started: from the connections made
/// through it (searches, logins, grabs, caps, tests). Times are unix seconds. A FlareSolverr's
/// and a webhook's (`crate::webhook::record`) are kept the same way.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// The first failure since the proxy last worked; none while it works (or nothing was seen).
    pub failing_since: Option<i64>,
    /// The last failure and why (kept after the proxy works again).
    pub last_failure: Option<(i64, String)>,
    /// The last outcome seen: when, and whether the proxy worked.
    pub last_check: Option<(i64, bool)>,
}

/// What [`Seen`] is kept for: a proxy, by how it is spoken to; a FlareSolverr, by its URL and
/// timeout.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Watched {
    Proxy(Proxy),
    Solver(crate::solver::Solver),
}

/// What every indexer's transport shares about proxies: the global proxy as it stands now
/// (changed live through the API, `settings`, as `tls::Shared` is for certificate validation),
/// and what has been seen of each proxy ([`Seen`]), by the proxy as it is spoken to (kind,
/// address, credentials: a changed proxy starts unseen).
#[derive(Clone, Debug, Default)]
pub struct Shared(Arc<SharedState>);

#[derive(Debug, Default)]
struct SharedState {
    global: std::sync::RwLock<Option<Arc<Global>>>,
    /// Few: one per proxy dredgr has connected through and FlareSolverr it has asked (kept to
    /// those in use by [`Shared::keep_seen`]).
    seen: std::sync::Mutex<Vec<(Watched, Seen)>>,
    /// The user agent a FlareSolverr last solved each host's challenge with, by
    /// host (bare, lower case): every indexer bound to a solver sends it there (recorded: the
    /// agent stays with the host, `crate::solver`). Few: one per challenged host.
    agents: std::sync::Mutex<Vec<(String, Arc<str>)>>,
}

impl Shared {
    pub fn get(&self) -> Option<Arc<Global>> {
        self.0.global.read().expect("global proxy lock").clone()
    }

    pub fn set(&self, global: Option<Global>) {
        *self.0.global.write().expect("global proxy lock") = global.map(Arc::new);
    }

    /// The proxy that carries a request to `host` (as URLs give it: a port, brackets) when the
    /// indexer has none of its own; none: straight.
    pub fn route(&self, host: &str, tls: bool) -> Option<Arc<Proxy>> {
        let g = self.0.global.read().expect("global proxy lock");
        let g = g.as_ref()?;
        g.carries(split_host(host, tls).0).then(|| Arc::clone(&g.proxy))
    }

    /// What has been seen of `proxy` (nothing: the default).
    pub fn seen(&self, proxy: &Proxy) -> Seen {
        self.seen_of(|w| matches!(w, Watched::Proxy(p) if p == proxy))
    }

    /// `proxy` failed at `now`, for the reason `why`.
    pub fn failed(&self, proxy: &Proxy, now: i64, why: String) {
        self.note(|w| matches!(w, Watched::Proxy(p) if p == proxy), || Watched::Proxy(proxy.clone()), now, why);
    }

    /// `proxy` worked at `now`: it is failing no more.
    pub fn worked(&self, proxy: &Proxy, now: i64) {
        self.clear(|w| matches!(w, Watched::Proxy(p) if p == proxy), || Watched::Proxy(proxy.clone()), now);
    }

    /// What has been seen of the FlareSolverr `solver` (nothing: the default).
    pub fn solver_seen(&self, solver: &crate::solver::Solver) -> Seen {
        self.seen_of(|w| matches!(w, Watched::Solver(s) if s == solver))
    }

    /// The FlareSolverr `solver` failed at `now` (could not be asked, did not answer in time,
    /// answered other than FlareSolverr does, or failed its test), for the reason `why`.
    pub fn solver_failed(&self, solver: &crate::solver::Solver, now: i64, why: String) {
        self.note(|w| matches!(w, Watched::Solver(s) if s == solver), || Watched::Solver(solver.clone()), now, why);
    }

    /// The FlareSolverr `solver` answered as FlareSolverr does: it is failing no more.
    pub fn solver_worked(&self, solver: &crate::solver::Solver, now: i64) {
        self.clear(|w| matches!(w, Watched::Solver(s) if s == solver), || Watched::Solver(solver.clone()), now);
    }

    fn seen_of(&self, is: impl Fn(&Watched) -> bool) -> Seen {
        self.0.seen.lock().expect("seen lock").iter().find(|(w, _)| is(w)).map(|(_, s)| s.clone()).unwrap_or_default()
    }

    fn note(&self, is: impl Fn(&Watched) -> bool, new: impl FnOnce() -> Watched, now: i64, why: String) {
        self.with(is, new, |s| {
            s.failing_since.get_or_insert(now);
            s.last_failure = Some((now, why));
            s.last_check = Some((now, false));
        });
    }

    fn clear(&self, is: impl Fn(&Watched) -> bool, new: impl FnOnce() -> Watched, now: i64) {
        self.with(is, new, |s| {
            s.failing_since = None;
            s.last_check = Some((now, true));
        });
    }

    /// Change what was seen of the proxy or FlareSolverr `is` finds (`new` when none yet).
    fn with(&self, is: impl Fn(&Watched) -> bool, new: impl FnOnce() -> Watched, change: impl FnOnce(&mut Seen)) {
        let mut seen = self.0.seen.lock().expect("seen lock");
        let at = match seen.iter().position(|(w, _)| is(w)) {
            Some(i) => i,
            None => {
                seen.push((new(), Seen::default()));
                seen.len() - 1
            }
        };
        change(&mut seen[at].1);
    }

    /// The agent a solver last solved `host`'s challenge with (as URLs give it: a port, brackets).
    pub fn agent(&self, host: &str) -> Option<Arc<str>> {
        let bare = split_host(host, false).0;
        self.0
            .agents
            .lock()
            .expect("agents lock")
            .iter()
            .find(|(h, _)| h.eq_ignore_ascii_case(bare))
            .map(|(_, a)| Arc::clone(a))
    }

    /// A solver solved `host`'s challenge with `agent`.
    pub fn set_agent(&self, host: &str, agent: &str) {
        let bare = split_host(host, false).0.to_ascii_lowercase();
        let mut agents = self.0.agents.lock().expect("agents lock");
        match agents.iter_mut().find(|(h, _)| *h == bare) {
            Some((_, a)) if &**a == agent => {}
            Some((_, a)) => *a = agent.into(),
            None => agents.push((bare, agent.into())),
        }
    }

    /// Forget what was seen of the proxies and FlareSolverrs `proxies` and `solvers` do not name
    /// (changed or removed).
    pub fn keep_seen(&self, proxies: &[&Proxy], solvers: &[&crate::solver::Solver]) {
        self.0.seen.lock().expect("seen lock").retain(|(w, _)| match w {
            Watched::Proxy(p) => proxies.contains(&p),
            Watched::Solver(s) => solvers.contains(&s),
        });
    }
}

impl From<Option<Global>> for Shared {
    fn from(g: Option<Global>) -> Shared {
        let s = Shared::default();
        s.set(g);
        s
    }
}

/// Standard base64 with padding (Basic credentials).
pub(crate) fn base64(data: &[u8]) -> String {
    let mut out = crate::links::base64url(data).replace('-', "+").replace('_', "/");
    while !out.len().is_multiple_of(4) {
        out.push('=');
    }
    out
}

/// A host as URLs give it, split into the bare host (no brackets) and the port (the scheme's
/// when the URL has none).
pub fn split_host(host: &str, tls: bool) -> (&str, u16) {
    let default = if tls { 443 } else { 80 };
    if let Some(rest) = host.strip_prefix('[') {
        let (h, after) = rest.split_once(']').unwrap_or((rest, ""));
        return (h, after.strip_prefix(':').and_then(|p| p.parse().ok()).unwrap_or(default));
    }
    match host.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().unwrap_or(default)),
        None => (host, default),
    }
}

/// Open a tunnel through `proxy` (connected on `tcp`) to `host:port`. The site's address when
/// dredgr knows it (an address in the URL, or SOCKS4's own lookup), for the certificate
/// validation setting; a name the proxy resolves is not known. On success nothing after the
/// proxy's answer has been read from `tcp`.
pub fn tunnel<'a, S: Stream>(tcp: &'a mut S, proxy: &'a Proxy, host: &'a str, port: u16) -> Tunnel<'a> {
    Box::pin(open(tcp, proxy, host, port))
}

/// A tunnel being opened: boxed behind `dyn`, so its code is in one place rather than in every
/// future that connects to a site (binary size).
pub type Tunnel<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<Option<IpAddr>, TransportError>> + Send + 'a>>;

/// A connection to a proxy: a `TcpStream`, or the fuzz tests' scripted proxy.
pub trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}

impl<S: AsyncRead + AsyncWrite + Unpin + Send> Stream for S {}

async fn open(tcp: &mut impl Stream, proxy: &Proxy, host: &str, port: u16) -> Result<Option<IpAddr>, TransportError> {
    let literal = host.parse::<IpAddr>().ok();
    match proxy.kind {
        Kind::Http => connect(tcp, proxy, host, port).await.map(|()| literal),
        Kind::Socks4 => socks4(tcp, proxy, host, port).await.map(Some),
        Kind::Socks5 => socks5(tcp, proxy, host, port, literal).await.map(|()| literal),
    }
}

/// A connection to `target` (`host:port`): each of its addresses in turn, as a request's.
async fn dial(target: &str) -> std::io::Result<TcpStream> {
    let mut last = None;
    for addr in tokio::net::lookup_host(target).await? {
        match crate::transport::connect_tcp(addr).await {
            Ok(s) => return Ok(s),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "the name has no addresses")))
}

/// The proxy test's first step, for a proxy that carries no site: a connection
/// to the proxy within `limit` and, for SOCKS5, its greeting (the method, and the
/// credentials when it asks for them). An HTTP or SOCKS4 proxy says nothing before it is asked
/// for a site: for those the connection is all that can be checked without one.
pub async fn greet(proxy: &Proxy, limit: std::time::Duration) -> Result<(), TransportError> {
    let attempt = async {
        let mut tcp = dial(&proxy.address()).await.map_err(|e| {
            TransportError::Connection(format!(
                "cannot connect to the {} proxy {}: {e}",
                proxy.kind.word(),
                proxy.address()
            ))
        })?;
        if proxy.kind == Kind::Socks5 {
            socks5_greet(&mut tcp, proxy).await?;
        }
        Ok(())
    };
    tokio::time::timeout(limit, attempt).await.map_err(|_| {
        TransportError::Connection(format!(
            "the {} proxy {} did not answer within {} s",
            proxy.kind.word(),
            proxy.address(),
            limit.as_secs_f64()
        ))
    })?
}

fn broken(proxy: &Proxy, e: std::io::Error) -> TransportError {
    if e.kind() == std::io::ErrorKind::UnexpectedEof {
        return TransportError::Connection(format!("the proxy {} closed the connection", proxy.address()));
    }
    TransportError::Connection(format!("the proxy {}: {e}", proxy.address()))
}

/// The longest answer head to a `CONNECT` read.
const MAX_CONNECT_HEAD: usize = 16 * 1024;

async fn connect(tcp: &mut impl Stream, proxy: &Proxy, host: &str, port: u16) -> Result<(), TransportError> {
    let target = if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") };
    let mut head = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if let Some(auth) = proxy.basic() {
        head.push_str("Proxy-Authorization: ");
        head.push_str(&auth);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    tcp.write_all(head.as_bytes()).await.map_err(|e| broken(proxy, e))?;
    // The tunnel is for TLS, whose client speaks first: the proxy sends nothing after its head,
    // so a read cannot take the site's bytes.
    let mut buf = Vec::with_capacity(256);
    let mut chunk = [0u8; 1024];
    let end = loop {
        let n = tcp.read(&mut chunk).await.map_err(|e| broken(proxy, e))?;
        if n == 0 {
            return Err(TransportError::Connection(format!(
                "the proxy {} closed the connection before answering CONNECT",
                proxy.address()
            )));
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > MAX_CONNECT_HEAD {
            return Err(proxy.refused("answered CONNECT with a head too large"));
        }
    };
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut parsed = httparse::Response::new(&mut headers);
    let status = match parsed.parse(&buf[..end]) {
        Ok(httparse::Status::Complete(_)) => parsed.code.unwrap_or(0),
        _ => return Err(proxy.refused("answered CONNECT with something that is not HTTP")),
    };
    match status {
        200..=299 if end == buf.len() => Ok(()),
        200..=299 => Err(proxy.refused("sent data before the tunnel was used")),
        407 if proxy.basic().is_some() => Err(proxy.refused("refused the credentials (407)")),
        407 => Err(proxy.refused("wants credentials (407); give the proxy a user name and password")),
        s => Err(proxy.unreached(format_args!("refused the tunnel to {target} ({s} {})", parsed.reason.unwrap_or("")))),
    }
}

async fn socks4(tcp: &mut impl Stream, proxy: &Proxy, host: &str, port: u16) -> Result<IpAddr, TransportError> {
    // The site's IPv4 address, resolved here (SOCKS4 has no names).
    let addrs = tokio::net::lookup_host((host, port)).await.map_err(|e| {
        TransportError::Unreached(format!("cannot resolve {host} for the SOCKS4 proxy {}: {e}", proxy.address()))
    })?;
    let Some(std::net::SocketAddr::V4(v4)) = addrs.into_iter().find(std::net::SocketAddr::is_ipv4) else {
        return Err(proxy
            .unreached(format_args!("cannot reach {host}: SOCKS4 carries IPv4 addresses only, and {host} has none")));
    };
    let mut out = Vec::with_capacity(9 + proxy.username.len());
    out.extend_from_slice(&[4, 1]);
    out.extend_from_slice(&port.to_be_bytes());
    out.extend_from_slice(&v4.ip().octets());
    out.extend_from_slice(proxy.username.as_bytes());
    out.push(0);
    tcp.write_all(&out).await.map_err(|e| broken(proxy, e))?;
    let mut reply = [0u8; 8];
    tcp.read_exact(&mut reply).await.map_err(|e| broken(proxy, e))?;
    match reply[1] {
        0x5A => Ok(IpAddr::V4(*v4.ip())),
        0x5C | 0x5D => Err(proxy.refused(format_args!("refused the user id (SOCKS4 code {})", reply[1]))),
        code => Err(proxy.unreached(format_args!("refused the connection to {host}:{port} (SOCKS4 code {code})"))),
    }
}

/// SOCKS5's greeting: the methods offered, the one chosen, and the credentials (RFC 1929) when
/// it chose them.
async fn socks5_greet(tcp: &mut impl Stream, proxy: &Proxy) -> Result<(), TransportError> {
    let with_credentials = !proxy.username.is_empty();
    let greeting: &[u8] = if with_credentials { &[5, 2, 0, 2] } else { &[5, 1, 0] };
    tcp.write_all(greeting).await.map_err(|e| broken(proxy, e))?;
    let mut chosen = [0u8; 2];
    tcp.read_exact(&mut chosen).await.map_err(|e| broken(proxy, e))?;
    if chosen[0] != 5 {
        return Err(proxy.refused("does not speak SOCKS5"));
    }
    match chosen[1] {
        0 => {}
        2 if with_credentials => {
            let (u, p) = (proxy.username.as_bytes(), proxy.password.as_bytes());
            let mut out = Vec::with_capacity(3 + u.len() + p.len());
            out.push(1);
            out.push(u8::try_from(u.len()).map_err(|_| proxy.refused("cannot take a user name over 255 bytes"))?);
            out.extend_from_slice(u);
            out.push(u8::try_from(p.len()).map_err(|_| proxy.refused("cannot take a password over 255 bytes"))?);
            out.extend_from_slice(p);
            tcp.write_all(&out).await.map_err(|e| broken(proxy, e))?;
            let mut status = [0u8; 2];
            tcp.read_exact(&mut status).await.map_err(|e| broken(proxy, e))?;
            if status[1] != 0 {
                return Err(proxy.refused("refused the credentials"));
            }
        }
        0xFF if !with_credentials => {
            return Err(proxy.refused("wants credentials; give the proxy a user name and password"));
        }
        0xFF => return Err(proxy.refused("accepts none of the offered methods (none, user name and password)")),
        m => return Err(proxy.refused(format_args!("chose method {m}, which was not offered"))),
    }
    Ok(())
}

async fn socks5(
    tcp: &mut impl Stream,
    proxy: &Proxy,
    host: &str,
    port: u16,
    literal: Option<IpAddr>,
) -> Result<(), TransportError> {
    socks5_greet(tcp, proxy).await?;
    let mut out = Vec::with_capacity(7 + host.len());
    out.extend_from_slice(&[5, 1, 0]);
    match literal {
        Some(IpAddr::V4(a)) => {
            out.push(1);
            out.extend_from_slice(&a.octets());
        }
        Some(IpAddr::V6(a)) => {
            out.push(4);
            out.extend_from_slice(&a.octets());
        }
        None => {
            out.push(3);
            out.push(u8::try_from(host.len()).map_err(|_| proxy.refused("cannot take a host name over 255 bytes"))?);
            out.extend_from_slice(host.as_bytes());
        }
    }
    out.extend_from_slice(&port.to_be_bytes());
    tcp.write_all(&out).await.map_err(|e| broken(proxy, e))?;
    let mut reply = [0u8; 4];
    tcp.read_exact(&mut reply).await.map_err(|e| broken(proxy, e))?;
    if reply[1] != 0 {
        let why = match reply[1] {
            1 => "a general failure",
            2 => "not allowed by its rules",
            3 => "network unreachable",
            4 => "host unreachable",
            5 => "connection refused",
            6 => "TTL expired",
            7 => "command not supported",
            8 => "address type not supported",
            _ => "an unknown reason",
        };
        return Err(
            proxy.unreached(format_args!("refused the connection to {host}:{port}: {why} (SOCKS5 code {})", reply[1]))
        );
    }
    // The address the proxy bound: read and dropped.
    let rest = match reply[3] {
        1 => 4 + 2,
        4 => 16 + 2,
        3 => {
            let mut len = [0u8; 1];
            tcp.read_exact(&mut len).await.map_err(|e| broken(proxy, e))?;
            usize::from(len[0]) + 2
        }
        t => return Err(proxy.refused(format_args!("answered with address type {t}"))),
    };
    let mut bound = [0u8; 255 + 2];
    tcp.read_exact(&mut bound[..rest]).await.map_err(|e| broken(proxy, e))?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod testing {
    //! A proxy for the tests, of every protocol by the first byte as the mock's
    //! (`dredgr-mock/src/proxy.rs`), that forwards to the real target (loopback sites) and logs
    //! what it was asked.

    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::{TcpListener, TcpStream};

    /// What reached the test proxy: `connect host:port`, `socks4 a.b.c.d:port user`,
    /// `socks5 [0, 2] name:port user:pass`, `http GET http://... auth`.
    pub type Log = Arc<Mutex<Vec<String>>>;

    #[derive(Clone, Default)]
    pub struct Rules {
        /// Credentials it requires (SOCKS4: the user id).
        pub username: Option<String>,
        pub password: Option<String>,
        /// Refuse every tunnel or request.
        pub refuse: bool,
    }

    /// A test proxy at 127.0.0.3 (no site of the tests uses it); its port and log.
    pub async fn start(rules: Rules) -> (u16, Log, Arc<std::sync::atomic::AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.3:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let log: Log = Arc::default();
        let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (seen, count) = (Arc::clone(&log), Arc::clone(&accepted));
        tokio::spawn(async move {
            while let Ok((s, _)) = listener.accept().await {
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                tokio::spawn(serve(s, rules.clone(), Arc::clone(&seen)));
            }
        });
        (port, log, accepted)
    }

    async fn serve(s: TcpStream, rules: Rules, log: Log) {
        let mut first = [0u8; 1];
        if s.peek(&mut first).await.unwrap_or(0) == 0 {
            return;
        }
        match first[0] {
            4 => socks4(s, rules, log).await,
            5 => socks5(s, rules, log).await,
            _ => http(s, rules, log).await,
        }
    }

    fn basic_ok(rules: &Rules, auth: Option<&str>) -> bool {
        match &rules.username {
            None => true,
            Some(u) => {
                auth == Some(&format!(
                    "Basic {}",
                    super::base64(format!("{u}:{}", rules.password.clone().unwrap_or_default()).as_bytes())
                ))
            }
        }
    }

    async fn read_head(s: &mut TcpStream, buf: &mut Vec<u8>) -> Option<String> {
        let mut chunk = [0u8; 4096];
        loop {
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..i + 4]).into_owned();
                buf.drain(..i + 4);
                return Some(head);
            }
            match s.read(&mut chunk).await {
                Ok(0) | Err(_) => return None,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        }
    }

    fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
        head.lines()
            .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim()))
    }

    async fn http(mut s: TcpStream, rules: Rules, log: Log) {
        let mut buf = Vec::new();
        let mut upstream: Option<(String, TcpStream)> = None;
        while let Some(head) = read_head(&mut s, &mut buf).await {
            let line = head.lines().next().unwrap_or("").to_string();
            let auth = header(&head, "proxy-authorization").map(str::to_string);
            log.lock().expect("log").push(format!("http {line} {}", auth.as_deref().unwrap_or("-")));
            if !basic_ok(&rules, auth.as_deref()) {
                let _ = s.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nproxy-authenticate: Basic realm=\"t\"\r\ncontent-length: 0\r\n\r\n").await;
                continue;
            }
            if rules.refuse {
                let _ = s.write_all(b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\n\r\n").await;
                continue;
            }
            let mut parts = line.split(' ');
            let (method, uri) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            if method == "CONNECT" {
                let Ok(mut up) = TcpStream::connect(uri).await else {
                    let _ = s.write_all(b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\n\r\n").await;
                    return;
                };
                let _ = s.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await;
                let _ = tokio::io::copy_bidirectional(&mut s, &mut up).await;
                return;
            }
            let rest = uri.strip_prefix("http://").unwrap_or(uri);
            let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
            let len: usize = header(&head, "content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
            let mut chunk = [0u8; 4096];
            while buf.len() < len {
                match s.read(&mut chunk).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                }
            }
            let body: Vec<u8> = buf.drain(..len).collect();
            let forwarded =
                head.replacen(&line, &format!("{method} {} HTTP/1.1", if path.is_empty() { "/" } else { path }), 1);
            let forwarded: String = forwarded
                .lines()
                .filter(|l| !l.to_ascii_lowercase().starts_with("proxy-authorization:"))
                .map(|l| format!("{l}\r\n"))
                .collect::<String>();
            if upstream.as_ref().is_none_or(|(a, _)| a != authority) {
                let Ok(up) = TcpStream::connect(authority).await else { return };
                upstream = Some((authority.to_string(), up));
            }
            let up = &mut upstream.as_mut().expect("upstream").1;
            if up.write_all(forwarded.trim_end_matches("\r\n").as_bytes()).await.is_err()
                || up.write_all(b"\r\n\r\n").await.is_err()
                || up.write_all(&body).await.is_err()
            {
                return;
            }
            let mut ubuf = Vec::new();
            let Some(answer) = read_head(up, &mut ubuf).await else { return };
            let len: usize = header(&answer, "content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
            while ubuf.len() < len {
                match up.read(&mut chunk).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => ubuf.extend_from_slice(&chunk[..n]),
                }
            }
            if s.write_all(answer.as_bytes()).await.is_err() || s.write_all(&ubuf[..len]).await.is_err() {
                return;
            }
        }
    }

    async fn socks4(mut s: TcpStream, rules: Rules, log: Log) {
        let mut head = [0u8; 8];
        if s.read_exact(&mut head).await.is_err() {
            return;
        }
        let mut user = Vec::new();
        loop {
            let mut b = [0u8; 1];
            if s.read_exact(&mut b).await.is_err() {
                return;
            }
            if b[0] == 0 {
                break;
            }
            user.push(b[0]);
        }
        let user = String::from_utf8_lossy(&user).into_owned();
        let port = u16::from_be_bytes([head[2], head[3]]);
        let ip = std::net::Ipv4Addr::new(head[4], head[5], head[6], head[7]);
        log.lock().expect("log").push(format!("socks4 {ip}:{port} {user}"));
        let ok = !rules.refuse && rules.username.as_ref().is_none_or(|u| *u == user);
        let up = if ok { TcpStream::connect((ip, port)).await.ok() } else { None };
        let code = if up.is_some() { 0x5A } else { 0x5B };
        let _ = s.write_all(&[0, code, 0, 0, 0, 0, 0, 0]).await;
        if let Some(mut up) = up {
            let _ = tokio::io::copy_bidirectional(&mut s, &mut up).await;
        }
    }

    async fn socks5(mut s: TcpStream, rules: Rules, log: Log) {
        let mut g = [0u8; 2];
        if s.read_exact(&mut g).await.is_err() {
            return;
        }
        let mut methods = vec![0u8; usize::from(g[1])];
        if s.read_exact(&mut methods).await.is_err() {
            return;
        }
        let wants = rules.username.is_some();
        let method = if wants { if methods.contains(&2) { 2 } else { 0xFF } } else { 0 };
        let _ = s.write_all(&[5, method]).await;
        if method == 0xFF {
            log.lock().expect("log").push(format!("socks5 {methods:?} no method"));
            return;
        }
        let mut creds = String::from("-");
        if method == 2 {
            let mut v = [0u8; 2];
            if s.read_exact(&mut v).await.is_err() {
                return;
            }
            let mut u = vec![0u8; usize::from(v[1])];
            let _ = s.read_exact(&mut u).await;
            let mut pl = [0u8; 1];
            let _ = s.read_exact(&mut pl).await;
            let mut p = vec![0u8; usize::from(pl[0])];
            let _ = s.read_exact(&mut p).await;
            let (u, p) = (String::from_utf8_lossy(&u).into_owned(), String::from_utf8_lossy(&p).into_owned());
            let good = rules.username.as_deref() == Some(&u) && rules.password.clone().unwrap_or_default() == p;
            creds = format!("{u}:{p}");
            let _ = s.write_all(&[1, if good { 0 } else { 1 }]).await;
            if !good {
                log.lock().expect("log").push(format!("socks5 {methods:?} refused {creds}"));
                return;
            }
        }
        let mut req = [0u8; 4];
        if s.read_exact(&mut req).await.is_err() {
            return;
        }
        let target = match req[3] {
            1 => {
                let mut a = [0u8; 4];
                let _ = s.read_exact(&mut a).await;
                std::net::Ipv4Addr::from(a).to_string()
            }
            4 => {
                let mut a = [0u8; 16];
                let _ = s.read_exact(&mut a).await;
                format!("[{}]", std::net::Ipv6Addr::from(a))
            }
            _ => {
                let mut l = [0u8; 1];
                let _ = s.read_exact(&mut l).await;
                let mut n = vec![0u8; usize::from(l[0])];
                let _ = s.read_exact(&mut n).await;
                format!("name {}", String::from_utf8_lossy(&n))
            }
        };
        let mut p = [0u8; 2];
        let _ = s.read_exact(&mut p).await;
        let port = u16::from_be_bytes(p);
        log.lock().expect("log").push(format!("socks5 {methods:?} {target}:{port} {creds}"));
        let host = target.trim_start_matches("name ").trim_matches(['[', ']']).to_string();
        let up = if rules.refuse { None } else { TcpStream::connect((host.as_str(), port)).await.ok() };
        // A bound address of the name kind, so the client reads a reply of variable length.
        let mut reply = vec![5, if up.is_some() { 0 } else { 5 }, 0, 3, 4];
        reply.extend_from_slice(b"none");
        reply.extend_from_slice(&[0, 0]);
        let _ = s.write_all(&reply).await;
        if let Some(mut up) = up {
            let _ = tokio::io::copy_bidirectional(&mut s, &mut up).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_credentials_are_standard_base64() {
        let p = Proxy {
            kind: Kind::Http,
            host: "h".into(),
            port: 1,
            username: "Aladdin".into(),
            password: "open sesame".into(),
        };
        // RFC 7617's example.
        assert_eq!(p.basic().as_deref(), Some("Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ=="));
        assert_eq!(base64(b"pu:pp"), "cHU6cHA=");
        assert_eq!(base64(b"\xfb\xff"), "+/8=");
        assert_eq!(Proxy { username: String::new(), ..p.clone() }.basic(), None);
        assert_eq!(Proxy { kind: Kind::Socks5, ..p }.basic(), None);
    }

    /// The global proxy's bypass (the patterns `compare proxy` recorded): a pattern
    /// matches the whole host, `*` any run, letter case aside; local addresses are loopback
    /// ones and names without a dot; [`Shared::route`] takes hosts as URLs give them.
    #[test]
    fn the_global_proxy_bypasses_as_recorded() {
        for (pattern, host, matches) in [
            ("127.0.20.*", "127.0.20.2", true),
            ("*.0.20.2", "127.0.20.2", true),
            ("LOCALHOST", "localhost", true),
            ("127.0.20.1", "127.0.20.10", false),
            ("*.0.20.2", "127.0.20.1", false),
            ("*", "anything.example", true),
            ("a*b*c", "aXXbYYc", true),
            ("a*b*c", "aXXcYYb", false),
            ("x", "", false),
        ] {
            assert_eq!(wildcard(pattern, host), matches, "{pattern} {host}");
        }
        for (host, is) in [
            ("127.0.20.1", true),
            ("::1", true),
            ("::ffff:127.0.0.1", true),
            ("localhost", true),
            ("sonarr", true),
            ("192.168.1.5", false),
            ("tracker.example", false),
            ("fe80::1", false),
        ] {
            assert_eq!(local(host), is, "{host}");
        }
        let http = |port| {
            Arc::new(Proxy {
                kind: Kind::Http,
                host: "10.0.0.1".into(),
                port,
                username: String::new(),
                password: String::new(),
            })
        };
        let shared = Shared::from(Some(Global { proxy: http(3128), bypass: vec!["*.lan".into()], bypass_local: true }));
        assert_eq!(shared.route("tracker.example:8443", true).map(|p| p.port), Some(3128));
        assert_eq!(shared.route("[::1]:9117", false), None);
        assert_eq!(shared.route("nas.lan", false), None);
        assert_eq!(shared.route("NAS.LAN:80", false), None);
        shared.set(None);
        assert_eq!(shared.route("tracker.example", true), None);
        let g = Global { proxy: http(1), bypass: vec!["x".into()], bypass_local: false };
        assert_eq!(Global::from_text(&g.text()), Ok(g));
    }

    #[test]
    fn hosts_split_with_the_schemes_port() {
        assert_eq!(split_host("a.example", true), ("a.example", 443));
        assert_eq!(split_host("a.example:8080", false), ("a.example", 8080));
        assert_eq!(split_host("[::1]:9", true), ("::1", 9));
        assert_eq!(split_host("[::1]", false), ("::1", 80));
    }

    #[test]
    fn each_protocols_limits_are_checked() {
        let p = |kind, user: &str, pass: &str| Proxy {
            kind,
            host: "h".into(),
            port: 1,
            username: user.into(),
            password: pass.into(),
        };
        assert_eq!(p(Kind::Http, "u", "p").problem(), None);
        assert_eq!(p(Kind::Http, "", "").problem(), None);
        assert!(p(Kind::Http, "u:x", "p").problem().is_some());
        assert!(p(Kind::Http, "", "p").problem().is_some());
        assert_eq!(p(Kind::Socks4, "u", "").problem(), None);
        assert!(p(Kind::Socks4, "u", "p").problem().is_some());
        assert_eq!(p(Kind::Socks5, "u", "p").problem(), None);
        assert!(p(Kind::Socks5, "u", "").problem().is_some());
        assert!(p(Kind::Socks5, &"u".repeat(256), "p").problem().is_some());
        assert!(Proxy { port: 0, ..p(Kind::Http, "", "") }.problem().is_some());
        assert!(!format!("{:?}", p(Kind::Socks5, "u", "secret")).contains("secret"));
        assert_eq!(
            [Kind::Http, Kind::Socks4, Kind::Socks5].map(|k| Kind::from_word(k.word())),
            [Some(Kind::Http), Some(Kind::Socks4), Some(Kind::Socks5)]
        );
    }
}

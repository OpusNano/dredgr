//! Proxies in dredgr's own API (PX-a2b, D-209): `/proxies`. A proxy carries the requests of the
//! indexers that share a tag with it (the one of lowest id, when several do; a proxy without
//! tags carries nothing: Prowlarr's rule, D-207 (3)); a config file's proxy carries the file's
//! indexers it names. Kept in the store (`store::proxies`) and in `System::proxies`; a change
//! rebuilds, under the edit lock, the indexers whose proxy it changes (`Indexer::through`,
//! taking over their back-off, session and uses), so the next request goes the new way.
//! A password is written and never shown.

use std::sync::Arc;

use hyper::StatusCode;

use super::{Call, NoContent, Problem};
use crate::config::Source;
use crate::openapi::{api_enum, api_input, api_object};
use crate::proxy::{Configured, Kind, Proxies};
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
    /// A proxy that carries indexers' requests to their sites (searches, logins, grabs, caps).
    pub struct Proxy {
        /// The proxy's id, given by dredgr (or the config file) and never given again: when
        /// several proxies share tags with an indexer, the one of lowest id carries it.
        pub id: u32,
        pub name: String,
        pub kind: ProxyKind,
        /// A name or an IP address (an IPv6 one without brackets).
        pub host: String,
        pub port: u16,
        /// The user name sent to the proxy; empty: none.
        pub username: String,
        /// Whether a password is set (it is never shown).
        pub password_set: bool,
        /// The tags it holds, by id (`/tags`): it carries the indexers sharing one of them.
        pub tags: Vec<u32>,
        /// The indexers the config file names for it (the file's indexers hold no tags); empty
        /// for the API's proxies.
        pub named_indexer_ids: Vec<u32>,
        /// The indexers it carries now, by id: those it binds that no proxy of lower id binds.
        pub indexer_ids: Vec<u32>,
        pub source: ProxySource,
    }
}

api_input! {
    /// A proxy as it should be: a new one, or every value of one to change, except the
    /// password, which is kept unless given.
    pub struct ProxyInput {
        /// What to call it; no other proxy may have the same name (letter case aside).
        pub name: String,
        pub kind: ProxyKind,
        /// A name or an IP address, without a scheme, port or path.
        pub host: String,
        pub port: u16,
        /// Left out or empty: none. An HTTP proxy's cannot hold `:`.
        pub username: Option<String>,
        /// Left out or null keeps the one the proxy has (none for a new proxy); empty: none.
        /// SOCKS4 takes none; SOCKS5 takes a user name and a password together.
        pub password: Option<String>,
        /// Tag ids (`/tags`); each must exist. Left out for none: a proxy without tags carries
        /// nothing.
        pub tags: Option<Vec<u32>>,
    }
}

fn proxy_of(p: &Configured, all: &Proxies, call: &Call) -> Proxy {
    let mut carried: Vec<u32> = call.state.config.with(|c| c.indexers.values().filter(|ix| all.carrying(ix.id, &ix.cfg.tags).is_some_and(|q| q.id == p.id)).map(|ix| ix.id).collect());
    carried.sort_unstable();
    Proxy {
        id: p.id,
        name: p.name.clone(),
        kind: match p.proxy.kind {
            Kind::Http => ProxyKind::Http,
            Kind::Socks4 => ProxyKind::Socks4,
            Kind::Socks5 => ProxyKind::Socks5,
        },
        host: p.proxy.host.clone(),
        port: p.proxy.port,
        username: p.proxy.username.clone(),
        password_set: !p.proxy.password.is_empty(),
        tags: p.tags.clone(),
        named_indexer_ids: p.indexers.clone(),
        indexer_ids: carried,
        source: if p.source == Source::File { ProxySource::File } else { ProxySource::Api },
    }
}

fn bad(detail: impl Into<String>) -> Problem {
    Problem::new(StatusCode::BAD_REQUEST, detail)
}

/// The proxy `input` describes, checked; `current` is the one it changes.
fn configure(input: ProxyInput, current: Option<&Configured>) -> Result<Configured, Problem> {
    let name = input.name.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err(bad("name: give the proxy a name, without control characters."));
    }
    let host = input.host.trim();
    // An IPv6 address may come in brackets, as in a URL.
    let host = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).filter(|h| h.parse::<std::net::Ipv6Addr>().is_ok()).unwrap_or(host);
    let proxy = crate::proxy::Proxy {
        kind: match input.kind {
            ProxyKind::Http => Kind::Http,
            ProxyKind::Socks4 => Kind::Socks4,
            ProxyKind::Socks5 => Kind::Socks5,
        },
        host: host.to_string(),
        port: input.port,
        username: input.username.unwrap_or_default(),
        password: match input.password {
            Some(p) => p,
            None => current.map(|c| c.proxy.password.clone()).unwrap_or_default(),
        },
    };
    if let Some(why) = proxy.problem() {
        return Err(bad(format!("{why}.")));
    }
    let mut tags = input.tags.unwrap_or_default();
    tags.sort_unstable();
    tags.dedup();
    Ok(Configured { id: current.map_or(0, |c| c.id), name: name.to_string(), proxy, tags, indexers: Vec::new(), source: Source::Api })
}

/// What a route asks of the store.
enum Op {
    Save(Configured, bool),
    Delete(u32),
}

fn failed(e: impl std::fmt::Display) -> Problem {
    eprintln!("dredgr: proxies in the store: {e}");
    Problem::new(StatusCode::INTERNAL_SERVER_ERROR, "The store refused the work; dredgr's log says why. Nothing was changed.")
}

fn missing(raw: impl std::fmt::Display) -> Problem {
    Problem::new(StatusCode::NOT_FOUND, format!("No proxy has the id {raw}."))
}

/// The id the path names; 404 when it cannot be one.
fn id_of(call: &Call) -> Result<u32, Problem> {
    let raw = call.param("id");
    raw.parse::<u32>().ok().filter(|_| !raw.starts_with('+')).ok_or_else(|| missing(raw))
}

/// Run `op` on the store's writer (one call for every route, D-165): the id of the proxy saved
/// or deleted and the proxies as the store then holds them; None when the proxy it names is
/// not there.
async fn run(call: &Call, op: Op) -> Result<Option<(u32, Vec<Configured>)>, Problem> {
    let store = super::indexers::store_of(call)?;
    let done = store
        .call(move |c| {
            use crate::store::proxies as stored;
            let found = match op {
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
        Err(Error::NameTaken(other)) => Err(Problem::new(StatusCode::CONFLICT, format!("name: proxy {other} has this name."))),
        Err(Error::UnknownTag(tag)) => Err(bad(format!("tags: no tag has the id {tag}; `/tags` lists them."))),
        Err(Error::File(id)) => Err(from_file(id)),
        Err(e) => Err(failed(e)),
    }
}

fn from_file(id: u32) -> Problem {
    Problem::new(StatusCode::CONFLICT, format!("Proxy {id} is listed in the config file, which is written to dredgr's store at each start: change or remove it there, then restart dredgr."))
}

/// Put `all` in use: the indexers whose proxy it changes rebuilt and swapped in, then compiled
/// (their definitions are compiled anew, as after a change of the indexer). Under the edit lock.
async fn rebind(call: &Call, all: Proxies) {
    let sys = &call.state.system;
    let old = std::mem::replace(&mut *sys.proxies.lock().expect("proxies lock"), all);
    let changed: Vec<Arc<crate::indexer::Indexer>> = {
        let new = sys.proxies.lock().expect("proxies lock");
        let route = |p: &Proxies, ix: &crate::indexer::Indexer| p.carrying(ix.id, &ix.cfg.tags).map(|c| c.proxy.clone());
        call.state.config.with(|c| c.indexers.values().filter(|ix| route(&old, ix) != route(&new, ix)).cloned().collect())
    };
    let mut rebuilt = Vec::with_capacity(changed.len());
    for ix in changed {
        let new = super::indexers::build(call, ix.cfg.clone(), Some(&ix));
        super::indexers::swap(call, new.id, Some(Arc::clone(&new)));
        rebuilt.push(new);
    }
    for ix in rebuilt {
        eprintln!("dredgr: indexer {} ({}) now reaches its site {}", ix.id, ix.name, call.state.system.proxy_for(&ix.cfg).map_or_else(|| "straight".to_string(), |p| format!("through the {} proxy {}", p.kind.word(), p.address())));
        super::indexers::compile(&ix).await;
    }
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
async fn save(call: Call, input: ProxyInput, change: bool) -> Result<Proxy, Problem> {
    let _edit = call.state.system.edit.lock().await;
    let current = if change {
        let id = id_of(&call)?;
        let held = call.state.system.proxies.lock().expect("proxies lock").all().iter().find(|p| p.id == id).cloned();
        match held {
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
    let (id, all) = run(&call, Op::Save(p.clone(), change)).await?.ok_or_else(|| missing(p.id))?;
    rebind(&call, Proxies::new(all)).await;
    let saved = shown(&call, |q| q.id == id).pop().ok_or_else(|| missing(id))?;
    eprintln!("dredgr: proxy {} ({}) {} through the API", saved.id, saved.name, if change { "changed" } else { "added" });
    Ok(saved)
}

pub(super) async fn delete_proxy(call: Call) -> Result<NoContent, Problem> {
    let id = id_of(&call)?;
    let _edit = call.state.system.edit.lock().await;
    let (_, all) = run(&call, Op::Delete(id)).await?.ok_or_else(|| missing(id))?;
    rebind(&call, Proxies::new(all)).await;
    eprintln!("dredgr: proxy {id} deleted through the API");
    Ok(NoContent)
}

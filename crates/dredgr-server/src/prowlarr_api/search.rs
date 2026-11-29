//! `GET /api/v1/search` in Prowlarr's shape (V12-a5, D-401): what mobile apps and dashboards
//! search through. Each indexer is searched as dredgr's own aggregate search searches it
//! (`crate::native::search::one`: the same back-off, limits, sharing, counting and deadline), the
//! parts gathered into one list of Prowlarr's ReleaseResource, indexer by indexer in id order.
//!
//! As recorded (`verify/golden/<prowlarr>/api/api.json`): `query` may carry Prowlarr's search
//! tokens (`{ImdbId:tt0111161} {Season:2}`, its docs' `{VariableName:SearchValue}`); `type`
//! other than `tvsearch`, `movie`, `music`, `book` is a basic search; `indexerIds` -1 every
//! usenet indexer switched on, -2 every torrent one, none every one; an indexer that fails while
//! searched is left out of the list (its status and the health checks say it), but when none of
//! the selected can be asked (switched off, in back-off, at its query limit, no such id) the
//! answer is Prowlarr's 400 "Search failed due to all selected indexers being unavailable", its
//! `description` naming why each could not (`verify/EXPLAINED.toml`: `prowlarr-api-search`).
//! Searches through this route are counted under "Prowlarr", as Prowlarr counts its own.
//!
//! `POST /api/v1/search` sends a release to a download client in Prowlarr; dredgr has none (out
//! of scope), so it answers as Prowlarr does without one: 500, saying so.

use std::sync::Arc;

use dredgr_engine::categories::{STANDARD, parent};
use dredgr_engine::search::SearchType;
use hyper::HeaderMap;
use hyper::header::HOST;
use serde::Serialize;
use serde_json::{Value, json};

use super::stats::invalid;
use crate::api::State;
use crate::indexer::Indexer;
use crate::limits::Use;
use crate::native::search::{SearchIndexer, SearchRelease, SearchStatus, one, words};
use crate::openapi::DateTime;

/// Prowlarr's message when no selected indexer can be asked (recorded).
pub(super) const UNAVAILABLE: &str = "Search failed due to all selected indexers being unavailable";

/// The tokens of Prowlarr's search syntax (`{Name:value}` in `query`, names in any letter case)
/// and the feed parameter each sets.
const TOKENS: &[(&str, &str)] = &[
    ("imdbid", "imdbid"),
    ("tmdbid", "tmdbid"),
    ("tvdbid", "tvdbid"),
    ("tvmazeid", "tvmazeid"),
    ("traktid", "traktid"),
    ("doubanid", "doubanid"),
    ("rid", "rid"),
    ("tvrageid", "rid"),
    ("season", "season"),
    ("episode", "ep"),
    ("ep", "ep"),
    ("year", "year"),
    ("genre", "genre"),
    ("artist", "artist"),
    ("album", "album"),
    ("label", "label"),
    ("track", "track"),
    ("author", "author"),
    ("title", "title"),
    ("publisher", "publisher"),
];

/// A category of a release as Prowlarr writes it: a standard one with its name (a parent with
/// all its subcategories), a site's own with its id alone (recorded: `{"id":105000,
/// "subCategories":[]}`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReleaseCategory {
    id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'static str>,
    sub_categories: Vec<ReleaseCategory>,
}

/// Prowlarr's ReleaseResource, the fields dredgr has; the ids and counters it writes as 0 when
/// unknown written so, the rest left out when unknown, as Prowlarr leaves out its nulls.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ReleaseResource {
    guid: String,
    age: i64,
    age_hours: f64,
    age_minutes: f64,
    size: i64,
    files: u64,
    grabs: u64,
    indexer_id: u32,
    indexer: String,
    title: String,
    sort_title: String,
    imdb_id: u64,
    tmdb_id: u64,
    tvdb_id: u64,
    tv_maze_id: u64,
    publish_date: DateTime,
    #[serde(skip_serializing_if = "Option::is_none")]
    download_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    info_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    poster_url: Option<String>,
    indexer_flags: Vec<String>,
    categories: Vec<ReleaseCategory>,
    #[serde(skip_serializing_if = "Option::is_none")]
    magnet_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    info_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    seeders: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    leechers: Option<u64>,
    protocol: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_name: Option<String>,
}

/// `query` split into its term and its tokens' feed parameters: `{ImdbId:tt1} the term` is
/// `("the term", [("imdbid", "tt1")])`. A brace that is not a known token stays in the term.
pub(super) fn tokens(query: &str) -> (Option<String>, Vec<(&'static str, String)>) {
    let mut term = String::new();
    let mut found = Vec::new();
    let mut rest = query;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let token = after.find('}').and_then(|close| {
            let (name, value) = after[..close].split_once(':')?;
            let feed = TOKENS.iter().find(|(t, _)| t.eq_ignore_ascii_case(name.trim()))?.1;
            Some((feed, value.trim().to_string(), close))
        });
        match token {
            Some((feed, value, close)) => {
                term.push_str(&rest[..open]);
                term.push(' ');
                if !value.is_empty() {
                    found.push((feed, value));
                }
                rest = &after[close + 1..];
            }
            None => {
                term.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    term.push_str(rest);
    let term = term.split_whitespace().collect::<Vec<_>>().join(" ");
    ((!term.is_empty()).then_some(term), found)
}

/// The category objects of a release's ids.
fn categories(ids: &[u32]) -> Vec<ReleaseCategory> {
    let name = |id: u32| STANDARD.iter().find(|(i, _)| *i == id).map(|(_, n)| *n);
    ids.iter()
        .map(|&id| {
            let subs = if name(id).is_some() && parent(id) == id {
                STANDARD.iter().filter(|(i, _)| *i != id && parent(*i) == id).map(|&(i, n)| ReleaseCategory { id: i, name: Some(n), sub_categories: Vec::new() }).collect()
            } else {
                Vec::new()
            };
            ReleaseCategory { id, name: name(id), sub_categories: subs }
        })
        .collect()
}

/// A release of `part` as Prowlarr's resource, its age at `now_ms`.
fn resource(part: &SearchIndexer, r: SearchRelease, now_ms: i64) -> ReleaseResource {
    let usenet = matches!(part.protocol, crate::native::search::SearchProtocol::Usenet);
    let published_ms = r.publish_date.0.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let minutes = (now_ms - published_ms) as f64 / 60_000.0;
    let ext = if usenet { "nzb" } else { "torrent" };
    ReleaseResource {
        guid: r.guid,
        age: (now_ms - published_ms).div_euclid(86_400_000),
        age_hours: minutes / 60.0,
        age_minutes: minutes,
        size: r.size.unwrap_or(0),
        files: r.files.unwrap_or(0),
        grabs: r.grabs.unwrap_or(0),
        indexer_id: part.id,
        indexer: part.name.clone(),
        sort_title: r.title.to_lowercase(),
        file_name: r.download_url.is_some().then(|| format!("{}.{ext}", r.title)),
        title: r.title,
        imdb_id: r.imdb_id.unwrap_or(0),
        tmdb_id: r.tmdb_id.unwrap_or(0),
        tvdb_id: r.tvdb_id.unwrap_or(0),
        tv_maze_id: r.tv_maze_id.unwrap_or(0),
        publish_date: r.publish_date,
        download_url: r.download_url,
        info_url: r.info_url,
        poster_url: r.poster_url,
        indexer_flags: r.indexer_flags,
        categories: categories(&r.categories),
        magnet_url: r.magnet_url,
        // A torrent's hash, empty when the site gives none (recorded); none for usenet.
        info_hash: (!usenet).then(|| r.info_hash.unwrap_or_default()),
        seeders: r.seeders,
        leechers: r.leechers.or_else(|| r.peers.zip(r.seeders).map(|(p, s)| p.saturating_sub(s))),
        protocol: if usenet { "usenet" } else { "torrent" },
    }
}

/// The indexers `ids` select (none: every one switched on), each once in id order, and why each
/// selected one cannot be asked now.
fn selected(state: &State, ids: &[i64]) -> (Vec<Arc<Indexer>>, Vec<String>) {
    let all = state.config.with(|c| c.indexers.values().cloned().collect::<Vec<_>>());
    let mut out: Vec<Arc<Indexer>> = Vec::new();
    let mut why = Vec::new();
    for &id in ids {
        match id {
            -1 | -2 => {
                let usenet = id == -1;
                let n = out.len();
                out.extend(all.iter().filter(|ix| ix.cfg.options.enable && ix.is_usenet() == usenet).cloned());
                if out.len() == n {
                    why.push(format!("{id}: no {} indexer is switched on", if usenet { "usenet" } else { "torrent" }));
                }
            }
            _ => match all.iter().find(|ix| i64::from(ix.id) == id) {
                Some(ix) => out.push(Arc::clone(ix)),
                None => why.push(format!("{id}: no indexer has this id")),
            },
        }
    }
    if ids.is_empty() {
        out = all.into_iter().filter(|ix| ix.cfg.options.enable).collect();
        if out.is_empty() {
            why.push("no indexer is switched on".into());
        }
    }
    out.sort_unstable_by_key(|ix| ix.id);
    out.dedup_by_key(|ix| ix.id);
    let now_ms = state.now_ms();
    out.retain(|ix| {
        let reason = if !ix.cfg.options.enable {
            Some("switched off".to_string())
        } else if let Some(refused) = ix.over_limit(Use::Query, now_ms.s()) {
            Some(refused.text())
        } else {
            ix.disabled(now_ms).map(|(left, _)| format!("in back-off after recent failures for {} s more", left.max(1)))
        };
        if let Some(r) = &reason {
            why.push(format!("{} ({}): {r}", ix.name, ix.id));
        }
        reason.is_none()
    });
    (out, why)
}

/// `GET /api/v1/search`: the releases, or (status, body) for a request refused.
pub(super) async fn search(state: &Arc<State>, query: Option<&str>, headers: &HeaderMap) -> Result<Vec<ReleaseResource>, (u16, Value)> {
    let text = query.unwrap_or("");
    let p = crate::api::params(query);
    let list = |name: &str| -> Result<Vec<i64>, (u16, Value)> { words(text, name).iter().map(|v| v.parse::<i64>().map_err(|_| (400, invalid(name, v)))).collect() };
    let ids = list("indexerIds")?;
    let cats = list("categories")?;
    let mut feed = std::collections::HashMap::new();
    for name in ["limit", "offset"] {
        if let Some(v) = p.get(name).filter(|v| !v.trim().is_empty()) {
            let n = v.trim().parse::<i64>().map_err(|_| (400, invalid(name, v)))?;
            if let Ok(n) = u32::try_from(n) {
                feed.insert(name.to_string(), n.to_string());
            }
        }
    }
    let (term, found) = tokens(p.get("query").map_or("", String::as_str));
    if let Some(term) = term {
        feed.insert("q".into(), term);
    }
    for (name, value) in found {
        feed.insert(name.into(), value);
    }
    let cats: Vec<String> = cats.iter().filter(|&&c| c > 0).map(i64::to_string).collect();
    feed.insert("cat".into(), cats.join(","));
    let kind = match p.get("type").map(|t| t.to_ascii_lowercase()).as_deref() {
        Some("tvsearch") => SearchType::Tv,
        Some("movie") => SearchType::Movie,
        Some("music") => SearchType::Music,
        Some("book") => SearchType::Book,
        _ => SearchType::Search,
    };
    let q = crate::api::query_from(&feed, kind);
    let (indexers, why) = selected(state, &ids);
    if indexers.is_empty() {
        return Err((400, json!({ "message": UNAVAILABLE, "description": format!("No selected indexer can be asked now: {}.", why.join("; ")) })));
    }
    let host = headers.get(HOST).and_then(|v| v.to_str().ok()).unwrap_or("localhost");
    let link_root = format!("http://{host}{}", state.url_base);
    let started = std::time::Instant::now();
    let deadline = tokio::time::Instant::now() + state.deadline.get();
    let mut parts = tokio::task::JoinSet::new();
    for ix in indexers {
        let (state, q, link_root) = (Arc::clone(state), q.clone(), link_root.clone());
        parts.spawn(async move { one(&state, &ix, &q, &link_root, "Prowlarr".into(), started, deadline).await });
    }
    let mut done = Vec::new();
    while let Some(part) = parts.join_next().await {
        if let Ok(part) = part {
            done.push(part);
        }
    }
    done.sort_unstable_by_key(|p| p.id);
    let now_ms = state.now_ms().0;
    let mut out = Vec::new();
    for mut part in done {
        if !matches!(part.status, SearchStatus::Ok) {
            continue;
        }
        let releases = std::mem::take(&mut part.releases);
        out.extend(releases.into_iter().map(|r| resource(&part, r, now_ms)));
    }
    Ok(out)
}

/// `POST /api/v1/search`: Prowlarr sends the release to a download client; dredgr has none.
pub(super) fn grab_refused() -> Value {
    json!({
        "message": "dredgr does not send releases to download clients (out of its scope): get the release through its downloadUrl.",
        "description": "Download clients are not part of dredgr; the apps grab through the download links of the search's releases.",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prowlarrs_search_tokens() {
        assert_eq!(tokens("{ImdbId:tt0111161}"), (None, vec![("imdbid", "tt0111161".to_string())]));
        assert_eq!(tokens("the show {tvdbid:71663} {Season:32}{Episode:1}"), (Some("the show".into()), vec![("tvdbid", "71663".into()), ("season", "32".into()), ("ep", "1".into())]));
        // Not a token: kept in the term, as typed.
        assert_eq!(tokens("a {b} c {Nope:1} {Year:"), (Some("a {b} c {Nope:1} {Year:".into()), vec![]));
        assert_eq!(tokens("  "), (None, vec![]));
    }

    #[test]
    fn categories_as_prowlarr_writes_them() {
        let got = serde_json::to_value(categories(&[5000, 5040, 105000])).expect("json");
        assert_eq!(got[0]["name"], "TV");
        assert_eq!(got[0]["subCategories"].as_array().map(Vec::len), Some(10));
        assert_eq!(got[0]["subCategories"][0], json!({"id": 5010, "name": "TV/WEB-DL", "subCategories": []}));
        assert_eq!(got[1], json!({"id": 5040, "name": "TV/HD", "subCategories": []}));
        assert_eq!(got[2], json!({"id": 105000, "subCategories": []}));
    }
}

//! `GET /api/v1/health` and `GET /api/v1/indexerstats` in Prowlarr's shapes,
//! from dredgr's own health checks (`crate::native::health`) and history summary
//! (`crate::store::history::summary`). Homepage's Prowlarr widget sums the four counters of
//! `indexers` (`numberOfGrabs`, `numberOfQueries`, `numberOfFailedGrabs`,
//! `numberOfFailedQueries`).

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Value, json};

use crate::api::State;
use crate::store::history::{Events, Tally};

/// Prowlarr's HealthResource, without `wikiUrl` (Prowlarr's points into its own wiki; it leaves
/// the key out when it has none) and `id` (0, left out as recorded).
#[derive(Serialize)]
pub(super) struct HealthResource {
    source: &'static str,
    r#type: &'static str,
    message: String,
}

/// `GET /api/v1/health`: the issues as they stand now (Prowlarr shows those of its last check, run
/// every few minutes), most severe first; `source` the name of Prowlarr's check that finds the
/// same, as the webhooks' `type` (`crate::webhook::source`).
pub(super) async fn health(state: &State) -> Result<Vec<HealthResource>, crate::native::Problem> {
    use crate::native::health::HealthLevel;
    let issues = crate::native::health::issues(state).await?;
    Ok(issues
        .into_iter()
        .map(|i| HealthResource {
            source: crate::webhook::source(i.check),
            r#type: match i.level {
                HealthLevel::Error => "error",
                HealthLevel::Warning => "warning",
                HealthLevel::Notice => "notice",
            },
            message: i.message,
        })
        .collect())
}

/// Prowlarr's IndexerStatsResource (its `id`, always 0, left out as recorded).
#[derive(Serialize, Default)]
pub(super) struct IndexerStatsResource {
    indexers: Vec<IndexerStatistics>,
    #[serde(rename = "userAgents")]
    user_agents: Vec<Counted>,
    /// By the name of the requesting host: dredgr's history keeps no client address, so none
    /// (`verify/EXPLAINED.toml`: `prowlarr-api-indexerstats`).
    hosts: Vec<Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct IndexerStatistics {
    indexer_id: u32,
    indexer_name: String,
    average_response_time: u64,
    average_grab_response_time: u64,
    number_of_queries: u64,
    number_of_grabs: u64,
    number_of_rss_queries: u64,
    number_of_auth_queries: u64,
    number_of_failed_queries: u64,
    number_of_failed_grabs: u64,
    number_of_failed_rss_queries: u64,
    number_of_failed_auth_queries: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Counted {
    user_agent: String,
    number_of_queries: u64,
    number_of_grabs: u64,
}

/// A query parameter refused, in the shape of Prowlarr's (ASP.NET's) validation answer: 400 with
/// `{errors: {<name>: [...]}, status, title, type}` (its `traceId` left out).
pub(super) fn invalid(name: &str, value: &str) -> Value {
    json!({
        "errors": { name: [format!("The value '{value}' is not valid.")] },
        "status": 400,
        "title": "One or more validation errors occurred.",
        "type": "https://tools.ietf.org/html/rfc9110#section-15.5.1",
    })
}

/// A date as Prowlarr's binder takes it, in unix milliseconds: RFC 3339, or without a zone (as
/// UTC, which Prowlarr's history keeps), or a date alone (its midnight).
fn date(text: &str) -> Option<i64> {
    let t = text.trim();
    if t.len() == 10 {
        return crate::openapi::parse_rfc3339(&format!("{t}T00:00:00Z"));
    }
    crate::openapi::parse_rfc3339(t).or_else(|| crate::openapi::parse_rfc3339(&format!("{t}Z")))
}

/// `name`'s comma-separated values (empty ones skipped), each read by `read`; the first not read
/// is the error's value.
fn list<T>(
    p: &std::collections::HashMap<String, String>,
    name: &str,
    read: impl Fn(&str) -> Option<T>,
) -> Result<Option<Vec<T>>, Value> {
    let Some(v) = p.get(&name.to_ascii_lowercase()).filter(|v| !v.trim().is_empty()) else { return Ok(None) };
    v.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| read(s).ok_or_else(|| invalid(name, v)))
        .collect::<Result<Vec<T>, Value>>()
        .map(Some)
}

/// The label Prowlarr counts a request under, from the history's `source` (the `User-Agent`'s
/// product name): Prowlarr's rule for a grab's source (`crate::webhook::grab_source`), a browser
/// (`Mozilla/5.0 ...`) `Other` too.
fn agent(source: &str) -> String {
    if source == "Mozilla" { "Other".into() } else { crate::webhook::grab_source(Some(source)) }
}

fn mean(tallies: &[&Tally]) -> u64 {
    let (n, sum) = tallies.iter().map(|t| t.worked_ms()).fold((0, 0), |(n, s), (m, t)| (n + m, s + t));
    (sum + n / 2).checked_div(n).unwrap_or(0)
}

/// `GET /api/v1/indexerstats`: the history from `startDate` (all kept when left out) to `endDate`
/// (now), of the indexers configured now that are among `indexers` (ids), of `protocols`
/// (`torrent`, `usenet`) and have one of `tags` (ids), each when given. Queries are searches
/// with a term or an id, RSS those with neither; the mean times are of those that worked (0 when
/// none did), RSS searches in the queries' one. `numberOfAuthQueries`: dredgr's history keeps no
/// logins, so 0.
pub(super) async fn indexer_stats(state: &State, query: Option<&str>) -> Result<IndexerStatsResource, (u16, Value)> {
    let p = crate::api::params(query);
    let moment = |name: &str| match p.get(&name.to_ascii_lowercase()).filter(|v| !v.trim().is_empty()) {
        None => Ok(None),
        Some(v) => date(v).map(Some).ok_or_else(|| (400, invalid(name, v))),
    };
    let since = moment("startDate")?;
    let just_after_now = || state.now_ms().0 + 1;
    let until = moment("endDate")?.unwrap_or_else(just_after_now);
    let bad = |v| (400, v);
    let ids = list(&p, "indexers", |s| s.parse::<u32>().ok()).map_err(bad)?;
    let protocols = list(&p, "protocols", |s| ["torrent", "usenet"].into_iter().find(|w| w.eq_ignore_ascii_case(s)))
        .map_err(bad)?;
    let tags = list(&p, "tags", |s| s.parse::<u32>().ok()).map_err(bad)?;
    let picked: Vec<u32> = crate::native::indexers::indexers_by_id(state)
        .iter()
        .filter(|ix| ids.as_ref().is_none_or(|i| i.contains(&ix.id)))
        .filter(|ix| protocols.as_ref().is_none_or(|p| p.contains(&if ix.cfg.usenet() { "usenet" } else { "torrent" })))
        .filter(|ix| tags.as_ref().is_none_or(|t| ix.cfg.tags.iter().any(|g| t.contains(g))))
        .map(|ix| ix.id)
        .collect();
    if picked.is_empty() || since.is_some_and(|s| s >= until) {
        return Ok(IndexerStatsResource::default());
    }
    let failed = |detail: &str| (500, json!({ "message": detail }));
    let store = match &state.system.store {
        Some(s) if s.running() => s.clone(),
        _ => {
            return Err((
                503,
                json!({ "message": "The store has stopped: the history cannot be read. dredgr's log says why; restart dredgr." }),
            ));
        }
    };
    if let Some(saver) = &state.system.saver {
        saver.flush().await;
    }
    let summary = store.call(move |c| crate::store::history::summary(c, since, until, &picked)).await.map_err(|e| {
        crate::log!(Error, "summing the history: {e}");
        failed("The store could not read the history; dredgr's log says why.")
    })?;
    let mut agents: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let mut indexers = Vec::with_capacity(summary.indexers.len());
    for (id, (all, by_source)) in summary.indexers {
        let Some(ix) = state.indexer(id) else { continue };
        for (source, e) in by_source {
            let a = agents.entry(agent(&source)).or_default();
            a.0 += e.query.count + e.rss.count;
            a.1 += e.grab.count;
        }
        let Events { query, rss, grab } = &all;
        indexers.push(IndexerStatistics {
            indexer_id: id,
            indexer_name: ix.name.clone(),
            average_response_time: mean(&[query, rss]),
            average_grab_response_time: mean(&[grab]),
            number_of_queries: query.count,
            number_of_grabs: grab.count,
            number_of_rss_queries: rss.count,
            number_of_auth_queries: 0,
            number_of_failed_queries: query.failed,
            number_of_failed_grabs: grab.failed,
            number_of_failed_rss_queries: rss.failed,
            number_of_failed_auth_queries: 0,
        });
    }
    let mut user_agents: Vec<Counted> = agents
        .into_iter()
        .map(|(user_agent, (q, g))| Counted { user_agent, number_of_queries: q, number_of_grabs: g })
        .collect();
    user_agents.sort_by(|a, b| {
        b.number_of_queries
            .cmp(&a.number_of_queries)
            .then(b.number_of_grabs.cmp(&a.number_of_grabs))
            .then(a.user_agent.cmp(&b.user_agent))
    });
    Ok(IndexerStatsResource { indexers, user_agents, hosts: Vec::new() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_as_prowlarrs_binder_takes_them() {
        let day = crate::openapi::parse_rfc3339("2026-11-29T00:00:00Z");
        assert_eq!(date("2026-11-29"), day);
        assert_eq!(date("2026-11-29T00:00:00"), day);
        assert_eq!(date("2026-11-29 01:00:00+01:00"), day);
        assert_eq!(date("2026-11-29T00:00:00.000Z"), day);
        for bad in ["yesterday", "2026-13-01", "", "29/11/2026"] {
            assert_eq!(date(bad), None, "{bad}");
        }
    }

    #[test]
    fn user_agents_by_prowlarrs_rule() {
        for (source, label) in [
            ("Sonarr", "Sonarr"),
            ("curl", "curl"),
            ("Mozilla", "Other"),
            ("", "Other"),
            ("dredgr-rig", "Other"),
            ("Prowlarr", "Prowlarr"),
        ] {
            assert_eq!(agent(source), label, "{source}");
        }
    }

    #[test]
    fn lists_refuse_what_they_cannot_read() {
        let p = crate::api::params(Some("indexers=1,%202,&tags=x&protocols=Torrent"));
        assert_eq!(list(&p, "indexers", |s| s.parse::<u32>().ok()), Ok(Some(vec![1, 2])));
        assert_eq!(list(&p, "tags", |s| s.parse::<u32>().ok()), Err(invalid("tags", "x")));
        assert_eq!(
            list(&p, "protocols", |s| ["torrent", "usenet"].into_iter().find(|w| w.eq_ignore_ascii_case(s))),
            Ok(Some(vec!["torrent"]))
        );
        assert_eq!(list(&p, "startDate", |s| Some(s.len())), Ok(None));
    }
}

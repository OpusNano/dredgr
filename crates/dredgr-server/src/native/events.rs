//! Live updates (Known gaps): `GET /events`, server-sent events saying what
//! changed ([`crate::events`]), so a client reads a list again when it changed instead of
//! polling, and follows the log as it is written.
//!
//! The stream: `ready` first (and again after it fell behind: what it shows is read again);
//! `changed` naming the lists that moved, at once and then at most once a second ([`SPACING`]),
//! so a burst is one event; `sync` with each sync's outcome; `log` with each line written, from
//! the level the client asks; a comment every [`BEAT`] so a gone client (and a proxy's idle
//! limit) is met. It ends when the client goes, or when the process starts again.

use std::time::Duration;

use bytes::Bytes;
use hyper::header::{CACHE_CONTROL, CONTENT_TYPE, HeaderValue};
use hyper::{Response, StatusCode};
use tokio::time::Instant;

use super::logs::{LogEntry, Written};
use super::{Answer, Body, Call, Problem};
use crate::events::{Hub, List, Watch};
use crate::log::Level;
use crate::openapi::{Components, Schema, api_object};

/// The least time between two `changed` events of one stream.
const SPACING: Duration = Duration::from_secs(1);

/// A comment line at least this often.
const BEAT: Duration = Duration::from_secs(30);

/// Events written ahead of a slow client before the stream waits for it.
const AHEAD: usize = 16;

api_object! {
    /// `ready`: the stream is there. Changes before it were not announced on it: a client reads
    /// again each list it read longer ago than `ages` says the list changed; `missed`: every one.
    pub struct Ready {
        /// True when the stream fell behind and events were dropped (not on the first `ready`).
        pub missed: bool,
        /// Each list, with how long ago it last changed (or dredgr started, when it has not since).
        pub ages: Vec<ListAge>,
    }
}

api_object! {
    /// How long ago a list last changed.
    pub struct ListAge {
        pub list: List,
        /// Milliseconds.
        pub ms: u64,
    }
}

fn ready(hub: &Hub, missed: bool) -> Bytes {
    frame("ready", &Ready { missed, ages: hub.ages().into_iter().map(|(list, ms)| ListAge { list, ms }).collect() })
}

api_object! {
    /// `changed`: these lists changed since the last `changed` (or `ready`); read them again.
    pub struct Changed {
        pub lists: Vec<List>,
    }
}

api_object! {
    /// `sync`: an app was synced (automatically, on its schedule, or through the API).
    pub struct AppSynced {
        pub app_id: u32,
        /// What the sync wrote; null when it failed.
        pub report: Option<super::apps::SyncReport>,
        /// Why it failed, nothing written; null when it worked.
        pub failure: Option<String>,
    }
}

/// The answer: a stream of events.
pub struct Events {
    watch: Watch,
    /// The log followed, from this level.
    log: Option<(crate::log::Tail, Level)>,
}

impl Schema for Events {
    const CONTENT_TYPE: &'static str = "text/event-stream";

    fn schema(c: &mut Components) -> serde_json::Value {
        // The events' data, documented as components.
        for data in [<Ready as Schema>::schema, <Changed as Schema>::schema, <AppSynced as Schema>::schema, <LogEntry as Schema>::schema] {
            data(c);
        }
        serde_json::json!({
            "type": "string",
            "description": "Server-sent events, each `data` JSON on one line: `ready` (a `Ready`: how long ago each list changed) first; `changed` (a `Changed`) when lists changed, at once and then at most once a second, several changes in one; `sync` (an `AppSynced`) after each sync of an app; with `log`, `log` (a `LogEntry`) for each line written at that level or a more severe one; a comment line at least every 30 s. Events are not kept: a client that reconnects reads again what it shows.",
        })
    }
}

pub(super) async fn events(call: Call) -> Result<Events, Problem> {
    let log = match call.query.get("log") {
        None => None,
        Some(v) => Some(Level::from_word(v).ok_or_else(|| Problem::new(StatusCode::BAD_REQUEST, format!("log: {v:?} is not error, warn, info or debug.")))?),
    };
    // Watched from here: a change after this answer is announced on it.
    Ok(Events { watch: call.state.system.events().watch(), log: log.map(|l| (crate::log::tail(), l)) })
}

impl Body for Events {
    fn into_answer(self, status: u16) -> Answer {
        let (tx, rx) = tokio::sync::mpsc::channel(AHEAD);
        tokio::spawn(self.run(tx));
        let mut r = Response::new(crate::api::Reply::Pieces(rx));
        *r.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
        let h = r.headers_mut();
        h.insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
        h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        h.insert("x-accel-buffering", HeaderValue::from_static("no"));
        r
    }
}

/// An event as sent: its name, its data as JSON on one line, the blank line.
pub(crate) fn frame(name: &str, data: &impl serde::Serialize) -> Bytes {
    let mut out = format!("event: {name}\ndata: ").into_bytes();
    // Cannot fail: no maps with non-text keys, no failing `Serialize`.
    let _ = serde_json::to_writer(&mut out, data);
    out.extend_from_slice(b"\n\n");
    out.into()
}

/// Announce a sync's outcome (`sync`, and the apps and health changed), when someone watches.
pub(crate) fn synced(hub: &Hub, app_id: u32, outcome: &Result<crate::sync::run::Report, crate::sync::run::Failed>) {
    hub.changed(&[List::Apps, List::Health]);
    if !hub.watched() {
        return;
    }
    let (report, failure) = match outcome {
        Ok(r) => (Some(super::apps::SyncReport::from(r.clone())), None),
        Err(crate::sync::run::Failed::NoApp) => return,
        Err(e) => (None, Some(e.to_string())),
    };
    hub.send(frame("sync", &AppSynced { app_id, report, failure }));
}

/// The lists a successful change through route `path` (not a `GET`) touches. A tag's change
/// shows on whatever holds it; a restore or an import changes everything.
pub(super) fn touched(path: &str) -> &'static [List] {
    use List::*;
    // `/backups/{name}/restore` too.
    if path.ends_with("/restore") {
        return &List::ALL;
    }
    match path.trim_start_matches('/').split('/').next().unwrap_or("") {
        "settings" => &[Settings, Health],
        // The method and `required` are settings; the user is shown with them (`GET /auth`).
        "auth" => &[Settings],
        "definition-refresh" | "indexers" => &[Indexers, Health],
        "tags" => &[Tags, Indexers, Apps, Proxies, Webhooks],
        "proxies" => &[Proxies, Health],
        "apps" | "apptests" => &[Apps, Health],
        "syncprofiles" => &[SyncProfiles, Apps],
        "webhooks" => &[Webhooks, Health],
        "backups" => &[Backups, Health],
        "restore" | "import" => &List::ALL,
        // Tests an indexer it does not save: no list changes.
        "indexer-test" => &[],
        _ => &[],
    }
}

impl Events {
    async fn run(self, tx: tokio::sync::mpsc::Sender<Bytes>) {
        let Events { mut watch, mut log } = self;
        let put = |b: Bytes| {
            let tx = tx.clone();
            async move { tx.send(b).await.is_ok() }
        };
        let hub = watch.hub();
        if !put(ready(&hub, false)).await {
            return;
        }
        let mut waiting = 0u32;
        let mut next = Instant::now();
        let mut beat = Instant::now() + BEAT;
        loop {
            let woken = hub.woken();
            tokio::pin!(woken);
            woken.as_mut().enable();
            if hub.closed() {
                return;
            }
            waiting |= watch.moved();
            if waiting != 0 && Instant::now() >= next {
                if !put(frame("changed", &Changed { lists: List::of(std::mem::take(&mut waiting)) })).await {
                    return;
                }
                next = Instant::now() + SPACING;
                beat = Instant::now() + BEAT;
                continue;
            }
            let line = async {
                match &mut log {
                    Some((tail, least)) => loop {
                        match tail.next().await {
                            Ok(line) if line.level as u8 <= *least as u8 => break Ok(line),
                            Ok(_) => {}
                            Err(n) => break Err(n),
                        }
                    },
                    None => std::future::pending().await,
                }
            };
            let piece = tokio::select! {
                () = &mut woken => continue,
                () = tokio::time::sleep_until(next), if waiting != 0 => continue,
                () = tokio::time::sleep_until(beat) => Bytes::from_static(b":\n\n"),
                event = watch.event() => event.unwrap_or_else(|_| ready(&hub, true)),
                line = line => match line {
                    Ok(l) => frame("log", &LogEntry { at: Written::at(l.at_ms), level: l.level, message: l.message.to_string() }),
                    Err(_) => ready(&hub, true),
                },
                () = tx.closed() => return,
            };
            if !put(piece).await {
                return;
            }
            beat = Instant::now() + BEAT;
        }
    }
}

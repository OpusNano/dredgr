//! dredgr's log in its own API: `GET /logs`, the newest entries first, read from
//! the files (`crate::log::read`).

use hyper::StatusCode;

use super::{Call, Problem};
use crate::log::Level;
use crate::log::read::Cursor;
use crate::openapi::{Components, Schema, api_object};

const LIMIT_DEFAULT: u32 = 100;
const LIMIT_MOST: u32 = 1000;

api_object! {
    /// A page of the log, newest first.
    pub struct Logs {
        pub entries: Vec<LogEntry>,
        /// The `before` that asks for the next (older) page; null when no older entry is left.
        pub next: Option<String>,
    }
}

/// When an entry was written: RFC 3339 in UTC to the millisecond, as in the file.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Written(String);

impl Written {
    /// `at_ms` (milliseconds since 1970) as the file writes it.
    pub(super) fn at(at_ms: i64) -> Written {
        let mut at = String::with_capacity(24);
        crate::log::push_time(&mut at, at_ms);
        Written(at)
    }
}

impl Schema for Written {
    fn schema(_: &mut Components) -> serde_json::Value {
        serde_json::json!({ "type": "string", "format": "date-time", "description": "When it was written: RFC 3339 in UTC to the millisecond (`2026-11-18T12:34:56.789Z`), as in the file." })
    }
}

api_object! {
    /// One entry of the log, as written to its file and to stdout.
    pub struct LogEntry {
        pub at: Written,
        pub level: Level,
        /// The message; a message of several lines has them separated by `\n`.
        pub message: String,
    }
}

pub(super) async fn list_logs(call: Call) -> Result<Logs, Problem> {
    let bad = |detail: String| Problem::new(StatusCode::BAD_REQUEST, detail);
    let least = match call.query.get("level") {
        None => Level::Debug,
        Some(v) => {
            Level::from_word(v).ok_or_else(|| bad(format!("level: {v:?} is not error, warn, info or debug.")))?
        }
    };
    let before = match call.query.get("before") {
        None => None,
        Some(v) => Some(Cursor::parse(v).ok_or_else(|| bad(format!("before: {v:?} is not a page's `next`.")))?),
    };
    let limit = match call.query.get("limit") {
        None => LIMIT_DEFAULT,
        Some(v) => v
            .parse::<u32>()
            .ok()
            .filter(|n| (1..=LIMIT_MOST).contains(n))
            .ok_or_else(|| bad(format!("limit: {v:?} is not a whole number from 1 to {LIMIT_MOST}.")))?,
    };
    let dir = crate::log::read::folder(&call.state.system.data_dir);
    let read = tokio::task::spawn_blocking(move || {
        let page = crate::log::read::read(&dir, before, least, limit as usize);
        (dir, page)
    });
    let page = match read.await {
        Ok((_, Ok(page))) => page,
        Ok((dir, Err(e))) => {
            crate::log!(Error, "reading the log in {}: {e}", dir.display());
            return Err(Problem::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("The log files in {} could not be read: {e}.", dir.display()),
            ));
        }
        Err(e) => return Err(Problem::new(StatusCode::INTERNAL_SERVER_ERROR, format!("Reading the log failed: {e}."))),
    };
    let entries =
        page.entries.into_iter().map(|e| LogEntry { at: Written::at(e.at_ms), level: e.level, message: e.message });
    Ok(Logs { entries: entries.collect(), next: page.next.map(Cursor::text) })
}

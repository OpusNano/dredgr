//! An indexer's query and grab limits (SY-e2, D-186; Prowlarr's rule as recorded, D-185):
//! at most `query_limit` queries and `grab_limit` grabs in the last hour or day, counted back
//! from now (a rolling window, not the calendar hour or day).
//!
//! - What counts: every query let through (searches of every kind, RSS, paging, both feed
//!   paths, failed ones too), dated when it ends; every grab let through (files and magnets).
//!   Not caps, not the indexer's test, not a refused request.
//! - At the limit every feed request (caps included) and every grab is answered 429 with
//!   Prowlarr's text and a `Retry-After` of the seconds until the limit-th newest counted
//!   request leaves the window; the site is not asked. No back-off, no health issue.
//! - The last day's uses are kept whether a limit is set or not, so a limit set later counts
//!   the past (Prowlarr's history does); they survive an API change of the indexer (shared with
//!   the indexer that replaces it) and a restart (`store::uses`, written by the idle sweep).

use std::collections::VecDeque;

use crate::config::{IndexerOptions, LimitsUnit};

/// What a use counts against.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Use {
    Query,
    Grab,
}

impl Use {
    /// The word in Prowlarr's answer ("Indexer Query Limit", "Indexer Grab Limit").
    pub fn word(self) -> &'static str {
        match self {
            Use::Query => "Query",
            Use::Grab => "Grab",
        }
    }
}

/// How long uses are kept: the longest window.
pub const KEPT_S: i64 = 86_400;

/// The most uses of one kind an indexer keeps: far more than a day of requests with the hosts'
/// spacing (43,200 at one every 2 s), so only a runaway client reaches it; past it the oldest go.
const MOST: usize = 1 << 17;

/// An indexer's counted uses of the last [`KEPT_S`]: unix seconds, oldest first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Uses {
    pub queries: VecDeque<i64>,
    pub grabs: VecDeque<i64>,
}

/// A refusal: the limit reached, its window, and the seconds until a request may go again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused {
    pub kind: Use,
    pub limit: u32,
    pub unit: LimitsUnit,
    pub retry_after: u64,
}

impl Refused {
    /// Prowlarr's text (observed, D-185).
    pub fn text(&self) -> String {
        format!("User configurable Indexer {} Limit of {} in last {} hour(s) reached.", self.kind.word(), self.limit, self.unit.seconds() / 3600)
    }
}

impl Uses {
    fn of(&self, kind: Use) -> &VecDeque<i64> {
        match kind {
            Use::Query => &self.queries,
            Use::Grab => &self.grabs,
        }
    }

    /// Count a use that ended at `at`; uses older than [`KEPT_S`] before it are dropped.
    pub fn note(&mut self, kind: Use, at: i64) {
        let list = match kind {
            Use::Query => &mut self.queries,
            Use::Grab => &mut self.grabs,
        };
        while list.front().is_some_and(|&t| t <= at - KEPT_S) || list.len() >= MOST {
            list.pop_front();
        }
        // Uses end nearly in order: the place is found from the back.
        let i = list.iter().rposition(|&t| t <= at).map_or(0, |i| i + 1);
        list.insert(i, at);
    }

    /// Whether a request of `kind` at `now` is refused by `options`' limit, and if so for how
    /// long.
    pub fn refused(&self, kind: Use, now: i64, options: &IndexerOptions) -> Option<Refused> {
        let limit = match kind {
            Use::Query => options.query_limit,
            Use::Grab => options.grab_limit,
        }?;
        let window = options.limits_unit.seconds();
        let list = self.of(kind);
        let inside = list.len() - list.partition_point(|&t| t <= now - window);
        if inside < limit as usize {
            return None;
        }
        // The limit-th newest: once it leaves the window, one fewer than the limit is inside.
        let t = list[list.len() - limit as usize];
        Some(Refused { kind, limit, unit: options.limits_unit, retry_after: (t + window - now).max(1) as u64 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(query: Option<u32>, grab: Option<u32>, unit: LimitsUnit) -> IndexerOptions {
        IndexerOptions { query_limit: query, grab_limit: grab, limits_unit: unit, ..IndexerOptions::default() }
    }

    /// The window counts back from now; `Retry-After` is when the limit-th newest leaves it; no
    /// limit refuses nothing; the two kinds count apart.
    #[test]
    fn a_rolling_window_and_its_retry_after() {
        let mut u = Uses::default();
        let hour = opts(Some(3), Some(1), LimitsUnit::Hour);
        for at in [1000, 1200, 1300] {
            assert_eq!(u.refused(Use::Query, at, &hour), None);
            u.note(Use::Query, at);
        }
        let r = u.refused(Use::Query, 1400, &hour).expect("at the limit");
        assert_eq!((r.retry_after, r.text()), (1000 + 3600 - 1400, "User configurable Indexer Query Limit of 3 in last 1 hour(s) reached.".to_string()));
        assert_eq!(u.refused(Use::Query, 4599, &hour).map(|r| r.retry_after), Some(1));
        assert_eq!(u.refused(Use::Query, 4600, &hour), None, "the first an hour old");
        assert_eq!(u.refused(Use::Grab, 1400, &hour), None, "grabs count apart");
        assert_eq!(u.refused(Use::Query, 1400, &opts(None, Some(1), LimitsUnit::Hour)), None, "no limit");
        // A day counts what an hour no longer does; the limit 2 waits for the second newest.
        let day = opts(Some(2), None, LimitsUnit::Day);
        let r = u.refused(Use::Query, 10_000, &day).expect("a day");
        assert_eq!((r.retry_after, r.text()), (1200 + 86_400 - 10_000, "User configurable Indexer Query Limit of 2 in last 24 hour(s) reached.".to_string()));
        u.note(Use::Grab, 2000);
        assert_eq!(u.refused(Use::Grab, 2001, &hour).map(|r| (r.retry_after, r.text())), Some((3599, "User configurable Indexer Grab Limit of 1 in last 1 hour(s) reached.".to_string())));
    }

    /// Kept in order whatever order they end in; a day's worth only.
    #[test]
    fn uses_are_kept_in_order_for_a_day() {
        let mut u = Uses::default();
        for at in [10, 30, 20, 5, 30] {
            u.note(Use::Query, at);
        }
        assert_eq!(u.queries, [5, 10, 20, 30, 30]);
        u.note(Use::Query, 86_420);
        assert_eq!(u.queries, [30, 30, 86_420], "the ones a day old dropped");
        assert!(u.grabs.is_empty());
    }
}

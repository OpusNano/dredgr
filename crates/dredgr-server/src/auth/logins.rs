//! The GUI's login sessions. A good login gets a cookie of 32 random
//! bytes ([`COOKIE`]); the session is kept by the SHA-256 of the cookie's text, in memory and
//! written through to the store (`store::logins`), so a restart keeps it and the store never
//! holds a cookie. Each session has its own CSRF token, which a change signed in with the
//! cookie must send back (`X-Dredgr-Csrf`, `native::handle`).
//!
//! A session ends at its logout, [`IDLE`] seconds after its last use (sliding, as Prowlarr's),
//! [`LIFETIME`] seconds after its login, when [`MOST`] newer ones push it out (the one used
//! least recently goes), and at any change of the user, the password or the method, and at a
//! restore ([`Logins::end_all`]). The last use is written to the store when it has moved
//! [`TOUCH_WRITE`] seconds, so the GUI's requests do not each write a row; a crash loses at
//! most that much of a session's 7 days.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::store::logins::Row;

/// The cookie's name.
pub const COOKIE: &str = "DredgrAuth";
/// Seconds unused that end a session: 7 days.
pub const IDLE: i64 = 7 * 86_400;
/// Seconds after its login that end a session whatever its use: 30 days.
pub const LIFETIME: i64 = 30 * 86_400;
/// The most sessions held at once.
pub const MOST: usize = 100;
/// How far a session's last use moves before it is written to the store.
pub const TOUCH_WRITE: i64 = 60;
/// The random bytes of a cookie and of a CSRF token.
const RANDOM: usize = 32;
/// The length of a cookie's text (base64url of [`RANDOM`] bytes, no padding).
const COOKIE_LEN: usize = RANDOM.div_ceil(3) * 4 - 1;

/// A session as it is held.
struct Held {
    created: i64,
    last_used: i64,
    /// The last use as the store has it.
    written: i64,
    csrf: Arc<str>,
    remember: bool,
}

/// A session a request is signed in with. Its `Debug` shows no token.
#[derive(Clone)]
pub struct Session {
    pub key: [u8; 32],
    pub csrf: Arc<str>,
    /// Whether its cookie outlives the browser's session ("remember me").
    pub remember: bool,
    /// Unix seconds of its login.
    pub created: i64,
    /// Whether this use was written to the store (its last use moved [`TOUCH_WRITE`]).
    pub touched: bool,
}

impl Session {
    /// How long a "remember me" cookie sent at `now` should last: 7 days, never past the
    /// session's 30.
    pub fn cookie_age(&self, now: i64) -> i64 {
        IDLE.min(self.created + LIFETIME - now).max(0)
    }
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session").field("remember", &self.remember).finish_non_exhaustive()
    }
}

/// A new session: the cookie to send (its text, never kept), the session, its row for the
/// store, and the session it pushed out, if any.
pub struct Opened {
    pub cookie: String,
    pub session: Session,
    pub row: Row,
    pub dropped: Option<[u8; 32]>,
}

/// What a cookie found.
#[derive(Debug)]
pub enum Found {
    /// A session in force; `Some` with the last use to write to the store.
    Valid(Session, Option<i64>),
    /// A session that has just ended (idle or too old): it is gone from memory, the caller
    /// deletes its row.
    Ended([u8; 32]),
    Unknown,
}

/// The sessions in force.
#[derive(Default)]
pub struct Logins {
    held: Mutex<HashMap<[u8; 32], Held>>,
}

impl std::fmt::Debug for Logins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Logins").field("held", &self.len()).finish()
    }
}

/// The key a cookie's text is kept by: its SHA-256. `None` for text no cookie of dredgr's has.
pub fn key_of(cookie: &str) -> Option<[u8; 32]> {
    if cookie.len() != COOKIE_LEN || !cookie.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return None;
    }
    let digest = ring::digest::digest(&ring::digest::SHA256, cookie.as_bytes());
    digest.as_ref().try_into().ok()
}

pub(crate) fn random_text() -> std::io::Result<String> {
    let mut bytes = [0u8; RANDOM];
    crate::links::random_bytes(&mut bytes)?;
    Ok(crate::links::base64url(&bytes))
}

impl Logins {
    /// The sessions the store kept (`store::logins::load`, which left out the ended ones).
    pub fn new(rows: Vec<Row>) -> Logins {
        let held = rows
            .into_iter()
            .map(|r| {
                (
                    r.key,
                    Held {
                        created: r.created,
                        last_used: r.last_used,
                        written: r.last_used,
                        csrf: r.csrf.into(),
                        remember: r.remember,
                    },
                )
            })
            .collect();
        Logins { held: Mutex::new(held) }
    }

    pub fn len(&self) -> usize {
        self.held.lock().expect("logins lock").len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// A new session at `now`. At [`MOST`], the one used least recently is pushed out.
    pub fn open(&self, now: i64, remember: bool) -> std::io::Result<Opened> {
        let (cookie, csrf) = (random_text()?, random_text()?);
        let key = key_of(&cookie).ok_or_else(|| std::io::Error::other("a cookie of the wrong shape"))?;
        let csrf: Arc<str> = csrf.into();
        let mut held = self.held.lock().expect("logins lock");
        let dropped =
            if held.len() >= MOST { held.iter().min_by_key(|(_, h)| h.last_used).map(|(k, _)| *k) } else { None };
        if let Some(k) = &dropped {
            held.remove(k);
        }
        held.insert(key, Held { created: now, last_used: now, written: now, csrf: Arc::clone(&csrf), remember });
        let row = Row { key, created: now, last_used: now, csrf: csrf.to_string(), remember };
        Ok(Opened { cookie, session: Session { key, csrf, remember, created: now, touched: false }, row, dropped })
    }

    /// The session of `cookie` at `now`, used now.
    pub fn find(&self, cookie: &str, now: i64) -> Found {
        let Some(key) = key_of(cookie) else { return Found::Unknown };
        let mut held = self.held.lock().expect("logins lock");
        let Some(h) = held.get_mut(&key) else { return Found::Unknown };
        if now - h.last_used >= IDLE || now - h.created >= LIFETIME {
            held.remove(&key);
            return Found::Ended(key);
        }
        h.last_used = h.last_used.max(now);
        let touch = (h.last_used - h.written >= TOUCH_WRITE).then(|| {
            h.written = h.last_used;
            h.last_used
        });
        Found::Valid(
            Session {
                key,
                csrf: Arc::clone(&h.csrf),
                remember: h.remember,
                created: h.created,
                touched: touch.is_some(),
            },
            touch,
        )
    }

    /// End the session of `key`; whether it was held.
    pub fn end(&self, key: &[u8; 32]) -> bool {
        self.held.lock().expect("logins lock").remove(key).is_some()
    }

    /// End every session; how many there were.
    pub fn end_all(&self) -> usize {
        let mut held = self.held.lock().expect("logins lock");
        let n = held.len();
        held.clear();
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie_of(o: &Opened) -> &str {
        &o.cookie
    }

    #[test]
    fn a_session_slides_ends_and_is_pushed_out() {
        let l = Logins::default();
        let a = l.open(1_000, false).expect("open");
        assert_eq!(a.cookie.len(), 43, "32 bytes, base64url");
        assert!(a.session.csrf.len() == 43 && *a.session.csrf != *a.cookie);
        assert_eq!(key_of(cookie_of(&a)), Some(a.row.key));
        assert_ne!(&a.row.key[..], a.cookie.as_bytes(), "kept by its hash");
        assert!(!format!("{:?}", a.session).contains(&*a.session.csrf));
        assert!(matches!(l.find(&a.cookie, 1_030), Found::Valid(_, None)), "no write within a minute");
        assert!(matches!(l.find(&a.cookie, 1_090), Found::Valid(_, Some(1_090))));
        assert!(matches!(l.find(&a.cookie, 1_090 + IDLE - 1), Found::Valid(_, Some(_))));
        let t = 1_090 + 2 * IDLE - 2;
        assert!(matches!(l.find(&a.cookie, t), Found::Valid(..)), "the idle time slides from the last use");
        assert!(matches!(l.find(&a.cookie, t + IDLE), Found::Ended(k) if k == a.row.key));
        assert!(matches!(l.find(&a.cookie, t + IDLE), Found::Unknown), "gone");
        let b = l.open(0, true).expect("open");
        assert_eq!(
            (b.session.cookie_age(0), b.session.cookie_age(LIFETIME - 5), b.session.cookie_age(LIFETIME + 5)),
            (IDLE, 5, 0)
        );
        for day in 1..30 {
            assert!(matches!(l.find(&b.cookie, day * 86_400), Found::Valid(..)), "day {day}");
        }
        assert!(matches!(l.find(&b.cookie, LIFETIME), Found::Ended(_)), "ended at its lifetime however often used");
        assert!(matches!(l.find("x", 0), Found::Unknown) && matches!(l.find(&"A".repeat(43), 0), Found::Unknown));
        assert!(key_of(&format!("{}=", "A".repeat(42))).is_none());
        let first = l.open(5, false).expect("open");
        let rest: Vec<Opened> = (0..MOST - 1).map(|i| l.open(10 + i as i64, false).expect("open")).collect();
        assert!(matches!(l.find(&first.cookie, 20_000), Found::Valid(..)), "used last now");
        let pushed = l.open(30_000, false).expect("open");
        assert_eq!((pushed.dropped, l.len()), (Some(rest[0].row.key), MOST), "the least recently used pushed out");
        assert!(matches!(l.find(&rest[0].cookie, 30_000), Found::Unknown));
        assert!(l.end(&pushed.row.key) && !l.end(&pushed.row.key));
        assert_eq!(l.end_all(), MOST - 1);
        assert!(l.is_empty());
        let again = Logins::new(vec![first.row.clone()]);
        assert!(
            matches!(again.find(&first.cookie, 30_000), Found::Valid(s, Some(30_000)) if s.csrf == first.session.csrf)
        );
    }
}

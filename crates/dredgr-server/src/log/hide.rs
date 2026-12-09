//! Values no log line shows: whatever holds a secret registers it, with [`hide`] for as long as
//! it lives (an indexer's settings) or with [`keep`] under a name until the name is given other
//! values (an indexer's session, an app's or a webhook's credentials, a proxy's, dredgr's own
//! API key), and every line is scrubbed of all of them as it is written, whatever code wrote it.
//! Links' own keys are hidden by name ([`QUERY_KEYS`]) and a URL's user and password
//! ([`user_info`]): a site hands out passkeys nobody registered.
//!
//! A value of [`WHOLE_MIN`] bytes or more is replaced wherever it appears; a shorter one only
//! where it stands alone (no letter or digit right before or after it), since a two-letter
//! password is inside every other word: such a value is hidden as a field or parameter value
//! (`pass=ab&`, `"ab"`) and also as a word of text (`a` in "a search").

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

/// What a hidden value is replaced with.
pub const MARK: &str = "<redacted>";

/// The shortest value replaced inside other text; shorter ones only standing alone.
pub const WHOLE_MIN: usize = 4;

/// Query and form parameters whose values are hidden whoever set them (ASCII case ignored):
/// sites put passkeys, RSS keys and session tokens in their links under these names.
pub const QUERY_KEYS: &[&str] = &[
    "apikey",
    "api_key",
    "api-key",
    "authkey",
    "auth_key",
    "auth",
    "key",
    "passkey",
    "pass_key",
    "pass",
    "passwd",
    "password",
    "pwd",
    "rsskey",
    "rss_key",
    "secret",
    "session",
    "sessionid",
    "sid",
    "token",
    "access_token",
    "torrent_pass",
    "torrentpass",
    "hash_key",
    "cookie",
    "cf_clearance",
    "uid_hash",
];

/// Who registered values: a [`Hidden`] guard, or a name given to [`keep`].
#[derive(PartialEq, Eq)]
enum Owner {
    Guard(u64),
    Name(String),
}

/// Values hidden from the log while this lives.
#[must_use = "the values are shown again when this is dropped"]
#[derive(Debug)]
pub struct Hidden(u64);

impl Drop for Hidden {
    fn drop(&mut self) {
        let mut owners = OWNERS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = owners.iter().position(|(o, _)| *o == Owner::Guard(self.0)) {
            owners.swap_remove(i);
            rebuild(&owners);
        }
    }
}

impl Clone for Hidden {
    fn clone(&self) -> Hidden {
        let values = OWNERS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(o, _)| *o == Owner::Guard(self.0))
            .map(|(_, v)| v.clone());
        hide_variants(values.unwrap_or_default())
    }
}

/// Hide `values` (as [`hide`] does) under `name` until it is called again for that name, which
/// replaces them: for secrets a line may be written about after their holder is gone (an error
/// returned up the stack). Nothing is rebuilt when the values are the same.
pub fn keep<S: AsRef<str>>(name: &str, values: impl IntoIterator<Item = S>) {
    let all = all_variants(values);
    let mut owners = OWNERS.lock().unwrap_or_else(|e| e.into_inner());
    let at = owners.iter().position(|(o, _)| matches!(o, Owner::Name(n) if n == name));
    match (at, all.is_empty()) {
        (Some(i), _) if owners[i].1 == all => return,
        (Some(i), true) => {
            owners.swap_remove(i);
        }
        (Some(i), false) => owners[i].1 = all,
        (None, true) => return,
        (None, false) => owners.push((Owner::Name(name.to_string()), all)),
    }
    rebuild(&owners);
}

/// Hide `values` (as written and as a URL carries them, [`variants`]) from every line written
/// until the returned [`Hidden`] is dropped. Empty values are ignored.
pub fn hide<S: AsRef<str>>(values: impl IntoIterator<Item = S>) -> Hidden {
    hide_variants(all_variants(values))
}

fn all_variants<S: AsRef<str>>(values: impl IntoIterator<Item = S>) -> Vec<String> {
    let mut all = Vec::new();
    for v in values {
        for x in variants(v.as_ref()) {
            if !all.contains(&x) {
                all.push(x);
            }
        }
    }
    all
}

fn hide_variants(values: Vec<String>) -> Hidden {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    if values.is_empty() {
        return Hidden(id);
    }
    let mut owners = OWNERS.lock().unwrap_or_else(|e| e.into_inner());
    owners.push((Owner::Guard(id), values));
    rebuild(&owners);
    Hidden(id)
}

/// `value` as written and as it may appear in a URL (a space as `+` or `%20`, hex in either
/// case); none for an empty value.
pub fn variants(value: &str) -> Vec<String> {
    if value.is_empty() {
        return Vec::new();
    }
    let plus = dredgr_engine::filter::url_encode(value);
    let space = plus.replace('+', "%20");
    let lower = |e: &str| {
        let mut out = String::with_capacity(e.len());
        let mut hex = 0u8;
        for c in e.chars() {
            out.push(if hex > 0 { c.to_ascii_lowercase() } else { c });
            hex = if c == '%' { 2 } else { hex.saturating_sub(1) };
        }
        out
    };
    let mut out = Vec::with_capacity(5);
    for v in [value.to_string(), lower(&plus), lower(&space), plus, space] {
        if !out.contains(&v) {
            out.push(v);
        }
    }
    out
}

static OWNERS: Mutex<Vec<(Owner, Vec<String>)>> = Mutex::new(Vec::new());
static TABLE: RwLock<Option<Arc<Table>>> = RwLock::new(None);

/// Every hidden value, ready to look up: long ones by their first [`WHOLE_MIN`] bytes (longest
/// first, so one containing another is hidden whole), short ones in a list.
#[derive(Default)]
pub struct Table {
    long: HashMap<[u8; WHOLE_MIN], Vec<Box<str>>>,
    short: Vec<Box<str>>,
}

fn rebuild(owners: &[(Owner, Vec<String>)]) {
    let mut t = Table::default();
    for v in owners.iter().flat_map(|(_, v)| v) {
        t.add(v);
    }
    let t = (!t.long.is_empty() || !t.short.is_empty()).then(|| Arc::new(t));
    *TABLE.write().unwrap_or_else(|e| e.into_inner()) = t;
}

impl Table {
    /// A table of `values` as given (no URL forms added).
    pub fn of<S: AsRef<str>>(values: impl IntoIterator<Item = S>) -> Table {
        let mut t = Table::default();
        for v in values {
            t.add(v.as_ref());
        }
        t
    }

    fn add(&mut self, v: &str) {
        if v.is_empty() {
            return;
        }
        if v.len() < WHOLE_MIN {
            if !self.short.iter().any(|s| &**s == v) {
                self.short.push(v.into());
            }
            return;
        }
        let key: [u8; WHOLE_MIN] = v.as_bytes()[..WHOLE_MIN].try_into().expect("long enough");
        let bucket = self.long.entry(key).or_default();
        if !bucket.iter().any(|s| &**s == v) {
            let at = bucket.iter().position(|s| s.len() < v.len()).unwrap_or(bucket.len());
            bucket.insert(at, v.into());
        }
    }

    /// `text` with every value of the table replaced by [`MARK`]; `None` when it holds none.
    pub fn scrub(&self, text: &str) -> Option<String> {
        let b = text.as_bytes();
        let mut out = String::new();
        let mut copied = 0;
        let mut i = 0;
        while i < b.len() {
            if let Some(n) = self.at(b, i) {
                out.push_str(&text[copied..i]);
                out.push_str(MARK);
                i += n;
                copied = i;
            } else {
                i += 1;
            }
        }
        if copied == 0 && out.is_empty() {
            return None;
        }
        out.push_str(&text[copied..]);
        Some(out)
    }

    /// The length of the hidden value starting at byte `i` of `b`, if one does.
    fn at(&self, b: &[u8], i: usize) -> Option<usize> {
        if let Some(key) = b.get(i..i + WHOLE_MIN)
            && let Some(bucket) = self.long.get(<&[u8; WHOLE_MIN]>::try_from(key).expect("sliced to size"))
            && let Some(v) = bucket.iter().find(|v| b[i..].starts_with(v.as_bytes()))
        {
            return Some(v.len());
        }
        if self.short.is_empty() || (i > 0 && is_word(b[i - 1])) {
            return None;
        }
        self.short
            .iter()
            .filter(|v| b[i..].starts_with(v.as_bytes()) && !b.get(i + v.len()).is_some_and(|&c| is_word(c)))
            .map(|v| v.len())
            .max()
    }
}

/// A byte that continues a word: a short value next to one is part of something longer.
/// Bytes of non-ASCII characters count, so a value never ends inside one.
fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c >= 0x80
}

/// `text` without any hidden value, any value of a [`QUERY_KEYS`] parameter or any URL's user
/// and password; `None` when there is nothing to hide.
pub fn scrub(text: &str) -> Option<String> {
    let table = TABLE.read().unwrap_or_else(|e| e.into_inner()).clone();
    let mut out = table.and_then(|t| t.scrub(text));
    for pass in [query_values, user_info] {
        if let Some(s) = pass(out.as_deref().unwrap_or(text)) {
            out = Some(s);
        }
    }
    out
}

/// `text` with the user and password of every URL (`scheme://user:pass@host`) replaced by
/// [`MARK`].
pub fn user_info(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut copied = 0;
    let mut from = 0;
    while let Some(p) = text[from..].find("://").map(|p| p + from + 3) {
        let authority = text[p..]
            .find(|c: char| matches!(c, '/' | '?' | '#') || c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
            .map_or(text.len(), |e| e + p);
        if let Some(at) = text[p..authority].rfind('@').map(|a| a + p)
            && at > p
            && &text[p..at] != MARK
        {
            out.push_str(&text[copied..p]);
            out.push_str(MARK);
            copied = at;
        }
        from = authority.max(p);
    }
    if copied == 0 {
        return None;
    }
    out.push_str(&text[copied..]);
    Some(out)
}

/// `text` with the value of every `name=value` whose name is one of [`QUERY_KEYS`] (after `?`,
/// `&`, `;`, a space or the start, as in a URL, a form body or a cookie header) replaced by
/// [`MARK`]; the value runs to the next `&`, `;`, `#`, quote, bracket or white space.
pub fn query_values(text: &str) -> Option<String> {
    let b = text.as_bytes();
    let mut out = String::new();
    let mut copied = 0;
    let mut i = 0;
    while let Some(eq) = b[i..].iter().position(|&c| c == b'=').map(|p| p + i) {
        let start =
            b[..eq].iter().rposition(|&c| !(c.is_ascii_alphanumeric() || c == b'_' || c == b'-')).map_or(0, |p| p + 1);
        let before_ok = start == 0
            || matches!(b[start - 1], b'?' | b'&' | b';' | b' ' | b'\t' | b'\n' | b'"' | b'\'' | b'(' | b'[' | b',');
        let name = &text[start..eq];
        let end = b[eq + 1..]
            .iter()
            .position(|&c| {
                matches!(
                    c,
                    b'&' | b';'
                        | b'#'
                        | b'"'
                        | b'\''
                        | b'<'
                        | b'>'
                        | b'('
                        | b')'
                        | b'['
                        | b']'
                        | b' '
                        | b'\t'
                        | b'\r'
                        | b'\n'
                        | b','
                )
            })
            .map_or(b.len(), |p| p + eq + 1);
        if before_ok
            && end > eq + 1
            && &text[eq + 1..end] != MARK
            && QUERY_KEYS.iter().any(|k| k.eq_ignore_ascii_case(name))
        {
            out.push_str(&text[copied..=eq]);
            out.push_str(MARK);
            copied = end;
        }
        i = end.max(eq + 1);
        if i >= b.len() {
            break;
        }
    }
    if copied == 0 {
        return None;
    }
    out.push_str(&text[copied..]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scrubbed(t: &Table, text: &str) -> String {
        t.scrub(text).unwrap_or_else(|| text.to_string())
    }

    #[test]
    fn long_values_go_wherever_they_are() {
        let t = Table::of(["s3cret", "s3cretpass"]);
        assert_eq!(scrubbed(&t, "x=s3cretpass y=s3cret zs3cretz"), "x=<redacted> y=<redacted> z<redacted>z");
        assert!(t.scrub("nothing").is_none());
    }

    #[test]
    fn short_values_go_only_standing_alone() {
        let t = Table::of(["ab", "a"]);
        assert_eq!(
            scrubbed(&t, "user=ab&pass=a cab abc \"ab\""),
            "user=<redacted>&pass=<redacted> cab abc \"<redacted>\""
        );
        assert_eq!(scrubbed(&t, "a search for éab"), "<redacted> search for éab");
    }

    #[test]
    fn registered_values_last_as_long_as_their_guard() {
        // Other tests register values at the same time: these texts hold no word of theirs.
        let guard = hide(["k9 guarded words", "zq"]);
        assert_eq!(
            scrub("GET /guardtest?query=k9+guarded+words&user=zq").as_deref(),
            Some("GET /guardtest?query=<redacted>&user=<redacted>")
        );
        assert_eq!(
            scrub("GET /guardtest?query=k9%20guarded%20words").as_deref(),
            Some("GET /guardtest?query=<redacted>")
        );
        let copy = guard.clone();
        drop(guard);
        assert_eq!(scrub("guardtest k9 guarded words").as_deref(), Some("guardtest <redacted>"));
        drop(copy);
        assert_eq!(scrub("guardtest k9 guarded words"), None);
    }

    #[test]
    fn kept_values_last_until_their_name_is_given_others() {
        keep("hide test", ["first-value"]);
        keep("hide test", ["second-value"]);
        assert_eq!(scrub("first-value second-value").as_deref(), Some("first-value <redacted>"));
        keep("hide test", [""; 0]);
        assert_eq!(scrub("second-value"), None);
    }

    #[test]
    fn a_urls_user_and_password_go() {
        assert_eq!(
            user_info("GET http://me:pw@nas:8989/api and https://flare.example/v1 x://@h").as_deref(),
            Some("GET http://<redacted>@nas:8989/api and https://flare.example/v1 x://@h")
        );
        assert_eq!(user_info("mail me@example.org at http://h/"), None);
    }

    #[test]
    fn link_keys_go_by_name() {
        assert_eq!(
            query_values("https://t.example/dl.php?id=4&passkey=abc123&x=1 and https://t.example/rss?uid=7;Key=Q#f")
                .as_deref(),
            Some(
                "https://t.example/dl.php?id=4&passkey=<redacted>&x=1 and https://t.example/rss?uid=7;Key=<redacted>#f"
            )
        );
        assert_eq!(
            query_values("Cookie: sid=deadbeef; theme=dark").as_deref(),
            Some("Cookie: sid=<redacted>; theme=dark")
        );
        assert_eq!(query_values("monkey=1 hotkey=2 a=b"), None);
        assert_eq!(query_values("trailing passkey="), None);
    }
}

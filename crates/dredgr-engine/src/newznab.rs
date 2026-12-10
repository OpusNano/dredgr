//! Generic Torznab and Generic Newznab indexers: sites that speak the Torznab or Newznab API
//! themselves, so a search is passed through instead of run by a definition. The two differ only
//! in what an item is ([`Protocol`]): a torrent or an nzb file.
//!
//! Like the rest of the engine this does no I/O: [`Settings::caps_request`] and
//! [`Indexer::request`] say what to send, [`Caps::parse`] and [`Indexer::read`] read the answers.
//!
//! The protocol and its edge cases were learned from Prowlarr 2.7.0's own Torznab code (a
//! custom-code indexer, AGENTS.md) and from its recorded answers (`cargo xtask compare newznab`,
//! `docs/research/generic-newznab.md`); the design here is dredgr's. Where Prowlarr's answer is
//! wrong for the user dredgr differs on purpose, each case in `verify/EXPLAINED.toml`:
//! a search term the site cannot take is not dropped (the search is answered empty instead of
//! with the latest releases), standard categories the caps do not list are kept, `tt` IMDb ids
//! are read, a `+` in a term is a space (not `%20` text), an item is never answered with an nzb
//! as its torrent and an enclosure without a type is the torrent, RFC 822 zone names are read,
//! a magnet's info hash is kept, a byte order mark is read past, `attr` elements of the Newznab
//! namespace are read too, an item without a guid keeps a stable one, and a document that is not
//! an RSS feed (a login page) is a failure, not an empty answer. For Newznab the same, with the
//! namespaces the other way round.

use std::borrow::Cow;
use std::fmt;
use std::ops::Range;

use crate::categories::{CategoryMap, Mapping, STANDARD, wanted};
use crate::date::{self, Clock, Timestamp};
use crate::html::{Document, NodeId};
use crate::release::{self, ReleaseValues, Releases, tags};
use crate::search::{Method, Query, Request, Response, SearchType};

pub const TORZNAB_NS: &str = "http://torznab.com/schemas/2015/feed";
pub const NEWZNAB_NS: &str = "http://www.newznab.com/DTD/2010/feeds/attributes/";

/// The `Accept` header of every request (observed in Prowlarr's).
pub const ACCEPT: &str = "application/rss+xml, text/rss+xml, application/xml, text/xml";

/// What a site's items are: torrents (Generic Torznab) or nzb files (Generic Newznab).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Protocol {
    #[default]
    Torrent,
    Usenet,
}

/// An indexer's settings, as the user gives them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    /// Torznab or Newznab: which items a feed holds, and Newznab's error rule.
    pub protocol: Protocol,
    /// The site's address (`https://tracker.example`).
    pub base_url: String,
    /// The API's path under it (`/api` by default).
    pub api_path: String,
    pub api_key: Option<String>,
    /// Raw text appended to every search URL (`&a=b`), as written.
    pub additional: Option<String>,
}

impl Settings {
    fn api(&self) -> String {
        format!("{}{}", self.base_url.trim_end_matches('/'), self.api_path.trim_end_matches('/'))
    }

    fn key(&self) -> Option<&str> {
        self.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty())
    }

    /// The request for the site's caps: `{api}?t=caps`, then the key (observed).
    pub fn caps_request(&self) -> Request {
        let mut url = self.api();
        url.push_str("?t=caps");
        if let Some(k) = self.key() {
            url.push_str("&apikey=");
            url.push_str(k);
        }
        get(url)
    }
}

fn get(url: String) -> Request {
    Request { method: Method::Get, url, headers: vec![("Accept".to_string(), ACCEPT.to_string())], body: None }
}

/// One search mode of the caps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mode {
    /// The parameters it takes, lower case, each once, in the site's order; empty when the mode
    /// is not available (absent, or `available` other than `yes`). A mode without
    /// `supportedParams` takes `q`.
    pub params: Vec<&'static str>,
}

impl Mode {
    pub fn available(&self) -> bool {
        !self.params.is_empty()
    }

    pub fn takes(&self, param: &str) -> bool {
        self.params.contains(&param)
    }
}

/// The parameters each mode can name (as Prowlarr knows them; others are ignored).
const SEARCH_PARAMS: &[&str] = &["q"];
const TV_PARAMS: &[&str] =
    &["q", "season", "ep", "imdbid", "tvdbid", "rid", "tvmazeid", "traktid", "tmdbid", "doubanid", "genre", "year"];
const MOVIE_PARAMS: &[&str] = &["q", "imdbid", "tmdbid", "traktid", "genre", "doubanid", "year"];
const MUSIC_PARAMS: &[&str] = &["q", "album", "artist", "label", "track", "year", "genre"];
const BOOK_PARAMS: &[&str] = &["q", "title", "author", "publisher", "genre", "year"];

/// A category as the site's caps list it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteCategory {
    pub id: u32,
    /// The site's name; a subcategory's is `Parent/Sub`.
    pub name: String,
    /// The standard category it maps to.
    pub standard: u32,
    /// The site id of its parent, for a subcategory.
    pub parent: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Caps {
    /// `limits`: (default, max).
    pub limits: Option<(u32, u32)>,
    pub search: Mode,
    pub tv: Mode,
    pub movie: Mode,
    pub music: Mode,
    pub book: Mode,
    /// `searchEngine="raw"` on `search`.
    pub raw_search: bool,
    /// In the order the mappings are tried: each category's subcategories, then the category.
    pub categories: Vec<SiteCategory>,
    /// The same as tracker mappings: every site category is also offered as the custom category
    /// `100000 + id` (observed, `add-tzcustom.json`).
    pub map: CategoryMap,
    /// The flags the indexer's releases may carry, as (name, description): the caps' `<tags>`
    /// (a native tracker's, PassThePopcorn's; none read from a site's caps).
    pub tags: Vec<(&'static str, &'static str)>,
}

/// Why the caps or a feed could not be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeedError {
    /// The site answered with this HTTP status.
    Status(u16),
    /// Not well-formed XML.
    Xml(String),
    /// Well-formed, but not a Torznab document (a login page, an Atom feed, caps without `caps`).
    NotTorznab(String),
    /// An `<error>` that says the API key is wrong or missing (codes 100 to 199, or `Missing
    /// parameter` without a key).
    Auth(String),
    /// `Request limit reached`: Prowlarr backs off an hour (observed, `Retry-After: 3600`).
    RequestLimit,
    /// Any other `<error>`.
    Api { code: String, description: String },
    /// An item has no `pubDate`: the whole feed is refused, as Prowlarr (and the apps) do.
    MissingDate,
}

impl fmt::Display for FeedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FeedError::Status(s) => write!(f, "site answered HTTP {s}"),
            FeedError::Xml(m) => write!(f, "the answer is not well-formed XML: {m}"),
            FeedError::NotTorznab(m) => write!(f, "the answer is not a Torznab document: {m}"),
            FeedError::Auth(m) => write!(f, "{m}"),
            FeedError::RequestLimit => write!(f, "API limit reached"),
            FeedError::Api { code, description } => write!(f, "Torznab error {code}: {description}"),
            FeedError::MissingDate => {
                write!(f, "each item in the RSS feed must have a pubDate element with a valid publish date")
            }
        }
    }
}

impl std::error::Error for FeedError {}

/// The answer as a document ([`body_text`] read as XML).
fn document(resp: &Response) -> Result<Document, FeedError> {
    let body = body_text(resp)?;
    Document::parse_xml_qualified(&replace_html_entities(&body)).map_err(|e| FeedError::Xml(e.to_string()))
}

/// The answer's text: a non-200 status fails (Prowlarr retries a 500 three times, which is the
/// transport's part), and a byte order mark is read past (Prowlarr fails). HTML entity names
/// are then read as HTML's ([`replace_html_entities`]; Prowlarr replaces them before parsing:
/// `&nbsp;` in a title).
fn body_text(resp: &Response) -> Result<Cow<'_, str>, FeedError> {
    if resp.status != 200 {
        return Err(FeedError::Status(resp.status));
    }
    Ok(match std::str::from_utf8(&resp.body) {
        Ok(text) => Cow::Borrowed(text.strip_prefix('\u{feff}').unwrap_or(text)),
        Err(_) => {
            let text = String::from_utf8_lossy(&resp.body);
            Cow::Owned(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string())
        }
    })
}

/// `&name;` with a name of letters that is not one of XML's five, replaced by HTML's text for it
/// (kept as an XML reference when that text is `<`, `>`, `&`, `"` or `'`); unknown names stay.
fn replace_html_entities(text: &str) -> Cow<'_, str> {
    let Some(first) = first_html_entity(text) else { return text.into() };
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..first]);
    let mut rest = &text[first..];
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let name_len = rest[1..].bytes().take_while(u8::is_ascii_alphabetic).count();
        let with_semi = if rest.as_bytes().get(1 + name_len) == Some(&b';') { &rest[1..2 + name_len] } else { "" };
        if name_len == 0 || with_semi.is_empty() || matches!(with_semi, "amp;" | "lt;" | "gt;" | "quot;" | "apos;") {
            out.push('&');
            rest = &rest[1..];
            continue;
        }
        let start = out.len();
        if crate::html::tokenizer::push_named_reference(with_semi, &mut out) {
            let value = out.split_off(start);
            for c in value.chars() {
                match c {
                    '<' => out.push_str("&lt;"),
                    '>' => out.push_str("&gt;"),
                    '&' => out.push_str("&amp;"),
                    '"' => out.push_str("&quot;"),
                    '\'' => out.push_str("&apos;"),
                    c => out.push(c),
                }
            }
        } else {
            out.push('&');
            out.push_str(with_semi);
        }
        rest = &rest[1 + with_semi.len()..];
    }
    out.push_str(rest);
    out.into()
}

/// Where the first `&name;` that [`replace_html_entities`] changes starts.
fn first_html_entity(text: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(k) = text[from..].find('&') {
        let at = from + k;
        let rest = &text.as_bytes()[at + 1..];
        let name_len = rest.iter().take_while(|b| b.is_ascii_alphabetic()).count();
        if name_len > 0
            && rest.get(name_len) == Some(&b';')
            && !matches!(&rest[..name_len], b"amp" | b"lt" | b"gt" | b"quot" | b"apos")
        {
            return Some(at);
        }
        from = at + 1;
    }
    None
}

/// The failure an `<error>` element means, by its `code` and `description`. Without a key in
/// the URL, `Missing parameter` says the site wants one; for Newznab also any description that
/// names `apikey` (learned from Prowlarr's Newznab code; the recorded `nzerrapikey` says
/// `Missing parameter (apikey)`).
fn error_of(code: &str, description: &str, url: &str, protocol: Protocol) -> FeedError {
    match code.parse::<i64>() {
        Ok(100..=199) => FeedError::Auth("Invalid API key".into()),
        _ if !url.contains("apikey=")
            && (description == "Missing parameter"
                || protocol == Protocol::Usenet && description.to_ascii_lowercase().contains("apikey")) =>
        {
            FeedError::Auth("Indexer requires an API key".into())
        }
        _ if description == "Request limit reached" => FeedError::RequestLimit,
        _ => FeedError::Api { code: code.to_string(), description: description.to_string() },
    }
}

fn child(doc: &Document, parent: NodeId, name: &str) -> Option<NodeId> {
    doc.element_children(parent).find(|&c| doc.name(c) == name)
}

fn children<'d>(doc: &'d Document, parent: NodeId, name: &'d str) -> impl Iterator<Item = NodeId> + 'd {
    doc.element_children(parent).filter(move |&c| doc.name(c) == name)
}

impl Caps {
    /// Read the site's answer to [`Settings::caps_request`] (sent to `url`). Torznab and Newznab
    /// caps are read alike (`audio-search` is Newznab's name for music search).
    pub fn parse(resp: &Response, url: &str, protocol: Protocol) -> Result<Caps, FeedError> {
        let doc = document(resp)?;
        // The first `<error>` element anywhere in the document.
        if let Some(e) = doc.descendants(crate::html::DOCUMENT).find(|&n| doc.is_element(n) && doc.name(n) == "error") {
            let code = doc.attr(e, "code").unwrap_or("").trim();
            return Err(error_of(code, doc.attr(e, "description").unwrap_or(""), url, protocol));
        }
        let root = doc
            .root_element()
            .filter(|&r| doc.name(r) == "caps")
            .ok_or_else(|| FeedError::NotTorznab("no <caps> element".into()))?;
        let mut caps = Caps::default();
        if let Some(l) = child(&doc, root, "limits") {
            let n = |a: &str| doc.attr(l, a).and_then(|v| v.trim().parse::<u32>().ok());
            if let (Some(d), Some(m)) = (n("default"), n("max")) {
                caps.limits = Some((d, m));
            }
        }
        // Without `searching`, a keyword search only (assumed: Prowlarr's empty capabilities).
        caps.search = Mode { params: vec!["q"] };
        if let Some(s) = child(&doc, root, "searching") {
            let mode = |name: &str, known: &[&'static str]| -> Mode {
                let Some(m) = child(&doc, s, name) else { return Mode::default() };
                if doc.attr(m, "available") != Some("yes") {
                    return Mode::default();
                }
                let Some(list) = doc.attr(m, "supportedParams") else { return Mode { params: vec!["q"] } };
                let mut params: Vec<&'static str> = Vec::new();
                for p in list.split(',') {
                    if let Some(&k) = known.iter().find(|k| k.eq_ignore_ascii_case(p.trim()))
                        && !params.contains(&k)
                    {
                        params.push(k);
                    }
                }
                Mode { params }
            };
            caps.search = mode("search", SEARCH_PARAMS);
            caps.raw_search = child(&doc, s, "search").and_then(|m| doc.attr(m, "searchEngine")) == Some("raw")
                && caps.search.available();
            caps.tv = mode("tv-search", TV_PARAMS);
            caps.movie = mode("movie-search", MOVIE_PARAMS);
            // Newznab names it `audio-search`, Torznab `music-search`; Prowlarr reads only the
            // first. A site that writes only the Torznab name has music searches too.
            caps.music = if child(&doc, s, "audio-search").is_some() {
                mode("audio-search", MUSIC_PARAMS)
            } else {
                mode("music-search", MUSIC_PARAMS)
            };
            caps.book = mode("book-search", BOOK_PARAMS);
        }
        if let Some(cats) = child(&doc, root, "categories") {
            for c in children(&doc, cats, "category") {
                // A category without a numeric id cannot be asked for: skipped.
                let Some(id) = doc.attr(c, "id").and_then(|v| v.trim().parse::<u32>().ok()) else { continue };
                let name = doc.attr(c, "name").unwrap_or("").to_string();
                let standard = parent_standard(id, &name);
                for sub in children(&doc, c, "subcat") {
                    let Some(sub_id) = doc.attr(sub, "id").and_then(|v| v.trim().parse::<u32>().ok()) else { continue };
                    let sub_name = doc.attr(sub, "name").unwrap_or("");
                    caps.categories.push(SiteCategory {
                        id: sub_id,
                        name: format!("{name}/{sub_name}"),
                        standard: sub_standard(standard, sub_id, sub_name),
                        parent: Some(id),
                    });
                }
                caps.categories.push(SiteCategory { id, name, standard, parent: None });
            }
        }
        caps.map = CategoryMap {
            mappings: caps
                .categories
                .iter()
                .map(|c| Mapping {
                    tracker: c.id.to_string(),
                    standard: c.standard,
                    custom: Some(crate::categories::CUSTOM_BASE + c.id),
                    desc: Some(c.name.clone()),
                    default: false,
                })
                .collect(),
        };
        Ok(caps)
    }

    /// Whether a search is answered empty without asking the site (Prowlarr's, observed for
    /// Generic sites and native trackers): categories were asked for and the site
    /// has none of them, or a parameter other than `q`, `season` and `ep` is given that the
    /// mode does not take (`imdbid` with a TV mode that lacks it, `artist` where music search
    /// is not available, `year` with a movie mode without it).
    pub fn answers_empty(&self, q: &Query) -> bool {
        if !q.categories.is_empty() && self.map.tracker_categories(&q.categories).is_empty() {
            return true;
        }
        let mode = self.mode(q.kind);
        let others = [
            ("imdbid", &q.imdbid),
            ("tvdbid", &q.tvdbid),
            ("tmdbid", &q.tmdbid),
            ("rid", &q.rid),
            ("tvmazeid", &q.tvmazeid),
            ("traktid", &q.traktid),
            ("doubanid", &q.doubanid),
            ("year", &q.year),
            ("genre", &q.genre),
            ("album", &q.album),
            ("artist", &q.artist),
            ("label", &q.label),
            ("track", &q.track),
            ("author", &q.author),
            ("title", &q.title),
            ("publisher", &q.publisher),
        ];
        others.iter().any(|(name, v)| nonblank(v).is_some() && !mode.takes(name))
    }

    pub fn mode(&self, kind: SearchType) -> &Mode {
        match kind {
            SearchType::Search => &self.search,
            SearchType::Tv => &self.tv,
            SearchType::Movie => &self.movie,
            SearchType::Music => &self.music,
            SearchType::Book => &self.book,
        }
    }
}

fn top_level() -> impl Iterator<Item = &'static (u32, &'static str)> {
    STANDARD.iter().filter(|(id, _)| id % 1000 == 0)
}

fn contains_ignore_case(hay: &str, needle: &str) -> bool {
    hay.to_lowercase().contains(&needle.to_lowercase())
}

/// The standard category a site's top-level category maps to (learned from Prowlarr's caps
/// reader; observed in `add-tzcustom.json`): a standard top-level name equal to it ignoring case;
/// a standard category with its id whose name contains it (`8010 Misc` is Other/Misc); a standard
/// top-level name it contains (`Movies stuff` is Movies); the standard top-level category with
/// its id (`2000 Filme` is Movies); else Other.
fn parent_standard(id: u32, name: &str) -> u32 {
    top_level()
        .find(|(_, n)| n.to_lowercase() == name.to_lowercase())
        .or_else(|| STANDARD.iter().find(|(i, n)| *i == id && contains_ignore_case(n, name)))
        .or_else(|| top_level().find(|(_, n)| contains_ignore_case(name, n)))
        .or_else(|| top_level().find(|(i, _)| *i == id))
        .map_or(8000, |(i, _)| *i)
}

/// A subcategory's standard category: `Parent/Sub` by name ignoring case, else the standard
/// category with its id, else `Parent/Other` (unless the parent is Other), else Other/Misc.
fn sub_standard(parent: u32, id: u32, name: &str) -> u32 {
    let parent_name = STANDARD.iter().find(|(i, _)| *i == parent).map_or("Other", |(_, n)| n);
    let full = format!("{parent_name}/{name}").to_lowercase();
    let other = format!("{parent_name}/other").to_lowercase();
    STANDARD
        .iter()
        .find(|(_, n)| n.to_lowercase() == full)
        .or_else(|| STANDARD.iter().find(|(i, _)| *i == id))
        .or_else(|| if parent == 8000 { None } else { STANDARD.iter().find(|(_, n)| n.to_lowercase() == other) })
        .map_or(8010, |(i, _)| *i)
}

/// A configured Generic Torznab or Newznab indexer: its settings and the caps read from the site.
#[derive(Clone, Debug)]
pub struct Indexer {
    pub settings: Settings,
    pub caps: Caps,
}

/// `+` and the characters .NET's query encoding keeps; a space is `+`, the rest `%XX` (observed:
/// `~ ! * ( )` stay, `' , & $ ; : @ = [ ] / ? # %` do not).
fn push_query_value(text: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for &b in text.as_bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'*' | b'(' | b')' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => {
                out.push('%');
                out.push(HEX[usize::from(b >> 4)] as char);
                out.push(HEX[usize::from(b & 15)] as char);
            }
        }
    }
}

/// `text` encoded into `out` as this module's requests encode their values: for a native tracker
/// that speaks Newznab with a request of its own (Headphones VIP).
pub fn push_query_encoded(text: &str, out: &mut String) {
    push_query_value(text, out);
}

fn nonblank(v: &Option<String>) -> Option<&str> {
    v.as_deref().map(str::trim).filter(|v| !v.is_empty())
}

/// An id the apps send as a number; anything else is not sent.
fn int_id(v: &Option<String>) -> Option<String> {
    nonblank(v).and_then(|v| v.parse::<i32>().ok()).map(|n| n.to_string())
}

impl Indexer {
    /// The request for a search, or `None` when the search is answered empty without asking the
    /// site:
    /// - categories were asked for and the site has none of them (observed: `cat=100003` on a
    ///   site without that custom category; caps without categories answer every `cat` search
    ///   empty);
    /// - a parameter other than `q`, `season` and `ep` that the mode does not take (observed:
    ///   `imdbid` with a TV mode that lacks it, `artist` where music search is not available,
    ///   `year` with a movie mode without it);
    /// - a search term the site cannot take: the caps say keyword search is not available and no
    ///   id makes it a mode search (Prowlarr then drops the term and answers the latest releases
    ///   as if they matched).
    ///
    /// Otherwise (observed): a mode search (`t=tvsearch`, ...) when an id, the season or the
    /// episode is one the mode takes, else `t=search` with the term; then `extended=1`, `cat`
    /// with the site's ids (subcategories before their parent), the additional parameters as
    /// written, the key, and the parameters in this order: ids, season (`0` as `00`), ep, `q`,
    /// `limit` (when above 0), `offset`, `minage`, `maxage`, `minsize`, `maxsize`. Unclamped:
    /// `limit=500` goes to a site whose maximum is 50. An IMDb id is sent without `tt`; a `+` in
    /// the term is a space (Prowlarr sends `%20` as text).
    pub fn request(&self, q: &Query) -> Option<Request> {
        let caps = &self.caps;
        if caps.answers_empty(q) {
            return None;
        }
        let cats = if q.categories.is_empty() { Vec::new() } else { caps.map.tracker_categories(&q.categories) };
        let mode = caps.mode(q.kind);
        let imdb = nonblank(&q.imdbid).map(|v| v.strip_prefix("tt").unwrap_or(v).to_string());
        let mut params: Vec<(&str, String)> = Vec::new();
        let mut put = |name: &'static str, v: Option<String>| {
            if let Some(v) = v
                && mode.takes(name)
            {
                params.push((name, v));
            }
        };
        match q.kind {
            SearchType::Tv => {
                put("tvdbid", int_id(&q.tvdbid));
                put("tmdbid", int_id(&q.tmdbid));
                put("imdbid", imdb);
                put("tvmazeid", int_id(&q.tvmazeid));
                put("rid", int_id(&q.rid));
                let season = nonblank(&q.season).and_then(|s| s.parse::<u32>().ok());
                put("season", season.map(|s| if s == 0 { "00".to_string() } else { s.to_string() }));
                put("ep", nonblank(&q.ep).map(str::to_string));
            }
            SearchType::Movie => {
                put("tmdbid", int_id(&q.tmdbid));
                put("imdbid", imdb);
                put("traktid", int_id(&q.traktid));
            }
            SearchType::Music => {
                put("artist", nonblank(&q.artist).map(str::to_string));
                put("album", nonblank(&q.album).map(str::to_string));
            }
            SearchType::Book => {
                put("author", nonblank(&q.author).map(str::to_string));
                put("title", nonblank(&q.title).map(str::to_string));
            }
            SearchType::Search => {}
        }
        let (t, term_mode) = if params.is_empty() { ("search", &caps.search) } else { (q.kind.query_type(), mode) };
        if let Some(term) = nonblank(&q.q) {
            if !term_mode.available() {
                return None;
            }
            params.push(("q", term.replace('+', " ")));
        }
        if let Some(l) = q.limit.filter(|&l| l > 0) {
            params.push(("limit", l.to_string()));
        }
        let numbers = [
            ("offset", q.offset.map(u64::from)),
            ("minage", q.minage.map(u64::from)),
            ("maxage", q.maxage.map(u64::from)),
            ("minsize", q.minsize),
            ("maxsize", q.maxsize),
        ];
        for (name, v) in numbers {
            if let Some(v) = v {
                params.push((name, v.to_string()));
            }
        }

        let mut url = self.settings.api();
        url.push_str("?t=");
        url.push_str(t);
        url.push_str("&extended=1");
        if !cats.is_empty() {
            url.push_str("&cat=");
            url.push_str(&cats.join(","));
        }
        if let Some(a) = self.settings.additional.as_deref().filter(|a| !a.trim().is_empty()) {
            url.push_str(a);
        }
        if let Some(k) = self.settings.key() {
            url.push_str("&apikey=");
            url.push_str(k);
        }
        for (name, v) in &params {
            url.push('&');
            url.push_str(name);
            url.push('=');
            push_query_value(v, &mut url);
        }
        Some(get(url))
    }

    /// Read the answer to [`Indexer::request`] (sent to `url`) as releases: the items of the
    /// feed's `channel`, each with its categories mapped through the caps and kept when they
    /// match the query's (`maxage` is applied by dredgr's server for every indexer). An
    /// item that cannot be read is left out alone (observed: a non-numeric `seeders`,
    /// a weekday that does not fit the date, no enclosure); one without `pubDate` fails the
    /// feed.
    pub fn read(&self, q: &Query, resp: &Response, url: &str, clock: &Clock<'_>) -> Result<Releases, FeedError> {
        let body = body_text(resp)?;
        let text = replace_html_entities(&body);
        let base = release::UrlBase::new(url);
        let feed = Feed {
            reader: ItemReader { base: &base, caps: &self.caps, usenet: self.settings.protocol == Protocol::Usenet },
            query: q,
            clock,
            out: Releases::default(),
            failed: None,
            depth: 0,
            root: None,
            channel: Channel::NotYet,
            in_item: false,
            item: Item::default(),
            capture: None,
            namespaces: Vec::new(),
            known_prefix: None,
            link: String::new(),
            error: None,
        };
        let feed = crate::html::xml::read(&text, feed).map_err(|e| FeedError::Xml(e.to_string()))?;
        if let Some((code, description)) = feed.error {
            return Err(error_of(code.trim(), &description, url, self.settings.protocol));
        }
        // A well-formed page that is not RSS (a login page) is no answer at all (Prowlarr reads
        // it as no results).
        let root = feed.root.ok_or_else(|| FeedError::NotTorznab("empty document".into()))?;
        if root != "rss" {
            return Err(FeedError::NotTorznab(format!("<{root}> instead of <rss>")));
        }
        match feed.failed {
            Some(e) => Err(e),
            None => Ok(feed.out),
        }
    }
}

const TORRENT: &str = "application/x-bittorrent";
const MAGNET: &str = "application/x-bittorrent;x-scheme-handler/magnet";
const NZB: &str = "application/x-nzb";

/// The `attr` names an item is read by.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Attr {
    UsenetDate,
    Seeders,
    Peers,
    Leechers,
    Files,
    Grabs,
    Imdb,
    ImdbId,
    TmdbId,
    Tmdb,
    TvdbId,
    Tvdb,
    TvmazeId,
    Tvmaze,
    TraktId,
    Trakt,
    RageId,
    DownloadVolumeFactor,
    UploadVolumeFactor,
    Tag,
    Size,
    MagnetUrl,
    InfoHash,
    CoverUrl,
    Language,
    Category,
}

impl Attr {
    const COUNT: usize = Attr::Category as usize + 1;

    /// The attribute named `name`, compared ignoring case (observed: `SEEDERS`, `Category`).
    fn of(name: &str) -> Option<Attr> {
        let mut lower = [0u8; 20];
        let lower = lower.get_mut(..name.len())?;
        lower.copy_from_slice(name.as_bytes());
        lower.make_ascii_lowercase();
        Some(match &*lower {
            b"usenetdate" => Attr::UsenetDate,
            b"seeders" => Attr::Seeders,
            b"peers" => Attr::Peers,
            b"leechers" => Attr::Leechers,
            b"files" => Attr::Files,
            b"grabs" => Attr::Grabs,
            b"imdb" => Attr::Imdb,
            b"imdbid" => Attr::ImdbId,
            b"tmdbid" => Attr::TmdbId,
            b"tmdb" => Attr::Tmdb,
            b"tvdbid" => Attr::TvdbId,
            b"tvdb" => Attr::Tvdb,
            b"tvmazeid" => Attr::TvmazeId,
            b"tvmaze" => Attr::Tvmaze,
            b"traktid" => Attr::TraktId,
            b"trakt" => Attr::Trakt,
            b"rageid" => Attr::RageId,
            b"downloadvolumefactor" => Attr::DownloadVolumeFactor,
            b"uploadvolumefactor" => Attr::UploadVolumeFactor,
            b"tag" => Attr::Tag,
            b"size" => Attr::Size,
            b"magneturl" => Attr::MagnetUrl,
            b"infohash" => Attr::InfoHash,
            b"coverurl" => Attr::CoverUrl,
            b"language" => Attr::Language,
            b"category" => Attr::Category,
            _ => return None,
        })
    }
}

/// Where the reader is with respect to the feed's channel: the root element's first child
/// named `channel`, whose `item` children are the releases.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Channel {
    NotYet,
    In,
    Done,
}

/// A text field of an item: the text of the item's first child of that name, or of each.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Title,
    Guid,
    Description,
    Comments,
    PubDate,
    Language,
    Category,
}

/// What [`ItemReader`] reads of an item's children, gathered as the feed is read. Texts are
/// byte ranges of `text`.
#[derive(Default)]
struct Item<'a> {
    text: String,
    title: Option<Range<usize>>,
    guid: Option<Range<usize>>,
    description: Option<Range<usize>>,
    comments: Option<Range<usize>>,
    pub_date: Option<Range<usize>>,
    languages: Vec<Range<usize>>,
    categories: Vec<Range<usize>>,
    enclosures: Vec<Enclosure<'a>>,
    /// The `attr` elements in the Torznab or Newznab namespace that have a value and a name
    /// [`ItemReader`] reads, in order.
    attrs: Vec<(Attr, Cow<'a, str>)>,
    /// By [`Attr`]: the index in `attrs` of its first value, plus one; 0 for none.
    first: [u32; Attr::COUNT],
}

#[derive(Default)]
struct Enclosure<'a> {
    kind: Option<Cow<'a, str>>,
    url: Option<Cow<'a, str>>,
    length: Option<Cow<'a, str>>,
}

impl<'a> Item<'a> {
    fn clear(&mut self) {
        self.text.clear();
        (self.title, self.guid, self.description, self.comments, self.pub_date) = (None, None, None, None, None);
        self.languages.clear();
        self.categories.clear();
        self.enclosures.clear();
        self.attrs.clear();
        self.first = [0; Attr::COUNT];
    }

    fn push_attr(&mut self, a: Attr, value: Cow<'a, str>) {
        self.attrs.push((a, value));
        let first = &mut self.first[a as usize];
        if *first == 0 {
            *first = u32::try_from(self.attrs.len()).unwrap_or(u32::MAX);
        }
    }

    /// The first value of `a`, `None` when it is blank.
    fn attr(&self, a: Attr) -> Option<&str> {
        let i = self.first[a as usize].checked_sub(1)?;
        self.attrs.get(i as usize).map(|(_, v)| v.as_ref()).filter(|v| !v.trim().is_empty())
    }

    fn get(&self, r: &Option<Range<usize>>) -> Option<&str> {
        r.clone().map(|r| &self.text[r])
    }

    /// Where a child named `name` (compared ignoring case) puts its text, if anywhere.
    fn field_of(&self, name: &str) -> Option<Field> {
        const NAMES: [(&str, Field); 7] = [
            ("title", Field::Title),
            ("guid", Field::Guid),
            ("description", Field::Description),
            ("comments", Field::Comments),
            ("pubdate", Field::PubDate),
            ("language", Field::Language),
            ("category", Field::Category),
        ];
        let field = NAMES.iter().find(|(n, _)| n.eq_ignore_ascii_case(name))?.1;
        let first = match field {
            Field::Title => &self.title,
            Field::Guid => &self.guid,
            Field::Description => &self.description,
            Field::Comments => &self.comments,
            Field::PubDate => &self.pub_date,
            Field::Language | Field::Category => return Some(field),
        };
        first.is_none().then_some(field)
    }

    fn set(&mut self, field: Field, r: Range<usize>) {
        match field {
            Field::Title => self.title = Some(r),
            Field::Guid => self.guid = Some(r),
            Field::Description => self.description = Some(r),
            Field::Comments => self.comments = Some(r),
            Field::PubDate => self.pub_date = Some(r),
            Field::Language => self.languages.push(r),
            Field::Category => self.categories.push(r),
        }
    }
}

/// The feed read in one pass: each item of the channel is read as a release as soon as it ends,
/// and nothing else of the document is kept but the root's name and its first `<error>`.
struct Feed<'a, 'r> {
    reader: ItemReader<'r>,
    query: &'r Query,
    clock: &'r Clock<'r>,
    out: Releases,
    /// The failure of the first item that fails the feed; no item after it is read.
    failed: Option<FeedError>,
    /// Elements open.
    depth: usize,
    /// The root element's name, lower case.
    root: Option<String>,
    channel: Channel,
    in_item: bool,
    item: Item<'a>,
    /// The item's child whose text is being gathered, and where it starts in `item.text`.
    capture: Option<(Field, usize)>,
    /// Attributes that may bind a namespace (named `xmlns…`) of the open elements: the depth of
    /// their element, name and value, in document order.
    namespaces: Vec<(usize, &'a str, Cow<'a, str>)>,
    /// A prefix of `attr` elements (empty for none) and whether `namespaces` bind it to the
    /// Torznab or Newznab namespace.
    known_prefix: Option<(&'a str, bool)>,
    /// The `code` and `description` of the first `<error>` element.
    error: Option<(String, String)>,
    /// [`ItemReader::read`]'s buffer.
    link: String,
}

/// Whether an attribute named `k` may bind a namespace.
fn is_xmlns(k: &str) -> bool {
    k.as_bytes().get(..5).is_some_and(|p| p.eq_ignore_ascii_case(b"xmlns"))
}

fn attr<'v, 'a>(attrs: &'v [(&'a str, Cow<'a, str>)], name: &str) -> Option<&'v Cow<'a, str>> {
    attrs.iter().find(|(n, _)| *n == name).map(|(_, v)| v)
}

impl<'a> Feed<'a, '_> {
    /// The namespace bound to the prefix of the element `name` (`xmlns:prefix`, or `xmlns`
    /// without one, compared ignoring case) on the element itself or its nearest ancestor that
    /// binds it.
    fn namespace<'s>(&'s self, name: &str, own: &'s [(&'a str, Cow<'a, str>)]) -> Option<&'s str> {
        let binds = |k: &str| match name.split_once(':') {
            Some((prefix, _)) => k
                .as_bytes()
                .split_at_checked(6)
                .is_some_and(|(x, p)| x.eq_ignore_ascii_case(b"xmlns:") && p.eq_ignore_ascii_case(prefix.as_bytes())),
            None => k.eq_ignore_ascii_case("xmlns"),
        };
        if let Some((_, v)) = own.iter().find(|(k, _)| binds(k)) {
            return Some(v);
        }
        let mut found = None;
        for (depth, k, v) in self.namespaces.iter().rev() {
            if found.is_some_and(|(d, _)| d != *depth) {
                break;
            }
            if binds(k) {
                found = Some((*depth, v.as_ref()));
            }
        }
        found.map(|(_, v)| v)
    }

    /// Whether an `attr` element named `name` with attributes `attrs` is in the Torznab or the
    /// Newznab namespace.
    fn known_namespace(&mut self, name: &'a str, attrs: &[(&'a str, Cow<'a, str>)]) -> bool {
        let prefix = name.split_once(':').map_or("", |(p, _)| p);
        let own = attrs.iter().any(|(k, _)| is_xmlns(k));
        if !own
            && let Some((p, known)) = self.known_prefix
            && p == prefix
        {
            return known;
        }
        let known = self.namespace(name, attrs).is_some_and(|ns| ns == TORZNAB_NS || ns == NEWZNAB_NS);
        if !own {
            self.known_prefix = Some((prefix, known));
        }
        known
    }

    fn item_child(&mut self, name: &'a str, attrs: &mut [(&'a str, Cow<'a, str>)], empty: bool) {
        let is_attr = match name.as_bytes() {
            [rest @ .., a, b, c, d] if [a, b, c, d].map(u8::to_ascii_lowercase) == *b"attr" => {
                rest.is_empty() || rest.ends_with(b":")
            }
            _ => false,
        };
        if name.eq_ignore_ascii_case("enclosure") {
            let mut take = |n: &str| attrs.iter_mut().find(|(k, _)| *k == n).map(|(_, v)| std::mem::take(v));
            let (kind, url, length) = (take("type"), take("url"), take("length"));
            self.item.enclosures.push(Enclosure { kind, url, length });
        } else if is_attr {
            if self.known_namespace(name, attrs)
                && let Some(a) = attr(attrs, "name").and_then(|n| Attr::of(n))
                && let Some((_, v)) = attrs.iter_mut().find(|(k, _)| *k == "value")
            {
                self.item.push_attr(a, std::mem::take(v));
            }
        } else if let Some(field) = self.item.field_of(name) {
            let at = self.item.text.len();
            if empty {
                self.item.set(field, at..at);
            } else {
                self.capture = Some((field, at));
            }
        }
    }

    fn end_item(&mut self) {
        if self.failed.is_some() {
            self.item.clear();
            return;
        }
        let mark = self.out.mark();
        match self.reader.read(&self.item, &mut self.out, &mut self.link, self.clock) {
            Ok(Some(v)) if wanted(self.out.categories_at(v.categories), &self.query.categories) => {
                self.out.push_values(v)
            }
            Ok(_) => self.out.rollback(mark),
            Err(e) => self.failed = Some(e),
        }
        self.item.clear();
    }
}

impl<'a> crate::html::xml::Sink<'a> for Feed<'a, '_> {
    fn start(&mut self, name: &'a str, attrs: &mut [(&'a str, Cow<'a, str>)], empty: bool) {
        let depth = self.depth + 1;
        if self.error.is_none() && name.eq_ignore_ascii_case("error") {
            let text = |n: &str| attr(attrs, n).map_or_else(String::new, |v| v.to_string());
            self.error = Some((text("code"), text("description")));
        }
        match depth {
            1 => self.root = Some(name.to_ascii_lowercase()),
            2 if self.channel == Channel::NotYet && name.eq_ignore_ascii_case("channel") => {
                self.channel = if empty { Channel::Done } else { Channel::In }
            }
            3 if self.channel == Channel::In && name.eq_ignore_ascii_case("item") => {
                self.in_item = !empty;
                if empty {
                    self.end_item();
                }
            }
            4 if self.in_item => self.item_child(name, attrs, empty),
            _ => {}
        }
        if !empty {
            self.depth = depth;
            for (k, v) in attrs.iter() {
                if is_xmlns(k) {
                    self.namespaces.push((depth, k, v.clone()));
                    self.known_prefix = None;
                }
            }
        }
    }

    fn end(&mut self) {
        let depth = self.depth;
        while self.namespaces.last().is_some_and(|&(d, _, _)| d == depth) {
            self.namespaces.pop();
            self.known_prefix = None;
        }
        match depth {
            2 if self.channel == Channel::In => self.channel = Channel::Done,
            3 if self.in_item => {
                self.in_item = false;
                self.end_item();
            }
            4 => {
                if let Some((field, at)) = self.capture.take() {
                    let end = self.item.text.len();
                    self.item.set(field, at..end);
                }
            }
            _ => {}
        }
        self.depth -= 1;
    }

    fn text(&mut self, text: &str) {
        if self.capture.is_some() {
            self.item.text.push_str(text);
        }
    }

    fn comment(&mut self, _: &str) {}
}

struct ItemReader<'a> {
    base: &'a release::UrlBase<'a>,
    caps: &'a Caps,
    /// A Newznab feed: the item is an nzb file, dated by `usenetdate`, without torrent fields.
    usenet: bool,
}

impl ItemReader<'_> {
    /// `link` resolved against the page's address into `out`; nothing for a blank link.
    fn resolve_into(&self, link: &str, out: &mut String) -> bool {
        let link = link.trim();
        if !link.is_empty() {
            self.base.resolve_into(link, out);
        }
        !link.is_empty()
    }

    /// [`ItemReader::resolve_into`] the release's text.
    fn push_resolved(&self, link: &str, out: &mut Releases) -> Option<release::Span> {
        let start = out.text_mut().len();
        self.resolve_into(link, out.text_mut()).then(|| out.span_from(start))
    }

    /// The release, `None` when the item is left out; `Err` fails the whole feed.
    /// `link` is a buffer for the release's link.
    fn read(
        &self,
        item: &Item<'_>,
        out: &mut Releases,
        link: &mut String,
        clock: &Clock<'_>,
    ) -> Result<Option<ReleaseValues>, FeedError> {
        let attr = |a: Attr| item.attr(a);
        let all = |a: Attr| item.attrs.iter().filter(move |(k, _)| *k == a).map(|(_, v)| v.as_ref());

        // A Newznab item is dated by its `usenetdate` when it has one (observed, `nzitems`: it
        // wins over `pubDate`, and a feed date without a zone is UTC). One that does not read
        // falls back to `pubDate` (assumed: not recorded). Without either the feed fails.
        let usenet_date =
            if self.usenet { attr(Attr::UsenetDate).and_then(|d| parse_pub_date(d, clock)) } else { None };
        let published = match usenet_date {
            Some(t) => t,
            None => {
                let Some(date_text) = item.get(&item.pub_date).filter(|d| !d.trim().is_empty()) else {
                    return Err(FeedError::MissingDate);
                };
                let Some(published) = parse_pub_date(date_text, clock) else { return Ok(None) };
                published
            }
        };

        // The torrent: the enclosure of the torrent type, else the magnet type, else one without
        // a type (Prowlarr then takes the first enclosure's link with size 0, an nzb one
        // too). The nzb: the enclosure of the nzb type, else one without a type (observed: a
        // torrent enclosure before it is passed over). An item whose enclosures are all of
        // another kind, or that has none, is left out.
        let typed = |t: &str| item.enclosures.iter().find(|e| e.kind.as_deref() == Some(t));
        let untyped = || item.enclosures.iter().find(|e| e.kind.is_none());
        let chosen = if self.usenet {
            typed(NZB).or_else(untyped)
        } else {
            typed(TORRENT).or_else(|| typed(MAGNET)).or_else(untyped)
        };
        let Some(enclosure) = chosen else {
            return Ok(None);
        };
        link.clear();
        if !enclosure.url.as_deref().is_some_and(|u| self.resolve_into(u, link)) {
            return Ok(None);
        }
        let link = link.as_str();

        // Numbers that do not read fail the item (observed for `seeders`); missing ones stay
        // missing. An nzb has no peers: a Newznab site's `seeders` is not read (observed).
        let int = |a: Attr| -> Result<Option<i64>, ()> {
            if self.usenet {
                return Ok(None);
            }
            attr(a).map(|v| v.trim().parse::<i32>().map(i64::from).map_err(|_| ())).transpose()
        };
        let Ok(seeders) = int(Attr::Seeders) else { return Ok(None) };
        let peers = match int(Attr::Peers) {
            Err(()) => return Ok(None),
            Ok(Some(p)) => Some(p),
            Ok(None) => match (seeders, attr(Attr::Leechers)) {
                (Some(s), Some(l)) => match l.trim().parse::<i32>() {
                    Ok(l) => Some(s + i64::from(l)),
                    Err(_) => return Ok(None),
                },
                _ => None,
            },
        };
        let count = |v: Option<i64>| v.map(|n| n.max(0) as u64);
        let id = |names: &[Attr]| {
            names
                .iter()
                .find_map(|&n| attr(n).and_then(|v| v.trim().parse::<i32>().ok()))
                .filter(|&n| n > 0)
                .map(|n| n as u64)
        };
        // An IMDb id may carry its `tt` (Prowlarr then reads none).
        let imdb = [Attr::Imdb, Attr::ImdbId]
            .iter()
            .find_map(|&n| {
                attr(n).and_then(|v| {
                    let v = v.trim();
                    v.strip_prefix("tt").unwrap_or(v).parse::<i32>().ok()
                })
            })
            .filter(|&n| n > 0)
            .map(|n| n as u64);
        let factor =
            |a: Attr| attr(a).and_then(|v| v.trim().parse::<f64>().ok()).filter(|f| f.is_finite()).unwrap_or(1.0);
        let (down, up) = (factor(Attr::DownloadVolumeFactor), factor(Attr::UploadVolumeFactor));
        // An nzb has no ratio, so no flags (stated as none).
        let mut flags = tags::STATED;
        if !self.usenet {
            if up == 2.0 {
                flags |= tags::DOUBLE_UPLOAD;
            }
            if down == 0.5 {
                flags |= tags::HALF_LEECH;
            }
            if down == 0.0 {
                flags |= tags::FREELEECH;
            }
            if all(Attr::Tag).any(|t| t.eq_ignore_ascii_case("internal")) {
                flags |= tags::INTERNAL;
            }
            if all(Attr::Tag).any(|t| t.eq_ignore_ascii_case("scene")) {
                flags |= tags::SCENE;
            }
        }
        let size = attr(Attr::Size)
            .and_then(|v| v.trim().parse::<i64>().ok())
            .or_else(|| enclosure.length.as_deref().and_then(|v| v.trim().parse::<i64>().ok()))
            .unwrap_or(0);

        let title = item.get(&item.title).unwrap_or("Unknown");
        let mut v = ReleaseValues::new(out.push_text(title));
        v.guid = item.get(&item.guid).map(|g| out.push_text(g));
        v.description = item.get(&item.description).filter(|d| !d.is_empty()).map(|d| out.push_text(d));
        v.details = item.get(&item.comments).and_then(|mut c| {
            while let Some(rest) = c.strip_suffix("#comments") {
                c = rest;
            }
            self.push_resolved(c, out)
        });
        if self.usenet {
            v.download = Some(out.push_text(link));
        } else {
            let magnet_attr = attr(Attr::MagnetUrl).filter(|m| m.trim().starts_with("magnet:")).map(str::trim);
            if link.starts_with("magnet:") {
                v.magnet = Some(out.push_text(link));
            } else {
                v.download = Some(out.push_text(link));
                v.magnet = magnet_attr.map(|m| out.push_text(m));
            }
            // The info hash: the attribute, else the magnet's (Prowlarr reads only the attribute);
            // written empty when there is neither (observed).
            let hash = attr(Attr::InfoHash)
                .map(|h| Cow::Borrowed(h.trim()))
                .or_else(|| {
                    magnet_attr.or(link.starts_with("magnet:").then_some(link)).and_then(release::magnet_infohash_str)
                })
                .unwrap_or_default();
            v.infohash = Some(out.push_text(&hash));
        }
        v.poster = attr(Attr::CoverUrl).and_then(|c| self.push_resolved(c, out));
        let mut languages: Vec<&str> = all(Attr::Language).filter(|l| !l.trim().is_empty()).collect();
        if languages.is_empty() {
            languages = item.languages.iter().map(|r| &item.text[r.clone()]).filter(|l| !l.trim().is_empty()).collect();
        }
        // Newznab sites list languages in one value: `English, French` is two (observed).
        if self.usenet {
            languages = languages.iter().flat_map(|l| l.split(',')).map(str::trim).filter(|l| !l.is_empty()).collect();
        }
        if !languages.is_empty() {
            v.languages = Some(out.push_text(&languages.join("\n")));
        }

        // Categories: the `category` attributes, else `<category>` elements, through the caps;
        // a standard id the caps do not list is kept as itself (Prowlarr drops it).
        let from_attrs = all(Attr::Category).next().is_some();
        let elements = item.categories.iter().map(|r| &item.text[r.clone()]).filter(|_| !from_attrs);
        let mark = out.mark();
        let from = out.categories_mut().len();
        for c in all(Attr::Category).chain(elements).map(str::trim) {
            let before = out.categories_mut().len();
            self.caps.map.add_release_categories(c, out.categories_mut(), from);
            if out.categories_mut().len() == before
                && !self.caps.map.mappings.iter().any(|m| m.tracker == *c)
                && let Ok(n) = c.parse::<u32>()
                && STANDARD.iter().any(|(i, _)| *i == n)
                && !out.categories_mut()[from..].contains(&n)
            {
                out.categories_mut().push(n);
            }
        }
        v.categories = out.categories_since(mark);

        v.size = Some(size);
        // Written as 0 when the site gives none (observed).
        v.files = Some(id(&[Attr::Files]).unwrap_or(0));
        v.grabs = Some(id(&[Attr::Grabs]).unwrap_or(0));
        v.seeders = count(seeders);
        v.peers = count(peers);
        v.published = published;
        if !self.usenet {
            v.download_volume_factor = Some(down);
            v.upload_volume_factor = Some(up);
        }
        v.imdb = imdb;
        v.tmdb = id(&[Attr::TmdbId, Attr::Tmdb]);
        v.tvdb = id(&[Attr::TvdbId, Attr::Tvdb]);
        v.tvmaze = id(&[Attr::TvmazeId, Attr::Tvmaze]);
        v.trakt = id(&[Attr::TraktId, Attr::Trakt]);
        v.tvrage = id(&[Attr::RageId]);
        v.tags = flags;
        Ok(Some(v))
    }
}

/// A feed's `pubDate`: RFC 822 (`Tue, 10 Nov 2026 10:00:00 +0000`; weekday and seconds optional,
/// one- or two-digit day), the weekday checked against the date as .NET does (observed: an item
/// with the wrong one is left out); RFC 822's zone names are read (`EST` is -05:00; Prowlarr
/// reads it as UTC), another name as UTC. Other forms (ISO 8601, `2026-11-01 12:34:56`)
/// through the general reader, a time without a zone being UTC (observed: Newznab's
/// `usenetdate`, `nzitems` item 07).
pub fn parse_pub_date(text: &str, clock: &Clock<'_>) -> Option<Timestamp> {
    let t = text.trim();
    if let Some(ts) = rfc822(t) {
        return ts;
    }
    date::parse_loose(t, &Clock { now: clock.now, zone: &date::FixedZone(0) }).ok()
}

/// `Some(None)`: RFC 822 in form but not a valid date (a wrong weekday); `None`: not that form.
fn rfc822(t: &str) -> Option<Option<Timestamp>> {
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
    let (weekday, rest) = match t.split_once(',') {
        Some((w, rest)) => (Some(w.trim()), rest),
        None => (None, t),
    };
    let mut parts = rest.split_ascii_whitespace();
    let (day, month, year, time) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let zone = parts.next();
    if parts.next().is_some() {
        return None;
    }
    let first3 = |w: &str| w.as_bytes().get(..3).map(<[u8]>::to_ascii_lowercase);
    let day: u32 = day.parse().ok().filter(|d| (1..=31).contains(d))?;
    let month = first3(month).and_then(|m| MONTHS.iter().position(|n| n.as_bytes() == m))? as u32 + 1;
    let year: i64 = match (year.len(), year.parse::<i64>().ok()?) {
        (4, y) => y,
        (2, y) => {
            if y < 50 {
                2000 + y
            } else {
                1900 + y
            }
        }
        _ => return None,
    };
    let mut hms = time.split(':');
    let h: i64 = hms.next()?.parse().ok().filter(|h| *h < 24)?;
    let m: i64 = hms.next()?.parse().ok().filter(|m| *m < 60)?;
    let s: i64 = match hms.next() {
        Some(s) => s.parse().ok().filter(|s| *s < 61)?,
        None => 0,
    };
    if hms.next().is_some() {
        return None;
    }
    let offset: i64 = match zone {
        None => 0,
        Some(z)
            if (z.starts_with('+') || z.starts_with('-'))
                && z.len() == 5
                && z[1..].bytes().all(|b| b.is_ascii_digit()) =>
        {
            let n: i64 = z[1..].parse().ok()?;
            let secs = (n / 100) * 3600 + (n % 100) * 60;
            if z.starts_with('-') { -secs } else { secs }
        }
        Some(z) if z.bytes().all(|b| b.is_ascii_alphabetic()) => match z.to_ascii_uppercase().as_str() {
            "EDT" => -4 * 3600,
            "EST" | "CDT" => -5 * 3600,
            "CST" | "MDT" => -6 * 3600,
            "MST" | "PDT" => -7 * 3600,
            "PST" => -8 * 3600,
            _ => 0,
        },
        Some(_) => return None,
    };
    let days = date::days_from_civil(year, month, day);
    let day_exists = date::civil_from_days(days) == (year, month, day);
    if !day_exists {
        return Some(None);
    }
    if let Some(w) = weekday {
        let ok = first3(w).and_then(|w| DAYS.iter().position(|d| d.as_bytes() == w))
            == Some(((days + 4).rem_euclid(7)) as usize);
        if !ok {
            return Some(None);
        }
    }
    Some(Some(Timestamp(days * 86_400 + h * 3600 + m * 60 + s - offset)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp(body: &str) -> Response {
        Response { status: 200, headers: vec![], body: body.as_bytes().to_vec() }
    }

    #[test]
    fn rfc822_dates() {
        let at = |t: &str| rfc822(t).flatten().map(|t| t.0);
        assert_eq!(at("Tue, 10 Nov 2026 10:00:00 +0000"), Some(1_794_304_800));
        assert_eq!(at("Tue, 10 Nov 2026 10:00:00 GMT"), Some(1_794_304_800));
        assert_eq!(at("10 Nov 2026 10:00:00 +0530"), Some(1_794_304_800 - 19_800));
        assert_eq!(at("Tue, 10 Nov 2026 10:00:00 EST"), Some(1_794_304_800 + 18_000));
        assert_eq!(at("Mon, 9 Nov 2026 10:00 +0000"), Some(1_794_304_800 - 86_400));
        assert_eq!(rfc822("Mon, 10 Nov 2026 10:00:00 +0000"), Some(None), "wrong weekday");
        assert_eq!(rfc822("Mon, 31 Nov 2026 10:00:00 +0000"), Some(None), "no such day");
        assert_eq!(rfc822("2026-11-10T10:00:00Z"), None);
        assert_eq!(rfc822("Tué, 10 abé 2026 10:00:00 +0000"), None, "a month cut inside a character");
        assert_eq!(rfc822("Tué, 10 Nov 2026 10:00:00 +0000"), Some(None), "a weekday cut inside a character");
    }

    #[test]
    fn entities_of_html_are_read_and_xml_stays_well_formed() {
        assert_eq!(
            replace_html_entities("a &eacute; &nbsp;b &amp; &lt; &AMP; &nosuch; & c"),
            "a é \u{a0}b &amp; &lt; &amp; &nosuch; & c"
        );
        assert_eq!(replace_html_entities("a &"), "a &");
        assert_eq!(replace_html_entities("&eacute"), "&eacute");
    }

    #[test]
    fn caps_map_site_categories_as_prowlarr_does() {
        let caps = Caps::parse(
            &resp(r#"<caps><searching><search available="yes"/><tv-search available="yes" supportedParams="Q,season,EP,nosuch"/><music-search available="yes"/></searching>
            <categories><category id="1" name="Anime"><subcat id="11" name="Subbed"/></category><category id="5000" name="tv"><subcat id="5070" name="Anime"/><subcat id="5999" name="Weird"/></category>
            <category id="2000" name="Filme"/><category id="8010" name="Misc"/><category id="3" name="Movies stuff"/></categories></caps>"#),
            "http://x/api?t=caps",
            Protocol::Torrent,
        )
        .unwrap();
        assert_eq!(caps.tv.params, ["q", "season", "ep"]);
        assert_eq!(caps.music.params, ["q"], "Torznab's name for music search");
        let got: Vec<(u32, u32)> = caps.categories.iter().map(|c| (c.id, c.standard)).collect();
        assert_eq!(
            got,
            [(11, 8010), (1, 8000), (5070, 5070), (5999, 5050), (5000, 5000), (2000, 2000), (8010, 8010), (3, 2000)]
        );
        assert_eq!(caps.map.tracker_categories(&[8000]), ["11", "1", "8010"]);
    }

    #[test]
    fn errors_say_what_failed() {
        let url = "http://x/api?t=search";
        let caps = Caps::default();
        let ix = Indexer { settings: Settings::default(), caps };
        let clock = Clock { now: Timestamp(0), zone: &date::FixedZone(0) };
        let read = |body: &str| ix.read(&Query::default(), &resp(body), url, &clock).map(|r| r.len());
        assert_eq!(
            read(r#"<error code="100" description="Incorrect user credentials"/>"#),
            Err(FeedError::Auth("Invalid API key".into()))
        );
        assert_eq!(
            read(r#"<error code="200" description="Missing parameter"/>"#),
            Err(FeedError::Auth("Indexer requires an API key".into()))
        );
        assert_eq!(
            read(r#"<rss><channel><error code="500" description="Request limit reached"/></channel></rss>"#),
            Err(FeedError::RequestLimit)
        );
        assert!(matches!(read("<html><body>Log in</body></html>"), Err(FeedError::NotTorznab(_))));
        assert!(matches!(read(""), Err(FeedError::Xml(_))));
        assert_eq!(read("\u{feff}<rss><channel/></rss>"), Ok(0));
        assert_eq!(read("<rss><channel><item><title>x</title></item></channel></rss>"), Err(FeedError::MissingDate));
        // Newznab: any description naming the key, without one in the URL (`nzerrapikey`).
        let apikey = r#"<error code="200" description="Missing parameter (apikey)"/>"#;
        assert!(matches!(read(apikey), Err(FeedError::Api { .. })), "Torznab's rule is the exact text");
        let nz =
            Indexer { settings: Settings { protocol: Protocol::Usenet, ..Settings::default() }, caps: Caps::default() };
        let nz_read = |body: &str, url: &str| nz.read(&Query::default(), &resp(body), url, &clock).map(|r| r.len());
        assert_eq!(nz_read(apikey, url), Err(FeedError::Auth("Indexer requires an API key".into())));
        assert!(
            matches!(nz_read(apikey, "http://x/api?t=search&apikey=k"), Err(FeedError::Api { .. })),
            "a key was sent: the site's error as it is"
        );
        let item = |attrs: &str| {
            format!(
                r#"<rss xmlns:newznab="{NEWZNAB_NS}"><channel><item><title>x</title><enclosure url="http://x/1.nzb" type="application/x-nzb"/><newznab:attr name="category" value="5000"/>{attrs}</item></channel></rss>"#
            )
        };
        assert_eq!(
            nz_read(&item(r#"<newznab:attr name="usenetdate" value="Mon, 09 Nov 2026 22:00:00 +0000"/>"#), url),
            Ok(1)
        );
        assert_eq!(nz_read(&item(""), url), Err(FeedError::MissingDate));
    }

    #[test]
    fn attr_names_are_read_ignoring_case_and_the_first_value_counts() {
        assert!(Attr::of("DownloadVolumeFactor") == Some(Attr::DownloadVolumeFactor));
        assert!(Attr::of("SEEDERS") == Some(Attr::Seeders));
        assert!(Attr::of("downloadvolumefactorx").is_none());
        assert!(Attr::of("seeder").is_none());
        assert!(Attr::of("").is_none());
        let mut item = Item::default();
        item.push_attr(Attr::Seeders, " ".into());
        item.push_attr(Attr::Seeders, "5".into());
        item.push_attr(Attr::Peers, "7".into());
        assert_eq!((item.attr(Attr::Seeders), item.attr(Attr::Peers), item.attr(Attr::Grabs)), (None, Some("7"), None));
        item.clear();
        item.push_attr(Attr::Peers, "8".into());
        assert_eq!((item.attr(Attr::Seeders), item.attr(Attr::Peers)), (None, Some("8")));
    }
}

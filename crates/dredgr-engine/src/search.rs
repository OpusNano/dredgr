//! The search flow as a step machine: the engine says which HTTP request it needs next,
//! the caller sends it and feeds back the response, and at the end the engine returns releases or
//! a typed error. No I/O happens here, so the requests a search makes are plain values that tests
//! can compare with what Prowlarr sends.
//!
//! ```text
//! let mut run = compiled.search(&config, &mut session, &query, clock);
//! let releases = loop {
//!     match run.step() {
//!         Step::Request(req) => run.feed(transport.send(req)),
//!         Step::Done(outcome) => break outcome,
//!     }
//! };
//! ```
//!
//! A definition that needs what the flow cannot do is refused with [`SearchError::Unsupported`]
//! before any request is made, never run half-way.
//!
//! The order of work follows the format reference: keywords through `keywordsfilters`, one request
//! per selected path with the inputs rendered and encoded, then rows, then fields in the order
//! written, then row filters, then the release. Details the reference leaves open are marked
//! **Probe**, to be settled against Prowlarr with the probe definitions in `rig/defs/`; the
//! request-building ones are settled by comparing requests with Prowlarr's in the rig.

use std::borrow::Cow;
use std::fmt;
use std::ops::ControlFlow;

use crate::categories::CategoryMap;
use crate::css;
use crate::date::{self, Clock, Timestamp, Zone};
use crate::definition::{self, Definition, Diagnostic, Field, Privacy, ResponseKind, Sel, Severity, Tpl};
use crate::encoding::{self, Encoding};
use crate::filter::{self, Env};
use crate::html::{DOCUMENT, Document, NodeId};
use crate::json::{self, Scope};
use crate::login::{LoginEnv, LoginError, LoginFlow, Session};
use crate::release::{self, Mark, ReleaseValues, Releases};
use crate::template::{Context, RenderError, Value, Var};

mod download;
pub use download::{is_bencode_dict, is_torrent, magnet_link};

/// The slot of a literal release field name, at compile time.
macro_rules! slot {
    ($name:literal) => {
        const {
            match release_slot($name) {
                Some(k) => k,
                None => panic!("not a release field"),
            }
        }
    };
}

/// The Torznab search functions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SearchType {
    #[default]
    Search,
    Tv,
    Movie,
    Music,
    Book,
}

impl SearchType {
    /// The value of `.Query.Type`.
    pub fn query_type(self) -> &'static str {
        match self {
            SearchType::Search => "search",
            SearchType::Tv => "tvsearch",
            SearchType::Movie => "movie",
            SearchType::Music => "music",
            SearchType::Book => "book",
        }
    }
}

/// A search as a client asked for it. Values are kept as the client sent them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Query {
    pub kind: SearchType,
    pub q: Option<String>,
    /// Standard or custom category ids.
    pub categories: Vec<u32>,
    pub season: Option<String>,
    pub ep: Option<String>,
    pub imdbid: Option<String>,
    pub tvdbid: Option<String>,
    pub tmdbid: Option<String>,
    pub rid: Option<String>,
    pub tvmazeid: Option<String>,
    pub traktid: Option<String>,
    pub doubanid: Option<String>,
    pub year: Option<String>,
    pub genre: Option<String>,
    pub album: Option<String>,
    pub artist: Option<String>,
    pub label: Option<String>,
    pub track: Option<String>,
    pub author: Option<String>,
    pub title: Option<String>,
    pub publisher: Option<String>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
    /// Age in days and size in bytes the client wants releases within. Generic Torznab passes
    /// them to the site; dredgr's server drops releases older than `maxage` for every indexer
    /// ([`Query::oldest`]), as Prowlarr does (observed for definitions, Generic Torznab and
    /// Torrent RSS). The others are not applied (nor by Prowlarr: no app sends them).
    pub minage: Option<u32>,
    pub maxage: Option<u32>,
    pub minsize: Option<u64>,
    pub maxsize: Option<u64>,
}

impl Query {
    /// The oldest publication date `maxage` lets through at `now`: `maxage` days of 86,400 s
    /// before it; none without `maxage` or with `maxage=0` (observed: Prowlarr then drops
    /// nothing). Prowlarr cuts an hour later in the rig's zone, UTC+1 (EXPLAINED
    /// `maxage-whole-days`).
    pub fn oldest(&self, now: Timestamp) -> Option<Timestamp> {
        self.maxage.filter(|&days| days > 0).map(|days| Timestamp(now.0 - i64::from(days) * 86_400))
    }

    /// The episode part of a TV search: `S01E02`, `S01`, or `2024.01.15` for a daily show (the
    /// apps send `season=2024&ep=01/15`). **Probe**: the exact forms.
    pub fn episode_string(&self) -> Option<String> {
        if self.kind != SearchType::Tv {
            return None;
        }
        let season = self.season.as_deref().map(str::trim).filter(|s| !s.is_empty())?;
        let ep = self.ep.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let num = |s: &str| s.parse::<u32>().ok();
        match (num(season), ep) {
            (Some(s), Some(e)) if e.contains('/') => Some(format!("{s:04}.{}", e.replace('/', "."))),
            (Some(s), Some(e)) => match num(e) {
                Some(e) => Some(format!("S{s:02}E{e:02}")),
                None => Some(format!("S{s:02}E{e}")),
            },
            (Some(s), None) => Some(format!("S{s:02}")),
            (None, _) => None,
        }
    }

    /// `.Query.Keywords`: the search term, then for a TV search the episode string and for a
    /// movie search the year (observed: `q=The Show&season=1&ep=2` gives `The Show S01E02`,
    /// `t=movie&year=1999` gives `1999`). **Probe**: the year in other search types, and how the
    /// term is cleaned.
    pub fn keywords(&self) -> String {
        let q = self.q.as_deref().unwrap_or("").trim();
        let extra = match self.kind {
            SearchType::Tv => self.episode_string(),
            SearchType::Movie => self.year.as_deref().map(str::trim).filter(|y| !y.is_empty()).map(str::to_string),
            _ => None,
        };
        match extra {
            Some(e) if q.is_empty() => e,
            Some(e) => format!("{q} {e}"),
            None => q.to_string(),
        }
    }

    fn imdb_digits(&self) -> Option<&str> {
        let id = self.imdbid.as_deref()?.trim();
        let digits = id.strip_prefix("tt").unwrap_or(id);
        (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some(digits)
    }
}

/// The indexer's settings as `.Config` sees them, plus `sitelink`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub sitelink: String,
    values: Vec<(String, SettingKind, ConfigValue)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingKind {
    Text,
    Checkbox,
    MultiSelect,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ConfigValue {
    Null,
    Str(String),
    List(Vec<String>),
}

impl Config {
    /// The definition's defaults, with `sitelink` set to the configured base address.
    ///
    /// **Probe**: a checkbox reads `True` when ticked and null when not (as `.True`/`.False`);
    /// an empty text setting reads as the empty string.
    pub fn new(def: &Definition, sitelink: &str) -> Config {
        let mut config = Config { sitelink: sitelink.to_string(), values: Vec::new() };
        match &def.settings {
            None => {
                for name in ["username", "password"] {
                    config.values.push((name.to_string(), SettingKind::Text, ConfigValue::Str(String::new())));
                }
            }
            Some(settings) => {
                for s in settings {
                    let kind = match s.kind.as_str() {
                        "checkbox" => SettingKind::Checkbox,
                        "multi-select" => SettingKind::MultiSelect,
                        _ => SettingKind::Text,
                    };
                    let value = match kind {
                        SettingKind::Checkbox => checkbox(s.default.as_deref().unwrap_or("false")),
                        SettingKind::MultiSelect => ConfigValue::List(s.defaults.clone()),
                        SettingKind::Text => ConfigValue::Str(s.default.clone().unwrap_or_default()),
                    };
                    config.values.push((s.name.clone(), kind, value));
                }
            }
        }
        config
    }

    /// Set a setting from text, as a user would. A checkbox takes `true` or `false`; a
    /// multi-select takes its values separated by commas. An unknown name is added as text.
    pub fn set(&mut self, name: &str, value: &str) {
        let kind = self.values.iter().find(|(n, _, _)| n == name).map_or(SettingKind::Text, |(_, k, _)| *k);
        let new = match kind {
            SettingKind::Checkbox => checkbox(value),
            SettingKind::MultiSelect => {
                ConfigValue::List(value.split(',').map(str::to_string).filter(|s| !s.is_empty()).collect())
            }
            SettingKind::Text => ConfigValue::Str(value.to_string()),
        };
        match self.values.iter_mut().find(|(n, _, _)| n == name) {
            Some(slot) => slot.2 = new,
            None => self.values.push((name.to_string(), kind, new)),
        }
    }

    /// What `.Config.<name>` reads: a setting's value, or the base address for `sitelink`.
    pub fn get(&self, name: &str) -> Value<'_> {
        if name == "sitelink" {
            return Value::Str(Cow::Borrowed(&self.sitelink));
        }
        match self.values.iter().find(|(n, _, _)| n == name).map(|(_, _, v)| v) {
            None | Some(ConfigValue::Null) => Value::Null,
            Some(ConfigValue::Str(s)) => Value::Str(Cow::Borrowed(s)),
            Some(ConfigValue::List(l)) => Value::List(Cow::Borrowed(l)),
        }
    }
}

/// A ticked checkbox reads as the text `.True` (observed: `x{{ .Config.flag }}x` rendered as
/// `x.Truex`), an unticked one as null.
fn checkbox(text: &str) -> ConfigValue {
    if text.eq_ignore_ascii_case("true") { ConfigValue::Str(".True".into()) } else { ConfigValue::Null }
}

/// The URL as .NET's `Uri` class leaves it, which is what Prowlarr sends: characters a URI
/// cannot hold (space, `"`, `<`, `>`, `\`, `^`, `` ` ``, `{`, `|`, `}`, controls, non-ASCII) are
/// percent-encoded, and percent-encoded unreserved characters (letters, digits, `-._~`) are
/// decoded (observed: input names `sp ace` and `br[]` went out as `sp%20ace` and `br[]`, a `~`
/// encoded as `%7E` went out as `~`). **Probe**: the rest of `Uri`'s rules.
pub(crate) fn uri_normalize(url: &str) -> String {
    if !uri_needs_change(url) {
        return url.to_string();
    }
    uri_rewrite(url)
}

/// An `Accept` value as Prowlarr's HTTP client sends it: media types joined by `, `, parameters
/// by `; ` (observed 2026-11-13, `cargo xtask corpus`, sexypics: `a,b;q=0.9` is sent as
/// `a, b; q=0.9`). **Probe**: other headers the client parses (none in the corpus but
/// `User-Agent`, which is sent as written).
fn accept_as_sent(value: &str) -> String {
    value
        .split(',')
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|m| m.split(';').map(str::trim).collect::<Vec<_>>().join("; "))
        .collect::<Vec<_>>()
        .join(", ")
}

/// [`uri_normalize`] of the end of `buf` from `start`, in place: a link as .NET's `Uri` leaves
/// it, past its host (native trackers' links too, `dredgr-native`).
pub fn uri_normalize_tail(buf: &mut String, start: usize) {
    if uri_needs_change(&buf[start..]) {
        let fixed = uri_rewrite(&buf[start..]);
        buf.truncate(start);
        buf.push_str(&fixed);
    }
}

/// Whether [`uri_normalize`] changes anything: a byte it encodes, or a `%` (a valid escape may
/// be decoded or have its hex digits upper-cased; an invalid one is encoded).
fn uri_needs_change(url: &str) -> bool {
    url.bytes().any(|c| matches!(c, b' ' | b'"' | b'<' | b'>' | b'\\' | b'^' | b'`' | b'{' | b'|' | b'}' | b'%' | 0..=0x1f | 0x7f..=0xff))
}

fn uri_rewrite(url: &str) -> String {
    let b = url.as_bytes();
    let mut out = String::with_capacity(url.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'%' && i + 2 < b.len() {
            let hex = |x: u8| (x as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                let v = (h * 16 + l) as u8;
                if v.is_ascii_alphanumeric() || matches!(v, b'-' | b'.' | b'_' | b'~') {
                    out.push(v as char);
                } else {
                    out.push('%');
                    out.push((b[i + 1] as char).to_ascii_uppercase());
                    out.push((b[i + 2] as char).to_ascii_uppercase());
                }
                i += 3;
                continue;
            }
        }
        match c {
            b' ' | b'"' | b'<' | b'>' | b'\\' | b'^' | b'`' | b'{' | b'|' | b'}' | b'%' | 0..=0x1f | 0x7f..=0xff => {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                out.push('%');
                out.push(HEX[usize::from(c >> 4)] as char);
                out.push(HEX[usize::from(c & 15)] as char);
            }
            _ => out.push(c as char),
        }
        i += 1;
    }
    out
}

/// A definition ready to run: the loaded model (with everything compiled) and its
/// category tables.
#[derive(Clone, Debug)]
pub struct CompiledDefinition {
    pub definition: Definition,
    pub categories: CategoryMap,
    /// Warnings from loading; errors make [`CompiledDefinition::compile`] fail.
    pub warnings: Vec<Diagnostic>,
    unsupported: Option<String>,
    field_info: Vec<FieldInfo>,
    row_plan: RowPlan,
    json_plan: JsonPlan,
    /// The definition's `encoding` (UTF-8 when it names one dredgr does not know; such a
    /// definition is refused, [`find_unsupported`]).
    encoding: &'static Encoding,
}

impl CompiledDefinition {
    /// Load and compile a definition. Any error diagnostic makes this fail.
    pub fn compile(yaml_text: &str) -> Result<CompiledDefinition, Vec<Diagnostic>> {
        let loaded = definition::load(yaml_text);
        if loaded.has_errors() {
            return Err(loaded.diagnostics);
        }
        let definition = loaded.definition.ok_or_else(|| loaded.diagnostics.clone())?;
        let warnings = loaded.diagnostics.into_iter().filter(|d| d.severity == Severity::Warning).collect();
        Ok(CompiledDefinition::new(definition, warnings))
    }

    /// Compile a loaded definition. `definition` is read here once (category tables, what the
    /// search flow cannot do yet); changing it afterwards is not supported.
    pub fn new(definition: Definition, warnings: Vec<Diagnostic>) -> CompiledDefinition {
        let unsupported = find_unsupported(&definition);
        let fields = &definition.search.fields;
        let field_info = fields
            .iter()
            .map(|f| FieldInfo {
                slot: release_slot(&f.name),
                shown: Shown::of(&f.name).filter(|_| reads_result(fields, &f.name)),
                append: f.modifiers.iter().any(|m| m == "append"),
                list: match f.name.as_str() {
                    "category" => Some(CategoryList::Ids),
                    "categorydesc" => Some(CategoryList::Descs),
                    _ => None,
                },
            })
            .collect();
        let row_plan = RowPlan::for_fields(fields);
        let json_plan = JsonPlan::for_fields(fields);
        let encoding = encoding::lookup(&definition.encoding).unwrap_or(&encoding::UTF8);
        CompiledDefinition {
            categories: CategoryMap::new(&definition.caps),
            definition,
            warnings,
            unsupported,
            field_info,
            row_plan,
            json_plan,
            encoding,
        }
    }

    /// What this definition needs that the search flow cannot do yet, if anything. A search of
    /// it ends with [`SearchError::Unsupported`] before any request.
    pub fn unsupported(&self) -> Option<&str> {
        self.unsupported.as_deref()
    }

    /// Whether Prowlarr filters this definition's releases by the search's term at the end of a
    /// search: those with an `andmatch` row filter (observed, `cargo xt compare`,
    /// `dredgrprobeandmatch*`). The kept releases are exactly the term filter's
    /// ([`crate::term::Words`], the query's own term, not the keywords `keywordsfilters` made;
    /// `andmatch`'s length changes nothing): no row is dropped for lacking a word of three when
    /// it holds two (`and-three`), a term of short or common words keeps none (`and-short`,
    /// `and-common`, `x`), a TV search's season is not part of it (`tv-season`).
    pub fn term_filtered(&self) -> bool {
        self.definition.search.rows.filters.iter().any(|f| matches!(f.compiled, Some(filter::Filter::AndMatch(_))))
    }

    /// Start a search. Nothing is sent until the caller asks for the first [`Step`]. The session
    /// holds the indexer's cookies; a login during the search updates it.
    pub fn search<'a>(
        &'a self,
        config: &'a Config,
        session: &'a mut Session,
        query: &'a Query,
        clock: Clock<'a>,
    ) -> SearchRun<'a> {
        SearchRun::new(self, config, session, query, clock)
    }

    /// Fetch a release's file (a grab) from `link`, a download link one of this definition's
    /// searches found, with the session's cookies and the definition's search headers, as
    /// Prowlarr sends a grab (observed 2026-11-16, `cargo xtask login grab-`). Redirects
    /// are followed (at most [`MAX_SEARCH_REDIRECTS`]; a redirect to a `magnet:` link ends the
    /// grab with it; another host gets neither the cookies nor the headers). When the site turns
    /// the grab away (a web page reached through a redirect, or answered at the link without
    /// passing the login's `test` selector; an empty answer; 401, 403; a redirect chain that
    /// ends nowhere) and the definition has a login,
    /// the run logs in once ([`SearchRun::login_due`], [`SearchRun::adopt_session`] as for a
    /// search) and asks again; Prowlarr does not, and the grab fails. The file is in
    /// [`Outcome::grabbed`]. A definition with a `download` block runs it (`before`, the
    /// link's page, its `selectors` or `infohash`: `search/download.rs`).
    pub fn grab<'a>(
        &'a self,
        config: &'a Config,
        session: &'a mut Session,
        link: &str,
        clock: Clock<'a>,
    ) -> SearchRun<'a> {
        let mut run = SearchRun::new(self, config, session, &NO_QUERY, clock);
        run.grab = Some(link.to_string());
        if self.definition.download.is_some() {
            run.vars.download_uri = Some(download::DownloadUri::new(link));
        }
        run
    }

    /// Fetch the login page and the captcha it shows, for a user to answer (what Prowlarr's
    /// `checkCaptcha` action does). Both are kept in `session` ([`Session::captcha`],
    /// [`Session::answer_captcha`]) and the next login submits that page's form with the answer,
    /// without asking for the page again. The session's cookies are left as they were. The run
    /// ends with an empty [`Outcome`]; a page without a captcha is kept as well, and
    /// [`Session::captcha`] is then `None`. Only for a `form` login with a captcha.
    pub fn captcha<'a>(&'a self, config: &'a Config, session: &'a mut Session, clock: Clock<'a>) -> SearchRun<'a> {
        let mut run = SearchRun::new(self, config, session, &NO_QUERY, clock);
        run.challenge = Some(Vec::new());
        run
    }
}

/// The query of a [`CompiledDefinition::captcha`] run: its login templates see no search.
static NO_QUERY: Query = Query {
    kind: SearchType::Search,
    q: None,
    categories: Vec::new(),
    season: None,
    ep: None,
    imdbid: None,
    tvdbid: None,
    tmdbid: None,
    rid: None,
    tvmazeid: None,
    traktid: None,
    doubanid: None,
    year: None,
    genre: None,
    album: None,
    artist: None,
    label: None,
    track: None,
    author: None,
    title: None,
    publisher: None,
    limit: None,
    offset: None,
    minage: None,
    maxage: None,
    minsize: None,
    maxsize: None,
};

/// What `.Result.<name>` holds once a release field has been read: Prowlarr puts the value it
/// read back (observed, `dredgrproberesult` and the value probes): sizes and counts as
/// numbers, dates as [`date::format_local`] gives them (`now` in UTC), factors as .NET writes a
/// double, ids as numbers, the genre as [`release::push_genre`] keeps it, links resolved, and
/// for `category` and `categorydesc` the name of the .NET list type Prowlarr keeps them in. Title,
/// description, magnet, info hash and the book and music fields keep their text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    Categories,
    Size,
    Count,
    Seeders,
    /// As seeders, but text that is no number reads 0.
    Leechers,
    Date,
    Factor,
    Id {
        imdb: bool,
    },
    Year,
    Genre,
    /// Resolved against the page; `normalized` as a request's address is (`comments` is not:
    /// `comments.php?id=1 x` read `.../comments.php?id=1 x`).
    Link {
        normalized: bool,
    },
}

impl Shown {
    fn of(name: &str) -> Option<Shown> {
        Some(match name {
            "category" | "categorydesc" => Shown::Categories,
            "size" => Shown::Size,
            "grabs" | "files" | "minimumseedtime" => Shown::Count,
            "seeders" => Shown::Seeders,
            "leechers" => Shown::Leechers,
            "date" => Shown::Date,
            "downloadvolumefactor" | "uploadvolumefactor" | "minimumratio" => Shown::Factor,
            "imdbid" => Shown::Id { imdb: true },
            "tmdbid" | "tvdbid" | "rageid" | "tvmazeid" | "traktid" | "doubanid" => Shown::Id { imdb: false },
            "year" => Shown::Year,
            "genre" => Shown::Genre,
            "download" | "details" | "poster" => Shown::Link { normalized: true },
            "comments" => Shown::Link { normalized: false },
            _ => return None,
        })
    }
}

#[cold]
#[inline(never)]
fn field_error(name: &str, message: impl std::fmt::Display) -> String {
    format!("field {name}: {message}")
}

/// What reading a row needs to know of a field beyond its selector.
#[derive(Clone, Copy, Debug)]
struct FieldInfo {
    slot: Option<usize>,
    /// What `.Result.<name>` holds once it is read, when that is not the field's text and a
    /// template of the definition reads it ([`Shown`]).
    shown: Option<Shown>,
    append: bool,
    /// `category` or `categorydesc`: its values also go to that list.
    list: Option<CategoryList>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CategoryList {
    Ids,
    Descs,
}

/// Whether any text of the fields (templates, `case` values, defaults, filter arguments,
/// selectors) reads `.Result.<name>`.
fn reads_result(fields: &[Field], name: &str) -> bool {
    let needle = format!(".Result.{name}");
    let hit = |t: &str| {
        t.match_indices(needle.as_str())
            .any(|(i, _)| !t[i + needle.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_'))
    };
    fields.iter().any(|f| {
        let s = &f.selector;
        s.text.as_ref().is_some_and(|t| hit(t.as_str()))
            || s.default().is_some_and(|t| hit(t.as_str()))
            || s.case().iter().any(|(_, v)| hit(v.as_str()))
            || s.filters.iter().any(|fl| fl.args.iter().any(|a| hit(a)))
            || s.selector.as_deref().is_some_and(hit)
    })
}

/// What a definition needs that the search flow cannot do yet, if anything.
fn find_unsupported(def: &Definition) -> Option<String> {
    if let Some(login) = &def.login {
        match login.method.as_deref() {
            Some("get" | "post" | "form" | "cookie") => {}
            other => return Some(format!("login method `{}`", other.unwrap_or_default())),
        }
        // `login.captcha`: an image the user answers. Every upstream one is an `image` on a
        // `form` login; others are unprobed.
        if let Some(c) = &login.captcha {
            if c.kind != "image" || login.method.as_deref() != Some("form") {
                return Some(format!(
                    "login.captcha of type `{}` on a `{}` login",
                    c.kind,
                    login.method.as_deref().unwrap_or_default()
                ));
            }
            if let Err(e) = crate::css::Selector::new(&c.selector) {
                return Some(format!("login.captcha selector `{}`: {e}", c.selector));
            }
            if login.selectors
                && let Err(e) = crate::css::Selector::new(&c.input)
            {
                return Some(format!("login.captcha input selector `{}`: {e}", c.input));
            }
        }
        // `login.selectors`: on a `form` login the input keys are selectors for the login
        // page, so each must be one dredgr reads; on a `post` login Prowlarr sends the keys as
        // names, as without it. Unprobed on `get` and `cookie` (no upstream definition has it).
        if login.selectors {
            match login.method.as_deref() {
                Some("form") => {
                    if let Some((key, e)) =
                        login.inputs.iter().find_map(|(k, _)| crate::css::Selector::new(k).err().map(|e| (k, e)))
                    {
                        return Some(format!("login input selector `{key}`: {e}"));
                    }
                }
                Some("post") => {}
                _ => return Some("login.selectors on a `get` or `cookie` login".into()),
            }
        }
        // `login.cookies` go with `form` and `post` logins as Prowlarr reads them; only
        // entries with which it could never log in are refused (for every method: unprobed
        // whether a `get` or `cookie` login also fails on them).
        if let Some(why) = crate::login::fixed_cookies_refused(&login.cookies) {
            return Some(why);
        }
    }
    if encoding::lookup(&def.encoding).is_none() {
        return Some(format!("encoding {}", def.encoding));
    }
    if def.search.paths.iter().any(|p| p.query_separator.is_some()) {
        return Some("queryseparator".into());
    }
    let json = def.search.paths.iter().any(|p| p.response == ResponseKind::Json);
    let markup = def.search.paths.iter().any(|p| matches!(p.response, ResponseKind::Html | ResponseKind::Xml));
    if json {
        if let Some(f) =
            def.search.fields.iter().find(|f| f.selector.attribute.is_some() || f.selector.remove().is_some())
        {
            return Some(format!("`attribute` or `remove` on JSON field {}", f.name));
        }
        if let Some(f) = def.search.fields.iter().find(|f| f.selector.text.is_none() && f.selector.selector.is_none()) {
            return Some(format!("JSON field {} without `selector` or `text`", f.name));
        }
        if def.search.rows.after.is_some_and(|n| n > 0) || def.search.rows.date_headers.is_some() {
            return Some("rows.after or rows.dateheaders on a JSON path".into());
        }
    }
    if markup {
        let rows = &def.search.rows;
        if rows.attribute.is_some() || rows.multiple || rows.missing_attribute_equals_no_results {
            return Some(
                "rows.attribute, rows.multiple or missingAttributeEqualsNoResults on an HTML or XML path".into(),
            );
        }
        if rows.count.is_some() {
            return Some("rows.count on an HTML or XML path".into());
        }
        if let Some(f) = def
            .search
            .fields
            .iter()
            .find(|f| !f.selector.case().is_empty() && f.selector.case_css().len() != f.selector.case().len())
        {
            return Some(format!("`case` keys of HTML or XML field {} that are not CSS selectors", f.name));
        }
    }
    None
}

/// An HTTP method.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

/// A request the engine needs sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub method: Method,
    pub url: String,
    /// Headers from the definition, in order, then `Referer` and `Cookie` when the engine sets
    /// them. The transport adds its own (`Host`, `User-Agent`, and `Content-Type` when there is a
    /// body) and never follows redirects: those are the engine's decision.
    pub headers: Vec<(String, String)>,
    /// Form-encoded body of a POST (`None` on a POST: no body and no type, `Content-Length: 0`).
    pub body: Option<String>,
}

/// The answer to a [`Request`], as the site sent it (redirects not followed).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    /// All headers, repeated ones (`Set-Cookie`) included.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    /// The first header of that name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// Why a search failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchError {
    /// The definition needs something the engine cannot do yet. Reported before any request.
    Unsupported(String),
    /// A template could not be rendered (a regex inside it gave up).
    Template(String),
    /// The definition asks for something invalid at run time (a templated
    /// selector that does not compile once rendered).
    Definition(String),
    /// The site answered with a status other than 200.
    Status(u16),
    /// The login failed.
    Login(LoginError),
    /// The site still turned the search away after a login (observed for a redirect:
    /// "We are being redirected to the login page").
    LoggedOut(u16),
    /// The response is not what the definition expects (not JSON, rows missing).
    Response(String),
    /// No row of a page with rows could be read: a field that is not optional found nothing, a
    /// filter failed, or a value could not be read; the first row's reason. Prowlarr fails the
    /// whole search on the first such row (observed 2026-11-11: "Error while parsing field=..."
    /// on a selector that matched nothing); dredgr leaves such a row out and fails only when
    /// none was read ([`Outcome::unread`]; `verify/EXPLAINED.toml` `rows-left-out`).
    Row(String),
    /// A `followredirect` path was redirected too often, or without a `Location`.
    Redirects(String),
    /// A grab through a `download` block whose selectors found no link that gave a file: that
    /// release's failure, not the site's (Prowlarr does not back off for it, `dl-login-away-*`).
    NoLink(String),
    /// The site says its query or request limit is reached (a native tracker's 403 or 429, with
    /// this status): an hour's back-off, whatever `Retry-After` says (observed, PassThePopcorn
    /// `c-403`, `c-429-after`).
    RequestLimit(u16),
    /// A 200 page without rows that says the search failed: one of the definition's
    /// `search.error` checks matched it, or an XML path answered Torznab's `<error>` alone
    /// (`verify/EXPLAINED.toml` `site-says-failed`; Prowlarr reads such a page as no results). The
    /// site's message.
    SiteSays(String),
}

impl fmt::Display for SearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SearchError::Unsupported(what) => write!(f, "not supported yet: {what}"),
            SearchError::Template(m) => write!(f, "template: {m}"),
            SearchError::Definition(m) => write!(f, "definition: {m}"),
            SearchError::Status(s) => write!(f, "site answered HTTP {s}"),
            SearchError::Login(e) => write!(f, "{e}"),
            SearchError::LoggedOut(s) => write!(f, "the site turned the search away after logging in (HTTP {s})"),
            SearchError::Response(m) => write!(f, "response: {m}"),
            SearchError::Row(m) => write!(f, "row: {m}"),
            SearchError::Redirects(m) => write!(f, "redirects: {m}"),
            SearchError::NoLink(m) => write!(f, "{m}"),
            SearchError::RequestLimit(s) => write!(f, "the site's request limit is reached (HTTP {s})"),
            SearchError::SiteSays(m) => write!(f, "the site says: {m}"),
        }
    }
}

impl std::error::Error for SearchError {}

/// What a finished search found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    pub releases: Releases,
    /// What a grab ([`CompiledDefinition::grab`]) got; `None` for a search.
    pub grabbed: Option<Grabbed>,
    /// Rows left out because they could not be read, on pages where other rows could
    /// (`verify/EXPLAINED.toml` `rows-left-out`; Prowlarr fails the whole search on the first). A
    /// page none of whose rows could be read still fails the search ([`SearchError::Row`]): a
    /// definition that no longer fits its site must be seen as failing, not as finding nothing.
    pub unread: Option<Unread>,
}

/// Rows a search left out because they could not be read ([`Outcome::unread`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unread {
    /// How many, over every page of the search.
    pub rows: usize,
    /// Why the first could not be read: `row <n>: <reason>`, as [`SearchError::Row`] says it.
    pub first: String,
}

/// What a grab got from the site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Grabbed {
    /// The file: the site's answer (2xx, not a web page) at the end of any redirects.
    File(Response),
    /// The site redirected the grab to this magnet link.
    Magnet(String),
}

/// The next thing a search needs.
#[derive(Debug)]
pub enum Step {
    Request(Request),
    Done(Result<Outcome, SearchError>),
}

/// The `.Query.*`, `.Keywords` and `.Categories` values of one search, fixed at its start.
#[derive(Debug)]
struct QueryVars<'q> {
    query: &'q Query,
    original_keywords: String,
    keywords: String,
    episode: Option<String>,
    imdb: Option<String>,
    imdb_short: Option<String>,
    tracker_categories: Vec<String>,
    /// `.Query.Categories`: null when the client sent none (observed: Prowlarr's `join` of it
    /// then fails).
    requested_categories: Option<Vec<String>>,
    limit: Option<String>,
    offset: Option<String>,
    /// `.Today.Year`, written out only when a template reads it.
    today_year: i64,
    /// `.DownloadUri`: the link of a grab through a `download` block.
    download_uri: Option<download::DownloadUri>,
}

/// Variables for templates during a search; `result` is the current row's fields so far.
struct Ctx<'a> {
    config: &'a Config,
    vars: &'a QueryVars<'a>,
    result: &'a [(&'a str, Option<String>)],
    /// The local zone, for settings that read as dates ([`crate::json::setting_text`]).
    zone: &'a dyn Zone,
}

impl Context for Ctx<'_> {
    fn var(&self, var: &Var) -> Result<Value<'_>, RenderError> {
        // A field that has not been evaluated yet (a later one, or none of that name) fails the
        // search (observed 2026-11-11: "The given key '.Result._hash' was not present" for a
        // field that reads one written after it), where the render reads it: not in an `if`
        // branch not taken (`dredgrprobefwd`). An optional field that found nothing is present,
        // as null.
        if let Var::Result(name) = var {
            return match self.result.iter().rev().find(|(n, _)| *n == &**name) {
                Some((_, Some(v))) => Ok(Value::Str(Cow::Borrowed(v))),
                Some((_, None)) => Ok(Value::Null),
                None => Err(RenderError(format!("the given key '.Result.{name}' was not present"))),
            };
        }
        // A key the download link's query lacks fails the grab (observed, `dl-beforeget-missing`:
        // "The given key '.DownloadUri.Query.none' was not present in the dictionary."; in an
        // `if` branch not taken it is not read, `dl-beforeget`). Outside a download block's grab
        // it is null.
        if let Var::DownloadUriQuery(key) = var
            && let Some(u) = &self.vars.download_uri
        {
            return u.query(key).map(|v| Value::Str(Cow::Borrowed(v))).ok_or_else(|| {
                RenderError(format!("The given key '.DownloadUri.Query.{key}' was not present in the dictionary."))
            });
        }
        Ok(self.plain(var))
    }
}

impl Ctx<'_> {
    fn plain(&self, var: &Var) -> Value<'_> {
        fn s(v: &Option<String>) -> Value<'_> {
            match v {
                Some(s) => Value::Str(Cow::Borrowed(s.as_str())),
                None => Value::Null,
            }
        }
        let q = &self.vars.query;
        match var {
            Var::Config(name) => match self.config.get(name) {
                Value::Str(v) => match crate::json::setting_text(&v, self.zone) {
                    Some(date) => Value::Str(Cow::Owned(date)),
                    None => Value::Str(v),
                },
                other => other,
            },
            Var::Result(_) => unreachable!("read by `var`"),
            Var::Keywords => Value::Str(Cow::Borrowed(&self.vars.keywords)),
            Var::Categories => Value::List(Cow::Borrowed(&self.vars.tracker_categories)),
            Var::True => Value::Str(Cow::Borrowed("True")),
            Var::False => Value::Null,
            Var::TodayYear => Value::Str(Cow::Owned(self.vars.today_year.to_string())),
            Var::DownloadUri(part) => {
                self.vars.download_uri.as_ref().map_or(Value::Null, |u| Value::Str(Cow::Borrowed(u.part(part))))
            }
            Var::DownloadUriQuery(_) => Value::Null,
            Var::Query(name) => match *name {
                "Type" => Value::Str(Cow::Borrowed(q.kind.query_type())),
                "Q" => s(&q.q),
                "Keywords" => Value::Str(Cow::Borrowed(&self.vars.original_keywords)),
                "Ep" => s(&q.ep),
                "Season" => s(&q.season),
                "Episode" => s(&self.vars.episode),
                "Year" => s(&q.year),
                "Genre" => s(&q.genre),
                "Limit" => s(&self.vars.limit),
                "Offset" => s(&self.vars.offset),
                "Categories" => match &self.vars.requested_categories {
                    Some(list) => Value::List(Cow::Borrowed(list)),
                    None => Value::Null,
                },
                "IMDBID" => s(&self.vars.imdb),
                "IMDBIDShort" => s(&self.vars.imdb_short),
                "TVDBID" => s(&q.tvdbid),
                "TVRageID" => s(&q.rid),
                "TMDBID" => s(&q.tmdbid),
                "TVMazeID" => s(&q.tvmazeid),
                "TraktID" => s(&q.traktid),
                "DoubanID" => s(&q.doubanid),
                "Album" => s(&q.album),
                "Artist" => s(&q.artist),
                "Label" => s(&q.label),
                "Track" => s(&q.track),
                "Author" => s(&q.author),
                "Title" => s(&q.title),
                "Publisher" => s(&q.publisher),
                // Documented as unsupported in Prowlarr: Series, Movie, Extended, APIKey and the
                // Is* family are always null.
                _ => Value::Null,
            },
        }
    }
}

/// Redirects followed for one search request on a `followredirect` path (see
/// [`SearchRun::follow_redirect`]), and for a grab (observed: four, `grab-relogin-json-302`).
const MAX_SEARCH_REDIRECTS: u32 = 4;

/// `scheme://host:port` of an absolute URL, lowercased; the whole string when it has none.
fn authority(url: &str) -> String {
    let end =
        url.find("://").map_or(url.len(), |s| url[s + 3..].find(['/', '?', '#']).map_or(url.len(), |e| s + 3 + e));
    url[..end].to_ascii_lowercase()
}

/// Whether an answer is a web page rather than a file: sent as HTML, or a body whose first
/// non-blank byte is `<` (a torrent file starts with `d`). A login page, a "not found" page and a
/// Cloudflare challenge all are.
fn is_web_page(resp: &Response) -> bool {
    let html = resp.header("content-type").is_some_and(|ct| {
        let ct = ct.trim_start().to_ascii_lowercase();
        ct.starts_with("text/html") || ct.starts_with("application/xhtml")
    });
    let body = resp.body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&resp.body);
    html || body.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'<')
}

enum State {
    /// Not started: the requests are built on the first step.
    Start,
    /// Waiting for the answer to request `index`.
    Waiting(usize),
    /// Ready to send request `index`.
    Next(usize),
    /// Logging in before sending request `index` again: the login's next request is pending.
    LoginSend(usize),
    /// Waiting for the answer to a login request; request `index` is sent again afterwards.
    LoginWaiting(usize),
    /// Following a redirect that answered request `index` (its path has `followredirect`): the
    /// request to the `Location` is pending; its answer is taken as request `index`'s.
    Follow(usize),
    Finished,
}

/// One search in progress. Drive it with [`SearchRun::step`] and [`SearchRun::feed`].
pub struct SearchRun<'a> {
    compiled: &'a CompiledDefinition,
    config: &'a Config,
    session: &'a mut Session,
    login: Option<LoginFlow>,
    login_request: Option<Request>,
    /// A login ran in this search; the site gets one login per search (observed).
    logged_in: bool,
    /// A login was started because the site turned the search away, and its first request has
    /// not been handed out yet ([`SearchRun::login_due`]).
    login_fresh: bool,
    /// Whether the last HTML page failed the login's `test` selector, when the definition has
    /// one and the page was read.
    html_test_failed: Option<bool>,
    /// The last page read had no rows and says why ([`SearchError::SiteSays`]); taken by
    /// [`SearchRun::feed`] once the page does not mean "log in first".
    site_says: Option<String>,
    /// The request to a redirect's `Location` (`followredirect`), and the redirects followed for
    /// the current request so far.
    follow: Option<Request>,
    hops: u32,
    clock: Clock<'a>,
    vars: QueryVars<'a>,
    requests: Vec<Request>,
    state: State,
    outcome: Outcome,
    error: Option<SearchError>,
    /// A [`CompiledDefinition::captcha`] run: the session's cookies, put back when it ends.
    challenge: Option<Vec<(String, String)>>,
    /// A [`CompiledDefinition::grab`] run: the download link.
    grab: Option<String>,
    /// A grab's redirect leads to another host: the session's cookies and the definition's
    /// headers stay with the site, and cookies that host sets are not kept. Cleared when its
    /// answer is read.
    follow_foreign: bool,
    /// The URL a grab's last redirect went to, against which the next `Location` resolves.
    follow_at: String,
    /// A grab through the definition's `download` block.
    dl: Option<Box<download::DownloadRun>>,
}

impl<'a> SearchRun<'a> {
    fn new(
        compiled: &'a CompiledDefinition,
        config: &'a Config,
        session: &'a mut Session,
        query: &'a Query,
        clock: Clock<'a>,
    ) -> SearchRun<'a> {
        let original_keywords = query.keywords();
        let imdb_short = query.imdb_digits().map(str::to_string);
        let local = clock.now.0 + i64::from(clock.zone.offset_at(clock.now.0));
        let (year, _, _) = date::civil_from_days(local.div_euclid(86_400));
        let vars = QueryVars {
            keywords: original_keywords.clone(),
            original_keywords,
            episode: query.episode_string(),
            imdb: imdb_short.as_ref().map(|d| format!("tt{d}")),
            imdb_short,
            tracker_categories: compiled.categories.tracker_categories(&query.categories),
            requested_categories: (!query.categories.is_empty())
                .then(|| query.categories.iter().map(u32::to_string).collect()),
            limit: query.limit.map(|v| v.to_string()),
            offset: query.offset.map(|v| v.to_string()),
            today_year: year,
            download_uri: None,
            query,
        };
        SearchRun {
            compiled,
            config,
            session,
            login: None,
            login_request: None,
            logged_in: false,
            login_fresh: false,
            html_test_failed: None,
            site_says: None,
            follow: None,
            hops: 0,
            clock,
            vars,
            requests: Vec::new(),
            state: State::Start,
            outcome: Outcome::default(),
            error: None,
            challenge: None,
            grab: None,
            follow_foreign: false,
            follow_at: String::new(),
            dl: None,
        }
    }

    /// The next thing this search needs. After a [`Step::Request`], call [`SearchRun::feed`]
    /// with the response before stepping again.
    ///
    /// # Panics
    /// When called while a response is still owed.
    pub fn step(&mut self) -> Step {
        loop {
            match self.state {
                State::Start => {
                    // What most searches skip, out of line: a login whose session is
                    // still empty, a captcha, a grab, a definition dredgr cannot run.
                    if self.compiled.unsupported.is_some()
                        || self.challenge.is_some()
                        || self.grab.is_some()
                        || (self.compiled.definition.login.is_some() && self.session.is_empty())
                    {
                        match self.start_unusual() {
                            ControlFlow::Break(done) => return done,
                            ControlFlow::Continue(true) => continue,
                            ControlFlow::Continue(false) => {}
                        }
                    }
                    if self.answered_without_asking() {
                        return self.finish(Ok(Outcome::default()));
                    }
                    match self.prepare() {
                        Ok(requests) => {
                            self.requests = requests;
                            self.state = State::Next(0);
                        }
                        Err(e) => return self.finish(Err(e)),
                    }
                }
                State::Next(_) if self.dl.as_ref().is_some_and(|d| d.phase == download::Phase::Restart) => {
                    match self.download_restart() {
                        Ok(next) => self.state = next,
                        Err(e) => return self.finish(Err(e)),
                    }
                }
                State::Next(i) if i < self.requests.len() => {
                    self.state = State::Waiting(i);
                    self.hops = 0;
                    let req = self.requests[i].clone();
                    return Step::Request(self.with_cookies(req));
                }
                State::Follow(i) => {
                    self.state = State::Waiting(i);
                    let req = self.follow.take().expect("a pending redirect");
                    return Step::Request(if self.follow_foreign { req } else { self.with_cookies(req) });
                }
                State::LoginSend(i) => {
                    self.login_fresh = false;
                    self.state = State::LoginWaiting(i);
                    return Step::Request(self.login_request.take().expect("a pending login request"));
                }
                State::Next(_) => {
                    // A release is kept once per guid, whether found by more than one path
                    // (observed: the same two rows on three paths give two items) or more than
                    // once on one page (observed 2026-11-14, `cargo xtask corpus`:
                    // freejavtorrent's four rows with one download link gave one item).
                    // **Probe**: several rows with no guid at all (kept here).
                    self.outcome.releases.dedup_by_guid();
                    // Prowlarr's term filter on a definition with `andmatch`, after every page.
                    if self.error.is_none()
                        && self.compiled.term_filtered()
                        && let Some(words) = crate::term::Words::of(self.vars.query)
                    {
                        self.outcome.releases.retain_by_title(|t| words.kept(t));
                    }
                    let result = match self.error.take() {
                        Some(e) => Err(e),
                        None => Ok(std::mem::take(&mut self.outcome)),
                    };
                    return self.finish(result);
                }
                State::Waiting(_) | State::LoginWaiting(_) => {
                    panic!("SearchRun::step called before the response to the last request was fed")
                }
                State::Finished => panic!("SearchRun::step called after the search finished"),
            }
        }
    }

    /// The start's parts a search rarely needs ([`SearchRun::step`]): `Break` ends the run with
    /// that step, `Continue(true)` goes on from the state set here, `Continue(false)` with the
    /// usual start (the search's own requests).
    #[cold]
    #[inline(never)]
    fn start_unusual(&mut self) -> ControlFlow<Step, bool> {
        if let Some(what) = &self.compiled.unsupported {
            return ControlFlow::Break(self.finish(Err(SearchError::Unsupported(what.clone()))));
        }
        if self.challenge.is_some() {
            self.challenge = Some(self.session.cookies().to_vec());
            let ctx = Ctx { config: self.config, vars: &self.vars, result: &[], zone: self.clock.zone };
            let env = LoginEnv {
                def: &self.compiled.definition,
                encoding: self.compiled.encoding,
                config: self.config,
                ctx: &ctx,
                clock: self.clock,
            };
            return match LoginFlow::start_challenge(&env, self.session) {
                Ok((flow, req)) => {
                    self.login = Some(flow);
                    self.login_request = Some(req);
                    self.state = State::LoginSend(0);
                    ControlFlow::Continue(true)
                }
                Err(e) => ControlFlow::Break(self.finish(Err(SearchError::Login(e)))),
            };
        }
        // Observed: the `cookie` method's cookie goes with the very first request
        // (a download block's `before` too: hdsky's shape).
        if self.compiled.definition.login.as_ref().is_some_and(|l| l.method.as_deref() == Some("cookie"))
            && self.session.is_empty()
        {
            let ctx = Ctx { config: self.config, vars: &self.vars, result: &[], zone: self.clock.zone };
            let env = LoginEnv {
                def: &self.compiled.definition,
                encoding: self.compiled.encoding,
                config: self.config,
                ctx: &ctx,
                clock: self.clock,
            };
            if let Err(e) = LoginFlow::start(&env, self.session) {
                return ControlFlow::Break(self.finish(Err(SearchError::Login(e))));
            }
        }
        let Some(link) = &self.grab else { return ControlFlow::Continue(false) };
        let next = if self.compiled.definition.download.is_some() {
            self.download_start()
        } else {
            self.grab_request(link).map(|requests| {
                self.requests = requests;
                State::Next(0)
            })
        };
        match next {
            Ok(next) => {
                self.state = next;
                ControlFlow::Continue(true)
            }
            Err(e) => ControlFlow::Break(self.finish(Err(e))),
        }
    }

    /// A search request with the session's cookies.
    fn with_cookies(&self, mut req: Request) -> Request {
        if let Some(c) = self.session.header() {
            // A `Cookie` header of the definition's own goes after the session's
            // cookies in one header (observed 2026-11-13, `cargo xtask corpus`,
            // hdgalaktik: `<session>; torrentviewblock=1`).
            match req.headers.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case("cookie")) {
                Some((_, v)) => *v = format!("{c}; {v}"),
                None => req.headers.push(("Cookie".into(), c)),
            }
        }
        req
    }

    fn finish(&mut self, result: Result<Outcome, SearchError>) -> Step {
        if let Some(cookies) = self.challenge.take() {
            self.session.set_cookies(cookies);
        }
        self.state = State::Finished;
        Step::Done(result)
    }

    /// Whether the next [`Step`] is the first request of a login, started because the site
    /// turned the search away (a status, a page meaning "log in first"). A caller running several
    /// searches of one indexer at once can let one of them log in and hand the others the session
    /// it got ([`SearchRun::adopt_session`]) instead of logging in once per search.
    pub fn login_due(&self) -> bool {
        self.login_fresh && matches!(self.state, State::LoginSend(_))
    }

    /// Whether a login is under way: its next request is due or its answer is awaited.
    pub fn logging_in(&self) -> bool {
        matches!(self.state, State::LoginSend(_) | State::LoginWaiting(_))
    }

    /// Instead of the login that is due ([`SearchRun::login_due`]), take `session`, which
    /// another search of the same indexer has just logged in with, and send the turned-away
    /// request again with it. Counts as this search's login: if the site turns the request away
    /// once more, the search fails as after a login of its own.
    ///
    /// # Panics
    /// When no login is due.
    pub fn adopt_session(&mut self, session: Session) {
        let State::LoginSend(i) = self.state else { panic!("SearchRun::adopt_session without a login due") };
        assert!(self.login_fresh, "SearchRun::adopt_session after the login started");
        *self.session = session;
        self.login = None;
        self.login_request = None;
        self.login_fresh = false;
        self.state = State::Next(i);
    }

    /// The session as it stands (a login during the search changes it).
    pub fn session(&self) -> &Session {
        self.session
    }

    /// Whether the search has failed (it then ends with the next [`Step`]).
    pub fn failed(&self) -> bool {
        self.error.is_some()
    }

    /// Hand over the response to the request from the last [`Step::Request`].
    ///
    /// # Panics
    /// When no request is waiting for an answer.
    pub fn feed(&mut self, response: Response) {
        // **Probe**: cookies set by search answers are kept, as a browser would. Not those of a
        // download block's answers, public or login site (observed, `dl-sel-first`, `dl-login`:
        // the cookies `before` and the page set went with no later request, nor with the next
        // search); those of a login the grab runs are.
        let keep = self.dl.is_none() || matches!(self.state, State::LoginWaiting(_));
        let sent_with_session = !self.session.is_empty();
        if !std::mem::take(&mut self.follow_foreign) && keep {
            self.session.absorb(&response.headers);
        }
        let result = match self.state {
            State::Waiting(i) if self.dl.is_some() => self.download_answer(i, response),
            State::Waiting(i) if self.grab.is_some() => self.grab_answer(i, response),
            State::Waiting(i) if self.follows(i, &response) => self.follow_redirect(i, &response),
            State::Waiting(i) => {
                if self.turned_away(i, &response, sent_with_session) {
                    if self.logged_in {
                        Err(SearchError::LoggedOut(response.status))
                    } else {
                        self.logged_in = true;
                        self.start_login(i)
                    }
                } else {
                    self.html_test_failed = None;
                    self.site_says = None;
                    let before = self.outcome.releases.len();
                    let unread_before = self.outcome.unread.clone();
                    match self.parse(&response) {
                        // The page's own rows are dropped: the page is asked again after the
                        // login (observed 2026-11-14, `html-session-rows-nologout`: two rows,
                        // asked twice, two items).
                        Ok(()) if self.page_means_login(i, &response) => {
                            self.outcome.releases.truncate(before);
                            self.outcome.unread = unread_before;
                            self.logged_in = true;
                            self.start_login(i)
                        }
                        Ok(()) if self.site_says.is_some() => {
                            Err(SearchError::SiteSays(self.site_says.take().unwrap_or_default()))
                        }
                        // A page that adds no releases ends the search: the paths after it are
                        // not asked (observed 2026-11-13, `cargo xtask compare`, `dredgrprobepaths`:
                        // rows, none, rows asks two paths; none, rows, rows one). **Probe**:
                        // whether rows dropped by category or row filters count.
                        Ok(()) => Ok(if self.outcome.releases.len() == before {
                            State::Next(self.requests.len())
                        } else {
                            State::Next(i + 1)
                        }),
                        Err(e) => Err(e),
                    }
                }
            }
            State::LoginWaiting(i) => self.continue_login(i, &response),
            _ => panic!("SearchRun::feed called without a request waiting"),
        };
        match result {
            Ok(next) => self.state = next,
            Err(e) => {
                // **Probe**: whether Prowlarr keeps the results of other paths when one fails.
                // Assumed not: the search fails, and later paths are not requested.
                self.error = Some(e);
                self.state = State::Next(self.requests.len());
            }
        }
    }

    /// The grab's request: the link with the definition's search headers (observed: Prowlarr
    /// sends them with a grab, `grab-relogin-json-302`), no `Referer`.
    fn grab_request(&self, link: &str) -> Result<Vec<Request>, SearchError> {
        let headers = self.search_headers()?;
        Ok(vec![Request { method: Method::Get, url: link.to_string(), headers, body: None }])
    }

    /// A grab's answer to request `i` (the link, or a redirect it led to). Prowlarr follows
    /// redirects on a grab (observed: `grab-redirect`, a 302 to the file; `grab-relogin-json-302`,
    /// a 302 loop asked five times) and never logs in on one: a grab after the site ended the
    /// session fails with "Download failed" and the indexer goes into back-off (observed:
    /// `grab-relogin-*`, `grab-login-refused`). dredgr logs in once and asks again, as a search
    /// does: the user gets the file the site would give.
    #[cold]
    #[inline(never)]
    fn grab_answer(&mut self, i: usize, resp: Response) -> Result<State, SearchError> {
        if let Some(next) = self.grab_redirect(i, &resp) {
            return next;
        }
        let page = is_web_page(&resp);
        if (200..300).contains(&resp.status) && !page && !resp.body.is_empty() {
            self.outcome.grabbed = Some(Grabbed::File(resp));
            return Ok(State::Next(self.requests.len()));
        }
        let turned_away = matches!(resp.status, 300..=399 | 401 | 403)
            || ((200..300).contains(&resp.status)
                && !(page && self.hops == 0 && self.page_passes_login_test(&resp)?));
        if turned_away && self.compiled.definition.login.is_some() {
            if self.logged_in {
                return Err(SearchError::LoggedOut(resp.status));
            }
            self.logged_in = true;
            return self.start_login(i);
        }
        Err(match resp.status {
            200..=299 if page => {
                SearchError::Response(format!("a web page where the file belongs (HTTP {})", resp.status))
            }
            200..=299 => SearchError::Response(format!("an empty answer (HTTP {})", resp.status)),
            300..=399 => SearchError::Redirects(format!("HTTP {} after {} redirects", resp.status, self.hops)),
            s => SearchError::Status(s),
        })
    }

    /// A grab's redirect: to a magnet link, the grab's answer; else followed while hops are
    /// left (`None` when it is not one to follow).
    fn grab_redirect(&mut self, i: usize, resp: &Response) -> Option<Result<State, SearchError>> {
        if !(300..400).contains(&resp.status) {
            return None;
        }
        let location = resp.header("location").map(str::trim)?;
        if location.len() > 7 && location[..7].eq_ignore_ascii_case("magnet:") {
            self.outcome.grabbed = Some(Grabbed::Magnet(location.to_string()));
            return Some(Ok(State::Next(self.requests.len())));
        }
        if self.hops >= MAX_SEARCH_REDIRECTS {
            return None;
        }
        self.hops += 1;
        let from = if self.hops > 1 { &self.follow_at } else { &self.requests[i].url };
        let url = uri_normalize(&release::resolve_url(from, location));
        self.follow_foreign = authority(&url) != authority(&self.requests[i].url);
        let headers = if self.follow_foreign { Vec::new() } else { self.requests[i].headers.clone() };
        self.follow_at.clone_from(&url);
        self.follow = Some(Request { method: Method::Get, url, headers, body: None });
        Some(Ok(State::Follow(i)))
    }

    /// Whether a web page shows a session: the login's `test` selector finds something on it
    /// (a site's "torrent not found" page with its logout link is no reason to log in). False
    /// without a test selector. The page is read in the definition's encoding.
    fn page_passes_login_test(&self, resp: &Response) -> Result<bool, SearchError> {
        let Some(test) =
            self.compiled.definition.login.as_ref().and_then(|l| l.test.as_ref()).and_then(|t| t.selector.as_ref())
        else {
            return Ok(false);
        };
        let test = self.css_selector(test, &[])?;
        let text = self.compiled.encoding.page(&resp.body, resp.header("content-type"));
        Ok(test.select_first(&Document::parse(&text), DOCUMENT).is_some())
    }

    /// Whether the answer to search request `i` is a redirect to follow: its path has
    /// `followredirect` (observed 2026-11-14, `cargo xtask corpus`, selezen: the search's 302 to
    /// `/login` was followed before any login was tried).
    fn follows(&self, i: usize, resp: &Response) -> bool {
        (300..400).contains(&resp.status) && self.selected_paths().get(i).is_some_and(|p| p.follow_redirect)
    }

    /// Ask for the redirect's `Location`, with the request's own headers. More than
    /// [`MAX_SEARCH_REDIRECTS`] redirects fail the search, without a login (observed 2026-11-14,
    /// `cargo xtask corpus`, selezen: `/login` redirecting to itself was asked four times, then
    /// the search failed). **Probe**: the method after a 307 or 308 answering a POST; a redirect
    /// without `Location`.
    fn follow_redirect(&mut self, i: usize, resp: &Response) -> Result<State, SearchError> {
        self.hops += 1;
        if self.hops > MAX_SEARCH_REDIRECTS {
            return Err(SearchError::Redirects(format!("more than {MAX_SEARCH_REDIRECTS} redirects")));
        }
        let Some(location) = resp.header("location") else {
            return Err(SearchError::Redirects(format!("HTTP {} without Location", resp.status)));
        };
        let base = self.requests[i].url.clone();
        let url = uri_normalize(&release::resolve_url(&base, location));
        let headers = self.requests[i].headers.clone();
        self.follow = Some(Request { method: Method::Get, url, headers, body: None });
        Ok(State::Follow(i))
    }

    /// Whether the site turned search request `i` away so that a login is due (observed with
    /// JSON and HTML paths): any status outside 2xx (3xx, 401, 403, 404, 429, and 5xx once the
    /// transport has given up), or an HTML page where JSON was expected. Only for definitions with
    /// a login. An HTML page without rows is checked after reading it
    /// ([`SearchRun::page_means_login`]). On XML paths only the status counts (observed
    /// 2026-11-15, `cargo xtask login`, `xml-relogin-*`: 302 and 401 log in; a 200 login
    /// page as `text/html` or as RSS, plain text, well-formed HTML or a Torznab `<error>` do not).
    ///
    /// A 429 to a request sent with a session is the site's rate limit, not a lost session
    /// (`verify/EXPLAINED.toml` `no-login-on-429`): Prowlarr logs in and asks again,
    /// sending a site that asked for fewer requests three or four more; dredgr fails the search
    /// with the 429 and its `Retry-After`, and the indexer backs off. A session the site did end
    /// meanwhile shows itself on the first search after the back-off (a redirect, 401, 403) and
    /// is renewed then. Without a session (none yet, or a `get` login that keeps no cookies) the
    /// search cannot succeed without one, so a 429 still logs in, as in Prowlarr.
    fn turned_away(&self, i: usize, resp: &Response, sent_with_session: bool) -> bool {
        if self.compiled.definition.login.is_none() || (resp.status == 429 && sent_with_session) {
            return false;
        }
        if !(200..300).contains(&resp.status) {
            return true;
        }
        let json_path = self.selected_paths().get(i).is_some_and(|p| p.response == ResponseKind::Json);
        json_path
            && resp
                .header("content-type")
                .is_some_and(|ct| ct.trim_start().to_ascii_lowercase().starts_with("text/html"))
    }

    /// Whether an HTML page that was read without trouble still means "log in first": for a
    /// login with a `test` block, a 200 `text/html` page on which the test's selector finds
    /// nothing makes Prowlarr log in and ask again, once per search, whether the page has rows
    /// or not (observed 2026-11-14, `cargo xtask login`: `html-session-rows-nologout`, two rows
    /// and no logout link, logged in again; `html-session-norows-logout`, no rows and the logout
    /// link, did not; the corpus's pages with rows and without the link were asked twice).
    /// Logins without a `test` never do (comicat, miobt, immortuos and zappateers, `cargo xtask
    /// corpus`). The same page sent as `application/json` does not (2026-11-11, `html-relogin-*`).
    /// With `preprocessingfilters` the test is checked on the page as it came; an HTML
    /// page is never answered by `noResultsMessage`. **Probe**: a page without a content
    /// type; whether the test is checked on a page whose rows fail to read.
    fn page_means_login(&self, i: usize, resp: &Response) -> bool {
        !self.logged_in
            && self.html_test_failed == Some(true)
            && self.selected_paths().get(i).is_some_and(|p| p.response == ResponseKind::Html)
            && resp
                .header("content-type")
                .is_some_and(|ct| ct.trim_start().to_ascii_lowercase().starts_with("text/html"))
    }

    fn selected_paths(&self) -> Vec<&'a definition::SearchPath> {
        let compiled: &'a CompiledDefinition = self.compiled;
        compiled.definition.search.paths.iter().filter(|p| self.path_selected(&p.categories)).collect()
    }

    fn start_login(&mut self, i: usize) -> Result<State, SearchError> {
        let ctx = Ctx { config: self.config, vars: &self.vars, result: &[], zone: self.clock.zone };
        let env = LoginEnv {
            def: &self.compiled.definition,
            encoding: self.compiled.encoding,
            config: self.config,
            ctx: &ctx,
            clock: self.clock,
        };
        match LoginFlow::start(&env, self.session).map_err(SearchError::Login)? {
            None => Ok(State::Next(i)),
            Some((flow, req)) => {
                self.login = Some(flow);
                self.login_request = Some(req);
                self.login_fresh = true;
                Ok(State::LoginSend(i))
            }
        }
    }

    fn continue_login(&mut self, i: usize, resp: &Response) -> Result<State, SearchError> {
        let ctx = Ctx { config: self.config, vars: &self.vars, result: &[], zone: self.clock.zone };
        let env = LoginEnv {
            def: &self.compiled.definition,
            encoding: self.compiled.encoding,
            config: self.config,
            ctx: &ctx,
            clock: self.clock,
        };
        let flow = self.login.as_mut().expect("a login in progress");
        match flow.feed(&env, self.session, resp).map_err(SearchError::Login)? {
            Some(req) => {
                self.login_request = Some(req);
                Ok(State::LoginSend(i))
            }
            None => {
                self.login = None;
                Ok(State::Next(i))
            }
        }
    }

    fn ctx<'c>(&'c self, result: &'c [(&'c str, Option<String>)]) -> Ctx<'c> {
        Ctx { config: self.config, vars: &self.vars, result, zone: self.clock.zone }
    }

    fn render(&self, t: &Tpl, result: &[(&str, Option<String>)]) -> Result<String, SearchError> {
        t.render(&self.ctx(result)).map_err(|e| SearchError::Template(e.0))
    }

    /// Render into a buffer, appending.
    fn render_into(&self, t: &Tpl, result: &[(&str, Option<String>)], out: &mut String) -> Result<(), SearchError> {
        t.render_into(&self.ctx(result), out).map_err(|e| SearchError::Template(e.0))
    }

    /// Apply `keywordsfilters`, then build one request per selected path.
    fn prepare(&mut self) -> Result<Vec<Request>, SearchError> {
        let search = &self.compiled.definition.search;
        if !search.keywords_filters.is_empty() {
            let mut kw = self.vars.original_keywords.clone();
            for f in &search.keywords_filters {
                let compiled = f
                    .compiled
                    .as_ref()
                    .ok_or_else(|| SearchError::Definition(format!("filter {} did not compile", f.name)))?;
                let env = Env { ctx: &self.ctx(&[]), clock: self.clock, encoding: self.compiled.encoding };
                kw = compiled.apply(kw, &env).map_err(|e| SearchError::Template(e.to_string()))?;
            }
            self.vars.keywords = kw;
        }
        let mut out = Vec::new();
        for path in &search.paths {
            if !self.path_selected(&path.categories) {
                continue;
            }
            // A path with a category list sees only the search's tracker categories that the list
            // selects in `.Categories` (observed 2026-11-13, `cargo xtask corpus`, daxiangjiao:
            // a default category on no path's list is left out, and those of another path too).
            // **Probe**: a negated list (no definition has one; left with every category).
            if path.categories.is_empty() || path.categories[0] == "!" {
                out.push(self.request_for(path)?);
                continue;
            }
            let all = self.vars.tracker_categories.clone();
            let own: Vec<String> = all.iter().filter(|c| path.categories.contains(c)).cloned().collect();
            self.vars.tracker_categories = own;
            let request = self.request_for(path);
            self.vars.tracker_categories = all;
            out.push(request?);
        }
        Ok(out)
    }

    /// Whether a path's category list selects it for this search. **Probe**: with no tracker
    /// categories in the search, every path is used (assumed).
    fn path_selected(&self, list: &[String]) -> bool {
        if list.is_empty() || self.vars.tracker_categories.is_empty() {
            return true;
        }
        self.path_selected_by(list, &self.vars.tracker_categories)
    }

    /// Whether a non-empty category list selects any of `cats`.
    fn path_selected_by(&self, list: &[String], cats: &[String]) -> bool {
        let (negate, ids) = match list.split_first() {
            Some((first, rest)) if first == "!" => (true, rest),
            _ => (false, list),
        };
        if negate { cats.iter().any(|c| !ids.contains(c)) } else { cats.iter().any(|c| ids.contains(c)) }
    }

    fn request_for(&self, path: &definition::SearchPath) -> Result<Request, SearchError> {
        let search = &self.compiled.definition.search;
        // Inputs: the search's, unless the path opts out, then the path's; a path input
        // replaces a search input of the same name in its place. **Probe**: that replacement.
        let mut inputs: Vec<(&str, &Tpl)> = Vec::new();
        if path.inherit_inputs {
            inputs.extend(search.inputs.iter().map(|(k, v)| (k.as_str(), v)));
        }
        for (k, v) in &path.inputs {
            match inputs.iter_mut().find(|(name, _)| name == k) {
                Some(slot) => slot.1 = v,
                None => inputs.push((k.as_str(), v)),
            }
        }
        // The query string as Prowlarr builds it (observed 2026-11-11, `verify/golden/`, and
        // 2026-11-13, `cargo xtask corpus`: hebits, fappaizuri2fa, animebybelka): the inputs in
        // the order written, joined by `&`, each as `name=value` with the value form-encoded and
        // the name as written. `$raw` is split at `&` into such pieces, with the empty ones left
        // out (`&c5=1&&c8=1&` gives `c5=1&c8=1`); what its actions print is form-encoded first,
        // as in paths, so a `&` they print does not split it, and then each piece's value is
        // form-encoded once more (observed 2026-12-04, `cargo xtask compare`,
        // `dredgrprobepathenc`, and the corpus, puntotorrent's `category=37;45;` sent as
        // `category=37%3B45%3B`): a piece is split at its first `=`, one without `=` gets an
        // empty value (`bare;x` gives `bare;x=`), one with an empty name is left out (`=e`).
        // **Probe**: actions in `$raw` of a definition not in UTF-8. Inputs whose value renders empty
        // or only whitespace are left out unless `allowEmptyInputs` (observed 2026-11-14, `cargo
        // xtask corpus`, backups: its `keywordsfilters` made `x` into ` ` and `keywords` was not
        // sent, while ` Show S01E02` went out with its leading space). **Probe**: whitespace with
        // `allowEmptyInputs`.
        let mut query = String::new();
        let mut rendered = String::new();
        for (name, value) in inputs {
            rendered.clear();
            if name == "$raw" {
                value
                    .render_printing(&self.ctx(&[]), &mut rendered, filter::push_url_encoded)
                    .map_err(|e| SearchError::Template(e.0))?;
                for piece in rendered.split('&') {
                    let (piece_name, piece_value) = piece.split_once('=').unwrap_or((piece, ""));
                    if piece_name.is_empty() {
                        continue;
                    }
                    if !query.is_empty() {
                        query.push('&');
                    }
                    query.push_str(piece_name);
                    query.push('=');
                    self.compiled.encoding.push_url_encoded(piece_value, &mut query);
                }
                continue;
            }
            self.render_into(value, &[], &mut rendered)?;
            if rendered.trim().is_empty() && !search.allow_empty_inputs {
                continue;
            }
            if !query.is_empty() {
                query.push('&');
            }
            query.push_str(name);
            query.push('=');
            // In the definition's encoding; names and `$raw` as written, paths in UTF-8.
            self.compiled.encoding.push_url_encoded(&rendered, &mut query);
        }

        // Not a template, and anything but `post` is GET (observed: a templated method that
        // renders `post` is sent as GET). **Probe**: `POST` in capitals (no definition writes it).
        let method = match path.method.as_deref() {
            Some(m) if m.trim().eq_ignore_ascii_case("post") => Method::Post,
            _ => Method::Get,
        };
        // What the path's actions print is form-encoded (`filter::push_url_encoded`, as input
        // values are), then every `+` in the path, the path's own text included, is sent as
        // `%20` (observed 2026-11-13, `cargo xtask compare`, `dredgrprobepathenc`, and the corpus:
        // `.Keywords`, `.Query.Keywords`, a setting and `re_replace` output alike; `,&'+$;:@=[]/?#%`
        // escaped, `~!*()` kept). **Probe**: `join` and login and download paths.
        let mut rendered_path = String::new();
        path.path
            .render_printing(&self.ctx(&[]), &mut rendered_path, filter::push_url_encoded)
            .map_err(|e| SearchError::Template(e.0))?;
        if rendered_path.contains('+') {
            rendered_path = rendered_path.replace('+', "%20");
        }
        let mut url = release::resolve_url(&self.config.sitelink, &rendered_path);
        let mut body = None;
        match method {
            // After a `?` also when the path has a query of its own, as login `get` inputs are
            // (observed 2026-12-04, `cargo xtask compare`, `dredgrprobepathenc`:
            // `...json?x=&y=a?r0=x+y&rk=`).
            Method::Get if !query.is_empty() => {
                url.push('?');
                url.push_str(&query);
            }
            Method::Get => {}
            Method::Post => body = Some(query),
        }
        uri_normalize_tail(&mut url, 0);
        let headers = self.search_headers()?;
        Ok(Request { method, url, headers, body })
    }

    /// The definition's `search.headers`, rendered.
    fn search_headers(&self) -> Result<Vec<(String, String)>, SearchError> {
        let mut headers = Vec::new();
        for (name, values) in &self.compiled.definition.search.headers {
            for v in values {
                let mut value = self.render(v, &[])?;
                if name.eq_ignore_ascii_case("accept") {
                    value = accept_as_sent(&value);
                }
                headers.push((name.clone(), value));
            }
        }
        Ok(headers)
    }

    /// Read one response into releases.
    fn parse(&mut self, response: &Response) -> Result<(), SearchError> {
        // Observed: 201 fails the search ("Unexpected response status Created").
        if response.status != 200 {
            return Err(SearchError::Status(response.status));
        }
        let encoding = self.compiled.encoding;
        let mut body = response.body.as_slice();
        // A UTF-8 byte order mark is dropped before any parser (a page in a legacy encoding:
        // `Encoding::page`). Prowlarr fails an XML page that starts with one (`dredgrprobexml`,
        // mode `bom`); dredgr reads it (`verify/EXPLAINED.toml`).
        if encoding.is_utf8()
            && let Some(rest) = body.strip_prefix(b"\xEF\xBB\xBF")
        {
            body = rest;
        }
        let path_index = match self.state {
            State::Waiting(i) => i,
            _ => unreachable!(),
        };
        let selected = self.selected_paths();
        let path = selected[path_index];
        // **Probe**: bytes that are not UTF-8. A JSON answer fails; an HTML page is read with
        // replacement characters, as .NET's UTF-8 decoder does by default.
        // A page in a legacy encoding is decoded by the definition's encoding, whatever its
        // `Content-Type` charset, `<meta>` or byte order mark says (observed), unless it
        // says UTF-8 and is (`Encoding::page`).
        let text: Cow<'_, str> = match path.response {
            _ if !encoding.is_utf8() => encoding.page(body, response.header("content-type")),
            ResponseKind::Json => {
                Cow::Borrowed(std::str::from_utf8(body).map_err(|e| SearchError::Response(format!("not UTF-8: {e}")))?)
            }
            _ => match std::str::from_utf8(body) {
                Ok(t) => Cow::Borrowed(t),
                Err(_) => String::from_utf8_lossy(body),
            },
        };
        // `noResultsMessage` counts on JSON paths only: an HTML or XML page with rows and the
        // message is read as any other (observed 2026-11-15, `cargo xtask compare`,
        // `dredgrprobenrhtml`, `dredgrprobenrxml`, and on an HTML page before and after
        // `preprocessingfilters`, `dredgrprobepretpl`). No upstream definition has one there.
        if path.response == ResponseKind::Json
            && let Some(message) = path.no_results_message.as_deref()
            && ((message.is_empty() && text.trim().is_empty()) || (!message.is_empty() && text.contains(message)))
        {
            return Ok(());
        }
        let page_url = self.requests[path_index].url.clone();
        let filtered = self.preprocess(path.response, &text)?;
        let page = filtered.as_deref().unwrap_or(&text);
        match path.response {
            ResponseKind::Json => self.parse_json(page, &release::UrlBase::new(&page_url)),
            ResponseKind::Html => {
                self.parse_html(page, filtered.is_some().then_some(&*text), &release::UrlBase::new(&page_url))
            }
            ResponseKind::Xml => self.parse_xml(page, &release::UrlBase::new(&page_url)),
        }
    }

    /// The page through `search.preprocessingfilters`, when the definition has them, before it is
    /// read; `None` when it is read as it came. Observed 2026-11-15 (`cargo xtask compare`,
    /// `dredgrprobepre*`): they run on the decoded text of HTML and XML pages, not on JSON
    /// answers; templates in their arguments see the search's variables (`.Keywords` after the
    /// `keywordsfilters`, `.Config`); a `regexp` that finds nothing leaves an empty page, which
    /// has no rows. A filter that fails (a pattern that gives up on backtracking) fails the
    /// search (assumed, as a keywords filter does).
    fn preprocess(&self, kind: ResponseKind, text: &str) -> Result<Option<String>, SearchError> {
        let filters = &self.compiled.definition.search.preprocessing_filters;
        if filters.is_empty() || kind == ResponseKind::Json {
            return Ok(None);
        }
        let env = Env { ctx: &self.ctx(&[]), clock: self.clock, encoding: self.compiled.encoding };
        let mut page = text.to_string();
        for f in filters {
            let compiled = f
                .compiled
                .as_ref()
                .ok_or_else(|| SearchError::Definition(format!("filter {} did not compile", f.name)))?;
            page =
                compiled.apply(page, &env).map_err(|e| SearchError::Response(format!("preprocessingfilters: {e}")))?;
        }
        Ok(Some(page))
    }

    fn parse_json(&mut self, text: &str, page_url: &release::UrlBase<'_>) -> Result<(), SearchError> {
        let def = &self.compiled.definition;
        // **Probe**: a body that is not JSON fails the search (such a body is proof of a failure).
        let doc = json::parse(text, &self.clock).map_err(|e| SearchError::Response(format!("not JSON: {e}")))?;
        let root = Scope { node: doc.root(), parent: None };
        let rows_def = &def.search.rows;
        if let Some(count) = &rows_def.count
            && let Some(sel) = &count.selector
        {
            let sel = self.json_selector(sel, &[])?;
            // **Probe**: a count that is missing or not a number is ignored (assumed).
            if sel.select(root).is_some_and(|n| n.text().trim() == "0") {
                return Ok(());
            }
        }
        let rows_sel = rows_def
            .selector
            .as_ref()
            .ok_or_else(|| SearchError::Definition("search.rows.selector is missing".into()))?;
        let rows_sel = self.json_selector(rows_sel, &[])?;
        // The reference: a rows selector that finds nothing is an error in Prowlarr, unless a count
        // of 0 or a `noResultsMessage` said "no results" first. An empty array is no results.
        let Some(outer_rows) = rows_sel.find_rows(root) else {
            return Err(SearchError::Response(format!(
                "rows selector `{}` found nothing",
                rows_def.selector.as_deref().unwrap_or("")
            )));
        };
        let attribute = match &rows_def.attribute {
            Some(a) => Some(self.json_selector(a, &[])?),
            None => None,
        };
        let mut rows: Vec<Scope<'_>> = Vec::new();
        for outer in outer_rows {
            let Some(attr) = &attribute else {
                rows.push(Scope { node: outer, parent: None });
                continue;
            };
            match attr.select(Scope { node: outer, parent: None }) {
                None => {
                    // **Probe**: per row (assumed) or for the whole response.
                    if rows_def.missing_attribute_equals_no_results {
                        continue;
                    }
                    return Err(SearchError::Response(format!(
                        "row has no `{}`",
                        rows_def.attribute.as_deref().unwrap_or("")
                    )));
                }
                Some(node) => match node.items() {
                    Some(items) if rows_def.multiple => {
                        rows.extend(items.map(|node| Scope { node, parent: Some(outer) }))
                    }
                    _ => rows.push(Scope { node, parent: Some(outer) }),
                },
            }
        }
        let mut scratch = RowScratch::new(self.compiled, false);
        let mut out = std::mem::take(&mut self.outcome.releases);
        out.reserve(rows.len(), TEXT_PER_RELEASE);
        let mut page = PageRows::default();
        for (i, row) in rows.into_iter().enumerate() {
            let mark = out.mark();
            let read = self.row(&mut out, &mut scratch, &mut RowSrc::Json(row), None, page_url);
            page.count(i, read, &mut out, mark);
        }
        self.outcome.releases = out;
        page.end(&mut self.outcome)
    }

    /// An HTML page: rows (merged by `after`), each with the date of its date header when the
    /// definition has `dateheaders`, then fields.
    ///
    /// `search.error` checks: Prowlarr 2.7.0 applies none to a 200 page (observed 2026-11-11 and
    /// with `dredgrprobexml`): with rows it answers the rows, without it answers "no results" and
    /// logs nothing, so the apps never back off from a site that says it failed. dredgr fails a
    /// page without rows whose check matches ([`SearchRun::read_rows`]).
    /// **Probe**: whether the checks pick the message of a failed (non-200) answer.
    ///
    /// `raw`: the page as it came, when `preprocessingfilters` made `text` of it.
    fn parse_html(
        &mut self,
        text: &str,
        raw: Option<&str>,
        page_url: &release::UrlBase<'_>,
    ) -> Result<(), SearchError> {
        let doc = Document::parse(text);
        // The login's test, on the page as it came (`after` and `remove` change it), before the
        // `preprocessingfilters` too (observed 2026-11-15, `cargo xtask login`:
        // `pre-cookie-test`, whose test finds the `<script>` the filters cut away, asked once per
        // search; `pre-cookie-nouser`, whose page fails the test but makes rows, twice).
        if let Some(test) =
            self.compiled.definition.login.as_ref().and_then(|l| l.test.as_ref()).and_then(|t| t.selector.as_ref())
        {
            let test = self.css_selector(test, &[])?;
            self.html_test_failed = match raw {
                Some(_) if self.logged_in => None,
                Some(raw) => Some(test.select_first(&Document::parse(raw), DOCUMENT).is_none()),
                None => Some(test.select_first(&doc, DOCUMENT).is_none()),
            };
        }
        self.read_rows(doc, page_url)
    }

    /// An XML page: read into the same document as an HTML page, then rows and fields as there.
    fn parse_xml(&mut self, text: &str, page_url: &release::UrlBase<'_>) -> Result<(), SearchError> {
        let doc = Document::parse_xml(text).map_err(|e| SearchError::Response(format!("not XML: {e}")))?;
        self.read_rows(doc, page_url)
    }

    /// The rows of an HTML or XML document and their fields.
    fn read_rows(&mut self, mut doc: Document, page_url: &release::UrlBase<'_>) -> Result<(), SearchError> {
        let def = &self.compiled.definition;
        let rows_def = &def.search.rows;
        let rows_sel = rows_def
            .selector
            .as_ref()
            .ok_or_else(|| SearchError::Definition("search.rows.selector is missing".into()))?;
        // **Probe**: a rows selector that finds nothing on an HTML page is no results (observed
        // for a garbage page in the baseline: zero results, no failure).
        let mut rows = self.css_selector(rows_sel, &[])?.select_all(&doc, DOCUMENT);
        if rows.is_empty() {
            self.site_says = self.page_says_failed(&doc)?;
            return Ok(());
        }
        let mut incomplete_group = None;
        if let Some(after) = rows_def.after.filter(|&n| n > 0) {
            incomplete_group = merge_rows(&mut doc, &mut rows, after as usize);
        }
        let mut out = std::mem::take(&mut self.outcome.releases);
        out.reserve(rows.len(), TEXT_PER_RELEASE);
        // Each row's date header, found before any field can change the page.
        let headers: Vec<Option<NodeId>> = match &rows_def.date_headers {
            Some(dh) => match &dh.selector {
                Some(sel) => header_elements(&doc, &rows, &*self.css_selector(sel, &[])?),
                None => vec![None; rows.len()],
            },
            None => Vec::new(),
        };
        let mut scratch = RowScratch::new(self.compiled, true);
        let mut page = PageRows::default();
        for (i, row) in rows.into_iter().enumerate() {
            let mark = out.mark();
            let header = match (&rows_def.date_headers, headers.get(i)) {
                // Observed: a row with no date header before it is left out of the answer.
                (Some(_), Some(None)) => continue,
                (Some(dh), Some(Some(h))) => match self.date_header(&doc, *h, dh) {
                    Ok(d) => Some(d),
                    Err(why) => {
                        page.count(i, Err(why), &mut out, mark);
                        continue;
                    }
                },
                _ => None,
            };
            let read = self.row(&mut out, &mut scratch, &mut RowSrc::Html { doc: &mut doc, row }, header, page_url);
            page.count(i, read, &mut out, mark);
        }
        if let Some((i, why)) = incomplete_group {
            let mark = out.mark();
            page.count(i, Err(why), &mut out, mark);
        }
        self.outcome.releases = out;
        page.end(&mut self.outcome)
    }

    /// Why a page without rows says the search failed, if it does: the message of
    /// the first `search.error` check that matches it, as for a login page (its `text`, the text
    /// its selector finds, or the matched element's text); on an XML path also a document that
    /// is Torznab's `<error code=".." description=".."/>` alone, which the 27 upstream XML
    /// definitions (Torznab APIs) answer for a wrong key or a reached limit.
    ///
    /// Only pages without rows: Prowlarr answers the rows of a page whose check matches, and a
    /// check such as `:root:contains("Internal Server Error")` would also match a release of that
    /// name, so a check never takes away releases a page has. A page that means "log in first"
    /// is logged in for before its check counts ([`SearchRun::feed`]).
    fn page_says_failed(&self, doc: &Document) -> Result<Option<String>, SearchError> {
        let checks = &self.compiled.definition.search.error;
        if !checks.is_empty() {
            let ctx = self.ctx(&[]);
            let env = LoginEnv {
                def: &self.compiled.definition,
                encoding: self.compiled.encoding,
                config: self.config,
                ctx: &ctx,
                clock: self.clock,
            };
            let found = crate::login::check_errors(&env, checks, doc).map_err(|e| match e {
                LoginError::Definition(m) => SearchError::Definition(m),
                other => SearchError::Definition(other.to_string()),
            })?;
            if let Some(m) = found {
                return Ok(Some(m));
            }
        }
        let xml = matches!(self.state, State::Waiting(i) if self.selected_paths().get(i).is_some_and(|p| p.response == ResponseKind::Xml));
        let Some(root) = doc.root_element().filter(|&r| xml && doc.name(r).eq_ignore_ascii_case("error")) else {
            return Ok(None);
        };
        let code = doc.attr(root, "code").unwrap_or("").trim();
        let description = doc.attr(root, "description").unwrap_or("").trim();
        Ok(Some(match (code.is_empty(), description.is_empty()) {
            (true, true) => "Torznab error".to_string(),
            (true, false) => description.to_string(),
            (false, true) => format!("Torznab error {code}"),
            (false, false) => format!("{description} (Torznab error {code})"),
        }))
    }

    /// The date a header element gives: its text, or the attribute, through the `dateheaders`
    /// filters. Observed: a `date` field of the row wins over it. **Probe**: a header without
    /// the attribute.
    fn date_header(&self, doc: &Document, header: NodeId, dh: &definition::Selector) -> Result<String, String> {
        let mut value = match &dh.attribute {
            Some(a) => doc.attr(header, a).unwrap_or("").to_string(),
            None => element_text(doc, header),
        };
        let env = Env { ctx: &self.ctx(&[]), clock: self.clock, encoding: self.compiled.encoding };
        for f in &dh.filters {
            let compiled =
                f.compiled.as_ref().ok_or_else(|| format!("dateheaders filter {} did not compile", f.name))?;
            value = compiled.apply(value, &env).map_err(|e| format!("dateheaders: {e}"))?;
        }
        Ok(value)
    }

    /// Whether a release belongs in the answer to the categories the client asked for. Prowlarr
    /// drops the others (observed: `cat=5000` kept the 66 TV rows of 100 and dropped the movies).
    /// A release in a child category matches a request for its parent. A release in no category
    /// (its tracker category is not mapped) is dropped from every answer (observed 2026-11-13,
    /// `cargo xtask compare`, `dredgrprobepathenc`: an RSS search kept the 4 rows of 12 in the
    /// one mapped category). **Probe**: that parent rule (the rig's rows only have top-level
    /// categories); a definition whose rows carry no category at all.
    fn category_wanted(&self, categories: &[u32]) -> bool {
        let requested = &self.vars.query.categories;
        !categories.is_empty()
            && (requested.is_empty()
                || categories.iter().any(|&c| {
                    requested.contains(&c)
                        || (c < crate::categories::CUSTOM_BASE && requested.contains(&crate::categories::parent(c)))
                }))
    }

    /// Searches Prowlarr answers with no results without asking the site (observed 2026-11-11):
    /// the client asked for categories none of which the definition maps, or sent a parameter
    /// the search mode does not take. Every non-empty parameter counts (ids, `year`, `genre`,
    /// music and book fields) but `season` and `ep`: `t=movie&q=x&year=1999` is answered empty
    /// by a definition whose movie mode lacks `year`, and `imdbid` plus `tvmazeid` is answered
    /// empty when only `imdbid` is supported. A mode the definition does not declare takes only
    /// `q` (as its caps say), so `t=music&q=x` is searched and `t=music&artist=a` is not.
    /// `season` and `ep` are searched by a mode without them, as part of the keywords (observed
    /// 2026-11-13 and 2026-11-14, `cargo xtask corpus`: hdforever-api asked for `season=1&ep=2`
    /// and `season=2024&ep=01/15` as `S01E02` and `2024.01.15`; new-team and oldgreektracker,
    /// `tv-search: [q]`, for `season=3` as `S03`).
    fn answered_without_asking(&self) -> bool {
        /// The names of the parameters `sent` holds, in its order.
        const SENT_PARAMS: [&str; 17] = [
            "q",
            "imdbid",
            "tvdbid",
            "tmdbid",
            "rid",
            "tvmazeid",
            "traktid",
            "doubanid",
            "year",
            "genre",
            "album",
            "artist",
            "label",
            "track",
            "author",
            "title",
            "publisher",
        ];
        let q = &self.vars.query;
        if !q.categories.is_empty() && self.vars.tracker_categories.is_empty() {
            return true;
        }
        let modes = &self.compiled.definition.caps.modes;
        let declared = match q.kind {
            SearchType::Search => modes.search.as_ref(),
            SearchType::Tv => modes.tv_search.as_ref(),
            SearchType::Movie => modes.movie_search.as_ref(),
            SearchType::Music => modes.music_search.as_ref(),
            SearchType::Book => modes.book_search.as_ref(),
        };
        let supported = |name: &str| match declared {
            Some(params) => params.iter().any(|p| p == name),
            None => name == "q",
        };
        let sent = [
            &q.q,
            &q.imdbid,
            &q.tvdbid,
            &q.tmdbid,
            &q.rid,
            &q.tvmazeid,
            &q.traktid,
            &q.doubanid,
            &q.year,
            &q.genre,
            &q.album,
            &q.artist,
            &q.label,
            &q.track,
            &q.author,
            &q.title,
            &q.publisher,
        ];
        sent.iter()
            .zip(SENT_PARAMS)
            .any(|(v, name)| v.as_deref().is_some_and(|v| !v.trim().is_empty()) && !supported(name))
    }

    /// The compiled CSS form of a selector: compiled by the loader, or rendered and compiled now.
    /// A selector template sees `.Result` of the row's fields read so far (`result`; observed
    /// 2026-11-14, `cargo xtask compare`, `dredgrprobeselres`: `{{ if .Result._staff }}td.b{{ else
    /// }}td.a{{ end }}` picked `td.b` in the row with the link, `td.a` in the other).
    #[inline(always)]
    fn css_selector<'s>(
        &self,
        sel: &'s Sel,
        result: &[(&str, Option<String>)],
    ) -> Result<Cow<'s, css::Selector>, SearchError> {
        match sel.css() {
            Some(c) => Ok(Cow::Borrowed(c)),
            None => self.css_selector_now(sel, result).map(Cow::Owned),
        }
    }

    /// [`SearchRun::css_selector`]'s template case: rendered and compiled now.
    #[inline(never)]
    fn css_selector_now(&self, sel: &Sel, result: &[(&str, Option<String>)]) -> Result<css::Selector, SearchError> {
        let text = self.render(&sel.text, result)?;
        css::Selector::new(&text)
            .map_err(|e| SearchError::Definition(format!("selector `{text}` does not compile: {e}")))
    }

    /// The compiled form of a selector: compiled by the loader, or rendered and compiled now.
    #[inline(always)]
    fn json_selector<'s>(
        &self,
        sel: &'s Sel,
        result: &[(&str, Option<String>)],
    ) -> Result<Cow<'s, json::Selector>, SearchError> {
        match sel.json() {
            Some(c) => Ok(Cow::Borrowed(c)),
            None => self.json_selector_now(sel, result).map(Cow::Owned),
        }
    }

    /// [`SearchRun::json_selector`]'s template case: rendered and compiled now.
    #[inline(never)]
    fn json_selector_now(&self, sel: &Sel, result: &[(&str, Option<String>)]) -> Result<json::Selector, SearchError> {
        let text = self.render(&sel.text, result)?;
        json::Selector::new(&text)
            .map_err(|e| SearchError::Definition(format!("selector `{text}` does not compile: {e}")))
    }

    /// Evaluate the fields of one row and add its release to `out`, unless a row filter drops
    /// it or it is in no wanted category; `Err` is a row that could not be read, which the
    /// caller takes back out of `out` ([`PageRows`]).
    fn row(
        &self,
        out: &mut Releases,
        s: &mut RowScratch<'a>,
        src: &mut RowSrc<'_, '_>,
        date_header: Option<String>,
        page_url: &release::UrlBase<'_>,
    ) -> Result<(), String> {
        let compiled: &'a CompiledDefinition = self.compiled;
        s.start_row();
        let plan = s.plan;
        if let RowSrc::Html { doc, row } = src
            && let Some(plan) = plan
            && !plan.walk.is_empty()
        {
            plan.walk.run(doc, *row, &mut s.hits);
        }
        let json_plan = s.json_plan;
        if let RowSrc::Json(row) = src
            && let Some(plan) = json_plan
            && !plan.walk.is_empty()
        {
            plan.walk.run(row.node, &mut s.json_hits);
        }
        for (i, (field, info)) in compiled.definition.search.fields.iter().zip(&compiled.field_info).enumerate() {
            let pre = plan.and_then(|p| p.slot.get(i).copied().flatten()).map(|k| s.hits[k]);
            let case = plan
                .and_then(|p| p.case.get(i))
                .filter(|keys| !keys.is_empty())
                .map(|keys| CaseHits { keys, hits: &s.hits });
            let first = json_plan.and_then(|p| p.slot.get(i).copied().flatten()).map(|k| s.json_hits[k]);
            let mut value = self.field(field, src, &s.fields, &mut s.spare, &mut s.removed, pre, case, first)?;
            let append = info.append;
            if let Some(kind) = info.list {
                let list = if kind == CategoryList::Ids { &mut s.categories } else { &mut s.descs };
                if !append {
                    list.clear();
                }
                if let Some(v) = &value {
                    // Prowlarr 3.1 splits both on commas, trimmed, empty pieces dropped (observed
                    // 2026-12-08, `cargo xtask compare`, `dredgrprobecats`). A description a
                    // mapping has whole is kept whole (rintornet's `Ретро Порно, Классика | Retro
                    // Porn, Classic`), where Prowlarr's pieces map to nothing.
                    let whole = trim(v);
                    if kind == CategoryList::Descs && whole.contains(',') && self.compiled.categories.has_desc(whole) {
                        list.push(whole);
                    } else {
                        for c in v.split(',').map(str::trim).filter(|c| !c.is_empty()) {
                            list.push(c);
                        }
                    }
                }
            }
            let earlier = if append {
                s.fields.iter().zip(&s.field_slots).rposition(|((n, _), k)| *n == field.name && k.is_some())
            } else {
                None
            };
            if let Some(j) = earlier {
                match (value, &mut s.fields[j].1) {
                    (Some(v), Some(have)) => {
                        have.push_str(&v);
                        s.spare.push(v);
                    }
                    (Some(v), have @ None) => *have = Some(v),
                    // Prowlarr 3.1 empties `.Result.<name>` when the appended field finds nothing,
                    // and the release keeps what the earlier field gave (observed 2026-12-08,
                    // `cargo xtask compare`, `dredgrprobecats`: `category`, `category|append` and
                    // `title|append`). An entry without a release slot holds that empty value.
                    (None, _) => {
                        s.fields.push((field.name.as_str(), None));
                        s.field_slots.push(None);
                    }
                }
                continue;
            }
            if let (Some(kind), Some(v)) = (info.shown, value.as_mut()) {
                if kind == Shown::Genre {
                    s.genre_done = Some(s.fields.len());
                }
                s.shown.clear();
                self.shown(kind, v, (&s.categories, &s.descs), page_url, &mut s.shown)
                    .map_err(|e| format!("field {}: {e}", field.name))?;
                if s.shown != *v {
                    let mut kept = s.raw_spare.pop().unwrap_or_default();
                    kept.clear();
                    kept.push_str(v);
                    v.clear();
                    v.push_str(&s.shown);
                    s.raw.push((s.fields.len(), kept));
                }
            }
            s.fields.push((field.name.as_str(), value));
            s.field_slots.push(info.slot);
        }
        self.release(
            out,
            &s.fields,
            &s.field_slots,
            (&s.raw, s.genre_done),
            &s.categories,
            &s.descs,
            date_header,
            page_url,
        )
    }

    /// One field: `text` or the selected value, then `case`, then filters. A missing value takes
    /// the `default` (filters are not applied to it, as the reference's `category` example
    /// requires), or is null when `optional`, or makes the row fail.
    ///
    /// On an HTML row, a field without `selector` starts from the row element itself; `remove`
    /// takes elements out of the selected element for good (later fields no longer see them);
    /// the value is the element's text, or the `attribute`; the `case` keys are selectors tried
    /// on the selected element (itself included), in order, and the first that finds something
    /// gives the value.
    ///
    /// **Probe**: a `default` without `optional`; whether `case` values and filters apply to
    /// defaults; whether a selected value is itself rendered as a template (assumed not); `case`
    /// with no matching key (the value is kept); on HTML rows: the text's whitespace, an
    /// attribute the element lacks (assumed: missing), and whether a `case` key may match the
    /// selected element itself (assumed: only what is below it).
    ///
    /// `pre` is what the field's selector finds on this row, and `case` what its `case` keys
    /// find, when the row's one walk ([`RowPlan`]) already found it; `first`, on a JSON row,
    /// which member the selector's first name is, when the row's pass ([`JsonPlan`]) found it.
    #[allow(clippy::too_many_arguments, reason = "the row's scratch is lent field by field, each part borrowed apart")]
    fn field(
        &self,
        field: &Field,
        src: &mut RowSrc<'_, '_>,
        result: &[(&str, Option<String>)],
        spare: &mut Vec<String>,
        removed: &mut Vec<NodeId>,
        pre: Option<Option<NodeId>>,
        case: Option<CaseHits<'_>>,
        first: Option<Option<u32>>,
    ) -> Result<Option<String>, String> {
        let sel = &field.selector;
        let mut element: Option<NodeId> = None;
        let mut value = spare.pop().unwrap_or_default();
        value.clear();
        let found = if let Some(text) = &sel.text {
            self.render_into(text, result, &mut value).map_err(|e| field_error(&field.name, e))?;
            true
        } else {
            match src {
                RowSrc::Json(row) => match &sel.selector {
                    Some(s) => {
                        let picked = match (s.json(), first) {
                            (Some(c), Some(hit)) => c.select_from_first(hit.map(|k| row.node.member_value(k))),
                            (Some(c), None) => c.select(*row),
                            (None, _) => {
                                self.json_selector_now(s, result).map_err(|e| field_error(&field.name, e))?.select(*row)
                            }
                        };
                        match picked {
                            // Prowlarr fails the field. **Probe**: an optional field.
                            Some(n) if n.is_big_integer() => {
                                return Err(field_error(&field.name, "a JSON integer outside the 64-bit range"));
                            }
                            // Trimmed as it is read (observed: `  spaced   out  ` gave the
                            // title `spaced   out`, while a template's spaces are kept).
                            Some(n) => {
                                n.push_text(&mut value);
                                trim_in_place(&mut value);
                                true
                            }
                            None => false,
                        }
                    }
                    None => false,
                },
                RowSrc::Html { doc, row } => {
                    let found = match (&sel.selector, pre) {
                        (Some(_), Some(found)) => found,
                        (Some(s), None) if on_document(s) => self
                            .css_selector(s, result)
                            .map_err(|e| field_error(&field.name, e))?
                            .select_first(doc, DOCUMENT),
                        (Some(s), None) => select_first_inclusive(
                            &*self.css_selector(s, result).map_err(|e| field_error(&field.name, e))?,
                            doc,
                            *row,
                        ),
                        (None, _) => Some(*row),
                    };
                    match found {
                        None => false,
                        Some(el) => {
                            element = Some(el);
                            if let Some(rm) = sel.remove() {
                                let rm = self.css_selector(rm, result).map_err(|e| field_error(&field.name, e))?;
                                // **Probe**: whether the selected element itself can be removed.
                                // All are found before any is taken out (later matches are
                                // judged on the row as it was).
                                removed.clear();
                                rm.select_all_into(doc, el, removed);
                                for &gone in removed.iter() {
                                    doc.detach(gone);
                                }
                            }
                            // Observed: the attribute name is not a template (a templated one is
                            // looked up as written, and the corpus has none).
                            // **Probe**: an attribute value is trimmed as it is read, as an
                            // element's text and a JSON value are (assumed).
                            let keyed = !sel.case().is_empty();
                            match &sel.attribute {
                                Some(a) => doc
                                    .attr(el, a)
                                    .map(|v| {
                                        if !keyed {
                                            value.push_str(v.trim())
                                        }
                                    })
                                    .is_some(),
                                None => {
                                    if !keyed {
                                        push_element_text(doc, el, &mut value);
                                    }
                                    true
                                }
                            }
                        }
                    }
                }
            }
        };
        if !found {
            if let Some(default) = sel.default() {
                self.render_into(default, result, &mut value).map_err(|e| field_error(&field.name, e))?;
                // An optional field whose `default` comes out empty has no value (observed
                // 2026-11-14, `cargo xtask compare`, `dredgrprobedefault`: a size whose default
                // named a missing field dropped the row, as hdgalaktik's last row in the corpus,
                // while a size of `""` from `text` reads 0).
                if sel.optional && value.is_empty() {
                    spare.push(value);
                    return Ok(None);
                }
                return Ok(Some(value));
            }
            spare.push(value);
            // Observed: an element without the attribute gives null, optional or not (a count
            // field is then absent from the feed).
            if sel.optional || element.is_some() {
                return Ok(None);
            }
            return Err(field_error(
                &field.name,
                format_args!("selector `{}` found nothing", sel.selector.as_deref().unwrap_or("")),
            ));
        }
        if !sel.case().is_empty() {
            match (&*src, element) {
                // Observed: the keys are tried on the selected element and below it (`td.c` and
                // `*` match the element itself); when none matches, the value is null (a factor
                // field is then absent from the feed). **Probe**: `default` and filters then.
                (RowSrc::Html { doc, .. }, Some(el)) => match match case {
                    Some(c) => c.keys.iter().position(|&k| c.hits[k].is_some()),
                    None => sel.case_css().iter().position(|c| select_first_inclusive(c, doc, el).is_some()),
                } {
                    // The value is trimmed (observed 2026-11-14, `cargo xtask corpus`:
                    // insanetracker's `Verified: {{ .Result.description_text }}` without the
                    // text gave `Verified:`), unlike a `text` template's.
                    // **Probe**: leading white space; the JSON `case`.
                    Some(i) => {
                        value.clear();
                        self.render_into(&sel.case()[i].1, result, &mut value)
                            .map_err(|e| field_error(&field.name, e))?;
                        trim_in_place(&mut value);
                    }
                    None => {
                        spare.push(value);
                        return Ok(None);
                    }
                },
                (RowSrc::Html { .. }, None) => {}
                (RowSrc::Json(_), _) => {
                    if let Some((_, v)) = sel
                        .case()
                        .iter()
                        .find(|(k, _)| *k == value)
                        .or_else(|| sel.case().iter().find(|(k, _)| k == "*"))
                    {
                        value.clear();
                        self.render_into(v, result, &mut value).map_err(|e| field_error(&field.name, e))?;
                    }
                }
            }
        }
        // An optional field without a `default` whose value is empty once its `case` keys are
        // tried has none (observed 2026-11-14, `cargo xtask compare`: an optional `infohash` of
        // `""` was not written, a required one was, `dredgrprobenolink` against
        // `dredgrprobenolinkreq`; torrent9's empty `<i>` still took its `case` value, `cargo xtask
        // corpus`). With a `default` the empty value is kept and filtered (`dredgrprobehtml`'s
        // `_empty` and `_emptyattr` gave `!`). **Probe**: white space only on HTML rows (JSON
        // values are trimmed as read).
        if sel.optional && sel.default().is_none() && sel.text.is_none() && value.is_empty() {
            spare.push(value);
            return Ok(None);
        }
        if !sel.filters.is_empty() {
            let env = Env { ctx: &self.ctx(result), clock: self.clock, encoding: self.compiled.encoding };
            for f in &sel.filters {
                let compiled = f
                    .compiled
                    .as_ref()
                    .ok_or_else(|| field_error(&field.name, format_args!("filter {} did not compile", f.name)))?;
                // A `querystring` whose key the link lacks leaves no value: no `default` stands
                // in, whatever filters follow (observed 2026-11-14, `cargo xtask compare`,
                // `dredgrprobeselres`: `_d6`, `_d13`, `_d14`; hdspace's title in the corpus
                // was "No title provided" in Prowlarr's log). The filters after it do not run, a
                // miss after another filter is one too, and a size or count through it is absent
                // (observed 2026-11-14, `dredgrprobeqs`).
                match compiled.apply_present(value, &env).map_err(|e| field_error(&field.name, e))? {
                    Some(v) => value = v,
                    None => return Ok(None),
                }
            }
        }
        // An optional field whose filters leave nothing but white space takes its `default`,
        // unfiltered; a required one keeps the empty value (observed 2026-11-14, `cargo xtask
        // compare`, `dredgrprobeselres`: a `regexp` that matched nothing, a `re_replace` to
        // nothing and a value of spaces all gave the default when optional, `""` when not;
        // limetorrents' category in the corpus). **Probe**: `text` fields.
        if sel.optional
            && sel.text.is_none()
            && let Some(default) = sel.default()
            && value.trim().is_empty()
        {
            value.clear();
            self.render_into(default, result, &mut value).map_err(|e| field_error(&field.name, e))?;
            if value.is_empty() {
                spare.push(value);
                return Ok(None);
            }
        }
        Ok(Some(value))
    }

    /// What `.Result.category` and `.Result.categorydesc` read once either has been read: the
    /// release's categories so far, in the order [`Self::release`] gives them, joined by commas;
    /// `raw`, the field's own value, when none maps (observed, Prowlarr 3.1:
    /// `dredgrproberesult`, `category` then `categorydesc` gave `2000` then `2000,3000,100003`).
    fn categories_text(&self, categories: &TextList, descs: &TextList, raw: &str, out: &mut String) {
        use std::fmt::Write as _;
        let map = &self.compiled.categories;
        let mut ids = Vec::new();
        for c in categories.iter() {
            map.add_release_categories(c, &mut ids, 0);
        }
        for d in descs.iter() {
            map.add_desc_categories(d, &mut ids, 0);
        }
        if ids.is_empty() {
            out.push_str(raw);
        }
        for (i, id) in ids.iter().enumerate() {
            _ = write!(out, "{}{id}", if i == 0 { "" } else { "," });
        }
    }

    /// What `.Result.<name>` reads once a release field has been read ([`Shown`]); a value that
    /// cannot be read fails the field, as the release would fail later. The text is appended to
    /// `out`.
    #[inline(never)]
    fn shown(
        &self,
        kind: Shown,
        v: &str,
        (categories, descs): (&TextList, &TextList),
        page_url: &release::UrlBase<'_>,
        out: &mut String,
    ) -> Result<(), String> {
        use std::fmt::Write as _;
        let t = trim(v);
        match kind {
            Shown::Categories => self.categories_text(categories, descs, v, out),
            Shown::Size => _ = write!(out, "{}", release::parse_size(t).map_err(|e| e.to_string())?),
            Shown::Count => _ = write!(out, "{}", release::parse_count(t).map_err(|e| e.to_string())?),
            Shown::Seeders => {
                let n = release::parse_count(t).map_err(|e| e.to_string())?;
                _ = write!(out, "{}", if n >= release::SEEDERS_CAP { 0 } else { n });
            }
            Shown::Leechers => _ = write!(out, "{}", release::parse_leechers(t)),
            Shown::Date => {
                let d = release::parse_date(t, &self.clock).map_err(|e| e.to_string())?;
                if t.eq_ignore_ascii_case("now") {
                    date::push_utc(d, out);
                } else {
                    date::push_local(d, self.clock.zone, out);
                }
            }
            Shown::Factor => json::push_dotnet_double(release::parse_factor(t).map_err(|e| e.to_string())?, out),
            // **Probe**: what an id that cannot be read shows (kept as written here).
            Shown::Id { imdb } => match release::parse_id(t, imdb) {
                Some(n) => _ = write!(out, "{n}"),
                None => out.push_str(v),
            },
            Shown::Year => match t.parse::<i64>() {
                Ok(n) => _ = write!(out, "{n}"),
                Err(_) => out.push_str(v),
            },
            Shown::Genre => release::push_genre(v, out),
            // The link as the release gets it, a refused one empty (observed:
            // `dredgrprobelinks`' description over 85 link values).
            Shown::Link { normalized } => {
                if t.is_empty() {
                    out.push_str(v);
                    return Ok(());
                }
                let start = out.len();
                if let Some(path_at) = page_url.resolve_link_into(t, out)
                    && normalized
                {
                    uri_normalize_tail(out, start + path_at);
                }
            }
        }
        Ok(())
    }

    /// Build the release from a row's fields into `out`, and keep it when it is in a wanted
    /// category. Relative links are resolved against the address of the page they came from
    /// (observed: `details.php?id=1` from `.../api/probe/main` became
    /// `.../api/probe/details.php?id=1`).
    #[allow(
        clippy::too_many_arguments,
        reason = "the row's fields and scratch lists are lent apart from the scratch that holds them"
    )]
    #[inline(never)]
    fn release(
        &self,
        out: &mut Releases,
        result: &[(&str, Option<String>)],
        result_slots: &[Option<usize>],
        (raw, genre_done): (&[(usize, String)], Option<usize>),
        categories: &TextList,
        descs: &TextList,
        date_header: Option<String>,
        page_url: &release::UrlBase<'_>,
    ) -> Result<(), String> {
        // A field that is present: its value, possibly empty. A null value (an optional field that
        // found nothing) counts as absent. The last field of a name wins. A field whose `.Result`
        // shows another text is read from the text it had (`raw`).
        let mut slots: [Option<Option<&str>>; RELEASE_FIELDS] = [None; RELEASE_FIELDS];
        for (j, ((_, v), k)) in result.iter().zip(result_slots).enumerate() {
            if let Some(k) = *k {
                let kept =
                    if raw.is_empty() { None } else { raw.iter().find(|(i, _)| *i == j).map(|(_, r)| r.as_str()) };
                slots[k] = Some(kept.or(v.as_deref()));
            }
        }
        let genre_in_prowlarr_form: Option<&str> = genre_done.and_then(|done| {
            let last = result_slots.iter().rposition(|k| *k == Some(slot!("genre")))?;
            (last == done).then(|| result[last].1.as_deref()).flatten()
        });
        let present = |k: usize| -> Option<&str> { slots[k].flatten().map(trim) };
        let get = |k: usize| present(k).filter(|v| !v.is_empty());
        // Text Prowlarr keeps as the field gave it: it trims a value a selector read, when it
        // reads it, but not what a template wrote (observed: a title, description, info hash,
        // author, book title, album, artist, label and track of `  An  Author  `). Present when it holds
        // more than white space. **Probe**: a title of white space only.
        let as_given = |k: usize| -> Option<&str> { slots[k].flatten().filter(|v| !trim(v).is_empty()) };
        let kept = |out: &mut Releases, k: usize| as_given(k).map(|v| out.push_text(v));
        // Links pass through .NET `Uri` as in requests (observed: a download link holding
        // `Full 1 é` came out as `Full%201%20%C3%A9`). **Probe**: magnet links are kept as written.
        // A link Prowlarr's `Uri` refuses is no link ([`release::UrlBase::resolve_link_into`]).
        let url = |out: &mut Releases, k: usize| {
            get(k).and_then(|v| {
                let start = out.text_mut().len();
                let path_at = page_url.resolve_link_into(v, out.text_mut())?;
                uri_normalize_tail(out.text_mut(), start + path_at);
                Some(out.span_from(start))
            })
        };
        let text = |out: &mut Releases, k: usize| get(k).map(|v| out.push_text(v));
        // A release without a title is dropped, the search goes on (observed 2026-11-14, `cargo
        // xtask corpus`: hdspace's titles from a `querystring` that found nothing gave 200
        // with no items, "Invalid Release ... No title provided" in Prowlarr's log).
        let Some(title) = as_given(slot!("title")) else { return Ok(()) };
        let mark = out.mark();
        let mut r = ReleaseValues::new(out.push_text(title));
        r.download = url(out, slot!("download"));
        r.magnet = text(out, slot!("magnet"));
        // Without a magnet link, an info hash must be one Prowlarr can make a link of (observed:
        // a base32, short or non-hexadecimal hash failed the search, a download link
        // present or not). **Probe**: an odd hash next to a magnet link (accepted here).
        let hash = as_given(slot!("infohash"));
        if r.magnet.is_none()
            && let Some(h) = hash
            && !release::is_info_hash(trim(h))
        {
            return Err(format!("field infohash: `{h}` is not an info hash"));
        }
        // Without an `infohash` field, the hash of a magnet link is the release's: of the
        // `magnet` field, or of a download link that starts with `magnet:` in lower case (one
        // that does not is a plain link, and gives none; observed 2026-11-14, `cargo xtask
        // compare`, `dredgrprobemagnet`). **Probe**: which wins when both are magnet links
        // (assumed: the magnet field). An info hash that is present but empty is written as
        // such (observed: `infohash=""`).
        r.infohash = slots[slot!("infohash")].flatten().map(|v| out.push_text(v)).or_else(|| {
            let magnet =
                get(slot!("magnet")).or_else(|| get(slot!("download")).filter(|d| d.starts_with("magnet:")))?;
            release::magnet_infohash_str(magnet).map(|h| out.push_text(&h))
        });
        // A release with an info hash and no link gets the magnet link Prowlarr makes of it
        // (observed: it is the item's guid and what its download link leads to), unless
        // the definition is `type: private` (observed 2026-11-14, `cargo xtask compare`: the same
        // rows gave a magnet on `dredgrprobenolinkpub` and `dredgrprobenolinksemi`, none on
        // `dredgrprobenolink`). With a download link it would be seen nowhere, so it is
        // not made.
        if r.download.is_none()
            && r.magnet.is_none()
            && self.compiled.definition.privacy != Some(Privacy::Private)
            && let Some(h) = hash
        {
            let start = out.text_mut().len();
            release::push_magnet(trim(h), title, out.text_mut());
            r.magnet = Some(out.span_from(start));
        }
        r.details = url(out, slot!("details")).or_else(|| url(out, slot!("comments")));
        // A row without any link is kept (observed: an empty info hash and a details page
        // gave an item with an empty `link` and the details page as its guid).
        let map = &self.compiled.categories;
        let from = out.categories_mut().len();
        for c in categories.iter() {
            map.add_release_categories(c, out.categories_mut(), from);
        }
        for d in descs.iter() {
            map.add_desc_categories(d, out.categories_mut(), from);
        }
        r.categories = out.categories_since(mark);
        if !self.category_wanted(out.categories_at(r.categories)) {
            out.rollback(mark);
            return Ok(());
        }
        // Text without a digit reads as 0 for sizes, counts and factors; text Prowlarr cannot
        // read as a number fails the search (observed). **Probe**: a failing number in a
        // row of a category the search does not want.
        let count = |name: &str, v: Option<&str>| {
            v.map(release::parse_count).transpose().map_err(|e| format!("field {name}: {e}"))
        };
        r.size = present(slot!("size")).map(release::parse_size).transpose().map_err(|e| format!("field size: {e}"))?;
        // A release without a size is dropped (observed 2026-11-14, `dredgrprobedefault`; the
        // definitions' schema requires the field). **Probe**: a required size field that is
        // missing fails the row first, as any required field.
        if r.size.is_none() {
            out.rollback(mark);
            return Ok(());
        }
        r.files = count("files", present(slot!("files")))?;
        r.grabs = count("grabs", present(slot!("grabs")))?;
        r.seeders = count("seeders", present(slot!("seeders")))?.map(|n| if n >= release::SEEDERS_CAP { 0 } else { n });
        r.leechers = present(slot!("leechers")).map(release::parse_leechers);
        r.peers = match (r.seeders, r.leechers) {
            (None, None) => None,
            (s, l) => Some(s.unwrap_or(0) + l.unwrap_or(0)),
        };
        // A date that cannot be read fails the search (observed). **Probe**: a release with no
        // date field, or a null one, is dated now.
        r.published = match present(slot!("date")) {
            Some(d) => release::parse_date(d, &self.clock).map_err(|e| format!("field date: {e}"))?,
            None => match date_header.as_deref().map(str::trim) {
                Some(d) => release::parse_date(d, &self.clock).map_err(|e| format!("date header: {e}"))?,
                None => self.clock.now,
            },
        };
        // Missing factors stay missing (observed: no attribute in Prowlarr's feed).
        let factor = |name: &str, v: Option<&str>| {
            v.map(release::parse_factor).transpose().map_err(|e| format!("field {name}: {e}"))
        };
        r.download_volume_factor = factor("downloadvolumefactor", present(slot!("downloadvolumefactor")))?;
        r.upload_volume_factor = factor("uploadvolumefactor", present(slot!("uploadvolumefactor")))?;
        r.minimum_ratio = factor("minimumratio", get(slot!("minimumratio")))?;
        r.minimum_seed_time = count("minimumseedtime", get(slot!("minimumseedtime")))?;
        r.imdb = get(slot!("imdbid")).or_else(|| get(slot!("imdb"))).and_then(|v| release::parse_id(v, true));
        r.tmdb = get(slot!("tmdbid")).and_then(|v| release::parse_id(v, false));
        r.tvdb = get(slot!("tvdbid")).and_then(|v| release::parse_id(v, false));
        r.tvrage = get(slot!("rageid")).and_then(|v| release::parse_id(v, false));
        r.tvmaze = get(slot!("tvmazeid")).and_then(|v| release::parse_id(v, false));
        r.trakt = get(slot!("traktid")).and_then(|v| release::parse_id(v, false));
        r.douban = get(slot!("doubanid")).and_then(|v| release::parse_id(v, false));
        r.poster = url(out, slot!("poster"));
        r.description = kept(out, slot!("description"));
        r.genre = if let Some(g) = genre_in_prowlarr_form {
            (!g.is_empty()).then(|| out.push_text(g))
        } else {
            get(slot!("genre")).and_then(|g| {
                let start = out.text_mut().len();
                release::push_genre(g, out.text_mut());
                (out.text_mut().len() > start).then(|| out.span_from(start))
            })
        };
        r.year = get(slot!("year")).and_then(|y| y.parse().ok());
        r.author = kept(out, slot!("author"));
        r.book_title = kept(out, slot!("booktitle"));
        r.publisher = kept(out, slot!("publisher"));
        r.album = kept(out, slot!("album"));
        r.artist = kept(out, slot!("artist"));
        r.label = kept(out, slot!("label"));
        r.track = kept(out, slot!("track"));
        out.push_values(r);
        Ok(())
    }
}

/// How a page's rows went: a row that cannot be read is taken back out and left
/// out, the others are kept; a page none of whose rows could be read fails the search with the
/// first row's reason, as Prowlarr fails it on any such row (`verify/EXPLAINED.toml`
/// `rows-left-out`).
#[derive(Default)]
struct PageRows {
    /// Rows read (kept, or dropped by a filter or category as any read row may be).
    read: usize,
    unread: usize,
    first: Option<String>,
}

impl PageRows {
    fn count(&mut self, i: usize, read: Result<(), String>, out: &mut Releases, mark: Mark) {
        match read {
            Ok(()) => self.read += 1,
            Err(why) => {
                out.rollback(mark);
                self.unread += 1;
                if self.first.is_none() {
                    self.first = Some(format!("row {i}: {why}"));
                }
            }
        }
    }

    fn end(self, outcome: &mut Outcome) -> Result<(), SearchError> {
        let Some(first) = self.first else { return Ok(()) };
        if self.read == 0 {
            return Err(SearchError::Row(first));
        }
        match &mut outcome.unread {
            Some(u) => u.rows += self.unread,
            None => outcome.unread = Some(Unread { rows: self.unread, first }),
        }
        Ok(())
    }
}

/// The field names [`SearchRun::release`] reads, as slots of a row's lookup table.
const RELEASE_FIELDS: usize = 35;

/// Text a release usually holds (title and two links), for reserving a page's buffer at once.
const TEXT_PER_RELEASE: usize = 192;

const RELEASE_NAMES: [&str; RELEASE_FIELDS] = [
    "title",
    "download",
    "magnet",
    "infohash",
    "details",
    "comments",
    "size",
    "files",
    "grabs",
    "seeders",
    "leechers",
    "date",
    "downloadvolumefactor",
    "uploadvolumefactor",
    "minimumratio",
    "minimumseedtime",
    "imdbid",
    "imdb",
    "tmdbid",
    "tvdbid",
    "rageid",
    "tvmazeid",
    "traktid",
    "doubanid",
    "poster",
    "description",
    "genre",
    "year",
    "author",
    "booktitle",
    "publisher",
    "album",
    "artist",
    "label",
    "track",
];

/// The slot of a release field name in [`RELEASE_NAMES`].
const fn release_slot(name: &str) -> Option<usize> {
    let mut i = 0;
    while i < RELEASE_FIELDS {
        let (a, b) = (RELEASE_NAMES[i].as_bytes(), name.as_bytes());
        if a.len() == b.len() {
            let mut k = 0;
            while k < a.len() && a[k] == b[k] {
                k += 1;
            }
            if k == a.len() {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

/// One row being read: a JSON node, or an element of the page's HTML document (which fields may
/// change: `remove`).
enum RowSrc<'r, 'd> {
    Json(Scope<'d>),
    Html { doc: &'r mut Document, row: NodeId },
}

/// An element's text as fields read it: the DOM's `textContent`, trimmed at both ends (no-break
/// spaces too); whitespace inside is kept as it is, and script, style and `<br>` add nothing
/// (observed).
fn element_text(doc: &Document, el: NodeId) -> String {
    let mut out = String::new();
    push_element_text(doc, el, &mut out);
    out
}

/// `v.trim()`, without decoding characters when both ends are visible ASCII.
#[inline]
fn trim(v: &str) -> &str {
    match (v.as_bytes().first(), v.as_bytes().last()) {
        (Some(&f), Some(&l)) if (0x21..0x7f).contains(&f) && (0x21..0x7f).contains(&l) => v,
        _ => v.trim(),
    }
}

/// `s` without the white space around it, in its own buffer.
fn trim_in_place(s: &mut String) {
    if trim(s).len() == s.len() {
        return;
    }
    s.truncate(s.trim_end().len());
    let start = s.len() - s.trim_start().len();
    if start > 0 {
        s.drain(..start);
    }
}

/// [`element_text`] into an empty buffer.
fn push_element_text(doc: &Document, el: NodeId, out: &mut String) {
    debug_assert!(out.is_empty());
    doc.push_text(el, out);
    out.truncate(out.trim_end().len());
    let start = out.len() - out.trim_start().len();
    out.drain(..start);
}

/// Which field selectors of an HTML definition are answered by one walk over each row, before
/// any field is read: the compiled ones of the fields up to the first that has `remove` (it
/// changes the row, so what later fields find is only known after it ran), and the `case` keys
/// of those fields that read the row element itself (no `selector`, no `text`, no `remove`:
/// their keys are tried on the row, as the walk tries them). A selector used by several fields
/// or keys is walked for once.
#[derive(Clone, Debug, Default)]
struct RowPlan {
    /// Per field, the index of its selector among the walk's, when the walk answers it.
    slot: Vec<Option<usize>>,
    /// Per field, the indexes among the walk's selectors of its `case` keys in key order, when
    /// the walk answers them; empty otherwise.
    case: Vec<Vec<usize>>,
    /// The walk answering the planned selectors.
    walk: css::FirstEach,
}

impl RowPlan {
    fn for_fields(fields: &[Field]) -> RowPlan {
        let mut plan = RowPlan::default();
        let mut sels: Vec<&css::Selector> = Vec::new();
        let mut intern = |c| match sels.iter().position(|&have| have == c) {
            Some(k) => k,
            None => {
                sels.push(c);
                sels.len() - 1
            }
        };
        for f in fields {
            let sel = &f.selector;
            let compiled = match (&sel.text, &sel.selector) {
                (None, Some(s)) if !on_document(s) => s.css(),
                _ => None,
            };
            let slot = compiled.map(&mut intern);
            plan.slot.push(slot);
            // The keys are compiled for every key, or for none (a key that does not compile);
            // then none is planned and the field finds no key, as without the plan.
            let on_row = sel.text.is_none() && sel.selector.is_none() && sel.remove().is_none();
            let keys = if on_row && sel.case_css().len() == sel.case().len() {
                sel.case_css().iter().map(&mut intern).collect()
            } else {
                Vec::new()
            };
            plan.case.push(keys);
            if sel.remove().is_some() {
                break;
            }
        }
        plan.walk = css::FirstEach::new(&sels);
        plan
    }
}

/// How a JSON page's rows are read: the first member name of each field's selector,
/// looked up in one pass over the row's members.
#[derive(Clone, Debug, Default)]
struct JsonPlan {
    /// Per field, the index of its selector's first name among the pass's, when it has one.
    slot: Vec<Option<usize>>,
    walk: json::FirstMembers,
}

impl JsonPlan {
    fn for_fields(fields: &[Field]) -> JsonPlan {
        let mut names: Vec<&[u8]> = Vec::new();
        let mut slot = Vec::with_capacity(fields.len());
        for f in fields {
            let sel = &f.selector;
            // As [`SearchRun::field`] reads it: a `text` wins over the selector.
            let name = match (&sel.text, &sel.selector) {
                (None, Some(s)) => s.json().and_then(json::Selector::first_member),
                _ => None,
            };
            slot.push(name.map(|n| match names.iter().position(|&have| have == n) {
                Some(k) => k,
                None => {
                    names.push(n);
                    names.len() - 1
                }
            }));
        }
        if names.len() > json::FirstMembers::MAX {
            return JsonPlan::default();
        }
        JsonPlan { slot, walk: json::FirstMembers::new(&names) }
    }
}

/// What the row's walk found for a field's `case` keys: per key in order, its index in the
/// walk's hits.
#[derive(Clone, Copy)]
struct CaseHits<'p> {
    keys: &'p [usize],
    hits: &'p [Option<NodeId>],
}

/// A row's fields so far, by name (borrowed from the definition), with their values.
type Fields<'d> = Vec<(&'d str, Option<String>)>;

/// What reading a row needs, kept from one row to the next so that a row's values reuse the
/// memory of the row before.
#[derive(Default)]
struct RowScratch<'d> {
    fields: Fields<'d>,
    /// Per entry of `fields`, its release slot ([`release_slot`]).
    field_slots: Vec<Option<usize>>,
    /// The text a field had before `.Result` was given Prowlarr's form of it, by its index in
    /// `fields` (only for fields the definition reads back, [`Shown`]).
    raw: Vec<(usize, String)>,
    /// Where a field's `.Result` text is written before it replaces the value.
    shown: String,
    raw_spare: Vec<String>,
    /// The entry of `fields` whose genre the write-back put in Prowlarr's form already.
    genre_done: Option<usize>,
    /// Value buffers no longer in use, for the next values (emptied when taken).
    spare: Vec<String>,
    /// What a field's `remove` takes out of the row.
    removed: Vec<NodeId>,
    categories: TextList,
    descs: TextList,
    /// The row walk's plan (the definition's, for an HTML page) and, per planned selector, what
    /// it found on the current row.
    plan: Option<&'d RowPlan>,
    hits: Vec<Option<NodeId>>,
    /// The JSON rows' pass (the definition's, for a JSON page) and, per name it looks up, the
    /// member of the current row that has it.
    json_plan: Option<&'d JsonPlan>,
    json_hits: Vec<Option<u32>>,
}

impl<'d> RowScratch<'d> {
    /// Scratch for the rows of a page; an HTML page's rows are read with the one-walk plan.
    fn new(compiled: &'d CompiledDefinition, html: bool) -> RowScratch<'d> {
        let plan = html.then_some(&compiled.row_plan);
        let json_plan = (!html).then_some(&compiled.json_plan);
        RowScratch { plan, json_plan, ..RowScratch::default() }
    }

    fn start_row(&mut self) {
        self.field_slots.clear();
        self.genre_done = None;
        for (_, v) in self.raw.drain(..).rev() {
            self.raw_spare.push(v);
        }
        for (_, v) in self.fields.drain(..).rev() {
            if let Some(v) = v {
                self.spare.push(v);
            }
        }
        self.categories.clear();
        self.descs.clear();
    }
}

/// Short texts in one buffer.
#[derive(Default)]
struct TextList {
    text: String,
    ends: Vec<usize>,
}

impl TextList {
    fn clear(&mut self) {
        self.text.clear();
        self.ends.clear();
    }

    fn push(&mut self, s: &str) {
        self.text.push_str(s);
        self.ends.push(self.text.len());
    }

    fn iter(&self) -> impl Iterator<Item = &str> {
        let mut start = 0;
        self.ends.iter().map(move |&end| {
            let s = &self.text[start..end];
            start = end;
            s
        })
    }
}

/// Whether a field selector is looked up in the whole page rather than in the row: one that
/// starts with `:root` (observed 2026-11-14, `cargo xtask corpus`: bjshare's
/// `:root td:contains('Categoria:') + td a` gave a row without that cell the first row's
/// category). **Probe**: `case` keys and `remove` starting with `:root`.
fn on_document(sel: &Sel) -> bool {
    sel.text.as_str().trim_start().starts_with(":root")
}

/// The first element a field's selector finds from `el`: `el` itself when it matches, else the
/// first match below it in document order (observed: `tr.r` from a row finds the row, and a
/// `case` key `td.c` matches the selected `td.c`). `:scope` is `el`.
fn select_first_inclusive(sel: &css::Selector, doc: &Document, el: NodeId) -> Option<NodeId> {
    if sel.matches(doc, el, el) { Some(el) } else { sel.select_first(doc, el) }
}

/// `after`: each row takes in the `after` rows that follow it (their children are moved to the
/// end of it, so `td:nth-child()` counts on), and those rows are no longer rows of their own
/// (observed). `rows` becomes the merged rows. A last row without enough rows after it is not
/// merged but left out, as a row that cannot be read: returned as its index among the merged
/// rows and why. Prowlarr fails the whole search on it ("Index was out of range",
/// `dredgrprobeafter` `odd`); a page of only such a row still fails, as one of only unreadable
/// rows does.
fn merge_rows(doc: &mut Document, rows: &mut Vec<NodeId>, after: usize) -> Option<(usize, String)> {
    let group = after + 1;
    let full = rows.len() / group;
    let left = rows.len() % group;
    let mut out = Vec::with_capacity(full);
    for group in rows.chunks_exact(group) {
        let head = group[0];
        for &next in &group[1..] {
            let kids: Vec<NodeId> = doc.children(next).collect();
            for k in kids {
                doc.append_child(head, k);
            }
        }
        out.push(head);
    }
    *rows = out;
    (left > 0)
        .then(|| (full, format!("rows.after is {after}, but the page ends with {left} of the torrent's {group} rows")))
}

/// For each row, the last element before it in document order that the `dateheaders` selector
/// matches (observed: a header in an earlier `tbody` dates the rows of the next). **Probe**: whether an ancestor of the row can be its header (here it cannot).
fn header_elements(doc: &Document, rows: &[NodeId], sel: &css::Selector) -> Vec<Option<NodeId>> {
    let mut out = vec![None; rows.len()];
    let mut pos: std::collections::HashMap<NodeId, usize> = rows.iter().enumerate().map(|(i, &r)| (r, i)).collect();
    let mut last: Option<NodeId> = None;
    for el in doc.descendants(DOCUMENT) {
        if let Some(i) = pos.remove(&el) {
            out[i] = last.filter(|&h| !is_ancestor(doc, h, el));
        }
        if sel.matches(doc, el, el) {
            last = Some(el);
        }
    }
    out
}

fn is_ancestor(doc: &Document, a: NodeId, mut b: NodeId) -> bool {
    while let Some(p) = doc.parent(b) {
        if p == a {
            return true;
        }
        b = p;
    }
    false
}

/// A search or grab in progress as the caller drives it: a definition's [`SearchRun`], or a
/// native tracker's run (`dredgr-native`), which speak the same steps: requests out,
/// answers in, one login at a time per indexer.
pub trait Run {
    /// The next thing the run needs ([`SearchRun::step`]).
    fn step(&mut self) -> Step;
    /// The answer to the request of the last [`Step::Request`] ([`SearchRun::feed`]).
    fn feed(&mut self, response: Response);
    /// Requests to send at the same time as the one the last [`Step::Request`] gave, taken
    /// right after that step: none by default. A driver sends them all at once and feeds every
    /// answer in order, the step's own first, before stepping again; a run asks this only of
    /// pages that do not depend on each other (TamilMV's topic pages) and bounds how many.
    fn alongside(&mut self) -> Vec<Request> {
        Vec::new()
    }
    /// The least time the site takes per request of a group sent together
    /// ([`Run::alongside`]): a driver sends the group at one turn of the host and keeps the host
    /// for this times the group's size, or for the host's own spacing when that is longer.
    fn alongside_spacing(&self) -> std::time::Duration {
        std::time::Duration::ZERO
    }
    /// Whether the next step is the first request of a login that another run of the same
    /// indexer may have done meanwhile ([`SearchRun::login_due`]).
    fn login_due(&self) -> bool;
    /// Whether a login is under way ([`SearchRun::logging_in`]).
    fn logging_in(&self) -> bool;
    /// Take the session another run logged in with instead of the login that is due
    /// ([`SearchRun::adopt_session`]).
    fn adopt_session(&mut self, session: Session);
    /// The session as it stands.
    fn session(&self) -> &Session;
    /// Whether the run has failed (it ends with the next step).
    fn failed(&self) -> bool;
    /// Whether a login the site answered 429 is the site's limit, backed off by its
    /// `Retry-After` as a search's 429 is. Native trackers: observed (AvistaZ, `c-login-429`);
    /// definitions: not recorded, so a failure as any other.
    fn login_429_is_limit(&self) -> bool {
        false
    }
}

impl Run for SearchRun<'_> {
    fn step(&mut self) -> Step {
        SearchRun::step(self)
    }
    fn feed(&mut self, response: Response) {
        SearchRun::feed(self, response);
    }
    fn login_due(&self) -> bool {
        SearchRun::login_due(self)
    }
    fn logging_in(&self) -> bool {
        SearchRun::logging_in(self)
    }
    fn adopt_session(&mut self, session: Session) {
        SearchRun::adopt_session(self, session);
    }
    fn session(&self) -> &Session {
        SearchRun::session(self)
    }
    fn failed(&self) -> bool {
        SearchRun::failed(self)
    }
}

/// Run a search to the end with a function that answers requests.
pub fn run_blocking(
    mut run: SearchRun<'_>,
    mut send: impl FnMut(&Request) -> Response,
) -> Result<Outcome, SearchError> {
    loop {
        match run.step() {
            Step::Request(req) => {
                let resp = send(&req);
                run.feed(resp);
            }
            Step::Done(outcome) => return outcome,
        }
    }
}

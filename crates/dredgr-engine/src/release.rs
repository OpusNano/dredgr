//! Releases: what a search returns, and how field text becomes typed values.
//!
//! The fields of a row arrive as text ([`crate::search`]); this module turns that text into
//! sizes, counts, dates, factors and ids. The format reference only says "units are handled
//! automatically" and "European numbering schemes are dealt with", so every parser here is this
//! module's reading and marked **Probe** (to be settled against Prowlarr with the probe
//! definitions in `rig/defs/`).

use std::borrow::Cow;

use crate::date::{self, Clock, Timestamp};

/// One result of a search.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Release {
    pub title: String,
    /// The site's own id for the release, when it gives one (a Torznab feed's `guid`); the feed
    /// writes it as the guid instead of the download link.
    pub guid: Option<String>,
    /// Absolute URL of the torrent file, if the definition gives one.
    pub download: Option<String>,
    pub magnet: Option<String>,
    pub infohash: Option<String>,
    /// Absolute URL of the details page.
    pub details: Option<String>,
    /// Standard and custom category ids, in the order they are reported.
    pub categories: Vec<u32>,
    pub size: Option<i64>,
    pub files: Option<u64>,
    pub grabs: Option<u64>,
    pub seeders: Option<u64>,
    pub leechers: Option<u64>,
    pub published: Timestamp,
    /// `None` when the definition has no such field: Prowlarr then writes no attribute
    /// (observed 2026-11-11), and the apps read the absence as 1.
    pub download_volume_factor: Option<f64>,
    pub upload_volume_factor: Option<f64>,
    pub minimum_ratio: Option<f64>,
    pub minimum_seed_time: Option<u64>,
    pub imdb: Option<u64>,
    pub tmdb: Option<u64>,
    pub tvdb: Option<u64>,
    pub tvrage: Option<u64>,
    pub tvmaze: Option<u64>,
    pub trakt: Option<u64>,
    pub douban: Option<u64>,
    pub poster: Option<String>,
    pub description: Option<String>,
    pub genre: Option<String>,
    pub year: Option<u32>,
    pub author: Option<String>,
    pub book_title: Option<String>,
    pub publisher: Option<String>,
    pub album: Option<String>,
    pub artist: Option<String>,
    pub label: Option<String>,
    pub track: Option<String>,
    /// Languages the site names, one per line (a Torznab feed's `language` attributes).
    pub languages: Option<String>,
    /// Subtitle languages the site names, one per line (a native tracker's, written as `subs`
    /// attributes).
    pub subs: Option<String>,
    /// Indexer flags the site states itself ([`tags`]); 0 when they are derived from the
    /// description and the factors, as for definitions. Without [`tags::STATED`] a native
    /// tracker's own flags ([`tags::GOLDEN`], [`tags::APPROVED`], [`tags::SCENE`]) are written
    /// around the derived ones.
    pub tags: u16,
}

/// Indexer flags a site states itself (Generic Torznab), written as `tag` attributes in
/// the order of these bits; [`STATED`] marks the set as given.
pub mod tags {
    pub const STATED: u16 = 0x80;
    pub const DOUBLE_UPLOAD: u16 = 1;
    pub const HALF_LEECH: u16 = 2;
    pub const FREELEECH: u16 = 4;
    pub const INTERNAL: u16 = 8;
    pub const SCENE: u16 = 16;
    /// Each flag with its tag text, in the order they are written.
    pub const NAMES: [(u16, &str); 5] = [(DOUBLE_UPLOAD, "doubleupload"), (HALF_LEECH, "halfleech"), (FREELEECH, "freeleech"), (INTERNAL, "internal"), (SCENE, "scene")];
    /// A native tracker's flags, set without [`STATED`] (PassThePopcorn's): written
    /// `golden`, `approved` before the tags derived from the factors and `scene` after them
    /// (observed, `native/ptp.json` `rows`: `golden,approved,freeleech,neutralleech`,
    /// `approved,halfleech,scene`).
    pub const GOLDEN: u16 = 32;
    pub const APPROVED: u16 = 64;
    /// A native tracker's exclusive flag (HDBits'): written `exclusive` after `internal`,
    /// before the tags derived from the factors (observed, `native/hdbits.json` `rows`:
    /// `internal,exclusive,halfleech`).
    pub const EXCLUSIVE: u16 = 0x100;
}

impl Release {
    /// Seeders plus leechers, the Torznab `peers` value. **Probe**: whether Prowlarr adds them.
    pub fn peers(&self) -> Option<u64> {
        match (self.seeders, self.leechers) {
            (None, None) => None,
            (s, l) => Some(s.unwrap_or(0) + l.unwrap_or(0)),
        }
    }
}

/// The releases of one search: their text in one buffer and their category ids in one
/// list, so a search makes a few allocations for all its releases instead of about five per
/// release, and the thread that writes the feed frees three blocks instead of hundreds that
/// another thread allocated. Read them through [`Releases::iter`]; [`Releases::to_vec`] gives
/// owned [`Release`] values.
///
/// A release is kept packed ([`Packed`], 40 bytes, and 8 in `slots` for each optional field it
/// has) rather than as a [`ReleaseValues`] (456 bytes, mostly empty options): a finished search's
/// releases are kept for the identical searches of the next 2 s, and with 200 indexers searched
/// at once those were most of the server's peak memory.
#[derive(Clone, Debug, Default)]
pub struct Releases {
    text: String,
    categories: Vec<u32>,
    items: Vec<Packed>,
    /// The values of the items' optional fields, each item's in field order.
    slots: Vec<u64>,
}

/// Optional fields a release usually has (links, size, counts, factors), for reserving a page's
/// slots at once.
const SLOTS_PER_RELEASE: usize = 12;

/// A release as [`Releases`] keeps it: what every release has, and which optional fields it has
/// (bit `i` of `present`: field `i` of [`Field`]), whose values are `slots[at..]` in that order.
#[derive(Clone, Copy, Debug)]
struct Packed {
    title: Span,
    categories: Span,
    published: Timestamp,
    present: u64,
    at: u32,
    tags: u16,
}

impl Packed {
    /// Where its values end in [`Releases::slots`].
    fn end(&self) -> usize {
        self.at as usize + self.present.count_ones() as usize
    }
}

/// A value of an optional field, as one slot of [`Releases::slots`].
trait Slot: Copy {
    fn to_slot(self) -> u64;
    fn from_slot(slot: u64) -> Self;
}

impl Slot for Span {
    fn to_slot(self) -> u64 {
        (u64::from(self.start) << 32) | u64::from(self.end)
    }
    fn from_slot(slot: u64) -> Span {
        Span { start: (slot >> 32) as u32, end: slot as u32 }
    }
}

impl Slot for u64 {
    fn to_slot(self) -> u64 {
        self
    }
    fn from_slot(slot: u64) -> u64 {
        slot
    }
}

impl Slot for i64 {
    fn to_slot(self) -> u64 {
        self as u64
    }
    fn from_slot(slot: u64) -> i64 {
        slot as i64
    }
}

impl Slot for u32 {
    fn to_slot(self) -> u64 {
        u64::from(self)
    }
    fn from_slot(slot: u64) -> u32 {
        slot as u32
    }
}

impl Slot for f64 {
    fn to_slot(self) -> u64 {
        self.to_bits()
    }
    fn from_slot(slot: u64) -> f64 {
        f64::from_bits(slot)
    }
}

/// The optional fields of [`ReleaseValues`], in the order of [`Packed::present`]'s bits: the
/// [`Field`] names, and packing and unpacking a release.
macro_rules! optional_fields {
    ($($name:ident),* $(,)?) => {
        #[allow(non_camel_case_types)]
        #[derive(Clone, Copy)]
        enum Field {
            $($name),*
        }

        const _: () = assert!([$(Field::$name),*].len() <= 64, "one bit of `Packed::present` per field");

        impl Releases {
            fn pack(&mut self, v: &ReleaseValues) -> Packed {
                let at = self.slots.len() as u32;
                let mut present = 0;
                $(
                    if let Some(x) = v.$name {
                        self.slots.push(x.to_slot());
                        present |= 1 << Field::$name as u32;
                    }
                )*
                Packed { title: v.title, categories: v.categories, published: v.published, present, at, tags: v.tags }
            }

            fn unpack(&self, p: &Packed) -> ReleaseValues {
                let mut v = ReleaseValues { title: p.title, categories: p.categories, published: p.published, tags: p.tags, ..ReleaseValues::default() };
                let mut slots = self.slots[p.at as usize..p.end()].iter();
                $(
                    if p.present & (1 << Field::$name as u32) != 0 {
                        v.$name = slots.next().map(|&x| Slot::from_slot(x));
                    }
                )*
                v
            }
        }
    };
}

optional_fields!(
    guid, languages, subs, download, magnet, infohash, details, poster, description, genre, author, book_title, publisher, album, artist, label, track,
    size, files, grabs, seeders, leechers, peers, download_volume_factor, upload_volume_factor, minimum_ratio, minimum_seed_time, imdb, tmdb, tvdb, tvrage, tvmaze,
    trakt, douban, year,
);

/// A piece of [`Releases`]' text or category list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    start: u32,
    end: u32,
}

/// A release inside [`Releases`]: its numbers, and where its text is. Read through
/// [`ReleaseRef`], which also gives the text.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReleaseValues {
    pub(crate) title: Span,
    pub(crate) guid: Option<Span>,
    pub(crate) languages: Option<Span>,
    pub(crate) subs: Option<Span>,
    pub(crate) download: Option<Span>,
    pub(crate) magnet: Option<Span>,
    pub(crate) infohash: Option<Span>,
    pub(crate) details: Option<Span>,
    pub(crate) poster: Option<Span>,
    pub(crate) description: Option<Span>,
    pub(crate) genre: Option<Span>,
    pub(crate) author: Option<Span>,
    pub(crate) book_title: Option<Span>,
    pub(crate) publisher: Option<Span>,
    pub(crate) album: Option<Span>,
    pub(crate) artist: Option<Span>,
    pub(crate) label: Option<Span>,
    pub(crate) track: Option<Span>,
    pub(crate) categories: Span,
    pub size: Option<i64>,
    pub files: Option<u64>,
    pub grabs: Option<u64>,
    pub seeders: Option<u64>,
    pub leechers: Option<u64>,
    /// The Torznab `peers` value: seeders plus leechers for definitions, as the site states it
    /// for Generic Torznab (which may give seeders without peers).
    pub peers: Option<u64>,
    pub published: Timestamp,
    pub download_volume_factor: Option<f64>,
    pub upload_volume_factor: Option<f64>,
    pub minimum_ratio: Option<f64>,
    pub minimum_seed_time: Option<u64>,
    pub imdb: Option<u64>,
    pub tmdb: Option<u64>,
    pub tvdb: Option<u64>,
    pub tvrage: Option<u64>,
    pub tvmaze: Option<u64>,
    pub trakt: Option<u64>,
    pub douban: Option<u64>,
    pub year: Option<u32>,
    /// As [`Release::tags`].
    pub tags: u16,
}

/// One release of a [`Releases`]: the numbers through `Deref`, the text through methods named as
/// [`Release`]'s fields.
#[derive(Clone, Copy)]
pub struct ReleaseRef<'a> {
    text: &'a str,
    categories: &'a [u32],
    values: ReleaseValues,
}

impl std::ops::Deref for ReleaseRef<'_> {
    type Target = ReleaseValues;
    fn deref(&self) -> &ReleaseValues {
        &self.values
    }
}

macro_rules! text_getters {
    ($($name:ident),*) => {
        $(
            pub fn $name(&self) -> Option<&'a str> {
                self.values.$name.map(|s| self.at(s))
            }
        )*
    };
}

impl<'a> ReleaseRef<'a> {
    fn at(&self, s: Span) -> &'a str {
        &self.text[s.start as usize..s.end as usize]
    }

    pub fn title(&self) -> &'a str {
        self.at(self.values.title)
    }

    text_getters!(guid, download, magnet, infohash, details, poster, description, genre, author, book_title, publisher, album, artist, label, track, languages, subs);

    /// Standard and custom category ids, in the order they are reported.
    pub fn categories(&self) -> &'a [u32] {
        &self.categories[self.values.categories.start as usize..self.values.categories.end as usize]
    }

    /// The Torznab `peers` value ([`ReleaseValues::peers`]).
    pub fn peers(&self) -> Option<u64> {
        self.values.peers
    }

    pub fn to_owned(&self) -> Release {
        let v = &self.values;
        let own = |s: Option<&str>| s.map(str::to_string);
        Release {
            title: self.title().to_string(),
            guid: own(self.guid()),
            download: own(self.download()),
            magnet: own(self.magnet()),
            infohash: own(self.infohash()),
            details: own(self.details()),
            categories: self.categories().to_vec(),
            size: v.size,
            files: v.files,
            grabs: v.grabs,
            seeders: v.seeders,
            leechers: v.leechers,
            published: v.published,
            download_volume_factor: v.download_volume_factor,
            upload_volume_factor: v.upload_volume_factor,
            minimum_ratio: v.minimum_ratio,
            minimum_seed_time: v.minimum_seed_time,
            imdb: v.imdb,
            tmdb: v.tmdb,
            tvdb: v.tvdb,
            tvrage: v.tvrage,
            tvmaze: v.tvmaze,
            trakt: v.trakt,
            douban: v.douban,
            poster: own(self.poster()),
            description: own(self.description()),
            genre: own(self.genre()),
            year: v.year,
            author: own(self.author()),
            book_title: own(self.book_title()),
            publisher: own(self.publisher()),
            album: own(self.album()),
            artist: own(self.artist()),
            label: own(self.label()),
            track: own(self.track()),
            languages: own(self.languages()),
            subs: own(self.subs()),
            tags: v.tags,
        }
    }
}

/// Equal when the releases read the same, wherever their text lies in the buffer.
impl PartialEq for Releases {
    fn eq(&self, other: &Releases) -> bool {
        self.len() == other.len() && self.to_vec() == other.to_vec()
    }
}

/// Where [`Releases`] stood before a release was started, to take it back.
#[derive(Clone, Copy)]
pub struct Mark {
    text: usize,
    categories: usize,
}

impl Releases {
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn get(&self, i: usize) -> Option<ReleaseRef<'_>> {
        self.items.get(i).map(|p| ReleaseRef { text: &self.text, categories: &self.categories, values: self.unpack(p) })
    }

    pub fn first(&self) -> Option<ReleaseRef<'_>> {
        self.get(0)
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = ReleaseRef<'_>> + '_ {
        self.items.iter().map(|p| ReleaseRef { text: &self.text, categories: &self.categories, values: self.unpack(p) })
    }

    /// Owned copies, for tests and callers that keep releases apart from the search.
    pub fn to_vec(&self) -> Vec<Release> {
        self.iter().map(|r| r.to_owned()).collect()
    }

    /// Give back the room reserved and not used (a page's text is reserved at a guess and grows
    /// by doubling), for releases that are kept a while.
    pub fn shrink_to_fit(&mut self) {
        self.text.shrink_to_fit();
        self.categories.shrink_to_fit();
        self.items.shrink_to_fit();
        self.slots.shrink_to_fit();
    }

    /// Keep the first `n` releases.
    pub fn truncate(&mut self, n: usize) {
        if let Some(p) = self.items.get(n) {
            self.slots.truncate(p.at as usize);
        }
        self.items.truncate(n);
    }

    /// Keep only the releases whose title `keep` accepts (their text stays in the buffer).
    pub fn retain_by_title(&mut self, mut keep: impl FnMut(&str) -> bool) {
        self.retain(|r, p| keep(r.at(p.title)));
    }

    /// Keep only the releases published at `oldest` or later ([`crate::search::Query::oldest`]).
    pub fn retain_since(&mut self, oldest: Timestamp) {
        self.retain(|_, p| p.published.0 >= oldest.0);
    }

    /// Keep only the releases within the sizes a search asked for (`minsize`, `maxsize`, in
    /// bytes); one whose size is not known is kept.
    pub fn retain_sizes(&mut self, min: Option<u64>, max: Option<u64>) {
        self.retain(|r, p| r.field::<i64>(p, Field::size).is_none_or(|s| min.is_none_or(|m| s >= 0 && s as u64 >= m) && max.is_none_or(|m| s < 0 || s as u64 <= m)));
    }

    /// Keep the releases `keep` accepts, in order, their slots moved down with them.
    fn retain(&mut self, mut keep: impl FnMut(&Releases, &Packed) -> bool) {
        let mut kept = 0;
        for i in 0..self.items.len() {
            let p = self.items[i];
            if keep(self, &p) {
                self.keep_at(kept, p);
                kept += 1;
            }
        }
        self.truncate_kept(kept);
    }

    /// Put `p` at `kept` (at or before its own place, every release before it settled), its slots
    /// after the slots of the release before.
    fn keep_at(&mut self, kept: usize, p: Packed) {
        let to = kept.checked_sub(1).map_or(0, |k| self.items[k].end());
        self.slots.copy_within(p.at as usize..p.end(), to);
        self.items[kept] = Packed { at: to as u32, ..p };
    }

    /// Drop the releases from `kept` on after [`Releases::keep_at`] settled the ones before.
    fn truncate_kept(&mut self, kept: usize) {
        self.items.truncate(kept);
        self.slots.truncate(self.items.last().map_or(0, Packed::end));
    }

    fn at(&self, s: Span) -> &str {
        &self.text[s.start as usize..s.end as usize]
    }

    /// One optional field of a packed release, without unpacking the others.
    fn field<T: Slot>(&self, p: &Packed, f: Field) -> Option<T> {
        let bit = 1u64 << f as u32;
        (p.present & bit != 0).then(|| T::from_slot(self.slots[p.at as usize + (p.present & (bit - 1)).count_ones() as usize]))
    }

    /// Keep only the first release of each guid (the site's own, else the download link, else
    /// the magnet, else the details link, as the feed writes it); releases with none of them are all kept. Their text
    /// stays in the buffer.
    ///
    /// It runs on every search, so it allocates nothing for a page of up to 256 releases: an
    /// open-addressing table on the stack holds the kept ones, found by a word-at-a-time hash of
    /// the guid, and the releases are compacted in place.
    pub fn dedup_by_guid(&mut self) {
        let n = self.items.len();
        if n < 2 {
            return;
        }
        fn guid<'r>(r: &'r Releases, p: &Packed) -> Option<&'r str> {
            let span = |f| r.field::<Span>(p, f);
            span(Field::guid).or_else(|| span(Field::download)).or_else(|| span(Field::magnet)).or_else(|| span(Field::details)).map(|s| r.at(s))
        }
        // Slots hold 1 + the position of a kept release, 0 when empty; at most half full.
        const ON_STACK: usize = 512;
        let size = (2 * n).next_power_of_two();
        let mut stack = [0u32; ON_STACK];
        let mut heap = Vec::new();
        let table: &mut [u32] = if size <= ON_STACK {
            &mut stack[..size]
        } else {
            heap.resize(size, 0);
            &mut heap
        };
        let mask = size - 1;
        let mut kept = 0usize;
        for i in 0..n {
            let p = self.items[i];
            let keep = match guid(self, &p) {
                None => true,
                Some(g) => {
                    let mut slot = guid_hash(g) as usize & mask;
                    loop {
                        match table[slot] {
                            0 => {
                                table[slot] = kept as u32 + 1;
                                break true;
                            }
                            e if guid(self, &self.items[e as usize - 1]) == Some(g) => break false,
                            _ => slot = (slot + 1) & mask,
                        }
                    }
                }
            };
            // Moved only once one before it was dropped.
            if keep {
                if kept != i {
                    self.keep_at(kept, p);
                }
                kept += 1;
            }
        }
        self.truncate_kept(kept);
    }

    /// Room for `n` more releases, with a guess at their text.
    pub fn reserve(&mut self, n: usize, text_per_release: usize) {
        self.items.reserve(n);
        self.slots.reserve(n * SLOTS_PER_RELEASE);
        self.text.reserve(n * text_per_release);
        self.categories.reserve(n);
    }

    /// Add an owned release (tests, and callers that build releases themselves).
    pub fn push(&mut self, r: &Release) {
        self.push_with_peers(r, r.peers());
    }

    /// [`Releases::push`] with the Torznab `peers` value as the site gives it, where it is not
    /// seeders plus leechers (a native tracker that has none when either count is missing).
    pub fn push_with_peers(&mut self, r: &Release, peers: Option<u64>) {
        let mark = self.mark();
        let opt = |me: &mut Releases, s: &Option<String>| s.as_deref().map(|v| me.push_text(v));
        let mut v = ReleaseValues {
            title: self.push_text(&r.title),
            guid: opt(self, &r.guid),
            languages: opt(self, &r.languages),
            subs: opt(self, &r.subs),
            download: opt(self, &r.download),
            magnet: opt(self, &r.magnet),
            infohash: opt(self, &r.infohash),
            details: opt(self, &r.details),
            poster: opt(self, &r.poster),
            description: opt(self, &r.description),
            genre: opt(self, &r.genre),
            author: opt(self, &r.author),
            book_title: opt(self, &r.book_title),
            publisher: opt(self, &r.publisher),
            album: opt(self, &r.album),
            artist: opt(self, &r.artist),
            label: opt(self, &r.label),
            track: opt(self, &r.track),
            categories: Span::default(),
            size: r.size,
            files: r.files,
            grabs: r.grabs,
            seeders: r.seeders,
            leechers: r.leechers,
            peers,
            published: r.published,
            download_volume_factor: r.download_volume_factor,
            upload_volume_factor: r.upload_volume_factor,
            minimum_ratio: r.minimum_ratio,
            minimum_seed_time: r.minimum_seed_time,
            imdb: r.imdb,
            tmdb: r.tmdb,
            tvdb: r.tvdb,
            tvrage: r.tvrage,
            tvmaze: r.tvmaze,
            trakt: r.trakt,
            douban: r.douban,
            year: r.year,
            tags: r.tags,
        };
        self.categories.extend_from_slice(&r.categories);
        v.categories = self.categories_since(mark);
        self.push_values(v);
    }

    pub(crate) fn mark(&self) -> Mark {
        Mark { text: self.text.len(), categories: self.categories.len() }
    }

    /// Forget what was added since `mark` (a release that is not kept).
    pub(crate) fn rollback(&mut self, mark: Mark) {
        self.text.truncate(mark.text);
        self.categories.truncate(mark.categories);
    }

    pub(crate) fn push_text(&mut self, s: &str) -> Span {
        let start = self.text.len();
        self.text.push_str(s);
        Span { start: start as u32, end: self.text.len() as u32 }
    }

    /// The buffer to write a piece of text into in place; [`Releases::span_from`] then names it.
    pub(crate) fn text_mut(&mut self) -> &mut String {
        &mut self.text
    }

    pub(crate) fn span_from(&self, start: usize) -> Span {
        Span { start: start as u32, end: self.text.len() as u32 }
    }

    /// The category list, to append a release's ids to.
    pub(crate) fn categories_mut(&mut self) -> &mut Vec<u32> {
        &mut self.categories
    }

    pub(crate) fn categories_since(&self, mark: Mark) -> Span {
        Span { start: mark.categories as u32, end: self.categories.len() as u32 }
    }

    pub(crate) fn categories_at(&self, s: Span) -> &[u32] {
        &self.categories[s.start as usize..s.end as usize]
    }

    pub(crate) fn push_values(&mut self, v: ReleaseValues) {
        let p = self.pack(&v);
        self.items.push(p);
    }
}

impl ReleaseValues {
    pub(crate) fn new(title: Span) -> ReleaseValues {
        ReleaseValues { title, ..ReleaseValues::default() }
    }
}

/// Why a size, count or factor text fails its field (and with it the search, as in Prowlarr).
pub type NumberError = &'static str;

const FOREIGN_DIGIT: NumberError = "a digit other than 0 to 9";
const NO_DIGIT: NumberError = "separators without a digit";

/// Read a decimal number the way Prowlarr reads sizes and factors (observed with the rig's value
/// probes): every digit and every `.` and `,` of the text is kept, wherever it stands, and
/// everything else is dropped, signs included. The last separator kept is the decimal point and
/// the other separators are dropped: `1.024,5` and `1,024.5` are 1024.5, `1,024` is 1.024,
/// `1.234.567` is 1234.567, `1E-05` is 105, `0.5 (50%)` is 0.55, `-0.5` is 0.5, `.5` is 0.5 and
/// `0.5.` is 5.
///
/// `Ok(None)` when nothing is kept (`free`, the empty text). It fails, as Prowlarr's field does,
/// when only separators are kept (`x.y`) or the text holds a decimal digit other than 0 to 9
/// (`٥`, `５`: .NET keeps them as digits and then cannot read the number).
pub fn parse_decimal(text: &str) -> Result<Option<f64>, NumberError> {
    // First pass: is there a digit, and where is the last separator.
    let (mut digits, mut last_sep, mut non_ascii) = (0usize, None, false);
    for (i, b) in text.bytes().enumerate() {
        match b {
            b'0'..=b'9' => digits += 1,
            b'.' | b',' => last_sep = Some(i),
            0x80.. => non_ascii = true,
            _ => {}
        }
    }
    if non_ascii && text.chars().any(is_foreign_digit) {
        return Err(FOREIGN_DIGIT);
    }
    if digits == 0 {
        return if last_sep.is_some() { Err(NO_DIGIT) } else { Ok(None) };
    }
    // Second pass: the digits, with the decimal point where the last separator was. Bytes, not
    // chars: no byte of a multi-byte character is an ASCII digit or separator. On the stack; a
    // longer number (never seen in a field) is collected in a string.
    const MAX: usize = 96;
    let mut buf = [0u8; MAX];
    let mut long = String::new();
    let len = digits + usize::from(last_sep.is_some());
    let mut n = 0;
    for (i, b) in text.bytes().enumerate() {
        let b = if b.is_ascii_digit() {
            b
        } else if Some(i) == last_sep {
            b'.'
        } else {
            continue;
        };
        if len <= MAX {
            buf[n] = b;
            n += 1;
        } else {
            long.push(char::from(b));
        }
    }
    let kept = if len <= MAX { std::str::from_utf8(&buf[..n]).expect("ASCII") } else { &long };
    let v: f64 = kept.parse().expect("digits with at most one point");
    Ok(Some(v))
}

/// A decimal digit (Unicode `Nd`) other than 0 to 9 that .NET's `char.IsDigit` sees: only those
/// in the Basic Multilingual Plane, as .NET looks at UTF-16 units one at a time.
fn is_foreign_digit(c: char) -> bool {
    let c = u32::from(c);
    c > 0x7F && c <= 0xFFFF && FOREIGN_DIGITS.iter().any(|&zero| (u32::from(zero)..u32::from(zero) + 10).contains(&c))
}

/// The zero of every run of ten `Nd` digits in the Basic Multilingual Plane after ASCII's
/// (checked against the regex engine's Unicode data, which `\d` reads, by a test).
const FOREIGN_DIGITS: [u16; 36] = [
    0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6, 0x0D66, 0x0DE6, 0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090,
    0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80, 0x1A90, 0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0, 0xFF10,
];

/// A size such as `1.5 GB`, `700MiB`, `1,024.4 MB` or a plain byte count, in bytes, read the way
/// Prowlarr reads it (observed). The number is [`parse_decimal`] of the whole text. The
/// unit is found anywhere in the text, ignoring case, as `kb` or `kib` (1024), else `mb` or `mib`,
/// else `gb` or `gib`, else `tb` or `tib`; so `1 GB 512 MB` is 1512 MB, `5 numbers` is 5 MB and
/// `GB 5` is 5 GB, while `5 G`, `5 PB` and `5 gigabytes` are 5 bytes. The bytes are truncated;
/// beyond the 64-bit range they are -9223372036854775808, as Prowlarr writes them. Text without a
/// digit, and the empty text, is 0.
/// **Probe**: case folding beyond ASCII (the Kelvin sign).
pub fn parse_size(text: &str) -> Result<i64, NumberError> {
    let Some(value) = parse_decimal(text)? else { return Ok(0) };
    // One pass over the `b`s: the family of the unit that ends there (`kb`, `kib`, ...); the
    // smallest family found anywhere wins, as K is looked for before M, M before G, G before T.
    let t = text.as_bytes();
    let family = |c: u8| match c.to_ascii_lowercase() {
        b'k' => 1,
        b'm' => 2,
        b'g' => 3,
        b't' => 4,
        _ => 5,
    };
    let mut power = 5;
    for i in 1..t.len() {
        if t[i].eq_ignore_ascii_case(&b'b') {
            let mut f = family(t[i - 1]);
            if f == 5 && i >= 2 && t[i - 1].eq_ignore_ascii_case(&b'i') {
                f = family(t[i - 2]);
            }
            power = power.min(f);
        }
    }
    let power = if power == 5 { 0 } else { power };
    let bytes = value * 1024f64.powi(power);
    // .NET's conversion on x86-64: anything at or beyond 2^63 (and infinity) becomes the
    // smallest long. The value is never negative.
    Ok(if bytes < 9_223_372_036_854_775_808.0 { bytes as i64 } else { i64::MIN })
}

/// A count (seeders, leechers, grabs, files, minimum seed time): the digits of the text,
/// everything else dropped, so `1,234` and `1.234` are 1234, `3.0` is 30, `-5` is 5, and text
/// without digits is 0. It fails, as Prowlarr's field does, beyond 2147483647 (a 32-bit count)
/// and on a decimal digit other than 0 to 9 (all observed).
/// **Probe**: the 32-bit limit for fields other than seeders.
pub fn parse_count(text: &str) -> Result<u64, NumberError> {
    // Bytes, not chars: no byte of a multi-byte character is an ASCII digit.
    let mut v: u64 = 0;
    let mut non_ascii = false;
    // A `,` or `.` before the first digit, other characters left out, makes the text no number
    // (observed 2026-11-14, value probe `countstr`: `,3`, `.3`, `a, b 3` failed the search while
    // `3,`, `1,,2` and `3 ,4` read 3, 12 and 34).
    let mut digits = false;
    for b in text.bytes() {
        if !digits && (b == b',' || b == b'.') {
            return Err(SEPARATOR_FIRST);
        }
        if b.is_ascii_digit() {
            digits = true;
            v = v * 10 + u64::from(b - b'0');
            if v > i32::MAX as u64 {
                return Err("a count beyond 2147483647");
            }
        } else if b >= 0x80 {
            non_ascii = true;
        }
    }
    if non_ascii && text.chars().any(is_foreign_digit) {
        return Err(FOREIGN_DIGIT);
    }
    Ok(v)
}

/// Leechers as Prowlarr reads them: as [`parse_count`], with the same cap as seeders (observed
/// 2026-11-14, `cargo xtask compare`, `dredgrprobepeers`: 6000000 and 5000000 leechers read 0,
/// 4999999 is kept), and text that is no number reads 0 instead of failing the search
/// (observed, `cargo xtask corpus`, L3: pixelcove's leechers `A generated description, row 3`
/// gave peers equal to the seeders, where such seeders fail the search). **Probe**: whether
/// such leechers are 0 or absent (the feed shows only peers); grabs and files.
pub fn parse_leechers(text: &str) -> u64 {
    parse_count(text).map_or(0, |n| if n >= SEEDERS_CAP { 0 } else { n })
}

const SEPARATOR_FIRST: NumberError = "a separator before the first digit";

/// Seeders and leechers at or above this read as 0 in Prowlarr (observed: 4999999 is kept,
/// 5000000 and 2147483647 give 0, and `peers` is then the other alone; seeders observed first,
/// `dredgrprobepeers` in 2026-11 for leechers).
pub const SEEDERS_CAP: u64 = 5_000_000;

/// A factor such as `0.5`, `0,5` or `1`, read as [`parse_decimal`]: text without a digit is 0
/// (observed: `free` and the empty text give a download factor of 0).
pub fn parse_factor(text: &str) -> Result<f64, NumberError> {
    Ok(parse_decimal(text)?.unwrap_or(0.0))
}

/// The `date` field, read the way Prowlarr reads it (observed 2026-11-11, `verify/golden/`):
///
/// - empty text fails (and with it the search);
/// - all digits are Unix seconds, failing beyond the year 9999 (so milliseconds fail);
/// - `now`; `today`, `yesterday` and `tomorrow` are midnight, local time;
/// - text with `ago` is a time-ago text;
/// - anything else goes through the general reader, where `Z`, `GMT` and `UTC` are ignored (the
///   time is read as local time) while a numeric offset such as `+02:00` is honoured.
///
/// **Probe**: `tomorrow`, and every form not in the probe table.
pub fn parse_date(text: &str, clock: &Clock<'_>) -> Result<Timestamp, date::DateError> {
    let t = text.trim();
    let fail = || date::DateError(format!("DateTime parsing failed for `{text}`"));
    if t.is_empty() {
        return Err(fail());
    }
    if t.bytes().all(|b| b.is_ascii_digit()) {
        const YEAR_10000: i64 = 253_402_300_800;
        return t.parse::<i64>().ok().filter(|&s| s < YEAR_10000).map(Timestamp).ok_or_else(fail);
    }
    // `today`, `yesterday` and `tomorrow` count from the UTC date of now, and the day is read
    // in local wall-clock time: at midnight, or at the time of day that follows the word
    // (`yesterday 10:00`, `today at 23:30`). Observed at 00:23 local time (+0100), while the UTC
    // date was still the day before: `today` was the UTC date at 00:00 +0100.
    // ASCII case folding gives what full lower-casing gave: the only non-ASCII characters whose
    // lower case holds an ASCII letter are the Kelvin sign (`k`) and `İ` (`i`), and none of
    // these words holds a `k` or an `i`.
    let utc_today = clock.now.0.div_euclid(86_400);
    for (word, shift) in [("today", 0), ("yesterday", -1), ("tomorrow", 1)] {
        if !t.get(..word.len()).is_some_and(|head| head.eq_ignore_ascii_case(word)) {
            continue;
        }
        let rest = &t[word.len()..];
        let time = if rest.starts_with(char::is_whitespace) {
            let rest = rest.trim_start();
            // **Probe**: other words between the day and the time (`yesterday, 10:00`).
            let rest = match rest.get(..3) {
                Some(at) if at.eq_ignore_ascii_case("at ") => &rest[3..],
                _ => rest,
            };
            // A zone after the time (observed 2026-11-14, `cargo xtask compare`,
            // `dredgrprobefilter`: `Today 13:30:04+01:00`, `Yesterday 22:30 +01:00`, as
            // Bittorrentfiles writes them). **Probe**: an offset other than the local one
            // (assumed honoured, as `fuzzytime` does).
            date::time_and_offset(rest)
        } else if rest.is_empty() {
            Some((0, None))
        } else {
            None
        };
        match time {
            Some((time, Some(offset))) => return Ok(Timestamp((utc_today + shift) * 86_400 + time - offset)),
            Some((time, None)) => return Ok(Timestamp(clock.local_to_utc((utc_today + shift) * 86_400 + time))),
            None => {}
        }
    }
    // `just now` too (observed, `dredgrprobefilter` row 62); a text with `ago` is read by
    // Prowlarr's time-ago reader (rows 51 to 63: `an hour ago` is now, `1.5 months ago` 45 days),
    // one without fails (`3 days`, `3 hours`, `sometime`: the search fails).
    if t.eq_ignore_ascii_case("now") || t.eq_ignore_ascii_case("just now") {
        return Ok(clock.now);
    }
    if t.as_bytes().windows(3).any(|w| w.eq_ignore_ascii_case(b"ago")) {
        return date::timeago(t, clock).map_err(|_| fail());
    }
    // What the date filters leave, read directly; the general reader agrees on it.
    if let Some(ts) = date::parse_local_form(t, clock) {
        return Ok(ts);
    }
    date::parse_loose_local(t, clock).map_err(|_| fail())
}

/// An id from a value or a link: for IMDb the digits after `tt`, otherwise the first run of
/// digits (`https://www.themoviedb.org/movie/603-the-matrix` is 603). **Probe**: the rule for
/// links that hold several numbers.
pub fn parse_id(text: &str, imdb: bool) -> Option<u64> {
    let t = text.trim();
    let start = if imdb { t.find("tt").map(|i| i + 2).filter(|&i| t[i..].starts_with(|c: char| c.is_ascii_digit())) } else { None };
    let from = match start {
        Some(i) => &t[i..],
        None => &t[t.find(|c: char| c.is_ascii_digit())?..],
    };
    let digits = &from[..from.bytes().position(|b| !b.is_ascii_digit()).unwrap_or(from.len())];
    digits.parse().ok().filter(|&v| v > 0)
}

/// A genre as Prowlarr keeps it (observed): split at `,`, `|`, `/`, `;`, `.` and spaces,
/// empty pieces dropped, each piece's `_` made a space, a piece equal to an earlier one dropped
/// (case counts), joined with `, `. Tabs and line breaks are not separators.
pub fn push_genre(raw: &str, out: &mut String) {
    // Bytes, not chars: every separator and `_` is ASCII, so the pieces end on character
    // boundaries (2,400 instructions a genre with the `char` pattern split).
    let is_sep = |c: u8| matches!(c, b',' | b'|' | b'/' | b';' | b'.' | b' ');
    let b = raw.as_bytes();
    let start = out.len();
    let mut i = 0;
    while i < b.len() {
        if is_sep(b[i]) {
            i += 1;
            continue;
        }
        let from_raw = i;
        while i < b.len() && !is_sep(b[i]) {
            i += 1;
        }
        let piece = &raw[from_raw..i];
        let at = out.len();
        if at > start {
            out.push_str(", ");
        }
        let from = out.len();
        if piece.as_bytes().contains(&b'_') {
            for (k, part) in piece.split('_').enumerate() {
                if k > 0 {
                    out.push(' ');
                }
                out.push_str(part);
            }
        } else {
            out.push_str(piece);
        }
        // The pieces written so far are what lies between the `, ` (a piece holds no comma).
        let (before, new) = out.split_at(from);
        if at > start && before[start..at].split(", ").any(|p| p == new) {
            out.truncate(at);
        }
    }
}

/// A BitTorrent v1 info hash as Prowlarr accepts it: 40 hexadecimal digits, any case (observed:
/// a base32 hash, a short one and one with other letters each failed the whole search).
pub fn is_info_hash(hash: &str) -> bool {
    // Without early exits, so the 40 checks run side by side (one per row of most searches:
    // the short-circuiting form cost 840 instructions a row).
    let b = hash.as_bytes();
    b.len() == 40 && b.iter().fold(true, |ok, &c| ok & ((c.wrapping_sub(b'0') < 10) | ((c | 0x20).wrapping_sub(b'a') < 6)))
}

/// The trackers Prowlarr 2.7.0 puts on the magnet link it makes from an info hash, in its order
/// and as it encodes them (observed).
const MAGNET_TRACKERS: &str = concat!(
    "&tr=http%3a%2f%2ftracker.opentrackr.org%3a1337%2fannounce",
    "&tr=udp%3a%2f%2ftracker.auctor.tv%3a6969%2fannounce",
    "&tr=udp%3a%2f%2fopentracker.i2p.rocks%3a6969%2fannounce",
    "&tr=https%3a%2f%2fopentracker.i2p.rocks%3a443%2fannounce",
    "&tr=udp%3a%2f%2fopen.demonii.com%3a1337%2fannounce",
    "&tr=udp%3a%2f%2ftracker.openbittorrent.com%3a6969%2fannounce",
    "&tr=http%3a%2f%2ftracker.openbittorrent.com%3a80%2fannounce",
    "&tr=udp%3a%2f%2fopen.stealth.si%3a80%2fannounce",
    "&tr=udp%3a%2f%2ftracker.torrent.eu.org%3a451%2fannounce",
    "&tr=udp%3a%2f%2ftracker.moeking.me%3a6969%2fannounce",
    "&tr=udp%3a%2f%2fexplodie.org%3a6969%2fannounce",
    "&tr=udp%3a%2f%2fexodus.desync.com%3a6969%2fannounce",
    "&tr=udp%3a%2f%2fuploads.gamecoast.net%3a6969%2fannounce",
    "&tr=udp%3a%2f%2ftracker1.bt.moack.co.kr%3a80%2fannounce",
    "&tr=udp%3a%2f%2ftracker.tiny-vps.com%3a6969%2fannounce",
    "&tr=udp%3a%2f%2ftracker.theoks.net%3a6969%2fannounce",
    "&tr=udp%3a%2f%2ftracker.skyts.net%3a6969%2fannounce",
    "&tr=udp%3a%2f%2ftracker-udp.gbitt.info%3a80%2fannounce",
    "&tr=udp%3a%2f%2fopen.tracker.ink%3a6969%2fannounce",
    "&tr=udp%3a%2f%2fmovies.zsw.ca%3a6969%2fannounce",
);

/// The magnet link Prowlarr makes for a release with an info hash and no link of its own
/// (observed, thepiratebay's API): the hash in upper case, the title form-encoded with
/// lower-case escapes and spaces as `%20` (`!*()-._` and ASCII letters and digits kept), then
/// its trackers. `hash` must pass [`is_info_hash`].
pub fn push_magnet(hash: &str, title: &str, out: &mut String) {
    out.push_str("magnet:?xt=urn:btih:");
    out.extend(hash.chars().map(|c| c.to_ascii_uppercase()));
    out.push_str("&dn=");
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for &b in title.as_bytes() {
        if b.is_ascii_alphanumeric() || b"!*()-._".contains(&b) {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[usize::from(b >> 4)] as char);
            out.push(HEX[usize::from(b & 15)] as char);
        }
    }
    out.push_str(MAGNET_TRACKERS);
}

/// A hash of a guid for [`Releases::dedup_by_guid`]: eight bytes at a time, multiplied and
/// rotated (guids of one page share long prefixes, so every word counts). The last word goes
/// through a folded multiply (the product's halves joined), so each of its bits reaches the low
/// bits the table keeps: a plain product carries a byte's change only upward, so links whose id
/// ends high in the last word (`https://tracker.example/torrent/100042`) shared a few slots and
/// a 100-row page's dedup took 2.75 instead of 0.98 us.
fn guid_hash(s: &str) -> u64 {
    const K: u64 = 0x9E37_79B9_7F4A_7C15;
    let b = s.as_bytes();
    let mut h = b.len() as u64;
    let (words, rest) = b.as_chunks::<8>();
    for w in words {
        h = (h ^ u64::from_le_bytes(*w)).wrapping_mul(K).rotate_left(29);
    }
    let mut last = [0u8; 8];
    last[..rest.len()].copy_from_slice(rest);
    let m = u128::from(h ^ u64::from_le_bytes(last)) * u128::from(K);
    m as u64 ^ (m >> 64) as u64
}

/// The info hash Prowlarr takes from a magnet link (observed 2026-11-14, `cargo xtask compare`,
/// `dredgrprobemagnet`): the link must start with `magnet:?` (`magnet` in any case); the value of
/// its first `xt` parameter (the name in any case, `xt.1` is another name), without a `#`
/// fragment, decoded, after its last `:` (`urn:btih:H`, `urn:sha1:H` and `urn:btmh:H` give `H`,
/// `xt=1001` gives `1001`, `urn:btih:` gives an empty hash). **Probe**: `+` in the value; a value
/// with more colons (assumed: after the last).
pub fn magnet_infohash(magnet: &str) -> Option<String> {
    magnet_infohash_str(magnet).map(Cow::into_owned)
}

/// [`magnet_infohash`], borrowed from the link when nothing needs decoding.
pub fn magnet_infohash_str(magnet: &str) -> Option<Cow<'_, str>> {
    let scheme = magnet.get(..8).filter(|s| s.eq_ignore_ascii_case("magnet:?"))?;
    let query = &magnet[scheme.len()..];
    let query = &query[..query.find('#').unwrap_or(query.len())];
    let value = query.split('&').find_map(|p| {
        let (name, value) = p.split_once('=')?;
        name.eq_ignore_ascii_case("xt").then_some(value)
    })?;
    let value = crate::filter::url_decode(value);
    Some(match value {
        Cow::Borrowed(v) => Cow::Borrowed(v.rsplit(':').next().unwrap_or(v)),
        Cow::Owned(v) => Cow::Owned(v.rsplit(':').next().unwrap_or(&v).to_string()),
    })
}

/// Resolve a link from a page against the address it came from (RFC 3986 reference resolution,
/// without dot-segment removal in the base). **Probe**: Prowlarr resolves against the configured
/// site link, not the response's final URL (assumed).
pub fn resolve_url(base: &str, link: &str) -> String {
    UrlBase::new(base).resolve(link)
}

/// A base address taken apart once, for resolving every link of a page against it
/// ([`resolve_url`] for each link would split the same address again).
pub struct UrlBase<'a> {
    base: &'a str,
    /// Scheme, authority, everything after the authority, its path, and the path's directory
    /// (up to its last `/`); `None` for a base without `://`.
    parts: Option<(&'a str, &'a str, &'a str, &'a str, &'a str)>,
    /// `scheme://authority` of the base when [`UrlBase::resolve_link_into`] would write it as it
    /// stands (lower case, no user, no default or empty port): a link that starts with it and a
    /// `/` needs no check of its own authority (most links are the site link and a path).
    plain_origin: Option<&'a str>,
}

impl<'a> UrlBase<'a> {
    pub fn new(base: &'a str) -> UrlBase<'a> {
        // The first `://`, found from its colons (a substring searcher costs more to set up
        // than this whole scan).
        let sep = base.match_indices(':').map(|(i, _)| i).find(|&i| base[i + 1..].starts_with("//"));
        let parts = sep.map(|i| (&base[..i], &base[i + 3..])).map(|(scheme, rest)| {
            let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            let path_and_more = &rest[authority_end..];
            let base_path = &path_and_more[..path_and_more.find(['?', '#']).unwrap_or(path_and_more.len())];
            let dir = match base_path.rfind('/') {
                Some(i) => &base_path[..=i],
                None => "/",
            };
            (scheme, &rest[..authority_end], path_and_more, base_path, dir)
        });
        let plain_origin = parts.and_then(|(scheme, authority, ..)| {
            (scheme.len() > 1 && plain_authority(scheme, authority)).then(|| &base[..scheme.len() + 3 + authority.len()])
        });
        UrlBase { base, parts, plain_origin }
    }

    /// [`resolve_url`] against this base.
    pub fn resolve(&self, link: &str) -> String {
        let mut out = String::with_capacity(self.base.len() + link.len() + 4);
        self.resolve_into(link, &mut out);
        out
    }

    /// A release's link (download, details, comments, poster) resolved as Prowlarr resolves it
    /// with .NET's `Uri`, appended to `out`. Returns where, in what was appended, the part to
    /// encode as a request address begins (after the host, which keeps letters outside ASCII), or
    /// `None`, with nothing appended, for a link Prowlarr refuses: the release then has no such
    /// link. All observed 2026-11-14, `cargo xtask compare`, `dredgrprobelinks`:
    /// - a link in the base's own scheme (any case) without `//` is relative (`http:/a.jpg` is
    ///   `/a.jpg`, `HTTP:a.jpg` is `a.jpg`, against an `http` page); `\` in a relative link reads
    ///   as `/` (`\a.jpg` is `/a.jpg`);
    /// - `http`, `https` and `ftp` links in another scheme need `//` (`https:/a.jpg`,
    ///   `https:http://...` and `ftp:a.jpg` against an `http` page were refused);
    /// - after `//`: an `http`, `https` or `ftp` host must not be empty (`http://`, `http:///a`);
    ///   a host holds letters (any script), digits, `-`, `.` and `_` only (`img!`, `img%20x`, a
    ///   space were refused; `[...]` holds an IPv6 address), and ends at `/`, `?` or `#` (a `\`
    ///   there was refused); a port is digits up to 65535 (`:99999` was refused), an empty one
    ///   or the scheme's default (`:80` for `http`, `:443` for `https`) is left out; the scheme
    ///   is written in lower case, the host too when it holds a capital in ASCII
    ///   (`ws://IMG.invalid` too), an empty path becomes `/`
    ///   (`http://h?x=1` gave `http://h/?x=1`), and `.` and `..` segments are removed;
    /// - a one-letter scheme is a drive letter: `c:\a.jpg` is `file:///c:/a.jpg`, `x:y` is refused;
    /// - other schemes are kept as written (`javascript:void(0)`, `mailto:...`, `data:...`, `xy:z`).
    ///
    ///
    /// Observed 2026-11-18 (the same probe): the default ports of [`default_port`]; `\` in
    /// an absolute link's path as [`converts_path_slashes`] says, in a relative one and after a
    /// drive letter `/`, in a query `%5C`; a drive letter keeps its case (`C:\a.jpg` is
    /// `file:///C:/a.jpg`); a host is lowered only when it holds a capital in ASCII (below).
    pub fn resolve_link_into(&self, link: &str, out: &mut String) -> Option<usize> {
        let link = link.trim();
        if let Some(origin) = self.plain_origin
            && link.len() > origin.len()
            && link.as_bytes()[origin.len()] == b'/'
            && link.as_bytes().starts_with(origin.as_bytes())
            && !path_has_dot_segment(&link.as_bytes()[origin.len()..])
            && memchr::memchr(b'\\', link.as_bytes()).is_none()
        {
            out.push_str(link);
            return Some(origin.len());
        }
        let Some((scheme, rest)) = split_scheme(link) else {
            self.resolve_relative_link(link, out);
            return Some(0);
        };
        let start = out.len();
        if scheme.len() == 1 {
            let path = rest.strip_prefix(['\\', '/'])?;
            out.push_str("file:///");
            out.push_str(scheme);
            out.push_str(":/");
            out.extend(path.chars().map(|c| if c == '\\' { '/' } else { c }));
            return Some(0);
        }
        let net = rest.strip_prefix("//");
        if net.is_none()
            && let Some((base_scheme, ..)) = self.parts
            && base_scheme.eq_ignore_ascii_case(scheme)
        {
            self.resolve_relative_link(rest, out);
            return Some(0);
        }
        let lower = |s: &str| s.eq_ignore_ascii_case(scheme);
        let needs_host = lower("http") || lower("https") || lower("ftp");
        let Some(net) = net else {
            if needs_host {
                return None;
            }
            out.extend(scheme.chars().map(|c| c.to_ascii_lowercase()));
            out.push(':');
            out.push_str(rest);
            return Some(0);
        };
        let authority_end = find_authority_end(net.as_bytes()).unwrap_or(net.len());
        let (authority, tail) = net.split_at(authority_end);
        // The usual link, written as it is.
        if tail.starts_with('/') && plain_authority(scheme, authority) && !path_has_dot_segment(tail.as_bytes()) && memchr::memchr(b'\\', tail.as_bytes()).is_none() {
            out.push_str(link);
            return Some(scheme.len() + 3 + authority_end);
        }
        if tail.starts_with('\\') {
            return None;
        }
        let (userinfo, host_port) = match authority.rfind('@') {
            Some(i) => authority.split_at(i + 1),
            None => ("", authority),
        };
        let (host, port) = if host_port.starts_with('[') {
            let close = host_port.find(']')?;
            host_port.split_at(close + 1)
        } else {
            host_port.split_at(host_port.find(':').unwrap_or(host_port.len()))
        };
        if (needs_host && host.is_empty())
            || (!host.starts_with('[') && !host.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '.' | '_')))
        {
            return None;
        }
        let port = match port.strip_prefix(':') {
            None if port.is_empty() => "",
            Some("") => "",
            Some(digits) if digits.bytes().all(|b| b.is_ascii_digit()) => {
                let n = digits.parse::<u32>().ok().filter(|&n| n <= 65_535)?;
                if n == default_port(scheme) { "" } else { port }
            }
            _ => return None,
        };
        out.extend(scheme.chars().map(|c| c.to_ascii_lowercase()));
        out.push_str("://");
        out.push_str(userinfo);
        // A host with a capital in ASCII is lowered whole, letters of every script, `İ` kept (its
        // lower case is two characters); one without is kept as written (observed:
        // `ДОМA.invalid` gave `домa.invalid`, `ДОМa.invalid`, `ΣΑ.invalid` and `ÀÞ.invalid`
        // were kept, `İSTANBUL` gave `İstanbul`; a capital in the user part does not count).
        if host.bytes().any(|b| b.is_ascii_uppercase()) {
            out.extend(host.chars().map(|c| {
                let mut l = c.to_lowercase();
                match (l.next(), l.next()) {
                    (Some(one), None) => one,
                    _ => c,
                }
            }));
        } else {
            out.push_str(host);
        }
        out.push_str(port);
        let path_at = out.len() - start;
        if !tail.starts_with('/') {
            out.push('/');
        }
        // A `gopher` link has no query: its `?` is part of the path (observed:
        // `gopher://h/b\a?x=\y` gave `gopher://h/b%5Ca%3Fx=%5Cy`).
        let gopher = scheme.eq_ignore_ascii_case("gopher");
        let path_end = if gopher { memchr::memchr(b'#', tail.as_bytes()) } else { memchr::memchr2(b'?', b'#', tail.as_bytes()) }.unwrap_or(tail.len());
        let slashes = converts_path_slashes(scheme) && memchr::memchr(b'\\', &tail.as_bytes()[..path_end]).is_some();
        if slashes || (gopher && memchr::memchr(b'?', &tail.as_bytes()[..path_end]).is_some()) {
            let path = if slashes { tail[..path_end].replace('\\', "/") } else { tail[..path_end].to_string() };
            let path = if gopher { path.replace('?', "%3F") } else { path };
            push_without_dots(out, "", &(path + &tail[path_end..]));
        } else {
            push_without_dots(out, "", tail);
        }
        Some(path_at)
    }

    /// A relative release link, `\` read as `/` in its path (see [`UrlBase::resolve_link_into`]).
    fn resolve_relative_link(&self, link: &str, out: &mut String) {
        if link.is_empty() {
            out.push_str(self.base);
            return;
        }
        if memchr::memchr(b'\\', link.as_bytes()).is_some() {
            let path_end = memchr::memchr2(b'?', b'#', link.as_bytes()).unwrap_or(link.len());
            let fixed = link[..path_end].replace('\\', "/") + &link[path_end..];
            self.resolve_reference(&fixed, out);
        } else {
            self.resolve_reference(link, out);
        }
    }

    /// [`UrlBase::resolve`], appended to `out`.
    pub fn resolve_into(&self, link: &str, out: &mut String) {
        let link = link.trim();
        if link.is_empty() {
            out.push_str(self.base);
            return;
        }
        if let Some(colon) = link.find(':') {
            let scheme = &link[..colon];
            if !scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) && scheme.starts_with(|c: char| c.is_ascii_alphabetic()) {
                // The scheme in lower case (observed 2026-11-14, `cargo xtask compare`,
                // `dredgrprobemagnet`: a download link `MAGNET:?xt=...` was written `magnet:?xt=...`).
                // **Probe**: the host's case.
                if scheme.bytes().any(|b| b.is_ascii_uppercase()) {
                    out.extend(scheme.chars().map(|c| c.to_ascii_lowercase()));
                    out.push_str(&link[colon..]);
                } else {
                    out.push_str(link);
                }
                return;
            }
        }
        self.resolve_reference(link, out);
    }

    /// A relative reference (trimmed, not empty, no scheme) against this base, appended to `out`.
    fn resolve_reference(&self, link: &str, out: &mut String) {
        let Some((scheme, authority, path_and_more, base_path, dir)) = self.parts else {
            out.push_str(link);
            return;
        };
        // `scheme://authority`, then what the reference adds.
        out.push_str(scheme);
        out.push_str("://");
        if let Some(net) = link.strip_prefix("//") {
            out.push_str(net);
            return;
        }
        out.push_str(authority);
        if link.starts_with('/') {
            push_without_dots(out, "", link);
        } else if link.starts_with('?') {
            out.push_str(base_path);
            out.push_str(link);
        } else if link.starts_with('#') {
            out.push_str(&path_and_more[..path_and_more.find('#').unwrap_or(path_and_more.len())]);
            out.push_str(link);
        } else {
            push_without_dots(out, dir, link);
        }
    }
}

/// Where an authority ends: the first `/`, `?`, `#` or `\\`.
fn find_authority_end(b: &[u8]) -> Option<usize> {
    b.iter().position(|&c| matches!(c, b'/' | b'?' | b'#' | b'\\'))
}

/// Whether [`UrlBase::resolve_link_into`] writes `scheme://authority` as it stands: a lower-case
/// scheme, a host of lower-case letters, digits, `-`, `.` and `_` only, no user, and no port or
/// one that is neither empty, too large nor the scheme's default.
fn plain_authority(scheme: &str, authority: &str) -> bool {
    if scheme.bytes().any(|b| b.is_ascii_uppercase()) {
        return false;
    }
    let (host, port) = match memchr::memchr(b':', authority.as_bytes()) {
        Some(i) => (&authority.as_bytes()[..i], Some(&authority.as_bytes()[i + 1..])),
        None => (authority.as_bytes(), None),
    };
    let host_ok = !host.is_empty() && host.iter().all(|&b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_'));
    host_ok
        && port.is_none_or(|digits| {
            !digits.is_empty()
                && digits.len() <= 5
                && digits.iter().all(u8::is_ascii_digit)
                && digits.iter().fold(0u32, |n, &d| n * 10 + u32::from(d - b'0')) <= 65_535
                && default_port(scheme) != digits.iter().fold(0u32, |n, &d| n * 10 + u32::from(d - b'0'))
        })
}

/// The port a scheme's links leave out (0 for none). Observed: `http` and `ws` 80,
/// `https` and `wss` 443, `ftp` 21, `gopher` 70, `telnet` 23, `ldap` 389, `nntp` 119; `news:119`,
/// `ws:443`, `ftp:80` and an unknown scheme's `:80` are kept.
fn default_port(scheme: &str) -> u32 {
    let is = |s: &str| s.eq_ignore_ascii_case(scheme);
    if is("http") || is("ws") {
        80
    } else if is("https") || is("wss") {
        443
    } else if is("ftp") {
        21
    } else if is("gopher") {
        70
    } else if is("telnet") {
        23
    } else if is("ldap") {
        389
    } else if is("nntp") {
        119
    } else {
        0
    }
}

/// Whether `\` in the path of a link with `//` in this scheme reads as `/`; where not, and in a
/// query, it is encoded (`%5C`). Observed: `/` for `http`, `https`, `ws`, `wss`, `ftp`
/// and an unknown `xy`; `%5C` for `gopher`, `telnet`, `ldap`, `nntp` and `news`.
fn converts_path_slashes(scheme: &str) -> bool {
    !["gopher", "telnet", "ldap", "nntp", "news"].iter().any(|s| s.eq_ignore_ascii_case(scheme))
}

/// A link's scheme (RFC 3986: a letter, then letters, digits, `+`, `-` and `.`) and what follows
/// its `:`.
fn split_scheme(link: &str) -> Option<(&str, &str)> {
    // Most relative links have no `:` at all: one search, then the bytes before it.
    let colon = memchr::memchr(b':', link.as_bytes())?;
    let scheme = &link.as_bytes()[..colon];
    (scheme.first()?.is_ascii_alphabetic() && scheme.iter().all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.')))
        .then(|| (&link[..colon], &link[colon + 1..]))
}

/// Whether the path of a link (up to its `?` or `#`) holds `/.`, where a dot segment may start.
fn path_has_dot_segment(link: &[u8]) -> bool {
    // Dots are few (`17.torrent`), so look at each and the byte before it.
    memchr::memchr_iter(b'.', link).any(|i| i > 0 && link[i - 1] == b'/' && memchr::memchr2(b'?', b'#', &link[..i]).is_none())
}

/// Whether a path holds `/.` (a dot segment may start there), without a substring searcher.
#[inline]
fn has_slash_dot(s: &str) -> bool {
    s.as_bytes().windows(2).any(|w| w == b"/.")
}

/// Append the path `dir` + `link` (`dir` empty or ending in `/`, without query) with `.` and
/// `..` segments removed (RFC 3986 5.2.4); query and fragment are kept as they are.
fn push_without_dots(out: &mut String, dir: &str, link: &str) {
    let link_path = &link[..link.find(['?', '#']).unwrap_or(link.len())];
    // The joined path has a dot segment only if one of the pieces has, or the link's first
    // segment starts with a dot right after `dir`'s slash.
    if !has_slash_dot(dir) && !has_slash_dot(link_path) && !(dir.ends_with('/') && link_path.starts_with('.')) {
        out.push_str(dir);
        out.push_str(link);
        return;
    }
    let joined = format!("{dir}{link}");
    let split = joined.find(['?', '#']).unwrap_or(joined.len());
    let (path, tail) = joined.split_at(split);
    if !has_slash_dot(path) {
        out.push_str(&joined);
        return;
    }
    let mut kept: Vec<&str> = Vec::new();
    let segments: Vec<&str> = path.split('/').collect();
    let n = segments.len();
    for (i, seg) in segments.iter().enumerate() {
        let last = i == n - 1;
        match *seg {
            "." => {
                if last {
                    kept.push("");
                }
            }
            ".." => {
                if kept.len() > 1 {
                    kept.pop();
                }
                if last {
                    kept.push("");
                }
            }
            s => kept.push(s),
        }
    }
    for (i, seg) in kept.iter().enumerate() {
        if i > 0 {
            out.push('/');
        }
        out.push_str(seg);
    }
    out.push_str(tail);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Releases dropped from the middle (duplicates, sizes, titles, the tail) take their packed
    /// values with them: every release left reads back whole, the last field and every kind of
    /// value included, and a release pushed afterwards too.
    #[test]
    fn dropping_releases_keeps_the_others_whole() {
        let full = |t: &str, guid: &str, size: i64| Release {
            title: t.into(),
            guid: Some(guid.into()),
            download: Some(format!("http://x/{t}")),
            categories: vec![2000, 5000],
            size: Some(size),
            seeders: Some(u64::MAX),
            download_volume_factor: Some(0.5),
            year: Some(1999),
            track: Some(format!("track {t}")),
            douban: Some(7),
            ..Release::default()
        };
        let sparse = |t: &str| Release { title: t.into(), magnet: Some(format!("magnet:?xt={t}")), size: Some(-1), ..Release::default() };
        let list = [full("a", "g1", 10), sparse("b"), full("c", "g1", 20), full("d", "g2", 3000), sparse("e"), full("f", "g3", 40), sparse("g")];
        let mut all = Releases::default();
        for r in &list {
            all.push(r);
        }
        let mut kept = all.clone();
        kept.dedup_by_guid();
        assert_eq!(kept.to_vec(), [&list[0], &list[1], &list[3], &list[4], &list[5], &list[6]].map(Clone::clone));
        kept.retain_sizes(None, Some(100));
        kept.retain_by_title(|t| t != "e");
        assert_eq!(kept.to_vec(), [&list[0], &list[1], &list[5], &list[6]].map(Clone::clone));
        kept.truncate(3);
        kept.push(&list[3]);
        assert_eq!(kept.to_vec(), [&list[0], &list[1], &list[5], &list[3]].map(Clone::clone));
        assert_eq!(kept.slots.len(), kept.items.iter().map(|p| p.present.count_ones() as usize).sum::<usize>(), "no slot left behind");
    }

    /// The sizes a search asked for keep the releases within them; one of no known size stays.
    #[test]
    fn sizes_asked_for_are_kept() {
        let mut all = Releases::default();
        for (t, size) in [("small", Some(10)), ("mid", Some(1500)), ("big", Some(5000)), ("none", None)] {
            all.push(&Release { title: t.into(), size, ..Release::default() });
        }
        let titles = |r: &Releases| r.iter().map(|x| x.title().to_string()).collect::<Vec<_>>();
        let mut both = all.clone();
        both.retain_sizes(Some(1000), Some(2000));
        assert_eq!(titles(&both), ["mid", "none"]);
        all.retain_sizes(None, Some(2000));
        assert_eq!(titles(&all), ["small", "mid", "none"]);
    }

    /// Releases kept in one buffer read back as the owned releases they were built from, and a
    /// release taken back leaves nothing behind.
    #[test]
    fn releases_share_a_buffer() {
        let a = Release { title: "A".into(), download: Some("http://x/a".into()), categories: vec![2000, 100_001], size: Some(7), ..Release::default() };
        let b = Release { title: "B".into(), magnet: Some("magnet:?xt=urn:btih:ab".into()), infohash: Some("ab".into()), categories: vec![2000], genre: Some("g".into()), ..Release::default() };
        let mut all = Releases::default();
        all.push(&a);
        let mark = all.mark();
        all.push_text("dropped");
        all.categories_mut().push(9);
        all.rollback(mark);
        all.push(&b);
        assert_eq!(all.to_vec(), [a.clone(), b.clone()]);
        let second = all.get(1).expect("two");
        assert_eq!((second.title(), second.download(), second.infohash(), second.categories(), second.genre()), ("B", None, Some("ab"), &[2000][..], Some("g")));
        assert_eq!(all.first().map(|r| r.peers()), Some(a.peers()));
        let mut one = all.clone();
        one.truncate(1);
        assert_eq!(one.to_vec(), [a]);
    }

    /// Every value here is from Prowlarr 2.7.0's answers to the rig's value probes.
    #[test]
    fn decimals_as_prowlarr_reads_them() {
        for (text, v) in [
            ("1,024.5", 1024.5),
            ("1.024,5", 1024.5),
            ("1,5", 1.5),
            ("1,024", 1.024),
            ("1.234.567", 1234.567),
            ("1 234", 1234.0),
            ("1,000,000.5", 1_000_000.5),
            ("1..5", 1.5),
            (",5", 0.5),
            (".5", 0.5),
            ("5.", 5.0),
            ("0.5.", 5.0),
            ("1,5,0", 15.0),
            ("1E-05", 105.0),
            ("1e3", 13.0),
            ("1-2", 12.0),
            ("a1b2", 12.0),
            ("1.5x2", 1.52),
            ("-0.5", 0.5),
            ("x-1.5", 1.5),
            ("--1", 1.0),
            ("1-", 1.0),
            ("+1.5", 1.5),
            ("1/2", 12.0),
            ("0.5 (50%)", 0.55),
            ("50%", 50.0),
            ("0.000123456789012345678", 0.000_123_456_789_012_345_67),
        ] {
            assert_eq!(parse_decimal(text), Ok(Some(v)), "{text:?}");
        }
        assert_eq!(parse_decimal(""), Ok(None));
        assert_eq!(parse_decimal("free"), Ok(None));
        for bad in ["x.y", ".", "\u{665}", "\u{ff15}", "1\u{665}"] {
            assert!(parse_decimal(bad).is_err(), "{bad:?}");
        }
        // Not digits to .NET: `Nl`/`No` characters and digits outside the BMP are dropped.
        // (Derived from `char.IsDigit`, not probed.)
        assert_eq!(parse_decimal("\u{bd}5\u{2165}\u{1d7ce}"), Ok(Some(5.0)));
        // Longer than the stack buffer: read the same way.
        let long = format!("{}.5", "1".repeat(120));
        assert_eq!(parse_decimal(&format!("x{long}y")), Ok(Some(long.parse().unwrap())));
    }

    #[test]
    fn foreign_digits_are_the_unicode_decimal_digits_of_the_bmp() {
        let hir = regex_syntax::ParserBuilder::new().build().parse(r"\d").unwrap();
        let regex_syntax::hir::HirKind::Class(regex_syntax::hir::Class::Unicode(class)) = hir.kind() else { panic!("\\d is a Unicode class") };
        let nd = |c: char| class.ranges().iter().any(|r| (r.start()..=r.end()).contains(&c));
        for c in (0..=0x10FFFF).filter_map(char::from_u32) {
            assert_eq!(is_foreign_digit(c), !c.is_ascii() && u32::from(c) <= 0xFFFF && nd(c), "U+{:04X}", u32::from(c));
        }
    }

    #[test]
    fn sizes_as_prowlarr_reads_them() {
        for (text, bytes) in [
            ("1,5 GB", 1_610_612_736),
            ("1.024,5 MB", 1_074_266_112),
            ("1,024 KB", 1048),
            ("700 MiB", 734_003_200),
            ("1.5 TB", 1_649_267_441_664),
            ("512", 512),
            ("3 GiB", 3_221_225_472),
            ("1 234 MB", 1_293_942_784),
            ("2,5", 2),
            ("1.234.567", 1234),
            ("12.5kb", 12_800),
            ("1.5GB", 1_610_612_736),
            ("100 B", 100),
            ("2 Gb", 2_147_483_648),
            ("nonsense", 0),
            ("", 0),
            ("1E-05 GB", 112_742_891_520),
            ("1x2 MB", 12_582_912),
            ("-1 GB", 1_073_741_824),
            ("1e3 MB", 13_631_488),
            ("a1b2 KB", 12_288),
            ("1.5 GB (2 files)", 1_632_087_572),
            ("Size: 700 MB", 734_003_200),
            ("1 GB 512 MB", 1_585_446_912),
            (".5 GB", 536_870_912),
            ("1 MB 512 GB", 1_585_446_912),
            ("5 GB.", 5_368_709_120),
            ("GB 5", 5_368_709_120),
            ("5 gigabytes", 5),
            ("5 KB MB", 5120),
            ("5 G", 5),
            ("5 GBytes", 5_368_709_120),
            ("5GB2", 55_834_574_848),
            ("1.5 Gb/s", 1_610_612_736),
            ("5 TB 3", 58_274_116_272_128),
            ("0.5. GB", 5_368_709_120),
            ("5 kB", 5120),
            ("5 PB", 5),
            ("5 MB GB KB", 5120),
            ("5 Mo", 5),
            ("5,5 Go", 5),
            ("5 bytes", 5),
            ("1 TiB 2 B", 13_194_139_533_312),
            ("5 GBGB", 5_368_709_120),
            ("5 gb", 5_368_709_120),
            ("5 MiBs", 5_242_880),
            ("5 KiB 5 MB", 56_320),
            ("5 TB 5 GB", 59_055_800_320),
            ("5 numbers", 5_242_880),
            ("5 xgb", 5_368_709_120),
            ("5 PiB", 5),
            ("5 KiBMB", 5120),
            ("5 gib", 5_368_709_120),
            ("99999999999999999999 TB", i64::MIN),
            ("17179869184 GB", i64::MIN),
            ("9007199254740993", 9_007_199_254_740_992),
            ("5 B KB", 5120),
            ("5 GiB 5 MB", 57_671_680),
            ("5 MiB 5 KiB", 56_320),
        ] {
            assert_eq!(parse_size(text), Ok(bytes), "{text:?}");
        }
        for bad in ["x.y GB", "\u{665} GB", "\u{ff15} GB"] {
            assert!(parse_size(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn counts_and_factors_as_prowlarr_reads_them() {
        for (text, n) in [
            ("1,234", 1234),
            ("1.234", 1234),
            ("12abc", 12),
            (" 7 ", 7),
            ("-5", 5),
            ("3.0", 30),
            ("1 000", 1000),
            ("2,5", 25),
            ("+4", 4),
            ("0x10", 10),
            ("", 0),
            ("abc", 0),
            ("2147483647", 2_147_483_647),
            ("4999999", 4_999_999),
        ] {
            assert_eq!(parse_count(text), Ok(n), "{text:?}");
        }
        for (text, n) in [("3,", 3), ("1,,2", 12), ("3, 4", 34), ("3 ,4", 34), ("row 3", 3), ("ab12cd34", 1234)] {
            assert_eq!(parse_count(text), Ok(n), "{text:?}");
        }
        for bad in ["2147483648", "9223372036854775808", "99999999999999999999", "\u{665}", "\u{ff15}", ",3", ".3", "x,3", ", 3", "a, b 3", "x.3"] {
            assert!(parse_count(bad).is_err(), "{bad:?}");
        }
        for (text, f) in [("0,5", 0.5), ("0.25", 0.25), ("2", 2.0), ("free", 0.0), ("", 0.0), ("0,00001", 0.00001), ("1E-05", 105.0), ("-0.5", 0.5)] {
            assert_eq!(parse_factor(text), Ok(f), "{text:?}");
        }
        for bad in ["x.y", ".", "\u{665}", "\u{ff15}"] {
            assert!(parse_factor(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn ids_from_values_and_links() {
        assert_eq!(parse_id("tt0133093", true), Some(133_093));
        assert_eq!(parse_id("https://www.imdb.com/title/tt0133093/", true), Some(133_093));
        assert_eq!(parse_id("133093", true), Some(133_093));
        assert_eq!(parse_id("https://www.themoviedb.org/movie/603-the-matrix", false), Some(603));
        assert_eq!(parse_id("0", false), None);
        assert_eq!(parse_id("", false), None);
    }

    #[test]
    fn genres_as_prowlarr_keeps_them() {
        let g = |raw: &str| {
            let mut out = String::new();
            push_genre(raw, &mut out);
            out
        };
        assert_eq!(g("Action, Science Fiction"), "Action, Science, Fiction");
        assert_eq!(g("Action,Drama|Comedy/Horror"), "Action, Drama, Comedy, Horror");
        assert_eq!(g("Ação, Ficção_científica"), "Ação, Ficção científica");
        assert_eq!(g("action, Action, ACTION"), "action, Action, ACTION");
        assert_eq!(g("Action, Drama, Action"), "Action, Drama");
        assert_eq!(g("Sci-Fi & Fantasy"), "Sci-Fi, &, Fantasy");
        assert_eq!(g("_Action_"), " Action ");
        assert_eq!(g("a_b__c"), "a b  c");
        assert_eq!(g("Action\tDrama"), "Action\tDrama");
        assert_eq!(g("Action+Drama"), "Action+Drama");
        assert_eq!(g(" ,; "), "");
    }

    #[test]
    fn magnets_made_from_hashes() {
        assert!(is_info_hash("DaA66d2bdAA66D2Bdaa66d2bdaa66d2bdaa66d2b"));
        assert!(!is_info_hash("CY32LVNTOMZQKVA4F2IXVDPYMIESKVPN"));
        assert!(!is_info_hash("zz3779b99e3779b99e3779b99e3779b99e3779b9"));
        let mut m = String::new();
        push_magnet("3c6ef3723c6ef3723c6ef3723c6ef3723c6ef372", "A b (c) [d] & f's ~q !r *s Ü", &mut m);
        assert_eq!(m.split("&tr=").next().unwrap(), "magnet:?xt=urn:btih:3C6EF3723C6EF3723C6EF3723C6EF3723C6EF372&dn=A%20b%20(c)%20%5bd%5d%20%26%20f%27s%20%7eq%20!r%20*s%20%c3%9c");
        assert_eq!(m.matches("&tr=").count(), 20);
    }

    #[test]
    fn releases_are_kept_once_per_guid() {
        // Download link, else magnet, else details; releases with none are all kept. Enough of
        // them for the table to leave the stack too.
        for n in [3usize, 300] {
            let mut rs = Releases::default();
            for i in 0..n {
                let link = |p: &str| Some(format!("http://x/{p}{}", i % 7));
                rs.push(&Release { title: format!("t{i}"), download: if i % 3 == 0 { link("d") } else { None }, magnet: if i % 3 == 1 { link("m") } else { None }, ..Release::default() });
            }
            rs.dedup_by_guid();
            let titles: Vec<&str> = rs.iter().map(|r| r.title()).collect();
            let mut want = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for i in 0..n {
                let g = match i % 3 {
                    0 => Some(format!("d{}", i % 7)),
                    1 => Some(format!("m{}", i % 7)),
                    _ => None,
                };
                if g.is_none_or(|g| seen.insert(g)) {
                    want.push(format!("t{i}"));
                }
            }
            assert_eq!(titles, want, "{n}");
        }
    }

    #[test]
    fn every_byte_of_a_guid_reaches_its_hash() {
        // A byte left out would keep dedup right but put a page's guids, which differ in a few
        // bytes, in one chain of the table. Every length around the word size, every position
        // changed.
        for n in 1..=50 {
            let base: Vec<u8> = (0..n).map(|i| b'a' + (i % 26) as u8).collect();
            let h = guid_hash(std::str::from_utf8(&base).unwrap());
            for i in 0..n {
                let mut other = base.clone();
                other[i] = b'0';
                assert_ne!(guid_hash(std::str::from_utf8(&other).unwrap()), h, "length {n}, byte {i}");
            }
        }
        assert_ne!(guid_hash("ab"), guid_hash("ab\0"));
        // A page's guids differ in a few digits, anywhere in the link: their slots must spread
        // over a 512-slot table as random ones would (~165 of 200 distinct). Short ones too: a
        // Generic Torznab or Newznab site's own guid is often a bare id. With an earlier hash the
        // links ending in `torrent/{}` and `id={}`, `{}` and `tracker-{}` took 40 slots.
        let mut few = Vec::new();
        for form in ["https://tracker.example/torrent/{}", "https://tracker.example/torrents.php?action=download&id={}", "https://tracker.example/download.php?id={}&name=Some.Release.2026.1080p", "https://tracker.example/torrents/download/{}", "tracker-{}", "{}", "{}0"] {
            let slots: std::collections::HashSet<u64> = (100_000..100_200).map(|id| guid_hash(&form.replace("{}", &id.to_string())) & 511).collect();
            if slots.len() < 145 {
                few.push(format!("{form}: {} distinct slots", slots.len()));
            }
        }
        assert!(few.is_empty(), "{few:?}");
    }

    #[test]
    fn magnet_hashes() {
        assert_eq!(magnet_infohash("magnet:?xt=urn:btih:0afdaedb&dn=x").as_deref(), Some("0afdaedb"));
        assert_eq!(magnet_infohash("magnet:?dn=x&xt=URN:BTIH:ABC").as_deref(), Some("ABC"));
        assert_eq!(magnet_infohash("magnet:?dn=x"), None);
        assert_eq!(magnet_infohash("http://x/?xt=urn:btih:abc"), None);
        // `dredgrprobemagnet` (2026-11-14): what Prowlarr took from each link.
        assert_eq!(magnet_infohash("magnet:?xt=1001").as_deref(), Some("1001"));
        assert_eq!(magnet_infohash("magnet:?xt=urn:sha1:ABC").as_deref(), Some("ABC"));
        assert_eq!(magnet_infohash("magnet:?xt=urn:btmh:1220aa").as_deref(), Some("1220aa"));
        assert_eq!(magnet_infohash("magnet:?xt=urn:btih:").as_deref(), Some(""));
        assert_eq!(magnet_infohash("MAGNET:?xt=urn:btih:abc").as_deref(), Some("abc"));
        assert_eq!(magnet_infohash("magnet:?XT=urn:btih:abc").as_deref(), Some("abc"));
        assert_eq!(magnet_infohash("magnet:xt=urn:btih:abc"), None);
        assert_eq!(magnet_infohash("magnet:?xt=urn:btih:abc%20def&dn=y").as_deref(), Some("abc def"));
        assert_eq!(magnet_infohash("magnet:?xt.1=urn:btih:abc"), None);
        assert_eq!(magnet_infohash("magnet:?xt=urn:btih:abc&xt=urn:btih:def").as_deref(), Some("abc"));
        assert_eq!(magnet_infohash("magnet:?xt=urn:btih:abc#frag").as_deref(), Some("abc"));
    }

    #[test]
    fn urls_resolve_like_a_browser() {
        let base = "http://127.0.0.1:18100/site/benchjson/";
        assert_eq!(resolve_url(base, "api/torrents"), "http://127.0.0.1:18100/site/benchjson/api/torrents");
        assert_eq!(resolve_url(base, "/api"), "http://127.0.0.1:18100/api");
        assert_eq!(resolve_url(base, "https://x.invalid/a"), "https://x.invalid/a");
        assert_eq!(resolve_url(base, "//x.invalid/a"), "http://x.invalid/a");
        assert_eq!(resolve_url(base, "../up?x=1"), "http://127.0.0.1:18100/site/up?x=1");
        assert_eq!(resolve_url("https://h.invalid/a/b.php?q=1", "c.php"), "https://h.invalid/a/c.php");
        assert_eq!(resolve_url("https://h.invalid/a/b.php?q=1", "?p=2"), "https://h.invalid/a/b.php?p=2");
        assert_eq!(resolve_url(base, "magnet:?xt=urn:btih:abc"), "magnet:?xt=urn:btih:abc");
    }

    /// Release links as Prowlarr resolves or refuses them (`dredgrprobelinks`).
    #[test]
    fn release_links_resolve_like_dotnet() {
        let base = UrlBase::new("http://127.0.9.1:18100/site/p/api/links");
        let link = |l: &str| {
            let mut out = String::new();
            base.resolve_link_into(l, &mut out).map(|at| (out, at))
        };
        for (given, want) in [
            ("http:/img.invalid/a.jpg", "http://127.0.9.1:18100/img.invalid/a.jpg"),
            ("HTTP:/img.invalid/a.jpg", "http://127.0.9.1:18100/img.invalid/a.jpg"),
            ("http:img.invalid/a.jpg", "http://127.0.9.1:18100/site/p/api/img.invalid/a.jpg"),
            ("//img.invalid/a.jpg", "http://img.invalid/a.jpg"),
            ("\\a.jpg", "http://127.0.9.1:18100/a.jpg"),
            ("HTTP://IMG.INVALID/A.jpg", "http://img.invalid/A.jpg"),
            ("http://[::1]/a.jpg", "http://[::1]/a.jpg"),
            ("http://u:p@H:8080/a", "http://u:p@h:8080/a"),
            ("http://img.invalid:80/a.jpg", "http://img.invalid/a.jpg"),
            ("http://img.invalid:/a.jpg", "http://img.invalid/a.jpg"),
            ("https://img.invalid:443/a.jpg", "https://img.invalid/a.jpg"),
            ("http://img_1.invalid./a.jpg", "http://img_1.invalid./a.jpg"),
            ("http://Bücher.invalid/a.jpg", "http://bücher.invalid/a.jpg"),
            ("ws://IMG.invalid/a", "ws://img.invalid/a"),
            ("http://img.invalid/b/./c/../a.jpg?x=1#f", "http://img.invalid/b/a.jpg?x=1#f"),
            ("http://img.invalid/../a.jpg", "http://img.invalid/a.jpg"),
            ("http://img.invalid?x=1", "http://img.invalid/?x=1"),
            ("c:\\a.jpg", "file:///c:/a.jpg"),
            ("javascript:void(0)", "javascript:void(0)"),
            ("mailto:a@img.invalid", "mailto:a@img.invalid"),
            ("xy:z", "xy:z"),
            ("ftp://img.invalid/a.jpg", "ftp://img.invalid/a.jpg"),
            ("#", "http://127.0.9.1:18100/site/p/api/links#"),
            // Default ports and backslashes, scheme by scheme (observed).
            ("ftp://img.invalid:21/a.jpg", "ftp://img.invalid/a.jpg"),
            ("ftp://img.invalid:80/a.jpg", "ftp://img.invalid:80/a.jpg"),
            ("wss://img.invalid:443/a", "wss://img.invalid/a"),
            ("ws://img.invalid:443/a", "ws://img.invalid:443/a"),
            ("gopher://img.invalid:70/a", "gopher://img.invalid/a"),
            ("telnet://img.invalid:23/", "telnet://img.invalid/"),
            ("ldap://img.invalid:389/a", "ldap://img.invalid/a"),
            ("nntp://img.invalid:119/a", "nntp://img.invalid/a"),
            ("news://img.invalid:119/a", "news://img.invalid:119/a"),
            ("xy://img.invalid:80/a", "xy://img.invalid:80/a"),
            ("http://img.invalid/b\\a.jpg", "http://img.invalid/b/a.jpg"),
            ("http://127.0.9.1:18100/b\\a.jpg", "http://127.0.9.1:18100/b/a.jpg"),
            ("http://img.invalid/a.jpg?x=\\y", "http://img.invalid/a.jpg?x=\\y"),
            ("b\\c\\a.jpg", "http://127.0.9.1:18100/site/p/api/b/c/a.jpg"),
            ("c:\\b\\a.jpg", "file:///c:/b/a.jpg"),
            ("C:\\a.jpg", "file:///C:/a.jpg"),
            ("xy://img.invalid/b\\a", "xy://img.invalid/b/a"),
            ("telnet://img.invalid/b\\a", "telnet://img.invalid/b\\a"),
            ("gopher://img.invalid/b\\a?x=\\y#f", "gopher://img.invalid/b\\a%3Fx=\\y#f"),
            ("http://ΣΑ.invalid/a.jpg", "http://ΣΑ.invalid/a.jpg"),
            ("http://ДОМA.invalid/a.jpg", "http://домa.invalid/a.jpg"),
            ("http://İSTANBUL.invalid/a.jpg", "http://İstanbul.invalid/a.jpg"),
            ("http://u:P@ДОМ.invalid/a.jpg", "http://u:P@ДОМ.invalid/a.jpg"),
        ] {
            assert_eq!(link(given).map(|(out, _)| out).as_deref(), Some(want), "{given}");
        }
        assert_eq!(link("http://Bücher.invalid/a b").map(|(out, at)| out[at..].to_string()).as_deref(), Some("/a b"));
        for refused in [
            "https:http://img.invalid/a.jpg",
            "https:/img.invalid/a.jpg",
            "ftp:img.invalid/a.jpg",
            "http://",
            "http:///a.jpg",
            "http://img .invalid/a.jpg",
            "http://img!.invalid/a.jpg",
            "http://img%20x.invalid/a.jpg",
            "http://img.invalid\\a.jpg",
            "http://img.invalid:99999/a.jpg",
            "x:y",
            "http://[::1/a",
        ] {
            assert_eq!(link(refused), None, "{refused}");
        }
    }

    /// The direct reading of the date filters' output gives what the general reader gives, for
    /// every year, month, day of the month, weekday (right and wrong) and the edges of the day,
    /// in zones on both sides of UTC.
    #[test]
    fn filter_output_is_read_as_the_general_reader_reads_it() {
        let now = Timestamp(1_794_394_368);
        let zones = [crate::date::FixedZone(0), crate::date::FixedZone(3600), crate::date::FixedZone(-36_000)];
        let mut checked = 0;
        let mut direct = 0;
        for zone in &zones {
            let clock = Clock { now, zone };
            for year in (1..=9999).step_by(7).chain([1, 1600, 1900, 2000, 2024, 2026, 9999]) {
                for month in 1..=12u32 {
                    for day in [1, 13, 28, 29, 30, 31] {
                        for (h, m, sec) in [(0, 0, 0), (23, 59, 59), (12, 30, 7)] {
                            if day > crate::date::days_in_month(year, month) {
                                continue;
                            }
                            let ts = crate::date::days_from_civil(year, month, day) * 86_400 + i64::from(h * 3600 + m * 60 + sec);
                            let right = crate::date::format_local(Timestamp(ts), zone);
                            for text in [right.clone(), format!("Xyz{}", &right[3..]), format!("{}{}", if right.starts_with("Mon") { "Tue" } else { "Mon" }, &right[3..])] {
                                let general = crate::date::parse_loose_local(&text, &clock).ok();
                                if let Some(fast) = crate::date::parse_local_form(&text, &clock) {
                                    assert_eq!(Some(fast), general, "{text}");
                                    direct += 1;
                                }
                                assert_eq!(parse_date(&text, &clock).ok(), general, "{text}");
                                checked += 1;
                            }
                        }
                    }
                }
            }
        }
        assert!(direct > 50_000 && checked > direct, "{direct} of {checked}");
    }

    #[test]
    fn dates_as_prowlarr_reads_them() {
        // The rig ran at +0100 (Europe, winter); Prowlarr read `now` as 2026-11-11 10:52:48 UTC.
        let zone = crate::date::FixedZone(3600);
        let now = Timestamp(1_794_394_368);
        let clock = Clock { now, zone: &zone };
        let read = |t: &str| parse_date(t, &clock).map(|t| t.0).ok();
        assert_eq!(read("2024-11-07 10:00:00"), Some(1_730_970_000));
        assert_eq!(read("11/07/2024 10:00:00"), Some(1_730_970_000));
        assert_eq!(read("Thu, 07 Nov 2024 10:00:00 GMT"), Some(1_730_970_000), "GMT is ignored");
        assert_eq!(read("2024-11-07T10:00:00Z"), Some(1_730_970_000), "Z is ignored");
        // Read from a page, an offset is ignored too. An earlier probe saw 09:00 local here
        // because its text came through a setting, which Prowlarr's JSON layer had turned into
        // `11/07/2024 09:00:00` first.
        assert_eq!(read("2024-11-07T10:00:00+02:00"), Some(1_730_970_000), "+02:00 is ignored");
        assert_eq!(read("Thu, 07 Nov 2024 10:00:00 -0500"), Some(1_730_970_000), "-0500 is ignored");
        assert_eq!(read("7 Nov 2024"), Some(1_730_934_000));
        // In July the rig's zone was at +0200 (summer time).
        let summer = crate::date::FixedZone(7200);
        let july = Clock { now, zone: &summer };
        assert_eq!(parse_date("07.11.2024 10:00", &july).map(|t| t.0).ok(), Some(1_720_684_800), "month first");
        assert_eq!(read("2024-11-07"), Some(1_730_934_000));
        assert_eq!(read("Nov 7, 2024 10:00 PM"), Some(1_731_013_200));
        assert_eq!(read("1730973600000"), None, "milliseconds are past the year 9999");
        assert_eq!(read("17309736"), Some(17_309_736));
        assert_eq!(read("yesterday"), Some(1_794_265_200), "midnight, local");
        assert_eq!(read("2 hours ago"), Some(now.0 - 7200));
        assert_eq!(read("now"), Some(now.0));
        assert_eq!(read(""), None);
        assert_eq!(read("Mon, 18 Sep 2017 20:17:24 +1"), Some(1_505_762_244), "what the date filters leave");
        assert_eq!(read("Mon, 18 Sep 2017 19:17:24 +0000"), Some(1_505_758_644), "an RFC 1123 offset is ignored too");
    }

    /// Day words between local midnight and UTC midnight, from Prowlarr's answers at 2026-11-11
    /// 23:23:07 UTC (00:23 on 2026-11-12 at the rig's +0100): the UTC date is the day counted from.
    #[test]
    fn day_words_count_from_the_utc_date() {
        let zone = crate::date::FixedZone(3600);
        let clock = Clock { now: Timestamp(1_794_439_387), zone: &zone };
        let read = |t: &str| parse_date(t, &clock).map(|t| t.0).ok();
        assert_eq!(read("today"), Some(1_794_351_600), "Wed, 11 Nov 2026 00:00:00 +0100");
        assert_eq!(read("yesterday"), Some(1_794_265_200), "Tue, 10 Nov 2026 00:00:00 +0100");
        assert_eq!(read("tomorrow"), Some(1_794_438_000), "Thu, 12 Nov 2026 00:00:00 +0100");
        assert_eq!(read("yesterday 10:00"), Some(1_794_301_200), "Tue, 10 Nov 2026 10:00:00 +0100");
        assert_eq!(read("today at 23:30"), Some(1_794_436_200), "Wed, 11 Nov 2026 23:30:00 +0100");
        assert_eq!(read("Today 23:30"), Some(1_794_436_200));
        assert_eq!(read("todays"), None);
        assert_eq!(read("today 25:00"), None);
    }
}

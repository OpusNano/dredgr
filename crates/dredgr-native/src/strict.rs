//! JSON values as System.Text.Json reads them into Prowlarr's classes for the trackers it reads
//! with its `STJson` (observed BeyondHD, FileList): a number also from a text, no number
//! for a text, numbers for booleans, keys without case.

use std::borrow::Cow;
use std::fmt;

use serde::de::{self, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

use crate::lenient::Lenient;

/// A JSON value as System.Text.Json reads it into Prowlarr's classes (observed, the variant
/// groups): a text only from a text or null; a whole number from a JSON number without a
/// fraction or a text holding one (Prowlarr 3.1: `seeders-text` `"50"`; 2.7 refused it), in
/// range, never null (`seeders-float`, `size-null`, `leechers-big`, BeyondHD `size-text`
/// `"500 MB"`); a boolean from `true`, `false`, `1` or `0` (`freeleech-1`, `promo25-0`;
/// FileList `freeleech-2`: 2 fails), never null or a text (`freeleech-null`, `limited-text`).
pub(crate) enum Strict {
    Null,
    Int(i64),
    /// A number that is no 64-bit whole number (a fraction, an exponent, out of range).
    Float(f64),
    Bool(bool),
    Text(String),
    /// A list or an object.
    Other,
}

impl Strict {
    pub(crate) fn text<E: de::Error>(self, k: &str) -> Result<Option<String>, E> {
        match self {
            Strict::Null => Ok(None),
            Strict::Text(t) => Ok(Some(t)),
            _ => Err(E::custom(format!("`{k}` is not a text"))),
        }
    }

    pub(crate) fn int64<E: de::Error>(self, k: &str) -> Result<i64, E> {
        match self {
            Strict::Int(n) => Ok(n),
            Strict::Text(t) => t.parse::<i64>().map_err(|_| E::custom(format!("`{k}` is not a whole number"))),
            _ => Err(E::custom(format!("`{k}` is not a whole number"))),
        }
    }

    pub(crate) fn int32<E: de::Error>(self, k: &str) -> Result<i32, E> {
        i32::try_from(self.int64::<E>(k)?).map_err(|_| E::custom(format!("`{k}` is out of range")))
    }

    /// A whole number from 0 to `u32::MAX` (.NET's `uint`).
    pub(crate) fn uint32<E: de::Error>(self, k: &str) -> Result<u32, E> {
        u32::try_from(self.int64::<E>(k)?).map_err(|_| E::custom(format!("`{k}` is out of range")))
    }

    /// A number of any kind (.NET's `double`), also from a text holding one or naming one
    /// (`NaN`, `Infinity`, `-Infinity`, case counting), never null.
    pub(crate) fn double<E: de::Error>(self, k: &str) -> Result<f64, E> {
        match self {
            Strict::Int(n) => Ok(n as f64),
            Strict::Float(f) => Ok(f),
            Strict::Text(t) => number_text(&t).ok_or_else(|| E::custom(format!("`{k}` is not a number"))),
            _ => Err(E::custom(format!("`{k}` is not a number"))),
        }
    }

    pub(crate) fn boolean<E: de::Error>(self, k: &str) -> Result<bool, E> {
        match self {
            Strict::Bool(b) => Ok(b),
            Strict::Int(0) => Ok(false),
            Strict::Int(1) => Ok(true),
            _ => Err(E::custom(format!("`{k}` is not a boolean"))),
        }
    }
}

/// A number in a text as Prowlarr 3.1 reads it (observed AnimeBytes `down-text-*`): written as
/// JSON writes one, a leading sign, `.5` and an exponent allowed (`+0.5`, `5e-1`), no spaces
/// (`" 0.5"`) and not empty; or one of the names `NaN`, `Infinity`, `-Infinity` exactly
/// (`nan` fails).
fn number_text(t: &str) -> Option<f64> {
    match t {
        "NaN" => return Some(f64::NAN),
        "Infinity" => return Some(f64::INFINITY),
        "-Infinity" => return Some(f64::NEG_INFINITY),
        _ => {}
    }
    let digits =
        !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E'));
    digits.then(|| t.parse::<f64>().ok()).flatten().filter(|f| f.is_finite())
}

impl<'de> serde::Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Strict;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_unit<E>(self) -> Result<Strict, E> {
                Ok(Strict::Null)
            }
            fn visit_none<E>(self) -> Result<Strict, E> {
                Ok(Strict::Null)
            }
            fn visit_i64<E>(self, v: i64) -> Result<Strict, E> {
                Ok(Strict::Int(v))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Strict, E> {
                Ok(i64::try_from(v).map_or(Strict::Float(v as f64), Strict::Int))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Strict, E> {
                Ok(Strict::Float(v))
            }
            fn visit_bool<E>(self, v: bool) -> Result<Strict, E> {
                Ok(Strict::Bool(v))
            }
            fn visit_str<E>(self, v: &str) -> Result<Strict, E> {
                Ok(Strict::Text(v.to_string()))
            }
            fn visit_string<E>(self, v: String) -> Result<Strict, E> {
                Ok(Strict::Text(v))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Strict, A::Error> {
                while a.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Strict::Other)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Strict, A::Error> {
                while a.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Strict::Other)
            }
        }
        d.deserialize_any(V)
    }
}

/// Keys as Prowlarr's reader matches them: without case (observed `keys-case`, `keys-upper`).
pub(crate) fn key<'de, A: MapAccess<'de>>(a: &mut A) -> Result<Option<String>, A::Error> {
    Ok(a.next_key::<std::borrow::Cow<'de, str>>()?.map(|k| k.to_ascii_lowercase()))
}

/// An item of an [`Answer`]'s list, read field by field from its object.
pub(crate) trait Item: Default {
    /// The answer's key (lower case) holding the list.
    const LIST: &'static str;
    /// What an item is, in a failure (`a hit`).
    const WHAT: &'static str;
    /// Reads key `k`'s value (lower case) into the item; an error fails this item alone.
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A) -> Result<(), A::Error>;
}

/// An answer `{"<LIST>": [..]}` as System.Text.Json reads it into a class: its list, none when
/// the answer or the list is null, other keys ignored. Each item is read on its own: null is
/// none, and one that cannot be read is its own error, not the answer's.
pub(crate) struct Answer<T>(pub(crate) Option<Vec<Result<Option<T>, String>>>);

impl<'de, T: Item> serde::Deserialize<'de> for Answer<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V<T>(std::marker::PhantomData<T>);
        impl<'de, T: Item> Visitor<'de> for V<T> {
            type Value = Answer<T>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("the API's answer")
            }
            fn visit_unit<E>(self) -> Result<Answer<T>, E> {
                Ok(Answer(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Answer<T>, A::Error> {
                let mut list = None;
                while let Some(k) = key(&mut a)? {
                    if k == T::LIST {
                        list = a.next_value::<Items<T>>()?.0;
                    } else {
                        a.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(Answer(list))
            }
        }
        d.deserialize_any(V(std::marker::PhantomData))
    }
}

/// The list of an [`Answer`], or null; anything else fails.
struct Items<T>(Option<Vec<Result<Option<T>, String>>>);

impl<'de, T: Item> serde::Deserialize<'de> for Items<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V<T>(std::marker::PhantomData<T>);
        impl<'de, T: Item> Visitor<'de> for V<T> {
            type Value = Items<T>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                write!(f, "a list of {}s", T::WHAT.trim_start_matches("a "))
            }
            fn visit_unit<E>(self) -> Result<Items<T>, E> {
                Ok(Items(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Items<T>, A::Error> {
                let mut out = Vec::new();
                while let Some(v) = a.next_element::<serde_json::Value>()? {
                    out.push(
                        <MaybeItem<T> as serde::Deserialize>::deserialize(v).map(|h| h.0).map_err(|e| e.to_string()),
                    );
                }
                Ok(Items(Some(out)))
            }
        }
        d.deserialize_any(V(std::marker::PhantomData))
    }
}

/// An item, or null; anything else fails.
struct MaybeItem<T>(Option<T>);

impl<'de, T: Item> serde::Deserialize<'de> for MaybeItem<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V<T>(std::marker::PhantomData<T>);
        impl<'de, T: Item> Visitor<'de> for V<T> {
            type Value = MaybeItem<T>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str(T::WHAT)
            }
            fn visit_unit<E>(self) -> Result<MaybeItem<T>, E> {
                Ok(MaybeItem(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<MaybeItem<T>, A::Error> {
                let mut item = T::default();
                while let Some(k) = key(&mut a)? {
                    item.field(&k, &mut a)?;
                }
                Ok(MaybeItem(Some(item)))
            }
        }
        d.deserialize_any(V(std::marker::PhantomData))
    }
}

/// A value read as System.Text.Json reads it with Prowlarr's settings: trailing commas allowed
/// (observed Nebulance and M-Team `trailing-comma`), comments and a BOM not (`comment`, `bom`).
pub(crate) fn from_slice_trailing<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, serde_json::Error> {
    serde_json::from_slice::<T>(body).or_else(|e| match without_trailing_commas(body) {
        Some(fixed) => serde_json::from_slice::<T>(&fixed),
        None => Err(e),
    })
}

/// The text with each comma that closes a list or an object (`[1,]`, `{"a":1 , }`) dropped;
/// none when it has none. A comma after an opening bracket or another comma is kept (still
/// refused, as by System.Text.Json).
pub(crate) fn without_trailing_commas(body: &[u8]) -> Option<Vec<u8>> {
    let ws = |b: u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r');
    let mut out = Vec::with_capacity(body.len());
    let (mut in_string, mut escaped, mut dropped) = (false, false, false);
    for (i, &b) in body.iter().enumerate() {
        if in_string {
            match (escaped, b) {
                (true, _) => escaped = false,
                (false, b'\\') => escaped = true,
                (false, b'"') => in_string = false,
                _ => {}
            }
        } else if b == b'"' {
            in_string = true;
        } else if b == b','
            && body[i + 1..].iter().find(|&&c| !ws(c)).is_some_and(|&c| c == b']' || c == b'}')
            && out.iter().rev().find(|&&c| !ws(c)).is_some_and(|&c| !matches!(c, b'[' | b'{' | b','))
        {
            dropped = true;
            continue;
        }
        out.push(b);
    }
    dropped.then_some(out)
}

/// A value read as Newtonsoft reads it with Prowlarr's settings: trailing commas and comments
/// (`/* .. */`, `// ..` to the line's end) allowed (observed GreatPosterWall `trailing-comma`,
/// `comment`), a leading UTF-8 byte order mark skipped (Prowlarr 3.1, `bom` of the Gazelle
/// trackers, GreatPosterWall, SubsPlease, TorrentPotato; 2.7 refused it), text after the value
/// refused (`trailing-text`; white space after it allowed, `trailing-space`). The body is first
/// decoded by `content_type` as [`newtonsoft_text`] does.
pub(crate) fn from_slice_newtonsoft<T: serde::de::DeserializeOwned>(
    body: &[u8],
    content_type: &str,
) -> Result<T, serde_json::Error> {
    let text = newtonsoft_text(body, content_type);
    let body = without_bom(&text);
    serde_json::from_slice::<T>(body).or_else(|e| {
        let uncommented = without_comments(body);
        let text = uncommented.as_deref().unwrap_or(body);
        match without_trailing_commas(text) {
            Some(fixed) => serde_json::from_slice::<T>(&fixed),
            None if uncommented.is_some() => serde_json::from_slice::<T>(text),
            None => Err(e),
        }
    })
}

/// The body as UTF-8, decoded as Prowlarr 3.1 decodes an answer it reads with Newtonsoft: by
/// the code page `content_type`'s charset names (observed TorrentPotato and the Gazelle
/// trackers `latin1`, `é` from byte 0xE9), as UTF-8 with U+FFFD for each byte that is not
/// without one (`latin1-undeclared`). A charset not among [`dredgr_engine::encoding::lookup`]'s
/// is read as UTF-8 too, where Prowlarr fails one it does not know (EXPLAINED
/// `newtonsoft-charset-unknown`).
pub(crate) fn newtonsoft_text<'a>(body: &'a [u8], content_type: &str) -> Cow<'a, [u8]> {
    let charset = content_type
        .split(';')
        .skip(1)
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("charset"));
    let encoding = charset
        .and_then(|(_, v)| dredgr_engine::encoding::lookup(v.trim().trim_matches('"').trim()))
        .unwrap_or(&dredgr_engine::encoding::UTF8);
    match encoding.decode(body) {
        Cow::Borrowed(t) => Cow::Borrowed(t.as_bytes()),
        Cow::Owned(t) => Cow::Owned(t.into_bytes()),
    }
}

/// The body without a leading UTF-8 byte order mark.
pub(crate) fn without_bom(body: &[u8]) -> &[u8] {
    body.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(body)
}

/// The text with its comments outside strings dropped (a space in each one's place); none when
/// it has none. A comment left open runs to the end.
pub(crate) fn without_comments(body: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(body.len());
    let (mut in_string, mut escaped, mut dropped) = (false, false, false);
    let mut i = 0;
    while i < body.len() {
        let b = body[i];
        if in_string {
            match (escaped, b) {
                (true, _) => escaped = false,
                (false, b'\\') => escaped = true,
                (false, b'"') => in_string = false,
                _ => {}
            }
        } else if b == b'"' {
            in_string = true;
        } else if b == b'/' && matches!(body.get(i + 1), Some(b'*' | b'/')) {
            let end = if body[i + 1] == b'*' {
                body[i + 2..].windows(2).position(|w| w == b"*/").map_or(body.len(), |p| i + 2 + p + 2)
            } else {
                body[i..].iter().position(|&c| c == b'\n').map_or(body.len(), |p| i + p)
            };
            out.push(b' ');
            dropped = true;
            i = end;
            continue;
        }
        out.push(b);
        i += 1;
    }
    dropped.then_some(out)
}

/// A value of the wrong kind in one row (`id` a text, a torrent not an object): that row is left
/// out, the answer's other rows read.
#[derive(Debug)]
pub(crate) struct Kind(pub(crate) String);

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Kind {}

impl de::Error for Kind {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Kind(msg.to_string())
    }
}

/// A row's first value of the wrong kind; the row reads on to its end so the list stays whole.
#[derive(Default)]
pub(crate) struct Wrong(Option<String>);

impl Wrong {
    /// The value read, or the type's default with the first wrong kind kept.
    pub(crate) fn take<T: Default>(&mut self, read: Result<T, Kind>) -> T {
        read.unwrap_or_else(|Kind(why)| {
            self.0.get_or_insert(why);
            T::default()
        })
    }

    /// The value read, or the first wrong kind.
    pub(crate) fn end<T>(self, value: T) -> Result<T, Kind> {
        self.0.map_or(Ok(value), |why| Err(Kind(why)))
    }
}

/// A row of a list read field by field from its object.
pub(crate) trait Row: Default {
    /// What the row is, for one not an object (`a torrent`).
    const WHAT: &'static str;
    /// Reads key `k`'s value (lower case) into the row, a key the row does not hold skipped: a
    /// value of the wrong kind goes to `wrong`, only broken JSON is an error.
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A, wrong: &mut Wrong) -> Result<(), A::Error>;
}

/// One row read apart: its fields, or why it is left out (a value of the wrong kind, or not an
/// object). Never fails but on broken JSON, so the list around it reads on.
pub(crate) struct Each<T>(pub(crate) Result<T, String>);

impl<'de, T: Row> serde::Deserialize<'de> for Each<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let Both(row, why) = Both::<T>::deserialize(d)?;
        Ok(Each(why.map(|()| row)))
    }
}

/// One row read apart, kept with why it is left out (the type's default for one not an object):
/// for a row whose own rows are counted when it is left out (an AnimeBytes group's torrents).
pub(crate) struct Both<T>(pub(crate) T, pub(crate) Result<(), String>);

impl<'de, T: Row> serde::Deserialize<'de> for Both<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V<T>(std::marker::PhantomData<T>);
        impl<T: Row> V<T> {
            fn not_object<E>(what: &str) -> Result<Both<T>, E> {
                Ok(Both(T::default(), Err(format!("{} is not an object, {what}", T::WHAT))))
            }
        }
        impl<'de, T: Row> Visitor<'de> for V<T> {
            type Value = Both<T>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_unit<E>(self) -> Result<Both<T>, E> {
                Self::not_object("null")
            }
            fn visit_none<E>(self) -> Result<Both<T>, E> {
                Self::not_object("null")
            }
            fn visit_i64<E>(self, _: i64) -> Result<Both<T>, E> {
                Self::not_object("a number")
            }
            fn visit_u64<E>(self, _: u64) -> Result<Both<T>, E> {
                Self::not_object("a number")
            }
            fn visit_f64<E>(self, _: f64) -> Result<Both<T>, E> {
                Self::not_object("a number")
            }
            fn visit_bool<E>(self, _: bool) -> Result<Both<T>, E> {
                Self::not_object("a boolean")
            }
            fn visit_str<E>(self, _: &str) -> Result<Both<T>, E> {
                Self::not_object("a text")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Both<T>, A::Error> {
                while a.next_element::<IgnoredAny>()?.is_some() {}
                Self::not_object("a list")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Both<T>, A::Error> {
                let (mut row, mut wrong) = (T::default(), Wrong::default());
                while let Some(k) = key(&mut a)? {
                    row.field(&k, &mut a, &mut wrong)?;
                }
                Ok(Both(row, wrong.end(()).map_err(|Kind(why)| why)))
            }
        }
        d.deserialize_any(V(std::marker::PhantomData))
    }
}

/// A list of rows each read apart ([`Each`]); anything but a list fails (null too).
pub(crate) struct List<T>(pub(crate) Vec<Result<T, String>>);

impl<'de, T: Row> serde::Deserialize<'de> for List<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V<T>(std::marker::PhantomData<T>);
        impl<'de, T: Row> Visitor<'de> for V<T> {
            type Value = List<T>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                write!(f, "a list of {}s", T::WHAT.trim_start_matches("a "))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<List<T>, A::Error> {
                let mut out = Vec::with_capacity(a.size_hint().unwrap_or(0).min(256));
                while let Some(Each(t)) = a.next_element::<Each<T>>()? {
                    out.push(t);
                }
                Ok(List(out))
            }
        }
        d.deserialize_seq(V(std::marker::PhantomData))
    }
}

/// An object of `T` inside a row (a torrent's `status`, `imdb`), or null (none): its first value
/// of the wrong kind, or the object not an object, is the row's ([`Wrong::take`]).
pub(crate) struct Nested<T>(pub(crate) Result<Option<T>, Kind>);

impl<'de, T: Row> serde::Deserialize<'de> for Nested<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V<T>(std::marker::PhantomData<T>);
        impl<'de, T: Row> Visitor<'de> for V<T> {
            type Value = Nested<T>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_unit<E>(self) -> Result<Nested<T>, E> {
                Ok(Nested(Ok(None)))
            }
            fn visit_none<E>(self) -> Result<Nested<T>, E> {
                Ok(Nested(Ok(None)))
            }
            fn visit_i64<E>(self, _: i64) -> Result<Nested<T>, E> {
                Ok(not_object::<T>("a number"))
            }
            fn visit_u64<E>(self, _: u64) -> Result<Nested<T>, E> {
                Ok(not_object::<T>("a number"))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Nested<T>, E> {
                Ok(not_object::<T>("a number"))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Nested<T>, E> {
                Ok(not_object::<T>("a boolean"))
            }
            fn visit_str<E>(self, _: &str) -> Result<Nested<T>, E> {
                Ok(not_object::<T>("a text"))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Nested<T>, A::Error> {
                while a.next_element::<IgnoredAny>()?.is_some() {}
                Ok(not_object::<T>("a list"))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Nested<T>, A::Error> {
                let (mut row, mut wrong) = (T::default(), Wrong::default());
                while let Some(k) = key(&mut a)? {
                    row.field(&k, &mut a, &mut wrong)?;
                }
                Ok(Nested(wrong.end(Some(row))))
            }
        }
        fn not_object<T: Row>(what: &str) -> Nested<T> {
            Nested(Err(Kind(format!("{} is not an object, {what}", T::WHAT))))
        }
        d.deserialize_any(V(std::marker::PhantomData))
    }
}

/// A list of rows inside a row (an AnimeBytes group's torrents), each read apart ([`Each`]), or
/// null (none); anything else is a value of the wrong kind, the outer row's ([`Wrong::take`]).
pub(crate) struct NestedList<T>(pub(crate) Result<Option<Vec<Result<T, String>>>, Kind>);

impl<'de, T: Row> serde::Deserialize<'de> for NestedList<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V<T>(std::marker::PhantomData<T>);
        impl<'de, T: Row> Visitor<'de> for V<T> {
            type Value = NestedList<T>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_unit<E>(self) -> Result<NestedList<T>, E> {
                Ok(NestedList(Ok(None)))
            }
            fn visit_none<E>(self) -> Result<NestedList<T>, E> {
                Ok(NestedList(Ok(None)))
            }
            fn visit_i64<E>(self, _: i64) -> Result<NestedList<T>, E> {
                Ok(not_list::<T>("a number"))
            }
            fn visit_u64<E>(self, _: u64) -> Result<NestedList<T>, E> {
                Ok(not_list::<T>("a number"))
            }
            fn visit_f64<E>(self, _: f64) -> Result<NestedList<T>, E> {
                Ok(not_list::<T>("a number"))
            }
            fn visit_bool<E>(self, _: bool) -> Result<NestedList<T>, E> {
                Ok(not_list::<T>("a boolean"))
            }
            fn visit_str<E>(self, _: &str) -> Result<NestedList<T>, E> {
                Ok(not_list::<T>("a text"))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<NestedList<T>, A::Error> {
                while a.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(not_list::<T>("an object"))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<NestedList<T>, A::Error> {
                let mut out = Vec::with_capacity(a.size_hint().unwrap_or(0).min(256));
                while let Some(Each(t)) = a.next_element::<Each<T>>()? {
                    out.push(t);
                }
                Ok(NestedList(Ok(Some(out))))
            }
        }
        fn not_list<T: Row>(what: &str) -> NestedList<T> {
            NestedList(Err(Kind(format!(
                "a list of {}s is not a list, {what}",
                T::WHAT.trim_start_matches("a ").trim_start_matches("an ")
            ))))
        }
        d.deserialize_any(V(std::marker::PhantomData))
    }
}

/// A list of texts (or nulls), or null; anything else is a value of the wrong kind, kept so the
/// row around it is left out and the list reads on.
pub(crate) struct Texts(pub(crate) Result<Option<Vec<Option<String>>>, Kind>);

impl<'de> serde::Deserialize<'de> for Texts {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Texts;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a list of texts")
            }
            fn visit_unit<E>(self) -> Result<Texts, E> {
                Ok(Texts(Ok(None)))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Texts, E> {
                Ok(not_list())
            }
            fn visit_i64<E>(self, _: i64) -> Result<Texts, E> {
                Ok(not_list())
            }
            fn visit_u64<E>(self, _: u64) -> Result<Texts, E> {
                Ok(not_list())
            }
            fn visit_f64<E>(self, _: f64) -> Result<Texts, E> {
                Ok(not_list())
            }
            fn visit_str<E>(self, _: &str) -> Result<Texts, E> {
                Ok(not_list())
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Texts, A::Error> {
                while a.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(not_list())
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Texts, A::Error> {
                let (mut out, mut w) = (Vec::new(), Wrong::default());
                while let Some(x) = a.next_element::<Strict>()? {
                    out.push(w.take(x.text("a list's item")));
                }
                Ok(Texts(w.end(Some(out))))
            }
        }
        fn not_list() -> Texts {
            Texts(Err(Kind("a list of texts is not a list".into())))
        }
        d.deserialize_any(V)
    }
}

/// A field's type as read from its JSON value with the conversions of the reader `V`
/// ([`Strict`], [`Lenient`]).
pub(crate) trait Read<V>: Sized {
    /// The value, or a value of the wrong kind; the outer error is broken JSON.
    fn read<'de, A: MapAccess<'de>>(a: &mut A, k: &str) -> Result<Result<Self, Kind>, A::Error>;
}

macro_rules! read_by {
    ($v:ty { $($t:ty => $m:ident),* $(,)? }) => {$(
        impl Read<$v> for $t {
            fn read<'de, A: MapAccess<'de>>(a: &mut A, k: &str) -> Result<Result<Self, Kind>, A::Error> {
                Ok(a.next_value::<$v>()?.$m(k))
            }
        }
    )*};
}

read_by!(Strict { Option<String> => text, i64 => int64, i32 => int32, u32 => uint32, f64 => double, bool => boolean });
read_by!(Lenient { Option<String> => text, Option<i32> => int32 });

/// A nullable whole number (.NET's `int?`).
impl Read<Strict> for Option<i32> {
    fn read<'de, A: MapAccess<'de>>(a: &mut A, k: &str) -> Result<Result<Self, Kind>, A::Error> {
        Ok(match a.next_value::<Strict>()? {
            Strict::Null => Ok(None),
            v => v.int32(k).map(Some),
        })
    }
}

/// A list of rows each read apart ([`List`]), or null; anything else fails.
impl<V, T: Row> Read<V> for Option<Vec<Result<T, String>>> {
    fn read<'de, A: MapAccess<'de>>(a: &mut A, _: &str) -> Result<Result<Self, Kind>, A::Error> {
        Ok(Ok(a.next_value::<Option<List<T>>>()?.map(|l| l.0)))
    }
}

/// An object inside a row ([`Nested`]).
impl<V, T: Row> Read<V> for Option<T> {
    fn read<'de, A: MapAccess<'de>>(a: &mut A, _: &str) -> Result<Result<Self, Kind>, A::Error> {
        Ok(a.next_value::<Nested<T>>()?.0)
    }
}

/// A list of texts inside a row ([`Texts`]).
impl<V> Read<V> for Option<Vec<Option<String>>> {
    fn read<'de, A: MapAccess<'de>>(a: &mut A, _: &str) -> Result<Result<Self, Kind>, A::Error> {
        Ok(a.next_value::<Texts>()?.0)
    }
}

/// A value of the wrong kind as an error of the reader `E`.
pub(crate) fn fail<T, E: de::Error>(read: Result<T, Kind>) -> Result<T, E> {
    read.map_err(|Kind(why)| E::custom(why))
}

/// Reads a struct's fields from a JSON object by their keys, written in lower case and matched
/// without case ([`key`]): each field's conversion is chosen by its type ([`Read`] for the
/// reader named after `via`), other keys are skipped. `"<key>" => _: <type>` checks a value the
/// struct does not keep. The struct is `Default`, its value for a missing key. The forms:
/// - `Row <type> "<what>" via <reader> { .. }`: a [`Row`], a value of the wrong kind leaving the
///   row out;
/// - `Item <type> "<what>" in "<list>" via <reader> { .. }`: an [`Item`], a value of the wrong
///   kind failing the item;
/// - `Object <type> "<expecting>" via <reader> { .. }`: the type deserializes from an object
///   (`Option` of it also from null), a value of the wrong kind failing it.
macro_rules! strict_fields {
    (@set $s:ident, _: $t:ty, $v:expr) => {{
        let _: $t = $v;
    }};
    (@set $s:ident, $f:ident, $v:expr) => {
        $s.$f = $v
    };
    (Row $ty:ident $what:literal via $r:ty { $($k:literal => $f:tt $(: $t:ty)?),* $(,)? }) => {
        impl $crate::strict::Row for $ty {
            const WHAT: &'static str = $what;
            fn field<'de, A: serde::de::MapAccess<'de>>(
                &mut self,
                k: &str,
                a: &mut A,
                w: &mut $crate::strict::Wrong,
            ) -> Result<(), A::Error> {
                let s = self;
                match k {
                    $($k => $crate::strict::strict_fields!(
                        @set s, $f $(: $t)?, w.take(<_ as $crate::strict::Read<$r>>::read(a, k)?)
                    ),)*
                    _ => {
                        a.next_value::<serde::de::IgnoredAny>()?;
                    }
                }
                Ok(())
            }
        }
    };
    (Item $ty:ident $what:literal in $list:literal via $r:ty { $($k:literal => $f:tt $(: $t:ty)?),* $(,)? }) => {
        impl $crate::strict::Item for $ty {
            const LIST: &'static str = $list;
            const WHAT: &'static str = $what;
            fn field<'de, A: serde::de::MapAccess<'de>>(&mut self, k: &str, a: &mut A) -> Result<(), A::Error> {
                let s = self;
                match k {
                    $($k => $crate::strict::strict_fields!(
                        @set s, $f $(: $t)?, $crate::strict::fail(<_ as $crate::strict::Read<$r>>::read(a, k)?)?
                    ),)*
                    _ => {
                        a.next_value::<serde::de::IgnoredAny>()?;
                    }
                }
                Ok(())
            }
        }
    };
    (Object $ty:ident $what:literal via $r:ty { $($k:literal => $f:tt $(: $t:ty)?),* $(,)? }) => {
        impl<'de> serde::Deserialize<'de> for $ty {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct V;
                impl<'de> serde::de::Visitor<'de> for V {
                    type Value = $ty;
                    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                        f.write_str($what)
                    }
                    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut a: A) -> Result<$ty, A::Error> {
                        let mut s = <$ty>::default();
                        while let Some(k) = $crate::strict::key(&mut a)? {
                            match k.as_str() {
                                $($k => $crate::strict::strict_fields!(
                                    @set s,
                                    $f $(: $t)?,
                                    $crate::strict::fail(<_ as $crate::strict::Read<$r>>::read(&mut a, &k)?)?
                                ),)*
                                _ => {
                                    a.next_value::<serde::de::IgnoredAny>()?;
                                }
                            }
                        }
                        Ok(s)
                    }
                }
                d.deserialize_map(V)
            }
        }
        impl<V> $crate::strict::Read<V> for Option<$ty> {
            fn read<'de, A: serde::de::MapAccess<'de>>(
                a: &mut A,
                _: &str,
            ) -> Result<Result<Self, $crate::strict::Kind>, A::Error> {
                Ok(Ok(a.next_value()?))
            }
        }
    };
}

pub(crate) use strict_fields;

#[cfg(test)]
mod tests {
    use super::*;

    /// What the replays do not send: comments, one left open at the end.
    #[test]
    fn comments_outside_strings_are_dropped() {
        let rows: [(&[u8], &[u8]); 4] = [
            (b"{/*c*/\"a\":1}", b"{ \"a\":1}"),
            (b"{\"a\":1}// tail\n", b"{\"a\":1} \n"),
            (b"{\"a\":1}// open", b"{\"a\":1} "),
            (b"{\"a\":1}/* open", b"{\"a\":1} "),
        ];
        for (body, want) in rows {
            assert_eq!(without_comments(body).as_deref(), Some(want), "{}", String::from_utf8_lossy(body));
        }
    }
}

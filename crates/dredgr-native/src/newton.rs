//! JSON values as Newtonsoft hands them to the typed properties of Prowlarr's classes, read
//! one object at a time so a value one row cannot take leaves out that row only:
//! the Gazelle base's trackers (GreatPosterWall, Redacted).

use std::fmt;

use serde::de::{Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

use crate::lenient::{parse_int32, parse_int64};
use crate::strict::key;

/// A JSON value as Newtonsoft hands it to a typed property of Prowlarr's classes, converted by
/// the property's type ([`Newton::int32`], [`Newton::int64`], [`Newton::boolean`],
/// [`Newton::text`]). Missing is null; null is the type's default (Prowlarr's settings ignore
/// nulls; observed `id-null`, `seed-null`, `size-null`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Newton {
    #[default]
    Null,
    Int(i64),
    Float(f64),
    Bool(bool),
    Text(String),
    /// A list, an object, or a whole number beyond 64 bits.
    Other,
}

impl Newton {
    /// How an error names it.
    pub(crate) fn shown(&self) -> String {
        match self {
            Newton::Null => "null".into(),
            Newton::Int(n) => n.to_string(),
            Newton::Float(f) => f.to_string(),
            Newton::Bool(b) => b.to_string(),
            Newton::Text(t) => format!("{t:?}"),
            Newton::Other => "a list or an object".into(),
        }
    }

    pub(crate) fn wrong(&self, field: &str, what: &str) -> String {
        format!("`{field}` {} is not {what}", self.shown())
    }

    /// An `int`: a whole number in range, or a text `int.Parse` reads (empty is null); never a
    /// number with a fraction or exponent, `3.0` too (observed `seed-float`, `gid-float`,
    /// `id-big`, `edition-text`).
    pub(crate) fn int32(self, field: &str) -> Result<i32, String> {
        match &self {
            Newton::Null => Some(0),
            Newton::Int(n) => i32::try_from(*n).ok(),
            Newton::Text(t) if t.is_empty() => Some(0),
            Newton::Text(t) => parse_int32(t),
            _ => None,
        }
        .ok_or_else(|| self.wrong(field, "a 32-bit whole number"))
    }

    /// A `long`, converted as .NET's `Convert` does: a fraction rounded half to even (observed
    /// `size-float`: 5.5 is 6), a text by `long.Parse` (`size-text`), true as 1.
    pub(crate) fn int64(self, field: &str) -> Result<i64, String> {
        match &self {
            Newton::Null => Some(0),
            Newton::Int(n) => Some(*n),
            Newton::Float(f) => {
                Some(f.round_ties_even()).filter(|r| r.is_finite() && r.abs() < 9.2e18).map(|r| r as i64)
            }
            Newton::Bool(b) => Some(i64::from(*b)),
            Newton::Text(t) => parse_int64(t),
            Newton::Other => None,
        }
        .ok_or_else(|| self.wrong(field, "a whole number"))
    }

    /// A `bool`: a number other than 0 is true (observed `flag-number`), a text only `true` or
    /// `false` in any case (`neutral-text`; `flag-text` "1" fails).
    pub(crate) fn boolean(self, field: &str) -> Result<bool, String> {
        match &self {
            Newton::Null => Some(false),
            Newton::Bool(b) => Some(*b),
            Newton::Int(n) => Some(*n != 0),
            Newton::Float(f) => Some(*f != 0.0),
            Newton::Text(t) if t.is_empty() => Some(false),
            Newton::Text(t) => match t.trim().to_ascii_lowercase().as_str() {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            },
            Newton::Other => None,
        }
        .ok_or_else(|| self.wrong(field, "true or false"))
    }

    /// A `string`: numbers as the answer writes them (observed `file-number`, `res-number`,
    /// `free-number`; Redacted `gid-float`: `901.5`; a whole one with its `.0`, as `seed-float`
    /// and `year-float` fail `int.Parse`), `True` or `False` (assumed, .NET's); null is none.
    pub(crate) fn text(self, field: &str) -> Result<Option<String>, String> {
        match self {
            Newton::Null => Ok(None),
            Newton::Int(n) => Ok(Some(n.to_string())),
            Newton::Float(f) => Ok(Some(format!("{f:?}"))),
            Newton::Bool(b) => Ok(Some(if b { "True" } else { "False" }.into())),
            Newton::Text(t) => Ok(Some(t)),
            Newton::Other => Err(format!("`{field}` is not a text")),
        }
    }

    /// An `int?`: null (or an empty text) is none, anything else as [`Newton::int32`].
    pub(crate) fn int32_or_none(self, field: &str) -> Result<Option<i32>, String> {
        match &self {
            Newton::Null => Ok(None),
            Newton::Text(t) if t.is_empty() => Ok(None),
            _ => self.int32(field).map(Some),
        }
    }

    /// A `string` property that Prowlarr then reads with `int.Parse`: a whole number in range or
    /// a text of one (spaces around, a sign); null, an empty text, a number written with a
    /// fraction or exponent (`3.0`), `true` fail (observed Redacted `seed-null`, `seed-float`,
    /// `leech-big`, `year-null`, `year-float`; `year-spaced` read).
    pub(crate) fn parsed_int32(self, field: &str) -> Result<i32, String> {
        match &self {
            Newton::Int(n) => i32::try_from(*n).ok(),
            Newton::Text(t) => parse_int32(t),
            _ => None,
        }
        .ok_or_else(|| self.wrong(field, "a 32-bit whole number"))
    }

    /// As [`Newton::parsed_int32`] with `long.Parse` (observed Redacted `size-null`,
    /// `size-float`; `size-text`, `size-spaced` read).
    pub(crate) fn parsed_int64(self, field: &str) -> Result<i64, String> {
        match &self {
            Newton::Int(n) => Some(*n),
            Newton::Text(t) => parse_int64(t),
            _ => None,
        }
        .ok_or_else(|| self.wrong(field, "a whole number"))
    }
}

impl<'de> serde::Deserialize<'de> for Newton {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Newton;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_unit<E>(self) -> Result<Newton, E> {
                Ok(Newton::Null)
            }
            fn visit_none<E>(self) -> Result<Newton, E> {
                Ok(Newton::Null)
            }
            fn visit_i64<E>(self, v: i64) -> Result<Newton, E> {
                Ok(Newton::Int(v))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Newton, E> {
                Ok(i64::try_from(v).map_or(Newton::Other, Newton::Int))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Newton, E> {
                Ok(Newton::Float(v))
            }
            fn visit_bool<E>(self, v: bool) -> Result<Newton, E> {
                Ok(Newton::Bool(v))
            }
            fn visit_str<E>(self, v: &str) -> Result<Newton, E> {
                Ok(Newton::Text(v.to_string()))
            }
            fn visit_string<E>(self, v: String) -> Result<Newton, E> {
                Ok(Newton::Text(v))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Newton, A::Error> {
                while a.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Newton::Other)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Newton, A::Error> {
                while a.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Newton::Other)
            }
        }
        d.deserialize_any(V)
    }
}

/// The type of a property Prowlarr's class has and never uses: still converted, so a value it
/// cannot take fails as Prowlarr's (observed `edition-text`).
#[derive(Clone, Copy)]
pub(crate) enum Unused {
    Int32,
    Bool,
    Text,
    /// A `long` (Redacted's `maxSize`).
    Int64,
    /// A list of texts (`tags`).
    Texts,
    /// A list of objects whose `name`, `id` and `aliasid` are texts (Redacted's `artists`,
    /// observed `artists-text` failing, `artists-null` read).
    Artists,
    /// An `object` (`maxSize`): anything.
    Any,
}

impl Unused {
    /// Why the value cannot be read as this type.
    pub(crate) fn check(self, field: &str, v: Newton) -> Option<String> {
        match self {
            Unused::Int32 => v.int32(field).err(),
            Unused::Bool => v.boolean(field).err(),
            Unused::Int64 => v.int64(field).err(),
            Unused::Text => v.text(field).err(),
            Unused::Texts | Unused::Artists | Unused::Any => None,
        }
    }
}

/// Reads one unused property: its conversion's failure, if any (a list of texts read element by
/// element).
pub(crate) fn read_unused<'de, A: MapAccess<'de>>(
    a: &mut A,
    field: &str,
    kind: Unused,
) -> Result<Option<String>, A::Error> {
    Ok(match kind {
        Unused::Any => {
            a.next_value::<IgnoredAny>()?;
            None
        }
        Unused::Texts => a.next_value::<Texts>()?.0.map(|e| format!("`{field}`: {e}")),
        Unused::Artists => a.next_value::<Artists>()?.0.map(|e| format!("`{field}`: {e}")),
        kind => kind.check(field, a.next_value::<Newton>()?),
    })
}

/// Reads the value of key `k` (lower case) that `table` lists (`(key, name, type)`, the key in
/// lower case) as a property Prowlarr's class has and never uses: its conversion's failure, if
/// any ([`read_unused`]). A key the table does not list is skipped.
pub(crate) fn read_listed<'de, A: MapAccess<'de>>(
    a: &mut A,
    k: &str,
    table: &[(&str, &str, Unused)],
) -> Result<Option<String>, A::Error> {
    match table.iter().find(|(lower, ..)| *lower == k) {
        Some(&(_, name, kind)) => read_unused(a, name, kind),
        None => a.next_value::<IgnoredAny>().map(|_| None),
    }
}

/// Reads a struct's properties ([`Fields`]) by their keys, written in lower case: each field
/// with its own `Deserialize`, other keys skipped. `<G>` before the type makes it generic over
/// groups `G: Fields`. With `unused <table>` after the fields, a key the table lists is converted
/// as [`read_listed`] does and the first failure kept in the struct's `unused`.
macro_rules! newton_fields {
    (@other $s:ident, $a:ident, $k:ident) => {{
        $a.next_value::<serde::de::IgnoredAny>()?;
    }};
    (@other $s:ident, $a:ident, $k:ident, $table:expr) => {
        if let Some(e) = $crate::newton::read_listed($a, $k, $table)? {
            $s.unused.get_or_insert(e);
        }
    };
    (@impl [$($g:ident)?] $t:ty { $($k:literal => $f:ident),* } $($table:expr)?) => {
        impl$(<$g: $crate::newton::Fields>)? $crate::newton::Fields for $t {
            fn field<'de, A: serde::de::MapAccess<'de>>(&mut self, k: &str, a: &mut A) -> Result<(), A::Error> {
                let s = self;
                match k {
                    $($k => s.$f = a.next_value()?,)*
                    _ => $crate::newton::newton_fields!(@other s, a, k $(, $table)?),
                }
                Ok(())
            }
        }
    };
    (<$g:ident> $t:ty { $($k:literal => $f:ident),* $(,)? } $(unused $table:expr)?) => {
        $crate::newton::newton_fields!(@impl [$g] $t { $($k => $f),* } $($table)?);
    };
    ($t:ty { $($k:literal => $f:ident),* $(,)? } $(unused $table:expr)?) => {
        $crate::newton::newton_fields!(@impl [] $t { $($k => $f),* } $($table)?);
    };
}

pub(crate) use newton_fields;

/// A list of texts, or null: why it is not one.
pub(crate) struct Texts(Option<String>);

impl<'de> serde::Deserialize<'de> for Texts {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Texts;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a list of texts")
            }
            fn visit_unit<E>(self) -> Result<Texts, E> {
                Ok(Texts(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Texts, A::Error> {
                let mut bad = None;
                while let Some(v) = a.next_element::<Newton>()? {
                    if bad.is_none() {
                        bad = v.text("an element").err();
                    }
                }
                Ok(Texts(bad))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Texts, A::Error> {
                while a.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Texts(Some("an object, not a list".into())))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Texts, E> {
                Ok(Texts(Some("not a list".into())))
            }
            fn visit_i64<E>(self, _: i64) -> Result<Texts, E> {
                Ok(Texts(Some("not a list".into())))
            }
            fn visit_u64<E>(self, _: u64) -> Result<Texts, E> {
                Ok(Texts(Some("not a list".into())))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Texts, E> {
                Ok(Texts(Some("not a list".into())))
            }
            fn visit_str<E>(self, _: &str) -> Result<Texts, E> {
                Ok(Texts(Some("not a list".into())))
            }
        }
        d.deserialize_any(V)
    }
}

/// A list of artists, or null: why it is not one (an element that is no object, a `name`,
/// `id` or `aliasid` that is no text).
pub(crate) struct Artists(Option<String>);

/// One artist of [`Artists`]: why it cannot be read.
struct Artist(Option<String>);

impl<'de> serde::Deserialize<'de> for Artist {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Artist;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an artist")
            }
            fn visit_unit<E>(self) -> Result<Artist, E> {
                Ok(Artist(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Artist, A::Error> {
                let mut bad = None;
                while let Some(k) = key(&mut a)? {
                    if matches!(k.as_str(), "name" | "id" | "aliasid") {
                        let e = a.next_value::<Newton>()?.text(&k).err();
                        if bad.is_none() {
                            bad = e;
                        }
                    } else {
                        a.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(Artist(bad))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Artist, A::Error> {
                while a.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Artist(Some("an artist that is not an object".into())))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Artist, E> {
                Ok(Artist(Some("an artist that is not an object".into())))
            }
            fn visit_i64<E>(self, _: i64) -> Result<Artist, E> {
                Ok(Artist(Some("an artist that is not an object".into())))
            }
            fn visit_u64<E>(self, _: u64) -> Result<Artist, E> {
                Ok(Artist(Some("an artist that is not an object".into())))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Artist, E> {
                Ok(Artist(Some("an artist that is not an object".into())))
            }
            fn visit_str<E>(self, _: &str) -> Result<Artist, E> {
                Ok(Artist(Some("an artist that is not an object".into())))
            }
        }
        d.deserialize_any(V)
    }
}

impl<'de> serde::Deserialize<'de> for Artists {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Artists;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a list of artists")
            }
            fn visit_unit<E>(self) -> Result<Artists, E> {
                Ok(Artists(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Artists, A::Error> {
                let mut bad = None;
                while let Some(Artist(e)) = a.next_element::<Artist>()? {
                    if bad.is_none() {
                        bad = e;
                    }
                }
                Ok(Artists(bad))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Artists, A::Error> {
                while a.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Artists(Some("an object, not a list".into())))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Artists, E> {
                Ok(Artists(Some("not a list".into())))
            }
            fn visit_i64<E>(self, _: i64) -> Result<Artists, E> {
                Ok(Artists(Some("not a list".into())))
            }
            fn visit_u64<E>(self, _: u64) -> Result<Artists, E> {
                Ok(Artists(Some("not a list".into())))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Artists, E> {
                Ok(Artists(Some("not a list".into())))
            }
            fn visit_str<E>(self, _: &str) -> Result<Artists, E> {
                Ok(Artists(Some("not a list".into())))
            }
        }
        d.deserialize_any(V)
    }
}

/// An object read as `T`, null, or anything else.
#[derive(Default)]
pub(crate) enum Item<T> {
    Is(T),
    #[default]
    Null,
    Other,
}

/// A list of `T`, null (or missing), or anything else.
#[derive(Default)]
pub(crate) enum ListOf<T> {
    Items(Vec<Item<T>>),
    #[default]
    Null,
    Other,
}

/// Reads an object's properties into `T`.
pub(crate) trait Fields: Default {
    fn field<'de, A: MapAccess<'de>>(&mut self, k: &str, a: &mut A) -> Result<(), A::Error>;
}

impl<'de, T: Fields> serde::Deserialize<'de> for Item<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V<T>(std::marker::PhantomData<T>);
        impl<'de, T: Fields> Visitor<'de> for V<T> {
            type Value = Item<T>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object")
            }
            fn visit_unit<E>(self) -> Result<Item<T>, E> {
                Ok(Item::Null)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Item<T>, A::Error> {
                let mut t = T::default();
                while let Some(k) = key(&mut a)? {
                    t.field(&k, &mut a)?;
                }
                Ok(Item::Is(t))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Item<T>, A::Error> {
                while a.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Item::Other)
            }
            fn visit_bool<E>(self, _: bool) -> Result<Item<T>, E> {
                Ok(Item::Other)
            }
            fn visit_i64<E>(self, _: i64) -> Result<Item<T>, E> {
                Ok(Item::Other)
            }
            fn visit_u64<E>(self, _: u64) -> Result<Item<T>, E> {
                Ok(Item::Other)
            }
            fn visit_f64<E>(self, _: f64) -> Result<Item<T>, E> {
                Ok(Item::Other)
            }
            fn visit_str<E>(self, _: &str) -> Result<Item<T>, E> {
                Ok(Item::Other)
            }
        }
        d.deserialize_any(V(std::marker::PhantomData))
    }
}

impl<'de, T: Fields> serde::Deserialize<'de> for ListOf<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V<T>(std::marker::PhantomData<T>);
        impl<'de, T: Fields> Visitor<'de> for V<T> {
            type Value = ListOf<T>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a list")
            }
            fn visit_unit<E>(self) -> Result<ListOf<T>, E> {
                Ok(ListOf::Null)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<ListOf<T>, A::Error> {
                let mut out = Vec::new();
                while let Some(x) = a.next_element::<Item<T>>()? {
                    out.push(x);
                }
                Ok(ListOf::Items(out))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<ListOf<T>, A::Error> {
                while a.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(ListOf::Other)
            }
            fn visit_bool<E>(self, _: bool) -> Result<ListOf<T>, E> {
                Ok(ListOf::Other)
            }
            fn visit_i64<E>(self, _: i64) -> Result<ListOf<T>, E> {
                Ok(ListOf::Other)
            }
            fn visit_u64<E>(self, _: u64) -> Result<ListOf<T>, E> {
                Ok(ListOf::Other)
            }
            fn visit_f64<E>(self, _: f64) -> Result<ListOf<T>, E> {
                Ok(ListOf::Other)
            }
            fn visit_str<E>(self, _: &str) -> Result<ListOf<T>, E> {
                Ok(ListOf::Other)
            }
        }
        d.deserialize_any(V(std::marker::PhantomData))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_other_than_true_or_false_is_no_bool() {
        let rows: [(Newton, Option<bool>); 5] = [
            (Newton::Text("TRUE".into()), Some(true)),
            (Newton::Text(" false ".into()), Some(false)),
            (Newton::Text("1".into()), None),
            (Newton::Text("yes".into()), None),
            (Newton::Other, None),
        ];
        for (value, want) in rows {
            assert_eq!(value.boolean("f").ok(), want);
        }
    }
}

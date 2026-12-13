//! An answer read straight into the places a tracker's reader looks at, instead of
//! a whole `serde_json::Value` tree: texts borrowed from the answer, no key or map kept.
//!
//! What is accepted is exactly what `serde_json::from_slice::<Value>` accepts, with the same
//! errors at the same places: every value, skipped ones too, goes through `deserialize_any` as a
//! `Value` does (the same depth limit, UTF-8 and escape checks, keys decoded), and nothing here
//! raises an error of its own. A key given twice keeps its last value, as a `Value`'s map does.
//! A value of a kind the reader does not take is kept as the `Value` it would have been, so the
//! tracker's check can name it as before.

use std::borrow::Cow;
use std::marker::PhantomData;

use dredgr_engine::search::SearchError;
use serde::de::value::{MapAccessDeserializer, SeqAccessDeserializer};
use serde::de::{self, Deserialize, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Number, Value};

/// A value where a scalar is read: its kind as a `Value` would hold it.
#[derive(Debug)]
pub(crate) enum Field<'a> {
    Null,
    Bool(bool),
    /// A whole number a `Value` gives through `as_i64`.
    Int(i64),
    Text(Cow<'a, str>),
    /// Anything else: a number no `i64` holds, a list, an object.
    Other(Box<Value>),
}

impl Field<'_> {
    /// The `Value` it was read from, to name it in an error.
    pub(crate) fn to_value(&self) -> Value {
        match self {
            Field::Null => Value::Null,
            Field::Bool(b) => Value::Bool(*b),
            Field::Int(n) => Value::Number((*n).into()),
            Field::Text(t) => Value::String(t.to_string()),
            Field::Other(v) => (**v).clone(),
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Field::Text(t) => Some(t),
            _ => None,
        }
    }
}

/// A list where one is read, of elements read as `T`.
#[derive(Debug)]
pub(crate) enum List<T> {
    Null,
    Items(Vec<T>),
    /// Not a list (nor null).
    Other(Box<Value>),
}

/// An object where one is read, as `T`.
#[derive(Debug)]
pub(crate) enum Obj<T> {
    Is(T),
    /// Not an object.
    Other(Box<Value>),
}

/// An object where one is read, as its entries in the answer's order, a key given twice kept
/// twice (a `Value`'s map would sort them and keep the last).
#[derive(Debug)]
pub(crate) enum Entries<'a, T> {
    Is(Vec<(Cow<'a, str>, T)>),
    /// Not an object (null included).
    Other(Box<Value>),
}

impl<'a> Entries<'a, Field<'a>> {
    /// The `Value` a `Value` read would have made of it.
    pub(crate) fn to_value(&self) -> Value {
        match self {
            Entries::Is(e) => Value::Object(e.iter().map(|(k, v)| (k.to_string(), v.to_value())).collect()),
            Entries::Other(v) => (**v).clone(),
        }
    }

    /// The values a `Value`'s map keeps: each key's last.
    pub(crate) fn kept(&self) -> impl Iterator<Item = &Field<'a>> {
        let e = match self {
            Entries::Is(e) => &e[..],
            Entries::Other(_) => &[],
        };
        e.iter().enumerate().filter(|(i, (k, _))| !e[i + 1..].iter().any(|(k2, _)| k2 == k)).map(|(_, (_, v))| v)
    }
}

/// What a value at a place becomes, by its kind.
pub(crate) trait Shape<'de>: Sized {
    fn scalar(f: Field<'de>) -> Self;
    fn seq<A: SeqAccess<'de>>(a: A) -> Result<Self, A::Error> {
        Ok(Self::scalar(Field::Other(Box::new(Value::deserialize(SeqAccessDeserializer::new(a))?))))
    }
    fn map<A: MapAccess<'de>>(a: A) -> Result<Self, A::Error> {
        Ok(Self::scalar(Field::Other(Box::new(Value::deserialize(MapAccessDeserializer::new(a))?))))
    }
}

/// An object's reader: its fields by name, the others skipped.
pub(crate) trait Object<'de>: Sized + Default {
    /// Read the value of `key` from `a` (with [`next`] or [`skip`]).
    fn field<A: MapAccess<'de>>(&mut self, key: &str, a: &mut A) -> Result<(), A::Error>;
}

impl<'de> Shape<'de> for Field<'de> {
    fn scalar(f: Field<'de>) -> Self {
        f
    }
}

impl<'de, T: Shape<'de>> Shape<'de> for List<T> {
    fn scalar(f: Field<'de>) -> Self {
        match f {
            Field::Null => List::Null,
            f => List::Other(Box::new(f.to_value())),
        }
    }
    fn seq<A: SeqAccess<'de>>(mut a: A) -> Result<Self, A::Error> {
        let mut items = Vec::new();
        while let Some(t) = a.next_element_seed(Seed::<T>(PhantomData))? {
            items.push(t);
        }
        Ok(List::Items(items))
    }
}

impl<'de, T: Object<'de>> Shape<'de> for Obj<T> {
    fn scalar(f: Field<'de>) -> Self {
        Obj::Other(Box::new(f.to_value()))
    }
    fn map<A: MapAccess<'de>>(mut a: A) -> Result<Self, A::Error> {
        let mut o = T::default();
        while let Some(key) = a.next_key_seed(Seed::<Key<'de>>(PhantomData))? {
            o.field(&key.0, &mut a)?;
        }
        Ok(Obj::Is(o))
    }
}

impl<'de, T: Shape<'de>> Shape<'de> for Entries<'de, T> {
    fn scalar(f: Field<'de>) -> Self {
        Entries::Other(Box::new(f.to_value()))
    }
    fn map<A: MapAccess<'de>>(mut a: A) -> Result<Self, A::Error> {
        let mut e = Vec::new();
        while let Some(key) = a.next_key_seed(Seed::<Key<'de>>(PhantomData))? {
            e.push((key.0, a.next_value_seed(Seed::<T>(PhantomData))?));
        }
        Ok(Entries::Is(e))
    }
}

/// A key, borrowed where it has no escapes.
struct Key<'a>(Cow<'a, str>);

impl<'de> Shape<'de> for Key<'de> {
    fn scalar(f: Field<'de>) -> Self {
        match f {
            Field::Text(t) => Key(t),
            // A JSON key is always a string; serde_json gives nothing else here.
            _ => Key(Cow::Borrowed("")),
        }
    }
}

/// A value nobody reads, parsed as a `Value` would be and dropped.
struct Skip;

impl<'de> Shape<'de> for Skip {
    fn scalar(_: Field<'de>) -> Self {
        Skip
    }
    fn seq<A: SeqAccess<'de>>(mut a: A) -> Result<Self, A::Error> {
        while a.next_element_seed(Seed::<Skip>(PhantomData))?.is_some() {}
        Ok(Skip)
    }
    fn map<A: MapAccess<'de>>(mut a: A) -> Result<Self, A::Error> {
        while a.next_key_seed(Seed::<Skip>(PhantomData))?.is_some() {
            a.next_value_seed(Seed::<Skip>(PhantomData))?;
        }
        Ok(Skip)
    }
}

/// The value of the current key as `T`.
pub(crate) fn next<'de, T: Shape<'de>, A: MapAccess<'de>>(a: &mut A) -> Result<T, A::Error> {
    a.next_value_seed(Seed::<T>(PhantomData))
}

/// The value of the current key, read and dropped.
pub(crate) fn skip<'de, A: MapAccess<'de>>(a: &mut A) -> Result<(), A::Error> {
    a.next_value_seed(Seed::<Skip>(PhantomData)).map(|_| ())
}

/// Writes a struct's [`Object`]: each key's value read with [`next`] into `Some` of its field,
/// other keys skipped. Keys match as written, or without ASCII case after `nocase`. `slots
/// <fn>` first puts the value of a key that `<fn>` gives a place into that place of the array
/// field `f`; `<field>[<n>]` is place `n` of an array field.
macro_rules! object_fields {
    ($t:ident $(slots $slot:ident)? { $($k:literal => $f:ident $([$i:literal])?),* $(,)? }) => {
        impl<'de> $crate::shape::Object<'de> for $t<'de> {
            fn field<A: serde::de::MapAccess<'de>>(&mut self, key: &str, a: &mut A) -> Result<(), A::Error> {
                $(if let Some(i) = $slot(key) {
                    self.f[i] = Some($crate::shape::next(a)?);
                    return Ok(());
                })?
                match key {
                    $($k => self.$f $([$i])? = Some($crate::shape::next(a)?),)*
                    _ => $crate::shape::skip(a)?,
                }
                Ok(())
            }
        }
    };
    ($t:ident nocase { $($k:literal => $f:ident),* $(,)? }) => {
        impl<'de> $crate::shape::Object<'de> for $t<'de> {
            fn field<A: serde::de::MapAccess<'de>>(&mut self, key: &str, a: &mut A) -> Result<(), A::Error> {
                $(if key.eq_ignore_ascii_case($k) {
                    self.$f = Some($crate::shape::next(a)?);
                    return Ok(());
                })*
                $crate::shape::skip(a)
            }
        }
    };
}

pub(crate) use object_fields;

/// A whole answer as `T`, or serde_json's error where `from_slice::<Value>` gives it. The body
/// is checked as UTF-8 at once and read as text, which spares serde_json checking each string
/// again. A body that is not UTF-8 is never JSON to serde_json (a byte above 127 outside a
/// string is a syntax error, inside one a bad code point): its error is the one a `Value` read
/// stops at, an earlier syntax error included.
pub(crate) fn from_slice<'de, T: Shape<'de>>(body: &'de [u8]) -> Result<T, serde_json::Error> {
    let Ok(text) = std::str::from_utf8(body) else {
        return Err(serde_json::from_slice::<Value>(body)
            .err()
            .unwrap_or_else(|| de::Error::custom("the answer is not UTF-8")));
    };
    let mut de = serde_json::Deserializer::from_str(text);
    let t = Seed::<T>(PhantomData).deserialize(&mut de)?;
    de.end()?;
    Ok(t)
}

struct Seed<T>(PhantomData<T>);

impl<'de, T: Shape<'de>> DeserializeSeed<'de> for Seed<T> {
    type Value = T;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<T, D::Error> {
        d.deserialize_any(self)
    }
}

/// The calls `Value`'s own visitor gets, turned into `T`.
impl<'de, T: Shape<'de>> Visitor<'de> for Seed<T> {
    type Value = T;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("any valid JSON value")
    }
    fn visit_unit<E: de::Error>(self) -> Result<T, E> {
        Ok(T::scalar(Field::Null))
    }
    fn visit_none<E: de::Error>(self) -> Result<T, E> {
        Ok(T::scalar(Field::Null))
    }
    fn visit_bool<E: de::Error>(self, b: bool) -> Result<T, E> {
        Ok(T::scalar(Field::Bool(b)))
    }
    fn visit_i64<E: de::Error>(self, n: i64) -> Result<T, E> {
        Ok(T::scalar(Field::Int(n)))
    }
    fn visit_u64<E: de::Error>(self, n: u64) -> Result<T, E> {
        Ok(T::scalar(i64::try_from(n).map_or_else(|_| Field::Other(Box::new(Value::Number(n.into()))), Field::Int)))
    }
    fn visit_f64<E: de::Error>(self, n: f64) -> Result<T, E> {
        Ok(T::scalar(Field::Other(Box::new(Number::from_f64(n).map_or(Value::Null, Value::Number)))))
    }
    fn visit_borrowed_str<E: de::Error>(self, s: &'de str) -> Result<T, E> {
        Ok(T::scalar(Field::Text(Cow::Borrowed(s))))
    }
    fn visit_str<E: de::Error>(self, s: &str) -> Result<T, E> {
        Ok(T::scalar(Field::Text(Cow::Owned(s.to_string()))))
    }
    fn visit_string<E: de::Error>(self, s: String) -> Result<T, E> {
        Ok(T::scalar(Field::Text(Cow::Owned(s))))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, a: A) -> Result<T, A::Error> {
        T::seq(a)
    }
    fn visit_map<A: MapAccess<'de>>(self, a: A) -> Result<T, A::Error> {
        T::map(a)
    }
}

/// A number as .NET writes it (`2019`, `1.5`; `11.0` is `11`).
pub(crate) fn number_text(n: &serde_json::Number) -> String {
    match n.as_f64() {
        Some(f) if n.is_f64() && f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", f as i64),
        _ => n.to_string(),
    }
}

/// `Value<string>`: a text as it is, a number as .NET writes it, a boolean `True` or `False`;
/// missing or null is none; a list or an object fails.
pub(crate) fn text<'a>(v: Option<&'a Field>, field: &str) -> Result<Option<Cow<'a, str>>, SearchError> {
    match v {
        None | Some(Field::Null) => Ok(None),
        Some(Field::Text(s)) => Ok(Some(Cow::Borrowed(s))),
        Some(Field::Int(n)) => Ok(Some(Cow::Owned(n.to_string()))),
        Some(Field::Bool(b)) => Ok(Some(Cow::Borrowed(if *b { "True" } else { "False" }))),
        Some(Field::Other(v)) => match &**v {
            Value::Number(n) => Ok(Some(Cow::Owned(number_text(n)))),
            other => Err(SearchError::Row(format!("`{field}` is {}, not a text", crate::shared::kind(other)))),
        },
    }
}

/// `Value<long>` and `Value<int>` (`Convert.ChangeType`): missing is 0; a number (a fraction
/// rounded half to even), a text as `long.Parse` reads it (spaces around, a sign), `true` 1 and
/// `false` 0; null, an empty text, any other text, a list or an object fail, as does a number
/// out of range.
pub(crate) fn whole(v: Option<&Field>, field: &str, range: fn(i64) -> bool) -> Result<i64, SearchError> {
    let bad = |why: &str| SearchError::Row(format!("`{field}` {why}"));
    let n = match v {
        None => Some(0),
        Some(Field::Null) => return Err(bad("is null")),
        Some(Field::Bool(b)) => Some(i64::from(*b)),
        Some(Field::Int(n)) => Some(*n),
        Some(Field::Text(s)) => crate::lenient::parse_int64(s),
        Some(Field::Other(v)) => match &**v {
            Value::Number(n) => n
                .as_f64()
                .filter(|_| n.is_f64())
                .map(f64::round_ties_even)
                .filter(|r| r.abs() < 9.2e18)
                .map(|r| r as i64),
            other => return Err(bad(&format!("is {}", crate::shared::kind(other)))),
        },
    };
    n.filter(|&n| range(n)).ok_or_else(|| bad("is not a whole number in range"))
}

/// `Value<int>`: [`whole`] within 32 bits.
pub(crate) fn int(v: Option<&Field>, field: &str) -> Result<i32, SearchError> {
    whole(v, field, |n| i32::try_from(n).is_ok()).map(|n| n as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Everything read, kept as a `Value` again: equal to serde_json's own `Value` of the text.
    struct Tree(Value);
    impl<'de> Shape<'de> for Tree {
        fn scalar(f: Field<'de>) -> Self {
            Tree(f.to_value())
        }
        fn seq<A: SeqAccess<'de>>(mut a: A) -> Result<Self, A::Error> {
            let mut v = Vec::new();
            while let Some(Tree(t)) = a.next_element_seed(Seed::<Tree>(PhantomData))? {
                v.push(t);
            }
            Ok(Tree(Value::Array(v)))
        }
    }

    #[derive(Default)]
    struct Pick<'a> {
        a: Option<Field<'a>>,
    }
    object_fields!(Pick { "a" => a });

    /// Accepted and refused as `Value` is, with its error (the place included), skipped parts
    /// too: the depth limit, bad UTF-8, a lone surrogate, trailing text; a key given twice keeps
    /// its last value; numbers sorted into kinds as `as_i64` does.
    #[test]
    fn reads_what_value_reads() {
        let deep = |n: usize| format!("{{\"a\":1,\"z\":{}{}}}", "[".repeat(n), "]".repeat(n));
        let texts: Vec<Vec<u8>> = [
            r#"{"a":"x\/y","b":[1,-2,3.5,18446744073709551615,-0,1e3,{"c":null}],"a":true}"#.to_string(),
            r#"{"a":9223372036854775807,"b":"\ud800"}"#.to_string(),
            r#"{"a":1} x"#.to_string(),
            r#"{"a":1,}"#.to_string(),
            r#"{"a":[]}"#.to_string(),
            deep(126),
            deep(127),
            deep(300),
        ]
        .into_iter()
        .map(String::into_bytes)
        .chain([b"{\"a\":1,\"z\":\"\xff\"}".to_vec(), b"{\"a\":1,\"\xfe\":2}".to_vec()])
        .collect();
        for text in &texts {
            let want = serde_json::from_slice::<Value>(text).map_err(|e| e.to_string());
            assert_eq!(
                from_slice::<Tree>(text).map(|t| t.0).map_err(|e| e.to_string()),
                want,
                "{}",
                String::from_utf8_lossy(text)
            );
            let picked = from_slice::<Obj<Pick>>(text).map_err(|e| e.to_string());
            match (want, picked) {
                (Ok(v), Ok(Obj::Is(p))) => assert_eq!(p.a.map(|f| f.to_value()), v.get("a").cloned()),
                (Err(w), Err(p)) => assert_eq!(p, w),
                (w, p) => panic!("{w:?} against {:?}", p.is_ok()),
            }
        }
        let kinds = from_slice::<List<Field>>(b"[1,-1,9223372036854775808,1.0,\"t\",null,true]").expect("read");
        let List::Items(k) = kinds else { panic!("a list") };
        assert!(matches!(
            k[..],
            [
                Field::Int(1),
                Field::Int(-1),
                Field::Other(_),
                Field::Other(_),
                Field::Text(Cow::Borrowed("t")),
                Field::Null,
                Field::Bool(true)
            ]
        ));
        assert!(matches!(from_slice::<Obj<Pick>>(b"[1]").expect("read"), Obj::Other(v) if v.is_array()));
        let text = br#"{"b":1,"a":[2],"b":"x"}"#;
        let e = from_slice::<Entries<Field>>(text).expect("read");
        let Entries::Is(items) = &e else { panic!("an object") };
        assert_eq!(items.iter().map(|(k, _)| &**k).collect::<Vec<_>>(), ["b", "a", "b"]);
        assert_eq!(e.to_value(), serde_json::from_slice::<Value>(text).expect("JSON"));
        assert_eq!(e.kept().map(Field::to_value).collect::<Vec<_>>(), [serde_json::json!([2]), serde_json::json!("x")]);
        assert!(matches!(from_slice::<Entries<Field>>(b"null").expect("read"), Entries::Other(v) if v.is_null()));
    }
}

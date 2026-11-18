//! JSON values as System.Text.Json reads them into Prowlarr's classes for the trackers it reads
//! with its `STJson` (observed BeyondHD, NT-f; FileList, NT-g): no text for a number, no number
//! for a text, numbers for booleans, keys without case.

use std::fmt;

use serde::de::{self, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

/// A JSON value as System.Text.Json reads it into Prowlarr's classes (observed, the variant
/// groups): a text only from a text or null; a whole number only from a JSON number without a
/// fraction, in range, never null (`seeders-float`, `seeders-text`, `size-null`,
/// `leechers-big`); a boolean from `true`, `false`, `1` or `0` (`freeleech-1`, `promo25-0`;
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

    /// A number of any kind (.NET's `double`), never null or a text.
    pub(crate) fn double<E: de::Error>(self, k: &str) -> Result<f64, E> {
        match self {
            Strict::Int(n) => Ok(n as f64),
            Strict::Float(f) => Ok(f),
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


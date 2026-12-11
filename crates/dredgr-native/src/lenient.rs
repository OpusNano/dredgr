//! JSON values as Prowlarr's readers (Newtonsoft's conversions) take them, shared by the native
//! trackers whose answers it reads into typed classes (BroadcasTheNet, HDBits): whole numbers
//! from numbers or texts, texts from texts or numbers, and what fails the search.

use std::fmt;

use serde::de::{self, Deserializer, IgnoredAny, MapAccess, Visitor};

/// A whole number as .NET's `int.Parse` reads it (spaces around, a sign).
pub(crate) fn parse_int32(t: &str) -> Option<i32> {
    let t = t.trim_matches(|c: char| matches!(c, ' ' | '\t'..='\r'));
    t.strip_prefix('+').unwrap_or(t).parse::<i32>().ok().filter(|_| !t.starts_with("+-") && !t.starts_with("++"))
}

pub(crate) fn parse_int64(t: &str) -> Option<i64> {
    let t = t.trim_matches(|c: char| matches!(c, ' ' | '\t'..='\r'));
    t.strip_prefix('+').unwrap_or(t).parse::<i64>().ok().filter(|_| !t.starts_with("+-") && !t.starts_with("++"))
}

/// A value as Prowlarr's reader converts it: whole numbers from a number (a fraction rounded
/// half to even, observed `time-float`) or a text (`int.Parse`; empty is none, observed
/// `seeders-empty`, `group-empty`; anything else fails, `size-text`, `size-float`); texts from a
/// text, a number (`hash-number`) or `true`/`false` (written `True`/`False`, observed HDBits
/// `freeleech-bool`); null is none.
pub(crate) enum Lenient {
    None,
    Int(i64),
    Text(String),
    Bool(bool),
    /// A value of a kind no field takes (an object, a list) or a number out of range.
    Bad,
}

impl<'de> serde::Deserialize<'de> for Lenient {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Lenient;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_unit<E>(self) -> Result<Lenient, E> {
                Ok(Lenient::None)
            }
            fn visit_none<E>(self) -> Result<Lenient, E> {
                Ok(Lenient::None)
            }
            fn visit_i64<E>(self, v: i64) -> Result<Lenient, E> {
                Ok(Lenient::Int(v))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Lenient, E> {
                Ok(i64::try_from(v).map_or(Lenient::Bad, Lenient::Int))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Lenient, E> {
                let r = v.round_ties_even();
                Ok(if r.is_finite() && r.abs() < 9.2e18 { Lenient::Int(r as i64) } else { Lenient::Bad })
            }
            fn visit_bool<E>(self, v: bool) -> Result<Lenient, E> {
                Ok(Lenient::Bool(v))
            }
            fn visit_str<E>(self, v: &str) -> Result<Lenient, E> {
                Ok(Lenient::Text(v.to_string()))
            }
            fn visit_string<E>(self, v: String) -> Result<Lenient, E> {
                Ok(Lenient::Text(v))
            }
            fn visit_seq<A: de::SeqAccess<'de>>(self, mut a: A) -> Result<Lenient, A::Error> {
                while a.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Lenient::Bad)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Lenient, A::Error> {
                while a.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Lenient::Bad)
            }
        }
        d.deserialize_any(V)
    }
}

impl Lenient {
    pub(crate) fn int<E: de::Error>(self, field: &str, range: fn(i64) -> bool) -> Result<Option<i64>, E> {
        let n = match self {
            Lenient::None => return Ok(None),
            Lenient::Int(n) => Some(n),
            Lenient::Text(t) if t.is_empty() => return Ok(None),
            Lenient::Text(t) => parse_int64(&t),
            Lenient::Bool(_) | Lenient::Bad => None,
        };
        n.filter(|&n| range(n))
            .map(Some)
            .ok_or_else(|| E::custom(format!("`{field}` is not a whole number the API sends")))
    }

    pub(crate) fn int32<E: de::Error>(self, field: &str) -> Result<Option<i32>, E> {
        self.int(field, |n| i32::try_from(n).is_ok()).map(|n| n.map(|n| n as i32))
    }

    pub(crate) fn int64<E: de::Error>(self, field: &str) -> Result<Option<i64>, E> {
        self.int(field, |_| true)
    }

    /// A value a field cannot be without: null, and an empty text, fail the search (a number of
    /// Prowlarr's class that is not nullable, observed HDBits `seeders-null`, `size-null`).
    pub(crate) fn present<E: de::Error>(self, field: &str) -> Result<Lenient, E> {
        match self {
            Lenient::None => Err(E::custom(format!("`{field}` is null"))),
            Lenient::Text(t) if t.is_empty() => Err(E::custom(format!("`{field}` is empty"))),
            v => Ok(v),
        }
    }

    /// A whole number of 32 bits without a sign (a negative one fails, observed HDBits
    /// `times-neg`, `comments-neg`).
    pub(crate) fn uint32<E: de::Error>(self, field: &str) -> Result<Option<u32>, E> {
        self.int(field, |n| u32::try_from(n).is_ok()).map(|n| n.map(|n| n as u32))
    }

    pub(crate) fn text<E: de::Error>(self, field: &str) -> Result<Option<String>, E> {
        match self {
            Lenient::None => Ok(None),
            Lenient::Int(n) => Ok(Some(n.to_string())),
            Lenient::Text(t) => Ok(Some(t)),
            Lenient::Bool(b) => Ok(Some(if b { "True" } else { "False" }.to_string())),
            Lenient::Bad => Err(E::custom(format!("`{field}` is not a text the API sends"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bool_is_read_as_the_text_dot_net_writes_and_a_list_is_no_text() {
        assert!(Lenient::Bad.text::<crate::strict::Kind>("f").is_err());
        let rows = [(true, "True"), (false, "False")];
        for (b, want) in rows {
            assert_eq!(Lenient::Bool(b).text::<crate::strict::Kind>("f").ok().flatten().as_deref(), Some(want));
        }
    }
}

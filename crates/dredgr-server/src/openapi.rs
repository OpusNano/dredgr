//! OpenAPI 3.1 for dredgr's own API (`/dredgr/v1/`), generated from the handler types.
//!
//! A type the API sends implements [`Schema`]: [`api_object!`] declares a struct and derives both
//! its JSON (camelCase names, through serde) and its schema (from the same fields and their doc
//! comments), so the two cannot drift apart. The route table in [`crate::native`] names each
//! handler's answer type, which the compiler checks against the handler, and the document is
//! built from that table (`document`); the router dispatches from the same table, so every
//! route is described and nothing undescribed is routed.
//!
//! The document is built by the tests, not by the server: `native::tests` compare it with the
//! committed `src/openapi.json`, which the server serves as text, and rewrite that file when
//! asked (`DREDGR_WRITE_OPENAPI=1 cargo test -p dredgr-server --lib native`). So the binary
//! carries the document's text and none of the code that builds it; the text deflated,
//! `src/openapi.json.deflate`, written and checked with it.

use serde_json::{Map, Value, json};

/// The component schemas a document refers to, by name, filled as types are described.
#[derive(Default)]
pub struct Components {
    schemas: Map<String, Value>,
}

impl Components {
    /// A `$ref` to the component `name`, whose schema `build` makes the first time it is asked for.
    /// A type that contains itself gets a `$ref` to itself while `build` runs.
    pub fn component(&mut self, name: &str, build: impl FnOnce(&mut Components) -> Value) -> Value {
        if !self.schemas.contains_key(name) {
            self.schemas.insert(name.to_string(), Value::Null);
            let schema = build(self);
            self.schemas.insert(name.to_string(), schema);
        }
        json!({ "$ref": format!("#/components/schemas/{name}") })
    }

    /// The schema of the component `name`, once built.
    pub fn built(&self, name: &str) -> Option<&Value> {
        self.schemas.get(name)
    }
}

/// A type the API sends or takes, described as a JSON Schema (draft 2020-12, the
/// dialect of OpenAPI 3.1).
pub trait Schema {
    /// Whether a request may leave a field of this type out ([`api_input!`]): only an `Option`.
    const OPTIONAL: bool = false;

    /// The content type of an answer of this type.
    const CONTENT_TYPE: &'static str = "application/json";

    /// The schema inline, or a `$ref` to a component registered in `c`.
    fn schema(c: &mut Components) -> Value;
}

impl Schema for String {
    fn schema(_: &mut Components) -> Value {
        json!({ "type": "string" })
    }
}

impl Schema for bool {
    fn schema(_: &mut Components) -> Value {
        json!({ "type": "boolean" })
    }
}

macro_rules! unsigned {
    ($($t:ty),*) => {$(
        impl Schema for $t {
            fn schema(_: &mut Components) -> Value {
                json!({ "type": "integer", "minimum": 0, "maximum": <$t>::MAX })
            }
        }
    )*};
}
unsigned!(u16, u32, u64);

impl Schema for f64 {
    fn schema(_: &mut Components) -> Value {
        json!({ "type": "number" })
    }
}

impl Schema for i64 {
    fn schema(_: &mut Components) -> Value {
        json!({ "type": "integer" })
    }
}

/// `None` is sent as `null`: the property is always there, so a client tells "not set" from a
/// field it does not know.
impl<T: Schema> Schema for Option<T> {
    const OPTIONAL: bool = true;

    fn schema(c: &mut Components) -> Value {
        let mut s = T::schema(c);
        match s.get_mut("type") {
            Some(Value::String(t)) => {
                let t = std::mem::take(t);
                s["type"] = json!([t, "null"]);
                s
            }
            _ => json!({ "anyOf": [s, { "type": "null" }] }),
        }
    }
}

impl<T: Schema> Schema for Vec<T> {
    fn schema(c: &mut Components) -> Value {
        json!({ "type": "array", "items": T::schema(c) })
    }
}

/// A moment, sent as RFC 3339 text in UTC (`2026-11-16T15:04:05Z`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateTime(pub std::time::SystemTime);

impl serde::Serialize for DateTime {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&rfc3339(self.0))
    }
}

impl Schema for DateTime {
    fn schema(_: &mut Components) -> Value {
        json!({ "type": "string", "format": "date-time" })
    }
}

/// `t` as RFC 3339 in UTC, to the second (a moment before 1970 is written as 1970's start: none
/// is ever sent).
pub fn rfc3339(t: std::time::SystemTime) -> String {
    let secs = t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let (y, mo, d) = dredgr_engine::date::civil_from_days(secs.div_euclid(86_400));
    let s = secs.rem_euclid(86_400);
    format!("{y:04}-{mo:02}-{d:02}T{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

/// RFC 3339 text (`2026-11-16T15:04:05Z`, `2026-11-16T16:04:05.250+01:00`; `T` or a space, any
/// letter case) as unix milliseconds; none when it is not one.
pub fn parse_rfc3339(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    let num = |from: usize, len: usize| -> Option<i64> {
        let part = b.get(from..from + len)?;
        part.iter().all(u8::is_ascii_digit).then(|| part.iter().fold(0, |n, d| n * 10 + i64::from(d - b'0')))
    };
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b't' | b' ')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let (y, mo, d, h, mi, sec) = (num(0, 4)?, num(5, 2)?, num(8, 2)?, num(11, 2)?, num(14, 2)?, num(17, 2)?);
    let days_in = [
        31,
        if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=12).contains(&mo) || d < 1 || d > days_in[(mo - 1) as usize] || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    let mut at = 19;
    let mut ms = 0;
    if b[at] == b'.' {
        let digits = b[at + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 {
            return None;
        }
        ms = num(at + 1, digits.min(3))? * [100, 10, 1][digits.min(3) - 1];
        at += 1 + digits;
    }
    let offset_s = match b.get(at..)? {
        [b'Z' | b'z'] => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let (oh, om) = (num(at + 1, 2)?, num(at + 4, 2)?);
            if oh > 23 || om > 59 {
                return None;
            }
            (oh * 3600 + om * 60) * if *sign == b'-' { -1 } else { 1 }
        }
        _ => return None,
    };
    let days = dredgr_engine::date::days_from_civil(y, mo as u32, d as u32);
    // A leap second is read as the second after.
    Some((days * 86_400 + h * 3600 + mi * 60 + sec - offset_s) * 1000 + ms)
}

/// A Rust field name as serde's `rename_all = "camelCase"` writes it (`uptime_seconds` is
/// `uptimeSeconds`, `r#type` is `type`).
pub fn camel(field: &str) -> String {
    let field = field.strip_prefix("r#").unwrap_or(field);
    let mut out = String::with_capacity(field.len());
    let mut upper = false;
    for ch in field.chars() {
        if ch == '_' {
            upper = true;
        } else if upper {
            out.extend(ch.to_uppercase());
            upper = false;
        } else {
            out.push(ch);
        }
    }
    out
}

/// Doc comment lines as one description: lines of a paragraph joined by spaces, paragraphs by a
/// blank line (CommonMark, which OpenAPI descriptions are).
pub fn doc_text(lines: &[&str]) -> String {
    let mut out = String::new();
    let mut gap = false;
    for line in lines.iter().map(|l| l.trim()) {
        if line.is_empty() {
            gap = !out.is_empty();
        } else {
            if gap {
                out.push_str("\n\n");
            } else if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(line);
            gap = false;
        }
    }
    out
}

/// Set `schema`'s description from doc comment lines, if there are any.
pub fn describe(schema: &mut Value, lines: &[&str]) {
    let text = doc_text(lines);
    if let (false, Value::Object(o)) = (text.is_empty(), schema) {
        o.insert("description".into(), Value::String(text));
    }
}

/// Declare a struct the API sends: serde's `Serialize` with camelCase names, and its [`Schema`]
/// as a component of its own name, every field required (an `Option` is sent as `null`), every
/// doc comment a description. Fields take doc comments only, so nothing can rename or skip a
/// field behind the schema's back.
macro_rules! api_object {
    (
        $(#[doc = $doc:literal])*
        pub struct $name:ident {
            $( $(#[doc = $fdoc:literal])* pub $field:ident : $ty:ty ),* $(,)?
        }
    ) => {
        $(#[doc = $doc])*
        #[derive(serde::Serialize, Debug, Clone, PartialEq)]
        #[serde(rename_all = "camelCase")]
        pub struct $name {
            $( $(#[doc = $fdoc])* pub $field: $ty ),*
        }

        impl $crate::openapi::Schema for $name {
            fn schema(c: &mut $crate::openapi::Components) -> serde_json::Value {
                c.component(stringify!($name), |c| {
                    let mut properties = serde_json::Map::new();
                    $(
                        let mut p = <$ty as $crate::openapi::Schema>::schema(c);
                        $crate::openapi::describe(&mut p, &[$($fdoc),*]);
                        properties.insert($crate::openapi::camel(stringify!($field)), p);
                    )*
                    let required: Vec<String> = vec![$($crate::openapi::camel(stringify!($field))),*];
                    let mut s = serde_json::json!({ "type": "object", "properties": properties, "required": required });
                    $crate::openapi::describe(&mut s, &[$($doc),*]);
                    s
                })
            }
        }

        impl $crate::native::Body for $name {
            fn into_answer(self, status: u16) -> $crate::api::Answer {
                $crate::native::json_success(status, &self)
            }
        }
    };
}
pub(crate) use api_object;

/// Declare a struct the API takes as a request body: serde's `Deserialize` with camelCase names
/// and unknown fields refused (a misspelt field is an error, not a value silently left out), and
/// its [`Schema`] as a component of its own name, closed (`additionalProperties: false`), every
/// field required but an `Option`, which may be left out or sent as `null` alike.
macro_rules! api_input {
    (
        $(#[doc = $doc:literal])*
        pub struct $name:ident {
            $( $(#[doc = $fdoc:literal])* pub $field:ident : $ty:ty ),* $(,)?
        }
    ) => {
        $(#[doc = $doc])*
        #[derive(serde::Deserialize, Debug, Clone, PartialEq)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        pub struct $name {
            $( $(#[doc = $fdoc])* pub $field: $ty ),*
        }

        impl $crate::openapi::Schema for $name {
            fn schema(c: &mut $crate::openapi::Components) -> serde_json::Value {
                c.component(stringify!($name), |c| {
                    let mut properties = serde_json::Map::new();
                    let mut required: Vec<String> = Vec::new();
                    $(
                        let mut p = <$ty as $crate::openapi::Schema>::schema(c);
                        $crate::openapi::describe(&mut p, &[$($fdoc),*]);
                        properties.insert($crate::openapi::camel(stringify!($field)), p);
                        if !<$ty as $crate::openapi::Schema>::OPTIONAL {
                            required.push($crate::openapi::camel(stringify!($field)));
                        }
                    )*
                    let mut s = serde_json::json!({ "type": "object", "properties": properties, "required": required, "additionalProperties": false });
                    $crate::openapi::describe(&mut s, &[$($doc),*]);
                    s
                })
            }
        }
    };
}
pub(crate) use api_input;

/// Declare an enum the API sends as one of a fixed set of words: its JSON (the word) and its
/// [`Schema`] (a component of its own name, `enum` of the words, each variant's doc comment in
/// the description).
macro_rules! api_enum {
    (
        $(#[doc = $doc:literal])*
        pub enum $name:ident {
            $( $(#[doc = $vdoc:literal])* $variant:ident = $word:literal ),* $(,)?
        }
        $(refused: [$(($rword:literal, $rwhy:literal)),* $(,)?])?
    ) => {
        $(#[doc = $doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $( $(#[doc = $vdoc])* $variant ),*
        }

        impl $name {
            /// The word the API sends.
            pub fn word(self) -> &'static str {
                match self {
                    $( $name::$variant => $word ),*
                }
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.word())
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let word = <std::borrow::Cow<'de, str> as serde::Deserialize>::deserialize(d)?;
                match &*word {
                    $( $word => Ok($name::$variant), )*
                    $($( $rword => Err(<D::Error as serde::de::Error>::custom($rwhy)), )*)?
                    other => Err(<D::Error as serde::de::Error>::unknown_variant(other, &[$($word),*])),
                }
            }
        }

        impl $crate::openapi::Schema for $name {
            fn schema(c: &mut $crate::openapi::Components) -> serde_json::Value {
                c.component(stringify!($name), |_| {
                    let mut s = serde_json::json!({ "type": "string", "enum": [$($word),*] });
                    let mut lines: Vec<String> = vec![$($doc.to_string()),*];
                    lines.push(String::new());
                    $( lines.push($crate::openapi::enum_item($word, &[$($vdoc),*])); )*
                    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
                    $crate::openapi::describe_list(&mut s, &lines);
                    s
                })
            }
        }
    };
}
pub(crate) use api_enum;

/// One item of an enum's list of words: the word, and what its doc comment says.
pub fn enum_item(word: &str, doc: &[&str]) -> String {
    let text = doc_text(doc);
    if text.is_empty() { format!("- `{word}`") } else { format!("- `{word}`: {text}") }
}

/// Set `schema`'s description from lines of which the last ones are a Markdown list: the
/// paragraph's lines joined by spaces, a blank line, then one list item a line.
pub fn describe_list(schema: &mut Value, lines: &[&str]) {
    let split = lines.iter().position(|l| l.is_empty()).unwrap_or(lines.len());
    let mut text = doc_text(&lines[..split]);
    let items: Vec<&str> = lines[split..].iter().copied().filter(|l| !l.is_empty()).collect();
    if !items.is_empty() {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(&items.join("\n"));
    }
    if let (false, Value::Object(o)) = (text.is_empty(), schema) {
        o.insert("description".into(), Value::String(text));
    }
}

/// A path parameter as the document describes it: name, schema, description.
#[cfg(test)]
pub type Param = (&'static str, fn(&mut Components) -> Value, &'static str);

/// How a route is reached: its method and path (after `/dredgr/v1`), with what the document
/// says of it (in test builds only, where the document is built).
pub struct Operation {
    pub method: &'static str,
    pub path: &'static str,
    /// Answered without the API key.
    pub public: bool,
    /// The status of a success: 200, 201 for a resource made, 204 for one with no body.
    pub status: u16,
    #[cfg(test)]
    pub id: &'static str,
    #[cfg(test)]
    pub tag: &'static str,
    #[cfg(test)]
    pub summary: &'static str,
    #[cfg(test)]
    pub description: &'static str,
    /// What a success carries: the handler's answer type's schema (none for 204).
    #[cfg(test)]
    pub answer: fn(&mut Components) -> Value,
    /// A success's content type ([`Schema::CONTENT_TYPE`] of the answer type).
    #[cfg(test)]
    pub answer_type: &'static str,
    /// The request body's schema, for a route that takes one (JSON).
    #[cfg(test)]
    pub body: Option<fn(&mut Components) -> Value>,
    /// For a route that takes its body as bytes: its content type and the largest it takes.
    #[cfg(test)]
    pub raw: Option<(&'static str, usize)>,
    /// For a route that also answers as server-sent events (`text/event-stream`), when the
    /// client accepts them: what the events are.
    #[cfg(test)]
    pub events: Option<&'static str>,
    /// The path's parameters (`{id}`), in the path's order: name, schema, description.
    #[cfg(test)]
    pub params: &'static [Param],
    /// The query's parameters the route reads, none required: name, schema, description.
    #[cfg(test)]
    pub query: &'static [Param],
    /// Headers a success carries that a client reads: name, description (a string each).
    #[cfg(test)]
    pub headers: &'static [(&'static str, &'static str)],
    /// Error statuses this route itself answers, besides 401 and the general ones, with why.
    #[cfg(test)]
    pub errors: &'static [(u16, &'static str)],
}

#[cfg(test)]
/// The OpenAPI document for `operations`, served under `server` (the URL base and
/// `/dredgr/v1`), with `problem` the schema of every error answer.
pub fn document(operations: &[&Operation], server: &str, problem: fn(&mut Components) -> Value) -> Value {
    let mut c = Components::default();
    let problem = problem(&mut c);
    let problem_answer = |description: &str| json!({ "description": description, "content": { "application/problem+json": { "schema": problem.clone() } } });
    let mut paths = Map::new();
    for op in operations {
        let mut responses = Map::new();
        let mut success = match op.status {
            204 => json!({ "description": "Done; nothing to send." }),
            201 => {
                json!({ "description": "Created.", "content": { op.answer_type: { "schema": (op.answer)(&mut c) } } })
            }
            _ => json!({ "description": "Success.", "content": { op.answer_type: { "schema": (op.answer)(&mut c) } } }),
        };
        if let Some(events) = op.events {
            success["content"]["text/event-stream"] = json!({ "schema": { "type": "string", "description": events } });
        }
        for (name, description) in op.headers {
            success["headers"][*name] = json!({ "description": description, "schema": { "type": "string" } });
        }
        responses.insert(op.status.to_string(), success);
        if !op.public {
            responses.insert("401".into(), problem_answer("The API key is missing or wrong."));
        }
        for (status, why) in op.errors {
            responses.insert(status.to_string(), problem_answer(why));
        }
        responses.insert("default".into(), problem_answer("Any other failure, as RFC 9457 problem details."));
        let mut o = json!({
            "operationId": op.id,
            "tags": [op.tag],
            "summary": op.summary,
            "description": op.description,
            "responses": responses,
        });
        if let Some(body) = op.body {
            o["requestBody"] =
                json!({ "required": true, "content": { "application/json": { "schema": body(&mut c) } } });
        }
        if let Some((content_type, limit)) = op.raw {
            o["requestBody"] = json!({ "required": true, "description": format!("The file's bytes, at most {limit} bytes."), "content": { content_type: {} } });
        }
        if !op.params.is_empty() || !op.query.is_empty() {
            let mut params: Vec<Value> = op.params.iter().map(|(name, schema, description)| json!({ "name": name, "in": "path", "required": true, "description": description, "schema": schema(&mut c) })).collect();
            params.extend(op.query.iter().map(|(name, schema, description)| json!({ "name": name, "in": "query", "required": false, "description": description, "schema": schema(&mut c) })));
            o["parameters"] = Value::Array(params);
        }
        if op.public {
            o["security"] = json!([]);
        }
        let item = paths.entry(op.path.to_string()).or_insert_with(|| json!({}));
        item[op.method.to_ascii_lowercase()] = o;
    }
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "dredgr",
            "version": env!("CARGO_PKG_VERSION"),
            "summary": "dredgr's own API: everything dredgr does.",
            "description": "Every route but the public ones takes the API key, as the feeds do: the `X-Api-Key` header or the `apikey` query parameter. Under the login method `forms`, the cookie `DredgrAuth` of a login (`POST /auth/login`) opens them too (never the feeds or `/api/v1`); a `POST`, `PUT`, `PATCH` or `DELETE` signed in with it also sends the header `X-Dredgr-Csrf` with the session's `csrf` (`GET /auth`). Errors are RFC 9457 problem details (`application/problem+json`). A JSON answer of 1460 bytes or more is sent gzipped (`Content-Encoding: gzip`) to a client whose `Accept-Encoding` takes gzip.",
            "license": { "name": "MIT", "identifier": "MIT" },
        },
        "servers": [{ "url": server }],
        "paths": paths,
        "components": {
            "schemas": c.schemas,
            "securitySchemes": {
                "apiKeyHeader": { "type": "apiKey", "in": "header", "name": "X-Api-Key" },
                "apiKeyQuery": { "type": "apiKey", "in": "query", "name": "apikey" },
                "loginCookie": { "type": "apiKey", "in": "cookie", "name": "DredgrAuth", "description": "A login's session (`POST /auth/login`), under the method `forms`. A change signed in with it also needs the header `X-Dredgr-Csrf` (the session's `csrf`)." },
            },
        },
        "security": [{ "apiKeyHeader": [] }, { "apiKeyQuery": [] }, { "loginCookie": [] }],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    api_object! {
        /// A thing.
        ///
        /// Second paragraph.
        pub struct Thing {
            /// Its name,
            /// on two lines.
            pub long_name: String,
            pub r#type: Option<u16>,
            pub parts: Vec<Part>,
            pub maybe_part: Option<Part>,
        }
    }

    api_object! {
        pub struct Part {
            pub at: DateTime,
        }
    }

    #[test]
    fn objects_describe_what_serde_writes() {
        let mut c = Components::default();
        assert_eq!(Thing::schema(&mut c), json!({ "$ref": "#/components/schemas/Thing" }));
        assert_eq!(
            c.schemas["Thing"],
            json!({
                "type": "object",
                "description": "A thing.\n\nSecond paragraph.",
                "properties": {
                    "longName": { "type": "string", "description": "Its name, on two lines." },
                    "type": { "type": ["integer", "null"], "minimum": 0, "maximum": 65535 },
                    "parts": { "type": "array", "items": { "$ref": "#/components/schemas/Part" } },
                    "maybePart": { "anyOf": [{ "$ref": "#/components/schemas/Part" }, { "type": "null" }] },
                },
                "required": ["longName", "type", "parts", "maybePart"],
            })
        );
        assert_eq!(
            c.schemas["Part"],
            json!({ "type": "object", "properties": { "at": { "type": "string", "format": "date-time" } }, "required": ["at"] })
        );
        let t = Thing {
            long_name: "n".into(),
            r#type: None,
            parts: vec![Part { at: DateTime(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_763_305_445)) }],
            maybe_part: None,
        };
        assert_eq!(
            serde_json::to_value(&t).unwrap(),
            json!({ "longName": "n", "type": null, "parts": [{ "at": "2025-11-16T15:04:05Z" }], "maybePart": null })
        );
    }

    api_enum! {
        /// A colour.
        pub enum Colour {
            /// Like the sky,
            /// on a good day.
            Blue = "blue",
            DeepRed = "deepRed",
        }
    }

    #[test]
    fn enums_are_their_words() {
        let mut c = Components::default();
        assert_eq!(
            Option::<Colour>::schema(&mut c),
            json!({ "anyOf": [{ "$ref": "#/components/schemas/Colour" }, { "type": "null" }] })
        );
        assert_eq!(
            c.schemas["Colour"],
            json!({ "type": "string", "enum": ["blue", "deepRed"], "description": "A colour.\n\n- `blue`: Like the sky, on a good day.\n- `deepRed`" })
        );
        assert_eq!(serde_json::to_value([Colour::Blue, Colour::DeepRed]).unwrap(), json!(["blue", "deepRed"]));
    }

    #[test]
    fn rfc3339_dates() {
        let at = |s: u64| rfc3339(std::time::UNIX_EPOCH + std::time::Duration::from_secs(s));
        assert_eq!(at(0), "1970-01-01T00:00:00Z");
        assert_eq!(at(951_782_399), "2000-02-28T23:59:59Z");
        assert_eq!(at(951_868_800), "2000-03-01T00:00:00Z");
        assert_eq!(at(4_102_444_800), "2100-01-01T00:00:00Z");
    }

    #[test]
    fn rfc3339_read() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339("2000-03-01T00:00:00Z"), Some(951_868_800_000));
        assert_eq!(parse_rfc3339("2000-03-01t01:30:00.25+01:30"), Some(951_868_800_250));
        assert_eq!(parse_rfc3339("2000-02-29 23:00:00.123456-01:00"), Some(951_868_800_123));
        for bad in [
            "",
            "2000-03-01",
            "2000-03-01T00:00:00",
            "2001-02-29T00:00:00Z",
            "2000-13-01T00:00:00Z",
            "2000-03-01T24:00:00Z",
            "2000-03-01T00:00:00.Z",
            "2000-03-01T00:00:00+0100",
            "2000-03-01T00:00:00Zx",
            "+000-03-01T00:00:00Z",
            "2000-03-01T00:00:00+24:00",
        ] {
            assert_eq!(parse_rfc3339(bad), None, "{bad:?}");
        }
        let now = std::time::SystemTime::now();
        let s = now.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        assert_eq!(parse_rfc3339(&rfc3339(now)), Some(s as i64 * 1000), "what is sent is read back");
    }

    #[test]
    fn camel_case_as_serde_writes_it() {
        assert_eq!(camel("version"), "version");
        assert_eq!(camel("uptime_seconds"), "uptimeSeconds");
        assert_eq!(camel("r#type"), "type");
        assert_eq!(camel("a_b_c"), "aBC");
    }
}

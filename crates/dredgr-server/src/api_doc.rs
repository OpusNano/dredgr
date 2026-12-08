//! `docs/user/api.md`, the API's reference for users, written from the OpenAPI document: the
//! same text as `src/openapi.json`, so the two cannot drift apart. Built by the tests
//! only, like the document (`native::tests`: compared with the committed file, rewritten with
//! it by `DREDGR_WRITE_OPENAPI=1 cargo test -p dredgr-server --lib native`); the binary carries
//! none of it.

use std::fmt::Write as _;

use serde_json::Value;

/// The order of the sections: the service first, then what a user sets up, in that order. A tag
/// the list lacks comes after them, in the order it is first met.
const TAG_ORDER: [&str; 10] =
    ["system", "indexers", "definitions", "search", "apps", "sync profiles", "tags", "proxies", "history", "import"];

/// The methods of one path in this order.
const METHOD_ORDER: [&str; 5] = ["GET", "POST", "PUT", "PATCH", "DELETE"];

/// The document's text as Markdown: the operations by tag, in the document's order of paths,
/// then every component type.
pub fn markdown(doc: &Value) -> String {
    let mut out = String::new();
    let info = &doc["info"];
    out.push_str("# dredgr's API\n\n");
    out.push_str("<!-- Written from crates/dredgr-server/src/openapi.json by `DREDGR_WRITE_OPENAPI=1 cargo test -p dredgr-server --lib native`; a test fails when it differs. Do not edit. -->\n\n");
    for key in ["summary", "description"] {
        if let Some(t) = info[key].as_str() {
            out.push_str(t);
            out.push_str("\n\n");
        }
    }
    let base = doc["servers"][0]["url"].as_str().unwrap_or("");
    let _ = writeln!(
        out,
        "Every path below is under `{base}`, after the URL base when one is set (with `--url-base /x`, `/x{base}`). The same API as an OpenAPI 3.1 document, for tools that generate clients: `GET {base}/openapi.json`. Version {}.\n",
        info["version"].as_str().unwrap_or("")
    );

    let paths = doc["paths"].as_object().expect("paths");
    let mut tags: Vec<&str> = TAG_ORDER.to_vec();
    for item in paths.values() {
        for op in item.as_object().expect("path item").values() {
            for t in op["tags"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                if !tags.contains(&t) {
                    tags.push(t);
                }
            }
        }
    }
    let ops = |tag: &str| -> Vec<(String, String, Value)> {
        let mut v = Vec::new();
        for (path, item) in paths {
            for (method, op) in item.as_object().expect("path item") {
                if op["tags"].as_array().is_some_and(|ts| ts.iter().any(|t| t == tag)) {
                    v.push((method.to_ascii_uppercase(), path.clone(), op.clone()));
                }
            }
        }
        v.sort_by_key(|(method, path, _)| {
            (path.clone(), METHOD_ORDER.iter().position(|m| m == method).unwrap_or(METHOD_ORDER.len()))
        });
        v
    };
    tags.retain(|t| !ops(t).is_empty());

    out.push_str("## Contents\n\n");
    for tag in &tags {
        let _ = writeln!(out, "- [{}](#{})", capital(tag), anchor(&section(tag)));
        for (method, path, op) in ops(tag) {
            let _ = writeln!(
                out,
                "  - [`{method} {path}`](#{}): {}",
                anchor(&format!("{method} {path}")),
                one_line(op["summary"].as_str().unwrap_or(""))
            );
        }
    }
    out.push_str("- [Types](#types)\n\n");

    for tag in &tags {
        let _ = writeln!(out, "## {}\n", section(tag));
        for (method, path, op) in ops(tag) {
            let _ = writeln!(out, "### {method} {path}\n");
            if let Some(s) = op["summary"].as_str() {
                let _ = writeln!(out, "**{}**\n", s.trim());
            }
            if let Some(d) = op["description"].as_str() {
                let _ = writeln!(out, "{}\n", d.trim());
            }
            if op["security"].as_array().is_some_and(Vec::is_empty) {
                out.push_str("Open: no API key needed.\n\n");
            }
            if let Some(params) = op["parameters"].as_array().filter(|p| !p.is_empty()) {
                out.push_str("Parameters:\n\n");
                for p in params {
                    let name = p["name"].as_str().unwrap_or("");
                    let place = p["in"].as_str().unwrap_or("");
                    let required = if p["required"].as_bool() == Some(true) { ", required" } else { "" };
                    let _ = writeln!(
                        out,
                        "- `{name}` ({place}, {}{required}): {}",
                        type_of(&p["schema"]),
                        indented(p["description"].as_str().unwrap_or(""))
                    );
                }
                out.push('\n');
            }
            if let Some(content) = op["requestBody"]["content"].as_object() {
                for (media, c) in content {
                    let _ = writeln!(out, "Body (`{media}`): {}\n", body_of(&c["schema"]));
                }
            }
            out.push_str("Answers:\n\n");
            for (code, r) in op["responses"].as_object().expect("responses") {
                let what = r["description"].as_str().unwrap_or("");
                let bodies: Vec<String> = r["content"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(media, c)| {
                        if c["schema"].is_null() {
                            format!("`{media}`")
                        } else {
                            format!("{} as `{media}`", body_of(&c["schema"]))
                        }
                    })
                    .collect();
                let code = if code == "default" { "other".to_string() } else { format!("`{code}`") };
                if bodies.is_empty() {
                    let _ = writeln!(out, "- {code}: {}", indented(what));
                } else {
                    let _ = writeln!(out, "- {code}: {} ({})", indented(what.trim_end_matches('.')), bodies.join(", "));
                }
                for (name, h) in r["headers"].as_object().into_iter().flatten() {
                    let _ = writeln!(out, "  - header `{name}`: {}", indented(h["description"].as_str().unwrap_or("")));
                }
            }
            out.push('\n');
        }
    }

    out.push_str("## Types\n\n");
    for (name, s) in doc["components"]["schemas"].as_object().expect("schemas") {
        let _ = writeln!(out, "### {name}\n");
        if let Some(d) = s["description"].as_str() {
            let _ = writeln!(out, "{}\n", d.trim());
        }
        if let Some(props) = s["properties"].as_object() {
            let required: Vec<&str> =
                s["required"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            for (field, f) in props {
                let req = if required.contains(&field.as_str()) { ", always present" } else { "" };
                let d = f["description"].as_str().unwrap_or("");
                let _ = writeln!(
                    out,
                    "- `{field}` ({}{req}){}",
                    type_of(f),
                    if d.is_empty() { String::new() } else { format!(": {}", indented(d)) }
                );
            }
            if let Some(extra) = s.get("additionalProperties").filter(|a| a.is_object()) {
                let _ = writeln!(out, "- any other name: {}", type_of(extra));
            }
            out.push('\n');
            for t in s["x-problemTypes"].as_array().into_iter().flatten() {
                let _ = writeln!(out, "#### Problem: {}\n", t["name"].as_str().unwrap_or(""));
                let _ = writeln!(
                    out,
                    "`type` `{}`, `title` \"{}\". {}\n",
                    t["type"].as_str().unwrap_or(""),
                    t["title"].as_str().unwrap_or(""),
                    t["description"].as_str().unwrap_or("")
                );
            }
        } else {
            let _ = writeln!(out, "Type: {}\n", type_of(s));
        }
    }
    while out.ends_with("\n\n") {
        out.pop();
    }
    out
}

/// A schema in words: `string`, `integer or null`, `array of [Tag](#tag)`, `one of a, b`.
fn type_of(s: &Value) -> String {
    if let Some(r) = s["$ref"].as_str() {
        let name = r.rsplit('/').next().unwrap_or(r);
        return format!("[{name}](#{})", anchor(name));
    }
    if let Some(any) = s["anyOf"].as_array() {
        return any.iter().map(type_of).collect::<Vec<_>>().join(" or ");
    }
    let base = |t: &str| -> String {
        match t {
            "array" => format!("array of {}", type_of(&s["items"])),
            "object" if s["additionalProperties"].is_object() => {
                format!("object of {}", type_of(&s["additionalProperties"]))
            }
            "string" if s["format"].is_string() => format!("string ({})", s["format"].as_str().unwrap_or("")),
            "integer" if s["format"].is_string() => format!("integer ({})", s["format"].as_str().unwrap_or("")),
            other => other.to_string(),
        }
    };
    let mut t = match &s["type"] {
        Value::String(t) => base(t),
        Value::Array(ts) => ts.iter().filter_map(Value::as_str).map(base).collect::<Vec<_>>().join(" or "),
        _ => "any".to_string(),
    };
    if let Some(values) = s["enum"].as_array() {
        let vs: Vec<String> =
            values.iter().map(|v| format!("`{}`", v.as_str().map_or_else(|| v.to_string(), str::to_string))).collect();
        t = format!("{t}, one of {}", vs.join(", "));
    }
    t
}

/// A body's schema: its type, or "a file" for bytes.
fn body_of(s: &Value) -> String {
    if s["format"] == "binary" || s["contentEncoding"].is_string() { "a file".into() } else { type_of(s) }
}

/// The anchor GitHub gives a heading: lower case, spaces as `-`, punctuation dropped.
fn anchor(heading: &str) -> String {
    heading
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c.to_ascii_lowercase()),
            _ => None,
        })
        .collect()
}

/// A tag's section heading, apart from every type's (a tag `search` and a type `Search` would
/// share an anchor).
fn section(tag: &str) -> String {
    format!("Routes: {tag}")
}

fn capital(tag: &str) -> String {
    let mut c = tag.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().collect::<String>() + c.as_str())
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A text placed in a list item: its later lines indented under the item.
fn indented(text: &str) -> String {
    text.trim()
        .lines()
        .map(|l| if l.is_empty() { String::new() } else { l.to_string() })
        .collect::<Vec<_>>()
        .join("\n  ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn types_in_words() {
        assert_eq!(type_of(&json!({ "type": ["string", "null"] })), "string or null");
        assert_eq!(
            type_of(&json!({ "type": "array", "items": { "$ref": "#/components/schemas/Tag" } })),
            "array of [Tag](#tag)"
        );
        assert_eq!(
            type_of(&json!({ "anyOf": [{ "$ref": "#/components/schemas/LimitsUnit" }, { "type": "null" }] })),
            "[LimitsUnit](#limitsunit) or null"
        );
        assert_eq!(type_of(&json!({ "type": "string", "enum": ["a", "b"] })), "string, one of `a`, `b`");
        assert_eq!(anchor("GET /indexers/{id}/test"), "get-indexersidtest");
    }

    /// Every operation and type of the document has its heading, and every link points at one.
    #[test]
    fn every_operation_and_type_is_there_and_every_link_lands() {
        let doc = crate::native::document("");
        let md = markdown(&doc);
        let headings: Vec<String> = md
            .lines()
            .filter_map(|l| {
                l.strip_prefix("#### ").or_else(|| l.strip_prefix("### ")).or_else(|| l.strip_prefix("## "))
            })
            .map(anchor)
            .collect();
        let mut unique = headings.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), headings.len(), "two headings share an anchor");
        for (path, item) in doc["paths"].as_object().unwrap() {
            for method in item.as_object().unwrap().keys() {
                assert!(
                    headings.contains(&anchor(&format!("{} {path}", method.to_ascii_uppercase()))),
                    "{method} {path} has no heading"
                );
            }
        }
        for name in doc["components"]["schemas"].as_object().unwrap().keys() {
            assert!(headings.contains(&anchor(name)), "type {name} has no heading");
        }
        for t in crate::native::ProblemType::ALL {
            assert!(headings.contains(&format!("problem-{}", t.name())), "problem type {} has no heading", t.name());
            assert!(
                format!("{}{}", crate::native::PROBLEM_TYPES, t.name())
                    .ends_with(&format!("api.md#problem-{}", t.name()))
            );
        }
        let mut rest = md.as_str();
        while let Some(i) = rest.find("](#") {
            let tail = &rest[i + 3..];
            let end = tail.find(')').expect("a link ends");
            let target = &tail[..end];
            assert!(headings.iter().any(|h| h == target), "a link to #{target}, which no heading has");
            rest = &tail[end..];
        }
    }
}

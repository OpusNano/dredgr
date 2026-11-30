//! The engine's HTML tokenizer against the html5lib tokenizer tests (WHATWG conformance data,
//! pinned in `rig/pins.env`, fetched by `rig/fetch.sh html5lib-tests`; D-050). Parse errors are
//! not compared: the tokenizer does not report them.

use dredgr_engine::html::tokenizer::{Attrs, Doctype, Sink, Span, State, Tag, Tokenizer, preprocess};
use serde_json::{Value, json};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../vendor/html5lib-tests/tokenizer");

#[derive(Default)]
struct Collect {
    out: Vec<Value>,
    text: String,
    /// Where the tokenizer writes attributes.
    attr_text: String,
    attr_spans: Vec<[Span; 2]>,
}

impl Collect {
    fn flush(&mut self) {
        if !self.text.is_empty() {
            self.out.push(json!(["Character", std::mem::take(&mut self.text)]));
        }
    }
}

impl Sink for Collect {
    fn start_tag(&mut self, tag: &mut Tag<'_>) -> Option<State> {
        self.flush();
        let attrs: serde_json::Map<String, Value> = tag.attrs(&self.attr_text, &self.attr_spans).map(|(n, v)| (n.to_string(), json!(v))).collect();
        // The tag's attributes are all that is in the storage: nothing is left of earlier
        // tags, dropped duplicates or abandoned reads. Each name starts where the attribute
        // before it ended, only what separates a name from its value in the input (`=`,
        // quotes, whitespace) lies between the two (copied with them, D-414), and nothing
        // follows the last.
        assert_eq!((tag.first_attr() as usize, tag.attr_count()), (0, self.attr_spans.len()));
        let base = self.attr_text.as_ptr() as usize;
        let mut end = 0;
        for (n, v) in tag.attrs(&self.attr_text, &self.attr_spans) {
            let (ns, vs) = (n.as_ptr() as usize - base, v.as_ptr() as usize - base);
            assert_eq!(ns, end, "{:?}", self.attr_text);
            if vs >= ns + n.len() {
                let gap = &self.attr_text[ns + n.len()..vs];
                assert!(gap.bytes().all(|b| matches!(b, b'=' | b'"' | b'\'' | b'\t' | b'\n' | b'\x0C' | b' ')), "{gap:?} in {:?}", self.attr_text);
            } else {
                // No value: its empty span stays where the attribute began.
                assert!(v.is_empty() && vs == ns, "{:?}", self.attr_text);
            }
            end = (ns + n.len()).max(vs + v.len());
        }
        assert_eq!(end, self.attr_text.len(), "{:?}", self.attr_text);
        self.attr_spans.clear();
        self.attr_text.clear();
        if tag.self_closing {
            self.out.push(json!(["StartTag", tag.name(), attrs, true]));
        } else {
            self.out.push(json!(["StartTag", tag.name(), attrs]));
        }
        None
    }
    fn end_tag(&mut self, tag: &mut Tag<'_>) {
        self.flush();
        // An end tag's attributes are gone by the time the sink sees it.
        assert!(self.attr_spans.len() == tag.first_attr() as usize && tag.attr_count() == 0);
        self.out.push(json!(["EndTag", tag.name()]));
    }
    fn text(&mut self, text: &str) {
        self.text.push_str(text);
    }
    fn comment(&mut self, text: &str) {
        self.flush();
        self.out.push(json!(["Comment", text]));
    }
    fn doctype(&mut self, d: Doctype) {
        self.flush();
        self.out.push(json!(["DOCTYPE", d.name, d.public_id, d.system_id, !d.force_quirks]));
    }
    fn eof(&mut self) {
        self.flush();
        assert!(self.attr_spans.is_empty() && self.attr_text.is_empty(), "attributes of a tag cut off by the end of the input are dropped");
    }
    fn cdata_allowed(&self) -> bool {
        false
    }
    fn attrs(&mut self) -> Attrs<'_> {
        Attrs { text: &mut self.attr_text, spans: &mut self.attr_spans }
    }
}

/// `\uHHHH` escapes of `doubleEscaped` tests, with surrogate pairs joined. Lone surrogates cannot
/// be held by a Rust string; such tests are reported as skipped.
fn unescape(s: &str) -> Option<String> {
    let mut units: Vec<u16> = Vec::new();
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    let flush = |units: &mut Vec<u16>, out: &mut String| -> bool {
        let ok = char::decode_utf16(units.iter().copied()).all(|r| r.is_ok());
        out.extend(char::decode_utf16(units.drain(..)).filter_map(Result::ok));
        ok
    };
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&'u') {
            chars.next();
            let hex: String = chars.by_ref().take(4).collect();
            units.push(u16::from_str_radix(&hex, 16).ok()?);
        } else {
            if !flush(&mut units, &mut out) {
                return None;
            }
            out.push(c);
        }
    }
    flush(&mut units, &mut out).then_some(out)
}

fn unescape_value(v: &Value) -> Option<Value> {
    Some(match v {
        Value::String(s) => Value::String(unescape(s)?),
        Value::Array(a) => Value::Array(a.iter().map(unescape_value).collect::<Option<_>>()?),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| Some((unescape(k)?, unescape_value(v)?))).collect::<Option<_>>()?),
        other => other.clone(),
    })
}

/// Join adjacent character tokens of the expected output (the tests may split them).
fn coalesce(tokens: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for t in tokens {
        if t[0] == "Character"
            && let Some(last) = out.last_mut()
            && last[0] == "Character"
        {
            let joined = format!("{}{}", last[1].as_str().unwrap(), t[1].as_str().unwrap());
            last[1] = json!(joined);
            continue;
        }
        out.push(t.clone());
    }
    out
}

fn state(name: &str) -> State {
    match name {
        "Data state" => State::Data,
        "PLAINTEXT state" => State::Plaintext,
        "RCDATA state" => State::Rcdata,
        "RAWTEXT state" => State::Rawtext,
        "Script data state" => State::ScriptData,
        "CDATA section state" => State::CdataSection,
        other => panic!("unknown initial state {other}"),
    }
}

#[test]
fn html5lib_tokenizer_tests() {
    let entries = std::fs::read_dir(DIR).unwrap_or_else(|e| panic!("{DIR}: {e}; run rig/fetch.sh html5lib-tests"));
    let mut files: Vec<_> = entries.map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "test")).collect();
    files.sort();
    let (mut run, mut skipped, mut failures) = (0, 0, Vec::new());
    for file in &files {
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
        let Some(tests) = doc["tests"].as_array() else { continue };
        for t in tests {
            let double = t["doubleEscaped"].as_bool().unwrap_or(false);
            let (input, expected) = if double {
                match (unescape(t["input"].as_str().unwrap()), unescape_value(&t["output"])) {
                    (Some(i), Some(o)) => (i, o),
                    _ => {
                        skipped += 1;
                        continue;
                    }
                }
            } else {
                (t["input"].as_str().unwrap().to_string(), t["output"].clone())
            };
            let expected = coalesce(expected.as_array().unwrap());
            let states: Vec<&str> = t["initialStates"].as_array().map_or(vec!["Data state"], |a| a.iter().map(|s| s.as_str().unwrap()).collect());
            for st in states {
                run += 1;
                let text = preprocess(&input);
                let mut tok = Tokenizer::new(&text);
                tok.set_state(state(st), t["lastStartTag"].as_str());
                let mut sink = Collect::default();
                tok.run(&mut sink);
                if sink.out != expected {
                    failures.push(format!(
                        "{} / {} [{st}]\n  input:    {input:?}\n  expected: {}\n  got:      {}",
                        file.file_name().unwrap().to_string_lossy(),
                        t["description"],
                        Value::Array(expected.clone()),
                        Value::Array(sink.out)
                    ));
                }
            }
        }
    }
    eprintln!("html5lib tokenizer: {run} runs, {} failures, {skipped} skipped (lone surrogates)", failures.len());
    assert!(failures.is_empty(), "{} of {run} failed:\n{}", failures.len(), failures.iter().take(30).cloned().collect::<Vec<_>>().join("\n"));
}

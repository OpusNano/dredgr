//! The engine's HTML tree construction against the html5lib tree-construction tests (WHATWG
//! conformance data, pinned in `rig/pins.env`, fetched by `rig/fetch.sh html5lib-tests`).
//! Whole-document tests only: dredgr never parses fragments, so `#document-fragment` tests are
//! counted as skipped. Parse errors are not compared.

use dredgr_engine::html::{DOCUMENT, Document, Kind, NodeId, Ns};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../vendor/html5lib-tests/tree-construction");

struct Case {
    file: String,
    data: String,
    fragment: bool,
    scripting: Option<bool>,
    expected: String,
}

fn cases(file: &str, text: &str) -> Vec<Case> {
    let mut out = Vec::new();
    let lines: Vec<&str> = text.split('\n').collect();
    let mut i = 0;
    while i < lines.len() {
        if lines[i] != "#data" {
            i += 1;
            continue;
        }
        i += 1;
        let mut data = Vec::new();
        while lines[i] != "#errors" {
            data.push(lines[i]);
            i += 1;
        }
        let (mut fragment, mut scripting) = (false, None);
        while lines[i] != "#document" {
            match lines[i] {
                "#document-fragment" => fragment = true,
                "#script-off" => scripting = Some(false),
                "#script-on" => scripting = Some(true),
                _ => {}
            }
            i += 1;
        }
        i += 1;
        let mut doc = Vec::new();
        // The document ends at an empty line followed by the next test, or at the end.
        while i < lines.len() && !(lines[i].is_empty() && (i + 1 >= lines.len() || lines[i + 1] == "#data")) {
            doc.push(lines[i]);
            i += 1;
        }
        out.push(Case { file: file.to_string(), data: data.join("\n"), fragment, scripting, expected: doc.join("\n") });
    }
    out
}

fn svg_tag(name: &str) -> &str {
    const T: [(&str, &str); 37] = [
        ("altglyph", "altGlyph"),
        ("altglyphdef", "altGlyphDef"),
        ("altglyphitem", "altGlyphItem"),
        ("animatecolor", "animateColor"),
        ("animatemotion", "animateMotion"),
        ("animatetransform", "animateTransform"),
        ("clippath", "clipPath"),
        ("feblend", "feBlend"),
        ("fecolormatrix", "feColorMatrix"),
        ("fecomponenttransfer", "feComponentTransfer"),
        ("fecomposite", "feComposite"),
        ("feconvolvematrix", "feConvolveMatrix"),
        ("fediffuselighting", "feDiffuseLighting"),
        ("fedisplacementmap", "feDisplacementMap"),
        ("fedistantlight", "feDistantLight"),
        ("fedropshadow", "feDropShadow"),
        ("feflood", "feFlood"),
        ("fefunca", "feFuncA"),
        ("fefuncb", "feFuncB"),
        ("fefuncg", "feFuncG"),
        ("fefuncr", "feFuncR"),
        ("fegaussianblur", "feGaussianBlur"),
        ("feimage", "feImage"),
        ("femerge", "feMerge"),
        ("femergenode", "feMergeNode"),
        ("femorphology", "feMorphology"),
        ("feoffset", "feOffset"),
        ("fepointlight", "fePointLight"),
        ("fespecularlighting", "feSpecularLighting"),
        ("fespotlight", "feSpotLight"),
        ("fetile", "feTile"),
        ("feturbulence", "feTurbulence"),
        ("foreignobject", "foreignObject"),
        ("glyphref", "glyphRef"),
        ("lineargradient", "linearGradient"),
        ("radialgradient", "radialGradient"),
        ("textpath", "textPath"),
    ];
    T.iter().find(|(l, _)| *l == name).map_or(name, |(_, s)| s)
}

fn foreign_attr(name: &str) -> String {
    match name {
        "xlink:actuate" | "xlink:arcrole" | "xlink:href" | "xlink:role" | "xlink:show" | "xlink:title"
        | "xlink:type" | "xml:lang" | "xml:space" | "xmlns:xlink" => name.replacen(':', " ", 1),
        "xmlns" => "xmlns xmlns".to_string(),
        _ => name.to_string(),
    }
}

fn dump(doc: &Document, id: NodeId, depth: usize, out: &mut Vec<String>) {
    let pad = "  ".repeat(depth);
    let mut children = true;
    match doc.kind(id) {
        Kind::Element => {
            let name = doc.name(id);
            let ns = doc.ns(id);
            let shown = match ns {
                Ns::Html => name.to_string(),
                Ns::Svg => format!("svg {}", svg_tag(name)),
                Ns::MathMl => format!("math {name}"),
                Ns::Xml => unreachable!("the HTML parser makes no XML elements"),
            };
            out.push(format!("| {pad}<{shown}>"));
            let mut list: Vec<(String, &str)> =
                doc.attrs(id).map(|(n, v)| (if ns == Ns::Html { n.to_string() } else { foreign_attr(n) }, v)).collect();
            list.sort();
            for (n, v) in list {
                out.push(format!("| {pad}  {n}=\"{v}\""));
            }
            if let Some(content) = doc.template_contents(id) {
                out.push(format!("| {pad}  content"));
                for c in doc.children(content) {
                    dump(doc, c, depth + 2, out);
                }
                children = false;
            }
        }
        Kind::Text(t) => out.push(format!("| {pad}\"{t}\"")),
        Kind::Comment(c) => out.push(format!("| {pad}<!-- {c} -->")),
        Kind::Doctype { name, public_id, system_id } => {
            if public_id.is_empty() && system_id.is_empty() {
                out.push(format!("| {pad}<!DOCTYPE {name}>"));
            } else {
                out.push(format!("| {pad}<!DOCTYPE {name} \"{public_id}\" \"{system_id}\">"));
            }
        }
        Kind::Document | Kind::Fragment => {}
    }
    if children {
        for c in doc.children(id) {
            dump(doc, c, depth + 1, out);
        }
    }
}

/// Every element's position among its element siblings, as the document reports it
/// (`:nth-child` reads it), against a count of its siblings; the first that differs. Template
/// contents are left out (selectors do not reach them).
fn position_mismatch(doc: &Document) -> Option<String> {
    for el in doc.descendants(DOCUMENT) {
        let before = doc.preceding_elements(el).count() as u32;
        let after = doc.following_elements(el).count() as u32;
        let want = (before + 1, before + 1 + after);
        let got = doc.element_position(el);
        if got != want {
            return Some(format!("<{}>: position {got:?}, siblings say {want:?}", doc.name(el)));
        }
    }
    None
}

fn serialize(doc: &Document) -> String {
    let mut out = Vec::new();
    for c in doc.children(DOCUMENT) {
        dump(doc, c, 0, &mut out);
    }
    out.join("\n")
}

#[test]
fn html5lib_tree_construction_tests() {
    let entries = std::fs::read_dir(DIR).unwrap_or_else(|e| panic!("{DIR}: {e}; run rig/fetch.sh html5lib-tests"));
    let mut files: Vec<_> =
        entries.map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "dat")).collect();
    files.sort();
    let (mut run, mut skipped, mut failures) = (0, 0, Vec::new());
    for path in &files {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        for case in cases(&name, &std::fs::read_to_string(path).unwrap()) {
            if case.fragment {
                skipped += 1;
                continue;
            }
            let modes: Vec<bool> = case.scripting.map_or(vec![false, true], |s| vec![s]);
            for scripting in modes {
                run += 1;
                let doc = Document::parse_with_scripting(&case.data, scripting);
                let got = serialize(&doc);
                if let Some(wrong) = position_mismatch(&doc) {
                    failures.push(format!(
                        "{} (scripting {scripting})\n#data\n{}\n#element positions\n{wrong}\n",
                        case.file, case.data
                    ));
                }
                if got != case.expected {
                    failures.push(format!(
                        "{} (scripting {scripting})\n#data\n{}\n#expected\n{}\n#got\n{}\n",
                        case.file, case.data, case.expected, got
                    ));
                }
            }
        }
    }
    eprintln!("html5lib tree construction: {run} runs, {} failures, {skipped} fragment tests skipped", failures.len());
    if let Ok(dir) = std::env::var("HTML5LIB_FAILURES") {
        std::fs::write(dir, failures.join("\n=========\n")).unwrap();
    }
    assert!(
        failures.is_empty(),
        "{} of {run} failed:\n{}",
        failures.len(),
        failures.iter().take(8).cloned().collect::<Vec<_>>().join("\n")
    );
}

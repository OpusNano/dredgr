//! dredgr-engine's XML reader, which reads Torznab and Newznab answers, definitions' XML pages
//! and an imported `config.xml`: no panic, both readers (plain and qualified names) accept and
//! refuse the same documents, consistent tree links, no element deeper than
//! [`MAX_DEPTH`], no attribute twice on an element, and no more text than the input and
//! [`MAX_FROM_ENTITIES`] can make. The whole input, read as UTF-8 with invalid sequences
//! replaced, is the document.

use dredgr_engine::html::xml::{MAX_DEPTH, MAX_FROM_ENTITIES};
use dredgr_engine::html::{DOCUMENT, Document};

/// Panics when a reader panics, the two readers disagree, or a document breaks a bound above.
pub fn check(input: &[u8]) {
    let text = String::from_utf8_lossy(input);
    match (Document::parse_xml(&text), Document::parse_xml_qualified(&text)) {
        (Ok(plain), Ok(qualified)) => {
            for doc in [&plain, &qualified] {
                check_doc(doc, text.len());
            }
            assert_eq!(plain.node_count(), qualified.node_count(), "the readers build different trees");
            assert_eq!(plain.text(DOCUMENT), qualified.text(DOCUMENT), "the readers read different text");
        }
        (Err(plain), Err(qualified)) => assert_eq!(plain, qualified, "the readers fail differently"),
        (plain, qualified) => panic!("one reader fails: {:?}, {:?}", plain.err(), qualified.err()),
    }
}

fn check_doc(doc: &Document, input_len: usize) {
    crate::html::check_tree(doc, false);
    // A UTF-16 code unit is at most 3 bytes of UTF-8; everything else is decoded from the input,
    // which it never outgrows.
    let mut len = doc.text(DOCUMENT).len();
    for id in doc.descendants(DOCUMENT) {
        let mut depth = 1;
        let mut up = id;
        while let Some(p) = doc.parent(up).filter(|&p| p != DOCUMENT) {
            depth += 1;
            up = p;
        }
        assert!(depth <= MAX_DEPTH, "element {id} at depth {depth}");
        let names: Vec<&str> = doc.attrs(id).map(|(n, _)| n).collect();
        for (i, n) in names.iter().enumerate() {
            assert!(!names[..i].contains(n), "element {id} has attribute {n:?} twice");
        }
        len += doc.attrs(id).map(|(_, v)| v.len()).sum::<usize>();
    }
    assert!(len <= input_len + 3 * MAX_FROM_ENTITIES, "{len} bytes of text from {input_len} of input");
}

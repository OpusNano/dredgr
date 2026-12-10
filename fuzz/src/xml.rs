//! dredgr-engine's XML reader, which reads Torznab and Newznab answers, definitions' XML pages
//! and an imported `config.xml`: no panic, both readers (plain and qualified names) accept and
//! refuse the same documents, consistent tree links, no element deeper than
//! [`MAX_DEPTH`], no attribute twice on an element, and no more text than the input and
//! [`MAX_FROM_ENTITIES`] can make. The whole input, read as UTF-8 with invalid sequences
//! replaced, is the document. The input is also a Torznab and a Newznab feed, read in one pass
//! without a tree: no panic, and refused as not well-formed exactly when a tree of it is.

use dredgr_engine::date::{Clock, Timestamp, UTC};
use dredgr_engine::html::xml::{MAX_DEPTH, MAX_FROM_ENTITIES};
use dredgr_engine::html::{DOCUMENT, Document};
use dredgr_engine::newznab::{Caps, FeedError, Indexer, Protocol, Settings};
use dredgr_engine::search::{Query, Response};

/// Panics when a reader panics, the readers disagree, or a document breaks a bound above.
pub fn check(input: &[u8]) {
    check_feed(input);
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

/// The feed reader against the caps reader, which builds a tree of the same text.
fn check_feed(input: &[u8]) {
    let resp = Response { status: 200, headers: vec![], body: input.to_vec() };
    let url = "http://site.example/api?t=search";
    let xml_error = |r: Result<(), FeedError>| match r {
        Err(FeedError::Xml(m)) => Some(m),
        _ => None,
    };
    let tree = xml_error(Caps::parse(&resp, url, Protocol::Torrent).map(drop));
    let clock = Clock { now: Timestamp(0), zone: &UTC };
    for protocol in [Protocol::Torrent, Protocol::Usenet] {
        let ix = Indexer { settings: Settings { protocol, ..Settings::default() }, caps: Caps::default() };
        let read = xml_error(ix.read(&Query::default(), &resp, url, &clock).map(drop));
        assert_eq!(read, tree, "the feed reader and the tree reader refuse differently");
    }
}

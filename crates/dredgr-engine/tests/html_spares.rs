//! The HTML parser's spare buffers: kept per thread for its next parse, freed by
//! `release_spares` from any thread. A test binary of its own: `spare_bytes` counts every thread's,
//! so no other test may parse meanwhile.

use dredgr_engine::html::{release_spares, spare_bytes, Document, DOCUMENT};

fn page(rows: usize) -> String {
    let mut s = String::from("<!doctype html><html><head><title>t</title></head><body><table>");
    for i in 0..rows {
        s.push_str(&format!("<tr class=\"row\"><td><a href=\"/t/{i}\">Name {i}</a></td><td>{i} MB</td></tr>"));
    }
    s.push_str("</table></body></html>");
    s
}

/// The page's text and node count: what a parse into reused buffers must read the same.
fn names(doc: &Document) -> (String, usize) {
    (doc.text(DOCUMENT), doc.node_count())
}

#[test]
fn spares_are_shared_and_released_from_any_thread() {
    let text = page(200);
    release_spares();
    assert_eq!(spare_bytes(), 0);

    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let (parsed_tx, parsed_rx) = std::sync::mpsc::channel::<(String, usize)>();
    let t = text.clone();
    let worker = std::thread::spawn(move || {
        let doc = Document::parse(&t);
        parsed_tx.send(names(&doc)).unwrap();
        drop(doc);
        parsed_tx.send((String::new(), 0)).unwrap();
        done_rx.recv().unwrap();
    });
    let first = parsed_rx.recv().unwrap();
    assert!(first.0.contains("Name 199") && first.1 > 1000, "{} nodes", first.1);
    parsed_rx.recv().unwrap();
    let one = spare_bytes();
    assert!(one > text.len(), "one page's buffers kept: {one} bytes for a {} byte page", text.len());

    let doc = Document::parse(&text);
    assert_eq!(names(&doc), first, "a parse into fresh buffers reads the same");
    let parsed = spare_bytes();
    assert!(parsed > one && parsed < one + one / 8, "the worker's set is still kept: {parsed} against {one}");
    drop(doc);
    let two = spare_bytes();
    assert!(two >= 2 * one - one / 8, "a set per thread: {two} against one {one}");
    let doc = Document::parse(&text);
    assert_eq!(names(&doc), first, "a parse into reused buffers reads the same");
    assert_eq!(spare_bytes(), parsed, "this thread's set is in use again");
    drop(doc);
    assert_eq!(spare_bytes(), two);

    release_spares();
    assert_eq!(spare_bytes(), 0);
    let doc = Document::parse(&text);
    assert_eq!(names(&doc), first, "a parse after a release reads the same");
    drop(doc);
    done_tx.send(()).unwrap();
    worker.join().unwrap();
}

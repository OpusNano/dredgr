use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::import::zip::tests::archive;

const RIG: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../rig/defs");

fn rig_def(id: &str) -> Vec<u8> {
    std::fs::read(format!("{RIG}/{id}.yml")).expect("rig definition")
}

/// A temporary folder of the test's own, removed when the test ends (passing or not).
struct Scratch(PathBuf);

impl std::ops::Deref for Scratch {
    type Target = PathBuf;
    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch(name: &str) -> Scratch {
    let d = std::env::temp_dir().join(format!("dredgr-upstream-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("dir");
    Scratch(d)
}

fn names(dir: &Path) -> Vec<String> {
    let mut n: Vec<String> = std::fs::read_dir(dir).expect("dir").map(|e| e.expect("entry").file_name().to_string_lossy().into_owned()).collect();
    n.sort();
    n
}

fn modified(path: &Path) -> std::time::SystemTime {
    std::fs::metadata(path).and_then(|m| m.modified()).expect("mtime")
}

/// On schedule 24 h after the last check of the same source with the folder there; at once for
/// a new source, a missing record or a missing folder; after a failure 5 min, doubling to 24 h,
/// never before the schedule.
#[test]
fn asks_on_the_schedule_and_backs_off() {
    let meta = Meta { url: "https://a/p.zip".into(), last_modified: None, checked: 1_000_000, files: 3 };
    let ok = Status::default();
    assert_eq!(due(Some(&meta), "https://a/p.zip", true, &ok), 1_000_000 + 86_400);
    assert_eq!(due(Some(&meta), "https://b/p.zip", true, &ok), i64::MIN, "a new source");
    assert_eq!(due(Some(&meta), "https://a/p.zip", false, &ok), i64::MIN, "the folder is gone");
    assert_eq!(due(None, "https://a/p.zip", true, &ok), i64::MIN, "never downloaded");
    let failed = |n, at| Status { url: "https://a/p.zip".into(), last_try: Some(at), failures: n, error: Some("x".into()), last_done: None };
    assert_eq!(due(None, "https://a/p.zip", false, &failed(1, 5_000)), 5_300);
    assert_eq!(due(None, "https://a/p.zip", false, &failed(3, 5_000)), 5_000 + 1_200);
    assert_eq!(due(None, "https://a/p.zip", false, &failed(40, 5_000)), 5_000 + 86_400, "at most a day");
    assert_eq!(due(Some(&meta), "https://a/p.zip", true, &failed(1, 1_000_100)), 1_000_000 + 86_400, "the schedule when later");
    assert_eq!(due(Some(&meta), "https://a/p.zip", true, &failed(1, 1_090_000)), 1_090_300, "the retry when later");
    assert_eq!(due(None, "https://b/p.zip", false, &failed(3, 5_000)), i64::MIN, "another source: at once");
    assert_eq!([1, 2, 3, 4, 9, 10].map(retry_after), [300, 600, 1_200, 2_400, 76_800, 86_400]);
}

/// The folder mirrors the archive: new and changed files written, unchanged ones untouched (their
/// modification time kept), dropped ones removed, entries that are not top-level definitions
/// skipped, other files of the folder left alone.
#[test]
fn mirrors_the_archive_and_leaves_unchanged_files_alone() {
    let root = scratch("mirror");
    let dir = root.join("upstream");
    let first = archive(&[("a.yml", "a1"), ("b.yml", "b1"), ("schema.json", "{}"), ("sub/c.yml", "c"), (".hidden.yml", "h"), ("Bittorrentfiles.yml", "B")]);
    assert_eq!(install(&dir, &first, &|_| false), Ok(Installed { files: 3, written: 3, removed: 0, kept: 0, skipped: 3 }));
    assert_eq!(names(&dir), ["Bittorrentfiles.yml", "a.yml", "b.yml"]);
    std::fs::write(dir.join("notes.txt"), "mine").expect("write");
    let a_time = modified(&dir.join("a.yml"));
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(install(&dir, &first, &|_| false), Ok(Installed { files: 3, written: 0, removed: 0, kept: 0, skipped: 3 }));
    let second = archive(&[("a.yml", "a1"), ("b.yml", "b2"), ("d.yml", "d1")]);
    assert_eq!(install(&dir, &second, &|_| false), Ok(Installed { files: 3, written: 2, removed: 1, kept: 0, skipped: 0 }));
    assert_eq!(names(&dir), ["a.yml", "b.yml", "d.yml", "notes.txt"]);
    assert_eq!(modified(&dir.join("a.yml")), a_time, "an unchanged file is not written");
    assert_eq!(std::fs::read(dir.join("b.yml")).expect("b"), b"b2");
}

/// An archive that cannot be read whole, holds no definition, or holds one twice changes nothing,
/// and leaves no file of its own behind.
#[test]
fn a_bad_archive_changes_nothing() {
    let root = scratch("bad");
    let dir = root.join("upstream");
    let good = archive(&[("a.yml", "a1"), ("b.yml", "b1")]);
    install(&dir, &good, &|_| false).expect("first");
    // The second file's data damaged after the first file was staged: its CRC-32 fails.
    let mut damaged = archive(&[("a.yml", "a2"), ("b.yml", "b2")]);
    let at = damaged.windows(2).position(|w| w == b"b2").expect("b's data");
    damaged[at + 1] ^= 1;
    let why = install(&dir, &damaged, &|_| false).unwrap_err();
    assert!(why.contains("b.yml") && why.contains("CRC-32"), "{why}");
    for bad in [archive(&[("schema.json", "{}")]), archive(&[("a.yml", "x"), ("a.yml", "y")]), b"not an archive".to_vec(), Vec::new()] {
        assert!(install(&dir, &bad, &|_| false).is_err());
    }
    assert_eq!(names(&dir), ["a.yml", "b.yml"]);
    assert_eq!((std::fs::read(dir.join("a.yml")).expect("a"), std::fs::read(dir.join("b.yml")).expect("b")), (b"a1".to_vec(), b"b1".to_vec()));
}

/// The redirect targets taken: absolute URLs and paths on the same site.
#[test]
fn follows_absolute_and_path_redirects() {
    assert_eq!(follow("https://a.example/x/p.zip", "https://b.example/q.zip").as_deref(), Some("https://b.example/q.zip"));
    assert_eq!(follow("https://a.example:8443/x/p.zip?y", "/r/q.zip").as_deref(), Some("https://a.example:8443/r/q.zip"));
    assert_eq!(follow("http://a.example", "/q.zip").as_deref(), Some("http://a.example/q.zip"));
    assert_eq!(follow("https://a.example/x/p.zip", "q.zip"), None);
    assert_eq!(follow("https://a.example/x/p.zip", "//b.example/q.zip"), None);
}

/// A local source: each request's head is kept, and answered with `answer(n, head)`'s bytes.
pub(crate) struct Source {
    pub(crate) url: String,
    pub(crate) heads: Arc<Mutex<Vec<String>>>,
}

pub(crate) async fn source(answer: impl Fn(usize, &str) -> Vec<u8> + Send + Sync + 'static) -> Source {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let heads = Arc::new(Mutex::new(Vec::new()));
    let (answer, kept, count) = (Arc::new(answer), Arc::clone(&heads), Arc::new(AtomicUsize::new(0)));
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else { return };
            let (answer, kept, count) = (Arc::clone(&answer), Arc::clone(&kept), Arc::clone(&count));
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&buf).into_owned();
                kept.lock().expect("heads").push(head.clone());
                let bytes = answer(count.fetch_add(1, Ordering::SeqCst), &head);
                let _ = s.write_all(&bytes).await;
            });
        }
    });
    Source { url: format!("http://{addr}/master/12/package.zip"), heads }
}

pub(crate) fn ok(last_modified: &str, body: &[u8]) -> Vec<u8> {
    let mut r = format!("HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nLast-Modified: {last_modified}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
    r.extend_from_slice(body);
    r
}

pub(crate) fn status(line: &str, extra: &str) -> Vec<u8> {
    format!("HTTP/1.1 {line}\r\n{extra}Content-Length: 0\r\nConnection: close\r\n\r\n").into_bytes()
}

fn header<'h>(head: &'h str, name: &str) -> Option<&'h str> {
    head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim()))
}

pub(crate) const DAY1: &str = "Mon, 16 Nov 2026 04:34:31 GMT";
const DAY2: &str = "Tue, 17 Nov 2026 04:34:31 GMT";

/// The first download takes the archive; the next asks `If-Modified-Since` its `Last-Modified`
/// and keeps the folder on 304; a changed archive (behind a redirect) is mirrored; a failing
/// source changes neither the folder nor the record. The catalogue offers what was downloaded
/// after the custom folder, which hides a downloaded definition of the same name.
#[tokio::test]
async fn downloads_then_asks_whether_it_changed() {
    let (html, json, login) = (rig_def("dredgrbenchhtml"), rig_def("dredgrbenchjson"), rig_def("dredgrbenchlogin"));
    let v1 = archive(&[("dredgrbenchhtml.yml", &html), ("dredgrbenchjson.yml", &json)]);
    let v2 = archive(&[("dredgrbenchhtml.yml", &html), ("dredgrbenchlogin.yml", &login)]);
    let src = source(move |n, head| match n {
        0 => ok(DAY1, &v1),
        1 if header(head, "if-modified-since") == Some(DAY1) => status("304 Not Modified", ""),
        2 => status("302 Found", "Location: /moved/package.zip\r\n"),
        3 if head.starts_with("GET /moved/package.zip ") => ok(DAY2, &v2),
        _ => status("503 Service Unavailable", ""),
    })
    .await;
    let data = scratch("download");
    let st = state(&data, &src.url);
    let done = refresh(&st, &st.system.apps, &src.url, None, 100).await.expect("downloaded");
    assert_eq!(done, Done::Installed(Installed { files: 2, written: 2, removed: 0, kept: 0, skipped: 0 }));
    let meta = read_meta(&data).expect("recorded");
    assert_eq!(meta, Meta { url: src.url.clone(), last_modified: Some(DAY1.into()), checked: 100, files: 2 });
    assert_eq!(header(&src.heads.lock().expect("heads")[0], "if-modified-since"), None, "nothing to compare with yet");

    let custom = data.join("definitions").join("custom");
    std::fs::create_dir_all(&custom).expect("custom");
    std::fs::write(custom.join("dredgrbenchjson.yml"), &json).expect("custom definition");
    let catalogue = crate::catalogue::Catalogue::new(vec![custom.clone(), dir(&data)]);
    let offered: Vec<(String, PathBuf)> = catalogue.list().iter().map(|s| (s.id.clone(), s.path.clone())).collect();
    assert_eq!(offered, [("dredgrbenchhtml".to_string(), dir(&data).join("dredgrbenchhtml.yml")), ("dredgrbenchjson".to_string(), custom.join("dredgrbenchjson.yml"))]);

    let html_time = modified(&dir(&data).join("dredgrbenchhtml.yml"));
    assert_eq!(refresh(&st, &st.system.apps, &src.url, Some(&meta), 200).await, Ok(Done::Unchanged));
    let meta = read_meta(&data).expect("recorded");
    assert_eq!((meta.checked, meta.last_modified.as_deref(), meta.files), (200, Some(DAY1), 2));

    let done = refresh(&st, &st.system.apps, &src.url, Some(&meta), 300).await.expect("changed");
    assert_eq!(done, Done::Installed(Installed { files: 2, written: 1, removed: 1, kept: 0, skipped: 0 }));
    assert_eq!(names(&dir(&data)), ["dredgrbenchhtml.yml", "dredgrbenchlogin.yml"]);
    assert_eq!(modified(&dir(&data).join("dredgrbenchhtml.yml")), html_time);
    let meta = read_meta(&data).expect("recorded");
    assert_eq!((meta.checked, meta.last_modified.as_deref()), (300, Some(DAY2)));
    assert_eq!(header(&src.heads.lock().expect("heads")[2], "if-modified-since"), Some(DAY1));
    let ids: Vec<String> = catalogue.list().iter().map(|s| s.id.clone()).collect();
    assert_eq!(ids, ["dredgrbenchhtml", "dredgrbenchjson", "dredgrbenchlogin"]);

    assert_eq!(refresh(&st, &st.system.apps, &src.url, Some(&meta), 400).await, Err("answered 503".into()));
    assert_eq!(read_meta(&data), Some(meta));
    assert_eq!(names(&dir(&data)), ["dredgrbenchhtml.yml", "dredgrbenchlogin.yml"]);
}

fn state(data: &Path, url: &str) -> Arc<crate::api::State> {
    let mut settings = crate::settings::Settings::default();
    settings.set(crate::settings::Name::DefinitionsUrl, url, crate::settings::Source::File).expect("url");
    let system = crate::api::System { data_dir: data.to_path_buf(), settings: Mutex::new(settings), ..Default::default() };
    Arc::new(crate::api::State {
        api_key: "k".into(),
        url_base: String::new(),
        deadline: Duration::from_secs(10).into(),
        config: crate::store::Current::new(crate::api::Snapshot { indexers: Default::default() }),
        hosts: crate::transport::HostQueue::default(),
        zone: crate::tz::LocalZone::utc(),
        links: crate::links::LinkKey::from_bytes([7; crate::links::KEY_LEN]),
        system,
    })
}

async fn until(state: &crate::api::State, what: impl Fn(&Status) -> bool) -> Status {
    let start = std::time::Instant::now();
    loop {
        let s = state.system.definitions.status();
        if what(&s) {
            return s;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "the refresh did not get there: {s:?}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// The loop: nothing is asked while the setting is empty; set, the source is asked at once; a
/// failing source is counted and tried again later; a source asked recently is not asked again
/// at the next start.
#[tokio::test]
async fn the_refresh_runs_when_set_and_counts_failures() {
    let html = rig_def("dredgrbenchhtml");
    let body = archive(&[("dredgrbenchhtml.yml", &html)]);
    let src = source(move |n, _| if n == 0 { ok(DAY1, &body) } else { status("500 Internal Server Error", "") }).await;
    let data = scratch("loop");
    let state = state(&data, "");
    let task = tokio::spawn(run(Arc::clone(&state)));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(src.heads.lock().expect("heads").is_empty() && !dir(&data).exists(), "off: nothing asked");

    state.system.settings.lock().expect("settings").set(crate::settings::Name::DefinitionsUrl, &src.url, crate::settings::Source::Api).expect("url");
    state.system.definitions.wake();
    let s = until(&state, |s| s.last_done.is_some()).await;
    assert_eq!((s.last_done, s.failures), (Some(Done::Installed(Installed { files: 1, written: 1, removed: 0, kept: 0, skipped: 0 })), 0));
    assert_eq!(names(&dir(&data)), ["dredgrbenchhtml.yml"]);
    task.abort();

    // A new start a moment later: the record says the source was asked; nothing is sent.
    let again = self::state(&data, &src.url);
    let task = tokio::spawn(run(Arc::clone(&again)));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(src.heads.lock().expect("heads").len(), 1, "asked within the day");
    task.abort();

    // The record gone: asked at once; the source fails; counted, the folder kept.
    std::fs::remove_file(meta_path(&data)).expect("record");
    let third = self::state(&data, &src.url);
    let task = tokio::spawn(run(Arc::clone(&third)));
    let s = until(&third, |s| s.failures > 0).await;
    assert_eq!((s.failures, s.error.as_deref(), s.last_done), (1, Some("answered 500"), None));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(third.system.definitions.status().failures, 1, "not asked again before 5 min");
    assert_eq!(names(&dir(&data)), ["dredgrbenchhtml.yml"]);
    task.abort();
}

fn read_names(dir: &Path) -> String {
    std::fs::read_to_string(dir.join(crate::catalogue::DROPPED)).unwrap_or_default()
}

/// A file the archive drops is kept while an indexer uses it (named in `.dropped`, not offered,
/// its id left to a later folder, still read by its path), and removed at the first refresh
/// after no indexer does, an unchanged archive's included; one the archive holds again is
/// offered again.
#[test]
fn keeps_a_dropped_definition_an_indexer_uses() {
    let (html, json) = (rig_def("dredgrbenchhtml"), rig_def("dredgrbenchjson"));
    let root = scratch("kept");
    let (dir, later) = (root.join("upstream"), root.join("later"));
    std::fs::create_dir_all(&later).expect("later");
    let v1 = archive(&[("a.yml", &html), ("b.yml", &json)]);
    let v2 = archive(&[("a.yml", &html)]);
    install(&dir, &v1, &|_| false).expect("v1");
    let used = |n: &str| n == "b.yml";
    assert_eq!(install(&dir, &v2, &used), Ok(Installed { files: 1, written: 0, removed: 0, kept: 1, skipped: 0 }));
    assert_eq!((names(&dir), read_names(&dir)), (vec![".dropped".to_string(), "a.yml".into(), "b.yml".into()], "b.yml\n".to_string()));

    let c = crate::catalogue::Catalogue::new(vec![dir.clone(), later.clone()]);
    assert_eq!(c.list().iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["a"], "not offered");
    assert!(c.find("b").is_none());
    assert_eq!(c.describe(&dir.join("b.yml")).expect("read by its path").name, "dredgr bench JSON");
    let files: Vec<(String, bool)> = c.files().into_iter().map(|f| (f.id, matches!(f.state, crate::catalogue::FileState::Dropped))).collect();
    assert_eq!(files, [("a".to_string(), false), ("b".to_string(), true)]);
    // The id is free for a later folder's file.
    std::fs::write(later.join("b.yml"), &html).expect("later b");
    assert_eq!(c.find("b").expect("the later folder's").path, later.join("b.yml"));
    assert_eq!(c.list().iter().map(|s| (s.id.as_str(), s.path.clone())).collect::<Vec<_>>(), [("a", dir.join("a.yml")), ("b", later.join("b.yml"))]);
    std::fs::remove_file(later.join("b.yml")).expect("remove");

    // Back in the archive: offered again, `.dropped` gone.
    assert_eq!(install(&dir, &v1, &used), Ok(Installed { files: 2, written: 0, removed: 0, kept: 0, skipped: 0 }));
    assert_eq!(names(&dir), ["a.yml", "b.yml"]);
    assert_eq!(c.find("b").expect("offered").path, dir.join("b.yml"));

    // Dropped again and used; then an unchanged archive once no indexer uses it: removed.
    install(&dir, &v2, &used).expect("v2");
    assert_eq!(settle_dropped(&dir, None, &used), Ok((0, 1)), "still used");
    assert_eq!(read_names(&dir), "b.yml\n");
    assert_eq!(settle_dropped(&dir, None, &|_| false), Ok((1, 0)));
    assert_eq!(names(&dir), ["a.yml"]);
    // A dropped file no indexer uses goes at once.
    assert_eq!(install(&dir, &v1, &|_| false).map(|i| i.written), Ok(1));
    assert_eq!(install(&dir, &v2, &|_| false), Ok(Installed { files: 1, written: 0, removed: 1, kept: 0, skipped: 0 }));
    assert_eq!(names(&dir), ["a.yml"]);
}

/// The name of the definition `r` was compiled from.
fn name(r: &crate::indexer::Ready) -> String {
    match &r.engine {
        crate::indexer::Engine::Definition { def, .. } => def.definition.name.clone(),
        crate::indexer::Engine::Torznab(_) | crate::indexer::Engine::Native(_) => unreachable!("a definition"),
    }
}

/// An indexer whose definition file changed after it was compiled is made anew on it (its
/// back-off carried over); one not yet compiled, or whose file is gone, is left as it is.
#[tokio::test]
async fn an_indexer_takes_its_changed_definition() {
    let data = scratch("changed");
    let path = data.join("x.yml");
    std::fs::write(&path, rig_def("dredgrbenchhtml")).expect("write");
    let cfg = crate::config::IndexerConfig { id: 4, name: "x".into(), definition: Some(path.clone()), torznab: None, native: None, newznab: None, base_url: "http://127.0.0.1:9/".into(), settings: Vec::new(), request_timeout_s: None, tags: Vec::new(), sync_profile: 1, options: Default::default(), source: Default::default() };
    let st = state(&data, "");
    crate::native::indexers::swap(&st, 4, Some(Arc::new(crate::indexer::Indexer::new(cfg))));
    let old = st.indexer(4).expect("indexer");
    std::fs::write(&path, rig_def("dredgrbenchjson")).expect("changed before the compile");
    assert!(!old.definition_changed(), "not compiled yet: it reads the file as it is");
    assert_eq!(name(&old.ready().await.expect("compiled")), "dredgr bench JSON");
    assert_eq!(take_changed(&st).await, 0);

    old.record(&Err(crate::indexer::Failure::new("down")), st.now_ms());
    std::fs::write(&path, rig_def("dredgrbenchhtml")).expect("changed");
    assert!(old.definition_changed());
    assert_eq!(take_changed(&st).await, 1);
    let new = st.indexer(4).expect("indexer");
    assert!(!Arc::ptr_eq(&old, &new) && !new.definition_changed());
    assert_eq!(name(&new.ready().await.expect("compiled")), "dredgr bench HTML");
    assert_eq!(new.status(st.now_ms()), old.status(st.now_ms()), "the back-off carried over");
    assert!(new.status(st.now_ms()).disabled_until.is_some());
    assert_eq!(take_changed(&st).await, 0, "taken once");

    std::fs::remove_file(&path).expect("remove");
    assert!(!new.definition_changed(), "gone: the running definition stays");
    assert_eq!(take_changed(&st).await, 0);
}

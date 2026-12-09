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
    let mut n: Vec<String> = std::fs::read_dir(dir)
        .expect("dir")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    n.sort();
    n
}

fn modified(path: &Path) -> std::time::SystemTime {
    std::fs::metadata(path).and_then(|m| m.modified()).expect("mtime")
}

/// On schedule 24 h after the last check with the folder there; at once without a record or
/// the folder; after a failure 5 min, doubling to 24 h, never before the schedule.
#[test]
fn asks_on_the_schedule_and_backs_off() {
    let meta = Meta { url: "https://a/p.zip".into(), checked: 1_000_000, files: 3, ..Meta::default() };
    let ok = Status::default();
    assert_eq!(due(Some(&meta), true, &ok, false), 1_000_000 + 86_400);
    assert_eq!(due(Some(&meta), false, &ok, false), i64::MIN, "the folder is gone");
    assert_eq!(due(None, true, &ok, false), i64::MIN, "never downloaded");
    let failed = |n, at| Status { last_try: Some(at), failures: n, error: Some("x".into()), last_done: None };
    assert_eq!(due(None, false, &failed(1, 5_000), false), 5_300);
    assert_eq!(due(None, false, &failed(3, 5_000), false), 5_000 + 1_200);
    assert_eq!(due(None, false, &failed(40, 5_000), false), 5_000 + 86_400, "at most a day");
    assert_eq!(due(Some(&meta), true, &failed(1, 1_000_100), false), 1_000_000 + 86_400, "the schedule when later");
    assert_eq!(due(Some(&meta), true, &failed(1, 1_090_000), false), 1_090_300, "the retry when later");
    let jackett = Meta { blocklisted: Some(false), ..meta.clone() };
    assert_eq!(due(Some(&jackett), true, &ok, false), 1_000_000 + 86_400);
    assert_eq!(
        due(Some(&jackett), true, &ok, true),
        i64::MIN,
        "filled without the blocklisted files that are now offered"
    );
    assert_eq!(due(Some(&meta), true, &ok, true), 1_000_000 + 86_400, "not Jackett's: the setting does not matter");
    assert_eq!(due(Some(&jackett), true, &failed(1, 1_090_000), true), 1_090_300, "a failed ask still waits");
    assert_eq!([1, 2, 3, 4, 9, 10].map(retry_after), [300, 600, 1_200, 2_400, 76_800, 86_400]);
}

/// Each source's folder: named after its host and path, apart from every other source's (a hash
/// of the whole URL), never `custom` nor hidden; the setting's list read in order.
#[test]
fn each_source_has_a_folder_of_its_own() {
    assert_eq!(folder_name(PROWLARR), "codeload.github.com-Prowlarr-Indexers-zip-refs-heads-master-c8d78fb6");
    assert_eq!(folder_name(JACKETT), "codeload.github.com-Jackett-Jackett-zip-refs-heads-master-8eda8fe5");
    assert_ne!(folder_name("https://a/b-c.zip"), folder_name("https://a/b/c.zip"));
    assert!(folder_name("http://.../custom").starts_with("custom-"));
    let long = folder_name(&format!("https://a.example/{}", "x".repeat(300)));
    assert!(long.len() <= 69 && !long.starts_with('.'), "{long}");
    assert_eq!(sources(DEFAULT_URL).collect::<Vec<_>>(), [PROWLARR, JACKETT]);
    let data = scratch("folders");
    assert_eq!(
        [PROWLARR, JACKETT].map(|u| meta_path(&dir(&data, u))),
        [PROWLARR, JACKETT].map(|u| root(&data).join(format!("{}.json", folder_name(u)))),
        "each source's record of its own"
    );
    assert_eq!(dirs(&data, ""), Vec::<PathBuf>::new());
    let (p, mine) = (dir(&data, PROWLARR), root(&data).join("mine"));
    for d in [&p, &mine, &crate::config::custom_dir(&data)] {
        std::fs::create_dir_all(d).expect("folder");
    }
    assert!(
        !downloaded(&data, &p.join("x.yml")) && downloaded(&data, &root(&data).join("upstream").join("x.yml")),
        "not a source's folder before its first download"
    );
    claim(&p).expect("a restore claims it");
    assert!(downloaded(&data, &p.join("x.yml")) && read_meta(&data, PROWLARR).is_none(), "a record of no source");
    assert!(
        !downloaded(&data, &crate::config::custom_dir(&data).join("x.yml"))
            && !downloaded(&data, &mine.join("x.yml"))
            && !downloaded(&data, &root(&data).join("x.yml"))
    );
    assert!(!downloaded(&data, Path::new("/elsewhere/x/x.yml")));
    assert_eq!(retired(&data, ""), std::slice::from_ref(&p), "the user's own folder is not a source no longer listed");
    assert_eq!(catalogue_dirs(&data, PROWLARR), [p]);
}

/// The folder mirrors the archive: new and changed files written, unchanged ones untouched (their
/// modification time kept), dropped ones removed, entries that are not top-level definitions
/// skipped, other files of the folder left alone.
#[test]
fn mirrors_the_archive_and_leaves_unchanged_files_alone() {
    let root = scratch("mirror");
    let dir = root.join("upstream");
    let first = archive(&[
        ("a.yml", "a1"),
        ("b.yml", "b1"),
        ("schema.json", "{}"),
        ("sub/c.yml", "c"),
        (".hidden.yml", "h"),
        ("Bittorrentfiles.yml", "B"),
    ]);
    assert_eq!(
        install(&dir, &first, &|_| false),
        Ok(Installed { files: 3, written: 3, removed: 0, kept: 0, skipped: 3, blocked: 0 })
    );
    assert_eq!(names(&dir), ["Bittorrentfiles.yml", "a.yml", "b.yml"]);
    std::fs::write(dir.join("notes.txt"), "mine").expect("write");
    let a_time = modified(&dir.join("a.yml"));
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(
        install(&dir, &first, &|_| false),
        Ok(Installed { files: 3, written: 0, removed: 0, kept: 0, skipped: 3, blocked: 0 })
    );
    let second = archive(&[("a.yml", "a1"), ("b.yml", "b2"), ("d.yml", "d1")]);
    assert_eq!(
        install(&dir, &second, &|_| false),
        Ok(Installed { files: 3, written: 2, removed: 1, kept: 0, skipped: 0, blocked: 0 })
    );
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
    let mut damaged = archive(&[("a.yml", "a2"), ("b.yml", "b2")]);
    let at = damaged.windows(2).position(|w| w == b"b2").expect("b's data");
    damaged[at + 1] ^= 1;
    let why = install(&dir, &damaged, &|_| false).unwrap_err();
    assert!(why.contains("b.yml") && why.contains("CRC-32"), "{why}");
    for bad in [
        archive(&[("schema.json", "{}")]),
        archive(&[("a.yml", "x"), ("a.yml", "y")]),
        b"not an archive".to_vec(),
        Vec::new(),
    ] {
        assert!(install(&dir, &bad, &|_| false).is_err());
    }
    assert_eq!(names(&dir), ["a.yml", "b.yml"]);
    assert_eq!(
        (std::fs::read(dir.join("a.yml")).expect("a"), std::fs::read(dir.join("b.yml")).expect("b")),
        (b"a1".to_vec(), b"b1".to_vec())
    );
}

/// The redirect targets taken: absolute URLs and paths on the same site.
#[test]
fn follows_absolute_and_path_redirects() {
    assert_eq!(
        follow("https://a.example/x/p.zip", "https://b.example/q.zip").as_deref(),
        Some("https://b.example/q.zip")
    );
    assert_eq!(
        follow("https://a.example:8443/x/p.zip?y", "/r/q.zip").as_deref(),
        Some("https://a.example:8443/r/q.zip")
    );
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
    assert_eq!(done, Done::Installed(Installed { files: 2, written: 2, removed: 0, kept: 0, skipped: 0, blocked: 0 }));
    let meta = read_meta(&data, &src.url).expect("recorded");
    assert_eq!(
        meta,
        Meta {
            url: src.url.clone(),
            etag: None,
            last_modified: Some(DAY1.into()),
            checked: 100,
            files: 2,
            note: None,
            blocklisted: None
        }
    );
    assert_eq!(header(&src.heads.lock().expect("heads")[0], "if-modified-since"), None, "nothing to compare with yet");

    let custom = data.join("definitions").join("custom");
    std::fs::create_dir_all(&custom).expect("custom");
    std::fs::write(custom.join("dredgrbenchjson.yml"), &json).expect("custom definition");
    let catalogue = crate::catalogue::Catalogue::new(vec![custom.clone(), dir(&data, &src.url)]);
    let offered: Vec<(String, PathBuf)> = catalogue.list().iter().map(|s| (s.id.clone(), s.path.clone())).collect();
    assert_eq!(
        offered,
        [
            ("dredgrbenchhtml".to_string(), dir(&data, &src.url).join("dredgrbenchhtml.yml")),
            ("dredgrbenchjson".to_string(), custom.join("dredgrbenchjson.yml"))
        ]
    );

    let html_time = modified(&dir(&data, &src.url).join("dredgrbenchhtml.yml"));
    assert_eq!(refresh(&st, &st.system.apps, &src.url, Some(&meta), 200).await, Ok(Done::Unchanged));
    let meta = read_meta(&data, &src.url).expect("recorded");
    assert_eq!((meta.checked, meta.last_modified.as_deref(), meta.files), (200, Some(DAY1), 2));

    let done = refresh(&st, &st.system.apps, &src.url, Some(&meta), 300).await.expect("changed");
    assert_eq!(done, Done::Installed(Installed { files: 2, written: 1, removed: 1, kept: 0, skipped: 0, blocked: 0 }));
    assert_eq!(names(&dir(&data, &src.url)), ["dredgrbenchhtml.yml", "dredgrbenchlogin.yml"]);
    assert_eq!(modified(&dir(&data, &src.url).join("dredgrbenchhtml.yml")), html_time);
    let meta = read_meta(&data, &src.url).expect("recorded");
    assert_eq!((meta.checked, meta.last_modified.as_deref()), (300, Some(DAY2)));
    assert_eq!(header(&src.heads.lock().expect("heads")[2], "if-modified-since"), Some(DAY1));
    let ids: Vec<String> = catalogue.list().iter().map(|s| s.id.clone()).collect();
    assert_eq!(ids, ["dredgrbenchhtml", "dredgrbenchjson", "dredgrbenchlogin"]);

    assert_eq!(refresh(&st, &st.system.apps, &src.url, Some(&meta), 400).await, Err("answered 503".into()));
    assert_eq!(read_meta(&data, &src.url), Some(meta));
    assert_eq!(names(&dir(&data, &src.url)), ["dredgrbenchhtml.yml", "dredgrbenchlogin.yml"]);
}

fn state(data: &Path, url: &str) -> Arc<crate::api::State> {
    let mut settings = crate::settings::Settings::default();
    settings.set(crate::settings::Name::DefinitionsUrl, url, crate::settings::Source::File).expect("url");
    let system =
        crate::api::System { data_dir: data.to_path_buf(), settings: Mutex::new(settings), ..Default::default() };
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

async fn until(state: &crate::api::State, url: &str, what: impl Fn(&Status) -> bool) -> Status {
    let start = std::time::Instant::now();
    loop {
        let s = state.system.definitions.status(url);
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
    assert!(src.heads.lock().expect("heads").is_empty() && !dir(&data, &src.url).exists(), "off: nothing asked");

    state
        .system
        .settings
        .lock()
        .expect("settings")
        .set(crate::settings::Name::DefinitionsUrl, &src.url, crate::settings::Source::Api)
        .expect("url");
    state.system.definitions.wake();
    let s = until(&state, &src.url, |s| s.last_done.is_some()).await;
    assert_eq!(
        (s.last_done, s.failures),
        (Some(Done::Installed(Installed { files: 1, written: 1, removed: 0, kept: 0, skipped: 0, blocked: 0 })), 0)
    );
    assert_eq!(names(&dir(&data, &src.url)), ["dredgrbenchhtml.yml"]);
    task.abort();

    let again = self::state(&data, &src.url);
    let task = tokio::spawn(run(Arc::clone(&again)));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(src.heads.lock().expect("heads").len(), 1, "asked within the day");
    task.abort();

    std::fs::remove_file(meta_path(&dir(&data, &src.url))).expect("record");
    let third = self::state(&data, &src.url);
    let task = tokio::spawn(run(Arc::clone(&third)));
    let s = until(&third, &src.url, |s| s.failures > 0).await;
    assert_eq!((s.failures, s.error.as_deref(), s.last_done), (1, Some("answered 500"), None));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(third.system.definitions.status(&src.url).failures, 1, "not asked again before 5 min");
    assert_eq!(names(&dir(&data, &src.url)), ["dredgrbenchhtml.yml"]);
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
    assert_eq!(
        install(&dir, &v2, &used),
        Ok(Installed { files: 1, written: 0, removed: 0, kept: 1, skipped: 0, blocked: 0 })
    );
    assert_eq!(
        (names(&dir), read_names(&dir)),
        (vec![".dropped".to_string(), "a.yml".into(), "b.yml".into()], "b.yml\n".to_string())
    );

    let c = crate::catalogue::Catalogue::new(vec![dir.clone(), later.clone()]);
    assert_eq!(c.list().iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["a"], "not offered");
    assert!(c.find("b").is_none());
    assert_eq!(c.describe(&dir.join("b.yml")).expect("read by its path").name, "dredgr bench JSON");
    let files: Vec<(String, bool)> =
        c.files().into_iter().map(|f| (f.id, matches!(f.state, crate::catalogue::FileState::Dropped))).collect();
    assert_eq!(files, [("a".to_string(), false), ("b".to_string(), true)]);
    std::fs::write(later.join("b.yml"), &html).expect("later b");
    assert_eq!(c.find("b").expect("the later folder's").path, later.join("b.yml"), "the id is free");
    assert_eq!(
        c.list().iter().map(|s| (s.id.as_str(), s.path.clone())).collect::<Vec<_>>(),
        [("a", dir.join("a.yml")), ("b", later.join("b.yml"))]
    );
    std::fs::remove_file(later.join("b.yml")).expect("remove");

    assert_eq!(
        install(&dir, &v1, &used),
        Ok(Installed { files: 2, written: 0, removed: 0, kept: 0, skipped: 0, blocked: 0 })
    );
    assert_eq!(names(&dir), ["a.yml", "b.yml"], "`.dropped` gone");
    assert_eq!(c.find("b").expect("offered again").path, dir.join("b.yml"));

    install(&dir, &v2, &used).expect("v2");
    assert_eq!(settle_dropped(&dir, None, &used), Ok((0, 1)), "still used");
    assert_eq!(read_names(&dir), "b.yml\n");
    assert_eq!(settle_dropped(&dir, None, &|_| false), Ok((1, 0)), "removed once unused");
    assert_eq!(names(&dir), ["a.yml"]);
    assert_eq!(install(&dir, &v1, &|_| false).map(|i| i.written), Ok(1));
    assert_eq!(
        install(&dir, &v2, &|_| false),
        Ok(Installed { files: 1, written: 0, removed: 1, kept: 0, skipped: 0, blocked: 0 }),
        "unused: removed at once"
    );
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
    let cfg = crate::config::IndexerConfig {
        id: 4,
        name: "x".into(),
        definition: Some(path.clone()),
        torznab: None,
        native: None,
        newznab: None,
        base_url: "http://127.0.0.1:9/".into(),
        settings: Vec::new(),
        request_timeout_s: None,
        tags: Vec::new(),
        sync_profile: 1,
        options: Default::default(),
        source: Default::default(),
    };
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

/// GitHub's archive of Prowlarr/Indexers: v12 over v11 (as `package.zip`), the other versions
/// not read, a newer one noted (its folder, or `VERSIONS`), its blocklist kept in the folder. Of
/// Jackett's: its definitions folder, less the blocked ids. An archive of neither shape changes
/// nothing.
#[test]
fn reads_the_repositories_of_prowlarr_and_jackett() {
    let root = scratch("shapes");
    let p = root.join("p");
    let blocklist = "# Blocklist\n# Format: filename.yml\n\nzz.yml\nyy.yml\n  \n";
    let prowlarr = archive(&[
        ("Indexers-master/", ""),
        ("Indexers-master/README.md", "read me"),
        ("Indexers-master/VERSIONS", "# versions\nCURRENT_VERSION=11\nMAX_VERSION=12\nMIN_VERSION=11\n"),
        ("Indexers-master/definitions/v10/c.yml", "c10"),
        ("Indexers-master/definitions/v11/a.yml", "a11"),
        ("Indexers-master/definitions/v11/b.yml", "b11"),
        ("Indexers-master/definitions/v11/schema.json", "{}"),
        ("Indexers-master/definitions/v12/a.yml", "a12"),
        ("Indexers-master/scripts/blocklist.txt", blocklist),
    ]);
    let s = stage(&p, &prowlarr, &HashSet::new()).expect("staged");
    assert_eq!((s.written, s.skipped, s.blocked, s.note.as_deref()), (2, 7, 0, None));
    assert_eq!(names(&p), [".blocklist", "a.yml", "b.yml"]);
    assert_eq!(
        (std::fs::read(p.join("a.yml")).expect("a"), std::fs::read(p.join(BLOCKLIST)).expect("list")),
        (b"a12".to_vec(), b"yy.yml\nzz.yml\n".to_vec())
    );
    let newer =
        archive(&[("Indexers-master/definitions/v11/a.yml", "a11"), ("Indexers-master/definitions/v13/a.yml", "a13")]);
    let s = stage(&p, &newer, &HashSet::new()).expect("staged");
    assert_eq!(
        (std::fs::read(p.join("a.yml")).expect("a"), s.note.as_deref()),
        (
            b"a11".to_vec(),
            Some("the source holds definitions of schema version 13; dredgr reads versions 12 and 11 only")
        )
    );
    let announced =
        archive(&[("Indexers-master/VERSIONS", "MAX_VERSION=14\n"), ("Indexers-master/definitions/v12/a.yml", "a12")]);
    assert!(stage(&p, &announced, &HashSet::new()).expect("staged").note.is_some_and(|n| n.contains("version 14")));

    let j = root.join("j");
    let jackett = archive(&[
        ("Jackett-master/README.md", "read me"),
        ("Jackett-master/src/Jackett.Common/Definitions/a.yml", "ja"),
        ("Jackett-master/src/Jackett.Common/Definitions/yy.yml", "jy"),
        ("Jackett-master/src/Jackett.Common/Definitions/c.yml", "jc"),
        ("Jackett-master/src/Jackett.Common/Indexers/Definitions/x.yml", "not a definition folder"),
        ("Jackett-master/src/Jackett.Test/Common/Definitions/t.yml", "a test's"),
    ]);
    let blocked: HashSet<String> = blocklist_names(blocklist).into_iter().collect();
    let s = stage(&j, &jackett, &blocked).expect("staged");
    assert_eq!((s.written, s.blocked, s.skipped), (2, 1, 3));
    assert_eq!(names(&j), ["a.yml", "c.yml"]);
    let copied = archive(&[
        ("Jackett-master/src/Jackett.Common/Definitions/a.yml", "ja"),
        ("Jackett-master/src/Jackett.Common/Definitions/therarbg.yml", "t"),
    ]);
    assert_eq!(
        install(&root.join("j2"), &copied, &|_| false).map(|i| (i.files, i.blocked)),
        Ok((1, 1)),
        "blocked by the copy of Prowlarr/Indexers' blocklist"
    );
    let taken = archive(&[
        ("Jackett-master/src/Jackett.Common/Definitions/anirena.yml", "an"),
        ("Jackett-master/src/Jackett.Common/Definitions/magnetz.yml", "m"),
        ("Jackett-master/src/Jackett.Common/Definitions/rutracker-ru.yml", "r"),
    ]);
    assert_eq!(
        install(&root.join("j3"), &taken, &|_| false).map(|i| (i.files, i.blocked)),
        Ok((3, 0)),
        "blocked only for refusing Prowlarr's user agent"
    );
    let listed = archive(&[
        ("Jackett-master/src/Jackett.Common/Definitions/a.yml", "ja"),
        ("Jackett-master/src/Jackett.Common/Definitions/c.yml", "jc"),
        ("Jackett-master/src/Jackett.Common/Definitions/anirena.yml", "an"),
    ]);
    assert_eq!(
        install_listed(&root.join("j4"), &listed, "# blocked\nc.yml\nanirena.yml\n", &|_| false)
            .map(|i| (i.files, i.blocked)),
        Ok((2, 1))
    );
    assert_eq!(names(&root.join("j4")), ["a.yml", "anirena.yml"]);

    for bad in [
        archive(&[("x/readme.md", "")]),
        archive(&[("x/definitions/v13/a.yml", "a13")]),
        archive(&[("x/src/Jackett.Common/Definitions/a.json", "{}")]),
    ] {
        assert!(
            stage(&root.join("none"), &bad, &HashSet::new())
                .is_err_and(|e| e.starts_with("the archive holds no definition"))
        );
    }
    assert!(!root.join("none").exists());
}

/// Two sources whose paths have no dot, like the default ones, so the last dot of each folder's
/// name is in the host: each keeps a record of its own, and a second start within the day asks
/// neither again.
#[tokio::test]
async fn a_second_start_within_the_day_asks_no_source() {
    let html = rig_def("dredgrbenchhtml");
    let body = archive(&[("x.yml", &html)]);
    let (one, two) = (body.clone(), body);
    let first = source(move |_, _| ok(DAY1, &one)).await;
    let second = source(move |_, _| ok(DAY1, &two)).await;
    let (a, b) =
        (first.url.replace("package.zip", "zip/refs/heads/master"), second.url.replace("package.zip", "master"));
    for u in [&a, &b] {
        let name = folder_name(u);
        assert!(name.rfind('.') < name.find('-'), "the last dot of {name} is in the host");
    }
    let text = format!("{a} {b}");
    let data = scratch("restart");
    let st = state(&data, &text);
    let task = tokio::spawn(run(Arc::clone(&st)));
    for u in [&a, &b] {
        until(&st, u, |s| s.last_done.is_some()).await;
    }
    task.abort();
    assert_eq!([&a, &b].map(|u| read_meta(&data, u).map(|m| m.files)), [Some(1), Some(1)]);

    let again = state(&data, &text);
    let task = tokio::spawn(run(Arc::clone(&again)));
    tokio::time::sleep(Duration::from_millis(100)).await;
    task.abort();
    let asked = |s: &Source| s.heads.lock().expect("heads").len();
    assert_eq!((asked(&first), asked(&second)), (1, 1), "asked once each, within the day");
}

fn ok_tagged(etag: &str, body: &[u8]) -> Vec<u8> {
    let mut r = format!("HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nETag: {etag}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
    r.extend_from_slice(body);
    r
}

/// Two sources asked together: the first failing holds up neither the second's download nor
/// the other steps; the second's `ETag` is sent back and its 304 keeps its folder. An indexer on
/// the folder of dredgr before 1.4 moves to the listed source offering its id, and that folder
/// goes once each source was asked; when the first source answers, the indexer moves to its file
/// (the earlier source wins) and the second's stays, hidden.
#[tokio::test]
async fn several_sources_in_order_one_failing() {
    let (html, json, login) = (rig_def("dredgrbenchhtml"), rig_def("dredgrbenchjson"), rig_def("dredgrbenchlogin"));
    let first_body = archive(&[("x.yml", &login)]);
    let first =
        source(move |n, _| if n < 2 { status("503 Service Unavailable", "") } else { ok(DAY1, &first_body) }).await;
    let second_body = archive(&[("x.yml", &json), ("y.yml", &html)]);
    let second = source(move |n, head| match n {
        0 => ok_tagged("\"v1\"", &second_body),
        _ if header(head, "if-none-match") == Some("\"v1\"") => status("304 Not Modified", ""),
        _ => status("500 Internal Server Error", ""),
    })
    .await;
    let (a, b) = (first.url.clone(), second.url.replace("package.zip", "other.zip"));
    let data = scratch("several");
    let st = state(&data, &format!("{a} {b}"));
    let old = root(&data).join("upstream");
    std::fs::create_dir_all(&old).expect("old folder");
    std::fs::write(old.join("x.yml"), &html).expect("old x");
    std::fs::write(old.join("unused.yml"), &html).expect("old unused");
    std::fs::write(
        old.with_extension("json"),
        r#"{"url":"https://indexers.prowlarr.com/master/12/package.zip","last_modified":null,"checked":1,"files":2}"#,
    )
    .expect("old record");
    assert_eq!(
        read_meta_at(&old).map(|m| (m.url, m.etag, m.note)),
        Some(("https://indexers.prowlarr.com/master/12/package.zip".to_string(), None, None)),
        "the record of dredgr before 1.4"
    );
    let cfg = crate::config::IndexerConfig {
        id: 4,
        name: "x".into(),
        definition: Some(old.join("x.yml")),
        torznab: None,
        native: None,
        newznab: None,
        base_url: "http://127.0.0.1:9/".into(),
        settings: Vec::new(),
        request_timeout_s: None,
        tags: Vec::new(),
        sync_profile: 1,
        options: Default::default(),
        source: crate::config::Source::Api,
    };
    crate::native::indexers::swap(&st, 4, Some(Arc::new(crate::indexer::Indexer::new(cfg))));
    let on = |st: &crate::api::State| st.indexer(4).and_then(|ix| ix.cfg.definition.clone()).expect("its file");

    let text = format!("{a} {b}");
    let got = once(&st, &text, false).await;
    assert_eq!(
        got.iter().map(|(u, s)| (u.as_str(), s.failures)).collect::<Vec<_>>(),
        [(a.as_str(), 1), (b.as_str(), 0)]
    );
    assert_eq!(
        got[1].1.last_done,
        Some(Done::Installed(Installed { files: 2, written: 2, removed: 0, kept: 0, skipped: 0, blocked: 0 }))
    );
    assert_eq!(read_meta(&data, &b).map(|m| m.etag), Some(Some("\"v1\"".into())));
    assert!(!dir(&data, &a).exists(), "nothing from the failing source");
    assert_eq!(on(&st), dir(&data, &b).join("x.yml"), "moved to the listed source's file");
    assert!(!old.exists() && !old.with_extension("json").exists(), "the old folder gone with its record");
    assert_eq!(name(&st.indexer(4).expect("x").ready().await.expect("compiled")), "dredgr bench JSON");
    assert_eq!(st.system.catalogue.dirs(), [dir(&data, &a), dir(&data, &b)]);

    let got = once(&st, &text, false).await;
    assert_eq!(
        (got[0].1.failures, got[1].1.last_done),
        (2, Some(Done::Unchanged)),
        "the second answers 304 to its ETag"
    );
    assert_eq!(header(&second.heads.lock().expect("heads")[1], "if-none-match"), Some("\"v1\""));

    let got = once(&st, &text, false).await;
    assert_eq!(
        got[0].1.last_done,
        Some(Done::Installed(Installed { files: 1, written: 1, removed: 0, kept: 0, skipped: 0, blocked: 0 }))
    );
    assert_eq!(on(&st), dir(&data, &a).join("x.yml"), "the earlier source wins");
    assert_eq!(name(&st.indexer(4).expect("x").ready().await.expect("compiled")), "dredgr bench login");
    let files: Vec<(String, bool)> = st
        .system
        .catalogue
        .files()
        .into_iter()
        .map(|f| (f.id, matches!(f.state, crate::catalogue::FileState::Hidden(_))))
        .collect();
    assert_eq!(files, [("x".to_string(), false), ("x".to_string(), true), ("y".to_string(), false)]);
}

/// `offerBlocklistedDefinitions`: Jackett's archive is first taken without the blocklisted
/// `therarbg.yml`; turned on, the source is due at once and asked without its `ETag`, so the
/// unchanged archive is read again and the file written; turned off, the file an indexer uses is
/// kept like a dropped one (no longer offered); then the `ETag` is sent again.
#[tokio::test]
async fn the_blocklisted_definitions_follow_the_setting() {
    let (html, json) = (rig_def("dredgrbenchhtml"), rig_def("dredgrbenchjson"));
    let body = archive(&[
        ("Jackett-master/src/Jackett.Common/Definitions/a.yml", &html),
        ("Jackett-master/src/Jackett.Common/Definitions/therarbg.yml", &json),
    ]);
    let src = source(move |_, head| {
        if header(head, "if-none-match") == Some("\"j1\"") {
            status("304 Not Modified", "")
        } else {
            ok_tagged("\"j1\"", &body)
        }
    })
    .await;
    let data = scratch("blocklisted");
    let st = state(&data, &src.url);
    let folder = dir(&data, &src.url);
    let offer = |on: bool| {
        st.system
            .settings
            .lock()
            .expect("settings")
            .set(crate::settings::Name::OfferBlocklistedDefinitions, &on.to_string(), crate::settings::Source::Api)
            .expect("set")
    };
    let asked = |n: usize| header(&src.heads.lock().expect("heads")[n], "if-none-match").map(str::to_string);

    let got = once(&st, &src.url, false).await;
    assert_eq!(
        got[0].1.last_done,
        Some(Done::Installed(Installed { files: 1, written: 1, removed: 0, kept: 0, skipped: 0, blocked: 1 }))
    );
    assert_eq!(names(&folder), ["a.yml"]);
    assert_eq!(read_meta(&data, &src.url).and_then(|m| m.blocklisted), Some(false));
    assert!(next(&st, &src.url) > st.now(), "not due again before a day");

    offer(true);
    assert_eq!(next(&st, &src.url), i64::MIN, "due at once");
    let got = once(&st, &src.url, true).await;
    assert_eq!(
        got[0].1.last_done,
        Some(Done::Installed(Installed { files: 2, written: 1, removed: 0, kept: 0, skipped: 0, blocked: 0 }))
    );
    assert_eq!(asked(1), None, "asked without the ETag: the archive is unchanged");
    assert_eq!(names(&folder), ["a.yml", "therarbg.yml"]);
    assert_eq!(read_meta(&data, &src.url).and_then(|m| m.blocklisted), Some(true));
    assert_eq!(st.system.catalogue.find("therarbg").map(|f| f.path.clone()), Some(folder.join("therarbg.yml")));

    let cfg = crate::config::IndexerConfig {
        id: 7,
        name: "t".into(),
        definition: Some(folder.join("therarbg.yml")),
        torznab: None,
        native: None,
        newznab: None,
        base_url: "http://127.0.0.1:9/".into(),
        settings: Vec::new(),
        request_timeout_s: None,
        tags: Vec::new(),
        sync_profile: 1,
        options: Default::default(),
        source: crate::config::Source::Api,
    };
    crate::native::indexers::swap(&st, 7, Some(Arc::new(crate::indexer::Indexer::new(cfg))));
    offer(false);
    let got = once(&st, &src.url, true).await;
    assert_eq!(
        got[0].1.last_done,
        Some(Done::Installed(Installed { files: 1, written: 0, removed: 0, kept: 1, skipped: 0, blocked: 1 }))
    );
    assert_eq!(asked(2), None);
    assert_eq!(names(&folder), [".dropped", "a.yml", "therarbg.yml"], "kept for the indexer using it");
    assert_eq!(crate::catalogue::dropped_in(&folder), HashSet::from(["therarbg.yml".to_string()]));
    assert!(st.system.catalogue.find("therarbg").is_none(), "no longer offered");
    assert_eq!(
        st.indexer(7).and_then(|ix| ix.cfg.definition.clone()),
        Some(folder.join("therarbg.yml")),
        "the indexer runs on it"
    );

    let got = once(&st, &src.url, false).await;
    assert_eq!(got[0].1.last_done, Some(Done::Unchanged));
    assert_eq!(asked(3).as_deref(), Some("\"j1\""), "the setting and the folder agree: asked with the ETag");
}

/// The blocklist a Jackett archive is read with, from Prowlarr/Indexers' kept in a listed
/// source's folder or else the copy, never holds the definitions taken despite it: a list naming
/// them is followed for the rest.
#[test]
fn some_blocklisted_definitions_are_taken_anyway() {
    let data = scratch("taken-anyway");
    let copy = blocklist(&data, "");
    assert!(
        copy.contains("therarbg.yml") && copy.contains("ildragonero.yml") && copy.contains("torrentgalaxyclone.yml")
    );
    for name in TAKEN_DESPITE_BLOCKLIST {
        assert!(BLOCKLIST_COPY.contains(name), "{name} is not on the blocklist: no exception needed");
        assert!(!copy.contains(*name), "{name}");
    }
    let url = "https://example.com/Indexers.zip";
    std::fs::create_dir_all(dir(&data, url)).expect("folder");
    std::fs::write(dir(&data, url).join(BLOCKLIST), "anirena.yml\nzz.yml\nrutracker-ru.yml\n").expect("blocklist");
    assert_eq!(blocklist(&data, url), HashSet::from(["zz.yml".to_string()]));
}

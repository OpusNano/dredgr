use super::*;
use crate::store::Store;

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
    let d = crate::testkit::dir(&format!("backup-{name}"));
    Scratch(d)
}

fn put(path: &Path, data: &[u8]) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    std::fs::write(path, data).expect("write");
}

fn bytes(a: Archive) -> Vec<u8> {
    let mut out = Vec::new();
    assert!(
        a.write(&mut |b| {
            out.extend_from_slice(&b);
            true
        })
        .expect("written")
    );
    out
}

fn names(zip: &[u8]) -> Vec<String> {
    zip::entries(zip).expect("entries").into_iter().map(|e| e.name).collect()
}

fn member(z: &[u8], name: &str) -> Vec<u8> {
    let e = zip::entries(z).expect("entries").into_iter().find(|e| e.name == name).expect(name);
    zip::read(z, &e, usize::MAX).expect("read")
}

fn sorted(dir: &Path) -> Vec<String> {
    let mut n: Vec<String> = std::fs::read_dir(dir)
        .map(|r| r.map(|e| e.expect("entry").file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    n.sort();
    n
}

fn config(data_dir: &Path, rest: &str) -> Next {
    let text = format!(r#"{{"data_dir": {}{rest}}}"#, serde_json::Value::from(data_dir.to_string_lossy()));
    Next { config: serde_json::from_str(&text).expect("config"), bytes: Some(text.into_bytes()) }
}

/// A dredgr's data directory `a`: its store with an indexer on a downloaded definition, one on a
/// definition gone from the folder, a Generic Torznab one, a tag, an app's key; the link key;
/// custom and downloaded definitions; the config file `a.json`. Its backup.
async fn backed_up(a: &Path) -> Vec<u8> {
    let store = Store::open(a).expect("store");
    let def = |name: &str| crate::upstream::root(a).join("upstream").join(name).to_string_lossy().into_owned();
    let (x, gone) = (def("x.yml"), def("gone.yml"));
    store
        .call(move |c| {
            c.execute("INSERT INTO indexer (id, name, kind, definition, base_url, source) VALUES (3, 'x', 'definition', ?1, 'https://x.example/', 'api')", [&x])?;
            c.execute("INSERT INTO indexer (id, name, kind, definition, base_url, source) VALUES (4, 'gone', 'definition', ?1, 'https://g.example/', 'api')", [&gone])?;
            c.execute_batch(
                "INSERT INTO indexer (id, name, kind, base_url, api_path, source) VALUES (9, 'tz', 'torznab', 'http://t.example/', '/api', 'api');
                INSERT INTO tag (id, label) VALUES (5, 'held');
                INSERT INTO setting (name, value) VALUES ('apiKey', 'from-the-backup');
                INSERT INTO setting (name, value) VALUES ('urlBase', '/old');
                INSERT INTO setting (name, value) VALUES ('authUser', 'riguser');
                INSERT INTO setting (name, value) VALUES ('authPassword', 'pbkdf2-sha512$10000$AAECAwQFBgcICQoLDA0ODw==$9Y/Jw5Xb6OcN6G98y/cDu9LoRae83Vo3TlUlULlXzZo=');
                INSERT INTO login_session (key, created, last_used, csrf, remember) VALUES (zeroblob(32), 1, 1, 'c', 0);",
            )
        })
        .await
        .expect("rows");
    put(&a.join("link.key"), &[7; crate::links::KEY_LEN]);
    put(&crate::config::custom_dir(a).join("mine.yml"), b"id: mine");
    put(&crate::config::custom_dir(a).join(".hidden.yml"), b"no");
    put(&crate::upstream::root(a).join("upstream").join("x.yml"), b"id: x (the backup's)");
    put(&crate::upstream::root(a).join("upstream").join("unused.yml"), b"id: unused");
    let config_path = a.join("a.json");
    put(&config_path, b"{\"data_dir\": \"a\"}");
    let archive = make(&store, None, a, Some(&config_path), 1_763_469_296).await.expect("backup");
    store.close().await;
    assert!(!a.join(COPY).exists(), "the store's copy is gone once open");
    let size = archive.size();
    let z = bytes(archive);
    assert_eq!(z.len() as u64, size, "the length sent is the archive's");
    z
}

/// The archive: the files a restore needs, in order, readable by the zip reader (each CRC-32
/// checked), the time of the backup in each entry and the offered name, the files owner-only.
#[tokio::test]
async fn a_backup_holds_the_store_and_the_files_beside_it() {
    let a = scratch("holds");
    let z = backed_up(&a).await;
    assert_eq!(
        names(&z),
        [
            "dredgr-backup.json",
            "dredgr.db",
            "link.key",
            "config.json",
            "definitions/custom/mine.yml",
            "definitions/upstream/x.yml"
        ]
    );
    let manifest: serde_json::Value = serde_json::from_slice(&member(&z, MANIFEST)).expect("JSON");
    assert_eq!(
        manifest,
        serde_json::json!({ "dredgr": env!("CARGO_PKG_VERSION"), "made": "2025-11-18T12:34:56Z", "dataDir": a.to_string_lossy() })
    );
    assert_eq!(&member(&z, DB)[..16], b"SQLite format 3\0");
    assert_eq!(member(&z, LINK_KEY), [7; crate::links::KEY_LEN]);
    assert_eq!(member(&z, "definitions/upstream/x.yml"), b"id: x (the backup's)");
    let method =
        |name: &str| zip::entries(&z).expect("entries").into_iter().find(|e| e.name == name).expect(name).method;
    assert_eq!(
        (method(DB), method("definitions/custom/mine.yml")),
        (8, 0),
        "the store deflated, a file deflate would not make smaller stored"
    );
    let db_len = member(&z, DB).len();
    assert!(z.len() < db_len / 2, "the archive ({} bytes) is under half its store ({db_len} bytes)", z.len());
    assert_eq!(
        u16::from_le_bytes([z[10], z[11]]),
        (12 << 11) | (34 << 5) | 28,
        "the first local header's time, in two-second steps"
    );
    assert_eq!(u16::from_le_bytes([z[12], z[13]]), (45 << 9) | (11 << 5) | 18, "the first local header's date");
    let dir = u32::from_le_bytes(z[z.len() - 6..z.len() - 2].try_into().expect("4")) as usize;
    assert_eq!(u16::from_le_bytes([z[dir + 4], z[dir + 5]]) >> 8, 3, "made by Unix");
    assert_eq!(
        u32::from_le_bytes(z[dir + 38..dir + 42].try_into().expect("4")) >> 16,
        0o100_600,
        "a regular file, mode 0600"
    );
    assert_eq!(
        Archive::new(1_763_469_296).name,
        format!("dredgr_backup_v{}_2025.11.18_12.34.56.zip", env!("CARGO_PKG_VERSION"))
    );
    let store = Store::open(&a).expect("store");
    let archive = make(&store, None, &a, None, 0).await.expect("backup");
    let mut pieces = 0;
    assert!(
        !archive
            .write(&mut |_| {
                pieces += 1;
                pieces < 3
            })
            .expect("written")
    );
    assert_eq!(pieces, 3, "stopped when the client goes away");
    store.close().await;
}

/// Restored into another data directory holding a dredgr of its own: staged with the checks of a
/// start, then put in place at the start; definition paths moved to this data directory, the
/// replaced files kept beside, a downloaded definition there kept (the newer download).
#[tokio::test]
async fn a_backup_restores_into_another_data_directory() {
    let (a, b) = (scratch("from"), scratch("to"));
    let z = backed_up(&a).await;
    let store = Store::open(&b).expect("store");
    store.call(|c| c.execute("INSERT INTO indexer (id, name, kind, base_url, api_path, source) VALUES (1, 'mine', 'torznab', 'http://m.example/', '/api', 'api')", [])).await.expect("row");
    store.close().await;
    put(&b.join("link.key"), &[1; crate::links::KEY_LEN]);
    put(&crate::config::custom_dir(&b).join("old.yml"), b"id: old");
    put(&crate::upstream::root(&b).join("upstream").join("x.yml"), b"id: x (downloaded since)");

    let staged = stage(z.clone().into(), &b, Some(config(&b, "")), 1_800_000_000, BODY_LIMIT).await.expect("staged");
    assert_eq!(
        staged,
        Staged {
            made: "2025-11-18T12:34:56Z".into(),
            made_by: env!("CARGO_PKG_VERSION").into(),
            indexers: 3,
            apps: 0,
            tags: 1,
            proxies: 0,
            link_key: true,
            custom_definitions: 1,
            upstream_definitions: 0,
            config_file: ConfigFile::Differs,
            url_base: "/old".into(),
            listen: "127.0.0.1:9696".parse().expect("addr")
        }
    );
    let moved = stage(
        z.clone().into(),
        &b,
        Some(config(&b, r#", "listen": "0.0.0.0:9797", "url_base": "/new""#)),
        1_800_000_000,
        BODY_LIMIT,
    )
    .await
    .expect("staged");
    assert_eq!(
        (moved.url_base.as_str(), moved.listen.to_string().as_str()),
        ("/new", "0.0.0.0:9797"),
        "what the config file sets wins over the backup's"
    );
    assert!(b.join("restore/ready").exists());
    assert_eq!(
        std::fs::read(b.join("link.key")).expect("key"),
        [1; crate::links::KEY_LEN],
        "nothing replaced until the start"
    );

    let applied = apply_staged(&b).expect("applied").expect("a restore");
    assert_eq!(applied.kept_as, ".before-restore-1800000000");
    assert_eq!(apply_staged(&b), Ok(None), "done once");
    assert_eq!(
        sorted(&b),
        [
            "definitions",
            "dredgr.db",
            "dredgr.db.before-restore-1800000000",
            "link.key",
            "link.key.before-restore-1800000000"
        ]
    );
    assert_eq!(sorted(&b.join("definitions")), ["custom", "custom.before-restore-1800000000", "upstream"]);
    assert_eq!(sorted(&crate::config::custom_dir(&b)), ["mine.yml"]);
    assert_eq!(
        std::fs::read(crate::upstream::root(&b).join("upstream").join("x.yml")).expect("x"),
        b"id: x (downloaded since)"
    );
    assert_eq!(std::fs::read(b.join("link.key")).expect("key"), [7; crate::links::KEY_LEN]);
    let store = Store::open(&b).expect("restored store");
    let ix = store.call(|c| crate::store::indexers::load(c)).await.expect("indexers");
    let (user, logins) = store
        .call(|c| {
            Ok((
                crate::store::settings::user(c)?,
                c.query_row("SELECT count(*) FROM login_session", [], |r| r.get::<_, i64>(0))?,
            ))
        })
        .await
        .expect("user");
    assert_eq!(
        (user.map(|u| u.0), logins),
        (Some("riguser".to_string()), 0),
        "the GUI's user back, the backup's login sessions not"
    );
    assert_eq!(
        ix.iter().map(|i| (i.id, i.definition.clone())).collect::<Vec<_>>(),
        [
            (3, Some(crate::upstream::root(&b).join("upstream").join("x.yml"))),
            (4, Some(crate::upstream::root(&b).join("upstream").join("gone.yml"))),
            (9, None)
        ]
    );
    store.close().await;
    let before = rusqlite::Connection::open(b.join("dredgr.db.before-restore-1800000000")).expect("kept");
    assert_eq!(before.query_row("SELECT name FROM indexer", [], |r| r.get::<_, String>(0)).expect("row"), "mine");
    drop(before);

    std::fs::remove_file(crate::upstream::root(&b).join("upstream").join("x.yml")).expect("rm");
    let staged = stage(z.clone().into(), &b, None, 1_800_000_100, BODY_LIMIT).await.expect("staged");
    assert_eq!(
        (staged.upstream_definitions, staged.config_file),
        (1, ConfigFile::Differs),
        "a downloaded definition the data directory lacks put back"
    );
    let no_file = Next { bytes: None, ..config(&b, "") };
    let again =
        stage(z.into(), &b, Some(no_file), 1_800_000_100, BODY_LIMIT).await.expect("staged again over the staged one");
    assert_eq!(again.config_file, ConfigFile::NoneInUse, "a start without a config file: the backup's file unused");
    apply_staged(&b).expect("applied");
    assert_eq!(
        sorted(&b),
        [
            "definitions",
            "dredgr.db",
            "dredgr.db.before-restore-1800000100",
            "link.key",
            "link.key.before-restore-1800000100"
        ],
        "the first restore's copies gone"
    );
    assert_eq!(sorted(&b.join("definitions")), ["custom", "custom.before-restore-1800000100", "upstream"]);
    assert_eq!(
        std::fs::read(crate::upstream::root(&b).join("upstream").join("x.yml")).expect("x"),
        b"id: x (the backup's)"
    );
}

/// What the start would refuse is refused before anything is replaced, and nothing is left
/// staged: not a dredgr backup (a Prowlarr one, damaged, a newer dredgr's store), the config
/// file naming another data directory, no API key, the file's indexer ids taken by the backup's.
#[tokio::test]
async fn refuses_what_the_start_would_refuse() {
    let (a, b) = (scratch("refused-from"), scratch("refused-to"));
    let z = backed_up(&a).await;
    let unreadable = |r: Result<Staged, Refused>, why: &str| match r {
        Err(Refused::Unreadable(w)) => assert!(w.contains(why), "{w}"),
        other => panic!("{other:?}"),
    };
    let would_not_start = |r: Result<Staged, Refused>, why: &str| match r {
        Err(Refused::WouldNotStart(w)) => assert!(w.contains(why), "{w}"),
        other => panic!("{other:?}"),
    };
    unreadable(stage(Bytes::from_static(b"not a zip"), &b, None, 1, BODY_LIMIT).await, "zip");
    let prowlarr = crate::import::zip::tests::archive(&[("prowlarr.db", &b"x"[..]), ("config.xml", &b"<Config/>"[..])]);
    unreadable(stage(prowlarr.into(), &b, None, 1, BODY_LIMIT).await, "POST /import");
    // A stretch of the store's deflated data changed (the second file: after the manifest's). One
    // byte is not enough: in a run of equal bytes it can be a deflate match's distance, and another
    // distance copies the same bytes.
    let mut damaged = z.clone();
    let field = |at: usize, n: usize| z[at..at + n].iter().rev().fold(0usize, |v, &b| v << 8 | usize::from(b));
    let db_header = 30 + field(26, 2) + field(28, 2) + field(18, 4);
    assert_eq!(&z[db_header + 30..db_header + 30 + DB.len()], DB.as_bytes());
    let middle = db_header + 30 + DB.len() + field(db_header + 18, 4) / 2;
    damaged[middle..middle + 64].iter_mut().for_each(|b| *b ^= 0xff);
    unreadable(stage(damaged.into(), &b, None, 1, BODY_LIMIT).await, "dredgr.db: ");
    let newer = scratch("refused-newer");
    let p = newer.join(DB);
    let c = rusqlite::Connection::open(&p).expect("db");
    c.execute_batch(&format!(
        "PRAGMA application_id = {}; PRAGMA user_version = 999; CREATE TABLE t (x);",
        crate::store::APPLICATION_ID
    ))
    .expect("newer");
    drop(c);
    let manifest = member(&z, MANIFEST);
    let archive =
        crate::import::zip::tests::archive(&[(MANIFEST, manifest.clone()), (DB, std::fs::read(&p).expect("db"))]);
    unreadable(stage(archive.into(), &b, None, 1, BODY_LIMIT).await, "newer dredgr");
    let other = crate::import::zip::tests::archive(&[
        (MANIFEST, manifest),
        (DB, b"not a database at all, not even close to one".repeat(100)),
    ]);
    unreadable(stage(other.into(), &b, None, 1, BODY_LIMIT).await, "not a dredgr database");

    would_not_start(
        stage(z.clone().into(), &b, Some(config(&a, r#", "api_key": "k""#)), 1, BODY_LIMIT).await,
        "names the data directory",
    );
    let no_key = scratch("refused-nokey");
    let store = Store::open(&no_key).expect("store");
    let archive = make(&store, None, &no_key, None, 0).await.expect("backup");
    store.close().await;
    would_not_start(stage(bytes(archive).into(), &b, Some(config(&b, "")), 1, BODY_LIMIT).await, "no API key");
    let clash = r#", "indexers": [{"id": 3, "name": "file's", "torznab": {"api_path": "/api"}, "base_url": "http://f.example/"}]"#;
    would_not_start(
        stage(z.clone().into(), &b, Some(config(&b, clash)), 1, BODY_LIMIT).await,
        "belongs to an indexer added through the API",
    );
    assert_eq!(sorted(&b), Vec::<String>::new(), "nothing staged, nothing replaced");
    let ok = r#", "indexers": [{"id": 12, "name": "file's", "torznab": {"api_path": "/api"}, "base_url": "http://f.example/"}]"#;
    assert_eq!(
        stage(z.into(), &b, Some(config(&b, ok)), 1, BODY_LIMIT).await.expect("staged").indexers,
        4,
        "the file's indexers written into the restored store"
    );
}

/// A backup whose files unpack to more than the caller allows is refused from the sizes its
/// directory gives, before anything is staged; the same backup restores under a limit it fits.
/// A definition over 4 MiB is refused whatever the limit.
#[tokio::test]
async fn refuses_files_that_unpack_past_the_limit() {
    let (a, b) = (scratch("large-from"), scratch("large-to"));
    let z = backed_up(&a).await;
    let unpacked: usize = crate::import::zip::entries(&z).expect("entries").iter().map(|e| e.size).sum();
    match stage(z.clone().into(), &b, None, 1, unpacked - 1).await {
        Err(Refused::TooLarge(why)) => assert!(why.contains(&format!("{unpacked} bytes")), "{why}"),
        other => panic!("{other:?}"),
    }
    assert!(!b.join(STAGE).exists(), "nothing staged");
    stage(z.into(), &b, None, 1, unpacked).await.expect("staged at the limit");

    let manifest = br#"{"made": "2026-12-09T00:00:00Z", "dredgr": "1.4.0", "dataDir": "/x"}"#;
    let big = vec![b'#'; crate::upstream::MAX_FILE + 1];
    let z = crate::import::zip::tests::archive(&[
        (MANIFEST, &manifest[..]),
        (DB, &b"x"[..]),
        ("definitions/custom/big.yml", &big[..]),
    ]);
    match stage(z.into(), &b, None, 1, CLI_UNPACKED).await {
        Err(Refused::Unreadable(why)) => assert!(why.contains("big.yml"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert!(!b.join(STAGE).exists(), "nothing staged");
}

/// A start cut short in the middle of putting a restore in place finishes it at the next (the
/// store already moved aside is not moved again); a staging that never finished is removed.
#[tokio::test]
async fn a_start_cut_short_finishes_the_restore() {
    let (a, b) = (scratch("cut-from"), scratch("cut-to"));
    let z = backed_up(&a).await;
    Store::open(&b).expect("store").close().await;
    put(&b.join("link.key"), &[1; crate::links::KEY_LEN]);
    stage(z.clone().into(), &b, None, 77, BODY_LIMIT).await.expect("staged");
    std::fs::rename(b.join(DB), b.join("dredgr.db.before-restore-77")).expect("aside");
    std::fs::rename(b.join(STAGE).join(DB), b.join(DB)).expect("in");
    apply_staged(&b).expect("finished after its first moves");
    assert_eq!(
        sorted(&b),
        ["definitions", "dredgr.db", "dredgr.db.before-restore-77", "link.key", "link.key.before-restore-77"]
    );
    let store = Store::open(&b).expect("restored");
    assert_eq!(store.call(|c| crate::store::indexers::load(c)).await.expect("load").len(), 3);
    store.close().await;

    stage(z.into(), &b, None, 78, BODY_LIMIT).await.expect("staged");
    std::fs::remove_file(b.join(STAGE).join(READY)).expect("rm");
    assert_eq!(apply_staged(&b), Ok(None));
    assert!(!b.join(STAGE).exists(), "a staging without `ready` removed");
    assert!(b.join("dredgr.db.before-restore-77").exists());
}

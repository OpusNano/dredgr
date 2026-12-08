//! Tags in the store: labels an indexer, an app, a proxy or a webhook holds, so
//! that what goes together can be bound by one word (Prowlarr's tags: a proxy serves the indexers
//! that share one of its tags, an app gets the indexers that share one of its tags).
//!
//! Prowlarr's rules, recorded in `verify/golden/<prowlarr>/tags/tags.json` and kept: a label is
//! letters, digits and `-`, kept in lower case; adding a label that exists gives the tag that has
//! it; a tag something holds cannot be deleted; a deleted tag's id is never given again. Where
//! Prowlarr differs from its own rules dredgr does not follow it (`verify/EXPLAINED.toml`): a
//! label that exists in other letter case is that tag too (Prowlarr answers 409 for `MOVIES`
//! after `Movies`), and an indexer cannot hold a tag that does not exist (Prowlarr keeps the id).

use rusqlite::{Connection, OptionalExtension as _, params};

/// A tag and what holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub id: u32,
    pub label: String,
    /// The indexers that hold it, by id.
    pub indexers: Vec<u32>,
    /// The apps that hold it, by id (`store::apps`).
    pub apps: Vec<u32>,
    /// The proxies that hold it, by id (`store::proxies`).
    pub proxies: Vec<u32>,
    /// The webhooks that hold it, by id (`store::webhooks`).
    pub webhooks: Vec<u32>,
}

/// Why a tag could not be written; nothing was changed.
#[derive(Debug)]
pub enum TagError {
    Sqlite(rusqlite::Error),
    /// Another tag has the label (its id).
    Taken(u32),
    /// Indexers, apps, proxies or webhooks hold the tag (their ids).
    InUse {
        indexers: Vec<u32>,
        apps: Vec<u32>,
        proxies: Vec<u32>,
        webhooks: Vec<u32>,
    },
}

impl From<rusqlite::Error> for TagError {
    fn from(e: rusqlite::Error) -> TagError {
        TagError::Sqlite(e)
    }
}

/// The label as stored, or why it cannot be one: letters (any case), digits and `-`, at least
/// one; stored in lower case. No length limit: Prowlarr has none (a 300-letter label was taken,
/// recorded), and an import must take what Prowlarr holds.
pub fn label(given: &str) -> Result<String, &'static str> {
    if given.is_empty() {
        return Err("give the tag a label");
    }
    if !given.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err("a label takes letters a to z, digits and - only");
    }
    Ok(given.to_ascii_lowercase())
}

/// Add an imported tag with the id it has, inside the caller's transaction;
/// `label` as [`label`] stores it.
pub(crate) fn import(conn: &Connection, id: u32, label: &str) -> rusqlite::Result<()> {
    conn.execute("INSERT INTO tag (id, label) VALUES (?1, ?2)", params![id, label]).map(drop)
}

/// Every tag, by id, with the indexers that hold it.
pub fn list(conn: &Connection) -> rusqlite::Result<Vec<Tag>> {
    let mut tags: Vec<Tag> = {
        let mut q = conn.prepare("SELECT id, label FROM tag ORDER BY id")?;
        q.query_map([], |r| {
            Ok(Tag {
                id: r.get(0)?,
                label: r.get(1)?,
                indexers: Vec::new(),
                apps: Vec::new(),
                proxies: Vec::new(),
                webhooks: Vec::new(),
            })
        })?
        .collect::<rusqlite::Result<_>>()?
    };
    let mut q = conn.prepare("SELECT tag, indexer FROM indexer_tag ORDER BY tag, indexer")?;
    let held = q.query_map([], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?)))?;
    for pair in held {
        let (tag, indexer) = pair?;
        if let Ok(i) = tags.binary_search_by_key(&tag, |t| t.id) {
            tags[i].indexers.push(indexer);
        }
    }
    let mut q = conn.prepare("SELECT tag, app FROM app_tag ORDER BY tag, app")?;
    for pair in q.query_map([], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?)))? {
        let (tag, app) = pair?;
        if let Ok(i) = tags.binary_search_by_key(&tag, |t| t.id) {
            tags[i].apps.push(app);
        }
    }
    let mut q = conn.prepare("SELECT tag, proxy FROM proxy_tag ORDER BY tag, proxy")?;
    for pair in q.query_map([], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?)))? {
        let (tag, proxy) = pair?;
        if let Ok(i) = tags.binary_search_by_key(&tag, |t| t.id) {
            tags[i].proxies.push(proxy);
        }
    }
    let mut q = conn.prepare("SELECT tag, webhook FROM webhook_tag ORDER BY tag, webhook")?;
    for pair in q.query_map([], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?)))? {
        let (tag, webhook) = pair?;
        if let Ok(i) = tags.binary_search_by_key(&tag, |t| t.id) {
            tags[i].webhooks.push(webhook);
        }
    }
    Ok(tags)
}

pub fn get(conn: &Connection, id: u32) -> rusqlite::Result<Option<Tag>> {
    let Some(label) =
        conn.query_row("SELECT label FROM tag WHERE id = ?1", [id], |r| r.get::<_, String>(0)).optional()?
    else {
        return Ok(None);
    };
    let (indexers, apps, proxies, webhooks) = holders(conn, id)?;
    Ok(Some(Tag { id, label, indexers, apps, proxies, webhooks }))
}

/// The indexers, the apps, the proxies and the webhooks that hold the tag `id`.
#[allow(clippy::type_complexity, reason = "four id lists, each named by the doc")]
fn holders(conn: &Connection, id: u32) -> rusqlite::Result<(Vec<u32>, Vec<u32>, Vec<u32>, Vec<u32>)> {
    let mut q = conn.prepare("SELECT indexer FROM indexer_tag WHERE tag = ?1 ORDER BY indexer")?;
    let indexers = q.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let mut q = conn.prepare("SELECT app FROM app_tag WHERE tag = ?1 ORDER BY app")?;
    let apps = q.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let mut q = conn.prepare("SELECT proxy FROM proxy_tag WHERE tag = ?1 ORDER BY proxy")?;
    let proxies = q.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let mut q = conn.prepare("SELECT webhook FROM webhook_tag WHERE tag = ?1 ORDER BY webhook")?;
    let webhooks = q.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok((indexers, apps, proxies, webhooks))
}

/// The tag of `label` (as [`label`] stores it), added if there is none.
pub fn add(conn: &mut Connection, label: &str) -> rusqlite::Result<Tag> {
    let tx = conn.transaction()?;
    let held = tx.query_row("SELECT id FROM tag WHERE label = ?1", [label], |r| r.get::<_, u32>(0)).optional()?;
    let id = match held {
        Some(id) => id,
        None => {
            tx.execute("INSERT INTO tag (label) VALUES (?1)", [label])?;
            // The table's CHECK keeps ids within u32; past the last one the insert fails instead.
            u32::try_from(tx.last_insert_rowid())
                .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, tx.last_insert_rowid()))?
        }
    };
    let tag = get(&tx, id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    tx.commit()?;
    Ok(tag)
}

/// Give the tag `id` the label `label` (as [`label`] stores it). None when there is no tag `id`.
pub fn rename(conn: &mut Connection, id: u32, label: &str) -> Result<Option<Tag>, TagError> {
    let tx = conn.transaction()?;
    if let Some(other) = tx
        .query_row("SELECT id FROM tag WHERE label = ?1 AND id <> ?2", params![label, id], |r| r.get::<_, u32>(0))
        .optional()?
    {
        return Err(TagError::Taken(other));
    }
    if tx.execute("UPDATE tag SET label = ?2 WHERE id = ?1", params![id, label])? == 0 {
        return Ok(None);
    }
    let tag = get(&tx, id)?;
    tx.commit()?;
    Ok(tag)
}

/// Delete the tag `id` if nothing holds it. False when there is no tag `id`.
pub fn delete(conn: &mut Connection, id: u32) -> Result<bool, TagError> {
    let tx = conn.transaction()?;
    let (indexers, apps, proxies, webhooks) = holders(&tx, id)?;
    if !indexers.is_empty() || !apps.is_empty() || !proxies.is_empty() || !webhooks.is_empty() {
        return Err(TagError::InUse { indexers, apps, proxies, webhooks });
    }
    let n = tx.execute("DELETE FROM tag WHERE id = ?1", [id])?;
    tx.commit()?;
    Ok(n == 1)
}

/// The first of `ids` that names no tag.
pub(crate) fn unknown(conn: &Connection, ids: &[u32]) -> rusqlite::Result<Option<u32>> {
    let mut q = conn.prepare("SELECT 1 FROM tag WHERE id = ?1")?;
    for &id in ids {
        if !q.exists([id])? {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("dredgr-tags-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn labels_are_prowlarrs() {
        assert_eq!(label("Movies"), Ok("movies".into()));
        assert_eq!(label("4K-hdr"), Ok("4k-hdr".into()));
        assert_eq!(label(&"x".repeat(300)), Ok("x".repeat(300)));
        for bad in ["", "tv shows", "a_b", "a.b", " padded ", "ünïcode", "tv\n"] {
            assert!(label(bad).is_err(), "{bad:?}");
        }
    }

    /// Adding a label that exists gives its tag; ids are never given again; a tag an indexer holds
    /// is not deleted; deleting the indexer lets it go; the table refuses what `label` refuses.
    #[test]
    fn tags_are_added_renamed_and_deleted() {
        let d = dir("crud");
        let store = Store::open(&d).expect("store");
        let rt = tokio::runtime::Builder::new_current_thread().build().expect("rt");
        rt.block_on(store.call(|c| {
            let movies = add(c, "movies").expect("add");
            assert_eq!(movies, Tag { id: 1, label: "movies".into(), indexers: vec![], apps: vec![], proxies: vec![], webhooks: vec![] });
            assert_eq!(add(c, "movies").expect("again"), movies);
            let tv = add(c, "tv").expect("tv");
            assert_eq!(tv.id, 2);
            assert!(matches!(rename(c, 1, "tv"), Err(TagError::Taken(2))));
            assert_eq!(rename(c, 1, "films").expect("rename").map(|t| t.label), Some("films".into()));
            assert_eq!(rename(c, 1, "films").expect("same label").map(|t| t.id), Some(1));
            assert!(rename(c, 9, "x").expect("missing").is_none());
            c.execute("INSERT INTO indexer (id, name, kind, base_url, api_path, source) VALUES (5, 'a', 'torznab', 'http://x/', '/api', 'api')", [])?;
            c.execute("INSERT INTO indexer_tag (indexer, tag) VALUES (5, 1)", [])?;
            assert!(matches!(delete(c, 1), Err(TagError::InUse { ref indexers, .. }) if indexers == &[5]));
            assert_eq!(get(c, 1).expect("get").map(|t| t.indexers), Some(vec![5]));
            assert_eq!(list(c).expect("list").iter().map(|t| (t.id, t.label.as_str(), t.indexers.clone())).collect::<Vec<_>>(), [(1, "films", vec![5]), (2, "tv", vec![])]);
            assert!(c.execute("DELETE FROM tag WHERE id = 1", []).is_err(), "the table keeps a held tag");
            assert!(c.execute("INSERT INTO tag (label) VALUES ('Upper')", []).is_err(), "upper case");
            assert!(c.execute("INSERT INTO tag (label) VALUES ('')", []).is_err(), "an empty label");
            assert!(c.execute("INSERT INTO indexer_tag (indexer, tag) VALUES (5, 9)", []).is_err(), "no tag 9");
            assert_eq!(unknown(c, &[2, 9, 1]).expect("unknown"), Some(9));
            assert_eq!(unknown(c, &[1, 2]).expect("unknown"), None);
            c.execute("DELETE FROM indexer WHERE id = 5", [])?;
            assert!(delete(c, 1).expect("free now"));
            assert!(!delete(c, 1).expect("gone"));
            assert!(delete(c, 2).expect("tv"));
            assert_eq!(add(c, "after").expect("after").id, 3, "the newest deleted, its id is not given again");
            Ok(())
        }))
        .expect("store work");
        rt.block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }
}

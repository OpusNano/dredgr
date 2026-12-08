//! The store: one SQLite file, `dredgr.db` in the data directory, compiled in.
//!
//! - One writer thread owns the only connection; everything else hands it work through
//!   [`Store::call`] and awaits the answer. The request path never touches the store: it reads a
//!   [`Current`] configuration snapshot in memory, which the code that changes the store replaces
//!   whole once the change is committed.
//! - WAL journal, `synchronous=FULL` (a change the API has confirmed survives a power cut),
//!   exclusive locking (a second dredgr on the same data directory is refused at start instead of
//!   writing the same file).
//! - The file and its journal are the owner's only (mode 0600): they will hold the indexers'
//!   credentials.
//! - Migrations are embedded and forward-only: `PRAGMA user_version` counts the ones applied, each
//!   runs in its own transaction, and a file that already holds data is copied first
//!   (`dredgr.db.v<N>.bak`, a consistent copy through `VACUUM INTO`). A file from a newer dredgr,
//!   or one that is not dredgr's, is refused, never changed.

use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

pub use rusqlite;
use rusqlite::Connection;

/// The store's file name inside the data directory.
pub const FILE_NAME: &str = "dredgr.db";

/// `PRAGMA application_id` of a dredgr store ("drdg"), so a file of another program is refused.
pub const APPLICATION_ID: i32 = 0x6472_6467;

pub mod apps;
pub mod history;
pub mod indexers;
pub mod logins;
pub mod proxies;
mod saver;
pub mod sessions;
pub mod settings;
pub mod status;
pub mod tags;
pub mod uses;
pub mod webhooks;

pub use saver::Saver;

/// The schema, as forward-only steps: step `i` takes the file from version `i` to `i + 1`. Never
/// edit or remove a step once committed; add one.
pub const MIGRATIONS: &[&str] = &[
    // 1: the indexers. `id` is the one in the apps' feed URLs; AUTOINCREMENT so an id is
    // never given again after its indexer is deleted (an app still holding the old feed URL must
    // not reach another indexer). `kind` says which of the other columns apply: a definition's
    // file and its `settings` (a JSON array of [name, value] pairs, in order), or a Generic
    // Torznab or Newznab site's API path, key and additional parameters. `source`: `file` for an
    // indexer the config file lists (written from the file at each start), `api` for one added
    // through the API.
    "CREATE TABLE indexer (
        id INTEGER PRIMARY KEY AUTOINCREMENT CHECK (id BETWEEN 0 AND 4294967295),
        name TEXT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('definition', 'torznab', 'newznab')),
        definition TEXT,
        base_url TEXT NOT NULL,
        settings TEXT NOT NULL DEFAULT '[]',
        api_path TEXT,
        api_key TEXT,
        additional_parameters TEXT,
        request_timeout_s INTEGER CHECK (request_timeout_s >= 0),
        source TEXT NOT NULL CHECK (source IN ('file', 'api')),
        CHECK ((kind = 'definition') = (definition IS NOT NULL)),
        CHECK ((kind = 'definition') = (api_path IS NULL)),
        CHECK (kind <> 'definition' OR (api_key IS NULL AND additional_parameters IS NULL))
    ) STRICT;",
    // 2: a definition indexer's session cookies, so a restart needs no login while the
    // site still honours them. `credentials`: the SHA-256 of what the session was got with (the
    // definition's file, base URL and settings, `sessions::credentials`); a session whose
    // indexer now has other values is dropped at the next start, not sent. `cookies`: a JSON
    // array of [name, value] pairs in the order they were set. `saved`: Unix seconds.
    "CREATE TABLE session (
        indexer INTEGER PRIMARY KEY REFERENCES indexer (id) ON DELETE CASCADE,
        credentials BLOB NOT NULL CHECK (length(credentials) = 32),
        cookies TEXT NOT NULL,
        saved INTEGER NOT NULL
    ) STRICT;",
    // 3: an indexer's back-off and status, so a restart neither asks a site that is in
    // back-off nor forgets what the API shows about it (Prowlarr keeps both, observed). `level`:
    // the step on the back-off ladder (`indexer::LADDER`); times are Unix seconds; the reason
    // is stored redacted, as the status holds it. No row: at the ladder's foot, nothing to show.
    "CREATE TABLE indexer_status (
        indexer INTEGER PRIMARY KEY REFERENCES indexer (id) ON DELETE CASCADE,
        level INTEGER NOT NULL CHECK (level >= 0),
        disabled_until INTEGER,
        failing_since INTEGER,
        last_failure INTEGER,
        last_reason TEXT,
        CHECK ((last_failure IS NULL) = (last_reason IS NULL))
    ) STRICT;",
    // 4: tags, and the tags each indexer holds. A label is Prowlarr's kind (letters,
    // digits and `-`, recorded in `verify/golden/<prowlarr>/tags/`), kept in lower case, once.
    // AUTOINCREMENT: a deleted tag's id is never given again (as in Prowlarr, recorded), so an
    // id an app or an import still holds never names another tag. A tag an indexer holds cannot
    // be deleted (`indexer_tag.tag` has no ON DELETE action: the delete fails); deleting the
    // indexer drops its rows.
    "CREATE TABLE tag (
        id INTEGER PRIMARY KEY AUTOINCREMENT CHECK (id BETWEEN 1 AND 4294967295),
        label TEXT NOT NULL UNIQUE CHECK (label <> '' AND label NOT GLOB '*[^a-z0-9-]*')
    ) STRICT;
    CREATE TABLE indexer_tag (
        indexer INTEGER NOT NULL REFERENCES indexer (id) ON DELETE CASCADE,
        tag INTEGER NOT NULL REFERENCES tag (id),
        PRIMARY KEY (indexer, tag)
    ) STRICT, WITHOUT ROWID;
    CREATE INDEX indexer_tag_by_tag ON indexer_tag (tag);",
    // 5: the service settings set through the API, by their API name, as text
    // (`settings::Values::set` reads them). No row: the default, or the config file's value,
    // which wins over the row (the row is kept and applies again once the file drops the
    // setting). Names are not listed in a CHECK: a later setting needs no migration.
    "CREATE TABLE setting (
        name TEXT PRIMARY KEY CHECK (name <> ''),
        value TEXT NOT NULL
    ) STRICT, WITHOUT ROWID;",
    // 6: app sync. `sync_profile`: Prowlarr's app profiles; row 1 is the
    // default ("Standard", Prowlarr's values), which an indexer without a profile of its own
    // has (`indexer.sync_profile` NULL: SQLite adds a column with a reference only with a NULL
    // default) and which is never deleted; a profile an indexer holds cannot be deleted (no ON
    // DELETE action). `app`: Sonarr or Radarr, how dredgr reaches it (`base_url`, `api_key`)
    // and how it reaches dredgr (`dredgr_url`, no trailing `/`); categories are JSON arrays of
    // numbers. `app_tag`: as `indexer_tag`. `app_entry`: the indexer entries dredgr made or
    // adopted in an app (the planner's `known` pairs) and the SHA-256 of dredgr's API key last
    // written into each (a changed key is pushed); `indexer` has no reference, the row outlives
    // its indexer until the app's entry is deleted.
    "CREATE TABLE sync_profile (
        id INTEGER PRIMARY KEY AUTOINCREMENT CHECK (id BETWEEN 1 AND 4294967295),
        name TEXT NOT NULL UNIQUE COLLATE NOCASE CHECK (name <> ''),
        rss INTEGER NOT NULL CHECK (rss IN (0, 1)),
        automatic INTEGER NOT NULL CHECK (automatic IN (0, 1)),
        interactive INTEGER NOT NULL CHECK (interactive IN (0, 1)),
        minimum_seeders INTEGER NOT NULL CHECK (minimum_seeders BETWEEN 0 AND 4294967295)
    ) STRICT;
    INSERT INTO sync_profile (id, name, rss, automatic, interactive, minimum_seeders) VALUES (1, 'Standard', 1, 1, 1, 1);
    ALTER TABLE indexer ADD COLUMN sync_profile INTEGER REFERENCES sync_profile (id);
    CREATE INDEX indexer_by_sync_profile ON indexer (sync_profile);
    CREATE TABLE app (
        id INTEGER PRIMARY KEY AUTOINCREMENT CHECK (id BETWEEN 1 AND 4294967295),
        name TEXT NOT NULL UNIQUE COLLATE NOCASE CHECK (name <> ''),
        kind TEXT NOT NULL CHECK (kind IN ('sonarr', 'radarr')),
        level TEXT NOT NULL CHECK (level IN ('disabled', 'addOnly', 'fullSync')),
        base_url TEXT NOT NULL,
        api_key TEXT NOT NULL CHECK (api_key <> ''),
        dredgr_url TEXT NOT NULL,
        sync_categories TEXT NOT NULL,
        anime_categories TEXT NOT NULL,
        anime_standard_format_search INTEGER NOT NULL CHECK (anime_standard_format_search IN (0, 1)),
        reject_blocklisted INTEGER NOT NULL CHECK (reject_blocklisted IN (0, 1))
    ) STRICT;
    CREATE TABLE app_tag (
        app INTEGER NOT NULL REFERENCES app (id) ON DELETE CASCADE,
        tag INTEGER NOT NULL REFERENCES tag (id),
        PRIMARY KEY (app, tag)
    ) STRICT, WITHOUT ROWID;
    CREATE INDEX app_tag_by_tag ON app_tag (tag);
    CREATE TABLE app_entry (
        app INTEGER NOT NULL REFERENCES app (id) ON DELETE CASCADE,
        entry INTEGER NOT NULL CHECK (entry BETWEEN 1 AND 9223372036854775807),
        indexer INTEGER NOT NULL CHECK (indexer BETWEEN 0 AND 4294967295),
        key BLOB NOT NULL CHECK (length(key) = 32),
        PRIMARY KEY (app, entry)
    ) STRICT, WITHOUT ROWID;",
    // 7: an indexer's options (`config::IndexerOptions`): the enable switch, Prowlarr's
    // priority (1 to 50), and the torrent options the apps are given; NULL: unset (the sync
    // profile's minimum seeders, the download client's seeding). Within the apps' whole-number
    // range; a Generic Newznab indexer has no torrent options.
    "ALTER TABLE indexer ADD COLUMN enable INTEGER NOT NULL DEFAULT 1 CHECK (enable IN (0, 1));
    ALTER TABLE indexer ADD COLUMN priority INTEGER NOT NULL DEFAULT 25 CHECK (priority BETWEEN 1 AND 50);
    ALTER TABLE indexer ADD COLUMN minimum_seeders INTEGER CHECK (minimum_seeders IS NULL OR (minimum_seeders BETWEEN 0 AND 2147483647 AND kind <> 'newznab'));
    ALTER TABLE indexer ADD COLUMN seed_ratio REAL CHECK (seed_ratio IS NULL OR (seed_ratio > 0 AND seed_ratio <= 1e9 AND kind <> 'newznab'));
    ALTER TABLE indexer ADD COLUMN seed_time INTEGER CHECK (seed_time IS NULL OR (seed_time BETWEEN 1 AND 2147483647 AND kind <> 'newznab'));
    ALTER TABLE indexer ADD COLUMN pack_seed_time INTEGER CHECK (pack_seed_time IS NULL OR (pack_seed_time BETWEEN 1 AND 2147483647 AND kind <> 'newznab'));
    ALTER TABLE indexer ADD COLUMN prefer_magnet INTEGER NOT NULL DEFAULT 0 CHECK (prefer_magnet IN (0, 1) AND (prefer_magnet = 0 OR kind <> 'newznab'));",
    // 8: an indexer's query and grab limits (NULL: none; Prowlarr's 1 or more, an
    // `int`) and their window; and the uses counted against them (`crate::limits`), the last
    // day's, kept whether a limit is set or not: `at` when the query or grab ended, Unix
    // seconds; `grab` 0 for a query. Not unique: two uses may end in the same second.
    "ALTER TABLE indexer ADD COLUMN query_limit INTEGER CHECK (query_limit IS NULL OR query_limit BETWEEN 1 AND 2147483647);
    ALTER TABLE indexer ADD COLUMN grab_limit INTEGER CHECK (grab_limit IS NULL OR grab_limit BETWEEN 1 AND 2147483647);
    ALTER TABLE indexer ADD COLUMN limits_unit TEXT NOT NULL DEFAULT 'day' CHECK (limits_unit IN ('hour', 'day'));
    CREATE TABLE indexer_use (
        indexer INTEGER NOT NULL REFERENCES indexer (id) ON DELETE CASCADE,
        grab INTEGER NOT NULL CHECK (grab IN (0, 1)),
        at INTEGER NOT NULL
    ) STRICT;
    CREATE INDEX indexer_use_by_at ON indexer_use (at);
    CREATE INDEX indexer_use_by_indexer ON indexer_use (indexer);",
    // 9: an indexer's redirect option (`IndexerOptions::redirect`); NULL: the kind's
    // default. A Newznab indexer cannot have it off (Prowlarr's rule).
    "ALTER TABLE indexer ADD COLUMN redirect INTEGER CHECK (redirect IS NULL OR (redirect IN (0, 1) AND (redirect = 1 OR kind <> 'newznab')));",
    // 10: proxies (`crate::proxy::Configured`). AUTOINCREMENT: a deleted proxy's id is
    // never given again (the binding rule orders by id). `username` and `password` empty: none.
    // `indexers`: a JSON array of the indexer ids a config file's proxy names (the file's
    // indexers hold no tags), NULL for the API's, which are bound by `proxy_tag` (as
    // `indexer_tag`: a tag a proxy holds cannot be deleted).
    "CREATE TABLE proxy (
        id INTEGER PRIMARY KEY AUTOINCREMENT CHECK (id BETWEEN 1 AND 4294967295),
        name TEXT NOT NULL UNIQUE COLLATE NOCASE CHECK (name <> ''),
        kind TEXT NOT NULL CHECK (kind IN ('http', 'socks4', 'socks5')),
        host TEXT NOT NULL CHECK (host <> ''),
        port INTEGER NOT NULL CHECK (port BETWEEN 1 AND 65535),
        username TEXT NOT NULL,
        password TEXT NOT NULL,
        indexers TEXT,
        source TEXT NOT NULL CHECK (source IN ('file', 'api')),
        CHECK ((source = 'file') = (indexers IS NOT NULL))
    ) STRICT;
    CREATE TABLE proxy_tag (
        proxy INTEGER NOT NULL REFERENCES proxy (id) ON DELETE CASCADE,
        tag INTEGER NOT NULL REFERENCES tag (id),
        PRIMARY KEY (proxy, tag)
    ) STRICT, WITHOUT ROWID;
    CREATE INDEX proxy_tag_by_tag ON proxy_tag (tag);",
    // 11: FlareSolverr among the proxies (`crate::proxy::Via::Solver`): `kind`
    // 'flaresolverr' with its `url` and `timeout` (seconds), no host, port or credentials. The
    // table is made anew (SQLite cannot change a CHECK): its rows, the tags they hold (the
    // drop's cascade takes them) and its AUTOINCREMENT counter (ids never given again) kept.
    "CREATE TABLE proxy_new (
        id INTEGER PRIMARY KEY AUTOINCREMENT CHECK (id BETWEEN 1 AND 4294967295),
        name TEXT NOT NULL UNIQUE COLLATE NOCASE CHECK (name <> ''),
        kind TEXT NOT NULL CHECK (kind IN ('http', 'socks4', 'socks5', 'flaresolverr')),
        host TEXT,
        port INTEGER,
        username TEXT NOT NULL,
        password TEXT NOT NULL,
        url TEXT,
        timeout INTEGER,
        indexers TEXT,
        source TEXT NOT NULL CHECK (source IN ('file', 'api')),
        CHECK ((source = 'file') = (indexers IS NOT NULL)),
        CHECK (CASE WHEN kind = 'flaresolverr'
            THEN url IS NOT NULL AND url <> '' AND timeout IS NOT NULL AND timeout BETWEEN 1 AND 600
                AND host IS NULL AND port IS NULL AND username = '' AND password = ''
            ELSE url IS NULL AND timeout IS NULL AND host IS NOT NULL AND host <> ''
                AND port IS NOT NULL AND port BETWEEN 1 AND 65535 END)
    ) STRICT;
    INSERT INTO proxy_new (id, name, kind, host, port, username, password, indexers, source)
        SELECT id, name, kind, host, port, username, password, indexers, source FROM proxy;
    CREATE TEMP TABLE proxy_tag_kept AS SELECT proxy, tag FROM proxy_tag;
    CREATE TEMP TABLE proxy_seq_kept AS SELECT seq FROM sqlite_sequence WHERE name = 'proxy';
    DROP TABLE proxy;
    ALTER TABLE proxy_new RENAME TO proxy;
    DELETE FROM sqlite_sequence WHERE name = 'proxy';
    INSERT INTO sqlite_sequence (name, seq) SELECT 'proxy', seq FROM temp.proxy_seq_kept;
    INSERT INTO proxy_tag (proxy, tag) SELECT proxy, tag FROM temp.proxy_tag_kept;
    DROP TABLE temp.proxy_tag_kept;
    DROP TABLE temp.proxy_seq_kept;",
    // 12: native trackers among the indexers (`dredgr-native`): `kind` 'native' with the
    // tracker's id in `native` and its settings in `settings`, no definition, API path, key or
    // additional parameters. The table is made anew (SQLite cannot change a CHECK), as the
    // proxies' in 11: its rows, its AUTOINCREMENT counter, and the sessions, status, tags and
    // uses of its indexers (the drop's cascade takes them) kept.
    "CREATE TABLE indexer_new (
        id INTEGER PRIMARY KEY AUTOINCREMENT CHECK (id BETWEEN 0 AND 4294967295),
        name TEXT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('definition', 'torznab', 'newznab', 'native')),
        definition TEXT,
        base_url TEXT NOT NULL,
        settings TEXT NOT NULL DEFAULT '[]',
        api_path TEXT,
        api_key TEXT,
        additional_parameters TEXT,
        request_timeout_s INTEGER CHECK (request_timeout_s >= 0),
        source TEXT NOT NULL CHECK (source IN ('file', 'api')),
        sync_profile INTEGER REFERENCES sync_profile (id),
        enable INTEGER NOT NULL DEFAULT 1 CHECK (enable IN (0, 1)),
        priority INTEGER NOT NULL DEFAULT 25 CHECK (priority BETWEEN 1 AND 50),
        minimum_seeders INTEGER CHECK (minimum_seeders IS NULL OR (minimum_seeders BETWEEN 0 AND 2147483647 AND kind <> 'newznab')),
        seed_ratio REAL CHECK (seed_ratio IS NULL OR (seed_ratio > 0 AND seed_ratio <= 1e9 AND kind <> 'newznab')),
        seed_time INTEGER CHECK (seed_time IS NULL OR (seed_time BETWEEN 1 AND 2147483647 AND kind <> 'newznab')),
        pack_seed_time INTEGER CHECK (pack_seed_time IS NULL OR (pack_seed_time BETWEEN 1 AND 2147483647 AND kind <> 'newznab')),
        prefer_magnet INTEGER NOT NULL DEFAULT 0 CHECK (prefer_magnet IN (0, 1) AND (prefer_magnet = 0 OR kind <> 'newznab')),
        query_limit INTEGER CHECK (query_limit IS NULL OR query_limit BETWEEN 1 AND 2147483647),
        grab_limit INTEGER CHECK (grab_limit IS NULL OR grab_limit BETWEEN 1 AND 2147483647),
        limits_unit TEXT NOT NULL DEFAULT 'day' CHECK (limits_unit IN ('hour', 'day')),
        redirect INTEGER CHECK (redirect IS NULL OR (redirect IN (0, 1) AND (redirect = 1 OR kind <> 'newznab'))),
        native TEXT,
        CHECK ((kind = 'definition') = (definition IS NOT NULL)),
        CHECK ((kind = 'native') = (native IS NOT NULL AND native <> '')),
        CHECK ((kind IN ('torznab', 'newznab')) = (api_path IS NOT NULL)),
        CHECK (kind IN ('torznab', 'newznab') OR (api_key IS NULL AND additional_parameters IS NULL))
    ) STRICT;
    INSERT INTO indexer_new (id, name, kind, definition, base_url, settings, api_path, api_key, additional_parameters, request_timeout_s, source, sync_profile, enable, priority, minimum_seeders, seed_ratio, seed_time, pack_seed_time, prefer_magnet, query_limit, grab_limit, limits_unit, redirect)
        SELECT id, name, kind, definition, base_url, settings, api_path, api_key, additional_parameters, request_timeout_s, source, sync_profile, enable, priority, minimum_seeders, seed_ratio, seed_time, pack_seed_time, prefer_magnet, query_limit, grab_limit, limits_unit, redirect FROM indexer;
    CREATE TEMP TABLE session_kept AS SELECT * FROM session;
    CREATE TEMP TABLE indexer_status_kept AS SELECT * FROM indexer_status;
    CREATE TEMP TABLE indexer_tag_kept AS SELECT * FROM indexer_tag;
    CREATE TEMP TABLE indexer_use_kept AS SELECT * FROM indexer_use;
    CREATE TEMP TABLE indexer_seq_kept AS SELECT seq FROM sqlite_sequence WHERE name = 'indexer';
    DROP TABLE indexer;
    ALTER TABLE indexer_new RENAME TO indexer;
    CREATE INDEX indexer_by_sync_profile ON indexer (sync_profile);
    DELETE FROM sqlite_sequence WHERE name = 'indexer';
    INSERT INTO sqlite_sequence (name, seq) SELECT 'indexer', seq FROM temp.indexer_seq_kept;
    INSERT INTO session SELECT * FROM temp.session_kept;
    INSERT INTO indexer_status SELECT * FROM temp.indexer_status_kept;
    INSERT INTO indexer_tag SELECT * FROM temp.indexer_tag_kept;
    INSERT INTO indexer_use SELECT * FROM temp.indexer_use_kept;
    DROP TABLE temp.session_kept;
    DROP TABLE temp.indexer_status_kept;
    DROP TABLE temp.indexer_tag_kept;
    DROP TABLE temp.indexer_use_kept;
    DROP TABLE temp.indexer_seq_kept;",
    // 13: the back-off's end to the millisecond (`indexer::UnixMs`), so the time left
    // it tells the apps is never short of it; whole seconds before, taken as their start.
    "ALTER TABLE indexer_status RENAME COLUMN disabled_until TO disabled_until_ms;
    UPDATE indexer_status SET disabled_until_ms = disabled_until_ms * 1000 WHERE disabled_until_ms IS NOT NULL;",
    // 14: the history of queries and grabs (`crate::history`): `at_ms` when it ended,
    // Unix milliseconds; `query` the query's feed parameters or a grab's release title; the
    // words of `history::Event`, `Route` and `Upstream`; `status`, `content_type`, `bytes` and
    // `excerpt` the site's answer to a search that found nothing, `status` alone a
    // failure's. Goes with its indexer; kept for `historyDays`.
    "CREATE TABLE history (
        id INTEGER PRIMARY KEY,
        at_ms INTEGER NOT NULL,
        indexer INTEGER NOT NULL REFERENCES indexer (id) ON DELETE CASCADE,
        event TEXT NOT NULL CHECK (event IN ('query', 'rss', 'grab')),
        route TEXT NOT NULL CHECK (route IN ('feed', 'search')),
        source TEXT NOT NULL,
        query TEXT NOT NULL,
        successful INTEGER NOT NULL CHECK (successful IN (0, 1)),
        results INTEGER CHECK (results IS NULL OR results >= 0),
        elapsed_ms INTEGER NOT NULL CHECK (elapsed_ms >= 0),
        upstream TEXT NOT NULL CHECK (upstream IN ('asked', 'shared', 'none')),
        error TEXT,
        status INTEGER,
        content_type TEXT,
        bytes INTEGER,
        excerpt TEXT
    ) STRICT;
    CREATE INDEX history_by_at ON history (at_ms);
    CREATE INDEX history_by_indexer ON history (indexer, id);",
    // 15: Lidarr and Whisparr among the apps (`sync::AppKind`). The table is made anew
    // (SQLite cannot change a CHECK), as the proxies' in 11: its rows, its AUTOINCREMENT counter
    // and its apps' tags and entries (the drop's cascade takes them) kept.
    "CREATE TABLE app_new (
        id INTEGER PRIMARY KEY AUTOINCREMENT CHECK (id BETWEEN 1 AND 4294967295),
        name TEXT NOT NULL UNIQUE COLLATE NOCASE CHECK (name <> ''),
        kind TEXT NOT NULL CHECK (kind IN ('sonarr', 'radarr', 'lidarr', 'whisparr')),
        level TEXT NOT NULL CHECK (level IN ('disabled', 'addOnly', 'fullSync')),
        base_url TEXT NOT NULL,
        api_key TEXT NOT NULL CHECK (api_key <> ''),
        dredgr_url TEXT NOT NULL,
        sync_categories TEXT NOT NULL,
        anime_categories TEXT NOT NULL,
        anime_standard_format_search INTEGER NOT NULL CHECK (anime_standard_format_search IN (0, 1)),
        reject_blocklisted INTEGER NOT NULL CHECK (reject_blocklisted IN (0, 1))
    ) STRICT;
    INSERT INTO app_new SELECT id, name, kind, level, base_url, api_key, dredgr_url, sync_categories, anime_categories, anime_standard_format_search, reject_blocklisted FROM app;
    CREATE TEMP TABLE app_tag_kept AS SELECT app, tag FROM app_tag;
    CREATE TEMP TABLE app_entry_kept AS SELECT app, entry, indexer, key FROM app_entry;
    CREATE TEMP TABLE app_seq_kept AS SELECT seq FROM sqlite_sequence WHERE name = 'app';
    DROP TABLE app;
    ALTER TABLE app_new RENAME TO app;
    DELETE FROM sqlite_sequence WHERE name = 'app';
    INSERT INTO sqlite_sequence (name, seq) SELECT 'app', seq FROM temp.app_seq_kept;
    INSERT INTO app_tag (app, tag) SELECT app, tag FROM temp.app_tag_kept;
    INSERT INTO app_entry (app, entry, indexer, key) SELECT app, entry, indexer, key FROM temp.app_entry_kept;
    DROP TABLE temp.app_tag_kept;
    DROP TABLE temp.app_entry_kept;
    DROP TABLE temp.app_seq_kept;",
    // 16: an indexer's VIP expiry (`IndexerOptions::vip_expiration`), its last day as
    // `YYYY-MM-DD`; NULL: none.
    "ALTER TABLE indexer ADD COLUMN vip_expiration TEXT CHECK (vip_expiration IS NULL OR vip_expiration GLOB '[0-9][0-9][0-9][0-9]-[0-1][0-9]-[0-3][0-9]');",
    // 17: webhooks for health events (`store::webhooks`). AUTOINCREMENT: a deleted
    // webhook's id is never given again.
    "CREATE TABLE webhook (
        id INTEGER PRIMARY KEY AUTOINCREMENT CHECK (id BETWEEN 1 AND 4294967295),
        name TEXT NOT NULL UNIQUE COLLATE NOCASE CHECK (name <> ''),
        url TEXT NOT NULL CHECK (url <> ''),
        method TEXT NOT NULL CHECK (method IN ('POST', 'PUT')),
        username TEXT NOT NULL,
        password TEXT NOT NULL,
        on_health_issue INTEGER NOT NULL CHECK (on_health_issue IN (0, 1)),
        include_health_warnings INTEGER NOT NULL CHECK (include_health_warnings IN (0, 1)),
        on_health_restored INTEGER NOT NULL CHECK (on_health_restored IN (0, 1))
    ) STRICT;",
    // 18: grab events (`webhook::grab`) and a webhook's tags, which pick the indexers
    // whose grabs it is sent (Prowlarr's rule; health events go to every webhook).
    "ALTER TABLE webhook ADD COLUMN on_grab INTEGER NOT NULL DEFAULT 0 CHECK (on_grab IN (0, 1));
    CREATE TABLE webhook_tag (
        webhook INTEGER NOT NULL REFERENCES webhook (id) ON DELETE CASCADE,
        tag INTEGER NOT NULL REFERENCES tag (id),
        PRIMARY KEY (webhook, tag)
    ) STRICT, WITHOUT ROWID;
    CREATE INDEX webhook_tag_by_tag ON webhook_tag (tag);",
    // 19: the GUI's login sessions (`store::logins`), keyed by the SHA-256 of the
    // cookie, which is never stored.
    "CREATE TABLE login_session (
        key BLOB PRIMARY KEY CHECK (length(key) = 32),
        created INTEGER NOT NULL,
        last_used INTEGER NOT NULL,
        csrf TEXT NOT NULL CHECK (csrf <> ''),
        remember INTEGER NOT NULL CHECK (remember IN (0, 1))
    ) STRICT, WITHOUT ROWID;",
];

/// What a start reads from the store, after writing the config file's indexers and proxies to
/// it.
pub struct Start {
    pub indexers: Vec<crate::config::IndexerConfig>,
    pub indexers_done: indexers::FileSync,
    pub proxies: Vec<crate::proxy::Configured>,
    pub proxies_done: proxies::FileSync,
    pub sessions: sessions::Loaded,
    pub statuses: std::collections::HashMap<u32, crate::indexer::Backoff>,
    pub uses: std::collections::HashMap<u32, crate::limits::Uses>,
    pub settings: Vec<(String, String)>,
    pub api_key: Option<String>,
    /// The key of Prowlarr's download links an import brought.
    pub prowlarr_link_key: Option<String>,
    /// The GUI's user, as stored: its username and hash text.
    pub user: Option<(String, String)>,
    /// The GUI's login sessions not yet ended.
    pub logins: Vec<logins::Row>,
}

/// The start's reads (`main`), also run by a restore on the store it stages, so a backup the
/// next start would refuse is refused before anything is replaced. `Err` inside: why
/// the start would be refused (the config file's indexers or proxies against the store's).
pub fn read_start(
    c: &mut Connection,
    file: &[crate::config::IndexerConfig],
    file_proxies: &[crate::proxy::Configured],
    now: i64,
) -> rusqlite::Result<Result<Start, String>> {
    let (indexers, indexers_done) = match indexers::sync_file(c, file) {
        Ok(synced) => synced,
        Err(e) => return Ok(Err(e.to_string())),
    };
    let (proxies, proxies_done) = match proxies::sync_file(c, file_proxies) {
        Ok(synced) => synced,
        Err(e) => return Ok(Err(format!("proxies from the config file: {e}"))),
    };
    let sessions = sessions::load(c, &indexers)?;
    let statuses = status::load(c)?;
    let uses = uses::load(c, now)?;
    let settings = settings::load(c)?;
    let api_key = settings::api_key(c)?;
    let prowlarr_link_key = settings::prowlarr_link_key(c)?;
    let user = settings::user(c)?;
    let logins = logins::load(c, now, crate::auth::logins::IDLE, crate::auth::logins::LIFETIME)?;
    Ok(Ok(Start {
        indexers,
        indexers_done,
        proxies,
        proxies_done,
        sessions,
        statuses,
        uses,
        settings,
        api_key,
        prowlarr_link_key,
        user,
        logins,
    }))
}

/// Work queued for the writer thread before senders wait (each job is small; the API awaits its
/// answer, so the queue rarely holds more than a few).
const QUEUE: usize = 256;

/// How long the open waits for a file another process holds before refusing it ([`Error::InUse`]).
const BUSY_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

type Job = Box<dyn FnOnce(&mut Connection) + Send>;

enum Msg {
    Job(Job),
    /// Close the file after the work queued before, then say so.
    Close(tokio::sync::oneshot::Sender<()>),
}

/// The open store: a handle to its writer thread. [`Store::close`], or dropping every handle,
/// ends the thread after the work already queued and closes the file.
#[derive(Clone)]
pub struct Store {
    jobs: tokio::sync::mpsc::Sender<Msg>,
}

#[derive(Debug)]
pub enum Error {
    Io(PathBuf, std::io::Error),
    Sqlite(rusqlite::Error),
    /// The file was written by a newer dredgr (its schema version is past the last migration
    /// this build knows).
    Newer {
        found: usize,
        known: usize,
    },
    /// The file is a database, but not dredgr's.
    NotOurs,
    /// Another process holds the file (most likely a second dredgr on the same data directory).
    InUse,
    /// SQLite would not use a WAL journal for the file (the journal mode it kept instead).
    NoWal(String),
    /// The writer thread is gone (it panicked); nothing more can be stored.
    Closed,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(path, e) => write!(f, "{}: {e}", path.display()),
            Error::Sqlite(e) => write!(f, "store: {e}"),
            Error::Newer { found, known } => write!(
                f,
                "store: written by a newer dredgr (schema version {found}; this one knows up to {known}); start that version or restore a backup"
            ),
            Error::NotOurs => write!(f, "store: the file is not a dredgr database"),
            Error::InUse => write!(
                f,
                "store: the file is in use by another process (is another dredgr running on this data directory?)"
            ),
            Error::NoWal(mode) => write!(
                f,
                "store: the WAL journal was refused (journal mode stays {mode}); is the data directory on a network file system?"
            ),
            Error::Closed => write!(f, "store: the writer has stopped"),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Error {
        match e.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => Error::InUse,
            Some(rusqlite::ErrorCode::NotADatabase) => Error::NotOurs,
            _ => Error::Sqlite(e),
        }
    }
}

impl Store {
    /// Open (or create) `dredgr.db` in `data_dir` with this build's schema, and start its writer.
    /// Call inside a tokio runtime or not; the writer is a plain thread.
    pub fn open(data_dir: &Path) -> Result<Store, Error> {
        Store::open_with(&data_dir.join(FILE_NAME), MIGRATIONS)
    }

    /// [`Store::open`] for a given file and schema (tests bring their own steps).
    pub fn open_with(path: &Path, migrations: &[&str]) -> Result<Store, Error> {
        let mut conn = open_file(path)?;
        migrate(&mut conn, path, migrations)?;
        let (jobs, mut queue) = tokio::sync::mpsc::channel::<Msg>(QUEUE);
        std::thread::Builder::new()
            .name("dredgr-store".into())
            .spawn(move || {
                while let Some(msg) = queue.blocking_recv() {
                    match msg {
                        Msg::Job(job) => job(&mut conn),
                        Msg::Close(done) => {
                            // Closing checkpoints the journal into the file.
                            queue.close();
                            if let Err((_, e)) = conn.close() {
                                crate::log!(Error, "closing the store: {e}");
                            }
                            let _ = done.send(());
                            return;
                        }
                    }
                }
            })
            .map_err(|e| Error::Io(path.to_path_buf(), e))?;
        Ok(Store { jobs })
    }

    /// Run `work` on the writer thread with the connection and return its answer. A change of
    /// several statements belongs in one call, inside a transaction it opens.
    pub async fn call<T, F>(&self, work: F) -> Result<T, Error>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let job: Job = Box::new(move |conn| {
            let _ = tx.send(work(conn));
        });
        self.jobs.send(Msg::Job(job)).await.map_err(|_| Error::Closed)?;
        rx.await.map_err(|_| Error::Closed)?.map_err(Error::from)
    }

    /// Queue `work` for the writer thread without waiting, for callers that must not wait (the
    /// request path's session saves). False when the queue is full or the writer is gone: the
    /// work was not queued.
    pub fn submit(&self, work: impl FnOnce(&mut Connection) + Send + 'static) -> bool {
        self.jobs.try_send(Msg::Job(Box::new(work))).is_ok()
    }

    /// Give back what the writer thread's allocator holds free, without waiting: with mimalloc
    /// (the static build) each thread's free pages are its own, so [`crate::alloc::trim`] on
    /// another thread does not reach the store's (SQLite's page buffers and a backup's copy).
    /// glibc's `malloc_trim` covers every arena already: nothing to do.
    pub fn trim(&self) {
        #[cfg(target_env = "musl")]
        self.submit(|_| crate::alloc::trim());
    }

    /// Whether the writer still takes work (false once it has stopped, by [`Store::close`] or a
    /// panic).
    pub fn running(&self) -> bool {
        !self.jobs.is_closed()
    }

    /// Finish the work queued so far, close the file and stop the writer; later calls on any
    /// handle answer [`Error::Closed`]. For a clean stop (the journal folded into the file).
    pub async fn close(&self) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        if self.jobs.send(Msg::Close(tx)).await.is_ok() {
            let _ = rx.await;
        }
    }
}

/// The bytes SQLite's page cache of `conn` holds (`SQLITE_DBSTATUS_CACHE_USED`): the store's
/// pages as written and read, kept up to SQLite's default limit (`cache_size` -2000, about
/// 2 MB; `tests::the_page_cache_stops_at_its_limit`). The soak judges dredgr's memory without
/// it and this against the limit.
pub fn cache_bytes(conn: &Connection) -> u64 {
    let (mut cur, mut high) = (0, 0);
    // SAFETY: the handle is this open connection's; the call only reads a counter.
    let rc = unsafe {
        rusqlite::ffi::sqlite3_db_status(
            conn.handle(),
            rusqlite::ffi::SQLITE_DBSTATUS_CACHE_USED,
            &mut cur,
            &mut high,
            0,
        )
    };
    if rc == 0 { u64::try_from(cur).unwrap_or(0) } else { 0 }
}

/// Open the file, creating it owner-only if it does not exist, and set the connection up.
fn open_file(path: &Path) -> Result<Connection, Error> {
    let io = |e| Error::Io(path.to_path_buf(), e);
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(io)?;
    }
    owner_only(path).map_err(io)?;
    // SQLite gives its journal files the database file's mode.
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut p = path.as_os_str().to_owned();
        p.push(suffix);
        if let Err(e) = tighten(Path::new(&p))
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(Error::Io(PathBuf::from(p), e));
        }
    }
    let conn = crate::os::open_sqlite(path)?;
    conn.busy_timeout(BUSY_WAIT)?;
    // Exclusive first, so the switch to WAL keeps no shared-memory file and the lock is taken
    // by the first read below.
    conn.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
    let mode: String = conn.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(Error::NoWal(mode));
    }
    conn.pragma_update(None, "synchronous", "FULL")?;
    // macOS's `fsync` leaves the data in the drive's cache; only `F_FULLFSYNC` makes a change
    // the API confirmed survive a power cut, as `fsync` does on Linux.
    #[cfg(target_vendor = "apple")]
    conn.pragma_update(None, "fullfsync", "ON")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    Ok(conn)
}

/// Create `path` empty with mode 0600 if it does not exist; tighten it to 0600 if it does.
pub(crate) fn owner_only(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path) {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => tighten(path),
            Err(e) => Err(e),
        }
    }
    #[cfg(not(unix))]
    {
        match std::fs::OpenOptions::new().write(true).create_new(true).open(path) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(e),
            _ => Ok(()),
        }
    }
}

/// Take group and other permissions off an existing file.
fn tighten(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(path)?.permissions().mode();
        if mode & 0o077 != 0 {
            crate::log!(Warn, "{} was readable by others; made owner-only", path.display());
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode & 0o700))?;
        }
    }
    #[cfg(not(unix))]
    std::fs::metadata(path)?;
    Ok(())
}

/// Bring the file to the last of `migrations`, copying it first if it holds data.
fn migrate(conn: &mut Connection, path: &Path, migrations: &[&str]) -> Result<(), Error> {
    let app: i32 = conn.pragma_query_value(None, "application_id", |r| r.get(0))?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let objects: i64 = conn.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))?;
    let fresh = app == 0 && version == 0 && objects == 0;
    if !fresh && app != APPLICATION_ID {
        return Err(Error::NotOurs);
    }
    let version = usize::try_from(version).map_err(|_| Error::NotOurs)?;
    if version > migrations.len() {
        return Err(Error::Newer { found: version, known: migrations.len() });
    }
    if fresh {
        conn.pragma_update(None, "application_id", APPLICATION_ID)?;
    } else if version < migrations.len() {
        backup(conn, path, version)?;
    }
    for (step, sql) in migrations.iter().enumerate().skip(version) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", (step + 1) as i64)?;
        tx.commit()?;
    }
    Ok(())
}

/// A consistent copy of the store before migrating it from `version`: `<file>.v<version>.bak`,
/// or `<file>.v<version>.<n>.bak` if that exists (an earlier copy is never replaced). Owner-only
/// like the store.
fn backup(conn: &Connection, path: &Path, version: usize) -> Result<PathBuf, Error> {
    let mut n = 0;
    let target = loop {
        let mut name = path.as_os_str().to_owned();
        name.push(if n == 0 { format!(".v{version}.bak") } else { format!(".v{version}.{n}.bak") });
        let target = PathBuf::from(name);
        if !std::fs::exists(&target).map_err(|e| Error::Io(target.clone(), e))? {
            break target;
        }
        n += 1;
    };
    // VACUUM INTO writes into an empty existing file; created here so it is owner-only.
    owner_only(&target).map_err(|e| Error::Io(target.clone(), e))?;
    let name = crate::os::sqlite_path(&target).map_err(|e| Error::Io(target.clone(), e))?;
    let name =
        name.to_str().ok_or_else(|| Error::Io(target.clone(), std::io::Error::other("the path is not UTF-8")))?;
    conn.execute("VACUUM INTO ?1", [name])?;
    Ok(target)
}

/// A value the request path reads and a writer replaces whole: the configuration snapshot.
/// A read takes a shared lock for as long as it takes to clone what it needs (no
/// await inside); a replacement waits for the reads under way and never tears one.
pub struct Current<T>(RwLock<Arc<T>>);

impl<T> Current<T> {
    pub fn new(value: T) -> Current<T> {
        Current(RwLock::new(Arc::new(value)))
    }

    /// The value as it is now; it stays as it was for its holder after a replacement.
    pub fn load(&self) -> Arc<T> {
        Arc::clone(&self.0.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// Read the current value without keeping it (cheaper than [`Current::load`]).
    pub fn with<R>(&self, read: impl FnOnce(&T) -> R) -> R {
        read(&self.0.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// Put `value` in place of the current value, which is returned.
    pub fn replace(&self, value: T) -> Arc<T> {
        std::mem::replace(&mut *self.0.write().unwrap_or_else(PoisonError::into_inner), Arc::new(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dredgr-store-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("dir");
        d
    }

    const V1: &str = "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT NOT NULL);";
    const V2: &str = "ALTER TABLE t ADD COLUMN note TEXT NOT NULL DEFAULT '';";

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime")
    }

    fn version(store: &Store) -> i64 {
        rt().block_on(store.call(|c| c.pragma_query_value(None, "user_version", |r| r.get(0)))).expect("version")
    }

    /// The writer's page cache grows with the pages it writes and stops at SQLite's default
    /// limit, however much more is written: the soak's bound for it (xtask's
    /// `soak::STORE_CACHE_LIMIT_KB`).
    #[test]
    fn the_page_cache_stops_at_its_limit() {
        let d = dir("cache");
        let store = Store::open_with(&d.join(FILE_NAME), &[V1, V2]).expect("open");
        let at: Vec<u64> = rt()
            .block_on(store.call(|c| {
                let mut at = Vec::new();
                let row = "x".repeat(200);
                for _ in 0..24 {
                    let tx = c.transaction()?;
                    for _ in 0..(256 << 10) / 400 {
                        tx.execute("INSERT INTO t (name, note) VALUES (?1, ?1)", [&row])?;
                    }
                    tx.commit()?;
                    at.push(cache_bytes(c));
                }
                Ok(at)
            }))
            .expect("fill");
        eprintln!("page cache bytes after each 256 kB: {at:?}");
        assert!(
            at[0] > 200_000 && at.windows(2).take(6).all(|w| w[1] > w[0]),
            "the cache fills with what is written: {at:?}"
        );
        assert!(at[12..].iter().all(|&b| b == at[12]), "the cache stays at its limit: {at:?}");
        assert!(
            (2_000 * 1024..=2_150_000).contains(&at[12]),
            "SQLite's default limit, about 2,000 KiB with each page's header: {at:?}"
        );
        rt().block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A data directory deeper than Windows' old 260-character limit: the store is
    /// created, written, closed and opened again with its rows. On Windows past 1,040 bytes too,
    /// where SQLite's default VFS cut the name (on Unix SQLite takes 512 at most).
    #[test]
    fn the_store_opens_on_a_long_path() {
        let d = dir("long");
        let mut deep = d.clone();
        let depth = if cfg!(windows) { 1200 } else { 300 };
        while deep.as_os_str().len() < depth {
            deep.push("a-folder-whose-name-is-forty-characters");
        }
        std::fs::create_dir_all(&deep).expect("deep folder");
        let store = Store::open_with(&deep.join(FILE_NAME), &[V1]).expect("open on a long path");
        rt().block_on(store.call(|c| c.execute("INSERT INTO t (name) VALUES ('kept')", []))).expect("insert");
        rt().block_on(store.close());
        let store = Store::open_with(&deep.join(FILE_NAME), &[V1]).expect("open again");
        let n: i64 =
            rt().block_on(store.call(|c| c.query_row("SELECT count(*) FROM t", [], |r| r.get(0)))).expect("count");
        assert_eq!(n, 1);
        rt().block_on(store.close());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A new file: created owner-only, WAL, marked as dredgr's, every step applied, nothing copied.
    #[test]
    fn a_new_store_is_owner_only_wal_and_fully_migrated() {
        let d = dir("new");
        let path = d.join(FILE_NAME);
        let store = Store::open_with(&path, &[V1, V2]).expect("open");
        assert_eq!(version(&store), 2);
        let (mode, sync, full, app): (String, i64, i64, i32) = rt()
            .block_on(store.call(|c| {
                let mode = c.pragma_query_value(None, "journal_mode", |r| r.get(0))?;
                let sync = c.pragma_query_value(None, "synchronous", |r| r.get(0))?;
                let full = c.pragma_query_value(None, "fullfsync", |r| r.get(0))?;
                let app = c.pragma_query_value(None, "application_id", |r| r.get(0))?;
                c.execute("INSERT INTO t (name, note) VALUES ('a', 'b')", [])?;
                Ok((mode, sync, full, app))
            }))
            .expect("pragmas");
        assert_eq!((mode.as_str(), sync, app), ("wal", 2, APPLICATION_ID));
        assert_eq!(full, i64::from(cfg!(target_vendor = "apple")), "F_FULLFSYNC on macOS only");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            for f in [path.clone(), d.join(format!("{FILE_NAME}-wal"))] {
                assert_eq!(
                    std::fs::metadata(&f).expect("exists").permissions().mode() & 0o777,
                    0o600,
                    "{}",
                    f.display()
                );
            }
        }
        drop(store);
        let baks: Vec<_> = std::fs::read_dir(&d)
            .expect("list")
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".bak"))
            .collect();
        assert!(baks.is_empty(), "a new file is not copied");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A file with data at an older version: copied first (the copy holds the data and the old
    /// version), then migrated; the data survives. A second copy at the same version does not
    /// replace the first.
    #[test]
    fn an_older_store_is_copied_then_migrated() {
        let d = dir("older");
        let path = d.join(FILE_NAME);
        let store = Store::open_with(&path, &[V1]).expect("open v1");
        rt().block_on(store.call(|c| c.execute("INSERT INTO t (name) VALUES ('kept')", []))).expect("insert");
        wait_closed(store);
        std::fs::write(d.join(format!("{FILE_NAME}.v1.bak")), b"earlier copy").expect("earlier");

        let store = Store::open_with(&path, &[V1, V2]).expect("open v2");
        assert_eq!(version(&store), 2);
        let row: (String, String) = rt()
            .block_on(store.call(|c| c.query_row("SELECT name, note FROM t", [], |r| Ok((r.get(0)?, r.get(1)?)))))
            .expect("row");
        assert_eq!(row, ("kept".to_string(), String::new()));
        wait_closed(store);

        assert_eq!(
            std::fs::read(d.join(format!("{FILE_NAME}.v1.bak"))).expect("earlier"),
            b"earlier copy",
            "an earlier copy is kept"
        );
        let copy = d.join(format!("{FILE_NAME}.v1.1.bak"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(std::fs::metadata(&copy).expect("copy").permissions().mode() & 0o777, 0o600);
        }
        let c = Connection::open(&copy).expect("open copy");
        let (v, name): (i64, String) = (
            c.pragma_query_value(None, "user_version", |r| r.get(0)).expect("v"),
            c.query_row("SELECT name FROM t", [], |r| r.get(0)).expect("row"),
        );
        assert_eq!((v, name.as_str()), (1, "kept"));
        assert!(
            c.query_row("SELECT note FROM t", [], |r| r.get::<_, String>(0)).is_err(),
            "the copy is from before the step"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A step that fails leaves the file at the last step that worked; the data is untouched.
    #[test]
    fn a_failing_step_changes_nothing_of_its_own() {
        let d = dir("failing");
        let path = d.join(FILE_NAME);
        let store = Store::open_with(&path, &[V1]).expect("open v1");
        rt().block_on(store.call(|c| c.execute("INSERT INTO t (name) VALUES ('kept')", []))).expect("insert");
        wait_closed(store);
        let bad = "ALTER TABLE t ADD COLUMN x TEXT; THIS IS NOT SQL;";
        assert!(matches!(Store::open_with(&path, &[V1, bad]), Err(Error::Sqlite(_))));
        let store = Store::open_with(&path, &[V1]).expect("open v1 again");
        assert_eq!(version(&store), 1);
        let cols: i64 = rt()
            .block_on(store.call(|c| c.query_row("SELECT count(*) FROM pragma_table_info('t')", [], |r| r.get(0))))
            .expect("cols");
        assert_eq!(cols, 2, "the failed step's first statement was rolled back");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Files dredgr must not change: one from a newer dredgr, another program's database, a file
    /// that is not a database, one held by another open store.
    #[test]
    fn refuses_files_it_must_not_change() {
        let d = dir("refuses");
        let path = d.join(FILE_NAME);
        wait_closed(Store::open_with(&path, &[V1, V2]).expect("open v2"));
        assert!(matches!(Store::open_with(&path, &[V1]), Err(Error::Newer { found: 2, known: 1 })));

        let other = d.join("other.db");
        Connection::open(&other).expect("other").execute_batch("CREATE TABLE x (y);").expect("table");
        assert!(matches!(Store::open_with(&other, &[V1]), Err(Error::NotOurs)));

        let text = d.join("text.db");
        std::fs::write(&text, vec![b'x'; 4096]).expect("text");
        assert!(matches!(Store::open_with(&text, &[V1]), Err(Error::NotOurs)));

        let held = Store::open_with(&path, &[V1, V2]).expect("open");
        assert!(matches!(Store::open_with(&path, &[V1, V2]), Err(Error::InUse)));
        drop(held);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A store left readable by others (copied in, restored) is made owner-only at open, with its
    /// journal.
    #[cfg(unix)]
    #[test]
    fn an_open_store_is_made_owner_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = dir("mode");
        let path = d.join(FILE_NAME);
        wait_closed(Store::open_with(&path, &[V1]).expect("open"));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        let store = Store::open_with(&path, &[V1]).expect("reopen");
        assert_eq!(std::fs::metadata(&path).expect("file").permissions().mode() & 0o777, 0o600);
        drop(store);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The snapshot: a reader keeps the value it loaded; later reads see the replacement.
    #[test]
    fn a_snapshot_is_replaced_whole() {
        let c = Current::new(vec![1, 2]);
        let before = c.load();
        let old = c.replace(vec![3]);
        assert!(Arc::ptr_eq(&before, &old));
        assert_eq!((*before).clone(), vec![1, 2]);
        assert_eq!(c.with(|v| v.clone()), vec![3]);
    }

    /// What opening the store costs a start: a new file (created, WAL, marked; its
    /// directory's sync included) and an existing one, with this build's schema, until the
    /// writer runs:
    /// `cargo test --release -p dredgr-server --lib store_open_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn store_open_cost() {
        let d = dir("cost");
        for round in 0..5 {
            let path = d.join(format!("{round}.db"));
            let t = std::time::Instant::now();
            let store = Store::open_with(&path, MIGRATIONS).expect("new");
            let new = t.elapsed();
            wait_closed(store);
            let t = std::time::Instant::now();
            let store = Store::open_with(&path, MIGRATIONS).expect("existing");
            let existing = t.elapsed();
            wait_closed(store);
            println!("new {new:?}, existing {existing:?}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Close the store and wait until its writer has closed the file (its exclusive lock gone).
    fn wait_closed(store: Store) {
        rt().block_on(store.close());
        assert!(matches!(rt().block_on(store.call(|_| Ok(()))), Err(Error::Closed)));
    }
}

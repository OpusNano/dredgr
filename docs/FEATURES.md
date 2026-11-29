# dredgr feature inventory and proposed first-version cut

Status: **cut confirmed by the user on 2026-11-10** with the instruction to keep scope tight:
dredgr is an indexer manager and nothing else, and speed and correctness come first. The outcome
of each product decision is recorded at the bottom. **2026-11-16 (owner, D-158): v1 is this whole
V1 list, nothing moved to V1.x, built in the order of "Next" in `docs/PROGRESS.md`; Readarr moved
to Later (D-158 (5)). The GUI and every "With the GUI" item come after v1 and are not built,
designed or started until the owner has discussed them (owner, 2026-11-16, D-158 (10)).**
**2026-11-28 (D-345): the GUI landed** (`gui/`, built on its own branch by the owner's decision,
U-1; served by dredgr itself). "With the GUI" items still wait for the owner; discussed: the
Backups screen and the add form's option defaults (D-397, V12-f2, V12-e2).
**2026-11-19 (D-309): v1 is tagged** (`v1` on `9a501f40`: the 6 h-soaked `c73b8edb` plus a
`docs/PROGRESS.md` edit, no code between). Rows marked "after v1" (D-283 onwards) are later. The inventory of what Prowlarr does comes from
`docs/research/prowlarr-surface.md`.

Tiers: **V1** = in the first version. **V1.x** = soon after, design leaves room. **Later** = not
planned yet. **Out** = not planned, with the reason. **With the GUI** = after v1, with the GUI;
no session starts it until the owner has discussed the GUI (D-158 (10)).

The test for V1: a Prowlarr user with Sonarr and Radarr can switch to dredgr, keep their existing
indexers working in the apps, and lose nothing they rely on daily.

## A. Indexer engines

| Feature | Proposed | Notes |
|---|---|---|
| Cardigann YAML definitions, schema v11 and v12, all 582 loadable | V1 | The core. HTML, JSON and XML responses; all four login methods; download blocks |
| Custom definitions folder | V1 | Also how the verification rig injects probe and bench definitions. Built (D-164): `<data directory>/definitions/custom` first, then the config's `definitions` folders; offered through the API's definitions list; indexers added through the API name them from API-b2 |
| Definition refresh from upstream on a schedule, cached locally | V1 | Product decision P4 (source, and embedded snapshot or not) |
| Loud handling of unknown schema versions and unknown keys | V1 | A definition dredgr cannot fully honour is reported as such, never run half-understood |
| Per-definition verification level exposed through the API | V1 | Lets a user see whether their tracker's definition is proven or only loads; native trackers show `prowlarr-only` (verified against Prowlarr, never live, D-158). Built for definitions (D-168): `verification` in the definitions answers, from the corpus record by the file's text; refused files and why at `/dredgr/v1/definition-files`; native trackers listed there at `prowlarrOnly` (D-237) |
| Image-captcha login (43 definitions) | V1 | Done (D-128, D-253): `POST /dredgr/v1/indexers/{id}/captcha` fetches page and image, `GET` shows the one a login met (a test's answer carries it too), `.../captcha/answer` takes the answer for that image only and logs in at once; the session is kept (Prowlarr drops the add's, so its first search meets the captcha again; an edit-save's it keeps, D-269); across the switch: the import takes Prowlarr's session (D-270), `cargo xt arr captcha` |
| Generic Newznab, including the Usenet presets | V1 | All Usenet support in Prowlarr is this |
| Generic Torznab | V1 | |
| Torrent RSS feed | V1.x | Done after v1 (D-297 to D-301): `torrentrss`, recorded against Prowlarr and replayed; imported and synced |
| Native (non-YAML) trackers, about 55 in Prowlarr | V1: a first batch; rest V1.x (the second batch's order: `docs/AFTER-V1.md`, D-331; Nebulance, M-Team - TP, GreatPosterWall, Redacted, Orpheus, Secret Cinema, DICMusic, BrokenStones, Libble and HD-Torrents, Speed.CD, XSpeeds, BitHDTV, TorrentBytes, RevolutionTT, PiXELHD, SceneHD, SpeedApp.io, RetroFlix, NorBits, AlphaRatio, ImmortalSeed, PreToMe, TorrentSyndikat, UniOtaku, BakaBT, Anidex, SubsPlease, Anidub, RuTracker.org (its title-parser settings, magnet links), Toloka.to, Knaben, TorrentsCSV (its releases linked to their magnets, where Prowlarr's have no link), Shazbat, NZBIndex (Usenet; its grabs redirected to the site), Headphones VIP (Usenet, music; its grabs redirected to the site), MyAnonamouse (books and audiobooks; the `mam_id` the site sets kept) and GazelleGames (games; the passkey kept in the session) built in v1.1, D-344: every one Prowlarr 2.7 offers but TorrentPotato (CouchPotato's protocol, only on a user's ask); the UNIT3D base not built, abstract in Prowlarr 2.7 with nothing to add, D-360; the eleven Prowlarr 2.7 marked obsolete and no longer offers not built, D-352: SceneTime, HDSpace, FunFile, CGPeers and PornoLab run as the definitions that replaced them) | P2 decided (D-158): the AvistaZ family (AvistaZ, CinemaZ, PrivateHD, ExoticaZ, AnimeZ), PassThePopcorn, BroadcastheNet, HDBits, BeyondHD, FileList, IPTorrents, TorrentDay, AnimeBytes. Written from Prowlarr's implementation and public API docs; verified against Prowlarr in the mock only, never live |

## B. Serving the *arr apps

| Feature | Proposed | Notes |
|---|---|---|
| `/{id}/api` and `/api/v1/indexer/{id}/newznab`: caps, search, tvsearch, movie, music, book | V1 | Byte-for-byte path compatibility, same default port, API key by query or header |
| `/{id}/download` proxy, and redirect mode | V1 | Link format learned from Prowlarr so the apps see the same thing |
| Indexer id 0 test endpoint | V1 | Done (D-166): fixed caps and one test release for every search mode, as Prowlarr answers the apps' callback when an app is tested |
| URL base support | V1 | |
| Newznab error documents and HTTP statuses that drive the apps' back-off correctly | V1 | Includes fixing the documented "grab limit reached causes an exception in the app" behaviour where the contract allows |
| Per-indexer query limit, grab limit, unit | V1 | `/definitions` offers each definition's as Prowlarr pre-fills them (D-403: 150 an hour for PassThePopcorn, BroadcasTheNet, FileList; none otherwise); an add that leaves them out has none; the GUI's add form pre-fills them (D-404) |
| Seed ratio, seed time, pack seed time, minimum seeders, prefer magnet, priority | V1 | Kept, set through the API or the file and synced to the apps (D-183, with the enable switch); prefer magnet in the feed's link: SY-d2 |
| Tags | V1 | Same semantics as Prowlarr for sync and proxies |
| VIP expiry warnings | V1.x | Built after v1 (D-291): `vipExpiration` on every indexer (`YYYY-MM-DD`), health checks `indexersVipExpiring` (7 days before) and `indexersVipExpired`; imported from Prowlarr |

## C. Application sync

| Feature | Proposed | Notes |
|---|---|---|
| Sonarr (v3, v4), Radarr | V1 | |
| Lidarr, Whisparr | V1 | Same API family; marginal cost is small |
| Readarr | Later | Upstream retired it; owner, 2026-11-16 (D-158 (5)): not built unless the owner discusses it first. Its users can add a dredgr feed by hand as a Torznab indexer |
| Mylar, LazyLibrarian | Later | Different APIs, docs disagree on current support |
| Sync levels: disabled, add and remove only, full sync | V1 | |
| Sync profiles (RSS / automatic / interactive, minimum seeders) | V1 | |
| Sync on change and on schedule, test all apps | V1 | |
| Adopt indexer entries that Prowlarr created in the apps | V1 | Existing entries keep their names; new ones are named `{Name} (dredgr)` (P1) |

## D. Reliability

| Feature | Proposed | Notes |
|---|---|---|
| Indexer health, escalating back-off, manual retest | V1 | Manual retest done (D-166): `POST /dredgr/v1/indexers/{id}/test`, sent in back-off, a working test ends it |
| Per-indexer request scheduling and rate limiting (`requestDelay`, limits, `Retry-After`) | V1 | Never more aggressive than Prowlarr toward a tracker |
| Health checks endpoint | V1 | Built (D-168): `GET /dredgr/v1/health/checks`; app sync and proxies add theirs when built |
| HTTP, SOCKS4, SOCKS5 indexer proxies and a global proxy | V1 | |
| FlareSolverr proxy | V1 | 57 definitions flag it; it is an optional external service, not a requirement |
| HTTPS to sites: system trust, a definition's `certificates` thumbprints | V1 | Done (D-147, D-150). Thumbprints honoured per indexer, unlike Prowlarr 2.7.0, which ignores them (`verify/EXPLAINED.toml`) |
| Certificate validation setting (enabled, disabled for local addresses, disabled) | V1 | Done (D-152): `certificate_validation` in the configuration file, Prowlarr's values; local judged by the address reached; `localhost`, 127.0.0.1 and `[::1]` never checked (Prowlarr: not `[::1]`, `verify/EXPLAINED.toml`). Row D8v |
| Session and cookie persistence across restarts | V1 | |

## E. API, search, observability

| Feature | Proposed | Notes |
|---|---|---|
| dredgr's own HTTP API with OpenAPI generated from code | V1 | Everything dredgr can do |
| Aggregate search across indexers through the API, with streaming partial results | V1 | Needed later by the GUI; also the multi-indexer benchmark. Comes with the native API; failed and skipped indexers named in the answer (D-142). Built: `GET /dredgr/v1/search`, SSE or JSON written as each indexer answers (D-255) |
| Live updates for API clients (what changed, as it changes) | V1.1 | Built: `GET /dredgr/v1/events`, server-sent events: the lists that changed (indexers and their status, apps, health, history, ...), each sync's outcome, the log's lines; the GUI's 30 s polling replaced (D-373) |
| Prowlarr REST API compatibility, tier 2 (status, health, indexer list, indexer status, stats, search, ping) | V1.x | Built (D-395 to D-401): `docs/user/switching.md` names the routes. Moved out of V1 to keep scope tight (P3) |
| Prowlarr REST API compatibility, tier 3 (full provider CRUD, schema, config) | Later | Only if a configuration-as-code tool needs it (P3) |
| History of queries and grabs, per-indexer stats, retention | V1 | Written off the request path. Built: `GET /dredgr/v1/history` (D-257), `GET /dredgr/v1/stats` by indexer and app (D-258); `historyDays`, imported from Prowlarr |
| Per-request timing breakdown (`Server-Timing`) and a metrics endpoint | V1 | Not in Prowlarr; costs little and the project is judged on measurements. Built: `Server-Timing` (D-062), `GET /dredgr/v1/metrics` in Prometheus's text format (D-258) |
| Logs to stdout/file with levels | V1 | Done (D-260): `error`, `warn`, `info`, `debug` (`logLevel`, live; Prowlarr's `trace` imported as `debug`); stdout and `logs/dredgr.txt`, 1 MiB a file, 5 kept; read back through `GET /dredgr/v1/logs`, newest first, by level, paged (D-372); followed live through `GET /dredgr/v1/events?log=` (D-373) |
| Aggregate Torznab endpoint (one feed for all indexers) | Later | Prowlarr refuses to offer this (P6) |

## F. Operations

| Feature | Proposed | Notes |
|---|---|---|
| Single binary, embedded SQLite, no external services | V1 | Built (D-265): `cargo xtask package`, the binary needing only the system's C library (glibc 2.34 or later), its debug info in a separate file. Not static: a static glibc build crashed on another system's name-service modules, and one restricted to `/etc/hosts` and DNS drops `.local` names (D-265 (2)); arm64 (glibc) built and packaged too (D-307); musl builds: `docs/AFTER-V1.md` |
| Release archives and a container image (amd64, arm64), with build provenance | V1.x | Planned for v1.2 (owner, 2026-11-29, D-397, V12-v): the repo's `Dockerfile` (static musl, `FROM scratch`, non-root) and a release workflow on a `v*` tag (archives, `SHA256SUMS`, attestations, GitHub Release, `ghcr.io/opusnano/dredgr`), with an arm64 test job; runs only once the repo is public |
| Platforms | V1, V1.3 | Linux x86_64 and arm64, glibc and static musl: built (D-265, D-307, D-311; the arm64 musl build offered in V12-t). Planned for v1.3 (owner, 2026-11-29, D-399), the Linux builds unchanged in size and speed: 32-bit ARM (armv7, glibc and musl, a `linux/arm/v7` image if sensible; V13-a), Windows x86_64 (console and service, a zip, no installer; V13-b), macOS arm64 and x86_64 (built and tested on GitHub's runners once the repo is public; V13-c). Not planned (owner): RISC-V, FreeBSD and so TrueNAS CORE |
| Unraid template, TrueNAS SCALE install | V1.2 | Planned (owner, 2026-11-29, D-399, V12-w): `packaging/unraid/dredgr.xml` (the image run as Unraid's 99:100) and install.md's "Unraid" and "TrueNAS SCALE" (24.10 and later, Install via YAML, `user: "568:568"`). Submitting to Community Apps and `truenas/apps`: the owner, after the public launch |
| Configuration by file and environment variables | V1 | |
| API key authentication | V1 | |
| Import from an existing Prowlarr (indexers with ids, credentials, apps, profiles, tags, proxies, API key) | V1 | Confirmed (P1); definition indexers' unexpired login sessions too (D-270), and AvistaZ's family's token (D-303): no new login, no captcha, after the switch |
| Backup and restore through the API | V1 | Built (D-259): `GET /dredgr/v1/backup`, `POST /dredgr/v1/restore` (dredgr starts again with it), `dredgr restore` with dredgr stopped; deflated after v1 (D-304) |
| Scheduled backups | V1.x | Built after v1 (D-283): `backupIntervalDays` (7), `backupRetentionDays` (28), `backupFolder` (`backups/` in the data directory); Prowlarr's interval and retention imported; listed, served, made on request, deleted and restored through the API (native and Prowlarr's System, Backup routes), the schedule's status, a failed one the health issue `backupFailing` (D-405, V12-f); the GUI's Backups screen (V12-f2, D-406; owner, D-397): the folder's schedule status and failure, a backup made into it, each listed one downloaded, restored or deleted |
| Built-in TLS | Not planned (D-393) | A non-goal, also for the public release (owner, 2026-11-29): a reverse proxy does certificates, renewal (ACME), HTTP/2 and headers better; dredgr serves HTTP on the LAN or behind one (`docs/user/install.md`, "HTTPS and reverse proxies"); a Prowlarr import with `EnableSsl` says so. Revisit only on sustained user demand |
| Login forms, "disabled for local addresses", external auth modes | V1.1 | **Built** (V11-b3, D-382 to D-387; owner, 2026-11-29, D-381): the server's login, sessions and CSRF, the local rule and slowed failures, the import, the GUI's sign-in and its Sign-in settings. Forms, External, "disabled for local addresses" (with allowed hosts and CGNAT); Basic becomes Forms, as in Prowlarr; the user is imported from a Prowlarr backup. The API key's access is unchanged |
| Notifications: webhook for health events | V1.x | Built after v1 (D-292): `/webhooks` (POST or PUT, Basic credentials, errors and optionally warnings, issue and restore), Prowlarr's bodies and rule; Prowlarr's Webhook notifications imported (D-293); grab events with tags (D-296) |
| Other notification providers (20 in Prowlarr), custom scripts | Later | Apprise or a webhook bridges most of them |
| Postgres | Out | See P5. Contradicts "nothing external required" |
| Built-in self-update, update branches | Out | Package managers and container images do this better |
| Analytics / telemetry | Out | |
| Download clients and grabbing from inside the manager | Out | See P5. Downloading is out of scope |
| UI-only items: custom filters, localisation, UI settings, file browser | With the GUI | Designed then, on the public API. Not started until the owner has discussed the GUI (D-158 (10)) |
| IRC announces | Out | autobrr does this |

## Product decisions and their outcome

| # | Decision | Outcome | Source |
|---|---|---|---|
| P1 | Migration and drop-in behaviour | **Confirmed.** V1 has an importer that reads a Prowlarr backup and keeps indexer ids and the API key; dredgr listens on 9696 by default; app sync adopts existing entries instead of duplicating them. Naming detail chosen by me: adopted entries keep their name, entries dredgr creates are `{Name} (dredgr)` | User, 2026-11-10 ("whatever you recommend") |
| P2 | Which native (non-YAML) trackers first | **Decided.** The owner has no private-tracker accounts. A first batch is in V1, written by reading Prowlarr's implementation (the custom-code rule) and any public API docs, verified against Prowlarr in the mock and rig only, never against a live site, and its verification level says so. Batch picked by me, most-used first for Sonarr and Radarr users as far as known (no usage figures can be had without traffic): the AvistaZ family (one base, five sites), PassThePopcorn, BroadcastheNet, HDBits, BeyondHD, FileList, IPTorrents, TorrentDay, AnimeBytes; the rest V1.x | Owner, 2026-11-16 (D-158); batch my call |
| P3 | How much of Prowlarr's own REST API to imitate | **Decided by me under the "keep scope tight" instruction:** none in V1 beyond the feed and download paths the apps use. The read-mostly subset (tier 2) is V1.x; full provider CRUD (tier 3) only on request | Delegated |
| P4 | Where definitions come from | **Confirmed.** Downloaded from the public `Prowlarr/Indexers` repository on first start, cached, refreshed on a schedule, used from cache when offline; source URL configurable. Nothing from that repository is embedded or committed, because it has no licence file. dredgr's own licence is MIT (P10) | User, 2026-11-10 ("do what you must") |
| P5 | Dropped features | **Confirmed.** No download clients or in-manager grabbing, no Postgres, no self-update, no notification-provider zoo | User, 2026-11-10 |
| P6 | Coalescing, caching, aggregate feed | **Decided by me:** identical upstream queries share one upstream request while it is in flight, and for the length of the indexer's own request-spacing window afterwards (a fresher answer could not have been fetched sooner anyway). No longer-lived cache. No aggregate feed in V1 | Delegated; see `docs/DECISIONS.md` D-022 |
| P7 | Concurrency and request rate toward one tracker | **Decided by me, reaffirmed after the user asked for a recommendation:** parity with Prowlarr by default (measured: at most one new request every 2 s per host), and a definition's own larger `requestDelay` is honoured. Never more requests or more parallelism than Prowlarr unless the user changes it per indexer. Why this costs little speed: each app already spaces its own requests to one indexer 2 s apart, identical queries are coalesced (P6), and kept-alive connections cut the per-request cost; the wait only shows with several apps or bulk tools hitting one tracker at once. A ban or a lost account is the worst failure an indexer manager can cause, so the faster default is not worth it | User, 2026-11-11 ("same principles apply"); D-012 |
| P8 | Failure signalling to the apps | **Decided by me:** reproduce Prowlarr's signals in V1 (measured, see `docs/research/prowlarr-observed.md`); any deviation is brought to the user with evidence first. The one deviation so far is P9 | Delegated |
| P9 | A page that is not a results page | **Decided by me after the user asked for a recommendation:** a deviation from Prowlarr, which reports such pages as "no results". dredgr reports a failure only on proof that the answer is not a results page: the body does not parse as the declared JSON or XML, the definition's own `error` selectors or login test match, or the transport recognises a login form or bot challenge. Anything else, including an HTML page whose rows selector matches nothing, stays "no results", exactly as in Prowlarr. Every empty answer is recorded in dredgr's history with enough of the response to tell the cases apart later. Why: silent "no results" from a broken indexer is missing results, which breaks the correctness rule; but a false failure costs more than it looks, because the app then ignores the indexer for at least 60 s, so only proof counts | User, 2026-11-11 ("not sure what would be best") |
| P10 | dredgr's licence | **MIT** (`LICENSE`, workspace `license` field) | User, 2026-11-11 |
| P11 | A row that cannot be read | **Built after v1 for definitions (D-286) and native trackers (D-287):** a row that cannot be read is left out and the page's other rows are answered; a page none of whose rows can be read still fails the search with the first row's reason (a definition that no longer fits its site is still seen failing); each such search logs a warning naming the row and why, and the `indexersLeavingRowsOut` health check names the indexer until a search reads every row; declared in `verify/EXPLAINED.toml` (`rows-left-out`). Native trackers the same per torrent (D-287); an answer of only unreadable torrents fails, and a JSON value of the wrong kind still fails the whole answer, as in Prowlarr. Before: **decided as I recommended:** as in Prowlarr, one row that cannot be read (a field that is not optional finds nothing, a date that cannot be read) fails the whole search, because that is the verified behaviour. **Flagged as a possible future improvement:** drop the bad row, keep the others and record it, which breaks less. To revisit once the server can report such rows and the difference can be compared and built deliberately | User, 2026-11-11 ("do what you recommend, but flag it") |
| P12 | Logging in when the site is rate-limiting or failing | **429 built after v1 (D-285):** a 429 to a search sent with a session fails it, no login; the indexer backs off by the site's `Retry-After`; without a session a 429 still logs in; 5xx kept as in Prowlarr (a site answering an expired session with a 500 would never recover); declared in `verify/EXPLAINED.toml` (`no-login-on-429`). Before: parity, flagged (following the user's rule for P11): Prowlarr answers a 429 or a 5xx on a search of a definition with a login by logging in and repeating the search (observed 2026-11-11), which sends a struggling or rate-limiting tracker extra requests, including a login. dredgr does the same today. The likely improvement: treat 429 and 5xx as failures without a login. To be built and compared deliberately, like P11 | My call, under the user's P11 guidance |
| P13 | Error pages from the site on a search | **Built after v1 (D-284):** a 200 page without rows that a `search.error` check matches, or an XML path's Torznab `<error>` alone, fails the search with the site's message (the indexer backs off); a page with rows keeps them, as in Prowlarr; declared in `verify/EXPLAINED.toml` (`site-says-failed`). Before: parity, flagged (P11 rule): Prowlarr 2.7.0 does not apply a definition's `search.error` checks to a 200 page (observed 2026-11-11, D-048). A page that says "too many requests" or "search failed" becomes the rows it has, or "no results", and nothing is logged, so the apps see an empty answer instead of a failure and back-off. 338 corpus definitions have `error` checks (login and search together). The same on XML paths (observed 2026-11-15, D-120, `dredgrprobexml` modes errorpage and errorrows): a Torznab `<error code="100" description="Incorrect user credentials"/>` answered with 200 becomes "no results", and is the strongest case for the change (7 of the 27 XML definitions check for it). The likely improvement: when an error check matches, fail the search with the definition's message. To be built and compared deliberately, like P11 | My call, under the user's P11 guidance |
| P14 | Rows merged with `after` when the page ends with an incomplete group | **Built after v1 (D-288):** the incomplete last group is left out as a row that cannot be read (P11's log line and `indexersLeavingRowsOut` health check), the full groups before it answered; a page of only an incomplete group fails with its reason; declared in `verify/EXPLAINED.toml` (`rows-left-out`). Before: parity (P11 rule): Prowlarr fails the whole search ("Index was out of range") when the last torrent of an `after` page lacks its following rows (observed 2026-11-11). dredgr does the same. Possible improvement: drop only the incomplete group. Rare (13 definitions use `after`) | My call, under the user's P11 guidance |
| P15 | Logging in after every empty HTML search | **Closed** (the premise was wrong): Prowlarr logs in again when the login's `test` selector is missing from a 200 HTML search page, rows or not, and never when it is there (D-107 (1)); a search that finds nothing on a page of a logged-in user costs no login (row C2-empty: 1 login per 100 such searches in both, D-134). dredgr follows the same rule | My call, under the user's P11 guidance |
| P16 | How long to wait for a hung indexer | **Decided under delegation (user, 2026-11-11: "do what you recommend")**: a hung tracker makes every app search wait for dredgr's deadline (95 s, Prowlarr 100 s), because the apps wait for all indexers. Three cuts, all reported to the app as an indexer failure with the reason, never as an empty result: (1) a connection that is not established within 10 s fails; (2) a body that sends nothing for 30 s fails; (3) once an indexer has at least 20 successful answers, its deadline becomes the larger of 20 s and 8 times its recent p99 response time (capped at 95 s), configurable per indexer. (1) and (2) cost nothing in results. (3) can cut off a tracker that is very slow that day but would still have answered: the app then sees a failure and retries later, as for any failure. Chosen because a tracker past 8 times its own p99 is almost always hung, and the user's first priority is the speed users feel. To revisit if misses are seen; the server will log every deadline cut with the indexer's history so that it can be checked. **Built in session 10 (D-063)** | User delegated, 2026-11-11 |
| P17 | A page whose bytes contradict the definition's encoding | **Built after v1 (D-289):** a page of a single-byte-encoding definition (search, login, download block) that says it is UTF-8, by a UTF-8 `Content-Type` charset or byte order mark, and whose bytes are UTF-8 reads as UTF-8; any other page (a wrong charset header on a page in the definition's encoding included: its bytes are not UTF-8) reads in the definition's encoding as in Prowlarr; keywords and form bodies keep the definition's encoding; declared in `verify/EXPLAINED.toml` (`utf8-page-says-so`). A UTF-8 definition's page in a legacy encoding still reads with replacement characters, as in Prowlarr (no definition seen to need it). Before: parity (P11 rule): Prowlarr decodes a page by the definition's `encoding` alone (observed 2026-11-15, D-122): a site that moved to UTF-8 while its definition still names windows-1251, or a page with a UTF-8 byte order mark, gives garbled titles even when the `Content-Type` charset names the right encoding. dredgr does the same. Possible improvement: decode as UTF-8 when the page starts with a UTF-8 byte order mark, or when the header says UTF-8 and the bytes are valid UTF-8 with characters outside ASCII. Not obviously right: a site that sends a wrong charset header (common on old PHP sites) is the reason some definitions name their encoding. To be built and compared deliberately, like P11 | My call, under the user's P11 guidance |
| P18 | `querystring` on a legacy-encoding site | **Parity for now** (P11 rule): Prowlarr's `querystring` decodes escapes as UTF-8 in every encoding and leaves escapes that are not UTF-8 as written (observed 2026-11-15, D-124): a windows-1252 link `?name=Caf%E9` gives the title `Caf%E9`. dredgr does the same. Only xwtorrents and xwtorrents2fa read text through `querystring` alone (`title_default`, a fallback); aftershock follows it with `urldecode`, which decodes the kept escapes in the site's encoding. Possible improvement: decode escapes that are not UTF-8 in the definition's encoding (aftershock would read the same but for a literal `%` in a name). Worth building only once such a site is seen to write its links that way | My call, under the user's P11 guidance |

"Delegated" means the user said to do what is best without ruling on the item. Those rows are my
calls and are the first things to revisit if the user disagrees.

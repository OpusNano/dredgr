# Research: what Prowlarr is, from its public docs and API

Sources (2026-11-10): the Prowlarr section of the Servarr wiki (read from the `Servarr/Wiki`
markdown repo, same content as `wiki.servarr.com/prowlarr`), the Prowlarr README and release notes,
the published `openapi.json` (OpenAPI 3.0.4, 93 paths, 129 operations), and the public docs of
third-party tools that integrate with Prowlarr. No Prowlarr source was read. Tags: **[DOC]**,
**[API]**, **[INFER]**.

## Endpoints the *arr apps and feed consumers use

- Feed: `http://{host}:9696/{urlbase}/{indexerId}/api?t=...&apikey={key}`; the key may instead be
  sent as `X-Api-Key` [DOC]. Alias: `/api/v1/indexer/{id}/newznab` [API].
- Feed query parameters accepted [API]: `t, q, cat, imdbid, tmdbid, extended, limit, offset,
  minage, maxage, minsize, maxsize, rid, tvmazeid, traktid, tvdbid, doubanid, season, ep, album,
  artist, label, track, year, genre, author, title, publisher, configured, source, host, server`.
- Download: `/{id}/download` and `/api/v1/indexer/{id}/download` with query parameters `link` and
  `file` [API]. The encoding of `link` is undocumented and must be learned from Prowlarr's output.
- Indexer id 0 is "a generic test endpoint" for connectivity tests [DOC].
- An RSS query is a search with no query text [DOC].
- "An aggregate multi-indexer endpoint will not be added due to the significant drawbacks" [DOC].
  Each app talks to each indexer through its own endpoint, so fan-out across indexers is done by
  the client app, not by Prowlarr.

## Indexers

- 658 catalogue rows on the supported-indexers page (build 3.0.1.5748): torrents 637 (86 public,
  63 semi-private, 488 private), Usenet 21 (mostly Newznab presets). 582 are Cardigann YAML; the
  remaining torrent entries (about 55) are native code, plus Generic Newznab, Generic Torznab and
  Torrent RSS Feed. Indexers move between YAML and native over time [DOC].
- Per-indexer settings [DOC]: name (synced as `{Name} (Prowlarr)`), enable, redirect (hand the
  site's link to the app instead of proxying the download; mandatory for Usenet), sync profile,
  base URL choice, definition-specific credentials and options, API path and additional parameters
  (generic types), VIP expiration, tags, query limit, grab limit, limits unit (day or hour), seed
  ratio, seed time, pack seed time, apps minimum seeders, prefer magnet URL, priority 1-50
  (default 25), download client.
- `forceSave` lets an indexer be saved without a passing test [API].
- Custom definitions: `{AppData}/Definitions/Custom/*.yml` [DOC].
- Definitions are refreshed by a scheduled task from the Prowlarr Indexers repository; interval
  undocumented [DOC].
- Documented pain points: grab limit reached causes an unhandled exception in the *arr apps;
  "Query successful, but no results in the configured categories" rejects indexers at sync time;
  Cloudflare blocks (HTTP 503) and FlareSolverr being fought by Cloudflare; expired cookies
  yielding invalid torrents; VPN and DNS trouble; SQLite corruption on network shares.

## Health and back-off

On failure (no response, auth failure, failed download) an indexer is not used "for an increasing
amount of time (up to 24h)"; a second health warning appears after 6 hours; a manual test forces a
recheck [DOC]. Status fields: `disabledTill`, `mostRecentFailure`, `initialFailure` [API]. The same
model applies to applications, proxies, notifications and download clients.

## Applications and sync

- Targets [DOC]: Sonarr (v3, v4), Radarr, Lidarr, Readarr, Whisparr, Mylar, LazyLibrarian.
- Per app: name, sync level, tags, the URL at which the app reaches Prowlarr, the app's URL, the
  app's API key, sync categories (Sonarr also anime categories).
- Sync levels: disabled; add and remove only; full sync (overwrites remote differences) [DOC].
- Fields pushed and compared on full sync [DOC]: name, RSS / automatic / interactive search flags,
  priority, implementation (Newznab or Torznab), base URL, API path, API key, categories, minimum
  seeders, seed ratio, seed time, reject blocklisted hashes; Sonarr adds anime categories, anime
  standard-format search and season-pack seed time; Lidarr adds discography seed time.
- Sync profiles: `name, enableRss, enableAutomaticSearch, enableInteractiveSearch, minimumSeeders`.
- Tags: an indexer syncs to an app only if they share a tag or neither has any. Tags also bind
  indexer proxies to indexers.
- An indexer is only synced to apps whose sync categories it supports.

## Other features

- Indexer proxies: FlareSolverr (used only when Cloudflare is detected; timeout 1-180 s, default
  60), HTTP, SOCKS4, SOCKS5; bound to indexers by tag [DOC]. Separate global proxy setting.
- Download clients (17 kinds): only for grabs made inside Prowlarr's own UI; never synced [DOC].
- Notifications (20 providers): events are release grab, health issue, health restored,
  application update [DOC].
- Search page and `GET /api/v1/search?query=&indexerIds=&categories=&type=`; `indexerIds=-1` all
  Usenet, `-2` all torrents [DOC].
- History: queries, RSS, grabs, auth events with indexer, elapsed time, result count, requesting
  app; retention in days. Stats per indexer, user agent and host [API].
- Settings: bind address, port 9696, URL base, allowed hosts, TLS, authentication (forms or
  external; mandatory), API key, certificate validation level, global proxy, log level, analytics,
  update branch and mechanism, backups (7-day interval, 28-day retention), UI preferences [DOC].
- System: status, health checks, scheduled tasks (update check, backup, health check, history
  cleanup, housekeeping, definition refresh, application sync), backups, events, log files [DOC].
- Storage: SQLite (`prowlarr.db`, `logs.db`) or Postgres. Config in `config.xml`, overridable with
  `PROWLARR__SECTION__ITEM` environment variables [DOC].

## Prowlarr's REST API (`/api/v1`) by resource

Indexer (CRUD, bulk, schema, test, testall, action), indexer categories, indexerstatus,
indexerstats, newznab feed and download, search, applications, appprofile, indexerproxy,
downloadclient, notification, tag, history, command, system/task, config (host, ui, development,
downloadclient), system (status, routes, shutdown, restart), health, update, backup, log,
customfilter, filesystem, localization, plus `/ping`, `/login`, `/logout`. Providers share one
shape: `id, name, implementation, configContract, fields[], tags[]`, with a `/schema` endpoint that
describes the fields.

## Who calls what (third parties)

| Consumer | Uses | Confidence |
|---|---|---|
| Sonarr, Radarr, Lidarr, Readarr, Whisparr | `/{id}/api`, `/{id}/download` | DOC |
| cross-seed | `/{id}/api` per indexer; very high query volume | DOC |
| autobrr feeds | `/{id}/api`, caps, `downloadvolumefactor` | DOC |
| Homepage, Exportarr | indexer stats (`/api/v1/indexerstats`) | INFER |
| Homarr | indexer list, status, test all | INFER |
| Notifiarr / golift starr client | broad: status, health, indexers, apps, tags, search, history | DOC (method list) |
| Buildarr, Terraform provider, generated SDKs | the whole provider CRUD and config surface | DOC |

Compatibility tiers that follow: (1) feed and download endpoints, both key styles; (2) read-mostly
status, stats, indexer list, search; (3) full provider CRUD and config, only needed by
configuration-as-code tools.

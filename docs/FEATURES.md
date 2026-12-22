# What dredgr does and does not do

dredgr is an indexer manager. It serves your trackers and Usenet indexers as Torznab and Newznab
feeds and through its own OpenAPI-documented API, to the *arr apps and anything else that uses
them. If you use Prowlarr today, you can import its setup and keep your indexers working in the
apps.

## What it does

**Indexers**
- Cardigann definitions (schema v11 and v12), as the Prowlarr Indexers project and Jackett write
  them: HTML, JSON and XML sites, every login method, image-captcha logins. dredgr does not ship
  them: it downloads them from Prowlarr/Indexers and Jackett on GitHub (or any sources set, in
  order), caches and refreshes them on a schedule, each source on its own; works offline from the
  cache. Your own definitions folder too.
- A definition dredgr cannot fully understand is refused and reported, never run half-understood.
- Built-in trackers written in code, such as PassThePopcorn, BroadcasTheNet, HDBits, the AvistaZ
  family, AnimeBytes, Redacted, MyAnonamouse and the others Prowlarr writes in code, and a few it
  lacks. When a site's definition takes over from dredgr's code (HD-Torrents), an indexer saved
  through the API moves to the definition on its own, keeping its username and password; an
  imported one comes in as the definition. One in the config file must be changed there. Where
  the definition asks for something the indexer never had (Secret Cinema: the site's API key), a
  saved indexer fails with a message naming the definition, and an imported one is left out with
  the same pointer: add the definition with its key.
- Generic Newznab (all Usenet indexers), generic Torznab, Torrent RSS feeds and TorrentPotato.

**Feeds**
- A Torznab/Newznab feed per indexer, on port 9696 by default. Its download paths are the ones an
  imported Prowlarr setup's apps already use.
- Download proxying or redirects, URL base, API key by query or header.
- Per-indexer query and grab limits, seed ratio and time, minimum seeders, prefer magnet,
  priority, tags and VIP expiry warnings.
- Errors and statuses the apps understand, so they back off a failing indexer.
- A search whose `season`, `tvdbid` or `tmdbid` is not a whole number is refused with status 400
  (a validation problem naming the parameter), and an `imdbid` that is not digits, with or without
  `tt`, on a TV or movie search with Torznab error 201.

**App sync**
- Sonarr (v3, v4), Radarr, Lidarr, Whisparr and Readarr; Mylar 0.5.9 and later (its Newznab and
  Torznab providers, comics only) and LazyLibrarian (its Newznab and Torznab providers, books,
  audiobooks, magazines and comics).
- Sync levels (off, add and remove only, full) and sync profiles.
- Syncs on change and on a schedule; takes over the entries Prowlarr created in the apps, after an
  import.

**Reliability**
- Indexer health, growing back-off and a manual retest.
- Sends a site no more requests than a search needs (in the rig never more than Prowlarr sends for
  the same search); honours `Retry-After`. The same search from several apps is sent upstream
  once.
- A hung or slow indexer is cut off and reported as a failure, never as "no results".
- A login page, bot check or site error message counts as a failure. A single unreadable row is
  left out and logged; the rest of the page is kept.
- HTTP, SOCKS4 and SOCKS5 proxies, FlareSolverr, certificate checks, and login sessions that
  survive a restart.

**API, search and monitoring**
- dredgr's own HTTP API with an OpenAPI description; live updates over server-sent events.
- A subset of Prowlarr's `/api/v1` (status, health, indexer list and status, stats, search,
  backups, app profiles read only), for dashboards, monitoring tools and clients that read
  Prowlarr's indexers.
- Search across all indexers, with results streamed as each indexer answers.
- History of searches and grabs, per-indexer and per-app stats, health checks, logs.
- A Prometheus metrics endpoint, per-request timings, webhooks for health issues and grabs.

**Running it**
- One program with SQLite built in; nothing else to install or run.
- Linux (x86_64, arm64, 32-bit ARM), Windows, macOS, container images, Unraid and TrueNAS SCALE.
- Settings by file and environment variables.
- Imports a Prowlarr backup, to move over from it: indexers with their ids, credentials and
  logins, apps, profiles, tags, proxies and the API key.
- Backups on a schedule or on request, and restore.
- A built-in web page; API key and sign-in (forms, external, or off for local addresses).

## Not yet

- Full Prowlarr API for editing indexers and settings (only if a config tool needs it).
- Web page extras: custom filters, translations, UI settings, file browser.

## Not included

- **IRC announces**: use autobrr.
- **Media management, downloading, download clients**: the *arr apps and your client do that.
- **Postgres**: dredgr needs nothing external; SQLite is built in.
- **Self-update**: use your package manager or container image.
- **Notification providers**: use the webhook, with Apprise or a bridge for other services.
- **One combined feed for all indexers**: it would hide each indexer's limits and failures
  from the apps.
- **Built-in HTTPS**: put a reverse proxy in front.
- **Telemetry**, and builds for **RISC-V** or **FreeBSD** (so TrueNAS CORE).

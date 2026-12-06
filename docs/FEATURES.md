# What dredgr does and does not do

dredgr is an indexer manager and nothing else. If you use Prowlarr with Sonarr and Radarr today,
you can switch to dredgr, keep your indexers working in the apps and lose nothing you rely on.

## What it does

**Indexers**
- Prowlarr's Cardigann definitions (schema v11 and v12): HTML, JSON and XML sites, every login
  method, image-captcha logins. Downloaded from Prowlarr/Indexers and Jackett on GitHub (or any
  sources set, in order), cached and refreshed on a schedule, each source on its own; works
  offline from the cache. Your own definitions folder too.
- A definition dredgr cannot fully understand is refused and reported, never run half-understood.
- Built-in trackers that Prowlarr writes in code, such as PassThePopcorn, BroadcasTheNet, HDBits,
  the AvistaZ family, AnimeBytes, Redacted, MyAnonamouse and the rest Prowlarr offers.
- Generic Newznab (all Usenet indexers), generic Torznab, Torrent RSS feeds and TorrentPotato.

**Serving the *arr apps**
- The same Torznab/Newznab feed and download paths as Prowlarr, on the same port (9696).
- Download proxying or redirects, URL base, API key by query or header.
- Per-indexer query and grab limits, seed ratio and time, minimum seeders, prefer magnet,
  priority, tags and VIP expiry warnings.
- Errors and statuses the apps understand, so they back off a failing indexer.

**App sync**
- Sonarr (v3, v4), Radarr, Lidarr and Whisparr.
- Sync levels (off, add and remove only, full) and sync profiles.
- Syncs on change and on a schedule; takes over the entries Prowlarr created in the apps.

**Reliability**
- Indexer health, growing back-off and a manual retest.
- Never sends a site more requests than Prowlarr would; honours `Retry-After`. The same search
  from several apps is sent upstream once.
- A hung or slow indexer is cut off and reported as a failure, never as "no results".
- A login page, bot check or site error message counts as a failure. A single unreadable row is
  left out and logged; the rest of the page is kept.
- HTTP, SOCKS4 and SOCKS5 proxies, FlareSolverr, certificate checks, and login sessions that
  survive a restart.

**API, search and monitoring**
- dredgr's own HTTP API with an OpenAPI description; live updates over server-sent events.
- The main read routes of Prowlarr's API (status, health, indexers, stats, search).
- Search across all indexers, with results streamed as each indexer answers.
- History of searches and grabs, per-indexer and per-app stats, health checks, logs.
- A Prometheus metrics endpoint, per-request timings, webhooks for health issues and grabs.

**Running it**
- One program with SQLite built in; nothing else to install or run.
- Linux (x86_64, arm64, 32-bit ARM), Windows, macOS, container images, Unraid and TrueNAS SCALE.
- Settings by file and environment variables.
- Imports a Prowlarr backup: indexers with their ids, credentials and logins, apps, profiles,
  tags, proxies and the API key.
- Backups on a schedule or on request, and restore.
- A built-in web page; API key and sign-in (forms, external, or off for local addresses).

## Not yet

- Readarr, Mylar and LazyLibrarian sync. Add a dredgr feed to them by hand as a Torznab indexer.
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

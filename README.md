# dredgr

[![Release](https://img.shields.io/github/v/release/OpusNano/dredgr)](https://github.com/OpusNano/dredgr/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

An indexer manager for Sonarr, Radarr, Lidarr and Whisparr: a replacement for Prowlarr,
written from scratch in Rust.

dredgr searches your torrent trackers and Usenet indexers on behalf of the \*arr apps and keeps
the apps' indexer lists in sync. It is compatible with Prowlarr: it imports a Prowlarr
backup, answers on Prowlarr's port with the same API key and indexer ids so the entries the
apps already hold keep working, and serves Prowlarr's API shapes to dashboards and other tools.
The goals, in order, are correct results, speed, and a small footprint: one program, an
embedded SQLite store, nothing else to install or run.

dredgr is not Prowlarr and does not claim to be: it reports itself as `dredgr`
(`appName` in `/api/v1/system/status`). Compatibility means Prowlarr's routes and shapes, not its
name. A client that refuses any server not named Prowlarr can still use every indexer through
its Torznab/Newznab feed.

**Not included**, by design: download clients and grabbing from inside the manager (grabs go back
to the apps), IRC announces, notification providers other than webhooks (Apprise or a similar
bridge covers the rest), self-update, PostgreSQL, and built-in HTTPS (use a reverse proxy).
Full scope: [docs/FEATURES.md](docs/FEATURES.md).

## Highlights

- **Indexers**: Prowlarr's Cardigann definitions (downloaded from the public `Prowlarr/Indexers`
  repository and cached), generic Torznab and Newznab with the Usenet presets, Torrent RSS, and
  the trackers Prowlarr implements in its own code (PassThePopcorn, BroadcasTheNet, HDBits,
  AnimeBytes, the AvistaZ family and the others Prowlarr 2.7 offers). Image-captcha logins,
  FlareSolverr, HTTP and SOCKS proxies, per-indexer limits and tags.
- **Failures reported honestly**: a login page or bot challenge where results were expected is
  reported as a failure, so the apps back off, instead of an empty result. A row that cannot be
  read is left out and logged instead of failing the whole search. A hung site is cut off
  (no connection in 10 s, or a body that stalls for 30 s) and reported as a failure. These and
  the other deliberate differences from Prowlarr are listed with their evidence in
  [verify/EXPLAINED.toml](verify/EXPLAINED.toml).
- **Polite to trackers**: never more requests or more parallelism toward one site than Prowlarr
  by default; `Retry-After` honoured; identical searches from several apps at once share one
  request to the site.
- **Web interface** built in, plus scheduled backups, history and per-indexer stats, health
  checks, webhooks, a Prometheus metrics endpoint and `Server-Timing` headers.

### Measured

From the benchmark of v1.3.1 ([bench/TABLE.md](bench/TABLE.md), raw rows in
[bench/LOG.md](bench/LOG.md)): both programs on the same Linux VM, the same simulated sites on
loopback, the same requests. Medians unless noted.

| | Prowlarr 2.7.0 | dredgr 1.3.1 |
|---|---|---|
| Memory when idle, 76 indexers | 233.8 MB | 12.1 MB |
| Peak memory during the benchmark | 329.4 MB | 34.4 MB |
| Install size (Linux x86-64) | 216 MB | 11.7 MB |
| Start to first answered request | 1,981 ms | 6.6 ms |
| Time added per search, 100-row HTML page | 39.7 ms | 0.78 ms |
| Time added per search, 100-row JSON page | 35.7 ms | 0.41 ms |
| 50 indexers that each answer in 200 ms: until the last answer | 1,208 ms | 207 ms |

"Time added" is the manager's own time, with the site's time taken out. Prowlarr's column was
measured on the same VM when it had 4 vCPU instead of today's 8. With real Sonarr and Radarr and
20 sites answering in 60 ms to 1.5 s (measured at an earlier version, 2026-11-18), a Sonarr
search finished in 2.63 s against Prowlarr's 2.74 s: when sites are slow, their time dominates.

## Status

Version **1.3.1** (December 2026), the first release with ready-made packages; earlier versions
were source only.

| Platform | Package | How it is tested |
|---|---|---|
| Linux x86-64 | `.tar.gz` (glibc 2.34+ or static) | Full test suite, differential replays against Prowlarr, benchmarks |
| Linux arm64 | `.tar.gz` (glibc 2.34+ or static) | Test suite on GitHub's arm64 runners |
| Linux armv7 (32-bit ARM) | `.tar.gz` (glibc 2.34+ or static) | Test suite under qemu emulation only |
| Windows 10/11, Server 2016+ (x86-64) | `.zip`, console or Windows service | Test suite and service on GitHub's Windows Server 2025 runner; also run under Wine |
| macOS 11+ arm64, 10.12+ x86-64 | `.tar.gz` with a launchd plist | Test suite and a launchd run on GitHub's macOS runners |
| Container | `ghcr.io/opusnano/dredgr` (amd64, arm64, arm/v7) | Image started as Unraid and TrueNAS SCALE run it, in CI |

Speed and memory are measured on Linux x86-64 only. The 32-bit ARM build has not yet run on
real ARM hardware, and the project has run the Windows and macOS builds only on CI machines.
Of the 581 Cardigann definitions at the pinned revision, 579 load and 566 give the same
results as Prowlarr on test pages ([docs/COVERAGE.md](docs/COVERAGE.md)). The trackers with
their own code are checked against Prowlarr on recorded and simulated traffic; the project's
tests never contact live trackers.

## Quick start

### Container

```sh
sudo install -d -o 9696 -g 9696 /srv/dredgr
docker run -d --name dredgr --restart unless-stopped \
  -v /srv/dredgr:/data -p 9696:9696 \
  -e DREDGR_API_KEY=<your key> -e TZ=Europe/Amsterdam \
  ghcr.io/opusnano/dredgr:1
```

Or with Compose, next to Sonarr and Radarr (they reach it at `http://dredgr:9696`):

```yaml
services:
  dredgr:
    image: ghcr.io/opusnano/dredgr:1
    restart: unless-stopped
    volumes:
      - /srv/dredgr:/data
    ports:
      - "9696:9696"
    environment:
      - DREDGR_API_KEY=<your key>
      - TZ=Europe/Amsterdam
```

The image runs as user 9696 (or any user given with `--user`), so the data directory must belong
to that user. Pick a long random key, for example with `openssl rand -hex 16`.

### Binary

Download the archive for your system from the
[latest release](https://github.com/OpusNano/dredgr/releases/latest), then:

```sh
sha256sum --check --ignore-missing SHA256SUMS
tar -xzf dredgr-*-x86_64-linux-gnu.tar.gz
sudo install -m 755 dredgr-*/dredgr /usr/local/bin/dredgr
mkdir -p /var/lib/dredgr
DREDGR_DATA_DIR=/var/lib/dredgr DREDGR_API_KEY=<your key> dredgr
```

dredgr then listens on `http://127.0.0.1:9696`; set `DREDGR_LISTEN=0.0.0.0:9696` to reach it
from other machines. Running it as a systemd service, a Windows service, under launchd, on
Unraid or TrueNAS SCALE: [docs/user/install.md](docs/user/install.md).

### Switching from Prowlarr

Nothing changes in the apps. In short:

1. In Prowlarr: System, Backup, "Backup Now", and download the zip.
2. Stop Prowlarr and keep it from starting again.
3. Import the backup, with dredgr not running, and start dredgr without an API key (the key
   comes from the backup):

   ```sh
   dredgr import prowlarr_backup_<date>.zip --data-dir /var/lib/dredgr
   dredgr --data-dir /var/lib/dredgr
   ```

   In a container: `docker run --rm -v /srv/dredgr:/data ghcr.io/opusnano/dredgr:1 import /data/<backup>.zip`.
4. In each app: Settings, Indexers, "Test All".

The import carries over indexers with their ids, credentials and unexpired login sessions,
apps, sync profiles, tags, proxies, webhooks, settings and the sign-in, and prints a report of
anything it did not take and why. Prowlarr's backup is only read, so going back means stopping
dredgr and starting Prowlarr. Details: [docs/user/switching.md](docs/user/switching.md).

## Integration

- **Torznab/Newznab per indexer** at `/<id>/api` (and Prowlarr's
  `/api/v1/indexer/<id>/newznab`), with downloads at `/<id>/download`. This is the universal
  surface: any client that speaks Torznab or Newznab can use it, with the API key as `apikey` or
  the `X-Api-Key` header.
- **App sync** to Sonarr (v3, v4), Radarr, Lidarr and Whisparr: disabled, add and remove only,
  or full sync, with sync profiles and tags. Entries Prowlarr created are adopted, not
  duplicated. Other apps can add an indexer's feed by hand.
- **Prowlarr-compatible API** for dashboards and mobile apps (Homepage, Homarr, nzb360, LunaSea
  and similar): status, health, the indexer list and status, stats, search and backups, in
  Prowlarr's shapes. Adding or editing indexers through Prowlarr's routes is not served.
- **dredgr's own API** under `/dredgr/v1`, covering everything dredgr does (including a streamed
  search across indexers and live events). Its OpenAPI spec, generated from the code, is served
  at `/dredgr/v1/openapi.json`; the reference is [docs/user/api.md](docs/user/api.md).

## Documentation

- [docs/user/install.md](docs/user/install.md): installing and running it, on every platform
- [docs/user/switching.md](docs/user/switching.md): moving from Prowlarr
- [docs/user/configuration.md](docs/user/configuration.md): settings, indexers, apps, proxies,
  definitions
- [docs/user/api.md](docs/user/api.md): the API reference
- [docs/FEATURES.md](docs/FEATURES.md): what is in scope and what is not

## Building from source

dredgr needs Rust 1.90 or newer and no other toolchain: the web interface is plain JavaScript
and CSS, built into the binary. `cargo build --release -p dredgr-server` gives
`target/release/dredgr`. The released x86-64 Linux builds are also profile-guided
(`cargo xtask pgo`); [docs/RUNNING.md](docs/RUNNING.md) describes the development setup. The
definition engine is a separate crate, `crates/dredgr-engine`, usable as a library on its own.

## How it is developed

dredgr's behaviour is checked by differential tests: the same requests go to dredgr and to
a pinned Prowlarr 2.7.0 in an isolated test rig with simulated sites, and every difference is
either fixed or recorded, with its reason, in [verify/EXPLAINED.toml](verify/EXPLAINED.toml).

## License

MIT, see [LICENSE](LICENSE). Third-party material dredgr includes is listed in
[NOTICE](NOTICE).

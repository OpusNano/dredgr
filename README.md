<p align="center">
  <img src="docs/images/logo.svg" width="96" height="96" alt="dredgr">
</p>

<h1 align="center">dredgr</h1>

<p align="center">
  A fast, lean indexer manager, written from scratch in Rust.
</p>

<p align="center">
  <a href="https://github.com/OpusNano/dredgr/releases/latest"><img src="https://img.shields.io/github/v/release/OpusNano/dredgr?color=a56400" alt="Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-a56400" alt="License: MIT"></a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/indexers-dark.png">
  <img src="docs/images/indexers-light.png" alt="dredgr's indexer list">
</picture>

## What it does

dredgr searches your torrent trackers and Usenet indexers and serves each one as a Torznab or
Newznab feed. Sonarr, Radarr, Lidarr, Whisparr, Readarr, Mylar, LazyLibrarian and anything else
that speaks those protocols can use them. Everything dredgr does is also in its own API: [the routes](docs/user/api.md) and the
[OpenAPI document](crates/dredgr-server/src/openapi.json) for tools that generate clients.

- **Every indexer.** Cardigann definitions, built-in trackers such as PassThePopcorn and
  BroadcasTheNet, generic Torznab and Newznab, Torrent RSS. See [Definitions](#definitions).
- **Keeps your apps in step.** App sync adds your indexers to Sonarr, Radarr, Lidarr, Whisparr,
  Readarr, Mylar and LazyLibrarian and updates them when you change something.
- **Small and fast.** One 12 MB program. 12 MB of memory when idle. Starts in milliseconds.
- **Honest.** A login page or bot check counts as a failure, so the apps back off.
- **Polite.** The same search from several apps is sent to a site once. Limits and `Retry-After`
  are honoured.
- **Web UI built in.** Search, history, stats, health and backups. Light and dark.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/search-dark.png">
  <img src="docs/images/search-light.png" alt="A search for Sintel across seven indexers">
</picture>

## Coming from Prowlarr

dredgr imports a Prowlarr backup: indexers with their ids and logins, apps, tags, proxies and the
API key. Your apps keep working without a change. See [move from Prowlarr](docs/user/switching.md).

## Get started

1. **Install** it: [install guide](docs/user/install.md). Docker, Unraid, TrueNAS, Linux,
   Windows and macOS.
2. **Open** `http://<server>:9696`.
3. **Add** your indexers and apps ([setup guide](docs/user/configuration.md)), or import a
   Prowlarr backup.

## Measured

The same scenarios, run in dredgr's test rig against dredgr and against Prowlarr 3.1.0:

| | Prowlarr 3.1.0 | dredgr 1.3.1 |
|---|---:|---:|
| Memory at idle, 76 indexers | 235 MB | **12 MB** |
| Install size | 234 MB | **11.7 MB** |
| Start to first answer | 2,059 ms | **6.6 ms** |
| Time added per search | 29.6 ms | **0.78 ms** |
| 50 indexers answering in 200 ms | 1,100 ms | **207 ms** |

## Definitions

dredgr runs Cardigann YAML definitions, the files that tell it how to search a site. It does not
write or ship them: it downloads them while it runs, from the
[Prowlarr/Indexers](https://github.com/Prowlarr/Indexers) project and
[Jackett](https://github.com/Jackett/Jackett). Their contributors made this many sites possible,
and the thanks are theirs. Licences and details: [NOTICE](NOTICE). Other sources or your own
files: [setup](docs/user/configuration.md#definitions).

## Docs

| Guide | For |
|---|---|
| [Install](docs/user/install.md) | Getting dredgr running |
| [Move from Prowlarr](docs/user/switching.md) | Importing a Prowlarr setup |
| [Setup](docs/user/configuration.md) | Indexers, apps, settings |
| [API](docs/user/api.md) | Every API route |
| [Features](docs/FEATURES.md) | What dredgr does and does not do |

## Security

Report a problem privately with
[GitHub's private vulnerability reporting](https://github.com/OpusNano/dredgr/security/advisories/new).
[SECURITY.md](SECURITY.md) says which versions get fixes, which few files may use `unsafe` code,
and how the parsers that read what sites send are fuzzed: 16 targets, 964,218,696 executions in
53.35 CPU-hours, one bug found and fixed.

## Contributing

Fixes, reports and ideas are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md). Questions go to
[Discussions](https://github.com/OpusNano/dredgr/discussions/categories/q-a).

## License

MIT. See [LICENSE](LICENSE) and [NOTICE](NOTICE).

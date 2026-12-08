<p align="center">
  <img src="docs/images/logo.svg" width="96" height="96" alt="dredgr">
</p>

<h1 align="center">dredgr</h1>

<p align="center">
  A fast, lean indexer manager for Sonarr, Radarr and the other *arr apps.<br>
  One program with a web page built in, written from scratch in Rust.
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

- **Every indexer.** Cardigann definitions, built-in trackers such as PassThePopcorn and
  BroadcasTheNet, generic Torznab and Newznab, Torrent RSS. See [Definitions](#definitions).
- **Made for the *arr apps.** A Torznab/Newznab feed per indexer for Sonarr, Radarr, Lidarr and
  Whisparr, and app sync that adds your indexers to them and keeps them in step.
- **Small and fast.** One 12 MB program. 12 MB of memory when idle. Starts in milliseconds.
- **Honest.** A login page or bot check counts as a failure, so the apps back off.
- **Polite.** The same search from several apps is sent to a site once. Limits and `Retry-After`
  are honoured.
- **Web page built in.** Search, history, stats, health and backups. Light and dark.
- **An API.** dredgr's own, with an OpenAPI description.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/search-dark.png">
  <img src="docs/images/search-light.png" alt="A search for Sintel across seven indexers">
</picture>

## Coming from Prowlarr

dredgr imports a Prowlarr backup: indexers with their ids and logins, apps, tags, proxies and the
API key. Sonarr, Radarr, Lidarr and Whisparr keep working without a change. It also answers the
parts of Prowlarr's API that dashboards and monitoring tools read, so those can keep using it. See
[move from Prowlarr](docs/user/switching.md).

## Get started

1. **Install** it: [install guide](docs/user/install.md). Docker, Unraid, TrueNAS, Linux,
   Windows and macOS.
2. **Open** `http://<server>:9696`.
3. **Add** your indexers and apps: [setup guide](docs/user/configuration.md).

**Using Prowlarr today?** Skip step 3 and import its backup instead:
[move from Prowlarr](docs/user/switching.md).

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

dredgr runs Cardigann YAML definitions: the files that tell it how to search a site, log in and
read the results. It does not write them and does not ship them. It downloads them from GitHub
while it runs, keeps them up to date and runs them as they are.

- **[Prowlarr/Indexers](https://github.com/Prowlarr/Indexers)** is the default source. Its
  contributors write and maintain the definitions Prowlarr uses, in the format that Cardigann
  began and that Jackett and Prowlarr have each extended.
- **[Jackett](https://github.com/Jackett/Jackett)** is the second source. Prowlarr/Indexers is
  synced from Jackett every day, with a few exceptions, so most definitions are Jackett's
  contributors' work too. dredgr also offers the few of Jackett's that Prowlarr/Indexers leaves
  out.

dredgr could not offer this many sites without that work, and the thanks are theirs. Each
repository sets the terms of its definitions: Jackett is GPL-2.0, and Prowlarr/Indexers states no
licence of its own. No definition is in dredgr's release packages; they are downloaded to your
data folder. [NOTICE](NOTICE) lists the few places the repository itself holds any. To use other
sources or your own files, see [setup](docs/user/configuration.md#definitions).

## Docs

| Guide | For |
|---|---|
| [Install](docs/user/install.md) | Getting dredgr running |
| [Move from Prowlarr](docs/user/switching.md) | Importing a Prowlarr setup |
| [Setup](docs/user/configuration.md) | Indexers, apps, settings |
| [API](docs/user/api.md) | Every API route |
| [Features](docs/FEATURES.md) | What dredgr does and does not do |

## License

MIT. See [LICENSE](LICENSE) and [NOTICE](NOTICE).

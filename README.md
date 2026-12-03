<p align="center">
  <img src="docs/images/logo.svg" width="96" height="96" alt="dredgr">
</p>

<h1 align="center">dredgr</h1>

<p align="center">
  A fast, lean indexer manager for Sonarr, Radarr and the other *arr apps.<br>
  A drop-in replacement for Prowlarr, written from scratch in Rust.
</p>

<p align="center">
  <a href="https://github.com/OpusNano/dredgr/releases/latest"><img src="https://img.shields.io/github/v/release/OpusNano/dredgr" alt="Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="License: MIT"></a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/indexers-dark.png">
  <img src="docs/images/indexers-light.png" alt="dredgr's indexer list">
</picture>

## Why dredgr

- **Drop-in.** Import Prowlarr's backup. Sonarr, Radarr, Lidarr and Whisparr keep working.
- **Every indexer.** Prowlarr's definitions, Torznab, Newznab and built-in trackers such as
  PassThePopcorn and BroadcasTheNet.
- **Small and fast.** One 12 MB program. 12 MB of memory when idle. Starts in milliseconds.
- **Honest.** A login page or bot check counts as a failure, so the apps back off.
- **Polite.** Never hits a site harder than Prowlarr. The same search from several apps is
  sent once.
- **Web page built in.** Search, history, stats, health and backups. Light and dark.

## dredgr vs Prowlarr

| | Prowlarr 2.7.0 | dredgr 1.3.1 |
|---|---:|---:|
| Memory at idle, 76 indexers | 234 MB | **12 MB** |
| Install size | 216 MB | **11.7 MB** |
| Start to first answer | 1,981 ms | **6.6 ms** |
| Time added per search | 39.7 ms | **0.78 ms** |
| 50 indexers answering in 200 ms | 1,208 ms | **207 ms** |

Same simulated sites and requests for both, measured with `cargo xtask bench` and `cargo xtask
baseline` on an x86_64 VM (AMD Ryzen 9 9955HX): dredgr's profile-guided build on 2026-12-02 with
8 vCPU, Prowlarr on 2026-11-11 with 4 vCPU.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/search-dark.png">
  <img src="docs/images/search-light.png" alt="A search for Sintel across seven indexers">
</picture>

## Get started

1. **Install** it: [install guide](docs/user/install.md). Docker, Unraid, TrueNAS, Linux,
   Windows and macOS.
2. **Open** `http://<server>:9696`.
3. **Add** your indexers and apps: [setup guide](docs/user/configuration.md).

**From Prowlarr?** Skip step 3. Import Prowlarr's backup instead:
[move from Prowlarr](docs/user/switching.md).

## Docs

| Guide | For |
|---|---|
| [Install](docs/user/install.md) | Getting dredgr running |
| [Move from Prowlarr](docs/user/switching.md) | Taking over from Prowlarr |
| [Setup](docs/user/configuration.md) | Indexers, apps, settings |
| [API](docs/user/api.md) | Every API route |
| [Features](docs/FEATURES.md) | What dredgr does and does not do |

## License

MIT. See [LICENSE](LICENSE) and [NOTICE](NOTICE).

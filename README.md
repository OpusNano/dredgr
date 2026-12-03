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

## Highlights

- **Drop-in**: imports a Prowlarr backup and keeps its port, API key and indexer ids, so the apps notice nothing.
- **Every indexer**: Prowlarr's Cardigann definitions, Torznab, Newznab and its built-in trackers such as PassThePopcorn and BroadcasTheNet.
- **Honest failures**: a login page or bot challenge counts as a failure, so the apps back off instead of seeing empty results.
- **Small and quick**: one 12 MB program with SQLite built in, 12 MB of memory at idle, ready in milliseconds.
- **Polite to trackers**: never hits a site harder than Prowlarr does by default, and identical searches from several apps share one request.
- **Works with everything**: app sync for Sonarr, Radarr, Lidarr and Whisparr, a Prowlarr-compatible API for dashboards, Torznab and Newznab for the rest.
- **Web interface** built in, with search, history, stats, health checks, backups and light and dark themes.

## dredgr vs Prowlarr

| | Prowlarr 2.7.0 | dredgr 1.3.1 |
|---|---:|---:|
| Memory at idle, 76 indexers | 234 MB | **12 MB** |
| Install size | 216 MB | **11.7 MB** |
| Start to first answer | 1,981 ms | **6.6 ms** |
| Time added per search | 39.7 ms | **0.78 ms** |
| 50 indexers answering in 200 ms | 1,208 ms | **207 ms** |

Measured with the same simulated sites and requests. Full results: [bench/TABLE.md](bench/TABLE.md).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/search-dark.png">
  <img src="docs/images/search-light.png" alt="A search for Sintel across seven indexers">
</picture>

## Quick start

```yaml
services:
  dredgr:
    image: ghcr.io/opusnano/dredgr:1
    restart: unless-stopped
    volumes:
      - /srv/dredgr:/data   # owned by uid 9696, or set user:
    ports:
      - "9696:9696"
    environment:
      - DREDGR_API_KEY=<your key>
      - TZ=Europe/Amsterdam
```

Then open `http://<host>:9696`. Packages for Linux, Windows and macOS, and how to run them as a
service: [install guide](docs/user/install.md).

**Coming from Prowlarr?** Take a backup in Prowlarr, stop it, and run
`dredgr import <backup>.zip`. Indexers, apps, tags and settings carry over, and the apps keep
working unchanged. Step by step: [switching guide](docs/user/switching.md).

## Documentation

- [Installing](docs/user/install.md)
- [Moving from Prowlarr](docs/user/switching.md)
- [Setting up indexers, apps and settings](docs/user/configuration.md)
- [API reference](docs/user/api.md)
- [Features and scope](docs/FEATURES.md)

## License

MIT, see [LICENSE](LICENSE) and [NOTICE](NOTICE).
